#[path = "files_ftp_adapter.rs"]
mod ftp_adapter;
#[path = "files_native_drag.rs"]
mod native_drag;
#[path = "files_panel.rs"]
mod panel;
use crate::transfer_queue::{Endpoint, Entry as SavedTransfer, Journal};
use crate::transfer_stage::Options;
use crate::ui_widgets::{icon_button, Icon};
use crate::{
    session::Session,
    sftp::{self, Connection, Event, FileProtocol, Operation, Request, Trust},
    vault,
};
use anyhow::{bail, Context, Result};
use eframe::egui::{self, Color32};
use std::{
    path::{Path, PathBuf},
    time::Duration,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
    thread,
};
use zeroize::{Zeroize, Zeroizing};

pub(crate) const MANAGER_WINDOW_ID: &str = "Файлы · SSH";

#[derive(Clone, PartialEq, Eq)]
pub enum OpenTerminalRequest {
    Local {
        cwd: PathBuf,
    },
    RemoteSsh {
        tab_id: Option<u64>,
        profile: Session,
        remote_dir: String,
        cd_command: String,
    },
}

impl std::fmt::Debug for OpenTerminalRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local { cwd } => f.debug_struct("Local").field("cwd", cwd).finish(),
            Self::RemoteSsh {
                tab_id,
                profile,
                remote_dir,
                cd_command,
            } => f
                .debug_struct("RemoteSsh")
                .field("tab_id", tab_id)
                .field("host", &profile.host)
                .field("port", &profile.port)
                .field("remote_dir", remote_dir)
                .field("cd_command", cd_command)
                .finish(),
        }
    }
}

pub fn encode_remote_cd_command(path: &str) -> Result<String> {
    use base64::Engine as _;
    if path.is_empty() || path.contains('\0') || path.contains('\r') || path.contains('\n') {
        bail!(crate::i18n::text("msg.c90f0176491835b1"));
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(path.as_bytes());
    Ok(format!(
        "cd -- \"$(printf '%s' '{encoded}' | (base64 -d 2>/dev/null || base64 -D))\""
    ))
}

#[allow(dead_code)]
pub fn decode_remote_cd_command_payload(command: &str) -> Option<String> {
    use base64::Engine as _;
    let start = command.find("printf '%s' '")? + "printf '%s' '".len();
    let rest = &command[start..];
    let end = rest.find('\'')?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&rest[..end])
        .ok()?;
    String::from_utf8(bytes).ok()
}

#[derive(Clone)]
struct LocalEntry {
    name: String,
    path: PathBuf,
    directory: bool,
    regular: bool,
    size: u64,
    modified: Option<u64>,
}
struct LocalListing {
    id: u64,
    path: PathBuf,
    result: Result<Vec<LocalEntry>>,
}
enum JobState {
    Phrase(&'static str),
    Retrying { attempt: u8, seconds: u8 },
    External(String),
    Failure(Arc<anyhow::Error>),
}
impl JobState {
    fn display(&self) -> String {
        match self {
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Retrying { attempt, seconds } => {
                crate::tr_format!("msg.c76eaad5ef45a962", seconds = seconds, attempt = attempt)
            }
            Self::External(message) => message.clone(),
            Self::Failure(error) => format!("{error:#}"),
        }
    }
}

struct Job {
    id: u64,
    label: String,
    item: Option<String>,
    state: JobState,
    deleting_tree: bool,
    done: u64,
    total: u64,
    transfer_total: Option<u64>,
    completed_bytes: u64,
    expected_bytes: u64,
    batch_id: Option<u64>,
    copying: bool,
    skipped: bool,
    finished: bool,
    succeeded: bool,
    cancel: Arc<AtomicBool>,
    refresh: bool,
    retry: Option<SavedTransfer>,
}

impl Job {
    fn new(id: u64, label: String, refresh: bool, retry: Option<SavedTransfer>) -> Self {
        Self {
            id,
            label,
            item: None,
            state: JobState::Phrase("msg.b22a2454bd69d992"),
            deleting_tree: false,
            done: 0,
            total: 0,
            transfer_total: None,
            completed_bytes: 0,
            expected_bytes: 0,
            batch_id: None,
            copying: false,
            skipped: false,
            finished: false,
            succeeded: false,
            cancel: Arc::new(AtomicBool::new(false)),
            refresh,
            retry,
        }
    }

    fn copy_amounts(&self) -> (u64, u64) {
        (
            self.completed_bytes.saturating_add(self.done),
            self.transfer_total.unwrap_or(if self.item.is_none() { self.total } else { 0 }),
        )
    }

    fn file_amounts(&self) -> (u64, u64) {
        (self.done, self.total)
    }
}
struct Challenge {
    host: String,
    fingerprint: String,
    previous_fingerprint: Option<String>,
    confirm_suffix: String,
    answer: mpsc::Sender<Trust>,
}

pub(crate) struct WorkerConflictRequest {
    pub prompt: crate::transfer_stage::ConflictPrompt,
    pub owner_tab: Option<u64>,
    pub endpoint: Option<Endpoint>,
    pub reply: mpsc::SyncSender<Option<crate::transfer_stage::ConflictDecision>>,
}

pub(in crate::files) enum PendingConflictDispatch {
    Upload {
        prompt: crate::transfer_stage::ConflictPrompt,
        rx: mpsc::Receiver<Option<crate::transfer_stage::ConflictDecision>>,
        owner_tab: Option<u64>,
        endpoint: Option<Endpoint>,
        local: PathBuf,
        directory: bool,
        options: Options,
        protocol: FileProtocol,
        batch_id: u64,
        expected_bytes: u64,
        label: String,
    },
    Download {
        prompt: crate::transfer_stage::ConflictPrompt,
        rx: mpsc::Receiver<Option<crate::transfer_stage::ConflictDecision>>,
        owner_tab: Option<u64>,
        endpoint: Option<Endpoint>,
        remote: String,
        directory: bool,
        options: Options,
        protocol: FileProtocol,
        batch_id: u64,
        expected_bytes: u64,
        label: String,
    },
}

pub(crate) fn system_time_secs(time: Option<std::time::SystemTime>) -> Option<u64> {
    time.and_then(|stamp| stamp.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
}

pub(in crate::files) fn profile_needs_openssh_sftp(profile: &Session) -> bool {
    !profile.certificate.is_empty()
        || (profile.gssapi && profile.key.is_empty())
        || profile.options.connect_method.is_openssh()
        || profile.options.client == crate::ssh_options::Client::OpenSsh
}

pub(in crate::files) fn render_prod_warning_banner(ui: &mut egui::Ui, header: &str) {
    egui::Frame::NONE
        .fill(Color32::from_rgb(86, 18, 18))
        .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .corner_radius(4.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(header)
                        .strong()
                        .color(Color32::from_rgb(255, 220, 220)),
                )
                .wrap(),
            );
        });
    ui.add_space(6.0);
}

pub(in crate::files) fn strip_enter_keys(ui: &mut egui::Ui) {
    ui.input_mut(|input| {
        input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::Enter,
                    ..
                }
            )
        });
    });
}

pub(in crate::files) fn request_worker_conflict_decision(
    conflict_tx: &mpsc::Sender<WorkerConflictRequest>,
    prompt: crate::transfer_stage::ConflictPrompt,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<crate::transfer_stage::ConflictDecision> {
    request_worker_conflict_decision_scoped(conflict_tx, prompt, None, None, stop, cancel)
}

pub(crate) fn request_worker_conflict_decision_scoped(
    conflict_tx: &mpsc::Sender<WorkerConflictRequest>,
    prompt: crate::transfer_stage::ConflictPrompt,
    owner_tab: Option<u64>,
    endpoint: Option<Endpoint>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<crate::transfer_stage::ConflictDecision> {
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    if conflict_tx
        .send(WorkerConflictRequest {
            prompt,
            owner_tab,
            endpoint,
            reply: reply_tx,
        })
        .is_err()
    {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    loop {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        match reply_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Some(decision)) => return Ok(decision),
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

pub(in crate::files) fn copy_local_with_conflicts(
    source: &Path,
    destination: &Path,
    overwrite: bool,
    preserve_time: bool,
    batch_id: u64,
    source_host: &str,
    conflict_tx: &mpsc::Sender<WorkerConflictRequest>,
    next_conflict_id: &Arc<AtomicU64>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
    progress: Option<&crate::file_ops::CopyProgress>,
    any_skipped: Option<&AtomicBool>,
) -> Result<()> {
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let src_meta = std::fs::symlink_metadata(source)?;
    if sftp::local_link(&src_meta) {
        return crate::file_ops::copy_local_with_progress(
            source,
            destination,
            overwrite,
            preserve_time,
            cancel,
            progress,
        );
    }
    if src_meta.is_file() {
        if !overwrite && destination.exists() {
            let dst_meta = std::fs::symlink_metadata(destination)?;
            if !dst_meta.is_file() || sftp::local_link(&dst_meta) {
                bail!(crate::file_ops::LocalizedFileError("msg.dc2b104550f0ff2a"));
            }
            let prompt = crate::transfer_stage::ConflictPrompt {
                id: next_conflict_id.fetch_add(1, Ordering::Relaxed),
                batch_id,
                source: crate::transfer_stage::ConflictSideMeta {
                    host: source_host.to_owned(),
                    path: source.to_string_lossy().into_owned(),
                    size: Some(src_meta.len()),
                    mtime: system_time_secs(src_meta.modified().ok()),
                },
                target: crate::transfer_stage::ConflictSideMeta {
                    host: "local".to_owned(),
                    path: destination.to_string_lossy().into_owned(),
                    size: Some(dst_meta.len()),
                    mtime: system_time_secs(dst_meta.modified().ok()),
                },
                is_prod: false,
            };
            let decision =
                request_worker_conflict_decision(conflict_tx, prompt.clone(), stop, cancel)?;
            match prompt.evaluate(decision, |candidate| Path::new(candidate).exists())? {
                crate::transfer_stage::ConflictResolution::Skip => {
                    if let Some(flag) = any_skipped {
                        flag.store(true, Ordering::Release);
                    }
                    return Ok(());
                }
                crate::transfer_stage::ConflictResolution::Overwrite => {
                    return crate::file_ops::copy_local_with_progress(
                        source,
                        destination,
                        true,
                        preserve_time,
                        cancel,
                        progress,
                    );
                }
                crate::transfer_stage::ConflictResolution::RenameTo(new_path) => {
                    return crate::file_ops::copy_local_with_progress(
                        source,
                        Path::new(&new_path),
                        false,
                        preserve_time,
                        cancel,
                        progress,
                    );
                }
            }
        }
        return crate::file_ops::copy_local_with_progress(
            source,
            destination,
            overwrite,
            preserve_time,
            cancel,
            progress,
        );
    }
    if src_meta.is_dir() && !overwrite && destination.exists() {
        let dst_meta = std::fs::symlink_metadata(destination)?;
        if !dst_meta.is_dir() || sftp::local_link(&dst_meta) {
            bail!(crate::file_ops::LocalizedFileError("msg.dc2b104550f0ff2a"));
        }
        for entry in std::fs::read_dir(source)? {
            if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
            }
            let entry = entry?;
            let child_dst = destination.join(entry.file_name());
            copy_local_with_conflicts(
                &entry.path(),
                &child_dst,
                overwrite,
                preserve_time,
                batch_id,
                source_host,
                conflict_tx,
                next_conflict_id,
                stop,
                cancel,
                progress,
                any_skipped,
            )?;
        }
        return Ok(());
    }
    crate::file_ops::copy_local_with_progress(
        source,
        destination,
        overwrite,
        preserve_time,
        cancel,
        progress,
    )
}

pub(in crate::files) fn is_already_exists_transfer_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<crate::file_ops::LocalizedFileError>()
            .is_some_and(|localized| {
                matches!(localized.0, "msg.0bf181e39a14daff" | "msg.a45ee17f681f2c89")
            })
    })
}

fn named_credential_deny_message(deny: vault::NamedCredentialDeny) -> String {
    let prefix = crate::i18n::text("msg.e41e73414f047ba2");
    match deny {
        vault::NamedCredentialDeny::Rejected => format!("{prefix}: rejected"),
        vault::NamedCredentialDeny::HostPatternMismatch => {
            format!("{prefix}: host pattern mismatch")
        }
        vault::NamedCredentialDeny::UnencryptedDisallowed => {
            format!("{prefix}: unencrypted transport disallowed")
        }
        vault::NamedCredentialDeny::IntegrityMismatch => {
            format!("{prefix}: integrity mismatch")
        }
        vault::NamedCredentialDeny::NotFound => format!("{prefix}: not found"),
        vault::NamedCredentialDeny::VaultLocked => format!("{prefix}: vault locked"),
    }
}
struct Authentication {
    source: sftp::AuthSource,
    focus_prompt: bool,
    host: String,
    username: String,
    instructions: String,
    prompts: Vec<sftp::AuthPrompt>,
    responses: Vec<Zeroizing<String>>,
    answer: mpsc::Sender<Option<Vec<Zeroizing<String>>>>,
    saved_requested: bool,
    vault_unlock_epoch: Option<u64>,
    vault_fetching: bool,
    confirm_username: bool,
}

struct PendingVaultStore {
    key: String,
    label: String,
    secret: Zeroizing<String>,
    is_passphrase: bool,
}

fn auth_vault_key(
    active_profile: Option<&Session>,
    credential_scope: Option<&str>,
    legacy_credential_scope: Option<&str>,
    username: &str,
    vault: &vault::Manager,
) -> Option<String> {
    let profile = active_profile?;
    let mut requested = profile.clone();
    requested.user = username.to_owned();
    let profile_legacy = vault::profile_key(&requested);
    let same_user = username == profile.user;
    if let Some(cid) = profile
        .credential_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        let user_allowed = same_user
            || profile.user.is_empty()
            || vault
                .named_credential(cid)
                .is_some_and(|meta| meta.username.is_empty() || meta.username == username);
        if user_allowed
            && vault
                .can_use_named_credential(cid, &profile.host, true)
                .is_ok()
        {
            let named_key = vault::named_credential_key(cid);
            if vault.has_key(&named_key) {
                return Some(named_key);
            }
        }
    }
    if same_user {
        if let Some(key) = credential_scope.filter(|key| vault.has_key(key)) {
            return Some(key.to_owned());
        }
        if let Some(key) = legacy_credential_scope.filter(|key| vault.has_key(key)) {
            return Some(key.to_owned());
        }
    }
    if vault.has_key(&profile_legacy) {
        return Some(profile_legacy);
    }
    if same_user {
        if let Some(key) = credential_scope {
            return Some(key.to_owned());
        }
    }
    Some(profile_legacy)
}
fn parse_auth_host_port(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (host, tail) = rest.split_once("]:")?;
        let port = tail.parse::<u16>().ok()?;
        return Some((host.trim().to_ascii_lowercase(), port));
    }
    let (host, port_str) = trimmed.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    Some((host.trim().trim_matches(['[', ']']).to_ascii_lowercase(), port))
}

fn auth_host_matches_profile(auth_host: &str, profile: &Session, ftp_mode: bool) -> bool {
    if auth_host == format!("{}:{}", profile.host, profile.port) {
        return true;
    }
    let Some((auth_h, auth_p)) = parse_auth_host_port(auth_host) else {
        return false;
    };
    let prof_h = profile.host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    if auth_h == prof_h && auth_p == profile.port {
        return true;
    }
    if !ftp_mode && profile.jump.trim().is_empty() {
        let resolved = crate::ssh_config::lookup(profile.host.trim().trim_matches(['[', ']']));
        let eff_host = resolved
            .hostname
            .as_deref()
            .filter(|h| !h.is_empty() && !h.starts_with('-'))
            .unwrap_or(profile.host.trim())
            .trim()
            .trim_matches(['[', ']'])
            .to_ascii_lowercase();
        let eff_port = if profile.port == 22 || profile.port == 0 {
            resolved.port.filter(|&p| p > 0).unwrap_or(profile.port)
        } else {
            profile.port
        };
        if auth_h == eff_host && auth_p == eff_port {
            return true;
        }
    }
    false
}

fn auth_vault_key_for_host(
    active_profile: Option<&Session>,
    credential_scope: Option<&str>,
    legacy_credential_scope: Option<&str>,
    ftp_mode: bool,
    auth_host: &str,
    username: &str,
    vault: &vault::Manager,
) -> Option<String> {
    if let Some(profile) = active_profile {
        if auth_host_matches_profile(auth_host, profile, ftp_mode) {
            return auth_vault_key(
                Some(profile),
                credential_scope,
                legacy_credential_scope,
                username,
                vault,
            );
        }
    }
    let (host, port_str) = auth_host.rsplit_once(':')?;
    let port = port_str.parse::<u16>().ok()?;
    let hop_profile = Session {
        host: host.trim_matches(['[', ']']).to_owned(),
        port,
        user: username.to_owned(),
        ..Session::default()
    };
    let key = vault::profile_key(&hop_profile);
    vault.has_key(&key).then_some(key)
}

fn resolve_auth_store_target(
    active_profile: Option<&Session>,
    credential_scope: Option<&str>,
    ftp_mode: bool,
    encrypted_transport: bool,
    auth_host: &str,
    username: &str,
    vault: &mut vault::Manager,
) -> Option<(String, String)> {
    if let Some(profile) = active_profile {
        if auth_host_matches_profile(auth_host, profile, ftp_mode) {
            let same_user = username == profile.user;
            if let Some(cid) = profile
                .credential_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                vault.ensure_named_credentials_loaded();
                if let Some(meta) = vault.named_credential(cid).cloned() {
                    let user_allowed = same_user
                        || profile.user.is_empty()
                        || meta.username.is_empty()
                        || meta.username == username;
                    let named_key = vault::named_credential_key(cid);
                    let integrity_ok = !vault.is_unlocked()
                        || (vault.has_key(&named_key)
                            && vault.named_credential_integrity_ok(&meta));
                    if user_allowed
                        && meta.allows_target(&profile.host, encrypted_transport)
                        && integrity_ok
                    {
                        return Some((named_key, meta.label));
                    }
                }
            }
            let label = crate::tr_format!(
                "msg.7b4da790bd535a1c",
                profile.name,
                username,
                profile.host
            );
            if same_user {
                let key = credential_scope
                    .map(str::to_owned)
                    .unwrap_or_else(|| vault::profile_key(profile));
                return Some((key, label));
            }
            let mut requested = profile.clone();
            requested.user = username.to_owned();
            return Some((vault::profile_key(&requested), label));
        }
        if let Some(hop_key) = auth_vault_key_for_host(
            Some(profile),
            credential_scope,
            None,
            ftp_mode,
            auth_host,
            username,
            vault,
        ) {
            return Some((hop_key, format!("{username}@{auth_host}")));
        }
        return None;
    }
    credential_scope.map(|scope| {
        (
            scope.to_owned(),
            crate::i18n::text("msg.e4d9656cf0492122").into(),
        )
    })
}

fn request_auth_vault_secret(
    active_profile: Option<&Session>,
    credential_scope: Option<&str>,
    legacy_credential_scope: Option<&str>,
    ftp_mode: bool,
    encrypted_transport: bool,
    auth_host: &str,
    username: &str,
    vault: &mut vault::Manager,
) -> std::result::Result<bool, vault::NamedCredentialDeny> {
    if let Some(profile) = active_profile {
        let is_target_host = auth_host_matches_profile(auth_host, profile, ftp_mode);
        if is_target_host {
            if let Some(cid) = profile
                .credential_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                let user_allowed = profile.user.is_empty()
                    || username == profile.user
                    || vault
                        .named_credential(cid)
                        .is_some_and(|meta| meta.username.is_empty() || meta.username == username);
                if user_allowed {
                    return vault.request_named_credential(cid, &profile.host, encrypted_transport);
                }
            }
        }
    }
    if let Some(key) = auth_vault_key_for_host(
        active_profile,
        credential_scope,
        legacy_credential_scope,
        ftp_mode,
        auth_host,
        username,
        vault,
    )
    .filter(|k| vault.has_key(k))
    {
        return Ok(vault.request_key(key));
    }
    Ok(false)
}

impl Authentication {
    fn is_retry(&self) -> bool {
        self.instructions
            .contains(crate::i18n::text("msg.80fa428cb9f34ae4"))
            || self
                .instructions
                .contains(crate::i18n::text("msg.bdb4db3b943eb9ef"))
    }

    fn accepts_password(&self) -> bool {
        match self.source {
            sftp::AuthSource::Password => true,
            sftp::AuthSource::SmartCardPin => false,
            sftp::AuthSource::Server | sftp::AuthSource::PrivateKey => {
                self.prompts.len() == 1 && !self.prompts.first().is_some_and(|prompt| prompt.echo)
            }
        }
    }

    fn status_phrase(source: sftp::AuthSource) -> &'static str {
        match source {
            sftp::AuthSource::PrivateKey => "msg.c62ccf52390239df",
            sftp::AuthSource::SmartCardPin => "msg.853118ef35f85fbc",
            sftp::AuthSource::Server | sftp::AuthSource::Password => "msg.44fcf062434a42bc",
        }
    }

    fn matches_profile(&self, profile: &Session) -> bool {
        self.accepts_password()
            && self.host == format!("{}:{}", profile.host, profile.port)
            && self.username == profile.user
    }
}

#[allow(dead_code)]
enum Edit {
    Mkdir(String),
    Rename(String, String),
    Chmod(String, String),
    Remove {
        path: String,
        directory: bool,
        recursive: bool,
    },
}

#[allow(dead_code)]
#[derive(Clone)]
struct FileDrag {
    remote: bool,
    path: PathBuf,
    name: String,
    directory: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkShareLaunchRequest {
    pub name: String,
    pub group: String,
    pub protocol: crate::network_shares::Protocol,
}

pub(in crate::files) fn is_image_file(path: &str) -> bool {
    let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "tif" | "tiff"
    )
}

struct LocalListJob {
    id: u64,
    path: PathBuf,
    root: bool,
    sender: crate::ui_widgets::WakeSender<LocalListing>,
}

struct LocalListQueue {
    latest_root: Option<LocalListJob>,
    sub_jobs: std::collections::VecDeque<LocalListJob>,
    closed: bool,
}

struct LocalListWorker {
    state: std::sync::Mutex<LocalListQueue>,
    condvar: std::sync::Condvar,
    latest_root_id: AtomicU64,
}

struct LocalListWorkerHandle(Arc<LocalListWorker>);

impl Drop for LocalListWorkerHandle {
    fn drop(&mut self) {
        if let Ok(mut queue) = self.0.state.lock() {
            queue.closed = true;
            self.0.condvar.notify_all();
        }
    }
}

fn read_local_directory(path: &Path) -> Result<Vec<LocalEntry>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        let entry_path = entry.path();
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err.into()),
        };
        let link = crate::sftp::local_link_path(&entry_path, &metadata);
        entries.push(LocalEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry_path,
            directory: !link && metadata.is_dir(),
            regular: !link && metadata.is_file(),
            size: metadata.len(),
            modified: metadata
                .modified()
                .ok()
                .and_then(|stamp| stamp.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs()),
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

#[derive(Default)]
struct RemoteEditor {
    visible: bool,
    read_only: bool,
    path: String,
    text: String,
    original: String,
    original_raw: String,
    crlf: bool,
    bom: bool,
    saved_crlf: bool,
    saved_bom: bool,
    generation: u64,
    pending_saved_text: Option<(String, String)>,
    saving: Option<u64>,
    owner_tab: Option<u64>,
    just_saved: bool,
    saved_at: Option<f64>,
    opening: Option<u64>,
    admin: bool,
    admin_attempt_sent: bool,
    admin_error: String,
    admin_account: String,
    password: Zeroizing<String>,
    password_focus: bool,
    confirm_close: bool,
    confirm_exit: bool,
    exit_generation: u64,
    exit_confirmed: bool,
    confirm_save: bool,
    endpoint: Option<Endpoint>,
    tools: crate::text_editor::TextTools,
    reader_mode: crate::text_editor::ReaderMode,
    markdown_view: crate::document_reader::MarkdownView,
    json_view: crate::document_reader::JsonTreeView,
    diff_view: crate::document_reader::UnifiedDiffView,
    pending_markdown_action: Option<crate::document_reader::MarkdownAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveConflictBatchSummary {
    pub batch_id: u64,
    pub action: crate::transfer_stage::ConflictAction,
    pub is_prod: bool,
    pub host_label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalEditUnsyncedStatus {
    Checking,
    AwaitingConfirmation,
    Conflict,
    MissingOnServer,
    Deferred,
    Failed,
    Uploading,
    Reloading,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalEditUnsyncedSummary {
    pub edit_id: u64,
    pub remote_path: String,
    pub local_path: PathBuf,
    pub host_label: String,
    pub is_prod: bool,
    pub endpoint_active: bool,
    pub status: ExternalEditUnsyncedStatus,
    pub error_detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ExternalEditErrorDetail {
    None,
    Phrase(&'static str),
    Raw(String),
}

impl ExternalEditErrorDetail {
    fn display(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Raw(text) => text.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ExternalEditSyncState {
    Synced,
    Checking,
    AwaitingDecision(crate::remote_external_edit::RemoteCheckState),
    Deferred {
        reason: crate::remote_external_edit::RemoteCheckState,
    },
    Uploading,
    Reloading,
    Failed {
        reason: crate::remote_external_edit::RemoteCheckState,
        detail: ExternalEditErrorDetail,
    },
}

struct PendingExternalReload {
    job_id: u64,
    staging_dir: tempfile::TempDir,
    staging_path: PathBuf,
    candidate_stamp: crate::remote_external_edit::FileStamp,
    previous_conflict: ExternalEditConflict,
}

struct PendingExternalReloadPublish {
    rx: mpsc::Receiver<std::result::Result<([u8; 32], u64), String>>,
    candidate_stamp: crate::remote_external_edit::FileStamp,
    previous_conflict: ExternalEditConflict,
}

struct ActiveExternalEdit {
    remote_path: String,
    local_path: PathBuf,
    _temp_dir: Option<tempfile::TempDir>,
    endpoint: Option<Endpoint>,
    profile: Session,
    expected_stamp: crate::remote_external_edit::FileStamp,
    latest_pending: Option<crate::remote_external_edit::UploadCandidate>,
    sync_state: ExternalEditSyncState,
    last_reloaded_sha256: Option<[u8; 32]>,
    in_flight_upload: Option<PendingExternalUpload>,
    post_upload_stat_job: Option<(u64, [u8; 32], u64, String)>,
    reloading: Option<PendingExternalReload>,
    reloading_publish: Option<PendingExternalReloadPublish>,
}

struct PendingExternalDownload {
    edit_id: u64,
    job_id: u64,
    remote_path: String,
    remote_name: String,
    staging_dir: tempfile::TempDir,
    staging_path: PathBuf,
    stamp: crate::remote_external_edit::FileStamp,
    endpoint: Option<Endpoint>,
    profile: Session,
}

struct PreparedExternalTemp {
    edit_id: u64,
    remote_path: String,
    remote_name: String,
    private_dir: tempfile::TempDir,
    private_path: PathBuf,
    initial_sha256: [u8; 32],
    stamp: crate::remote_external_edit::FileStamp,
    endpoint: Option<Endpoint>,
    profile: Session,
}

struct PendingExternalLaunch {
    prepared: PreparedExternalTemp,
    rx: mpsc::Receiver<std::result::Result<crate::remote_external_edit::LaunchOutcome, String>>,
}

struct ExternalEditStatCheck {
    edit_id: u64,
    list_job_id: u64,
    candidate: crate::remote_external_edit::UploadCandidate,
}

struct PendingExternalUpload {
    job_id: u64,
    sha256: [u8; 32],
    local_size: u64,
    remote_path: String,
    exclusive: bool,
}

#[derive(Clone)]
struct ExternalEditConflict {
    edit_id: u64,
    candidate: crate::remote_external_edit::UploadCandidate,
    check_state: crate::remote_external_edit::RemoteCheckState,
    host_label: String,
    prod_header: Option<String>,
    save_as_mode: bool,
    save_as_name: String,
    dialog_error_phrase: Option<&'static str>,
}

struct SftpSudoPromptState {
    password: Zeroizing<String>,
    server_path: String,
    is_prod: bool,
    prod_header: Option<String>,
    prod_confirmed: bool,
    focus: bool,
    error: String,
}

fn normalize_remote_text(raw: &str) -> (String, bool, bool) {
    let (bom, content) = match raw.strip_prefix('\u{FEFF}') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let crlf = content.contains("\r\n")
        && !content
            .as_bytes()
            .windows(2)
            .any(|pair| pair[1] == b'\n' && pair[0] != b'\r')
        && !content.starts_with('\n');
    let normalized = if crlf {
        content.replace("\r\n", "\n")
    } else {
        content.to_owned()
    };
    (normalized, bom, crlf)
}

fn format_remote_text(text: &str, bom: bool, crlf: bool) -> String {
    let body = if crlf {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    };
    if bom {
        let mut out = String::with_capacity(body.len() + 3);
        out.push('\u{FEFF}');
        out.push_str(&body);
        out
    } else {
        body
    }
}

struct SavedRemote {
    connection: Connection,
    profile: Session,
    transport_endpoint: Option<Endpoint>,
    connected: bool,
    compatibility: bool,
    file_protocol: FileProtocol,
    follow_terminal: bool,
    connecting: bool,
    cwd: String,
    entries: Vec<sftp::Entry>,
    latest_list: u64,
    explorer_root: String,
    terminal_path: Option<String>,
    reveal_path: Option<String>,
    panel_view: panel::View,
    created_remote: Vec<panel::RemoteCreate>,
    panel_dialog: Option<panel::Dialog>,
    panel_dialog_owner: Option<egui::ViewportId>,
    panel_search: Option<panel::Search>,
    parked_conflicts: std::collections::VecDeque<crate::transfer_stage::PendingConflict>,
    parked_conflict_dispatches: Vec<PendingConflictDispatch>,
    jobs: Vec<Job>,
    pending_failures: std::collections::HashMap<u64, Arc<anyhow::Error>>,
    challenge: Option<Challenge>,
    authentication: Option<Authentication>,
    tree: std::collections::HashMap<String, Vec<sftp::Entry>>,
    tree_loading: std::collections::HashSet<String>,
    tree_requests: std::collections::HashMap<u64, String>,
    status: FileStatus,
    error: String,
    saved_credentials: bool,
    credential_profile: Option<String>,
    credential_scope: Option<String>,
    legacy_credential_scope: Option<String>,
    pending_vault_store: Option<PendingVaultStore>,
    ready_vault_store: Option<PendingVaultStore>,
    vault_auto_submitted: Option<sftp::AuthSource>,
    vault_auto_rejected_password: bool,
    vault_auto_rejected_passphrase: bool,
    used_named_credential: Option<String>,
    is_openssh_sftp: bool,
    smartcard_touch: Option<String>,
}

pub struct Manager {
    pub pending_reauthentication: Option<(u64, Session, Session, Zeroizing<String>, bool)>,
    pub auth_prefill: Option<(String, Zeroizing<String>)>,
    pub visible: bool,
    pub embedded_in_workspace: bool,
    env_registry: crate::env_labels::Registry,
    commander: Option<panel::Commander>,
    explorer_moves: Option<panel::Commander>,
    connection_epoch: u64,
    external_target: bool,
    external_mode: bool,
    external_transfer_active: bool,
    external_action: Option<(bool, Vec<sftp::Entry>)>,
    ui_namespace: &'static str,
    ftp_mode: bool,
    ftp_encrypted: bool,
    ftp_security: crate::ftp::Security,
    ftp_auth_tls_rejected: bool,
    is_openssh_sftp: bool,
    verify_transfer_checksum: Arc<AtomicBool>,
    credential_scope: Option<String>,
    legacy_credential_scope: Option<String>,
    active_used_named_credential: Option<String>,
    rejected_credential_ids: Vec<String>,
    pending_vault_rejections: Vec<String>,
    pending_initial_path: Option<String>,
    pending_vault_store: Option<PendingVaultStore>,
    ready_vault_store: Option<PendingVaultStore>,
    vault_auto_submitted: Option<sftp::AuthSource>,
    vault_auto_rejected_password: bool,
    vault_auto_rejected_passphrase: bool,
    auth_cancelled_tabs: Vec<u64>,
    panels: panel::State,
    local_editor: crate::text_editor::Editor,
    active_terminal: Option<u64>,
    terminal_passwords: std::collections::HashMap<u64, Zeroizing<String>>,
    native_terminals: std::collections::HashSet<u64>,
    parked: std::collections::HashMap<u64, SavedRemote>,
    editor: RemoteEditor,
    tree: std::collections::HashMap<String, Vec<sftp::Entry>>,
    tree_loading: std::collections::HashSet<String>,
    tree_requests: std::collections::HashMap<u64, String>,
    connection: Option<Connection>,
    connected: bool,
    connecting: bool,
    profile: usize,
    password: String,
    passphrase: String,
    saved_credentials: bool,
    credential_profile: Option<String>,
    active_profile: Option<Session>,
    transport_endpoint: Option<Endpoint>,
    auto_profile: Option<(u64, Endpoint, crate::ssh_options::Browser)>,
    password_offer: Option<(Session, Zeroizing<String>)>,
    login_secret: Option<(String, Zeroizing<String>)>,
    challenge: Option<Challenge>,
    authentication: Option<Authentication>,
    smartcard_touch: Option<String>,
    local_cwd: PathBuf,
    local_edit: String,
    local_entries: Vec<LocalEntry>,
    local_selected: Option<PathBuf>,
    local_send: crate::ui_widgets::WakeSender<LocalListing>,
    local_receive: mpsc::Receiver<LocalListing>,
    local_worker: Option<LocalListWorkerHandle>,
    local_generation: u64,
    local_revision: u64,
    local_loading: bool,
    pending_image_open: Option<PathBuf>,
    remote_cwd: String,
    explorer_root: String,
    recent_directories: crate::ssh_recent::Recent,
    recent_navigation: Option<u64>,
    terminal_path: Option<String>,
    reveal_path: Option<String>,
    remote_edit: String,
    remote_entries: Vec<sftp::Entry>,
    latest_list: u64,
    remote_revision: u64,
    follow_terminal: bool,
    followed: Option<(u64, String)>,
    follow_request: Option<u64>,
    sync_terminal_on_list: Option<(u64, u64)>,
    pending_terminal_cd: Option<(u64, String)>,
    pending_terminal_open: Option<OpenTerminalRequest>,
    conflict_queue: std::collections::VecDeque<crate::transfer_stage::PendingConflict>,
    conflict_policies: std::collections::HashMap<u64, crate::transfer_stage::ConflictBatchPolicy>,
    worker_conflict_tx: mpsc::Sender<WorkerConflictRequest>,
    worker_conflict_rx: mpsc::Receiver<WorkerConflictRequest>,
    next_conflict_id: Arc<AtomicU64>,
    next_conflict_batch: u64,
    pending_conflict_dispatches: Vec<PendingConflictDispatch>,
    pending_host_metrics: Vec<(u64, crate::terminal_io::HostMetrics)>,
    next_job: u64,
    jobs: Vec<Job>,
    journal: Option<Journal>,
    journal_warning: String,
    journal_warning_detail: Option<(bool, String)>,
    transfer_options: Options,
    file_protocol: FileProtocol,
    compatibility: bool,
    edit: Option<Edit>,
    error: String,
    error_phrase: Option<(&'static str, String)>,
    error_detail: Option<(String, FileError)>,
    pending_failures: std::collections::HashMap<u64, Arc<anyhow::Error>>,
    pending_connection_failure: Option<Arc<anyhow::Error>>,
    pending_connection_errors: Vec<(crate::connection_error_log::Protocol, String, String, String, bool)>,
    pending_notice: Option<(sftp::NoticeKind, Arc<anyhow::Error>, String)>,
    pending_resolved_connect_method: Option<(Session, crate::ssh_options::ConnectMethod)>,
    status: FileStatus,
    external_edit_watcher: crate::remote_external_edit::BackgroundEditWatcher,
    external_edit_next_id: u64,
    external_edits: std::collections::HashMap<u64, ActiveExternalEdit>,
    external_edit_downloads: Vec<PendingExternalDownload>,
    external_edit_prepares: Vec<mpsc::Receiver<std::result::Result<PreparedExternalTemp, String>>>,
    external_edit_launches: Vec<PendingExternalLaunch>,
    external_edit_stat_checks: Vec<ExternalEditStatCheck>,
    external_edit_conflicts: std::collections::VecDeque<ExternalEditConflict>,
    external_edit_rechecks: Vec<(u64, mpsc::Receiver<std::result::Result<([u8; 32], u64), String>>)>,
    external_edit_copy_results: Vec<mpsc::Receiver<std::result::Result<PathBuf, String>>>,
    exclusive_upload_jobs: Arc<std::sync::Mutex<std::collections::HashSet<u64>>>,
    keep_awake: Option<crate::transfer_keepawake::KeepAwakeGuard>,
    tar_capabilities: Arc<crate::sftp_tar_stream::TarCapabilityCache>,
    remote_hardlink_caps: Arc<std::sync::Mutex<Vec<(Endpoint, bool)>>>,
    hardlink_results: Vec<mpsc::Receiver<Result<String>>>,
    shell_cwd_mapper: crate::sftp_shell_adapter::ShellCwdMapper,
    sftp_root_prefix: Option<String>,
    sftp_sudo_prompt: Option<SftpSudoPromptState>,
    sftp_sudo_lease: Option<crate::sftp_shell_adapter::SftpSudoLease>,
    sftp_sudo_probe: Option<mpsc::Receiver<std::result::Result<(), crate::sftp_shell_adapter::SudoStderrEvent>>>,
    
}

#[derive(Default)]
enum FileStatus {
    #[default]
    Empty,
    Phrase(&'static str),
    Connected(&'static str),
    SavedPath(String),
    External(String),
    Notice(sftp::NoticeKind, Arc<anyhow::Error>),
}

#[cfg_attr(not(test), allow(dead_code))]
enum FileError {
    QueueSave(String),
    QueueAdd(String),
    #[cfg_attr(not(test), allow(dead_code))]
    TransferSettings(String),
    LocalDirectory(String),
    LocalOperation(anyhow::Error),
    RemoteOperation(Arc<anyhow::Error>),
}
impl FileError {
    fn display(&self) -> String {
        match self {
            Self::QueueSave(error) => crate::tr_format!("msg.f98f11e90eb9f545", error = error),
            Self::QueueAdd(e) => crate::tr_format!("msg.5f75c3cb12863641", e = e),
            Self::TransferSettings(error) => {
                crate::tr_format!("msg.858e823ad41fcb6b", error = error)
            }
            Self::LocalDirectory(error) => crate::tr_format!("msg.b9aac4263a50e6b5", error = error),
            Self::LocalOperation(error) => format!("{error:#}"),
            Self::RemoteOperation(error) => format!("{error:#}"),
        }
    }
}

impl FileStatus {
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Connected(protocol) => {
                crate::tr_format!("msg.2bd87be10c728366", protocol = protocol)
            }
            Self::SavedPath(path) => crate::tr_format!("msg.338f3f4526b70333", path = path),
            Self::External(value) => value.clone(),
            Self::Notice(kind, error) => kind.display(error),
        }
    }
}

fn is_local_non_transport_remote_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<crate::file_ops::LocalizedFileError>()
            .is_some_and(|localized| {
                matches!(
                    localized.0,
                    "msg.00cbde2e74dd1cfc"
                        | "msg.efdfb28539c04e04"
                        | "msg.16a549eb1277b86f"
                        | "msg.d815ab723d838080"
                        | "msg.30deccce21ce231a"
                        | "msg.f973d790624e1a63"
                        | "msg.8a84d0fca0ad8a6c"
                        | "msg.dbacfd4ba0355676"
                        | "msg.ed82a130456c56a9"
                        | "msg.5c83977c844334a0"
                        | "msg.1d758251cfa13c78"
                        | "msg.1c9315d9c85cc6fa"
                        | "msg.3253e91a2f498ec7"
                        | "msg.9c2939b961b3a547"
                        | "msg.545c6de56b891d13"
                        | "msg.23a2a9bfcf74c4a1"
                        | "msg.523524b28a56f8af"
                        | "msg.50675c6dc6af8d45"
                        | "msg.a4158a9a7f9da8fc"
                )
            })
    })
}

impl Manager {
    fn clear_file_error(&mut self) {
        self.error.clear();
        self.error_phrase = None;
        self.error_detail = None;
    }
    fn set_file_error_detail(&mut self, detail: FileError) {
        self.error_phrase = None;
        self.error = detail.display();
        self.error_detail = Some((self.error.clone(), detail));
    }
    fn set_file_error_phrase(&mut self, key: &'static str) {
        self.error_detail = None;
        self.error = crate::i18n::text(key).to_owned();
        self.error_phrase = Some((key, self.error.clone()));
    }
    fn display_file_error(&self) -> String {
        self.error_detail
            .as_ref()
            .filter(|(original, _)| *original == self.error)
            .map(|(_, detail)| detail.display())
            .or_else(|| {
                self.error_phrase
                    .as_ref()
                    .filter(|(_, original)| *original == self.error)
                    .map(|(key, _)| crate::i18n::text(key).to_owned())
            })
            .unwrap_or_else(|| self.error.clone())
    }
    pub(in crate::files) fn display_described_file_error(&self) -> String {
        let message = self.display_file_error();
        if message.is_empty() {
            return message;
        }
        if self
            .error_phrase
            .as_ref()
            .is_some_and(|(_, original)| *original == self.error)
        {
            return message;
        }
        let mut remote_detail = false;
        if let Some((_, detail)) = self
            .error_detail
            .as_ref()
            .filter(|(original, _)| *original == self.error)
        {
            match detail {
                FileError::QueueSave(_)
                | FileError::QueueAdd(_)
                | FileError::TransferSettings(_)
                | FileError::LocalDirectory(_)
                | FileError::LocalOperation(_) => return message,
                FileError::RemoteOperation(error) if is_local_non_transport_remote_error(error) => {
                    return message;
                }
                FileError::RemoteOperation(_) => {
                    remote_detail = true;
                }
            }
        }
        if self.active_profile.is_none() && !remote_detail && !self.ftp_mode {
            return message;
        }
        crate::connection_errors::describe(
            if self.ftp_mode { "FTP" } else { "SSH / SFTP" },
            &message,
        )
    }
    
    pub fn new() -> Self {
        let (local_send, local_receive) = mpsc::channel();
        let local_send = crate::ui_widgets::WakeSender::new(local_send);
        let (worker_conflict_tx, worker_conflict_rx) = mpsc::channel();
        let home = directories::BaseDirs::new()
            .map(|b| b.home_dir().to_owned())
            .unwrap_or_else(|| PathBuf::from("."));
        let (journal, saved, journal_warning, journal_warning_detail) = match Journal::open() {
            Ok((journal, saved)) => (Some(journal), saved, String::new(), None),
            Err(error) => (
                None,
                Vec::new(),
                crate::tr_format!("msg.1eb87433fb4e9b53", error = error),
                Some((true, format!("{error:#}"))),
            ),
        };
        let next_job = saved.iter().map(|entry| entry.id).max().unwrap_or(0) + 1;
        let jobs = saved
            .into_iter()
            .map(|entry| {
                let mut job = Job::new(entry.id, entry.label.clone(), true, Some(entry));
                job.state = JobState::Phrase("msg.6cf6cd50d26da919");
                job.finished = true;
                job
            })
            .collect();
        let mut manager = Self {
            error_phrase: None,
            error_detail: None,
            pending_failures: Default::default(),
            pending_connection_failure: None,
            pending_connection_errors: Vec::new(),
            pending_notice: None,
            pending_resolved_connect_method: None,
            journal_warning_detail,
            visible: false,
            embedded_in_workspace: false,
            env_registry: crate::env_labels::Registry::load(),
            commander: None,
            explorer_moves: None,
            pending_reauthentication: None,
            auth_prefill: None,
            connection_epoch: 0,
            external_target: false,
            external_mode: false,
            external_transfer_active: false,
            external_action: None,
            ui_namespace: "files-main",
            ftp_mode: false,
            ftp_encrypted: false,
            ftp_security: crate::ftp::Security::Plain,
            ftp_auth_tls_rejected: false,
            is_openssh_sftp: false,
            verify_transfer_checksum: Arc::new(AtomicBool::new(false)),
            credential_scope: None,
            legacy_credential_scope: None,
            active_used_named_credential: None,
            rejected_credential_ids: Vec::new(),
            pending_vault_rejections: Vec::new(),
            pending_initial_path: None,
            pending_vault_store: None,
            ready_vault_store: None,
            vault_auto_submitted: None,
            vault_auto_rejected_password: false,
            vault_auto_rejected_passphrase: false,
            auth_cancelled_tabs: Vec::new(),
            panels: Default::default(),
            local_editor: crate::text_editor::Editor::for_files(),
            active_terminal: None,
            terminal_passwords: Default::default(),
            native_terminals: Default::default(),
            parked: Default::default(),
            editor: RemoteEditor::default(),
            tree: Default::default(),
            tree_loading: Default::default(),
            tree_requests: Default::default(),
            connection: None,
            connected: false,
            connecting: false,
            profile: 0,
            password: String::new(),
            passphrase: String::new(),
            saved_credentials: false,
            credential_profile: None,
            active_profile: None,
            transport_endpoint: None,
            auto_profile: None,
            password_offer: None,
            login_secret: None,
            challenge: None,
            authentication: None,
            smartcard_touch: None,
            local_edit: home.to_string_lossy().into_owned(),
            local_cwd: home.clone(),
            local_entries: Vec::new(),
            local_selected: None,
            local_send,
            local_receive,
            local_worker: None,
            local_generation: 0,
            local_revision: 0,
            local_loading: false,
            pending_image_open: None,
            remote_cwd: String::new(),
            recent_directories: crate::ssh_recent::Recent::default(),
            recent_navigation: None,
            explorer_root: String::new(),
            terminal_path: None,
            reveal_path: None,
            remote_edit: String::new(),
            remote_entries: Vec::new(),
            latest_list: 0,
            remote_revision: 0,
            follow_terminal: true,
            followed: None,
            follow_request: None,
            sync_terminal_on_list: None,
            pending_terminal_cd: None,
            pending_terminal_open: None,
            conflict_queue: std::collections::VecDeque::new(),
            conflict_policies: std::collections::HashMap::new(),
            worker_conflict_tx,
            worker_conflict_rx,
            next_conflict_id: Arc::new(AtomicU64::new(1)),
            next_conflict_batch: 1,
            pending_conflict_dispatches: Vec::new(),
            pending_host_metrics: Vec::new(),
            next_job,
            jobs,
            journal,
            journal_warning,
            transfer_options: Options::default(),
            file_protocol: FileProtocol::default(),
            compatibility: false,
            edit: None,
            error: String::new(),
            status: FileStatus::Phrase("msg.09caf6618138041e"),
            external_edit_watcher: crate::remote_external_edit::BackgroundEditWatcher::new(),
            external_edit_next_id: 1,
            external_edits: std::collections::HashMap::new(),
            external_edit_downloads: Vec::new(),
            external_edit_prepares: Vec::new(),
            external_edit_launches: Vec::new(),
            external_edit_stat_checks: Vec::new(),
            external_edit_conflicts: std::collections::VecDeque::new(),
            external_edit_rechecks: Vec::new(),
            external_edit_copy_results: Vec::new(),
            exclusive_upload_jobs: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
            keep_awake: None,
            tar_capabilities: Arc::new(crate::sftp_tar_stream::TarCapabilityCache::new()),
            remote_hardlink_caps: Arc::new(std::sync::Mutex::new(Vec::new())),
            hardlink_results: Vec::new(),
            shell_cwd_mapper: crate::sftp_shell_adapter::ShellCwdMapper::new(None, "/"),
            sftp_root_prefix: None,
            sftp_sudo_prompt: None,
            sftp_sudo_lease: None,
            sftp_sudo_probe: None,
            
        };
        manager.local_list(home);
        manager
    }

    fn ssh_browser_policy_block_key(profile: &Session) -> Option<&'static str> {
        let policy = crate::enterprise_policy::current();
        if !policy.allow_ssh {
            return Some("msg.c1412715ab2ece66");
        }
        if !profile.options.sftp_browser_enabled() {
            return None;
        }
        match profile.options.browser {
            crate::ssh_options::Browser::Disabled => None,
            crate::ssh_options::Browser::Scp if !policy.allow_scp => Some("msg.596ebff47c93b467"),
            crate::ssh_options::Browser::Sftp if !policy.allow_sftp => Some("msg.596ebff47c93b467"),
            _ => None,
        }
    }

    pub(in crate::files) fn make_sftp_conflict_context_for(
        &self,
        profile: &Session,
        is_prod: bool,
        owner_tab: Option<u64>,
    ) -> Arc<sftp::SftpConflictContext> {
        sftp::SftpConflictContext::new(
            self.worker_conflict_tx.clone(),
            Arc::clone(&self.next_conflict_id),
            profile.host.clone(),
            is_prod,
            owner_tab,
            Some(Endpoint::from_profile(profile)),
        )
    }

    pub(in crate::files) fn make_sftp_conflict_context(
        &self,
        profile: &Session,
        is_prod: bool,
    ) -> Arc<sftp::SftpConflictContext> {
        self.make_sftp_conflict_context_for(profile, is_prod, self.active_terminal)
    }

    fn park_workspace(&mut self) {
        
        self.connection_epoch = self.connection_epoch.wrapping_add(1);
        if let Some(id) = self.active_terminal.take() {
            let mut parked_conflicts = std::collections::VecDeque::new();
            let mut remaining_conflicts = std::collections::VecDeque::new();
            while let Some(pending) = self.conflict_queue.pop_front() {
                if pending.owner_tab == Some(id) {
                    parked_conflicts.push_back(pending);
                } else {
                    remaining_conflicts.push_back(pending);
                }
            }
            self.conflict_queue = remaining_conflicts;

            let mut parked_conflict_dispatches = Vec::new();
            let mut remaining_dispatches = Vec::new();
            for item in std::mem::take(&mut self.pending_conflict_dispatches) {
                let item_tab = match &item {
                    PendingConflictDispatch::Upload { owner_tab, .. }
                    | PendingConflictDispatch::Download { owner_tab, .. } => *owner_tab,
                };
                if item_tab == Some(id) {
                    parked_conflict_dispatches.push(item);
                } else {
                    remaining_dispatches.push(item);
                }
            }
            self.pending_conflict_dispatches = remaining_dispatches;

            if let (Some(connection), Some(profile)) =
                (self.connection.take(), self.active_profile.take())
            {
                let parked_jobs: Vec<Job> = self
                    .jobs
                    .extract_if(.., |job| !job.finished || job.retry.is_none())
                    .collect();
                self.parked.insert(
                    id,
                    SavedRemote {
                        connection,
                        profile,
                        transport_endpoint: self.transport_endpoint.take(),
                        connected: self.connected,
                        compatibility: self.compatibility,
                        file_protocol: self.file_protocol,
                        follow_terminal: self.follow_terminal,
                        connecting: self.connecting,
                        cwd: std::mem::take(&mut self.remote_cwd),
                        explorer_root: std::mem::take(&mut self.explorer_root),
                        terminal_path: self.terminal_path.take(),
                        reveal_path: self.reveal_path.take(),
                        panel_view: self.panels.take_remote(),
                        created_remote: std::mem::take(&mut self.panels.created_remote),
                        panel_dialog: self.panels.dialog.take(),
                        panel_dialog_owner: self.panels.dialog_owner.take(),
                        panel_search: self.panels.search.take(),
                        parked_conflicts,
                        parked_conflict_dispatches,
                        jobs: parked_jobs,
                        pending_failures: std::mem::take(&mut self.pending_failures),
                        entries: std::mem::take(&mut self.remote_entries),
                        latest_list: self.latest_list,
                        challenge: self.challenge.take(),
                        authentication: self.authentication.take(),
                        tree: std::mem::take(&mut self.tree),
                        tree_loading: std::mem::take(&mut self.tree_loading),
                        tree_requests: std::mem::take(&mut self.tree_requests),
                        status: std::mem::take(&mut self.status),
                        error: std::mem::take(&mut self.error),
                        saved_credentials: self.saved_credentials,
                        credential_profile: self.credential_profile.take(),
                        credential_scope: self.credential_scope.take(),
                        legacy_credential_scope: self.legacy_credential_scope.take(),
                        pending_vault_store: self.pending_vault_store.take(),
                        ready_vault_store: self.ready_vault_store.take(),
                        vault_auto_submitted: self.vault_auto_submitted.take(),
                        vault_auto_rejected_password: self.vault_auto_rejected_password,
                        vault_auto_rejected_passphrase: self.vault_auto_rejected_passphrase,
                        used_named_credential: self.active_used_named_credential.take(),
                        is_openssh_sftp: self.is_openssh_sftp,
                        smartcard_touch: self.smartcard_touch.take(),
                    },
                );
            } else {
                for mut pending in parked_conflicts {
                    pending.cancel();
                }
            }
        } else if self.connection.is_some() {
            self.disconnect();
        }
        self.connected = false;
        self.is_openssh_sftp = false;
        self.active_used_named_credential = None;
        self.transport_endpoint = None;
        self.connecting = false;
        self.latest_list = 0;
        self.remote_cwd.clear();
        self.explorer_root.clear();
        self.terminal_path = None;
        self.reveal_path = None;
        self.remote_edit.clear();
        self.remote_entries.clear();
        self.followed = None;
        self.follow_request = None;
        self.sync_terminal_on_list = None;
        self.pending_terminal_cd = None;
        self.editor.password.zeroize();
        self.saved_credentials = false;
        self.credential_profile = None;
        self.credential_scope = None;
        self.legacy_credential_scope = None;
        self.pending_vault_store = None;
        self.ready_vault_store = None;
        self.vault_auto_submitted = None;
        self.vault_auto_rejected_password = false;
        self.vault_auto_rejected_passphrase = false;
        self.smartcard_touch = None;
    }

    pub fn ssh_terminal(
        &mut self,
        profile: Session,
        socket: Option<&Path>,
    ) -> Result<crate::terminal::Terminal> {
        let password = self.login_password(&profile);
        let allow_openssh_fallback = profile.can_auto_fallback_to_openssh();
        self.start_ssh_terminal_with_options(profile, socket, password, allow_openssh_fallback)
    }

    pub fn ssh_terminal_with_options(
        &mut self,
        profile: Session,
        socket: Option<&Path>,
        explicit_password: Option<Zeroizing<String>>,
        allow_openssh_fallback: bool,
    ) -> Result<crate::terminal::Terminal> {
        let password = explicit_password.unwrap_or_else(|| self.login_password(&profile));
        self.start_ssh_terminal_with_options(profile, socket, password, allow_openssh_fallback)
    }

    pub(crate) fn terminal_scan_client(
        &self,
        tab_id: u64,
        profile: &Session,
    ) -> Option<sftp::live_scan::Client> {
        let connection = if self.active_terminal == Some(tab_id) {
            self.connection.as_ref()?
        } else {
            &self.parked.get(&tab_id)?.connection
        };
        connection.scan_client(profile)
    }

    pub fn terminal_password(&self, tab_id: u64) -> Option<Zeroizing<String>> {
        self.terminal_passwords.get(&tab_id).cloned()
    }

    pub fn set_terminal_password(&mut self, tab_id: u64, password: Zeroizing<String>) {
        if !password.is_empty() {
            self.terminal_passwords.insert(tab_id, password);
        }
    }

    pub fn parked_needs_attention(&self, tab_id: u64) -> bool {
        self.parked
            .get(&tab_id)
            .is_some_and(|saved| saved.challenge.is_some() || saved.authentication.is_some())
    }

    pub fn take_auth_cancelled_tabs(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.auth_cancelled_tabs)
    }

    pub fn collect_errors(&mut self, journal: &mut crate::connection_error_log::Journal) {
        for (protocol, name, endpoint, details, is_error) in self.pending_connection_errors.drain(..) {
            if is_error {
                journal.record(protocol, &name, &endpoint, &details);
            } else {
                journal.record_raw(protocol, &name, &endpoint, &details);
            }
        }
        if let Some(commander) = &mut self.commander {
            commander.collect_errors(journal);
        }
    }

    fn connection_log_identity(&self) -> (crate::connection_error_log::Protocol, String, String) {
        let protocol = if self.ftp_mode {
            crate::connection_error_log::Protocol::Ftp
        } else if self
            .active_terminal
            .is_some_and(|tab| self.native_terminals.contains(&tab))
        {
            crate::connection_error_log::Protocol::Ssh
        } else {
            crate::connection_error_log::Protocol::Sftp
        };
        let (name, endpoint) = self
            .active_profile
            .as_ref()
            .map(|p| {
                (
                    p.name.clone(),
                    format!("{}@{}:{}", p.user, p.host, p.port),
                )
            })
            .unwrap_or_else(|| (String::new(), String::new()));
        (protocol, name, endpoint)
    }

    pub(in crate::files) fn push_connection_log(&mut self, is_error: bool, details: String) {
        if details.trim().is_empty() {
            return;
        }
        let (protocol, name, endpoint) = self.connection_log_identity();
        self.pending_connection_errors
            .push((protocol, name, endpoint, details, is_error));
    }

    pub fn duplicate_native_ssh(
        &mut self,
        source: u64,
        profile: Session,
        socket: Option<&Path>,
    ) -> Option<Result<crate::terminal::Terminal>> {
        let password = self.terminal_passwords.get(&source)?.clone();
        let allow_openssh_fallback = profile.can_auto_fallback_to_openssh();
        let result = self.start_ssh_terminal_with_options(
            profile,
            socket,
            password.clone(),
            allow_openssh_fallback,
        );
        if let Ok(terminal) = &result {
            self.terminal_passwords.insert(terminal.id, password);
        }
        Some(result)
    }

    fn start_ssh_terminal_with_options(
        &mut self,
        profile: Session,
        socket: Option<&Path>,
        password: Zeroizing<String>,
        allow_openssh_fallback: bool,
    ) -> Result<crate::terminal::Terminal> {
        let policy = crate::enterprise_policy::current();
        if !policy.allow_ssh {
            bail!(crate::i18n::text("msg.c1412715ab2ece66"));
        }
        profile.validate_endpoint()?;
        let mut terminal_profile = profile.clone();
        if profile.separate_explorer() || Self::ssh_browser_policy_block_key(&profile).is_some() {
            terminal_profile.options.browser = crate::ssh_options::Browser::Disabled;
        }
        let (terminal_io, pending_port) = sftp::new_workspace_terminal_channel();
        let mut terminal = crate::terminal::Terminal::from_io(profile.name.clone(), terminal_io, None);
        let tab_id = terminal.id;
        let is_prod = self.is_profile_prod(&profile);
        let conflict_ctx =
            Some(self.make_sftp_conflict_context_for(&terminal_profile, is_prod, Some(tab_id)));
        let connection = Connection::workspace_with_port_and_conflicts(
            terminal_profile,
            socket.map(Path::to_owned),
            password,
            allow_openssh_fallback,
            conflict_ctx,
            pending_port,
        );
        terminal.set_encoding(profile.encoding)?;
        terminal.track_ssh_directory(profile.clone());
        self.park_workspace();
        self.native_terminals.insert(tab_id);
        self.active_terminal = Some(tab_id);
        self.connection = Some(connection);
        self.transport_endpoint = Some(Endpoint::from_profile(&profile));
        self.configure_ssh_browser(&profile);
        self.credential_scope = Some(vault::profile_key(&profile));
        self.legacy_credential_scope = None;
        self.vault_auto_submitted = None;
        self.vault_auto_rejected_password = false;
        self.vault_auto_rejected_passphrase = false;
        self.active_profile = Some(profile);
        self.connecting = true;
        self.status = FileStatus::Phrase("msg.32a0382277defca4");
        self.error.clear();
        self.push_connection_log(false, "Connecting SSH session".into());
        Ok(terminal)
    }

    pub fn retain_ssh(&mut self, tabs: &[u64]) {
        self.parked.retain(|id, _| tabs.contains(id));
        self.native_terminals.retain(|id| tabs.contains(id));
        self.terminal_passwords.retain(|id, _| tabs.contains(id));
        let mut kept_conflicts = std::collections::VecDeque::new();
        while let Some(mut pending) = self.conflict_queue.pop_front() {
            if pending.owner_tab.is_some_and(|id| !tabs.contains(&id)) {
                pending.cancel();
            } else {
                kept_conflicts.push_back(pending);
            }
        }
        self.conflict_queue = kept_conflicts;
        self.pending_conflict_dispatches.retain(|item| {
            let owner = match item {
                PendingConflictDispatch::Upload { owner_tab, .. }
                | PendingConflictDispatch::Download { owner_tab, .. } => *owner_tab,
            };
            owner.is_none_or(|id| tabs.contains(&id))
        });
        if self.editor.owner_tab.is_some_and(|tab| !tabs.contains(&tab)) {
            if self.editor.saving.is_some() || self.editor.opening.is_some() {
                self.editor.saving = None;
                self.editor.opening = None;
                self.editor.pending_saved_text = None;
                self.editor.admin = false;
                self.editor.admin_attempt_sent = false;
                self.editor.admin_error.clear();
                self.editor.confirm_save = false;
                self.set_file_error_phrase("msg.f60fc92b2f4245b3");
            }
            self.editor.owner_tab = None;
        }
        if self.active_terminal.is_some_and(|id| !tabs.contains(&id)) {
            self.disconnect();
        }
    }

    pub(super) fn has_unsaved_editor_work(&self) -> bool {
        self.editor.saving.is_some()
            || self.editor.opening.is_some()
            || self.editor.text != self.editor.original
            || self.local_editor.has_unsaved_work()
    }

    fn restore_parked_workspace(&mut self, tab: u64) -> bool {
        let Some(saved) = self.parked.remove(&tab) else {
            return false;
        };
        self.connection = Some(saved.connection);
        self.transport_endpoint = saved.transport_endpoint;
        self.credential_scope = saved
            .credential_scope
            .or_else(|| Some(vault::profile_key(&saved.profile)));
        self.legacy_credential_scope = saved.legacy_credential_scope;
        self.pending_vault_store = saved.pending_vault_store;
        self.ready_vault_store = saved.ready_vault_store;
        self.vault_auto_submitted = saved.vault_auto_submitted;
        self.vault_auto_rejected_password = saved.vault_auto_rejected_password;
        self.vault_auto_rejected_passphrase = saved.vault_auto_rejected_passphrase;
        self.active_profile = Some(saved.profile);
        self.connected = saved.connected;
        self.compatibility = saved.compatibility;
        self.file_protocol = saved.file_protocol;
        self.follow_terminal = saved.follow_terminal;
        self.connecting = saved.connecting;
        self.remote_cwd = saved.cwd;
        self.explorer_root = saved.explorer_root;
        self.terminal_path = saved.terminal_path;
        self.reveal_path = saved.reveal_path;
        self.panels.remote = saved.panel_view;
        self.panels.created_remote = saved.created_remote;
        self.panels.dialog = saved.panel_dialog;
        self.panels.dialog_owner = saved.panel_dialog_owner;
        self.panels.search = saved.panel_search;
        for item in saved.parked_conflicts {
            self.conflict_queue.push_back(item);
        }
        self.pending_conflict_dispatches
            .extend(saved.parked_conflict_dispatches);
        self.jobs.extend(saved.jobs);
        self.pending_failures.extend(saved.pending_failures);
        self.remote_edit = self.remote_cwd.clone();
        self.remote_entries = saved.entries;
        self.latest_list = saved.latest_list;
        self.challenge = saved.challenge;
        self.authentication = saved.authentication;
        self.smartcard_touch = saved.smartcard_touch;
        self.tree = saved.tree;
        self.tree_loading = saved.tree_loading;
        self.tree_requests = saved.tree_requests;
        self.status = saved.status;
        self.error = saved.error;
        self.saved_credentials = saved.saved_credentials;
        self.credential_profile = saved.credential_profile;
        self.active_used_named_credential = saved.used_named_credential;
        self.is_openssh_sftp = saved.is_openssh_sftp;
        true
    }

    pub fn open_remote_file_in_editor(&mut self, tab_id: u64, remote_path: &str) -> bool {
        let path = remote_path.trim();
        if path.is_empty()
            || path.ends_with('/')
            || path.contains('\0')
            || path.chars().any(char::is_control)
            || path.split(['/', '\\']).any(|segment| segment.trim() == "..")
        {
            return false;
        }
        if self.active_terminal != Some(tab_id) {
            if !self.parked.contains_key(&tab_id) {
                return false;
            }
            self.park_workspace();
            self.active_terminal = Some(tab_id);
            if !self.restore_parked_workspace(tab_id) {
                return false;
            }
        }
        if !self.connected || self.connection.is_none() {
            return false;
        }
        let parent = remote_parent(path);
        self.explorer_root = parent.clone();
        self.panels.remote.address = parent.clone();
        self.reveal_path = Some(parent.clone());
        if self.remote_cwd != parent {
            self.remote_list(parent);
        }
        let before_opening = self.editor.opening;
        self.file_action(path.to_owned(), 0);
        self.editor.opening.is_some() && self.editor.opening != before_opening
    }

    pub fn ensure_ssh(
        &mut self,
        tab: u64,
        profile: &Session,
        profiles: &[Session],
        socket: Option<&Path>,
        attach_explorer: bool,
    ) {
        let separate_native_explorer =
            self.native_terminals.contains(&tab) && attach_explorer && profile.separate_explorer();
        let use_native_slot = self.native_terminals.contains(&tab) && !separate_native_explorer;
        let parked_matches_target = self.parked.get(&tab).is_some_and(|saved| {
            !separate_native_explorer
                || saved.transport_endpoint.as_ref()
                    == Some(&Endpoint::from_profile(profile.explorer_profile().as_ref()))
        });
        if use_native_slot || parked_matches_target {
            if self.active_terminal == Some(tab) {
                return;
            }
            self.park_workspace();
            self.active_terminal = Some(tab);
            if !self.restore_parked_workspace(tab) {
                self.status = FileStatus::Phrase("msg.6f75f67d1a4cc4cb");
            }
            return;
        }
        if !profile.options.sftp_browser_enabled() {
            return;
        }
        if let Some(block_key) = Self::ssh_browser_policy_block_key(profile) {
            if self.active_terminal == Some(tab) && self.connection.is_none() {
                return;
            }
            if self.active_terminal.is_some_and(|active| active != tab) {
                self.park_workspace();
            } else if self.connection.is_some() {
                self.disconnect();
            }
            self.active_terminal = Some(tab);
            self.active_profile = Some(profile.clone());
            self.credential_scope = Some(vault::profile_key(profile));
            self.legacy_credential_scope = None;
            self.transport_endpoint = Some(Endpoint::from_profile(profile));
            self.connected = false;
            self.connecting = false;
            self.status = FileStatus::Phrase(block_key);
            self.set_file_error_phrase(block_key);
            return;
        }
        if profile.vault_certificate.is_some() {
            if self.active_terminal == Some(tab) {
                return;
            }
            if self.active_terminal.is_some() {
                self.park_workspace();
            } else if self.connection.is_some() {
                self.disconnect();
            }
            self.active_terminal = Some(tab);
            self.active_profile = Some(profile.clone());
            self.credential_scope = Some(vault::profile_key(profile));
            self.legacy_credential_scope = None;
            self.transport_endpoint = Some(Endpoint::from_profile(profile));
            self.connected = false;
            self.connecting = false;
            self.status = FileStatus::Phrase("msg.4a4d396ebc14c5de");
            return;
        }
        let session_scope = vault::profile_key(profile);
        let needs_openssh_sftp = profile_needs_openssh_sftp(profile);
        if needs_openssh_sftp {
            let explorer_profile = profile.explorer_profile();
            let endpoint = Endpoint::from_profile(explorer_profile.as_ref());
            if self.active_terminal == Some(tab)
                && self.active_endpoint().as_ref() == Some(&endpoint)
                && self.connection.is_some()
                && self.is_openssh_sftp
                && self.active_profile.as_ref().is_some_and(|active| {
                    active.options.browser == explorer_profile.options.browser
                })
            {
                return;
            }
            if self.connection.is_none()
                && self.auto_profile.as_ref().is_some_and(
                    |(last_tab, last_endpoint, last_browser)| {
                        *last_tab == tab
                            && *last_endpoint == endpoint
                            && *last_browser == explorer_profile.options.browser
                    },
                )
            {
                return;
            }
            if self.active_terminal.is_some_and(|active| active != tab) {
                self.park_workspace();
            } else if self.connection.is_some() {
                self.disconnect();
            }
            self.active_terminal = Some(tab);
            self.active_profile = Some(explorer_profile.as_ref().clone());
            self.credential_scope = Some(session_scope);
            self.legacy_credential_scope = None;
            self.vault_auto_submitted = None;
            self.vault_auto_rejected_password = false;
            self.vault_auto_rejected_passphrase = false;
            self.transport_endpoint = Some(endpoint.clone());
            self.auto_profile = Some((tab, endpoint, explorer_profile.options.browser));
            self.configure_ssh_browser(explorer_profile.as_ref());
            self.clear_file_error();
            let password = self.login_password(explorer_profile.as_ref());
            let is_prod = self.is_profile_prod(explorer_profile.as_ref());
            self.connection = Some(self.start_openssh_sftp_for_tab(
                explorer_profile.into_owned(),
                password,
                Zeroizing::new(String::new()),
                is_prod,
                Some(tab),
            ));
            self.is_openssh_sftp = true;
            self.connected = false;
            self.connecting = true;
            self.status = FileStatus::Phrase("msg.4728c8072e97f02e");
            return;
        }
        let profile = profile.explorer_profile();
        let endpoint = Endpoint::from_profile(profile.as_ref());
        if self.active_terminal == Some(tab)
            && self.active_endpoint().as_ref() == Some(&endpoint)
            && self.active_profile.as_ref().is_some_and(|active| {
                active.options.browser == profile.options.browser
            })
        {
            return;
        }
        if self.active_terminal.is_some_and(|active| {
            active != tab && !self.native_terminals.contains(&active)
        }) && self.active_endpoint().as_ref() == Some(&endpoint)
            && self.active_profile.as_ref().is_some_and(|active| {
                active.options.browser == profile.options.browser
            })
        {
            self.active_terminal = Some(tab);
            self.auto_profile = Some((tab, endpoint, profile.options.browser));
            return;
        }
        if self.active_terminal.is_some_and(|active| self.native_terminals.contains(&active)) {
            self.park_workspace();
        }
        if self.connection.is_none()
            && self.auto_profile.as_ref().is_some_and(|(last_tab, last_endpoint, last_browser)| {
                *last_tab == tab && *last_endpoint == endpoint && *last_browser == profile.options.browser
            })
        {
            return;
        }
        self.disconnect();
        self.profile = profiles
            .iter()
            .position(|item| Endpoint::from_profile(item.explorer_profile().as_ref()) == endpoint)
            .unwrap_or(self.profile);
        self.active_terminal = Some(tab);
        self.active_profile = Some(profile.as_ref().clone());
        self.credential_scope = Some(session_scope);
        self.legacy_credential_scope = None;
        self.vault_auto_submitted = None;
        self.vault_auto_rejected_password = false;
        self.vault_auto_rejected_passphrase = false;
        self.transport_endpoint = Some(endpoint.clone());
        self.auto_profile = Some((tab, endpoint, profile.options.browser));
        self.configure_ssh_browser(profile.as_ref());
        let password = self.login_password(profile.as_ref());
        let is_prod = self.is_profile_prod(profile.as_ref());
        let conflict_ctx =
            Some(self.make_sftp_conflict_context_for(profile.as_ref(), is_prod, Some(tab)));
        self.connection = Some(Connection::start_with_metrics_and_conflicts(
            profile.into_owned(),
            password,
            Zeroizing::new(String::new()),
            self.compatibility,
            socket.map(Path::to_owned),
            true,
            conflict_ctx,
        ));
        self.connecting = true;
        self.status = FileStatus::Phrase("msg.4728c8072e97f02e");
    }

    fn configure_ssh_browser(&mut self, profile: &Session) {
        self.compatibility = profile.options.browser == crate::ssh_options::Browser::Scp;
        self.file_protocol = if self.compatibility {
            FileProtocol::ScpCompatibility
        } else {
            FileProtocol::Sftp
        };
        self.follow_terminal = profile.options.follow_directory;
    }

    fn file_action(&mut self, path: String, action: u8) {
        if action == 0 {
            if self.editor.saving.is_some()
                || self.editor.opening.is_some()
                || self.editor.text != self.editor.original
            {
                self.editor.visible = true;
                self.set_file_error_phrase("msg.04dff64be0bf34e8");
                return;
            }
            self.editor.opening = self.queue(
                Operation::ReadText(path),
                crate::i18n::text("msg.ef75cabd4f4e0cc8").into(),
                false,
            );
            if self.editor.opening.is_some() {
                self.editor.owner_tab = self.active_terminal;
            }
        } else if action == 3 {
            if let Some(entry) = self
                .remote_entries
                .iter()
                .find(|entry| entry.path == path)
                .or_else(|| {
                    self.tree
                        .values()
                        .flatten()
                        .find(|entry| entry.path == path)
                })
            {
                self.edit = Some(Edit::Rename(path, entry.name.clone()));
            }
        } else if action == 4 {
            if let Some(entry) = self
                .tree
                .values()
                .flatten()
                .find(|entry| entry.path == path)
            {
                self.edit = Some(Edit::Remove {
                    path,
                    directory: entry.directory,
                    recursive: false,
                });
            }
        } else if action == 5 {
            if let Some(entry) = self
                .tree
                .values()
                .flatten()
                .find(|entry| entry.path == path)
            {
                self.edit = Some(Edit::Chmod(
                    path,
                    format!("{:o}", entry.mode.unwrap_or(0) & 0o7777),
                ));
            }
        } else if action == 6 {
            if let Some(entry) = self
                .tree
                .values()
                .flatten()
                .find(|entry| entry.path == path)
                .cloned()
            {
                if let Ok(local) = local_child(&self.local_cwd, &entry.name) {
                    self.queue(
                        Operation::Download {
                            remote: path,
                            local,
                            directory: entry.directory,
                            options: self.transfer_options,
                            protocol: self.file_protocol,
                        },
                        crate::i18n::text("msg.71720d31ebbf002a").into(),
                        true,
                    );
                }
            }
        } else {
            self.queue(
                Operation::Archive {
                    path,
                    extract: action == 2,
                },
                if action == 2 {
                    crate::i18n::text("msg.9c3d4d800c11b1ce")
                } else {
                    crate::i18n::text("msg.813b17a9db48d4f6")
                }
                .into(),
                true,
            );
        }
    }

    #[allow(dead_code)]
    fn transfer_drag(&mut self, payload: &FileDrag, remote_target: bool) {
        if payload.remote == remote_target {
            return;
        }
        let operation = if remote_target {
            remote_child(&self.remote_cwd, &payload.name).map(|remote| Operation::Upload {
                local: payload.path.clone(),
                remote,
                directory: payload.directory,
                options: self.transfer_options,
                protocol: self.file_protocol,
            })
        } else {
            local_child(&self.local_cwd, &payload.name).map(|local| Operation::Download {
                remote: payload.path.to_string_lossy().into_owned(),
                local,
                directory: payload.directory,
                options: self.transfer_options,
                protocol: self.file_protocol,
            })
        };
        match operation {
            Ok(op) => {
                self.queue(
                    op,
                    crate::tr_format!("msg.49d15c5fbda0a372", payload.name),
                    true,
                );
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    pub fn explorer(&mut self, ui: &mut egui::Ui) {
        if !self.connected {
            ui.horizontal_wrapped(|ui| {
                if self.connecting {
                    ui.spinner();
                }
                ui.add(egui::Label::new(egui::RichText::new(self.status.display()).small()).wrap());
                if self.connection.is_none() && self.auto_profile.is_some()
                    && ui.button(crate::i18n::text("msg.5189135a6110bd31")).clicked()
                {
                    self.auto_profile = None;
                    self.clear_file_error();
                    ui.ctx().request_repaint();
                }
            });
        } else if !self.ftp_mode && self.active_profile.is_some() {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button(crate::i18n::text("msg.d3a69e5a9932a95c"))
                    .clicked()
                {
                    self.open_sftp_sudo_dialog();
                }
            });
        }
        let described = if self.error.is_empty() {
            String::new()
        } else {
            crate::connection_errors::describe("SSH / SFTP", &self.display_file_error())
        };
        crate::ui_widgets::error_notification(ui, &described);
        if panel::error_banner(ui, &described) {
            self.clear_file_error();
        }
        self.show_conflict_card(ui);
        self.show_unsynced_external_edits_bar(ui);
        self.panel_body(ui, panel::Side::Remote, true);
    }

    pub fn switch_tab_to_openssh_sftp(&mut self, tab: u64, profile: &Session) {
        if !profile.options.sftp_browser_enabled()
            || profile.vault_certificate.is_some()
        {
            return;
        }
        if let Some(block_key) = Self::ssh_browser_policy_block_key(profile) {
            if self.active_terminal == Some(tab) {
                self.connected = false;
                self.connecting = false;
                self.status = FileStatus::Phrase(block_key);
                self.set_file_error_phrase(block_key);
            } else if let Some(saved) = self.parked.get_mut(&tab) {
                saved.connected = false;
                saved.connecting = false;
                saved.status = FileStatus::Phrase(block_key);
                saved.error = crate::i18n::text(block_key).to_owned();
            }
            return;
        }
        if self.active_terminal != Some(tab) && !self.parked.contains_key(&tab) {
            return;
        }
        let explorer_profile = profile.explorer_profile();
        let endpoint = Endpoint::from_profile(explorer_profile.as_ref());
        let password = self.login_password(explorer_profile.as_ref());
        let is_prod = self.is_profile_prod(explorer_profile.as_ref());
        let connection = self.start_openssh_sftp_for_tab(
            explorer_profile.as_ref().clone(),
            password,
            Zeroizing::new(String::new()),
            is_prod,
            Some(tab),
        );
        if self.active_terminal == Some(tab) {
            self.connection = Some(connection);
            self.active_profile = Some(explorer_profile.as_ref().clone());
            self.transport_endpoint = Some(endpoint.clone());
            self.auto_profile = Some((tab, endpoint, explorer_profile.options.browser));
            self.configure_ssh_browser(explorer_profile.as_ref());
            self.is_openssh_sftp = true;
            self.connected = false;
            self.connecting = true;
            self.error.clear();
            self.status = FileStatus::Phrase("msg.4728c8072e97f02e");
        } else if let Some(saved) = self.parked.get_mut(&tab) {
            saved.connection = connection;
            saved.profile = explorer_profile.as_ref().clone();
            saved.transport_endpoint = Some(endpoint);
            saved.is_openssh_sftp = true;
            saved.connected = false;
            saved.connecting = true;
            saved.error.clear();
            saved.status = FileStatus::Phrase("msg.4728c8072e97f02e");
        }
    }

    pub fn ensure_ssh_for_detached(&mut self, tab: u64, profile: &Session) {
        if self.active_terminal == Some(tab) || self.parked.contains_key(&tab) {
            return;
        }
        if !profile.options.sftp_browser_enabled()
            || profile.vault_certificate.is_some()
        {
            return;
        }
        if Self::ssh_browser_policy_block_key(profile).is_some() {
            return;
        }
        let explorer_profile = profile.explorer_profile();
        let endpoint = Endpoint::from_profile(explorer_profile.as_ref());
        let password = self.login_password(explorer_profile.as_ref());
        let needs_openssh_sftp = profile_needs_openssh_sftp(explorer_profile.as_ref());
        let compatibility = explorer_profile.options.browser == crate::ssh_options::Browser::Scp;
        let is_prod = self.is_profile_prod(explorer_profile.as_ref());
        let connection = if needs_openssh_sftp {
            self.start_openssh_sftp_for_tab(
                explorer_profile.as_ref().clone(),
                password,
                Zeroizing::new(String::new()),
                is_prod,
                Some(tab),
            )
        } else {
            let conflict_ctx = Some(self.make_sftp_conflict_context_for(
                explorer_profile.as_ref(),
                is_prod,
                Some(tab),
            ));
            Connection::start_with_metrics_and_conflicts(
                explorer_profile.as_ref().clone(),
                password,
                Zeroizing::new(String::new()),
                compatibility,
                None,
                true,
                conflict_ctx,
            )
        };
        self.parked.insert(
            tab,
            SavedRemote {
                connection,
                profile: explorer_profile.as_ref().clone(),
                transport_endpoint: Some(endpoint),
                connected: false,
                compatibility,
                file_protocol: if compatibility {
                    FileProtocol::ScpCompatibility
                } else {
                    FileProtocol::Sftp
                },
                follow_terminal: explorer_profile.options.follow_directory,
                connecting: true,
                cwd: String::new(),
                explorer_root: String::new(),
                terminal_path: None,
                reveal_path: None,
                panel_view: panel::View::default(),
                created_remote: Vec::new(),
                panel_dialog: None,
                panel_dialog_owner: None,
                panel_search: None,
                parked_conflicts: std::collections::VecDeque::new(),
                parked_conflict_dispatches: Vec::new(),
                jobs: Vec::new(),
                pending_failures: std::collections::HashMap::new(),
                entries: Vec::new(),
                latest_list: 0,
                challenge: None,
                authentication: None,
                tree: std::collections::HashMap::new(),
                tree_loading: std::collections::HashSet::new(),
                tree_requests: std::collections::HashMap::new(),
                status: FileStatus::Phrase("msg.4728c8072e97f02e"),
                error: String::new(),
                saved_credentials: false,
                credential_profile: None,
                credential_scope: Some(vault::profile_key(profile)),
                legacy_credential_scope: None,
                pending_vault_store: None,
                ready_vault_store: None,
                vault_auto_submitted: None,
                vault_auto_rejected_password: false,
                vault_auto_rejected_passphrase: false,
                used_named_credential: None,
                is_openssh_sftp: needs_openssh_sftp,
                smartcard_touch: None,
            },
        );
    }

    pub(in crate::files) fn parked_tab_for_panel_endpoint(&self, panel_endpoint: &str) -> Option<u64> {
        let epoch = self.connection_epoch;
        self.parked.iter().find_map(|(&tab, saved)| {
            let ep = saved.transport_endpoint.as_ref()?;
            let serialized = serde_json::to_string(ep).ok()?;
            (format!("{serialized}:{tab}:{epoch}") == panel_endpoint).then_some(tab)
        })
    }

    pub(in crate::files) fn with_parked_explorer_slot<R>(
        &mut self,
        tab: u64,
        work: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        let mut saved = self.parked.remove(&tab)?;
        if saved.explorer_root.is_empty() && !saved.cwd.is_empty() {
            saved.explorer_root = saved.cwd.clone();
        }
        if saved.panel_view.address.is_empty() && !saved.explorer_root.is_empty() {
            saved.panel_view.address = saved.explorer_root.clone();
        }
        if !saved.cwd.is_empty()
            && !saved.tree.contains_key(&saved.cwd)
            && !saved.entries.is_empty()
        {
            saved.tree.insert(saved.cwd.clone(), saved.entries.clone());
        }

        let orig_active_terminal = std::mem::replace(&mut self.active_terminal, Some(tab));
        let orig_connection = std::mem::replace(&mut self.connection, Some(saved.connection));
        let orig_active_profile = std::mem::replace(&mut self.active_profile, Some(saved.profile));
        let orig_transport_endpoint =
            std::mem::replace(&mut self.transport_endpoint, saved.transport_endpoint);
        let orig_connected = std::mem::replace(&mut self.connected, saved.connected);
        let orig_compatibility = std::mem::replace(&mut self.compatibility, saved.compatibility);
        let orig_file_protocol = std::mem::replace(&mut self.file_protocol, saved.file_protocol);
        let orig_follow_terminal =
            std::mem::replace(&mut self.follow_terminal, saved.follow_terminal);
        let orig_connecting = std::mem::replace(&mut self.connecting, saved.connecting);
        let orig_remote_cwd = std::mem::replace(&mut self.remote_cwd, saved.cwd);
        let orig_explorer_root = std::mem::replace(&mut self.explorer_root, saved.explorer_root);
        let orig_terminal_path = std::mem::replace(&mut self.terminal_path, saved.terminal_path);
        let orig_reveal_path = std::mem::replace(&mut self.reveal_path, saved.reveal_path);
        let orig_remote_edit =
            std::mem::replace(&mut self.remote_edit, self.remote_cwd.clone());
        let orig_panel_view = std::mem::replace(&mut self.panels.remote, saved.panel_view);
        let orig_created_remote =
            std::mem::replace(&mut self.panels.created_remote, saved.created_remote);
        let orig_panel_dialog = std::mem::replace(&mut self.panels.dialog, saved.panel_dialog);
        let orig_panel_dialog_owner =
            std::mem::replace(&mut self.panels.dialog_owner, saved.panel_dialog_owner);
        let orig_panel_search = std::mem::replace(&mut self.panels.search, saved.panel_search);
        let orig_conflicts = std::mem::replace(&mut self.conflict_queue, saved.parked_conflicts);
        let orig_dispatches = std::mem::replace(
            &mut self.pending_conflict_dispatches,
            saved.parked_conflict_dispatches,
        );
        let orig_jobs = std::mem::replace(&mut self.jobs, saved.jobs);
        let orig_pending_failures =
            std::mem::replace(&mut self.pending_failures, saved.pending_failures);
        let orig_entries = std::mem::replace(&mut self.remote_entries, saved.entries);
        let orig_latest_list = std::mem::replace(&mut self.latest_list, saved.latest_list);
        let orig_challenge = std::mem::replace(&mut self.challenge, saved.challenge);
        let orig_authentication =
            std::mem::replace(&mut self.authentication, saved.authentication);
        let orig_tree = std::mem::replace(&mut self.tree, saved.tree);
        let orig_tree_loading = std::mem::replace(&mut self.tree_loading, saved.tree_loading);
        let orig_tree_requests = std::mem::replace(&mut self.tree_requests, saved.tree_requests);
        let orig_status = std::mem::replace(&mut self.status, saved.status);
        let orig_error = std::mem::replace(&mut self.error, saved.error);
        let orig_error_phrase = self.error_phrase.take();
        let orig_error_detail = self.error_detail.take();
        let orig_saved_credentials =
            std::mem::replace(&mut self.saved_credentials, saved.saved_credentials);
        let orig_credential_profile =
            std::mem::replace(&mut self.credential_profile, saved.credential_profile);
        let orig_credential_scope = std::mem::replace(
            &mut self.credential_scope,
            saved.credential_scope.or_else(|| {
                self.active_profile.as_ref().map(vault::profile_key)
            }),
        );
        let orig_legacy_credential_scope = std::mem::replace(
            &mut self.legacy_credential_scope,
            saved.legacy_credential_scope,
        );
        let orig_pending_vault_store =
            std::mem::replace(&mut self.pending_vault_store, saved.pending_vault_store);
        let orig_ready_vault_store =
            std::mem::replace(&mut self.ready_vault_store, saved.ready_vault_store);
        let orig_vault_auto_submitted =
            std::mem::replace(&mut self.vault_auto_submitted, saved.vault_auto_submitted);
        let orig_vault_auto_rejected_password = std::mem::replace(
            &mut self.vault_auto_rejected_password,
            saved.vault_auto_rejected_password,
        );
        let orig_vault_auto_rejected_passphrase = std::mem::replace(
            &mut self.vault_auto_rejected_passphrase,
            saved.vault_auto_rejected_passphrase,
        );
        let orig_used_named =
            std::mem::replace(&mut self.active_used_named_credential, saved.used_named_credential);
        let orig_is_openssh = std::mem::replace(&mut self.is_openssh_sftp, saved.is_openssh_sftp);
        let orig_smartcard_touch =
            std::mem::replace(&mut self.smartcard_touch, saved.smartcard_touch);
        let orig_ftp_mode = std::mem::replace(&mut self.ftp_mode, false);

        let result = work(self);

        let slot_connection = std::mem::replace(&mut self.connection, orig_connection);
        let slot_profile = std::mem::replace(&mut self.active_profile, orig_active_profile);
        let slot_transport_endpoint =
            std::mem::replace(&mut self.transport_endpoint, orig_transport_endpoint);
        let slot_connected = std::mem::replace(&mut self.connected, orig_connected);
        let slot_compatibility = std::mem::replace(&mut self.compatibility, orig_compatibility);
        let slot_file_protocol = std::mem::replace(&mut self.file_protocol, orig_file_protocol);
        let slot_follow_terminal =
            std::mem::replace(&mut self.follow_terminal, orig_follow_terminal);
        let slot_connecting = std::mem::replace(&mut self.connecting, orig_connecting);
        let slot_cwd = std::mem::replace(&mut self.remote_cwd, orig_remote_cwd);
        let slot_explorer_root = std::mem::replace(&mut self.explorer_root, orig_explorer_root);
        let slot_terminal_path = std::mem::replace(&mut self.terminal_path, orig_terminal_path);
        let slot_reveal_path = std::mem::replace(&mut self.reveal_path, orig_reveal_path);
        self.remote_edit = orig_remote_edit;
        let slot_panel_view = std::mem::replace(&mut self.panels.remote, orig_panel_view);
        let slot_created_remote =
            std::mem::replace(&mut self.panels.created_remote, orig_created_remote);
        let slot_panel_dialog = std::mem::replace(&mut self.panels.dialog, orig_panel_dialog);
        let slot_panel_dialog_owner =
            std::mem::replace(&mut self.panels.dialog_owner, orig_panel_dialog_owner);
        let slot_panel_search = std::mem::replace(&mut self.panels.search, orig_panel_search);
        let slot_conflicts = std::mem::replace(&mut self.conflict_queue, orig_conflicts);
        let slot_dispatches =
            std::mem::replace(&mut self.pending_conflict_dispatches, orig_dispatches);
        let slot_jobs = std::mem::replace(&mut self.jobs, orig_jobs);
        let slot_pending_failures =
            std::mem::replace(&mut self.pending_failures, orig_pending_failures);
        let slot_entries = std::mem::replace(&mut self.remote_entries, orig_entries);
        let slot_latest_list = std::mem::replace(&mut self.latest_list, orig_latest_list);
        let slot_challenge = std::mem::replace(&mut self.challenge, orig_challenge);
        let slot_authentication =
            std::mem::replace(&mut self.authentication, orig_authentication);
        let slot_tree = std::mem::replace(&mut self.tree, orig_tree);
        let slot_tree_loading = std::mem::replace(&mut self.tree_loading, orig_tree_loading);
        let slot_tree_requests = std::mem::replace(&mut self.tree_requests, orig_tree_requests);
        let slot_status = std::mem::replace(&mut self.status, orig_status);
        let slot_error = std::mem::replace(&mut self.error, orig_error);
        self.error_phrase = orig_error_phrase;
        self.error_detail = orig_error_detail;
        let slot_saved_credentials =
            std::mem::replace(&mut self.saved_credentials, orig_saved_credentials);
        let slot_credential_profile =
            std::mem::replace(&mut self.credential_profile, orig_credential_profile);
        let slot_credential_scope =
            std::mem::replace(&mut self.credential_scope, orig_credential_scope);
        let slot_legacy_credential_scope = std::mem::replace(
            &mut self.legacy_credential_scope,
            orig_legacy_credential_scope,
        );
        let slot_pending_vault_store =
            std::mem::replace(&mut self.pending_vault_store, orig_pending_vault_store);
        let slot_ready_vault_store =
            std::mem::replace(&mut self.ready_vault_store, orig_ready_vault_store);
        let slot_vault_auto_submitted =
            std::mem::replace(&mut self.vault_auto_submitted, orig_vault_auto_submitted);
        let slot_vault_auto_rejected_password = std::mem::replace(
            &mut self.vault_auto_rejected_password,
            orig_vault_auto_rejected_password,
        );
        let slot_vault_auto_rejected_passphrase = std::mem::replace(
            &mut self.vault_auto_rejected_passphrase,
            orig_vault_auto_rejected_passphrase,
        );
        let slot_used_named =
            std::mem::replace(&mut self.active_used_named_credential, orig_used_named);
        let slot_is_openssh = std::mem::replace(&mut self.is_openssh_sftp, orig_is_openssh);
        let slot_smartcard_touch =
            std::mem::replace(&mut self.smartcard_touch, orig_smartcard_touch);
        self.ftp_mode = orig_ftp_mode;
        self.active_terminal = orig_active_terminal;

        if let (Some(connection), Some(profile)) = (slot_connection, slot_profile) {
            self.parked.insert(
                tab,
                SavedRemote {
                    connection,
                    profile,
                    transport_endpoint: slot_transport_endpoint,
                    connected: slot_connected,
                    compatibility: slot_compatibility,
                    file_protocol: slot_file_protocol,
                    follow_terminal: slot_follow_terminal,
                    connecting: slot_connecting,
                    cwd: slot_cwd,
                    explorer_root: slot_explorer_root,
                    terminal_path: slot_terminal_path,
                    reveal_path: slot_reveal_path,
                    panel_view: slot_panel_view,
                    created_remote: slot_created_remote,
                    panel_dialog: slot_panel_dialog,
                    panel_dialog_owner: slot_panel_dialog_owner,
                    panel_search: slot_panel_search,
                    parked_conflicts: slot_conflicts,
                    parked_conflict_dispatches: slot_dispatches,
                    jobs: slot_jobs,
                    pending_failures: slot_pending_failures,
                    entries: slot_entries,
                    latest_list: slot_latest_list,
                    challenge: slot_challenge,
                    authentication: slot_authentication,
                    tree: slot_tree,
                    tree_loading: slot_tree_loading,
                    tree_requests: slot_tree_requests,
                    status: slot_status,
                    error: slot_error,
                    saved_credentials: slot_saved_credentials,
                    credential_profile: slot_credential_profile,
                    credential_scope: slot_credential_scope,
                    legacy_credential_scope: slot_legacy_credential_scope,
                    pending_vault_store: slot_pending_vault_store,
                    ready_vault_store: slot_ready_vault_store,
                    vault_auto_submitted: slot_vault_auto_submitted,
                    vault_auto_rejected_password: slot_vault_auto_rejected_password,
                    vault_auto_rejected_passphrase: slot_vault_auto_rejected_passphrase,
                    used_named_credential: slot_used_named,
                    is_openssh_sftp: slot_is_openssh,
                    smartcard_touch: slot_smartcard_touch,
                },
            );
        }
        Some(result)
    }

    pub fn render_detached_ssh_explorer(&mut self, ui: &mut egui::Ui, tab: u64) {
        if self.active_terminal == Some(tab) {
            self.explorer(ui);
            return;
        }
        if !self.parked.contains_key(&tab) {
            ui.label(egui::RichText::new(crate::i18n::text("msg.6f75f67d1a4cc4cb")).small());
            return;
        }
        ui.push_id(("detached-ssh-explorer-slot", tab), |ui| {
            self.with_parked_explorer_slot(tab, |mgr| {
                mgr.poll_remote_creates();
                mgr.explorer(ui);
                mgr.panel_dialogs(ui.ctx());
            });
        });
    }

    fn editor_ui(&mut self, ctx: &egui::Context) {
        let generation = crate::ui_dialogs::application_exit_generation(ctx);
        if self.editor.exit_generation != generation {
            self.editor.exit_generation = generation;
            self.editor.confirm_exit = false;
            self.editor.exit_confirmed = false;
        }
        if !self.editor.exit_confirmed
            && ctx.input(|input| input.viewport().close_requested())
            && (self.editor.text != self.editor.original || self.editor.saving.is_some())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.editor.visible = true;
            self.editor.confirm_exit = true;
        }
        if !self.editor.visible {
            self.editor.password.zeroize();
            self.editor.admin = false;
            self.editor.read_only = false;
            return;
        }
        let editor_viewport = egui::ViewportId::from_hash_of((
            "codebase-dialog",
            egui::Id::unique(("ssh-text-editor", self.ui_namespace)),
        ));
        let busy = self.editor.saving.is_some();
        let read_only = self.editor.read_only;
        let modified = !read_only
            && (self.editor.text != self.editor.original
                || self.editor.crlf != self.editor.saved_crlf
                || self.editor.bom != self.editor.saved_bom);
        let editor_target_ready = self.editor_target_ready();
        let mut open = true;
        let mut close_requested = false;
        let mut save = false;
        crate::ui_dialogs::Window::new_display(crate::tr_format!(
            "msg.192b9aac06e36142",
            self.editor.path,
            if modified { " *" } else { "" }
        ))
        .id(egui::Id::unique(("ssh-text-editor", self.ui_namespace)))
        .open(&mut open)
        .close_on_escape(false)
        .default_size([crate::text_editor::initial_width(ctx), 600.0])
        .body_scroll(false)
        .show(ctx, |ui| {
            if self.editor.just_saved {
                self.editor.just_saved = false;
                self.editor.saved_at = Some(ui.input(|i| i.time));
            }
            if modified {
                self.editor.saved_at = None;
            }
            ui.horizontal(|ui| {
                if busy || self.editor.saved_at.is_some() {
                    crate::ui_widgets::editor_save_badge(ui, busy, self.editor.saved_at);
                } else {
                    ui.label(if read_only {
                        crate::i18n::text("msg.26935312bfbf24bd")
                    } else if modified {
                        crate::i18n::text("msg.b1364c3063013bef")
                    } else {
                        crate::i18n::text("msg.2fe8f2fd72439d26")
                    });
                }
            });
            if read_only {
                egui::Frame::NONE
                    .fill(egui::Color32::from_rgb(56, 44, 18))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(176, 134, 48)))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                crate::i18n::text("msg.e0deaa0e2b90643d"),
                            )
                            .wrap(),
                        );
                    });
            }
            let document_id = egui::Id::unique((
                "ssh-editor-document",
                self.ui_namespace,
                &self.editor.path,
                self.editor.generation,
            ));
            crate::ui_widgets::error_notification(ui, &self.display_described_file_error());
            let remote_ext = Path::new(&self.editor.path)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            let show_reader_bar = self.editor.reader_mode != crate::text_editor::ReaderMode::Edit
                || modified
                || matches!(
                    remote_ext.as_str(),
                    "md" | "markdown" | "json" | "ndjson" | "jsonl" | "diff" | "patch"
                );
            if show_reader_bar {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .selectable_label(
                            self.editor.reader_mode == crate::text_editor::ReaderMode::Edit,
                            crate::i18n::text("msg.119d528f623efe45"),
                        )
                        .clicked()
                    {
                        self.editor.reader_mode = crate::text_editor::ReaderMode::Edit;
                    }
                    if ui
                        .selectable_label(
                            self.editor.reader_mode
                                == crate::text_editor::ReaderMode::MarkdownPreview,
                            crate::i18n::text("msg.def1f5fb52a454f5"),
                        )
                        .clicked()
                    {
                        self.editor.reader_mode = crate::text_editor::ReaderMode::MarkdownPreview;
                        self.editor.markdown_view.set_source(&self.editor.text);
                    }
                    if ui
                        .selectable_label(
                            self.editor.reader_mode == crate::text_editor::ReaderMode::JsonTree,
                            crate::i18n::text("msg.052c353ae72a15c1"),
                        )
                        .clicked()
                    {
                        self.editor.reader_mode = crate::text_editor::ReaderMode::JsonTree;
                        let _ = self.editor.json_view.load(&self.editor.text);
                    }
                    if ui
                        .selectable_label(
                            self.editor.reader_mode == crate::text_editor::ReaderMode::UnifiedDiff,
                            crate::i18n::text("msg.71aeeaf36ad8c253"),
                        )
                        .clicked()
                    {
                        self.editor.reader_mode = crate::text_editor::ReaderMode::UnifiedDiff;
                        self.editor.diff_view.update_if_changed(
                            &self.editor.original,
                            &self.editor.text,
                            false,
                        );
                    }
                });
            }
            match self.editor.reader_mode {
                crate::text_editor::ReaderMode::MarkdownPreview => {
                    self.editor.markdown_view.set_source(&self.editor.text);
                    let airgapped = crate::enterprise_policy::current().preset
                        == crate::enterprise_policy::Preset::Airgapped;
                    if let Some(action) = self.editor.markdown_view.show(ui, false, airgapped) {
                        self.editor.pending_markdown_action = Some(action);
                    }
                }
                crate::text_editor::ReaderMode::JsonTree => {
                    let _ = self.editor.json_view.show(ui);
                }
                crate::text_editor::ReaderMode::UnifiedDiff => {
                    self.editor.diff_view.update_if_changed(
                        &self.editor.original,
                        &self.editor.text,
                        false,
                    );
                    self.editor.diff_view.show(ui);
                }
                crate::text_editor::ReaderMode::Edit | crate::text_editor::ReaderMode::LargeLog => {
                    let viewport_id = ui.ctx().viewport_id();
                    let has_structural_footer = ui.ctx().data(|data| {
                        data.get_temp::<egui::Rect>(egui::Id::unique((
                            "dialog-footer-rect",
                            viewport_id,
                        )))
                        .is_some()
                    });
                    let footer_height = ctx
                        .data(|data| data.get_temp::<f32>(document_id.with("footer-height")))
                        .unwrap_or(crate::ui_widgets::CONTROL);
                    ctx.data_mut(|data| {
                        data.insert_temp(
                            document_id.with("footer-reserve"),
                            if has_structural_footer {
                                28.0
                            } else {
                                footer_height + crate::ui_widgets::GAP + 28.0
                            },
                        )
                    });
                    let interactive = !busy && !self.editor.confirm_save && !self.editor.admin;
                    let _response = crate::text_editor::show_text_readonly(
                        ui,
                        &mut self.editor.text,
                        &self.editor.path,
                        document_id,
                        interactive,
                        !read_only,
                        &mut self.editor.tools,
                    );
                    let status_action = crate::text_editor::render_status_bar(
                        ui,
                        document_id,
                        &mut self.editor.tools,
                        crate::text_editor::StatusBarInfo {
                            text: &self.editor.text,
                            path: &self.editor.path,
                            utf8_bom: self.editor.bom,
                            crlf: self.editor.crlf,
                            editable: interactive && !read_only,
                            extra_status: None,
                        },
                    );
                    if interactive && !read_only && status_action.toggle_crlf {
                        self.editor.crlf = !self.editor.crlf;
                        self.editor.saved_at = None;
                    }
                    if interactive && !read_only && status_action.toggle_bom {
                        self.editor.bom = !self.editor.bom;
                        self.editor.saved_at = None;
                    }
                    if interactive && !crate::ui_dialogs::modal_is_open(ui.ctx()) {
                        if !read_only
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)
                            })
                            && modified
                            && editor_target_ready
                        {
                            save = true;
                        } else if ui.input_mut(|i| {
                            i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)
                        }) {
                            close_requested = true;
                        }
                    }
                }
            }
            let mut footer_height = crate::ui_widgets::CONTROL;
            crate::ui_widgets::bottom_actions(ui, |ui| {
                let response = ui.add_enabled(
                    !read_only && modified && !busy && editor_target_ready,
                    crate::ui_widgets::primary_button(
                        ui,
                        crate::i18n::text("msg.f21674a331ddcf69"),
                    ),
                );
                footer_height = response.rect.height().max(crate::ui_widgets::CONTROL);
                save |= !read_only && response.clicked();
            });
            ctx.data_mut(|data| data.insert_temp(document_id.with("footer-height"), footer_height));
        });
        if close_requested {
            open = false;
        }
        let editor_target_ready = self.editor_target_ready();
        if save && !editor_target_ready {
            self.set_file_error_phrase("msg.3b564401d6083146");
            save = false;
        }
        if save {
            self.editor.confirm_save = true;
        }
        if self.editor.confirm_save || (self.editor.admin && !busy && !read_only) {
            let admin = self.editor.admin;
            let save_prod_header = self
                .editor_profile()
                .and_then(|profile| self.prod_header_for_profile(profile));
            let is_prod = save_prod_header.is_some();
            let mut decision = None;
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.5c091f8ea6b0f854")
                .open(&mut dialog_open)
                .id(egui::Id::unique((
                    "remote-file-save-confirmation",
                    self.ui_namespace,
                )))
                .owner(editor_viewport)
                .collapsible(false)
                .modal(true)
                .resizable(true)
                .show(ctx, |ui| {
                    if let Some(header) = &save_prod_header {
                        strip_enter_keys(ui);
                        render_prod_warning_banner(ui, header);
                    }
                    let mut account_response = None;
                    let mut password_response = None;
                    if admin {
                        ui.label(crate::i18n::text("msg.0c72fbcdc91f2a34"));
                        if !self.editor.admin_error.is_empty() {
                            crate::ui_widgets::error_notification(
                                ui,
                                &crate::connection_errors::describe(
                                    "SSH / SFTP",
                                    &self.editor.admin_error,
                                ),
                            );
                        }
                        let account_label = crate::i18n::text("msg.2a5c42af7c00743b");
                        let password_label = crate::i18n::text("msg.8f786f5b38e2ffed");
                        let caption_width =
                            crate::ui_widgets::measure_caption_width(ui, &[account_label, password_label]);
                        crate::ui_widgets::connection_field_with_width(
                            ui,
                            account_label,
                            caption_width,
                            |ui| {
                                account_response = Some(crate::ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(&mut self.editor.admin_account),
                                ));
                            },
                        );
                        crate::ui_widgets::connection_field_with_width(
                            ui,
                            password_label,
                            caption_width,
                            |ui| {
                                password_response =
                                    Some(crate::ui_widgets::secret_text_edit_enabled(
                                        ui,
                                        true,
                                        ui.make_persistent_id((
                                            "remote-admin-password",
                                            self.ui_namespace,
                                        )),
                                        None,
                                        &mut *self.editor.password,
                                    ));
                            },
                        );
                        if self.editor.password_focus {
                            if let Some(password) = &password_response {
                                password.request_focus();
                            }
                            self.editor.password_focus = false;
                        }
                        ui.small(crate::i18n::text("msg.985ad3cd5c35aab9"));
                    } else {
                        ui.label(crate::tr_format!("msg.69eee77d4683f483", self.editor.path));
                    }
                    let can_confirm = !busy
                        && (!admin
                            || (!self.editor.password.is_empty()
                                && sftp::valid_save_account(self.editor.admin_account.trim())))
                        && editor_target_ready;
                    let enter_pressed = !is_prod
                        && (ui.input(|i| i.key_pressed(egui::Key::Enter))
                            || account_response.as_ref().is_some_and(|r| {
                                r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            })
                            || password_response.as_ref().is_some_and(|r| {
                                r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            }));
                    if can_confirm && enter_pressed {
                        decision = Some(true);
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }

                        if ui
                            .add_enabled(
                                can_confirm,
                                crate::ui_widgets::primary_button(
                                    ui,
                                    crate::i18n::text("msg.b4d30cae52894cf0"),
                                ),
                            )
                            .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                });
            if !dialog_open {
                decision = Some(false);
            }
            if let Some(confirmed) = decision {
                self.editor.confirm_save = false;
                self.editor.admin = false;
                if !confirmed {
                    self.editor.admin_error.clear();
                    self.editor.admin_attempt_sent = false;
                    if admin {
                        self.editor.password.zeroize();
                    }
                }
                if confirmed {
                    let saved_normalized = self.editor.text.clone();
                    let saved_encoded =
                        format_remote_text(&saved_normalized, self.editor.bom, self.editor.crlf);
                    let original_encoded = if self.editor.original_raw.is_empty()
                        && !self.editor.original.is_empty()
                    {
                        format_remote_text(&self.editor.original, self.editor.bom, self.editor.crlf)
                    } else {
                        self.editor.original_raw.clone()
                    };
                    let lease_password = if self.editor.password.is_empty() {
                        let mut expired = false;
                        let extracted = self.sftp_sudo_lease.as_ref().and_then(|lease| {
                            match lease.password_stdin_line() {
                                Ok(line) => {
                                    let trimmed = line.trim_end_matches(['\r', '\n']);
                                    (!trimmed.is_empty()).then(|| Zeroizing::new(trimmed.to_owned()))
                                }
                                Err(crate::sftp_shell_adapter::SudoLeaseError::Expired) => {
                                    expired = true;
                                    None
                                }
                                Err(_) => None,
                            }
                        });
                        if expired {
                            self.sftp_sudo_lease = None;
                        }
                        extracted
                    } else {
                        None
                    };
                    let has_password = !self.editor.password.is_empty() || lease_password.is_some();
                    let operation = Operation::WriteText {
                        path: self.editor.path.clone(),
                        text: saved_encoded.clone(),
                        original: original_encoded,
                        password: if !self.editor.password.is_empty() {
                            let account = self.editor.admin_account.trim();
                            Some((
                                if account.is_empty() { "root" } else { account }.to_owned(),
                                self.editor.password.clone(),
                            ))
                        } else {
                            lease_password.map(|pw| ("root".to_owned(), pw))
                        },
                    };
                    self.editor.admin_attempt_sent = has_password;
                    self.editor.admin_error.clear();
                    self.editor.pending_saved_text = Some((saved_normalized, saved_encoded));
                    let save_label: String = crate::i18n::text("msg.69024748c0a9f52b").into();
                    if let Some(owner_tab) = self.editor.owner_tab {
                        if self.active_terminal == Some(owner_tab) {
                            if self.connected && self.editor.endpoint == self.active_endpoint() {
                                self.editor.saving = self.queue(operation, save_label, true);
                                if self.editor.saving.is_none() {
                                    self.editor.pending_saved_text = None;
                                }
                            } else {
                                self.editor.pending_saved_text = None;
                                self.set_file_error_phrase("msg.3b564401d6083146");
                            }
                        } else if let Some(saved) = self.parked.get_mut(&owner_tab) {
                            if saved.connected && saved.transport_endpoint == self.editor.endpoint {
                                let id = self.next_job;
                                self.next_job += 1;
                                let job = Job::new(id, save_label, true, None);
                                let request = Request {
                                    id,
                                    operation,
                                    cancel: job.cancel.clone(),
                                    completion: None,
                                };
                                if saved.connection.requests.try_send(request).is_ok() {
                                    saved.jobs.push(job);
                                    self.editor.saving = Some(id);
                                } else {
                                    self.editor.pending_saved_text = None;
                                    self.set_file_error_phrase("msg.f60fc92b2f4245b3");
                                }
                            } else {
                                self.editor.pending_saved_text = None;
                                self.set_file_error_phrase("msg.3b564401d6083146");
                            }
                        } else {
                            self.editor.pending_saved_text = None;
                            self.set_file_error_phrase("msg.3b564401d6083146");
                        }
                    } else if self.connected && self.editor.endpoint == self.active_endpoint() {
                        self.editor.saving = self.queue(operation, save_label, true);
                        if self.editor.saving.is_none() {
                            self.editor.pending_saved_text = None;
                        }
                    } else {
                        self.editor.pending_saved_text = None;
                        self.set_file_error_phrase("msg.3b564401d6083146");
                    }
                }
            }
        }
        if !open && !busy {
            if modified {
                self.editor.confirm_close = true;
            } else {
                self.editor.visible = false;
                self.editor.password.zeroize();
            }
        }
        if self.editor.confirm_exit {
            let mut confirmation_open = true;
            let mut escape_cancel = false;
            crate::ui_dialogs::Window::new("msg.7a0a4baef2a4b3b5")
                .id(egui::Id::unique(("remote-file-exit", self.ui_namespace)))
                .open(&mut confirmation_open)
                .owner(editor_viewport)
                .collapsible(false)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(if busy {
                        crate::i18n::text("msg.19dce678020c58ac")
                    } else {
                        crate::i18n::text("msg.612c119caf824165")
                    });
                    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                        escape_cancel = true;
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.3a5acd0245fe70cb"),
                        )
                        .clicked()
                        {
                            self.editor.confirm_exit = false;
                            crate::ui_dialogs::cancel_application_close(ctx);
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(crate::i18n::text("msg.baff142147366926")),
                            )
                            .clicked()
                        {
                            self.editor.exit_confirmed = true;
                            self.editor.confirm_exit = false;
                            crate::ui_dialogs::request_application_close(ctx);
                        }
                    });
                });
            if !confirmation_open || escape_cancel {
                self.editor.confirm_exit = false;
                crate::ui_dialogs::cancel_application_close(ctx);
            }
        }
        if self.editor.confirm_close {
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.136a3a98b9be3f97")
                .open(&mut dialog_open)
                .id(egui::Id::unique(("remote-file-close", self.ui_namespace)))
                .owner(editor_viewport)
                .collapsible(false)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.eb0817295db59203"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.ef3b0ed3ecec513b"),
                        )
                        .clicked()
                        {
                            self.editor.confirm_close = false;
                        }
                        if ui
                            .button(crate::i18n::text("msg.74f4e22caf07c857"))
                            .clicked()
                        {
                            self.editor.text.clone_from(&self.editor.original);
                            self.editor.visible = false;
                            self.editor.password.zeroize();
                            self.editor.confirm_close = false;
                        }
                    });
                });
            if !dialog_open {
                self.editor.confirm_close = false;
            }
        }
    }

    pub fn open_local_folder(&mut self, path: PathBuf) {
        self.visible = true;
        if let Some(commander) = &mut self.commander {
            commander.open_local_folder(path.clone());
        }
        self.local_list(path);
    }

    fn local_list(&mut self, path: PathBuf) {
        self.local_request(path, true);
    }

    fn local_request(&mut self, path: PathBuf, root: bool) {
        self.local_generation += 1;
        let id = self.local_generation;
        if root {
            self.panels.root_request = id;
            self.local_loading = true;
        }
        let sender = self.local_send.clone();
        let worker = self.local_worker.get_or_insert_with(|| {
            let shared = Arc::new(LocalListWorker {
                state: std::sync::Mutex::new(LocalListQueue {
                    latest_root: None,
                    sub_jobs: std::collections::VecDeque::new(),
                    closed: false,
                }),
                condvar: std::sync::Condvar::new(),
                latest_root_id: AtomicU64::new(0),
            });
            let thread_shared = Arc::clone(&shared);
            let _ = thread::Builder::new()
                .name("local-dir-list".into())
                .spawn(move || loop {
                    let job = {
                        let Ok(mut guard) = thread_shared.state.lock() else {
                            break;
                        };
                        loop {
                            if let Some(job) = guard.latest_root.take() {
                                break Some(job);
                            }
                            if let Some(job) = guard.sub_jobs.pop_front() {
                                break Some(job);
                            }
                            if guard.closed {
                                break None;
                            }
                            guard = match thread_shared.condvar.wait(guard) {
                                Ok(guard) => guard,
                                Err(_) => return,
                            };
                        }
                    };
                    let Some(job) = job else {
                        break;
                    };
                    if job.root && job.id < thread_shared.latest_root_id.load(Ordering::Acquire) {
                        continue;
                    }
                    let result = read_local_directory(&job.path);
                    let _ = job.sender.send(LocalListing {
                        id: job.id,
                        path: job.path,
                        result,
                    });
                });
            LocalListWorkerHandle(shared)
        });
        if root {
            worker.0.latest_root_id.store(id, Ordering::Release);
        }
        if let Ok(mut queue) = worker.0.state.lock() {
            let job = LocalListJob {
                id,
                path,
                root,
                sender,
            };
            if root {
                queue.latest_root = Some(job);
            } else {
                queue.sub_jobs.retain(|existing| existing.path != job.path);
                if queue.sub_jobs.len() >= 16 {
                    queue.sub_jobs.pop_front();
                }
                queue.sub_jobs.push_back(job);
            }
            worker.0.condvar.notify_one();
        }
    }

    fn queue(&mut self, operation: Operation, label: String, refresh: bool) -> Option<u64> {
        self.queue_with_batch(operation, label, refresh, None)
    }

    pub(in crate::files) fn queue_with_batch(
        &mut self,
        operation: Operation,
        label: String,
        refresh: bool,
        batch_id: Option<u64>,
    ) -> Option<u64> {
        if !self.connected {
            self.set_file_error_phrase(if self.connecting {
                "msg.6c250b5a423f3a4a"
            } else {
                "msg.3958cbca8a077f84"
            });
            return None;
        }
        let Some(connection) = &self.connection else {
            return None;
        };
        let id = self.next_job;
        self.next_job += 1;
        let retry = if operation.is_transfer() {
            let endpoint = self.active_endpoint()?;
            Some(SavedTransfer {
                id,
                endpoint,
                label: label.clone(),
                operation: operation.clone(),
            })
        } else {
            None
        };
        let mut job = Job::new(id, label, refresh, retry);
        job.batch_id = batch_id;
        job.copying = operation.is_transfer()
            || matches!(&operation, Operation::BackupDownload { .. } | Operation::CopyRemote { .. });
        if let (Some(journal), Some(entry)) = (&self.journal, &job.retry) {
            if let Err(error) =
                journal.save(self.saved_transfers().chain(std::iter::once(entry.clone())))
            {
                self.set_file_error_detail(FileError::QueueSave(format!("{error:#}")));
                return None;
            }
        }
        if let Some(bid) = batch_id {
            connection.register_batch_id(id, bid);
        }
        let request = Request {
            id,
            operation,
            cancel: job.cancel.clone(),
            completion: None,
        };
        match connection.requests.try_send(request) {
            Ok(()) => {
                self.jobs.push(job);
                self.sync_transfer_keepawake();
                Some(id)
            }
            Err(_) if job.retry.is_some() => {
                job.finished = true;
                job.state = JobState::Phrase("msg.d0c9dde08bf4e951");
                self.jobs.push(job);
                Some(id)
            }
            Err(e) => {
                self.set_file_error_detail(FileError::QueueAdd(e.to_string()));
                None
            }
        }
    }

    fn saved_transfers(&self) -> impl Iterator<Item = SavedTransfer> + '_ {
        self.jobs.iter().filter_map(|job| job.retry.clone())
    }

    fn sync_journal(&mut self) {
        let Some(journal) = &self.journal else {
            return;
        };
        self.journal_warning = match journal.save(self.saved_transfers()) {
            Ok(()) => {
                self.journal_warning_detail = None;
                String::new()
            }
            Err(error) => {
                self.journal_warning_detail = Some((false, format!("{error:#}")));
                crate::tr_format!("msg.fc5de9a20e63f00c", error = error)
            }
        };
    }

    

    pub(crate) fn flush_recent_directories(&self) {
        self.recent_directories.flush();
    }

    fn recent_endpoint(&self) -> Option<String> {
        if !self.connected || self.external_mode || self.ftp_mode {
            return None;
        }
        self.active_profile
            .as_ref()
            .map(crate::ssh_recent::endpoint)
    }

    pub fn set_env_registry(&mut self, registry: &crate::env_labels::Registry) {
        if &self.env_registry != registry {
            self.env_registry = registry.clone();
        }
        if let Some(commander) = &mut self.commander {
            commander.set_env_registry(registry);
        }
        if let Some(moves) = &mut self.explorer_moves {
            moves.set_env_registry(registry);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_verify_transfer_checksum(&self, enabled: bool) {
        self.verify_transfer_checksum
            .store(enabled, Ordering::Relaxed);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn verify_transfer_checksum(&self) -> bool {
        self.verify_transfer_checksum.load(Ordering::Relaxed)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(in crate::files) fn take_local_and_remote_markdown_action(
        &mut self,
    ) -> Option<crate::document_reader::MarkdownAction> {
        self.editor
            .pending_markdown_action
            .take()
            .or_else(|| self.local_editor.take_markdown_action())
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn take_markdown_action(&mut self) -> Option<crate::document_reader::MarkdownAction> {
        if let Some(action) = self.take_local_and_remote_markdown_action() {
            return Some(action);
        }
        if let Some(commander) = &mut self.commander {
            if let Some(action) = commander.take_markdown_action() {
                return Some(action);
            }
        }
        None
    }

    pub fn take_pending_image_open(&mut self) -> Option<PathBuf> {
        if let Some(path) = self.pending_image_open.take() {
            return Some(path);
        }
        self.commander
            .as_mut()
            .and_then(|commander| commander.take_pending_image_open())
    }

    pub fn take_pending_network_share_launch(&mut self) -> Option<NetworkShareLaunchRequest> {
        self.commander
            .as_mut()
            .and_then(|commander| commander.take_pending_network_share_launch())
    }

    pub(in crate::files) fn relay_password(&self) -> Zeroizing<String> {
        if !self.password.is_empty() {
            return Zeroizing::new(self.password.clone());
        }
        if let Some(profile) = self.active_profile.as_ref() {
            return self.login_password(profile);
        }
        Zeroizing::new(String::new())
    }

    pub(in crate::files) fn supports_remote_hardlink(&self) -> bool {
        self.connected
            && self.is_openssh_sftp
            && !self.ftp_mode
            && self.active_endpoint().is_some_and(|ep| {
                self.remote_hardlink_caps
                    .lock()
                    .ok()
                    .and_then(|caps| {
                        caps.iter()
                            .rev()
                            .find(|(key, _)| key == &ep)
                            .map(|(_, supported)| *supported)
                    })
                    .unwrap_or(false)
            })
    }

    pub(in crate::files) fn request_remote_hardlink(&mut self, source: String, target: String) {
        if !self.supports_remote_hardlink() {
            return;
        }
        let Some(profile) = self.active_profile.clone() else {
            return;
        };
        let pw = self.relay_password();
        let pp = Zeroizing::new(self.passphrase.clone());
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new()
            .name("sftp-hardlink".into())
            .spawn(move || {
                let res = (|| -> Result<String> {
                    let pw_opt = (!pw.is_empty()).then_some(pw.as_str());
                    let pp_opt = (!pp.is_empty()).then_some(pp.as_str());
                    let mut client =
                        crate::openssh_sftp::OpenSshSftpClient::connect(&profile, pw_opt, pp_opt)?;
                    if !client.supports_hardlink() {
                        bail!(crate::file_ops::LocalizedFileError("msg.bca96f8e6dfc04a8"));
                    }
                    client.hardlink(&source, &target)?;
                    Ok(target)
                })();
                let _ = tx.send(res);
                crate::ui_widgets::wake_ui();
            })
            .is_ok()
        {
            self.hardlink_results.push(rx);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_sftp_root_prefix(&mut self, prefix: Option<String>) {
        self.sftp_root_prefix = prefix.clone();
        let current = if self.remote_cwd.starts_with('/') {
            self.remote_cwd.clone()
        } else {
            "/".to_owned()
        };
        self.shell_cwd_mapper = crate::sftp_shell_adapter::ShellCwdMapper::new(prefix, current);
    }

    pub fn open_sftp_sudo_dialog(&mut self) {
        let Some(profile) = self.active_profile.clone() else {
            return;
        };
        let is_prod = self.is_profile_prod(&profile);
        let prod_header = self.prod_header_for_profile(&profile);
        self.sftp_sudo_prompt = Some(SftpSudoPromptState {
            password: Zeroizing::new(String::new()),
            server_path: "/usr/lib/openssh/sftp-server".to_owned(),
            is_prod,
            prod_header,
            prod_confirmed: false,
            focus: true,
            error: String::new(),
        });
    }

    pub fn take_rejected_credential_ids(&mut self) -> Vec<String> {
        let mut out = std::mem::take(&mut self.rejected_credential_ids);
        if let Some(commander) = &mut self.commander {
            for cid in commander.take_rejected_credential_ids() {
                if !out.contains(&cid) {
                    out.push(cid);
                }
            }
        }
        if let Some(moves) = &mut self.explorer_moves {
            for cid in moves.take_rejected_credential_ids() {
                if !out.contains(&cid) {
                    out.push(cid);
                }
            }
        }
        out
    }

    pub(in crate::files) fn record_rejected_credential(&mut self, id: &str) {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return;
        }
        if !self.rejected_credential_ids.iter().any(|existing| existing == trimmed) {
            self.rejected_credential_ids.push(trimmed.to_owned());
        }
        if !self.pending_vault_rejections.iter().any(|existing| existing == trimmed) {
            self.pending_vault_rejections.push(trimmed.to_owned());
        }
    }

    pub(in crate::files) fn is_profile_prod(&self, profile: &Session) -> bool {
        crate::transfer_stage::is_prod_environment_with_registry(
            &profile.environment,
            Some(&self.env_registry),
        )
    }

    pub(in crate::files) fn is_remote_prod(&self) -> bool {
        self.active_profile
            .as_ref()
            .is_some_and(|profile| self.is_profile_prod(profile))
    }

    pub(in crate::files) fn prod_header_for_profile(&self, profile: &Session) -> Option<String> {
        if !self.is_profile_prod(profile) {
            return None;
        }
        let target = if profile.user.trim().is_empty() {
            profile.host.clone()
        } else {
            format!("{}@{}", profile.user, profile.host)
        };
        let resolved = self.env_registry.resolve(&profile.environment);
        if resolved.is_none() || resolved.display_label.eq_ignore_ascii_case("PROD") {
            Some(format!("[PROD] {target}"))
        } else {
            Some(format!("[PROD] {target} ({})", resolved.display_label))
        }
    }

    pub(in crate::files) fn remote_prod_header(&self) -> Option<String> {
        self.active_profile
            .as_ref()
            .and_then(|profile| self.prod_header_for_profile(profile))
    }

    fn editor_target_ready(&self) -> bool {
        if let Some(owner_tab) = self.editor.owner_tab {
            if self.active_terminal == Some(owner_tab) {
                self.connected && self.editor.endpoint == self.active_endpoint()
            } else {
                self.parked.get(&owner_tab).is_some_and(|saved| {
                    saved.connected && saved.transport_endpoint == self.editor.endpoint
                })
            }
        } else {
            self.connected && self.editor.endpoint == self.active_endpoint()
        }
    }

    fn editor_profile(&self) -> Option<&Session> {
        if let Some(owner_tab) = self.editor.owner_tab {
            if self.active_terminal == Some(owner_tab) {
                return self
                    .active_profile
                    .as_ref()
                    .filter(|_| self.editor.endpoint == self.active_endpoint());
            }
            return self
                .parked
                .get(&owner_tab)
                .filter(|saved| saved.transport_endpoint == self.editor.endpoint)
                .map(|saved| &saved.profile);
        }
        (self.connected && self.editor.endpoint == self.active_endpoint())
            .then_some(self.active_profile.as_ref())
            .flatten()
    }

    pub(in crate::files) fn alloc_conflict_batch_id(&mut self) -> u64 {
        let id = self.next_conflict_batch;
        self.next_conflict_batch = self.next_conflict_batch.wrapping_add(1).max(1);
        id
    }

    pub(in crate::files) fn next_conflict_prompt_id(&self) -> u64 {
        self.next_conflict_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(in crate::files) fn enqueue_worker_conflict(&mut self, request: WorkerConflictRequest) {
        if let Some(policy) = self.conflict_policies.get(&request.prompt.batch_id) {
            if policy.is_prod() == request.prompt.is_prod {
                if let Some(decision) = policy.auto_decision() {
                    let _ = request.reply.try_send(Some(decision));
                    return;
                }
            }
        }
        if let Some(tab) = request.owner_tab {
            if self.active_terminal != Some(tab) {
                if let Some(saved) = self.parked.get_mut(&tab) {
                    if !saved.connected
                        || (request.endpoint.is_some()
                            && saved.transport_endpoint != request.endpoint)
                    {
                        let _ = request.reply.try_send(None);
                        return;
                    }
                    saved.parked_conflicts.push_back(
                        crate::transfer_stage::PendingConflict::with_reply(
                            request.prompt,
                            request.reply,
                        )
                        .with_scope(request.owner_tab, request.endpoint),
                    );
                    return;
                }
                let _ = request.reply.try_send(None);
                return;
            }
        }
        if request.endpoint.is_some()
            && (!self.connected || self.active_endpoint() != request.endpoint)
        {
            let _ = request.reply.try_send(None);
            return;
        }
        self.conflict_queue.push_back(
            crate::transfer_stage::PendingConflict::with_reply(request.prompt, request.reply)
                .with_scope(request.owner_tab, request.endpoint),
        );
    }

    pub(in crate::files) fn drain_worker_conflicts(&mut self) {
        while let Ok(request) = self.worker_conflict_rx.try_recv() {
            self.enqueue_worker_conflict(request);
        }
    }

    pub(in crate::files) fn remote_entry_in_tree(&self, path: &str) -> Option<sftp::Entry> {
        let parent = remote_parent(path);
        if let Some(entries) = self.tree.get(&parent) {
            if let Some(found) = entries.iter().find(|entry| same_remote_path(&entry.path, path)) {
                return Some(found.clone());
            }
        }
        self.remote_entries
            .iter()
            .find(|entry| same_remote_path(&entry.path, path))
            .cloned()
    }

    pub(in crate::files) fn remote_path_exists_in_tree(&self, path: &str) -> bool {
        self.remote_entry_in_tree(path).is_some()
    }

    pub(in crate::files) fn local_entry_in_tree(&self, path: &str) -> Option<sftp::Entry> {
        let target = Path::new(path);
        if let Some(parent) = target.parent().and_then(|p| p.to_str()) {
            if let Some(entries) = self.panels.local_tree.get(parent) {
                if let Some(found) = entries.iter().find(|entry| Path::new(&entry.path) == target) {
                    return Some(found.clone());
                }
            }
        }
        self.local_entries
            .iter()
            .find(|entry| entry.path == target)
            .map(|entry| sftp::Entry {
                path: entry.path.to_string_lossy().into_owned(),
                name: entry.name.clone(),
                directory: entry.directory,
                regular: entry.regular,
                size: Some(entry.size),
                mode: None,
                modified: entry.modified,
            })
    }

    pub(in crate::files) fn local_path_exists_in_tree(&self, path: &str) -> bool {
        self.local_entry_in_tree(path).is_some()
    }

    fn maybe_clear_conflict_batch(&mut self, batch_id: u64) {
        let still_active_job = self
            .jobs
            .iter()
            .any(|job| !job.finished && job.batch_id == Some(batch_id));
        let still_pending_dispatch = self.pending_conflict_dispatches.iter().any(|item| match item {
            PendingConflictDispatch::Upload { batch_id: b, .. }
            | PendingConflictDispatch::Download { batch_id: b, .. } => *b == batch_id,
        });
        let still_queued_prompt = self
            .conflict_queue
            .iter()
            .any(|pending| pending.prompt.batch_id == batch_id);
        if !still_active_job && !still_pending_dispatch && !still_queued_prompt {
            self.clear_conflict_batch_policy(batch_id);
        }
    }

    fn poll_pending_conflict_dispatches(&mut self) {
        if self.pending_conflict_dispatches.is_empty() {
            return;
        }
        let mut remaining = Vec::with_capacity(self.pending_conflict_dispatches.len());
        let dispatches = std::mem::take(&mut self.pending_conflict_dispatches);
        for item in dispatches {
            let decision_state = match &item {
                PendingConflictDispatch::Upload { rx, .. }
                | PendingConflictDispatch::Download { rx, .. } => rx.try_recv(),
            };
            match decision_state {
                Err(mpsc::TryRecvError::Empty) => remaining.push(item),
                Ok(None) | Err(mpsc::TryRecvError::Disconnected) => {
                    let batch_id = match item {
                        PendingConflictDispatch::Upload { batch_id, .. }
                        | PendingConflictDispatch::Download { batch_id, .. } => batch_id,
                    };
                    self.maybe_clear_conflict_batch(batch_id);
                }
                Ok(Some(decision)) => match item {
                    PendingConflictDispatch::Upload {
                        prompt,
                        local,
                        directory,
                        options,
                        protocol,
                        batch_id,
                        expected_bytes,
                        label,
                        owner_tab,
                        endpoint: dispatch_endpoint,
                        ..
                    } => {
                        let target_matches =
                            (owner_tab.is_none() || self.active_terminal == owner_tab)
                                && match &dispatch_endpoint {
                                    Some(expected) => {
                                        self.connected
                                            && self.active_endpoint().as_ref() == Some(expected)
                                    }
                                    None => self.connected,
                                };
                        match prompt.evaluate(decision, |candidate| {
                            self.remote_path_exists_in_tree(candidate)
                        }) {
                            Ok(crate::transfer_stage::ConflictResolution::Skip) => {
                                self.maybe_clear_conflict_batch(batch_id);
                            }
                            Ok(_) if !target_matches => {
                                self.set_file_error_phrase("msg.f60fc92b2f4245b3");
                                self.maybe_clear_conflict_batch(batch_id);
                            }
                            Ok(crate::transfer_stage::ConflictResolution::Overwrite) => {
                                let op = Operation::Upload {
                                    local,
                                    remote: prompt.target.path,
                                    directory,
                                    options: Options {
                                        overwrite: true,
                                        ..options
                                    },
                                    protocol,
                                };
                                if let Some(job_id) =
                                    self.queue_with_batch(op, label, true, Some(batch_id))
                                {
                                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == job_id) {
                                        job.expected_bytes = expected_bytes;
                                    }
                                }
                            }
                            Ok(crate::transfer_stage::ConflictResolution::RenameTo(new_remote)) => {
                                let op = Operation::Upload {
                                    local,
                                    remote: new_remote,
                                    directory,
                                    options: Options {
                                        overwrite: false,
                                        ..options
                                    },
                                    protocol,
                                };
                                if let Some(job_id) =
                                    self.queue_with_batch(op, label, true, Some(batch_id))
                                {
                                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == job_id) {
                                        job.expected_bytes = expected_bytes;
                                    }
                                }
                            }
                            Err(error) => {
                                self.error = format!("{error:#}");
                                self.maybe_clear_conflict_batch(batch_id);
                            }
                        }
                    }
                    PendingConflictDispatch::Download {
                        prompt,
                        remote,
                        directory,
                        options,
                        protocol,
                        batch_id,
                        expected_bytes,
                        label,
                        owner_tab,
                        endpoint: dispatch_endpoint,
                        ..
                    } => {
                        let target_matches =
                            (owner_tab.is_none() || self.active_terminal == owner_tab)
                                && match &dispatch_endpoint {
                                    Some(expected) => {
                                        self.connected
                                            && self.active_endpoint().as_ref() == Some(expected)
                                    }
                                    None => self.connected,
                                };
                        match prompt.evaluate(decision, |candidate| Path::new(candidate).exists()) {
                            Ok(crate::transfer_stage::ConflictResolution::Skip) => {
                                self.maybe_clear_conflict_batch(batch_id);
                            }
                            Ok(_) if !target_matches => {
                                self.set_file_error_phrase("msg.f60fc92b2f4245b3");
                                self.maybe_clear_conflict_batch(batch_id);
                            }
                            Ok(crate::transfer_stage::ConflictResolution::Overwrite) => {
                                let op = Operation::Download {
                                    remote,
                                    local: PathBuf::from(prompt.target.path),
                                    directory,
                                    options: Options {
                                        overwrite: true,
                                        ..options
                                    },
                                    protocol,
                                };
                                if let Some(job_id) =
                                    self.queue_with_batch(op, label, true, Some(batch_id))
                                {
                                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == job_id) {
                                        job.expected_bytes = expected_bytes;
                                    }
                                }
                            }
                            Ok(crate::transfer_stage::ConflictResolution::RenameTo(new_local)) => {
                                let op = Operation::Download {
                                    remote,
                                    local: PathBuf::from(new_local),
                                    directory,
                                    options: Options {
                                        overwrite: false,
                                        ..options
                                    },
                                    protocol,
                                };
                                if let Some(job_id) =
                                    self.queue_with_batch(op, label, true, Some(batch_id))
                                {
                                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == job_id) {
                                        job.expected_bytes = expected_bytes;
                                    }
                                }
                            }
                            Err(error) => {
                                self.error = format!("{error:#}");
                                self.maybe_clear_conflict_batch(batch_id);
                            }
                        }
                    }
                },
            }
        }
        self.pending_conflict_dispatches = remaining;
    }

    pub(in crate::files) fn start_openssh_sftp_for_tab(
        &self,
        profile: Session,
        password: Zeroizing<String>,
        passphrase: Zeroizing<String>,
        is_prod: bool,
        owner_tab: Option<u64>,
    ) -> Connection {
        let endpoint = Endpoint::from_profile(profile.explorer_profile().as_ref());
        start_openssh_sftp_connection(
            profile,
            password,
            passphrase,
            self.worker_conflict_tx.clone(),
            Arc::clone(&self.next_conflict_id),
            is_prod,
            Arc::clone(&self.verify_transfer_checksum),
            Arc::clone(&self.tar_capabilities),
            Arc::clone(&self.remote_hardlink_caps),
            Arc::clone(&self.exclusive_upload_jobs),
            owner_tab,
            Some(endpoint),
        )
    }

    pub(in crate::files) fn start_openssh_sftp(
        &self,
        profile: Session,
        password: Zeroizing<String>,
        passphrase: Zeroizing<String>,
        is_prod: bool,
    ) -> Connection {
        self.start_openssh_sftp_for_tab(profile, password, passphrase, is_prod, self.active_terminal)
    }

    pub fn take_pending_terminal_cd(&mut self) -> Option<(u64, String)> {
        self.pending_terminal_cd.take()
    }

    pub fn take_pending_terminal_open(&mut self) -> Option<OpenTerminalRequest> {
        self.pending_terminal_open.take()
    }

    pub(in crate::files) fn push_conflict_prompt_scoped(
        &mut self,
        prompt: crate::transfer_stage::ConflictPrompt,
        owner_tab: Option<u64>,
        endpoint: Option<Endpoint>,
    ) -> mpsc::Receiver<Option<crate::transfer_stage::ConflictDecision>> {
        if let Some(policy) = self.conflict_policies.get(&prompt.batch_id) {
            if policy.is_prod() == prompt.is_prod {
                if let Some(decision) = policy.auto_decision() {
                    let (tx, rx) = mpsc::sync_channel(1);
                    let _ = tx.try_send(Some(decision));
                    return rx;
                }
            }
        }
        let (pending, rx) = crate::transfer_stage::PendingConflict::new(prompt);
        let scoped = pending.with_scope(owner_tab, endpoint);
        if let Some(tab) = owner_tab {
            if self.active_terminal != Some(tab) {
                if let Some(saved) = self.parked.get_mut(&tab) {
                    saved.parked_conflicts.push_back(scoped);
                    return rx;
                }
            }
        }
        self.conflict_queue.push_back(scoped);
        rx
    }

    #[allow(dead_code)]
    pub fn push_conflict_prompt(
        &mut self,
        prompt: crate::transfer_stage::ConflictPrompt,
    ) -> mpsc::Receiver<Option<crate::transfer_stage::ConflictDecision>> {
        let owner_tab = self.active_terminal;
        let endpoint = self.active_endpoint();
        self.push_conflict_prompt_scoped(prompt, owner_tab, endpoint)
    }

    pub fn has_pending_conflict(&self) -> bool {
        !self.conflict_queue.is_empty()
    }

    pub fn active_conflict(&self) -> Option<&crate::transfer_stage::ConflictPrompt> {
        self.conflict_queue.front().map(|pending| &pending.prompt)
    }

    pub fn resolve_active_conflict(
        &mut self,
        decision: crate::transfer_stage::ConflictDecision,
    ) -> Result<()> {
        let Some(front) = self.conflict_queue.front_mut() else {
            bail!(crate::i18n::text("msg.f7cbd7c0cf39d46a"));
        };
        let batch_id = front.prompt.batch_id;
        let is_prod = front.prompt.is_prod;
        front.apply_to_all_checked = decision.apply_to_all;
        let submitted = front.submit(decision.action)?;
        let mut auto_decision = None;
        if submitted.apply_to_all {
            let policy = self
                .conflict_policies
                .entry(batch_id)
                .or_insert_with(|| crate::transfer_stage::ConflictBatchPolicy::new(is_prod));
            let _ = policy.record(submitted);
            auto_decision = policy.auto_decision();
        }
        self.conflict_queue.pop_front();
        if let Some(auto) = auto_decision {
            let mut kept = std::collections::VecDeque::with_capacity(self.conflict_queue.len());
            while let Some(mut entry) = self.conflict_queue.pop_front() {
                if entry.prompt.batch_id == batch_id && entry.prompt.is_prod == is_prod {
                    entry.apply_to_all_checked = auto.apply_to_all;
                    let _ = entry.submit(auto.action);
                } else {
                    kept.push_back(entry);
                }
            }
            self.conflict_queue = kept;
        }
        Ok(())
    }

    pub fn cancel_active_conflict(&mut self) {
        if let Some(mut pending) = self.conflict_queue.pop_front() {
            pending.cancel();
        }
    }

    pub fn clear_conflict_batch_policy(&mut self, batch_id: u64) {
        self.conflict_policies.remove(&batch_id);
    }

    pub fn active_conflict_batch_policies(&self) -> Vec<ActiveConflictBatchSummary> {
        let host_label = self
            .active_profile
            .as_ref()
            .map(|p| {
                if p.name.is_empty() {
                    p.host.clone()
                } else {
                    p.name.clone()
                }
            })
            .unwrap_or_default();
        let mut out: Vec<ActiveConflictBatchSummary> = self
            .conflict_policies
            .iter()
            .filter_map(|(&batch_id, policy)| {
                let action = policy.remembered_action()?;
                Some(ActiveConflictBatchSummary {
                    batch_id,
                    action,
                    is_prod: policy.is_prod(),
                    host_label: host_label.clone(),
                })
            })
            .collect();
        out.sort_by_key(|item| item.batch_id);
        out
    }

    pub fn reset_conflict_batch_policy(&mut self, batch_id: u64) -> bool {
        if let Some(policy) = self.conflict_policies.get_mut(&batch_id) {
            if policy.remembered_action().is_some() {
                policy.reset_remembered();
                return true;
            }
        }
        false
    }

    pub fn take_host_metrics(&mut self) -> Vec<(u64, crate::terminal_io::HostMetrics)> {
        std::mem::take(&mut self.pending_host_metrics)
    }

    fn navigate_recent(&mut self, path: String) {
        self.follow_terminal = false;
        self.followed = None;
        self.sync_terminal_on_list = None;
        let before = self.latest_list;
        self.remote_list(path);
        if self.latest_list != before {
            self.recent_navigation = Some(self.latest_list);
        }
    }

    fn navigate_explorer(&mut self, path: String, sync_terminal: bool) {
        let track_recent = self.recent_endpoint().is_some();
        if sync_terminal && self.follow_terminal {
            if let (None, Some(tab), Some(current)) = (
                &self.followed,
                self.active_terminal,
                self.terminal_path.as_ref(),
            ) {
                self.followed = Some((tab, current.clone()));
            }
            let before = self.latest_list;
            self.remote_list(path);
            if self.latest_list != before {
                if track_recent {
                    self.recent_navigation = Some(self.latest_list);
                }
                if let Some(tab) = self.active_terminal {
                    self.sync_terminal_on_list = Some((self.latest_list, tab));
                }
            }
        } else if track_recent {
            self.navigate_recent(path);
        } else {
            self.sync_terminal_on_list = None;
            self.explorer_root = path.clone();
            self.panels.remote.address = path.clone();
            self.panels.remote.selection = Default::default();
            self.remote_list(path);
        }
    }

    fn remote_list(&mut self, path: String) {
        if let Some(id) = self.queue(
            Operation::List(path),
            crate::i18n::text("msg.9f5eed081e5ca2e8").into(),
            false,
        ) {
            self.latest_list = id;
        }
    }

    pub fn follow_ssh_directory(&mut self, directory: Option<(u64, &Session, &str)>) {
        let matching = directory.filter(|(_, profile, _)| {
            self.connected
                && profile.options.sftp_browser_enabled()
                && profile.options.follow_directory
                && self.transport_endpoint.as_ref().is_some_and(|endpoint| {
                    *endpoint == Endpoint::from_profile(profile.explorer_profile().as_ref())
                })
        });
        let Some((tab, _, raw_path)) = matching else {
            self.followed = None;
            return;
        };
        let mapped = self.shell_cwd_mapper.resolve(raw_path).to_owned();
        let path = mapped.as_str();
        let changed = self.terminal_path.as_deref() != Some(path);
        self.terminal_path = Some(path.into());
        if !self.follow_terminal {
            return;
        }
        if changed || self.followed.is_none() {
            self.explorer_root = path.into();
            self.panels.remote.address = path.into();
            self.reveal_path = Some(path.into());
        }
        if self
            .followed
            .as_ref()
            .is_some_and(|(last_tab, last_path)| *last_tab == tab && last_path == path)
            || self.follow_request.is_some()
        {
            return;
        }
        if path == self.remote_cwd {
            self.followed = Some((tab, path.into()));
            return;
        }
        let Some(connection) = &self.connection else {
            return;
        };
        let id = self.next_job;
        let request = Request {
            id,
            operation: Operation::List(path.into()),
            cancel: Arc::new(AtomicBool::new(false)),
            completion: None,
        };
        if connection.requests.try_send(request).is_ok() {
            self.next_job += 1;
            self.latest_list = id;
            self.follow_request = Some(id);
            self.followed = Some((tab, path.into()));
        }
    }

    fn disconnect(&mut self) {
        let editor_belongs_to_active = self.editor.owner_tab == self.active_terminal
            || (self.editor.owner_tab.is_none() && self.editor.endpoint == self.active_endpoint());
        self.pending_failures.clear();
        self.pending_notice = None;
        self.pending_connection_failure = None;
        self.connection_epoch = self.connection_epoch.wrapping_add(1);
        self.panels.take_remote();
        self.panels.pending_remote_cut_clear = None;
        self.active_terminal = None;
        if editor_belongs_to_active {
            self.editor.password.zeroize();
            self.editor.opening = None;
            self.editor.saving = None;
            self.editor.owner_tab = None;
            self.editor.pending_saved_text = None;
            self.editor.confirm_save = false;
            self.editor.admin = false;
            self.editor.admin_attempt_sent = false;
            self.editor.admin_error.clear();
        }
        self.tree.clear();
        self.tree_loading.clear();
        self.tree_requests.clear();
        self.connection = None;
        self.connected = false;
        self.connecting = false;
        self.is_openssh_sftp = false;
        self.pending_initial_path = None;
        self.challenge = None;
        self.authentication = None;
        self.smartcard_touch = None;
        self.active_used_named_credential = None;
        while let Some(mut pending) = self.conflict_queue.pop_front() {
            pending.cancel();
        }
        self.pending_conflict_dispatches.clear();
        self.conflict_policies.clear();
        self.pending_vault_store = None;
        self.ready_vault_store = None;
        self.vault_auto_submitted = None;
        self.vault_auto_rejected_password = false;
        self.vault_auto_rejected_passphrase = false;
        self.followed = None;
        self.follow_request = None;
        self.sync_terminal_on_list = None;
        self.pending_terminal_cd = None;
        self.remote_entries.clear();
        self.edit = None;
        self.latest_list = 0;
        self.remote_cwd.clear();
        self.remote_edit.clear();
        self.password.zeroize();
        self.passphrase.zeroize();
        self.saved_credentials = false;
        self.active_profile = None;
        self.transport_endpoint = None;
        for job in &mut self.jobs {
            if !job.finished {
                job.cancel.store(true, Ordering::Relaxed);
                job.finished = true;
                job.state = JobState::Phrase("msg.f60fc92b2f4245b3");
            }
        }
        let mut remove_ids = Vec::new();
        for (&edit_id, edit) in self.external_edits.iter_mut() {
            self.external_edit_watcher.remove_tracker(edit_id);
            edit.in_flight_upload = None;
            edit.post_upload_stat_job = None;
            if let Some(reloading) = edit.reloading.take() {
                if edit.latest_pending.is_none() {
                    edit.latest_pending = Some(reloading.previous_conflict.candidate);
                }
            }
            edit.reloading_publish = None;
            if edit.latest_pending.is_some() || edit.sync_state != ExternalEditSyncState::Synced {
                edit.sync_state = ExternalEditSyncState::Deferred {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                };
            } else {
                remove_ids.push(edit_id);
            }
        }
        for edit_id in remove_ids {
            self.external_edits.remove(&edit_id);
        }
        self.external_edit_downloads.clear();
        self.external_edit_prepares.clear();
        self.external_edit_launches.clear();
        self.external_edit_stat_checks.clear();
        self.external_edit_conflicts.clear();
        self.external_edit_rechecks.clear();
        if let Ok(mut set) = self.exclusive_upload_jobs.lock() {
            set.clear();
        }
        self.sftp_sudo_prompt = None;
        self.sftp_sudo_lease = None;
        self.sftp_sudo_probe = None;
        self.keep_awake = None;
        self.status = FileStatus::Phrase("msg.09caf6618138041e");
    }

    pub fn poll(&mut self) {
        if let Some(mut moves) = self.explorer_moves.take() {
            moves.poll_explorer(self);
            self.explorer_moves = Some(moves);
        }
        if let Some(mut commander) = self.commander.take() {
            commander.poll(self);
            self.commander = Some(commander);
        }
        self.drain_worker_conflicts();
        self.poll_pending_conflict_dispatches();
        self.poll_external_edits();
        self.poll_hardlinks();
        self.poll_sftp_sudo_probe();
        self.sync_transfer_keepawake();
        self.local_editor.poll();
        while let Ok(listing) = self.local_receive.try_recv() {
            let path = listing.path.to_string_lossy().into_owned();
            self.panels.local.pending.remove(&path);
            if listing.id == self.panels.root_request {
                self.local_loading = false;
            }
            match listing.result {
                Ok(entries) => {
                    self.panels.local_tree.insert(
                        path.clone(),
                        entries
                            .iter()
                            .map(|entry| sftp::Entry {
                                path: entry.path.to_string_lossy().into_owned(),
                                name: entry.name.clone(),
                                directory: entry.directory,
                                regular: entry.regular,
                                size: Some(entry.size),
                                mode: None,
                                modified: entry.modified,
                            })
                            .collect(),
                    );
                    if listing.id == self.panels.root_request {
                        self.local_revision = listing.id;
                        self.local_cwd = listing.path;
                        self.local_edit = path.clone();
                        self.panels.local.address = path;
                        self.local_entries = entries;
                        self.local_selected = None;
                    }
                }
                Err(error) => {
                    self.panels.local_tree.insert(path, Vec::new());
                    self.set_file_error_detail(FileError::LocalDirectory(format!("{error:#}")));
                }
            }
        }
        let parked_ids: Vec<u64> = self.parked.keys().copied().collect();
        let mut parked_local_refresh = false;
        for tab_id in parked_ids {
            if self
                .parked
                .get(&tab_id)
                .is_some_and(|saved| !saved.parked_conflict_dispatches.is_empty())
            {
                self.with_parked_explorer_slot(tab_id, |mgr| {
                    mgr.poll_pending_conflict_dispatches();
                });
            }
            let parked_events: Vec<_> = self
                .parked
                .get(&tab_id)
                .map(|saved| saved.connection.events.try_iter().take(64).collect())
                .unwrap_or_default();
            if parked_events.is_empty() {
                continue;
            }
            let mut parked_remote_refresh = false;
            for event in parked_events {
                let is_editor_owner = self.editor.owner_tab == Some(tab_id);
                match event {
                    Event::Trust {
                        host,
                        fingerprint,
                        previous_fingerprint,
                        answer,
                    } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.status = FileStatus::Phrase("msg.f265fc6b57b15a22");
                            let confirm_suffix =
                                crate::ssh_dialog::expected_fingerprint_suffix(&fingerprint);
                            saved.challenge = Some(Challenge {
                                host,
                                fingerprint,
                                previous_fingerprint,
                                confirm_suffix,
                                answer,
                            });
                        }
                    }
                    Event::Authentication {
                        source,
                        host,
                        username,
                        mut instructions,
                        prompts,
                        answer,
                    } => {
                        let rejected_cid = self.parked.get_mut(&tab_id).and_then(|saved| {
                            if auth_host_matches_profile(&host, &saved.profile, false) {
                                saved.used_named_credential.take()
                            } else {
                                None
                            }
                        });
                        if let Some(cid) = rejected_cid {
                            self.record_rejected_credential(&cid);
                        }
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            let target_matches =
                                auth_host_matches_profile(&host, &saved.profile, false);
                            if target_matches {
                                if let Some(prev) = saved.vault_auto_submitted.take() {
                                    if prev == sftp::AuthSource::PrivateKey
                                        && source == sftp::AuthSource::PrivateKey
                                    {
                                        saved.vault_auto_rejected_passphrase = true;
                                    } else if matches!(
                                        prev,
                                        sftp::AuthSource::Password | sftp::AuthSource::Server
                                    ) && matches!(
                                        source,
                                        sftp::AuthSource::Password | sftp::AuthSource::Server
                                    ) {
                                        saved.vault_auto_rejected_password = true;
                                    }
                                }
                            }
                            let auto_rejected = target_matches
                                && ((source == sftp::AuthSource::PrivateKey
                                    && saved.vault_auto_rejected_passphrase)
                                    || (matches!(
                                        source,
                                        sftp::AuthSource::Password | sftp::AuthSource::Server
                                    ) && saved.vault_auto_rejected_password));
                            if auto_rejected && instructions.trim().is_empty() {
                                instructions =
                                    crate::i18n::text("msg.80fa428cb9f34ae4").to_owned();
                            }
                            saved.pending_vault_store = None;
                            saved.status = FileStatus::Phrase(Authentication::status_phrase(source));
                            saved.smartcard_touch = None;
                            let responses = (0..prompts.len())
                                .map(|_| Zeroizing::new(String::new()))
                                .collect();
                            saved.authentication = Some(Authentication {
                                source,
                                focus_prompt: true,
                                host,
                                username,
                                instructions,
                                prompts,
                                responses,
                                answer,
                                saved_requested: source == sftp::AuthSource::SmartCardPin
                                    || auto_rejected,
                                vault_unlock_epoch: None,
                                vault_fetching: false,
                                confirm_username: false,
                            });
                        }
                    }
                    Event::AuthRejected { profile } => {
                        let used = self.parked.get_mut(&tab_id).and_then(|saved| {
                            saved.vault_auto_submitted = None;
                            saved.vault_auto_rejected_password = true;
                            saved.used_named_credential.take()
                        });
                        if let Some(cid) = profile.credential_id.as_deref().or(used.as_deref()) {
                            self.record_rejected_credential(cid);
                        }
                    }
                    Event::PasswordAccepted { profile, password } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.used_named_credential = None;
                            saved.vault_auto_submitted = None;
                            saved.vault_auto_rejected_password = false;
                            if let Some(pending) = saved.pending_vault_store.take() {
                                saved.ready_vault_store = Some(pending);
                            }
                        }
                        let matches = self.parked.get(&tab_id).is_some_and(|saved| {
                            vault::profile_key(&saved.profile) == vault::profile_key(&profile)
                                || auth_host_matches_profile(
                                    &format!("{}:{}", profile.host, profile.port),
                                    &saved.profile,
                                    false,
                                )
                        });
                        if matches {
                            self.terminal_passwords.insert(tab_id, password);
                        }
                    }
                    Event::PassphraseAccepted => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.used_named_credential = None;
                            saved.vault_auto_submitted = None;
                            saved.vault_auto_rejected_passphrase = false;
                            if let Some(pending) = saved.pending_vault_store.take() {
                                saved.ready_vault_store = Some(pending);
                            }
                        }
                    }
                    Event::ConnectMethodResolved(method) => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            let origin = saved.profile.clone();
                            saved.profile.options.connect_method = method;
                            self.pending_resolved_connect_method = Some((origin, method));
                        }
                    }
                    Event::Connected { home } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.connected = true;
                            saved.connecting = false;
                            saved.smartcard_touch = None;
                            saved.used_named_credential = None;
                            saved.vault_auto_submitted = None;
                            saved.vault_auto_rejected_password = false;
                            saved.vault_auto_rejected_passphrase = false;
                            if let Some(pending) = saved.pending_vault_store.take() {
                                saved.ready_vault_store = Some(pending);
                            }
                            saved.status = FileStatus::External(format!(
                                "SSH · {}@{}:{}",
                                saved.profile.user, saved.profile.host, saved.profile.port
                            ));
                            saved.explorer_root = home.clone();
                            saved.panel_view.address = home.clone();
                            saved.terminal_path = Some(home.clone());
                            saved.reveal_path = Some(home.clone());
                            saved.cwd = home;
                        }
                    }
                    Event::HostMetrics(metrics) => {
                        self.pending_host_metrics.push((tab_id, metrics));
                    }
                    Event::SearchResults {
                        id,
                        entries,
                        warnings,
                    } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(search) = saved.panel_search.as_mut() {
                                search.accept_remote_results(id, entries, warnings);
                            }
                        }
                    }
                    Event::Listed { id, path, entries } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(requested) = saved.tree_requests.remove(&id) {
                                saved.tree_loading.remove(&requested);
                                saved.tree.insert(requested, entries.clone());
                            }
                            saved.tree_loading.remove(&path);
                            if id == 0 || id >= saved.latest_list {
                                saved.latest_list = id;
                                saved.cwd = path.clone();
                                saved.panel_view.address = saved.explorer_root.clone();
                                saved.entries = entries.clone();
                            }
                            saved.tree.insert(path, entries);
                        }
                    }
                    Event::TerminalOnly => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.connecting = false;
                            saved.connected = false;
                        }
                    }
                    Event::Text { path, text }
                        if (is_editor_owner && self.editor.opening.is_some())
                            || (self.editor.opening.is_none()
                                && self.editor.saving.is_none()
                                && (!self.editor.visible
                                    || self.editor.text == self.editor.original)) =>
                    {
                        self.editor.opening = None;
                        self.editor.owner_tab = Some(tab_id);
                        let new_endpoint = self
                            .parked
                            .get(&tab_id)
                            .and_then(|saved| saved.transport_endpoint.clone());
                        if self.editor.endpoint != new_endpoint {
                            self.editor.password.zeroize();
                        }
                        self.editor.endpoint = new_endpoint;
                        let (normalized, bom, crlf) = normalize_remote_text(&text);
                        self.editor.tools.reset();
                        self.editor.admin = false;
                        self.editor.admin_attempt_sent = false;
                        self.editor.admin_error.clear();
                        self.editor.read_only = false;
                        self.editor.path = path;
                        self.editor.original_raw = text;
                        self.editor.text = normalized.clone();
                        self.editor.original = normalized;
                        self.editor.bom = bom;
                        self.editor.crlf = crlf;
                        self.editor.saved_bom = bom;
                        self.editor.saved_crlf = crlf;
                        self.editor.generation = self.editor.generation.wrapping_add(1);
                        self.editor.saved_at = None;
                        self.editor.just_saved = false;
                        self.editor.confirm_save = false;
                        self.editor.confirm_close = false;
                        self.editor.confirm_exit = false;
                        self.editor.pending_saved_text = None;
                        self.editor.visible = true;
                    }
                    Event::TextSaved(path) if is_editor_owner && self.editor.saving.is_some() => {
                        self.error.clear();
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.error.clear();
                            saved.status = FileStatus::SavedPath(path.clone());
                        }
                        if self.editor.path == path {
                            if let Some((norm, raw)) = self.editor.pending_saved_text.take() {
                                self.editor.original = norm;
                                self.editor.original_raw = raw;
                            } else {
                                self.editor.original.clone_from(&self.editor.text);
                                self.editor.original_raw = format_remote_text(
                                    &self.editor.text,
                                    self.editor.bom,
                                    self.editor.crlf,
                                );
                            }
                            self.editor.saved_bom = self.editor.bom;
                            self.editor.saved_crlf = self.editor.crlf;
                            self.editor.admin = false;
                            self.editor.admin_attempt_sent = false;
                            self.editor.admin_error.clear();
                            self.editor.just_saved = true;
                        }
                    }
                    Event::AdminRequired { id } if is_editor_owner && self.editor.saving == Some(id) => {
                        self.editor.admin = true;
                        if self.editor.admin_account.is_empty() {
                            self.editor.admin_account = "root".into();
                        }
                        self.editor.password.zeroize();
                        self.editor.password_focus = true;
                        self.editor.visible = true;
                    }
                    Event::Started(id) => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.state = JobState::Phrase("msg.599ca07b8dd27529");
                            }
                        }
                    }
                    Event::Item { id, path } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.completed_bytes = job.completed_bytes.saturating_add(job.done);
                                job.item = Some(path);
                                job.done = 0;
                                job.total = 0;
                                if !job.deleting_tree {
                                    job.state = JobState::Phrase("msg.5ea5c68f20d4860a");
                                }
                            }
                        }
                    }
                    Event::Phase { id, label } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.deleting_tree = label == sftp::Phase::DeleteTree;
                                job.state = JobState::Phrase(label.display_key());
                                if label == sftp::Phase::VerifyPrefix {
                                    job.done = 0;
                                    job.total = 0;
                                }
                            }
                        }
                    }
                    Event::Retrying {
                        id,
                        attempt,
                        seconds,
                    } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.completed_bytes = 0;
                                job.done = 0;
                                job.total = 0;
                                job.transfer_total = None;
                                job.state = JobState::Retrying { attempt, seconds };
                            }
                        }
                    }
                    Event::TransferSize { id, total } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.transfer_total = Some(total);
                            }
                        }
                    }
                    Event::Progress { id, done, total } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.done = done;
                                job.total = total;
                            }
                        }
                    }
                    Event::ConflictSkipped { id } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.skipped = true;
                            }
                        }
                    }
                    Event::FailureDetail { id, error } => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.pending_failures.insert(id, error);
                        }
                    }
                    Event::Finished { id } => {
                        if is_editor_owner && self.editor.saving == Some(id) {
                            self.editor.saving = None;
                        }
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.finished = true;
                                job.succeeded = true;
                                job.state = JobState::Phrase("msg.ef05d57959cfde50");
                                let _ = job.retry.take();
                                if job.refresh {
                                    parked_local_refresh = true;
                                    parked_remote_refresh = true;
                                }
                            }
                        }
                    }
                    Event::Failed { id, message } => {
                        let detail = self
                            .parked
                            .get_mut(&tab_id)
                            .and_then(|saved| saved.pending_failures.remove(&id));
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(requested) = saved.tree_requests.remove(&id) {
                                saved.tree_loading.remove(&requested);
                                saved.tree.insert(requested, Vec::new());
                            }
                            if let Some(job) = saved.jobs.iter_mut().find(|j| j.id == id) {
                                job.finished = true;
                                job.state = match &detail {
                                    Some(error) => JobState::Failure(error.clone()),
                                    None => JobState::External(message.clone()),
                                };
                                if job.refresh {
                                    parked_local_refresh = true;
                                    parked_remote_refresh = true;
                                }
                            }
                        }
                        let waiting_for_account =
                            is_editor_owner && self.editor.saving == Some(id) && self.editor.admin;
                        if is_editor_owner {
                            if self.editor.opening == Some(id) {
                                self.editor.opening = None;
                                if !self.editor.visible {
                                    self.editor.owner_tab = None;
                                }
                            }
                            if self.editor.saving == Some(id) {
                                self.editor.saving = None;
                                self.editor.pending_saved_text = None;
                                if waiting_for_account && self.editor.admin_attempt_sent {
                                    self.editor.admin_error = message.clone();
                                }
                                self.editor.admin_attempt_sent = false;
                            }
                            if !waiting_for_account {
                                self.error = message.clone();
                                self.error_phrase = None;
                                self.error_detail = detail.map(|error| {
                                    (self.error.clone(), FileError::RemoteOperation(error))
                                });
                            }
                        }
                        if !waiting_for_account {
                            if let Some(saved) = self.parked.get_mut(&tab_id) {
                                saved.error = message;
                            }
                        }
                    }
                    Event::ConnectionFailed(message) => {
                        let rejected_cid = self.parked.get_mut(&tab_id).and_then(|saved| {
                            let cid = (!saved.connected)
                                .then(|| saved.used_named_credential.take())
                                .flatten();
                            saved.connecting = false;
                            saved.challenge = None;
                            saved.authentication = None;
                            saved.smartcard_touch = None;
                            saved.pending_vault_store = None;
                            saved.ready_vault_store = None;
                            saved.vault_auto_submitted = None;
                            while let Some(mut pending) = saved.parked_conflicts.pop_front() {
                                pending.cancel();
                            }
                            saved.parked_conflict_dispatches.clear();
                            saved.error = message;
                            saved.status = FileStatus::Phrase("msg.119f4ad16eeb9188");
                            cid
                        });
                        if let Some(cid) = rejected_cid {
                            self.record_rejected_credential(&cid);
                        }
                    }
                    Event::Disconnected => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            saved.connected = false;
                            saved.connecting = false;
                            saved.challenge = None;
                            saved.authentication = None;
                            saved.smartcard_touch = None;
                            saved.pending_vault_store = None;
                            saved.ready_vault_store = None;
                            saved.vault_auto_submitted = None;
                            while let Some(mut pending) = saved.parked_conflicts.pop_front() {
                                pending.cancel();
                            }
                            saved.parked_conflict_dispatches.clear();
                            for job in &mut saved.jobs {
                                if !job.finished {
                                    job.cancel.store(true, Ordering::Relaxed);
                                    job.finished = true;
                                    job.state = JobState::Phrase("msg.f60fc92b2f4245b3");
                                }
                            }
                        }
                        if is_editor_owner
                            && (self.editor.saving.is_some() || self.editor.opening.is_some())
                        {
                            self.editor.saving = None;
                            self.editor.opening = None;
                            self.editor.pending_saved_text = None;
                            self.editor.admin = false;
                            self.editor.admin_attempt_sent = false;
                            self.editor.admin_error.clear();
                            self.set_file_error_phrase("msg.f60fc92b2f4245b3");
                        }
                    }
                    Event::Diagnostic { message, is_error } => {
                        if let Some(saved) = self.parked.get(&tab_id) {
                            let protocol = if self.native_terminals.contains(&tab_id) {
                                crate::connection_error_log::Protocol::Ssh
                            } else {
                                crate::connection_error_log::Protocol::Sftp
                            };
                            let endpoint = format!(
                                "{}@{}:{}",
                                saved.profile.user, saved.profile.host, saved.profile.port
                            );
                            self.pending_connection_errors.push((
                                protocol,
                                saved.profile.name.clone(),
                                endpoint,
                                message,
                                is_error,
                            ));
                        }
                    }
                    Event::SmartCardTouch(message) => {
                        if let Some(saved) = self.parked.get_mut(&tab_id) {
                            if let Some(text) = &message {
                                saved.status = FileStatus::External(text.clone());
                            }
                            saved.smartcard_touch = message;
                        }
                    }
                    _ => {}
                }
            }
            if parked_remote_refresh {
                if self
                    .parked
                    .get(&tab_id)
                    .is_some_and(|saved| saved.connected)
                {
                    self.with_parked_explorer_slot(tab_id, |mgr| {
                        mgr.refresh_remote_in_place();
                    });
                }
            }
        }
        let events: Vec<_> = self
            .connection
            .as_ref()
            .map(|c| c.events.try_iter().take(256).collect())
            .unwrap_or_default();
        let mut refresh = false;
        let mut journal_changed = false;
        for event in events {
            match event {
                Event::Trust {
                    host,
                    fingerprint,
                    previous_fingerprint,
                    answer,
                } => {
                    self.status = FileStatus::Phrase("msg.f265fc6b57b15a22");

                    let confirm_suffix =
                        crate::ssh_dialog::expected_fingerprint_suffix(&fingerprint);
                    self.challenge = Some(Challenge {
                        host,
                        fingerprint,
                        previous_fingerprint,
                        confirm_suffix,
                        answer,
                    });
                }
                Event::Authentication {
                    source,
                    host,
                    username,
                    mut instructions,
                    prompts,
                    answer,
                } => {
                    let target_matches = self.active_profile.as_ref().is_some_and(|profile| {
                        auth_host_matches_profile(&host, profile, self.ftp_mode)
                    });
                    if target_matches {
                        if let Some(cid) = self.active_used_named_credential.take() {
                            self.record_rejected_credential(&cid);
                        }
                        if let Some(prev) = self.vault_auto_submitted.take() {
                            if prev == sftp::AuthSource::PrivateKey
                                && source == sftp::AuthSource::PrivateKey
                            {
                                self.vault_auto_rejected_passphrase = true;
                            } else if matches!(
                                prev,
                                sftp::AuthSource::Password | sftp::AuthSource::Server
                            ) && matches!(
                                source,
                                sftp::AuthSource::Password | sftp::AuthSource::Server
                            ) {
                                self.vault_auto_rejected_password = true;
                            }
                        }
                    }
                    let auto_rejected = target_matches
                        && ((source == sftp::AuthSource::PrivateKey
                            && self.vault_auto_rejected_passphrase)
                            || (matches!(
                                source,
                                sftp::AuthSource::Password | sftp::AuthSource::Server
                            ) && self.vault_auto_rejected_password));
                    if auto_rejected && instructions.trim().is_empty() {
                        instructions = crate::i18n::text("msg.80fa428cb9f34ae4").to_owned();
                    }
                    self.pending_vault_store = None;
                    self.smartcard_touch = None;
                    self.status = FileStatus::Phrase(Authentication::status_phrase(source));

                    let responses = (0..prompts.len())
                        .map(|_| Zeroizing::new(String::new()))
                        .collect();
                    self.authentication = Some(Authentication {
                        source,
                        focus_prompt: true,
                        host,
                        username,
                        instructions,
                        prompts,
                        responses,
                        answer,
                        saved_requested: source == sftp::AuthSource::SmartCardPin || auto_rejected,
                        vault_unlock_epoch: None,
                        vault_fetching: false,
                        confirm_username: false,
                    });
                }
                Event::AuthRejected { profile } => {
                    let used = self.active_used_named_credential.take();
                    self.vault_auto_submitted = None;
                    self.vault_auto_rejected_password = true;
                    if !self.ftp_mode {
                        self.push_connection_log(
                            true,
                            format!(
                                "Authentication rejected by {}:{}",
                                profile.host, profile.port
                            ),
                        );
                    }
                    let rejected_key = vault::profile_key(&profile);
                    let named_key = profile
                        .credential_id
                        .as_deref()
                        .or(used.as_deref())
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(vault::named_credential_key);
                    if self.login_secret.as_ref().is_some_and(|(stored, _)| {
                        stored == &rejected_key
                            || self.credential_scope.as_deref() == Some(stored.as_str())
                            || named_key.as_deref() == Some(stored.as_str())
                    }) {
                        self.login_secret = None;
                    }
                    if let Some(cid) = profile.credential_id.as_deref().or(used.as_deref()) {
                        self.record_rejected_credential(cid);
                    }
                }
                Event::PasswordAccepted { profile, password } => {
                    self.active_used_named_credential = None;
                    self.vault_auto_submitted = None;
                    self.vault_auto_rejected_password = false;
                    if let Some(pending) = self.pending_vault_store.take() {
                        self.ready_vault_store = Some(pending);
                    }
                    let same_endpoint = self.active_profile.as_ref().is_some_and(|active| {
                        vault::profile_key(active) == vault::profile_key(&profile)
                            || auth_host_matches_profile(
                                &format!("{}:{}", profile.host, profile.port),
                                active,
                                self.ftp_mode,
                            )
                    });
                    if same_endpoint {
                        if let Some(scope) = self
                            .credential_scope
                            .clone()
                            .or_else(|| self.active_profile.as_ref().map(vault::profile_key))
                        {
                            self.login_secret = Some((scope, password.clone()));
                        }
                        if let Some(tab) = self.active_terminal {
                            self.terminal_passwords.insert(tab, password);
                        }
                    }
                }
                Event::PassphraseAccepted => {
                    self.active_used_named_credential = None;
                    self.vault_auto_submitted = None;
                    self.vault_auto_rejected_passphrase = false;
                    if let Some(pending) = self.pending_vault_store.take() {
                        self.ready_vault_store = Some(pending);
                    }
                }
                Event::ConnectMethodResolved(method) => {
                    if let Some(profile) = &mut self.active_profile {
                        let origin = profile.clone();
                        profile.options.connect_method = method;
                        self.pending_resolved_connect_method = Some((origin, method));
                    }
                }
                Event::Connected { home } => {
                    self.connected = true;
                    self.connecting = false;
                    self.ftp_auth_tls_rejected = false;
                    self.smartcard_touch = None;
                    self.active_used_named_credential = None;
                    self.vault_auto_submitted = None;
                    self.vault_auto_rejected_password = false;
                    self.vault_auto_rejected_passphrase = false;
                    if let Some(pending) = self.pending_vault_store.take() {
                        self.ready_vault_store = Some(pending);
                    }
                    self.push_connection_log(false, format!("Connected (home: {home})"));
                    let protocol = if self.active_terminal.is_some() {
                        "SSH"
                    } else if self.ftp_mode {
                        "FTP"
                    } else if self.compatibility {
                        "SCP"
                    } else {
                        "SFTP"
                    };
                    self.status = self
                        .active_profile
                        .as_ref()
                        .map(|p| {
                            FileStatus::External(format!(
                                "{protocol} · {}@{}:{}",
                                p.user, p.host, p.port
                            ))
                        })
                        .unwrap_or(FileStatus::Connected(protocol));
                    self.explorer_root = home.clone();
                    self.panels.remote.address = home.clone();
                    self.panels.remote.selection = Default::default();
                    self.terminal_path = Some(home.clone());
                    self.reveal_path = Some(home.clone());
                    self.remote_cwd = home.clone();
                    self.remote_edit = home.clone();
                    self.shell_cwd_mapper = crate::sftp_shell_adapter::ShellCwdMapper::new(
                        self.sftp_root_prefix.clone(),
                        home.clone(),
                    );
                    self.recent_navigation = None;
                    self.follow_terminal = self
                        .active_profile
                        .as_ref()
                        .is_none_or(|profile| profile.options.follow_directory);
                    self.recent_directories.load();
                    if let Some(initial) = self
                        .pending_initial_path
                        .take()
                        .filter(|path| !path.is_empty() && path != &home)
                    {
                        self.navigate_recent(initial);
                    } else if let Some(path) = self
                        .recent_endpoint()
                        .and_then(|key| self.recent_directories.get(&key).first().cloned())
                        .filter(|path| path != &home)
                    {
                        self.navigate_recent(path);
                    }
                }
                Event::HostMetrics(metrics) => {
                    if let Some(tab_id) = self.active_terminal {
                        self.pending_host_metrics.push((tab_id, metrics));
                    }
                }
                Event::TerminalOnly => {
                    self.connecting = false;
                    self.connected = false;
                    if self
                        .active_profile
                        .as_ref()
                        .is_some_and(|profile| !profile.options.sftp_browser_enabled())
                    {
                        self.status = FileStatus::Phrase("msg.46bb01d8ec67b806");
                    }
                }
                Event::Text { path, text } => {
                    self.editor.opening = None;
                    self.editor.owner_tab = self.active_terminal;
                    let new_endpoint = self.active_endpoint();
                    if self.editor.endpoint != new_endpoint {
                        self.editor.password.zeroize();
                    }
                    self.editor.endpoint = new_endpoint;
                    let (normalized, bom, crlf) = normalize_remote_text(&text);
                    self.editor.tools.reset();
                    self.editor.reader_mode = crate::text_editor::ReaderMode::Edit;
                    self.editor.markdown_view = Default::default();
                    self.editor.diff_view = Default::default();
                    self.editor.json_view = Default::default();
                    self.editor.pending_markdown_action = None;
                    let is_json = Path::new(&path)
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| {
                            matches!(
                                e.to_ascii_lowercase().as_str(),
                                "json" | "ndjson" | "jsonl"
                            )
                        });
                    self.editor.admin = false;
                    self.editor.admin_attempt_sent = false;
                    self.editor.admin_error.clear();
                    self.editor.read_only = self.ftp_mode;
                    self.editor.path = path;
                    self.editor.original_raw = text;
                    self.editor.text = normalized.clone();
                    self.editor.original = normalized;
                    if is_json {
                        let _ = self.editor.json_view.load(&self.editor.text);
                    }
                    self.editor.bom = bom;
                    self.editor.crlf = crlf;
                    self.editor.saved_bom = bom;
                    self.editor.saved_crlf = crlf;
                    self.editor.generation = self.editor.generation.wrapping_add(1);
                    self.editor.saved_at = None;
                    self.editor.just_saved = false;
                    self.editor.confirm_save = false;
                    self.editor.confirm_close = false;
                    self.editor.confirm_exit = false;
                    self.editor.pending_saved_text = None;
                    self.editor.visible = true;
                }
                Event::TextSaved(path) => {
                    self.error.clear();
                    if self.editor.path == path {
                        if let Some((saved_norm, saved_raw)) = self.editor.pending_saved_text.take() {
                            self.editor.original = saved_norm;
                            self.editor.original_raw = saved_raw;
                        } else {
                            self.editor.original.clone_from(&self.editor.text);
                            self.editor.original_raw = format_remote_text(
                                &self.editor.text,
                                self.editor.bom,
                                self.editor.crlf,
                            );
                        }
                        self.editor.saved_bom = self.editor.bom;
                        self.editor.saved_crlf = self.editor.crlf;
                        self.editor.admin = false;
                        self.editor.admin_attempt_sent = false;
                        self.editor.admin_error.clear();
                        self.editor.just_saved = true;
                    }
                    self.status = FileStatus::SavedPath(path);
                }
                Event::AdminRequired { id } => {
                    if self.editor.saving == Some(id) {
                        self.editor.admin = true;
                        if self.editor.admin_account.is_empty() {
                            self.editor.admin_account = "root".into();
                        }
                        self.editor.password.zeroize();
                        self.editor.password_focus = true;
                        self.editor.visible = true;
                    }
                }
                Event::SearchResults {
                    id,
                    entries,
                    warnings,
                } => self.accept_name_search(id, entries, warnings),
                Event::Listed { id, path, entries } => {
                    self.handle_external_edit_stat_listed(id, &entries);
                    if let Some(requested) = self.tree_requests.remove(&id) {
                        self.tree_loading.remove(&requested);
                        self.tree.insert(requested, entries.clone());
                    }
                    self.tree_loading.remove(&path);
                    self.tree.insert(path.clone(), entries.clone());
                    if id == self.latest_list {
                        let synced_tab = self
                            .sync_terminal_on_list
                            .filter(|(list_id, _)| *list_id == id)
                            .map(|(_, tab)| tab);
                        if synced_tab.is_some() {
                            self.sync_terminal_on_list = None;
                            self.explorer_root.clone_from(&path);
                            self.reveal_path = Some(path.clone());
                            self.panels.remote.selection = Default::default();
                        }
                        if self.recent_navigation.take() == Some(id) {
                            self.explorer_root.clone_from(&path);
                            self.reveal_path = Some(path.clone());
                            self.panels.remote.selection = Default::default();
                            if let Some(key) = self.recent_endpoint() {
                                self.recent_directories.record(key, &path);
                            }
                        }
                        if let Some(tab) = synced_tab {
                            if self.follow_terminal
                                && self.active_terminal == Some(tab)
                                && !self
                                    .terminal_path
                                    .as_deref()
                                    .is_some_and(|cur| same_remote_path(cur, &path))
                            {
                                self.pending_terminal_cd = Some((tab, path.clone()));
                            }
                        }
                        self.remote_revision = id;
                        self.remote_cwd = path.clone();
                        self.remote_edit = path.clone();
                        self.panels.remote.address = self.explorer_root.clone();
                        self.remote_entries = entries;
                    }
                }
                Event::Started(id) => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.state = JobState::Phrase("msg.599ca07b8dd27529");
                    }
                }
                Event::Item { id, path } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.completed_bytes = job.completed_bytes.saturating_add(job.done);
                        job.item = Some(path);
                        job.done = 0;
                        job.total = 0;
                        if !job.deleting_tree {
                            job.state = JobState::Phrase("msg.5ea5c68f20d4860a");
                        }
                    }
                }
                Event::Phase { id, label } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.deleting_tree = label == sftp::Phase::DeleteTree;
                        job.state = JobState::Phrase(label.display_key());
                        if label == sftp::Phase::VerifyPrefix {
                            job.done = 0;
                            job.total = 0;
                        }
                    }
                }
                Event::Retrying {
                    id,
                    attempt,
                    seconds,
                } => {
                    if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                        job.completed_bytes = 0;
                        job.done = 0;
                        job.total = 0;
                        job.transfer_total = None;
                        job.state = JobState::Retrying { attempt, seconds };
                    }
                }
                Event::TransferSize { id, total } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.transfer_total = Some(total);
                    }
                }
                Event::Progress { id, done, total } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.done = done;
                        job.total = total;
                    }
                }
                Event::ConflictSkipped { id } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.skipped = true;
                    }
                }
                Event::Finished { id } => {
                    if self.editor.saving == Some(id) {
                        self.editor.saving = None;
                    }
                    if self.follow_request == Some(id) {
                        self.follow_request = None;
                    }
                    if let Some((epoch, ids)) = self.panels.pending_remote_cut_clear.as_mut() {
                        if let Some(pos) = ids.iter().position(|&job_id| job_id == id) {
                            ids.swap_remove(pos);
                            if ids.is_empty() {
                                let epoch = *epoch;
                                self.panels.pending_remote_cut_clear = None;
                                if self
                                    .panels
                                    .clipboard
                                    .as_ref()
                                    .is_some_and(|clip| clip.epoch == epoch)
                                {
                                    self.panels.clipboard = None;
                                    self.panels.cleared_clipboard_epoch = Some(epoch);
                                }
                            }
                        }
                    }
                    let mut finished_batch = None;
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.finished = true;
                        job.succeeded = true;
                        job.state = JobState::Phrase("msg.ef05d57959cfde50");
                        journal_changed |= job.retry.take().is_some();
                        refresh |= job.refresh;
                        finished_batch = job.batch_id;
                    }
                    if let Some(batch_id) = finished_batch {
                        self.maybe_clear_conflict_batch(batch_id);
                    }
                    self.handle_external_edit_job_finished(id);
                }
                Event::FailureDetail { id, error } => {
                    self.pending_failures.insert(id, error);
                }
                Event::ConnectionFailureDetail(error) => {
                    if self.ftp_mode
                        && self.ftp_security == crate::ftp::Security::Explicit
                        && ftp_adapter::is_auth_tls_rejected(&error)
                    {
                        self.ftp_auth_tls_rejected = true;
                    }
                    self.pending_connection_failure = Some(error);
                }
                Event::NoticeDetail {
                    kind,
                    error,
                    original,
                } => {
                    self.pending_notice = Some((kind, error, original));
                }
                Event::Failed { id, message } => {
                    let detail = self.pending_failures.remove(&id);
                    let waiting_for_account = self.editor.saving == Some(id) && self.editor.admin;
                    if self.editor.opening == Some(id) {
                        self.editor.opening = None;
                        if !self.editor.visible {
                            self.editor.owner_tab = None;
                        }
                    }
                    if let Some(requested) = self.tree_requests.remove(&id) {
                        self.tree_loading.remove(&requested);
                        self.tree.insert(requested, Vec::new());
                    }
                    if self.editor.saving == Some(id) {
                        self.editor.saving = None;
                        self.editor.pending_saved_text = None;
                        if waiting_for_account && self.editor.admin_attempt_sent {
                            self.editor.admin_error = message.clone();
                        }
                        self.editor.admin_attempt_sent = false;
                    }
                    if let Some((_, ids)) = self.panels.pending_remote_cut_clear.as_ref() {
                        if ids.contains(&id) {
                            self.panels.pending_remote_cut_clear = None;
                        }
                    }
                    if self.follow_request == Some(id) {
                        self.follow_request = None;
                    }
                    let is_external_edit_job = self.handle_external_edit_job_failed(id, &message);
                    let mut conflict_retry = None;
                    let mut failed_batch = None;
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        failed_batch = job.batch_id;
                        if !is_external_edit_job
                            && !self.ftp_mode
                            && !self.is_openssh_sftp
                            && detail
                                .as_deref()
                                .is_some_and(is_already_exists_transfer_error)
                        {
                            if let Some(saved) = job.retry.clone() {
                                match saved.operation {
                                    Operation::Upload {
                                        local,
                                        remote,
                                        directory: false,
                                        options,
                                        protocol,
                                    } if !options.overwrite => {
                                        conflict_retry = Some((
                                            true,
                                            local,
                                            remote,
                                            options,
                                            protocol,
                                            job.batch_id.unwrap_or(id),
                                            job.expected_bytes,
                                            job.label.clone(),
                                        ));
                                    }
                                    Operation::Download {
                                        remote,
                                        local,
                                        directory: false,
                                        options,
                                        protocol,
                                    } if !options.overwrite => {
                                        conflict_retry = Some((
                                            false,
                                            local,
                                            remote,
                                            options,
                                            protocol,
                                            job.batch_id.unwrap_or(id),
                                            job.expected_bytes,
                                            job.label.clone(),
                                        ));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        job.finished = true;
                        if conflict_retry.is_some() {
                            job.succeeded = true;
                            job.state = JobState::Phrase("msg.ef05d57959cfde50");
                            journal_changed |= job.retry.take().is_some();
                        } else {
                            job.state = match &detail {
                                Some(error) => JobState::Failure(error.clone()),
                                None => JobState::External(message.clone()),
                            };
                        }
                        refresh |= job.refresh;
                    }
                    if let Some((is_upload, local, remote, options, protocol, batch_id, expected_bytes, label)) =
                        conflict_retry
                    {
                        let remote_host = self
                            .active_profile
                            .as_ref()
                            .map(|p| p.host.clone())
                            .unwrap_or_else(|| "sftp".to_owned());
                        let local_meta = std::fs::symlink_metadata(&local).ok();
                        let remote_entry = self.remote_entry_in_tree(&remote);
                        let (source_meta, target_meta, is_prod) = if is_upload {
                            (
                                crate::transfer_stage::ConflictSideMeta {
                                    host: "local".to_owned(),
                                    path: local.to_string_lossy().into_owned(),
                                    size: local_meta.as_ref().map(|m| m.len()),
                                    mtime: local_meta
                                        .as_ref()
                                        .and_then(|m| system_time_secs(m.modified().ok())),
                                },
                                crate::transfer_stage::ConflictSideMeta {
                                    host: remote_host,
                                    path: remote.clone(),
                                    size: remote_entry.as_ref().and_then(|e| e.size),
                                    mtime: remote_entry.as_ref().and_then(|e| e.modified),
                                },
                                self.is_remote_prod(),
                            )
                        } else {
                            (
                                crate::transfer_stage::ConflictSideMeta {
                                    host: remote_host,
                                    path: remote.clone(),
                                    size: remote_entry.as_ref().and_then(|e| e.size),
                                    mtime: remote_entry.as_ref().and_then(|e| e.modified),
                                },
                                crate::transfer_stage::ConflictSideMeta {
                                    host: "local".to_owned(),
                                    path: local.to_string_lossy().into_owned(),
                                    size: local_meta.as_ref().map(|m| m.len()),
                                    mtime: local_meta
                                        .as_ref()
                                        .and_then(|m| system_time_secs(m.modified().ok())),
                                },
                                false,
                            )
                        };
                        let prompt = crate::transfer_stage::ConflictPrompt {
                            id: self.next_conflict_prompt_id(),
                            batch_id,
                            source: source_meta,
                            target: target_meta,
                            is_prod,
                        };
                        let owner_tab = self.active_terminal;
                        let endpoint = self.active_endpoint();
                        let rx = self.push_conflict_prompt_scoped(
                            prompt.clone(),
                            owner_tab,
                            endpoint.clone(),
                        );
                        if is_upload {
                            self.pending_conflict_dispatches.push(
                                PendingConflictDispatch::Upload {
                                    prompt,
                                    rx,
                                    local,
                                    directory: false,
                                    options,
                                    protocol,
                                    batch_id,
                                    expected_bytes,
                                    label,
                                    owner_tab,
                                    endpoint,
                                },
                            );
                        } else {
                            self.pending_conflict_dispatches.push(
                                PendingConflictDispatch::Download {
                                    prompt,
                                    rx,
                                    remote,
                                    directory: false,
                                    options,
                                    protocol,
                                    batch_id,
                                    expected_bytes,
                                    label,
                                    owner_tab,
                                    endpoint,
                                },
                            );
                        }
                    } else {
                        if let Some(batch_id) = failed_batch {
                            self.maybe_clear_conflict_batch(batch_id);
                        }
                        if !waiting_for_account {
                            self.error = message;
                            self.error_phrase = None;
                            self.error_detail = detail
                                .map(|error| (self.error.clone(), FileError::RemoteOperation(error)));
                        }
                    }
                }
                Event::ConnectionFailed(message) => {
                    if !self.connected {
                        if let Some(cid) = self.active_used_named_credential.take() {
                            self.record_rejected_credential(&cid);
                        }
                    }
                    self.connecting = false;
                    self.challenge = None;
                    self.authentication = None;
                    self.smartcard_touch = None;
                    self.pending_vault_store = None;
                    self.ready_vault_store = None;
                    self.vault_auto_submitted = None;
                    let is_native_terminal = self
                        .active_terminal
                        .is_some_and(|tab| self.native_terminals.contains(&tab));
                    if !is_native_terminal {
                        self.push_connection_log(true, message.clone());
                    }
                    self.error = message;
                    self.error_phrase = None;
                    self.error_detail = self
                        .pending_connection_failure
                        .take()
                        .map(|error| (self.error.clone(), FileError::RemoteOperation(error)));
                    self.status = FileStatus::Phrase("msg.119f4ad16eeb9188");
                }
                Event::Notice(message) => {
                    self.status = if self
                        .pending_notice
                        .as_ref()
                        .is_some_and(|(_, _, original)| *original == message)
                    {
                        let (kind, error, _) =
                            self.pending_notice.take().expect("matching notice exists");
                        FileStatus::Notice(kind, error)
                    } else {
                        FileStatus::External(message)
                    };
                }
                Event::Diagnostic { message, is_error } => {
                    self.push_connection_log(is_error, message);
                }
                Event::Disconnected => {
                    let failed = matches!(&self.status, FileStatus::Phrase("msg.119f4ad16eeb9188"));
                    let was_connected = self.connected;
                    let tls_rejected = self.ftp_auth_tls_rejected;
                    self.disconnect();
                    if failed {
                        self.status = FileStatus::Phrase("msg.119f4ad16eeb9188");
                        self.ftp_auth_tls_rejected = tls_rejected;
                    }
                    if was_connected {
                        self.push_connection_log(false, "Disconnected".into());
                    }
                }
                Event::SmartCardTouch(message) => {
                    if let Some(text) = &message {
                        self.status = FileStatus::External(text.clone());
                    }
                    self.smartcard_touch = message;
                }
            }
        }
        if journal_changed {
            self.sync_journal();
        }
        if refresh || parked_local_refresh {
            self.refresh_local_in_place();
        }
        if refresh && self.connected {
            self.refresh_remote_in_place();
        }
    }

    pub fn take_resolved_connect_method(
        &mut self,
    ) -> Option<(Session, crate::ssh_options::ConnectMethod)> {
        self.pending_resolved_connect_method.take()
    }

    pub fn clear_saved_credentials(&mut self) {
        if self.saved_credentials {
            self.password.zeroize();
            self.passphrase.zeroize();
            self.saved_credentials = false;
        }
    }

    pub fn fill_saved(
        &mut self,
        key: &str,
        credentials: &mut vault::Credentials,
        profiles: &[Session],
    ) {
        if let Some(commander) = &mut self.commander {
            commander.fill_saved(key, credentials, profiles);
        }
        for saved in self.parked.values_mut() {
            let Some(auth) = &mut saved.authentication else {
                continue;
            };
            if !auth.accepts_password() || auth.is_retry() {
                continue;
            }
            let is_target_host = auth_host_matches_profile(&auth.host, &saved.profile, false);
            let named_match = is_target_host
                && saved
                    .profile
                    .credential_id
                    .as_deref()
                    .is_some_and(|cid| vault::named_credential_key(cid) == key);
            let auth_key_matches = if named_match {
                true
            } else if is_target_host {
                let mut requested = saved.profile.clone();
                requested.user = auth.username.clone();
                saved.credential_scope.as_deref() == Some(key)
                    || saved.legacy_credential_scope.as_deref() == Some(key)
                    || vault::profile_key(&requested) == key
            } else if let Some((h, p_str)) = auth.host.rsplit_once(':') {
                p_str.parse::<u16>().ok().is_some_and(|port| {
                    let hop = Session {
                        host: h.trim_matches(['[', ']']).to_owned(),
                        port,
                        user: auth.username.clone(),
                        ..Session::default()
                    };
                    vault::profile_key(&hop) == key
                })
            } else {
                false
            };
            if auth_key_matches && auth.responses.iter().all(|r| r.is_empty()) {
                let secret = if auth.source == sftp::AuthSource::PrivateKey {
                    credentials.passphrase.clone()
                } else {
                    credentials.password.clone()
                };
                if auth.responses.len() == 1
                    && auth.prompts.len() == 1
                    && !auth.prompts[0].echo
                    && !secret.is_empty()
                {
                    if let Some(authentication) = saved.authentication.take() {
                        if named_match {
                            saved.used_named_credential = saved.profile.credential_id.clone();
                        }
                        if is_target_host {
                            saved.vault_auto_submitted = Some(authentication.source);
                        }
                        let _ = authentication
                            .answer
                            .send(Some(vec![Zeroizing::new(secret)]));
                        saved.status = FileStatus::Phrase("msg.ce62c108cf9a39c1");
                    }
                }
            }
        }
        if let (Some(profile), Some(auth)) = (&self.active_profile, &mut self.authentication) {
            let is_target_host = auth_host_matches_profile(&auth.host, profile, self.ftp_mode);
            let named_match = is_target_host
                && profile
                    .credential_id
                    .as_deref()
                    .is_some_and(|cid| vault::named_credential_key(cid) == key);
            let main_matches = is_target_host && {
                let mut requested = profile.clone();
                requested.user = auth.username.clone();
                named_match
                    || self.credential_scope.as_deref() == Some(key)
                    || self.legacy_credential_scope.as_deref() == Some(key)
                    || vault::profile_key(&requested) == key
            };
            let jump_matches = !main_matches
                && auth.host.rsplit_once(':').is_some_and(|(h, p_str)| {
                    p_str.parse::<u16>().ok().is_some_and(|port| {
                        let hop = Session {
                            host: h.trim_matches(['[', ']']).to_owned(),
                            port,
                            user: auth.username.clone(),
                            ..Session::default()
                        };
                        vault::profile_key(&hop) == key
                    })
                });
            if auth.accepts_password() && !auth.is_retry() && (main_matches || jump_matches) {
                if auth.responses.iter().any(|response| !response.is_empty()) {
                    return;
                }
                let secret_field = if auth.source == sftp::AuthSource::PrivateKey {
                    if !credentials.passphrase.is_empty() {
                        &mut credentials.passphrase
                    } else if self
                        .credential_scope
                        .as_deref()
                        .is_some_and(|scope| scope.starts_with("sftp:") || scope.starts_with("ftp:"))
                    {
                        &mut credentials.password
                    } else {
                        &mut credentials.passphrase
                    }
                } else {
                    &mut credentials.password
                };
                if (jump_matches || named_match || auth.username == profile.user)
                    && auth.responses.len() == 1
                    && auth.prompts.len() == 1
                    && !auth.prompts[0].echo
                    && !secret_field.is_empty()
                {
                    let secret = Zeroizing::new(std::mem::take(secret_field));
                    let named_cid = named_match
                        .then(|| profile.credential_id.clone())
                        .flatten();
                    if let Some(authentication) = self.authentication.take() {
                        if main_matches {
                            self.saved_credentials = true;
                            self.credential_profile = Some(key.to_owned());
                            self.vault_auto_submitted = Some(authentication.source);
                        }
                        if named_cid.is_some() {
                            self.active_used_named_credential = named_cid;
                        }
                        let _ = authentication.answer.send(Some(vec![secret]));
                        self.status = FileStatus::Phrase("msg.ce62c108cf9a39c1");
                    }
                    return;
                }
                if let Some(response) = auth.responses.first_mut() {
                    if !secret_field.is_empty() {
                        **response = std::mem::take(secret_field);
                    }
                    auth.vault_fetching = false;
                    auth.focus_prompt = true;
                    if main_matches && (named_match || auth.username == profile.user) {
                        self.saved_credentials = true;
                        self.credential_profile = Some(key.to_owned());
                    }
                }
                return;
            }
        }
        if let (Some(profile), Some(authentication)) = (&self.active_profile, &mut self.authentication)
        {
            let is_target_host =
                auth_host_matches_profile(&authentication.host, profile, self.ftp_mode);
            let named_match = is_target_host
                && profile
                    .credential_id
                    .as_deref()
                    .is_some_and(|cid| vault::named_credential_key(cid) == key);
            let key_matches = named_match
                || self.credential_scope.as_deref() == Some(key)
                || self.legacy_credential_scope.as_deref() == Some(key)
                || vault::profile_key(profile) == key;
            if key_matches
                && (authentication.matches_profile(profile)
                    || (named_match && authentication.accepts_password()))
            {
                let secret_field = if authentication.source == sftp::AuthSource::PrivateKey {
                    if !credentials.passphrase.is_empty() {
                        &mut credentials.passphrase
                    } else if self.credential_scope.is_some()
                        || self.legacy_credential_scope.is_some()
                    {
                        &mut credentials.password
                    } else {
                        &mut credentials.passphrase
                    }
                } else {
                    &mut credentials.password
                };
                if !secret_field.is_empty()
                    && authentication.responses.iter().all(|r| r.is_empty())
                {
                    if let Some(response) = authentication.responses.first_mut() {
                        **response = std::mem::take(secret_field);
                        authentication.vault_fetching = false;
                        authentication.focus_prompt = true;
                    }
                }
                return;
            }
        }
        if self.connecting || self.connected {
            return;
        }
        if profiles.get(self.profile).is_some_and(|p| {
            vault::profile_key(p) == key
                || p.credential_id
                    .as_deref()
                    .is_some_and(|cid| vault::named_credential_key(cid) == key)
        }) {
            self.password.zeroize();
            self.passphrase.zeroize();
            self.password = std::mem::take(&mut credentials.password);
            self.passphrase = std::mem::take(&mut credentials.passphrase);
            self.saved_credentials = true;
            self.credential_profile = Some(key.to_owned());
        }
    }

    pub(crate) fn active_ssh_profile(&self) -> Option<&Session> {
        (!self.ftp_mode)
            .then_some(self.active_profile.as_ref())
            .flatten()
    }

    pub(crate) fn login_passphrase(&self, profile: &Session) -> Zeroizing<String> {
        let key = vault::profile_key(profile);
        let named_key = profile
            .credential_id
            .as_deref()
            .map(str::trim)
            .filter(|cid| !cid.is_empty())
            .map(vault::named_credential_key);
        if self.saved_credentials
            && (self.credential_profile.as_deref() == Some(key.as_str())
                || (named_key.is_some() && self.credential_profile == named_key))
            && !self.passphrase.is_empty()
        {
            return Zeroizing::new(self.passphrase.clone());
        }
        if !self.ftp_mode
            && self.active_profile.as_ref().is_some_and(|active| {
                active.host.eq_ignore_ascii_case(&profile.host)
                    && active.port == profile.port
                    && active.user == profile.user
            })
            && !self.passphrase.is_empty()
        {
            return Zeroizing::new(self.passphrase.clone());
        }
        Zeroizing::new(String::new())
    }

    pub(crate) fn login_password(&self, profile: &Session) -> Zeroizing<String> {
        let key = vault::profile_key(profile);
        let named_key = profile
            .credential_id
            .as_deref()
            .map(str::trim)
            .filter(|cid| !cid.is_empty())
            .map(vault::named_credential_key);
        if let Some((stored, password)) = &self.login_secret {
            if (stored == &key || named_key.as_deref() == Some(stored.as_str()))
                && !password.is_empty()
            {
                return password.clone();
            }
        }
        if self.saved_credentials
            && (self.credential_profile.as_deref() == Some(key.as_str())
                || (named_key.is_some() && self.credential_profile == named_key))
            && !self.password.is_empty()
        {
            return Zeroizing::new(self.password.clone());
        }
        Zeroizing::new(String::new())
    }

    pub fn offer_password(&mut self, profile: Session, password: Zeroizing<String>) {
        if !password.is_empty() {
            self.login_secret = Some((vault::profile_key(&profile), password.clone()));
            self.password_offer = Some((profile, password));
        }
    }

    pub(crate) fn open_file_connection(
        &mut self,
        profile: &crate::ftp_ui::Profile,
        password: &mut Zeroizing<String>,
        socket: Option<&std::path::Path>,
    ) -> Result<()> {
        let mut commander = self.commander.take().unwrap_or_else(|| {
            let mut commander = panel::Commander::new();
            commander.inherit_local(self);
            commander
        });
        let result = commander.open_file_connection(self, profile, password, socket);
        self.commander = Some(commander);
        if result.is_ok() {
            self.visible = true;
        }
        result
    }
    pub(crate) fn open_network_folder_labeled(
        &mut self,
        path: PathBuf,
        mount_root: Option<PathBuf>,
        label: Option<String>,
    ) -> Result<()> {
        let mut commander = self.commander.take().unwrap_or_else(|| {
            let mut commander = panel::Commander::new();
            commander.inherit_local(self);
            commander
        });
        let result = commander.open_network_folder_labeled(self, path, mount_root, label);
        self.commander = Some(commander);
        if result.is_ok() {
            self.visible = true;
        }
        result
    }
    pub fn show_embedded_ui(
        &mut self,
        ui: &mut egui::Ui,
        sessions: &[Session],
        vault: &mut vault::Manager,
        agent_socket: Option<&std::path::Path>,
    ) {
        let mut commander = self.commander.take().unwrap_or_else(|| {
            let mut commander = panel::Commander::new();
            commander.inherit_local(self);
            commander
        });
        commander.show(ui, self, sessions, vault, agent_socket);
        self.commander = Some(commander);
        self.show_conflict_card(ui);
        self.show_unsynced_external_edits_bar(ui);
        let journal_warning = match &self.journal_warning_detail {
            Some((true, error)) => crate::tr_format!("msg.1eb87433fb4e9b53", error = error),
            Some((false, error)) => {
                crate::tr_format!("msg.fc5de9a20e63f00c", error = error)
            }
            None => self.journal_warning.clone(),
        };
        crate::ui_widgets::error_notification(ui, &journal_warning);
        crate::ui_widgets::error_notification(ui, &self.display_described_file_error());
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        sessions: &[Session],
        vault: &mut vault::Manager,
        agent_socket: Option<&std::path::Path>,
        _motion: crate::motion::Style,
    ) {
        self.editor_ui(ctx);
        self.local_editor.show(ctx);
        self.show_external_edit_conflict_dialog(ctx);
        self.show_sftp_sudo_dialog(ctx);
        let mut password_decision = None;
        if let Some((profile, _)) = &self.password_offer {
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.682d5af35b5433c0")
                .open(&mut dialog_open)
                .id(egui::Id::unique("ssh-password-consent"))
                .collapsible(false)
                .modal(true)
                .resizable(true)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.0e844050e12a3f73", profile.name));
                    ui.small(crate::i18n::text("msg.fb856b05ca0b8fbd"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.735b1ef6b77e2c19"))
                            .clicked()
                        {
                            password_decision = Some(false);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.b4d30cae52894cf0"),
                        )
                        .clicked()
                        {
                            password_decision = Some(true);
                        }
                    });
                });
            if !dialog_open {
                password_decision = Some(false);
            }
        }
        if let Some(save) = password_decision {
            if let Some((profile, password)) = self.password_offer.take() {
                if save {
                    vault.store_password(&profile, password);
                }
            }
        }
        self.poll_authentication_vault(ctx, vault);
        if (self.has_pending_conflict() && self.active_conflict().is_some())
            || self
                .parked
                .values()
                .any(|saved| !saved.parked_conflicts.is_empty())
        {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let auth_waiting_for_vault = self
            .authentication
            .as_ref()
            .is_some_and(|auth| auth.vault_unlock_epoch.is_some() || auth.vault_fetching);
        if self.challenge.is_some() || (self.authentication.is_some() && !auth_waiting_for_vault) {
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.d8f6f8f02a55145d")
                .open(&mut dialog_open)
                .id(egui::Id::unique(("workspace-ssh-auth", self.ui_namespace, self.active_terminal)))
                .security_class(crate::ui_automation::WindowSecurityClass::AuthChallenge)
                .collapsible(false)
                .owner_modal(true)
                .resizable(true)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    self.trust_ui(ui);
                    self.authentication_ui(ui, vault);
                });
            if !dialog_open {
                if let Some(challenge) = self.challenge.take() {
                    let _ = challenge.answer.send(Trust::Reject);
                }
                if let Some(auth) = self.authentication.take() {
                    let _ = auth.answer.send(None);
                }
            }
        }
        let mut parked_modal_tabs: Vec<u64> = self
            .parked
            .iter()
            .filter_map(|(&tab_id, saved)| {
                let waiting = saved
                    .authentication
                    .as_ref()
                    .is_some_and(|auth| auth.vault_unlock_epoch.is_some() || auth.vault_fetching);
                (saved.challenge.is_some() || (saved.authentication.is_some() && !waiting))
                    .then_some(tab_id)
            })
            .collect();
        parked_modal_tabs.sort_unstable();
        for tab_id in parked_modal_tabs {
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.d8f6f8f02a55145d")
                .open(&mut dialog_open)
                .id(egui::Id::unique(("workspace-ssh-auth", self.ui_namespace, Some(tab_id))))
                .collapsible(false)
                .owner_modal(true)
                .resizable(true)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    self.with_parked_explorer_slot(tab_id, |mgr| {
                        mgr.trust_ui(ui);
                        mgr.authentication_ui(ui, vault);
                    });
                });
            if !dialog_open {
                if let Some(saved) = self.parked.get_mut(&tab_id) {
                    if let Some(challenge) = saved.challenge.take() {
                        let _ = challenge.answer.send(Trust::Reject);
                    }
                    if let Some(auth) = saved.authentication.take() {
                        let _ = auth.answer.send(None);
                    }
                }
            }
        }
        self.smartcard_touch_windows(ctx);
        if !self.visible || self.embedded_in_workspace {
            if let Some(commander) = &mut self.commander {
                commander.show_dialogs(ctx);
            }
            self.finish_file_drag();
            self.panel_dialogs(ctx);
            return;
        }
        let mut open = true;
        crate::ui_dialogs::Window::new("msg.39f4cacf5bc9a21c")
            .id(egui::Id::unique(MANAGER_WINDOW_ID))
            .independent(true)
            .open(&mut open)
            .default_size([1000.0, 700.0])
            .resizable(true)
            .body_scroll(false)
            .show(ctx, |ui| {
                self.show_embedded_ui(ui, sessions, vault, agent_socket);
            });
        if !open {
            if let Some(commander) = &mut self.commander {
                commander.cancel_comparison();
            }
            if self.active_terminal.is_none() {
                if let Some(challenge) = self.challenge.take() {
                    let _ = challenge.answer.send(Trust::Reject);
                }
                if let Some(authentication) = self.authentication.take() {
                    if let Some(tab_id) = self.active_terminal {
                        self.auth_cancelled_tabs.push(tab_id);
                    }
                    let _ = authentication.answer.send(None);
                }
            }
        }
        self.visible = open;
        if let Some(commander) = &mut self.commander {
            commander.show_dialogs(ctx);
        }
        self.finish_file_drag();
        self.panel_dialogs(ctx);
    }

    fn smartcard_touch_windows(&mut self, ctx: &egui::Context) {
        let mut cancel_active = false;
        if let Some(message) = self.smartcard_touch.clone() {
            if self.authentication.is_none() && self.challenge.is_none() {
                let mut touch_open = true;
                let namespace = self.ui_namespace;
                crate::ui_dialogs::Window::new(crate::ssh_dialog::smartcard_touch_window_title())
                    .open(&mut touch_open)
                    .id(egui::Id::unique(("workspace-ssh-touch", namespace, self.active_terminal)))
                    .collapsible(false)
                    .owner_modal(true)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .show(ctx, |ui| {
                        if crate::ssh_dialog::smartcard_touch_card(
                            ui,
                            ("files-touch", namespace, self.active_terminal),
                            &message,
                        ) {
                            cancel_active = true;
                        }
                    });
                cancel_active |= !touch_open;
            }
        }
        if cancel_active {
            self.cancel_smartcard_touch();
        }
        let mut touch_tabs: Vec<(u64, String)> = self
            .parked
            .iter()
            .filter(|(_, saved)| saved.authentication.is_none() && saved.challenge.is_none())
            .filter_map(|(&tab_id, saved)| Some((tab_id, saved.smartcard_touch.clone()?)))
            .collect();
        touch_tabs.sort_unstable_by_key(|(tab_id, _)| *tab_id);
        for (tab_id, message) in touch_tabs {
            let mut touch_open = true;
            let mut cancel = false;
            let namespace = self.ui_namespace;
            crate::ui_dialogs::Window::new(crate::ssh_dialog::smartcard_touch_window_title())
                .open(&mut touch_open)
                .id(egui::Id::unique(("workspace-ssh-touch", namespace, Some(tab_id))))
                .collapsible(false)
                .owner_modal(true)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    cancel = crate::ssh_dialog::smartcard_touch_card(
                        ui,
                        ("files-touch", namespace, Some(tab_id)),
                        &message,
                    );
                });
            if cancel || !touch_open {
                self.cancel_parked_smartcard_touch(tab_id);
            }
        }
    }

    pub(in crate::files) fn cancel_smartcard_touch(&mut self) {
        if self.smartcard_touch.take().is_none() {
            return;
        }
        if let Some(tab_id) = self.active_terminal {
            self.auth_cancelled_tabs.push(tab_id);
        }
        self.disconnect();
        self.status = FileStatus::Phrase("msg.5b7b44047877229a");
    }

    pub(in crate::files) fn cancel_parked_smartcard_touch(&mut self, tab_id: u64) {
        if self
            .parked
            .get(&tab_id)
            .is_some_and(|saved| saved.smartcard_touch.is_some())
        {
            self.parked.remove(&tab_id);
            self.auth_cancelled_tabs.push(tab_id);
        }
    }

    pub(in crate::files) fn poll_authentication_vault(
        &mut self,
        ctx: &egui::Context,
        vault: &mut vault::Manager,
    ) {
        for cid in self.pending_vault_rejections.drain(..) {
            vault.mark_rejected(&cid);
        }
        if let Some(mut store) = self.ready_vault_store.take() {
            let secret = std::mem::take(&mut *store.secret);
            let credentials = if store.is_passphrase {
                crate::vault::Credentials {
                    password: String::new(),
                    passphrase: secret,
                    gateway_password: String::new(),
                }
            } else {
                crate::vault::Credentials::password_only(secret)
            };
            let _ = vault.request_store(store.key, store.label, credentials);
        }
        for saved in self.parked.values_mut() {
            if let Some(mut store) = saved.ready_vault_store.take() {
                let secret = std::mem::take(&mut *store.secret);
                let credentials = if store.is_passphrase {
                    crate::vault::Credentials {
                        password: String::new(),
                        passphrase: secret,
                        gateway_password: String::new(),
                    }
                } else {
                    crate::vault::Credentials::password_only(secret)
                };
                let _ = vault.request_store(store.key, store.label, credentials);
            }
        }
        let encrypted_transport = !self.ftp_mode || self.ftp_encrypted;
        let mut denied_message = None;
        if let (Some(profile), Some(authentication)) =
            (&self.active_profile, &mut self.authentication)
        {
            if authentication.accepts_password()
                && !authentication.is_retry()
                && !authentication.saved_requested
                && self.auth_prefill.is_none()
            {
                if vault.is_unlocked() {
                    match request_auth_vault_secret(
                        Some(profile),
                        self.credential_scope.as_deref(),
                        self.legacy_credential_scope.as_deref(),
                        self.ftp_mode,
                        encrypted_transport,
                        &authentication.host,
                        &authentication.username,
                        vault,
                    ) {
                        Ok(true) => {
                            authentication.saved_requested = true;
                            authentication.vault_fetching = true;
                            ctx.request_repaint_after(Duration::from_millis(16));
                        }
                        Ok(false) => {
                            authentication.saved_requested = true;
                        }
                        Err(vault::NamedCredentialDeny::VaultLocked) if vault.may_have_vault() => {
                            vault.visible = true;
                            authentication.saved_requested = true;
                            authentication.vault_unlock_epoch = Some(vault.cancellation_epoch());
                        }
                        Err(deny) => {
                            authentication.saved_requested = true;
                            authentication.focus_prompt = true;
                            denied_message = Some(named_credential_deny_message(deny));
                        }
                    }
                } else if vault.may_have_vault() {
                    vault.visible = true;
                    authentication.saved_requested = true;
                    authentication.vault_unlock_epoch = Some(vault.cancellation_epoch());
                } else {
                    authentication.saved_requested = true;
                }
            }
        }
        if let Some(authentication) = &mut self.authentication {
            if let Some(epoch) = authentication.vault_unlock_epoch {
                if vault.is_unlocked() {
                    authentication.vault_unlock_epoch = None;
                    match request_auth_vault_secret(
                        self.active_profile.as_ref(),
                        self.credential_scope.as_deref(),
                        self.legacy_credential_scope.as_deref(),
                        self.ftp_mode,
                        encrypted_transport,
                        &authentication.host,
                        &authentication.username,
                        vault,
                    ) {
                        Ok(true) => {
                            authentication.vault_fetching = true;
                            ctx.request_repaint_after(Duration::from_millis(16));
                        }
                        Ok(false) => {
                            authentication.focus_prompt = true;
                        }
                        Err(deny) => {
                            authentication.focus_prompt = true;
                            denied_message = Some(named_credential_deny_message(deny));
                        }
                    }
                } else if epoch != vault.cancellation_epoch()
                    || (!vault.visible && !vault.is_busy())
                {
                    authentication.vault_unlock_epoch = None;
                    authentication.vault_fetching = false;
                    authentication.focus_prompt = true;
                } else {
                    ctx.request_repaint_after(Duration::from_millis(33));
                }
            } else if authentication.vault_fetching {
                if !vault.is_unlocked() || !vault.is_busy() {
                    authentication.vault_fetching = false;
                    authentication.focus_prompt = true;
                } else {
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
            }
        }
        if let Some(message) = denied_message {
            self.error = message;
            self.error_phrase = None;
            self.error_detail = None;
        }
        for saved in self.parked.values_mut() {
            let mut parked_denied = None;
            if let Some(authentication) = &mut saved.authentication {
                if authentication.accepts_password()
                    && !authentication.is_retry()
                    && !authentication.saved_requested
                {
                    if vault.is_unlocked() {
                        match request_auth_vault_secret(
                            Some(&saved.profile),
                            saved
                                .credential_scope
                                .as_deref()
                                .or(saved.credential_profile.as_deref()),
                            saved.legacy_credential_scope.as_deref(),
                            false,
                            true,
                            &authentication.host,
                            &authentication.username,
                            vault,
                        ) {
                            Ok(true) => {
                                authentication.saved_requested = true;
                                authentication.vault_fetching = true;
                                ctx.request_repaint_after(Duration::from_millis(16));
                            }
                            Ok(false) => {
                                authentication.saved_requested = true;
                            }
                            Err(vault::NamedCredentialDeny::VaultLocked)
                                if vault.may_have_vault() =>
                            {
                                vault.visible = true;
                                authentication.saved_requested = true;
                                authentication.vault_unlock_epoch =
                                    Some(vault.cancellation_epoch());
                            }
                            Err(deny) => {
                                authentication.saved_requested = true;
                                authentication.focus_prompt = true;
                                parked_denied = Some(named_credential_deny_message(deny));
                            }
                        }
                    } else if vault.may_have_vault() {
                        vault.visible = true;
                        authentication.saved_requested = true;
                        authentication.vault_unlock_epoch = Some(vault.cancellation_epoch());
                    } else {
                        authentication.saved_requested = true;
                    }
                }
                if let Some(epoch) = authentication.vault_unlock_epoch {
                    if vault.is_unlocked() {
                        authentication.vault_unlock_epoch = None;
                        match request_auth_vault_secret(
                            Some(&saved.profile),
                            saved
                                .credential_scope
                                .as_deref()
                                .or(saved.credential_profile.as_deref()),
                            saved.legacy_credential_scope.as_deref(),
                            false,
                            true,
                            &authentication.host,
                            &authentication.username,
                            vault,
                        ) {
                            Ok(true) => {
                                authentication.vault_fetching = true;
                                ctx.request_repaint_after(Duration::from_millis(16));
                            }
                            Ok(false) => {
                                authentication.focus_prompt = true;
                            }
                            Err(deny) => {
                                authentication.focus_prompt = true;
                                parked_denied = Some(named_credential_deny_message(deny));
                            }
                        }
                    } else if epoch != vault.cancellation_epoch()
                        || (!vault.visible && !vault.is_busy())
                    {
                        authentication.vault_unlock_epoch = None;
                        authentication.vault_fetching = false;
                        authentication.focus_prompt = true;
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(33));
                    }
                } else if authentication.vault_fetching {
                    if !vault.is_unlocked() || !vault.is_busy() {
                        authentication.vault_fetching = false;
                        authentication.focus_prompt = true;
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(16));
                    }
                }
            }
            if let Some(msg) = parked_denied {
                saved.error = msg;
            }
        }
    }

    fn trust_ui(&mut self, ui: &mut egui::Ui) {
        let mut trust = None;
        if let Some(challenge) = &mut self.challenge {
            ui.group(|ui| {
                ui.set_min_width(ui.available_width());
                if let Some(previous) = &challenge.previous_fingerprint {
                    strip_enter_keys(ui);
                    ui.colored_label(
                        Color32::LIGHT_RED,
                        crate::tr_format!("msg.290cf6c87ed8fa55", challenge.host),
                    );
                    ui.label(crate::i18n::text("msg.1bb5cf1d3ce4d1a4"));
                    ui.monospace(previous);
                    ui.label(crate::i18n::text("msg.eca9bf6d9c5a1154"));
                    ui.monospace(&challenge.fingerprint);
                    ui.label(crate::i18n::text("msg.9de500025a5bb146"));
                    ui.label(crate::i18n::text("msg.8b077d22e435e806"));
                    let expected =
                        crate::ssh_dialog::expected_fingerprint_suffix(&challenge.fingerprint);
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.14b421ff5a5c6ce6"),
                        );
                        let _field = crate::ui_widgets::pasteable_singleline_with_id(
                            ui,
                            egui::Id::unique((
                                "files-changed-host-key-suffix",
                                self.ui_namespace,
                            )),
                            egui::TextEdit::singleline(&mut challenge.confirm_suffix)
                                .desired_width(f32::INFINITY)
                                .char_limit(64)
                                .hint_text(&expected),
                        );
                    });
                    let suffix_matches =
                        !expected.is_empty() && challenge.confirm_suffix.trim() == expected;
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .add_enabled(
                                suffix_matches,
                                egui::Button::new(crate::i18n::text("msg.d3f7eb2f1b10b1bf")),
                            )
                            .clicked()
                            && suffix_matches
                        {
                            trust = Some(Trust::Replace(challenge.fingerprint.clone()));
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.899c5d6de8917aac"),
                        )
                        .clicked()
                        {
                            trust = Some(Trust::Reject);
                        }
                    });
                } else {
                    ui.label(crate::tr_format!("msg.c4cf6b078a82e798", challenge.host));
                    ui.monospace(&challenge.fingerprint);
                    ui.label(crate::i18n::text("msg.b8c060566ae1f83e"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.899c5d6de8917aac"))
                            .clicked()
                        {
                            trust = Some(Trust::Reject);
                        }
                        if ui
                            .button(crate::i18n::text("msg.37e5b821950cb89b"))
                            .clicked()
                        {
                            trust = Some(Trust::Once);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.19aa9a878ef5ebcc"),
                        )
                        .clicked()
                        {
                            trust = Some(Trust::Remember);
                        }
                    });
                }
            });
            if trust.is_none()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                trust = Some(Trust::Reject);
            }
        }
        if let Some(decision) = trust {
            if let Some(challenge) = self.challenge.take() {
                self.status = FileStatus::Phrase(if matches!(&decision, Trust::Reject) {
                    "msg.786c4b9851d4b094"
                } else {
                    "msg.ea3608574671134b"
                });
                let _ = challenge.answer.send(decision);
            }
        }
    }

    fn authentication_ui(&mut self, ui: &mut egui::Ui, vault: &mut vault::Manager) {
        let encrypted_transport = !self.ftp_mode || self.ftp_encrypted;
        let mut denied_message = None;
        if let Some(authentication) = &mut self.authentication {
            if authentication.accepts_password()
                && !authentication.is_retry()
                && authentication
                    .responses
                    .iter()
                    .all(|response| response.is_empty())
                && !authentication.saved_requested
                && vault.is_unlocked()
            {
                match request_auth_vault_secret(
                    self.active_profile.as_ref(),
                    self.credential_scope.as_deref(),
                    self.legacy_credential_scope.as_deref(),
                    self.ftp_mode,
                    encrypted_transport,
                    &authentication.host,
                    &authentication.username,
                    vault,
                ) {
                    Ok(requested) => authentication.saved_requested = requested,
                    Err(deny) => {
                        authentication.saved_requested = true;
                        denied_message = Some(named_credential_deny_message(deny));
                    }
                }
            }
        }
        if let Some(message) = denied_message {
            self.error = message;
            self.error_phrase = None;
            self.error_detail = None;
        }

        let Some(authentication) = &mut self.authentication else {
            return;
        };
        if authentication.accepts_password() {
            if self.auth_prefill.as_ref().is_some_and(|(key, _)| {
                self.active_profile.as_ref().is_some_and(|profile| {
                    vault::profile_key(profile) == *key
                        && profile.user == authentication.username
                        && auth_host_matches_profile(&authentication.host, profile, self.ftp_mode)
                })
            }) {
                if let Some((_, password)) = self.auth_prefill.take() {
                    if let Some(response) = authentication.responses.first_mut() {
                        *response = password;
                    }
                    authentication.saved_requested = true;
                }
            }
        }
        let identity_editable = self.active_terminal.is_some()
            && self.active_profile.as_ref().is_some_and(|profile| {
                auth_host_matches_profile(&authentication.host, profile, self.ftp_mode)
            });
        let mut submitted = None;
        let mut update_identity = false;
        let mut enter = false;
        let mut button_denied: Option<vault::NamedCredentialDeny> = None;
        crate::ui_automation::begin_frame(
            ui.ctx(),
            "sftp.auth_challenge",
            crate::ui_automation::WindowSecurityClass::AuthChallenge,
        );
        let auth_rect = ui
            .group(|ui| {
            let title_key = if self.ftp_mode {
                "msg.90422b97e0f8e197"
            } else if authentication.source == sftp::AuthSource::Password
                && self.active_terminal.is_none()
                && self
                    .credential_scope
                    .as_deref()
                    .is_some_and(|scope| scope.starts_with("sftp:"))
            {
                "msg.382acbd13aa013bb"
            } else {
                crate::ssh_dialog::auth_title_key(authentication.source)
            };
            let title = crate::i18n::text(title_key);
            ui.strong(format!("{title} · {}", authentication.host));
            if authentication.source == sftp::AuthSource::Password {
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.b757e0dbb7f943fc"));
                    if crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut authentication.username)
                            .interactive(identity_editable)
                            .char_limit(256),
                    )
                    .changed()
                    {
                        for response in &mut authentication.responses {
                            response.zeroize();
                        }
                        authentication.saved_requested = true;
                    }
                });
            } else {
                ui.label(&authentication.username);
            }
            if (authentication.source != sftp::AuthSource::Password || authentication.is_retry())
                && !authentication.instructions.is_empty()
            {
                if authentication.is_retry() {
                    ui.colored_label(Color32::LIGHT_RED, &authentication.instructions);
                } else {
                    ui.label(&authentication.instructions);
                }
            }
            let mut next_focus: Option<usize> = None;
            egui::ScrollArea::vertical()
                .id_salt("ssh-auth-prompts")
                .max_height(200.0)
                .show(ui, |ui| {
                    let count = authentication.prompts.len();
                    for (index, (prompt, response)) in authentication
                        .prompts
                        .iter()
                        .zip(&mut authentication.responses)
                        .enumerate()
                    {
                        let field = ui
                            .horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    if authentication.source == sftp::AuthSource::Password {
                                        crate::i18n::text("msg.ef0bd3590ecd08e1")
                                    } else {
                                        &prompt.text
                                    },
                                );
                                let button_width =
                                    if authentication.source == sftp::AuthSource::Password {
                                        crate::ui_widgets::CONTROL + ui.spacing().item_spacing.x
                                    } else {
                                        0.
                                    };
                                let field_w = (ui.available_width() - button_width).max(40.);
                                let field = if prompt.echo {
                                    crate::ui_widgets::pasteable_singleline_with_id(
                                        ui,
                                        ui.make_persistent_id((
                                            "ssh-auth-plain",
                                            self.ui_namespace,
                                            index,
                                        )),
                                        egui::TextEdit::singleline(&mut **response)
                                            .desired_width(field_w)
                                            .char_limit(4096),
                                    )
                                } else {
                                    crate::ui_widgets::secret_text_edit_enabled(
                                        ui,
                                        true,
                                        ui.make_persistent_id((
                                            "ssh-auth-secret",
                                            self.ui_namespace,
                                            index,
                                        )),
                                        Some(egui::vec2(field_w, ui.spacing().interact_size.y)),
                                        &mut **response,
                                    )
                                };
                                if authentication.source == sftp::AuthSource::Password {
                                    let button = crate::ui_widgets::icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Vault,
                                        crate::i18n::text("msg.21ad6639e17daf9c"),
                                        false,
                                        true,
                                    );
                                    
                                    if button.clicked() {
                                        response.zeroize();
                                        if vault.is_unlocked() {
                                            match request_auth_vault_secret(
                                                self.active_profile.as_ref(),
                                                self.credential_scope.as_deref(),
                                                self.legacy_credential_scope.as_deref(),
                                                self.ftp_mode,
                                                encrypted_transport,
                                                &authentication.host,
                                                &authentication.username,
                                                vault,
                                            ) {
                                                Ok(true) => {
                                                    authentication.saved_requested = true;
                                                    authentication.vault_fetching = true;
                                                    ui.ctx().request_repaint_after(
                                                        Duration::from_millis(16),
                                                    );
                                                }
                                                Ok(false) => {}
                                                Err(vault::NamedCredentialDeny::VaultLocked)
                                                    if vault.may_have_vault() =>
                                                {
                                                    vault.visible = true;
                                                    authentication.saved_requested = true;
                                                    authentication.vault_unlock_epoch =
                                                        Some(vault.cancellation_epoch());
                                                }
                                                Err(deny) => {
                                                    button_denied = Some(deny);
                                                }
                                            }
                                        } else if vault.may_have_vault() {
                                            vault.visible = true;
                                            authentication.saved_requested = true;
                                            authentication.vault_unlock_epoch =
                                                Some(vault.cancellation_epoch());
                                        }
                                    }
                                }
                                field
                            })
                            .inner;
                        if (index == 0 && authentication.focus_prompt) || next_focus == Some(index) {
                            field.request_focus();
                        }
                        if field.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter))
                        {
                            if index + 1 < count {
                                next_focus = Some(index + 1);
                            } else {
                                enter = true;
                            }
                        }
                    }
                });
            if authentication.prompts.is_empty()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            {
                enter = true;
            }
            authentication.focus_prompt = false;
            crate::ui_widgets::dialog_actions(ui, |ui| {
                let cancel = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"));

                let proceed = crate::ui_widgets::primary_action(
                    ui,
                    crate::i18n::text("msg.a42aee58d60a7d2a"),
                );

                if (proceed.clicked() || enter) && !authentication.username.trim().is_empty() {
                    if identity_editable
                        && authentication.source == sftp::AuthSource::Password
                        && self
                            .active_profile
                            .as_ref()
                            .is_some_and(|profile| profile.user != authentication.username)
                    {
                        authentication.confirm_username = true;
                    } else {
                        submitted = Some(true);
                    }
                }
                if cancel.clicked() {
                    submitted = Some(false);
                }
            });
            if authentication.confirm_username {
                ui.label(crate::i18n::text("msg.9a569045b2377217"));
                crate::ui_widgets::right_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.908db67155a3a51f"))
                        .clicked()
                    {
                        authentication.confirm_username = false;
                    }
                    if ui
                        .button(crate::i18n::text("msg.5647f5905f12a5a4"))
                        .clicked()
                    {
                        submitted = Some(true);
                    }
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.932c512051e3ba5f"),
                    )
                    .clicked()
                    {
                        update_identity = true;
                        submitted = Some(true);
                    }
                });
            }
        })
            .response
            .rect;
        crate::ui_automation::register_secret_rect(
            ui.ctx(),
            auth_rect,
            crate::ui_automation::UiRole::Modal,
            Some("sftp.auth_challenge"),
        );
        crate::ui_automation::end_frame(ui.ctx());
        if submitted.is_none()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            submitted = Some(false);
        }
        if let Some(deny) = button_denied {
            self.error = named_credential_deny_message(deny);
            self.error_phrase = None;
            self.error_detail = None;
        }
        if let Some(submit) = submitted {
            if let Some(authentication) = self.authentication.take() {
                if submit
                    && identity_editable
                    && authentication.source == sftp::AuthSource::Password
                {
                    if let Some((target, old)) =
                        self.active_terminal.zip(self.active_profile.clone())
                    {
                        if old.user != authentication.username {
                            let mut profile = old.clone();
                            profile.user = authentication.username;
                            let password = authentication
                                .responses
                                .into_iter()
                                .next()
                                .unwrap_or_default();
                            let _ = authentication.answer.send(None);
                            self.pending_reauthentication =
                                Some((target, old, profile, password, update_identity));
                            return;
                        }
                    }
                }
                self.pending_vault_store = None;
                let is_saveable_password_prompt = authentication.source
                    != sftp::AuthSource::SmartCardPin
                    && (matches!(
                        authentication.source,
                        sftp::AuthSource::Password | sftp::AuthSource::PrivateKey
                    ) || (authentication.source == sftp::AuthSource::Server
                        && authentication.prompts.len() == 1
                        && !authentication.prompts[0].echo
                        && !crate::ssh_totp::is_otp_prompt(&authentication.prompts[0].text)));
                if submit
                    && is_saveable_password_prompt
                    && authentication.responses.len() == 1
                {
                    if let Some((key, label)) = resolve_auth_store_target(
                        self.active_profile.as_ref(),
                        self.credential_scope.as_deref(),
                        self.ftp_mode,
                        encrypted_transport,
                        &authentication.host,
                        &authentication.username,
                        vault,
                    ) {
                        let secret = authentication.responses[0].clone();
                        if !secret.is_empty() {
                            self.pending_vault_store = Some(PendingVaultStore {
                                key,
                                label,
                                secret,
                                is_passphrase: authentication.source
                                    == sftp::AuthSource::PrivateKey,
                            });
                        }
                    }
                }
                if !submit {
                    if let Some(tab_id) = self.active_terminal {
                        self.auth_cancelled_tabs.push(tab_id);
                    }
                }
                let _ = authentication
                    .answer
                    .send(submit.then_some(authentication.responses));
                self.status = FileStatus::Phrase(if submit {
                    "msg.ea3608574671134b"
                } else {
                    "msg.5b7b44047877229a"
                });
            }
        }
    }

    pub(in crate::files) fn request_remote_external_edit(&mut self, entry: sftp::Entry) {
        if !self.connected || self.ftp_mode || !entry.regular {
            return;
        }
        let Some(profile) = self.active_profile.clone() else {
            return;
        };
        let Ok(staging_dir) = tempfile::Builder::new()
            .prefix("quasar-ext-stage-")
            .tempdir()
        else {
            self.set_file_error_phrase("msg.d1858d102a8f47de");
            return;
        };
        let staging_path = staging_dir.path().join("download.bin");
        let stamp = crate::remote_external_edit::FileStamp {
            size: entry.size.unwrap_or(0),
            mtime: entry.modified.and_then(|m| u32::try_from(m).ok()),
        };
        let op = Operation::Download {
            remote: entry.path.clone(),
            local: staging_path.clone(),
            directory: false,
            options: Options {
                overwrite: true,
                resume: false,
                preserve_time: true,
            },
            protocol: self.file_protocol,
        };
        if let Some(job_id) = self.queue(
            op,
            crate::i18n::text("msg.6b0c922b5f64cbce").into(),
            false,
        ) {
            let edit_id = self.external_edit_next_id;
            self.external_edit_next_id = self.external_edit_next_id.wrapping_add(1);
            self.external_edit_downloads.push(PendingExternalDownload {
                edit_id,
                job_id,
                remote_path: entry.path,
                remote_name: entry.name,
                staging_dir,
                staging_path,
                stamp,
                endpoint: self.active_endpoint(),
                profile,
            });
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn open_remote_file_with_policy(
        &mut self,
        remote_path: &str,
        local_temp_path: &Path,
        remote_stamp: crate::remote_external_edit::FileStamp,
    ) -> Result<crate::remote_external_edit::LaunchOutcome> {
        let remote_name = remote_path
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .unwrap_or(remote_path);
        match crate::open_policy::decide_remote_open(remote_name, local_temp_path) {
            crate::open_policy::OpenDecision::Block(reason) => {
                self.set_file_error_phrase("msg.d1858d102a8f47de");
                Ok(crate::remote_external_edit::LaunchOutcome::Blocked(reason))
            }
            crate::open_policy::OpenDecision::RedirectToSafeTextEditor(editor_path)
                if editor_path.to_string_lossy().starts_with("builtin://") =>
            {
                let _ = self.queue(
                    Operation::ReadText(remote_path.to_owned()),
                    crate::i18n::text("msg.ef75cabd4f4e0cc8").into(),
                    false,
                );
                Ok(crate::remote_external_edit::LaunchOutcome::OpenedWithSafeTextEditor(editor_path))
            }
            decision @ (crate::open_policy::OpenDecision::RedirectToSafeTextEditor(_)
            | crate::open_policy::OpenDecision::AllowSystemApp) => {
                let initial_sha256 = crate::remote_external_edit::sha256_file(local_temp_path)?;
                let edit_id = self.external_edit_next_id;
                self.external_edit_next_id = self.external_edit_next_id.wrapping_add(1);
                let tracker = crate::remote_external_edit::ExternalEditTracker::new(
                    remote_path.to_owned(),
                    local_temp_path.to_path_buf(),
                    initial_sha256,
                    remote_stamp,
                );
                let existing_ids: Vec<u64> = self
                    .external_edits
                    .iter()
                    .filter(|(_, item)| item.remote_path == remote_path)
                    .map(|(&id, _)| id)
                    .collect();
                for old_id in existing_ids {
                    self.external_edit_watcher.remove_tracker(old_id);
                    self.external_edits.remove(&old_id);
                }
                self.external_edit_watcher.add_tracker(edit_id, tracker);
                self.external_edits.insert(
                    edit_id,
                    ActiveExternalEdit {
                        remote_path: remote_path.to_owned(),
                        local_path: local_temp_path.to_path_buf(),
                        _temp_dir: None,
                        endpoint: self.active_endpoint(),
                        profile: self.active_profile.clone().unwrap_or_default(),
                        expected_stamp: remote_stamp,
                        latest_pending: None,
                        sync_state: ExternalEditSyncState::Synced,
                        last_reloaded_sha256: None,
                        in_flight_upload: None,
                        post_upload_stat_job: None,
                        reloading: None,
                        reloading_publish: None,
                    },
                );
                let _ = crate::remote_external_edit::spawn_launch_temp_file(
                    remote_name.to_owned(),
                    local_temp_path.to_path_buf(),
                );
                match decision {
                    crate::open_policy::OpenDecision::RedirectToSafeTextEditor(path) => Ok(
                        crate::remote_external_edit::LaunchOutcome::OpenedWithSafeTextEditor(path),
                    ),
                    _ => Ok(crate::remote_external_edit::LaunchOutcome::OpenedWithSystemApp),
                }
            }
        }
    }

    fn external_edit_host_label(profile: &Session) -> String {
        if !profile.name.is_empty() && !profile.host.is_empty() && profile.name != profile.host {
            format!("{} ({})", profile.name, profile.host)
        } else if !profile.host.is_empty() {
            profile.host.clone()
        } else if !profile.name.is_empty() {
            profile.name.clone()
        } else {
            String::new()
        }
    }

    fn queue_external_edit_upload(
        &mut self,
        edit_id: u64,
        candidate: &crate::remote_external_edit::UploadCandidate,
        target_remote_path: String,
        exclusive: bool,
    ) -> bool {
        let Some((endpoint, local_path)) = self
            .external_edits
            .get(&edit_id)
            .map(|e| (e.endpoint.clone(), e.local_path.clone()))
        else {
            return false;
        };
        if !self.connected || endpoint != self.active_endpoint() {
            self.set_file_error_phrase("msg.d304d015392ff505");
            if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                edit.latest_pending = Some(candidate.clone());
                edit.sync_state = ExternalEditSyncState::Failed {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    detail: ExternalEditErrorDetail::Phrase("msg.d304d015392ff505"),
                };
            }
            return false;
        }
        let planned_job_id = self.next_job;
        if exclusive {
            if let Ok(mut set) = self.exclusive_upload_jobs.lock() {
                set.insert(planned_job_id);
            }
        }
        let op = Operation::Upload {
            local: local_path,
            remote: target_remote_path.clone(),
            directory: false,
            options: Options {
                overwrite: !exclusive,
                ..self.transfer_options
            },
            protocol: self.file_protocol,
        };
        if let Some(job_id) = self.queue(
            op,
            crate::i18n::text("msg.69024748c0a9f52b").into(),
            true,
        ) {
            if exclusive && job_id != planned_job_id {
                if let Ok(mut set) = self.exclusive_upload_jobs.lock() {
                    set.remove(&planned_job_id);
                    set.insert(job_id);
                }
            }
            if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                edit.in_flight_upload = Some(PendingExternalUpload {
                    job_id,
                    sha256: candidate.sha256,
                    local_size: candidate.local_size,
                    remote_path: target_remote_path,
                    exclusive,
                });
                edit.sync_state = ExternalEditSyncState::Uploading;
            }
            true
        } else {
            if exclusive {
                if let Ok(mut set) = self.exclusive_upload_jobs.lock() {
                    set.remove(&planned_job_id);
                }
            }
            if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                edit.latest_pending = Some(candidate.clone());
                edit.sync_state = ExternalEditSyncState::Failed {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    detail: ExternalEditErrorDetail::Phrase("msg.d304d015392ff505"),
                };
            }
            false
        }
    }

    fn start_external_edit_stat_check(
        &mut self,
        edit_id: u64,
        candidate: crate::remote_external_edit::UploadCandidate,
    ) -> bool {
        let Some(endpoint) = self.external_edits.get(&edit_id).map(|e| e.endpoint.clone()) else {
            return false;
        };
        if !self.connected || endpoint != self.active_endpoint() {
            if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                edit.latest_pending = Some(candidate);
                edit.sync_state = ExternalEditSyncState::Deferred {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                };
            }
            return false;
        }
        let parent_dir = remote_parent(&candidate.remote_path);
        if let Some(list_job_id) = self.queue(
            Operation::List(parent_dir),
            crate::i18n::text("msg.662a6c19acdfe36c").into(),
            false,
        ) {
            if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                edit.sync_state = ExternalEditSyncState::Checking;
            }
            self.external_edit_stat_checks.push(ExternalEditStatCheck {
                edit_id,
                list_job_id,
                candidate,
            });
            true
        } else {
            if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                edit.latest_pending = Some(candidate);
                edit.sync_state = ExternalEditSyncState::Failed {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    detail: ExternalEditErrorDetail::Phrase("msg.d304d015392ff505"),
                };
            }
            false
        }
    }

    pub fn unsynced_external_edits(&self) -> Vec<ExternalEditUnsyncedSummary> {
        let active_ep = self.active_endpoint();
        let mut out: Vec<ExternalEditUnsyncedSummary> = self
            .external_edits
            .iter()
            .filter_map(|(&edit_id, edit)| {
                let status = match &edit.sync_state {
                    ExternalEditSyncState::Synced if edit.latest_pending.is_none() => return None,
                    ExternalEditSyncState::Synced => ExternalEditUnsyncedStatus::Deferred,
                    ExternalEditSyncState::Checking => ExternalEditUnsyncedStatus::Checking,
                    ExternalEditSyncState::AwaitingDecision(
                        crate::remote_external_edit::RemoteCheckState::Matches(_),
                    ) => ExternalEditUnsyncedStatus::AwaitingConfirmation,
                    ExternalEditSyncState::AwaitingDecision(
                        crate::remote_external_edit::RemoteCheckState::Modified(_),
                    ) => ExternalEditUnsyncedStatus::Conflict,
                    ExternalEditSyncState::AwaitingDecision(
                        crate::remote_external_edit::RemoteCheckState::Missing,
                    ) => ExternalEditUnsyncedStatus::MissingOnServer,
                    ExternalEditSyncState::AwaitingDecision(
                        crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    ) => ExternalEditUnsyncedStatus::Failed,
                    ExternalEditSyncState::Deferred { .. } => ExternalEditUnsyncedStatus::Deferred,
                    ExternalEditSyncState::Uploading => ExternalEditUnsyncedStatus::Uploading,
                    ExternalEditSyncState::Reloading => ExternalEditUnsyncedStatus::Reloading,
                    ExternalEditSyncState::Failed { .. } => ExternalEditUnsyncedStatus::Failed,
                };
                let error_detail = match &edit.sync_state {
                    ExternalEditSyncState::Failed { detail, .. } => detail.display(),
                    _ => String::new(),
                };
                Some(ExternalEditUnsyncedSummary {
                    edit_id,
                    remote_path: edit.remote_path.clone(),
                    local_path: edit.local_path.clone(),
                    host_label: Self::external_edit_host_label(&edit.profile),
                    is_prod: self.is_profile_prod(&edit.profile),
                    endpoint_active: self.connected && edit.endpoint == active_ep,
                    status,
                    error_detail,
                })
            })
            .collect();
        out.sort_by_key(|item| item.edit_id);
        out
    }

    pub fn recheck_external_edit(&mut self, edit_id: u64) -> Result<()> {
        let Some(edit) = self.external_edits.get(&edit_id) else {
            bail!(crate::i18n::text("msg.d304d015392ff505"));
        };
        if !self.connected || edit.endpoint != self.active_endpoint() {
            self.set_file_error_phrase("msg.d304d015392ff505");
            if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                edit.sync_state = ExternalEditSyncState::Failed {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    detail: ExternalEditErrorDetail::Phrase("msg.d304d015392ff505"),
                };
            }
            bail!(crate::i18n::text("msg.d304d015392ff505"));
        }
        if edit.in_flight_upload.is_some()
            || edit.reloading.is_some()
            || edit.reloading_publish.is_some()
            || self.external_edit_stat_checks.iter().any(|c| c.edit_id == edit_id)
            || self.external_edit_rechecks.iter().any(|(id, _)| *id == edit_id)
        {
            return Ok(());
        }
        self.external_edit_conflicts.retain(|c| c.edit_id != edit_id);
        self.external_edit_watcher.reset_emitted(edit_id);
        let local_path = edit.local_path.clone();
        if let Some(edit) = self.external_edits.get_mut(&edit_id) {
            edit.sync_state = ExternalEditSyncState::Checking;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("quasar-ext-edit-recheck".into())
            .spawn(move || {
                let res = crate::remote_external_edit::sha256_file_with_size(&local_path)
                    .map_err(|e| e.to_string());
                let _ = tx.send(res);
                crate::ui_widgets::wake_ui();
            })
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        self.external_edit_rechecks.push((edit_id, rx));
        Ok(())
    }

    pub fn reopen_external_edit_dialog(&mut self, edit_id: u64) -> Result<()> {
        if self.external_edit_conflicts.iter().any(|c| c.edit_id == edit_id) {
            return Ok(());
        }
        let Some(edit) = self.external_edits.get(&edit_id) else {
            bail!(crate::i18n::text("msg.d304d015392ff505"));
        };
        if !self.connected || edit.endpoint != self.active_endpoint() {
            let msg = crate::i18n::text("msg.d304d015392ff505").to_owned();
            self.set_file_error_phrase("msg.d304d015392ff505");
            bail!(msg);
        }
        self.recheck_external_edit(edit_id)
    }

    pub fn save_external_edit_local_copy(
        &mut self,
        edit_id: u64,
        target_dir: Option<PathBuf>,
    ) -> Result<()> {
        let Some((src_path, remote_path)) = self
            .external_edits
            .get(&edit_id)
            .map(|e| (e.local_path.clone(), e.remote_path.clone()))
        else {
            bail!(crate::i18n::text("msg.d304d015392ff505"));
        };
        let dest_dir = target_dir
            .or_else(|| {
                directories::UserDirs::new().and_then(|dirs| {
                    dirs.download_dir()
                        .or_else(|| dirs.document_dir())
                        .map(Path::to_path_buf)
                })
            })
            .or_else(|| directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()))
            .ok_or_else(|| {
                anyhow::anyhow!(crate::file_ops::LocalizedFileError("msg.19d11a1a74494250"))
            })?;
        let base_name = crate::remote_external_edit::sanitize_temp_filename(&remote_path);
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("quasar-ext-edit-copy".into())
            .spawn(move || {
                let res = (|| -> std::result::Result<PathBuf, String> {
                    std::fs::create_dir_all(&dest_dir).map_err(|e| e.to_string())?;
                    let initial = dest_dir.join(&base_name);
                    let target = if initial.exists() {
                        PathBuf::from(crate::transfer_stage::unique_conflict_path(
                            &initial.to_string_lossy(),
                            |candidate| Path::new(candidate).exists(),
                        ))
                    } else {
                        initial
                    };
                    let tmp_dir = tempfile::Builder::new()
                        .prefix(".quasar-copy-")
                        .tempdir_in(&dest_dir)
                        .map_err(|e| e.to_string())?;
                    let staged = tmp_dir.path().join("staged.bin");
                    std::fs::copy(&src_path, &staged).map_err(|e| e.to_string())?;
                    crate::transfer_stage::publish_local(&staged, &target, false)
                        .map_err(|e| format!("{e:#}"))?;
                    Ok(target)
                })();
                let _ = tx.send(res);
                crate::ui_widgets::wake_ui();
            })
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        self.external_edit_copy_results.push(rx);
        Ok(())
    }

    pub fn discard_external_edit(&mut self, edit_id: u64) -> bool {
        self.external_edit_conflicts.retain(|c| c.edit_id != edit_id);
        self.external_edit_stat_checks.retain(|c| c.edit_id != edit_id);
        self.external_edit_rechecks.retain(|(id, _)| *id != edit_id);
        let active_ep = self.active_endpoint();
        let should_remove = {
            let Some(edit) = self.external_edits.get_mut(&edit_id) else {
                return false;
            };
            if let Some(candidate) = edit.latest_pending.take() {
                edit.last_reloaded_sha256 = Some(candidate.sha256);
                self.external_edit_watcher
                    .mark_uploaded(edit_id, candidate.sha256, edit.expected_stamp);
            }
            edit.sync_state = ExternalEditSyncState::Synced;
            !self.connected || edit.endpoint != active_ep
        };
        if should_remove {
            self.external_edit_watcher.remove_tracker(edit_id);
            self.external_edits.remove(&edit_id);
        }
        true
    }

    fn handle_external_edit_job_finished(&mut self, job_id: u64) {
        if let Some(pos) = self
            .external_edit_downloads
            .iter()
            .position(|item| item.job_id == job_id)
        {
            let pending = self.external_edit_downloads.swap_remove(pos);
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new()
                .name("quasar-ext-edit-prepare".into())
                .spawn(move || {
                    let result = (|| -> std::result::Result<PreparedExternalTemp, String> {
                        let bytes =
                            std::fs::read(&pending.staging_path).map_err(|e| e.to_string())?;
                        drop(pending.staging_dir);
                        let private_dir = tempfile::Builder::new()
                            .prefix("quasar-ext-edit-")
                            .tempdir()
                            .map_err(|e| e.to_string())?;
                        let private_path =
                            crate::remote_external_edit::write_private_temp_file(
                                private_dir.path(),
                                &pending.remote_name,
                                &bytes,
                            )
                            .map_err(|e| e.to_string())?;
                        let initial_sha256 = crate::remote_external_edit::sha256_bytes(&bytes);
                        Ok(PreparedExternalTemp {
                            edit_id: pending.edit_id,
                            remote_path: pending.remote_path,
                            remote_name: pending.remote_name,
                            private_dir,
                            private_path,
                            initial_sha256,
                            stamp: pending.stamp,
                            endpoint: pending.endpoint,
                            profile: pending.profile,
                        })
                    })();
                    let _ = tx.send(result);
                    crate::ui_widgets::wake_ui();
                })
                .is_ok()
            {
                self.external_edit_prepares.push(rx);
            }
            return;
        }

        let mut uploaded_info: Option<(u64, PendingExternalUpload)> = None;
        let mut reloaded_info: Option<(u64, PathBuf, PendingExternalReload)> = None;
        for (&edit_id, edit) in self.external_edits.iter_mut() {
            if edit
                .in_flight_upload
                .as_ref()
                .is_some_and(|u| u.job_id == job_id)
            {
                if let Some(upload) = edit.in_flight_upload.take() {
                    uploaded_info = Some((edit_id, upload));
                }
                break;
            }
            if edit.reloading.as_ref().is_some_and(|r| r.job_id == job_id) {
                if let Some(reloading) = edit.reloading.take() {
                    reloaded_info = Some((edit_id, edit.local_path.clone(), reloading));
                }
                break;
            }
        }
        if let Some((edit_id, upload)) = uploaded_info {
            let parent_dir = remote_parent(&upload.remote_path);
            if let Some(list_id) = self.queue(
                Operation::List(parent_dir),
                crate::i18n::text("msg.662a6c19acdfe36c").into(),
                false,
            ) {
                if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                    edit.post_upload_stat_job = Some((
                        list_id,
                        upload.sha256,
                        upload.local_size,
                        upload.remote_path,
                    ));
                }
            } else if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                let fallback_stamp = crate::remote_external_edit::FileStamp {
                    size: upload.local_size,
                    mtime: None,
                };
                if edit.remote_path == upload.remote_path {
                    edit.expected_stamp = fallback_stamp;
                }
                let newer_pending = edit
                    .latest_pending
                    .as_ref()
                    .filter(|p| p.sha256 != upload.sha256)
                    .cloned();
                if newer_pending.is_none() {
                    edit.latest_pending = None;
                    edit.sync_state = ExternalEditSyncState::Synced;
                }
                self.external_edit_watcher
                    .mark_uploaded(edit_id, upload.sha256, fallback_stamp);
                if let Some(next_candidate) = newer_pending {
                    self.start_external_edit_stat_check(edit_id, next_candidate);
                }
            }
        }
        if let Some((edit_id, local_path, reloading)) = reloaded_info {
            let candidate_stamp = reloading.candidate_stamp;
            let previous_conflict = reloading.previous_conflict;
            let staging_dir = reloading.staging_dir;
            let staging_path = reloading.staging_path;
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new()
                .name("quasar-ext-edit-reload-publish".into())
                .spawn(move || {
                    let res = (|| -> std::result::Result<([u8; 32], u64), String> {
                        let bytes = std::fs::read(&staging_path).map_err(|e| e.to_string())?;
                        let hash = crate::remote_external_edit::sha256_bytes(&bytes);
                        let size = bytes.len() as u64;
                        let target_parent = local_path
                            .parent()
                            .ok_or_else(|| "missing local temp parent".to_owned())?;
                        let sibling_dir = tempfile::Builder::new()
                            .prefix(".quasar-reload-")
                            .tempdir_in(target_parent)
                            .map_err(|e| e.to_string())?;
                        let staged_target = sibling_dir.path().join("published.bin");
                        {
                            use std::io::Write;
                            let mut f = std::fs::File::create(&staged_target)
                                .map_err(|e| e.to_string())?;
                            f.write_all(&bytes).map_err(|e| e.to_string())?;
                            f.sync_all().map_err(|e| e.to_string())?;
                        }
                        crate::transfer_stage::publish_local(&staged_target, &local_path, true)
                            .map_err(|e| format!("{e:#}"))?;
                        drop(sibling_dir);
                        drop(staging_dir);
                        Ok((hash, size))
                    })();
                    let _ = tx.send(res);
                    crate::ui_widgets::wake_ui();
                })
                .is_ok()
            {
                if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                    edit.reloading_publish = Some(PendingExternalReloadPublish {
                        rx,
                        candidate_stamp,
                        previous_conflict,
                    });
                }
            } else {
                if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                    edit.latest_pending = Some(previous_conflict.candidate.clone());
                    edit.sync_state = ExternalEditSyncState::Failed {
                        reason: previous_conflict.check_state,
                        detail: ExternalEditErrorDetail::Phrase("msg.d304d015392ff505"),
                    };
                }
                self.external_edit_conflicts.push_front(previous_conflict);
            }
        }
    }

    fn handle_external_edit_job_failed(&mut self, job_id: u64, message: &str) -> bool {
        let mut matched = false;
        let before_dl = self.external_edit_downloads.len();
        self.external_edit_downloads
            .retain(|item| item.job_id != job_id);
        if self.external_edit_downloads.len() != before_dl {
            matched = true;
        }
        let mut failed_checks = Vec::new();
        let mut remaining_checks = Vec::with_capacity(self.external_edit_stat_checks.len());
        for check in std::mem::take(&mut self.external_edit_stat_checks) {
            if check.list_job_id == job_id {
                matched = true;
                failed_checks.push(check);
            } else {
                remaining_checks.push(check);
            }
        }
        self.external_edit_stat_checks = remaining_checks;
        for check in failed_checks {
            if let Some(edit) = self.external_edits.get_mut(&check.edit_id) {
                if edit.latest_pending.is_none() {
                    edit.latest_pending = Some(check.candidate);
                }
                edit.sync_state = ExternalEditSyncState::Failed {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    detail: ExternalEditErrorDetail::Raw(message.to_owned()),
                };
            }
        }
        let mut restored_conflicts = Vec::new();
        let mut exclusive_conflict_msg = false;
        for edit in self.external_edits.values_mut() {
            if edit
                .in_flight_upload
                .as_ref()
                .is_some_and(|u| u.job_id == job_id)
            {
                matched = true;
                let upload = edit.in_flight_upload.take().unwrap();
                if edit.latest_pending.is_none() {
                    edit.latest_pending = Some(crate::remote_external_edit::UploadCandidate {
                        remote_path: edit.remote_path.clone(),
                        local_path: edit.local_path.clone(),
                        sha256: upload.sha256,
                        local_size: upload.local_size,
                    });
                }
                let detail = if upload.exclusive {
                    exclusive_conflict_msg = true;
                    ExternalEditErrorDetail::Phrase("msg.aa988d7084f824e1")
                } else {
                    ExternalEditErrorDetail::Raw(message.to_owned())
                };
                edit.sync_state = ExternalEditSyncState::Failed {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    detail,
                };
            }
            if edit
                .post_upload_stat_job
                .as_ref()
                .is_some_and(|(list_id, _, _, _)| *list_id == job_id)
            {
                matched = true;
                let (_, sha256, local_size, uploaded_path) =
                    edit.post_upload_stat_job.take().unwrap();
                let fallback_stamp = crate::remote_external_edit::FileStamp {
                    size: local_size,
                    mtime: None,
                };
                if edit.remote_path == uploaded_path {
                    edit.expected_stamp = fallback_stamp;
                }
                if edit
                    .latest_pending
                    .as_ref()
                    .is_some_and(|p| p.sha256 == sha256)
                {
                    edit.latest_pending = None;
                }
                edit.sync_state = ExternalEditSyncState::Failed {
                    reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    detail: ExternalEditErrorDetail::Raw(message.to_owned()),
                };
            }
            if edit.reloading.as_ref().is_some_and(|r| r.job_id == job_id) {
                matched = true;
                let reloading = edit.reloading.take().unwrap();
                edit.latest_pending = Some(reloading.previous_conflict.candidate.clone());
                edit.sync_state = ExternalEditSyncState::Failed {
                    reason: reloading.previous_conflict.check_state,
                    detail: ExternalEditErrorDetail::Raw(message.to_owned()),
                };
                restored_conflicts.push(reloading.previous_conflict);
            }
        }
        if exclusive_conflict_msg {
            self.set_file_error_phrase("msg.aa988d7084f824e1");
        }
        for conflict in restored_conflicts {
            self.external_edit_conflicts.push_front(conflict);
        }
        matched
    }

    fn handle_external_edit_stat_listed(&mut self, list_job_id: u64, entries: &[sftp::Entry]) {
        if let Some(pos) = self
            .external_edit_stat_checks
            .iter()
            .position(|check| check.list_job_id == list_job_id)
        {
            let check = self.external_edit_stat_checks.swap_remove(pos);
            let Some((expected_stamp, profile, remote_path, endpoint, latest_candidate)) =
                self.external_edits.get(&check.edit_id).map(|e| {
                    (
                        e.expected_stamp,
                        e.profile.clone(),
                        e.remote_path.clone(),
                        e.endpoint.clone(),
                        e.latest_pending.clone().unwrap_or_else(|| check.candidate.clone()),
                    )
                })
            else {
                return;
            };
            if !self.connected || endpoint != self.active_endpoint() {
                if let Some(edit) = self.external_edits.get_mut(&check.edit_id) {
                    edit.latest_pending = Some(latest_candidate);
                    edit.sync_state = ExternalEditSyncState::Deferred {
                        reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                    };
                }
                return;
            }
            let check_state = crate::remote_external_edit::classify_remote_listing(
                expected_stamp,
                &remote_path,
                entries,
            );
            let prod_header = self.prod_header_for_profile(&profile);
            let host_label = Self::external_edit_host_label(&profile);
            let default_save_as = remote_path
                .rsplit('/')
                .next()
                .filter(|name| !name.is_empty())
                .map(|name| {
                    let candidate = crate::transfer_stage::unique_conflict_path(name, |p| {
                        entries.iter().any(|e| e.name == p)
                    });
                    candidate
                })
                .unwrap_or_default();
            if let Some(edit) = self.external_edits.get_mut(&check.edit_id) {
                edit.latest_pending = Some(latest_candidate.clone());
                edit.sync_state = ExternalEditSyncState::AwaitingDecision(check_state);
            }
            self.external_edit_conflicts.retain(|c| c.edit_id != check.edit_id);
            self.external_edit_conflicts.push_back(ExternalEditConflict {
                edit_id: check.edit_id,
                candidate: latest_candidate,
                check_state,
                host_label,
                prod_header,
                save_as_mode: false,
                save_as_name: default_save_as,
                dialog_error_phrase: None,
            });
            return;
        }

        let mut completed_post_stat: Option<(
            u64,
            [u8; 32],
            crate::remote_external_edit::FileStamp,
            Option<crate::remote_external_edit::UploadCandidate>,
        )> = None;
        for (&edit_id, edit) in self.external_edits.iter_mut() {
            if let Some((stat_id, sha256, local_size, uploaded_path)) =
                edit.post_upload_stat_job.clone()
            {
                if stat_id == list_job_id {
                    edit.post_upload_stat_job = None;
                    let new_stamp = entries
                        .iter()
                        .find(|entry| same_remote_path(&entry.path, &uploaded_path) && entry.regular)
                        .and_then(|entry| {
                            Some(crate::remote_external_edit::FileStamp {
                                size: entry.size?,
                                mtime: entry.modified.and_then(|m| u32::try_from(m).ok()),
                            })
                        })
                        .unwrap_or(crate::remote_external_edit::FileStamp {
                            size: local_size,
                            mtime: None,
                        });
                    if same_remote_path(&edit.remote_path, &uploaded_path) {
                        edit.expected_stamp = new_stamp;
                    }
                    let next_pending = edit
                        .latest_pending
                        .as_ref()
                        .filter(|pending| pending.sha256 != sha256)
                        .cloned();
                    if next_pending.is_none() {
                        edit.latest_pending = None;
                        edit.sync_state = ExternalEditSyncState::Synced;
                    }
                    completed_post_stat = Some((edit_id, sha256, new_stamp, next_pending));
                    break;
                }
            }
        }
        if let Some((edit_id, sha256, new_stamp, next_pending)) = completed_post_stat {
            self.external_edit_watcher
                .mark_uploaded(edit_id, sha256, new_stamp);
            if let Some(candidate) = next_pending {
                self.start_external_edit_stat_check(edit_id, candidate);
            }
        }
    }

    fn poll_external_edits(&mut self) {
        let mut remaining_prepares = Vec::new();
        for rx in std::mem::take(&mut self.external_edit_prepares) {
            match rx.try_recv() {
                Ok(Ok(prepared)) => {
                    let launch_rx = crate::remote_external_edit::spawn_launch_temp_file(
                        prepared.remote_name.clone(),
                        prepared.private_path.clone(),
                    );
                    self.external_edit_launches.push(PendingExternalLaunch {
                        prepared,
                        rx: launch_rx,
                    });
                }
                Ok(Err(err)) => {
                    self.error = err;
                }
                Err(mpsc::TryRecvError::Empty) => remaining_prepares.push(rx),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        self.external_edit_prepares = remaining_prepares;

        let mut remaining_launches = Vec::new();
        for pending in std::mem::take(&mut self.external_edit_launches) {
            match pending.rx.try_recv() {
                Ok(Ok(crate::remote_external_edit::LaunchOutcome::Blocked(reason))) => {
                    if !reason.is_empty() {
                        self.set_file_error_phrase("msg.d1858d102a8f47de");
                    }
                }
                Ok(Ok(crate::remote_external_edit::LaunchOutcome::OpenedWithSafeTextEditor(
                    editor_path,
                ))) if editor_path.to_string_lossy().starts_with("builtin://") => {
                    self.file_action(pending.prepared.remote_path, 0);
                }
                Ok(Ok(
                    crate::remote_external_edit::LaunchOutcome::OpenedWithSystemApp
                    | crate::remote_external_edit::LaunchOutcome::OpenedWithSafeTextEditor(_),
                )) => {
                    let p = pending.prepared;
                    let existing_ids: Vec<u64> = self
                        .external_edits
                        .iter()
                        .filter(|(_, item)| item.remote_path == p.remote_path)
                        .map(|(&id, _)| id)
                        .collect();
                    for old_id in existing_ids {
                        self.external_edit_watcher.remove_tracker(old_id);
                        self.external_edits.remove(&old_id);
                    }
                    let tracker = crate::remote_external_edit::ExternalEditTracker::new(
                        p.remote_path.clone(),
                        p.private_path.clone(),
                        p.initial_sha256,
                        p.stamp,
                    );
                    self.external_edit_watcher.add_tracker(p.edit_id, tracker);
                    self.external_edits.insert(
                        p.edit_id,
                        ActiveExternalEdit {
                            remote_path: p.remote_path,
                            local_path: p.private_path,
                            _temp_dir: Some(p.private_dir),
                            endpoint: p.endpoint,
                            profile: p.profile,
                            expected_stamp: p.stamp,
                            latest_pending: None,
                            sync_state: ExternalEditSyncState::Synced,
                            last_reloaded_sha256: None,
                            in_flight_upload: None,
                            post_upload_stat_job: None,
                            reloading: None,
                            reloading_publish: None,
                        },
                    );
                }
                Ok(Err(err)) => {
                    self.error = err;
                }
                Err(mpsc::TryRecvError::Empty) => remaining_launches.push(pending),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        self.external_edit_launches = remaining_launches;

        let mut remaining_copies = Vec::new();
        for rx in std::mem::take(&mut self.external_edit_copy_results) {
            match rx.try_recv() {
                Ok(Ok(saved_path)) => {
                    self.status = FileStatus::External(crate::tr_format!(
                        "msg.fc2c4c2b8f12e9bd",
                        path = saved_path.display()
                    ));
                }
                Ok(Err(err)) => {
                    self.error = crate::tr_format!("msg.1b398bdc49dad8c4", error = err);
                }
                Err(mpsc::TryRecvError::Empty) => remaining_copies.push(rx),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        self.external_edit_copy_results = remaining_copies;

        let mut publish_done = Vec::new();
        let mut publish_failed = Vec::new();
        for (&edit_id, edit) in self.external_edits.iter_mut() {
            let Some(publish) = edit.reloading_publish.take() else {
                continue;
            };
            match publish.rx.try_recv() {
                Ok(Ok((hash, size))) => {
                    let confirmed_stamp = crate::remote_external_edit::FileStamp {
                        size,
                        mtime: publish.candidate_stamp.mtime,
                    };
                    edit.expected_stamp = confirmed_stamp;
                    edit.last_reloaded_sha256 = Some(hash);
                    edit.latest_pending = None;
                    edit.sync_state = ExternalEditSyncState::Synced;
                    publish_done.push((edit_id, hash, confirmed_stamp));
                }
                Ok(Err(err)) => {
                    edit.latest_pending = Some(publish.previous_conflict.candidate.clone());
                    edit.sync_state = ExternalEditSyncState::Failed {
                        reason: publish.previous_conflict.check_state,
                        detail: ExternalEditErrorDetail::Raw(err.clone()),
                    };
                    publish_failed.push((err, publish.previous_conflict));
                }
                Err(mpsc::TryRecvError::Empty) => {
                    edit.reloading_publish = Some(publish);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    edit.latest_pending = Some(publish.previous_conflict.candidate.clone());
                    edit.sync_state = ExternalEditSyncState::Failed {
                        reason: publish.previous_conflict.check_state,
                        detail: ExternalEditErrorDetail::None,
                    };
                    publish_failed.push((String::new(), publish.previous_conflict));
                }
            }
        }
        for (edit_id, hash, confirmed_stamp) in publish_done {
            self.external_edit_watcher
                .mark_uploaded(edit_id, hash, confirmed_stamp);
        }
        for (err, conflict) in publish_failed {
            if !err.is_empty() {
                self.error = err;
            }
            self.external_edit_conflicts.push_front(conflict);
        }

        let mut rechecks_ready = Vec::new();
        let mut remaining_rechecks = Vec::new();
        for (edit_id, rx) in std::mem::take(&mut self.external_edit_rechecks) {
            match rx.try_recv() {
                Ok(Ok((sha256, local_size))) => {
                    rechecks_ready.push((edit_id, sha256, local_size));
                }
                Ok(Err(err)) => {
                    self.error = err.clone();
                    if let Some(edit) = self.external_edits.get_mut(&edit_id) {
                        edit.sync_state = ExternalEditSyncState::Failed {
                            reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                            detail: ExternalEditErrorDetail::Raw(err),
                        };
                    }
                }
                Err(mpsc::TryRecvError::Empty) => remaining_rechecks.push((edit_id, rx)),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        self.external_edit_rechecks = remaining_rechecks;
        for (edit_id, sha256, local_size) in rechecks_ready {
            let candidate = self.external_edits.get_mut(&edit_id).map(|edit| {
                let cand = crate::remote_external_edit::UploadCandidate {
                    remote_path: edit.remote_path.clone(),
                    local_path: edit.local_path.clone(),
                    sha256,
                    local_size,
                };
                edit.latest_pending = Some(cand.clone());
                cand
            });
            if let Some(cand) = candidate {
                self.start_external_edit_stat_check(edit_id, cand);
            }
        }

        if self.external_edits.is_empty() {
            return;
        }
        let events = self.external_edit_watcher.poll_events();
        for event in events {
            match event {
                crate::remote_external_edit::ExternalEditWorkerEvent::ReadyToUpload {
                    id,
                    candidate,
                } => {
                    let active_ep = self.active_endpoint();
                    let Some(edit) = self.external_edits.get_mut(&id) else {
                        continue;
                    };
                    if edit.last_reloaded_sha256 == Some(candidate.sha256) {
                        continue;
                    }
                    edit.last_reloaded_sha256 = None;
                    edit.latest_pending = Some(candidate.clone());
                    let endpoint_matches = self.connected && edit.endpoint == active_ep;
                    let busy = edit.in_flight_upload.is_some()
                        || edit.post_upload_stat_job.is_some()
                        || edit.reloading.is_some()
                        || edit.reloading_publish.is_some()
                        || self.external_edit_stat_checks.iter().any(|c| c.edit_id == id)
                        || self.external_edit_conflicts.iter().any(|c| c.edit_id == id);
                    if !endpoint_matches {
                        edit.sync_state = ExternalEditSyncState::Deferred {
                            reason: crate::remote_external_edit::RemoteCheckState::CheckFailed,
                        };
                        continue;
                    }
                    if busy {
                        if let Some(active) = self
                            .external_edit_conflicts
                            .iter_mut()
                            .find(|c| c.edit_id == id)
                        {
                            active.candidate = candidate;
                        }
                        continue;
                    }
                    self.start_external_edit_stat_check(id, candidate);
                }
                crate::remote_external_edit::ExternalEditWorkerEvent::Error { error, .. } => {
                    self.error = error;
                }
            }
        }
    }

    fn show_external_edit_conflict_dialog(&mut self, ctx: &egui::Context) {
        let Some(conflict) = self.external_edit_conflicts.front_mut() else {
            return;
        };
        let check_state = conflict.check_state;
        let prod_header = conflict.prod_header.clone();
        let remote_path = conflict.candidate.remote_path.clone();
        let host_label = conflict.host_label.clone();
        enum ExternalEditChoice {
            Defer,
            ReloadFromServer,
            UploadOverwrite,
            RecreateExclusive,
            SaveUnderNewName(String),
            SaveLocalCopy,
            Recheck,
        }
        let mut decision: Option<ExternalEditChoice> = None;
        let mut open = true;
        let title_key = match check_state {
            crate::remote_external_edit::RemoteCheckState::Matches(_) => "msg.b649c91ad3437b28",
            _ => "msg.e0dc01b8bd93570f",
        };
        crate::ui_dialogs::Window::new(title_key)
            .open(&mut open)
            .id(egui::Id::unique(("external-edit-conflict", self.ui_namespace)))
            .collapsible(false)
            .modal(true)
            .resizable(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                if let Some(header) = &prod_header {
                    strip_enter_keys(ui);
                    render_prod_warning_banner(ui, header);
                }
                let prompt_text = match check_state {
                    crate::remote_external_edit::RemoteCheckState::Matches(_) => crate::tr_format!(
                        "msg.39425c953edd893a",
                        path = remote_path,
                        host = host_label
                    ),
                    crate::remote_external_edit::RemoteCheckState::Missing => crate::tr_format!(
                        "msg.485c029b98791f9e",
                        path = remote_path,
                        host = host_label
                    ),
                    crate::remote_external_edit::RemoteCheckState::Modified(_) => crate::tr_format!(
                        "msg.31a2c628cda7d99b",
                        path = remote_path,
                        host = host_label
                    ),
                    crate::remote_external_edit::RemoteCheckState::CheckFailed => crate::tr_format!(
                        "msg.4806dac81d7260ed",
                        path = remote_path,
                        host = host_label
                    ),
                };
                ui.add(egui::Label::new(prompt_text).wrap());
                ui.monospace(&remote_path);
                if matches!(
                    check_state,
                    crate::remote_external_edit::RemoteCheckState::Missing
                ) && conflict.save_as_mode
                {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.279a53cd5b9eb727"));
                        ui.add(
                            egui::TextEdit::singleline(&mut conflict.save_as_name)
                                .desired_width(ui.available_width()),
                        );
                    });
                }
                if let Some(error_key) = conflict.dialog_error_phrase {
                    crate::ui_widgets::error_notification(ui, crate::i18n::text(error_key));
                }
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .add(egui::Button::new(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).wrap())
                        .clicked()
                    {
                        decision = Some(ExternalEditChoice::Defer);
                    }
                    if ui
                        .add(egui::Button::new(crate::i18n::text("msg.6bce19179e86db4f")).wrap())
                        .clicked()
                    {
                        decision = Some(ExternalEditChoice::SaveLocalCopy);
                    }
                    match check_state {
                        crate::remote_external_edit::RemoteCheckState::Matches(_) => {
                            if crate::ui_widgets::primary_action(
                                ui,
                                crate::i18n::text("msg.a79c40d90970ad46"),
                            )
                            .clicked()
                            {
                                decision = Some(ExternalEditChoice::UploadOverwrite);
                            }
                        }
                        crate::remote_external_edit::RemoteCheckState::Modified(_) => {
                            if ui
                                .add(
                                    egui::Button::new(crate::i18n::text("msg.1e5922d28485bbba"))
                                        .wrap(),
                                )
                                .clicked()
                            {
                                decision = Some(ExternalEditChoice::ReloadFromServer);
                            }
                            if crate::ui_widgets::primary_action(
                                ui,
                                crate::i18n::text("msg.63955ec3bb52ff01"),
                            )
                            .clicked()
                            {
                                decision = Some(ExternalEditChoice::UploadOverwrite);
                            }
                        }
                        crate::remote_external_edit::RemoteCheckState::Missing => {
                            if ui
                                .add(
                                    egui::Button::new(crate::i18n::text("msg.f8a483d40f05128f"))
                                        .wrap(),
                                )
                                .clicked()
                            {
                                if !conflict.save_as_mode {
                                    conflict.save_as_mode = true;
                                    conflict.dialog_error_phrase = None;
                                } else {
                                    let trimmed = conflict.save_as_name.trim().to_owned();
                                    let parent_dir = remote_parent(&remote_path);
                                    match remote_child(&parent_dir, &trimmed) {
                                        Ok(new_remote) => {
                                            decision = Some(ExternalEditChoice::SaveUnderNewName(
                                                new_remote,
                                            ));
                                        }
                                        Err(_) => {
                                            conflict.dialog_error_phrase =
                                                Some("msg.d4cc261ea28da132");
                                        }
                                    }
                                }
                            }
                            if crate::ui_widgets::primary_action(
                                ui,
                                crate::i18n::text("msg.3e62c0e53353d0cc"),
                            )
                            .clicked()
                            {
                                decision = Some(ExternalEditChoice::RecreateExclusive);
                            }
                        }
                        crate::remote_external_edit::RemoteCheckState::CheckFailed => {
                            if crate::ui_widgets::primary_action(
                                ui,
                                crate::i18n::text("msg.a6d3aac8eb14f480"),
                            )
                            .clicked()
                            {
                                decision = Some(ExternalEditChoice::Recheck);
                            }
                        }
                    }
                });
                let escape_pressed = ui.input_mut(|input| {
                    if let Some(pos) = input.events.iter().position(|event| {
                        matches!(
                            event,
                            egui::Event::Key {
                                key: egui::Key::Escape,
                                pressed: true,
                                modifiers,
                                ..
                            } if !modifiers.any()
                        )
                    }) {
                        input.events.remove(pos);
                        true
                    } else {
                        false
                    }
                });
                if decision.is_none() && escape_pressed {
                    decision = Some(ExternalEditChoice::Defer);
                }
            });
        if !open && decision.is_none() {
            decision = Some(ExternalEditChoice::Defer);
        }
        if let Some(choice) = decision {
            if let Some(conflict) = self.external_edit_conflicts.pop_front() {
                match choice {
                    ExternalEditChoice::Defer => {
                        if let Some(edit) = self.external_edits.get_mut(&conflict.edit_id) {
                            if edit.latest_pending.is_none() {
                                edit.latest_pending = Some(conflict.candidate);
                            }
                            edit.sync_state = ExternalEditSyncState::Deferred {
                                reason: conflict.check_state,
                            };
                        }
                    }
                    ExternalEditChoice::SaveLocalCopy => {
                        if let Some(edit) = self.external_edits.get_mut(&conflict.edit_id) {
                            if edit.latest_pending.is_none() {
                                edit.latest_pending = Some(conflict.candidate.clone());
                            }
                            edit.sync_state = ExternalEditSyncState::Deferred {
                                reason: conflict.check_state,
                            };
                        }
                        if let Err(err) = self.save_external_edit_local_copy(conflict.edit_id, None)
                        {
                            self.error =
                                crate::tr_format!("msg.1b398bdc49dad8c4", error = format!("{err:#}"));
                        }
                    }
                    ExternalEditChoice::Recheck => {
                        let _ = self.recheck_external_edit(conflict.edit_id);
                    }
                    ExternalEditChoice::ReloadFromServer => {
                        let actual_stamp = match conflict.check_state {
                            crate::remote_external_edit::RemoteCheckState::Modified(stamp)
                            | crate::remote_external_edit::RemoteCheckState::Matches(stamp) => {
                                stamp
                            }
                            _ => {
                                self.external_edit_conflicts.push_front(conflict);
                                return;
                            }
                        };
                        let Some((remote, endpoint)) = self
                            .external_edits
                            .get(&conflict.edit_id)
                            .map(|edit| (edit.remote_path.clone(), edit.endpoint.clone()))
                        else {
                            return;
                        };
                        if !self.connected || endpoint != self.active_endpoint() {
                            self.set_file_error_phrase("msg.d304d015392ff505");
                            if let Some(edit) = self.external_edits.get_mut(&conflict.edit_id) {
                                edit.latest_pending = Some(conflict.candidate.clone());
                                edit.sync_state = ExternalEditSyncState::Failed {
                                    reason: conflict.check_state,
                                    detail: ExternalEditErrorDetail::Phrase("msg.d304d015392ff505"),
                                };
                            }
                            self.external_edit_conflicts.push_front(conflict);
                            return;
                        }
                        let Ok(staging_dir) = tempfile::Builder::new()
                            .prefix("quasar-ext-reload-")
                            .tempdir()
                        else {
                            if let Some(edit) = self.external_edits.get_mut(&conflict.edit_id) {
                                edit.latest_pending = Some(conflict.candidate.clone());
                                edit.sync_state = ExternalEditSyncState::Failed {
                                    reason: conflict.check_state,
                                    detail: ExternalEditErrorDetail::Phrase("msg.d1858d102a8f47de"),
                                };
                            }
                            self.external_edit_conflicts.push_front(conflict);
                            return;
                        };
                        let staging_path = staging_dir.path().join("reload.bin");
                        let op = Operation::Download {
                            remote,
                            local: staging_path.clone(),
                            directory: false,
                            options: Options {
                                overwrite: true,
                                resume: false,
                                preserve_time: true,
                            },
                            protocol: self.file_protocol,
                        };
                        if let Some(job_id) = self.queue(
                            op,
                            crate::i18n::text("msg.1e5922d28485bbba").into(),
                            false,
                        ) {
                            if let Some(edit) = self.external_edits.get_mut(&conflict.edit_id) {
                                edit.sync_state = ExternalEditSyncState::Reloading;
                                edit.reloading = Some(PendingExternalReload {
                                    job_id,
                                    staging_dir,
                                    staging_path,
                                    candidate_stamp: actual_stamp,
                                    previous_conflict: conflict,
                                });
                            }
                        } else {
                            self.set_file_error_phrase("msg.d304d015392ff505");
                            if let Some(edit) = self.external_edits.get_mut(&conflict.edit_id) {
                                edit.latest_pending = Some(conflict.candidate.clone());
                                edit.sync_state = ExternalEditSyncState::Failed {
                                    reason: conflict.check_state,
                                    detail: ExternalEditErrorDetail::Phrase("msg.d304d015392ff505"),
                                };
                            }
                            self.external_edit_conflicts.push_front(conflict);
                        }
                    }
                    ExternalEditChoice::UploadOverwrite => {
                        let target = conflict.candidate.remote_path.clone();
                        self.queue_external_edit_upload(
                            conflict.edit_id,
                            &conflict.candidate,
                            target,
                            false,
                        );
                    }
                    ExternalEditChoice::RecreateExclusive => {
                        let target = conflict.candidate.remote_path.clone();
                        self.queue_external_edit_upload(
                            conflict.edit_id,
                            &conflict.candidate,
                            target,
                            true,
                        );
                    }
                    ExternalEditChoice::SaveUnderNewName(new_remote) => {
                        self.queue_external_edit_upload(
                            conflict.edit_id,
                            &conflict.candidate,
                            new_remote,
                            true,
                        );
                    }
                }
            }
        }
    }

    fn poll_hardlinks(&mut self) {
        let mut pending = Vec::new();
        let mut succeeded_any = false;
        for rx in std::mem::take(&mut self.hardlink_results) {
            match rx.try_recv() {
                Ok(Ok(_)) => {
                    succeeded_any = true;
                }
                Ok(Err(error)) => {
                    self.set_file_error_detail(FileError::RemoteOperation(Arc::new(error)));
                }
                Err(mpsc::TryRecvError::Empty) => pending.push(rx),
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        self.hardlink_results = pending;
        if succeeded_any && self.connected {
            self.refresh_remote_in_place();
        }
    }

    fn poll_sftp_sudo_probe(&mut self) {
        let Some(rx) = &self.sftp_sudo_probe else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(())) => {
                self.sftp_sudo_probe = None;
                self.status = FileStatus::Phrase("msg.d3a69e5a9932a95c");
            }
            Ok(Err(event)) => {
                self.sftp_sudo_probe = None;
                if event == crate::sftp_shell_adapter::SudoStderrEvent::AuthFailure {
                    if let Some(lease) = self.sftp_sudo_lease.as_mut() {
                        lease.record_auth_failure();
                    }
                    self.set_file_error_phrase("msg.e226a01936611c5e");
                } else {
                    self.set_file_error_phrase("msg.e226a01936611c5e");
                }
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.sftp_sudo_probe = None;
            }
        }
    }

    fn show_sftp_sudo_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.sftp_sudo_prompt.take() else {
            return;
        };
        let mut open = true;
        let mut submit = false;
        let mut cancel = false;
        let lease_blocked = self
            .sftp_sudo_lease
            .as_ref()
            .is_some_and(|lease| lease.sudo_failed);
        crate::ui_dialogs::Window::new("msg.d3a69e5a9932a95c")
            .open(&mut open)
            .id(egui::Id::unique(("sftp-sudo-dialog", self.ui_namespace)))
            .collapsible(false)
            .modal(true)
            .resizable(false)
            .default_width(440.0)
            .show(ctx, |ui| {
                if let Some(header) = &prompt.prod_header {
                    strip_enter_keys(ui);
                    render_prod_warning_banner(ui, header);
                }
                let pw_label = crate::i18n::text("msg.8f786f5b38e2ffed");
                let path_label = crate::i18n::text("msg.121601ce3f85ea70");
                let cap_w = crate::ui_widgets::measure_caption_width(ui, &[pw_label, path_label]);
                crate::ui_widgets::connection_field_with_width(ui, pw_label, cap_w, |ui| {
                    let resp = crate::ui_widgets::secret_text_edit_enabled(
                        ui,
                        true,
                        ui.make_persistent_id(("sftp-sudo-password", self.ui_namespace)),
                        None,
                        &mut *prompt.password,
                    );
                    if prompt.focus {
                        resp.request_focus();
                        prompt.focus = false;
                    }
                });
                crate::ui_widgets::connection_field_with_width(ui, path_label, cap_w, |ui| {
                    crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut prompt.server_path),
                    );
                });
                if prompt.is_prod {
                    ui.checkbox(
                        &mut prompt.prod_confirmed,
                        crate::i18n::text("msg.d58e062bc09459db"),
                    );
                }
                crate::ui_widgets::error_notification(ui, &prompt.error);
                let can_submit = !lease_blocked
                    && !prompt.password.is_empty()
                    && (!prompt.is_prod || prompt.prod_confirmed);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    submit = ui
                        .add_enabled(
                            can_submit,
                            crate::ui_widgets::primary_button(
                                ui,
                                crate::i18n::text("msg.d3a69e5a9932a95c"),
                            ),
                        )
                        .clicked();
                });
            });
        if !open {
            cancel = true;
        }
        if cancel {
            prompt.password.zeroize();
            return;
        }
        if submit {
            let pw = std::mem::replace(&mut prompt.password, Zeroizing::new(String::new()));
            match crate::sftp_shell_adapter::SftpSudoLease::new(
                pw,
                prompt.server_path.trim().to_owned(),
                prompt.is_prod,
                Duration::from_secs(300),
            ) {
                Ok(mut lease) => {
                    if prompt.prod_confirmed {
                        lease.confirm_prod();
                    }
                    match (lease.build_non_pty_command(), lease.password_stdin_line()) {
                        (Ok(cmd_parts), Ok(stdin_line)) => {
                            let Some(profile) = self.active_profile.clone() else {
                                return;
                            };
                            let ssh_pw = self.relay_password();
                            let ssh_pp = Zeroizing::new(self.passphrase.clone());
                            let remote_cmd = cmd_parts
                                .iter()
                                .map(|arg| sftp::shell_quote(arg))
                                .collect::<Vec<_>>()
                                .join(" ");
                            let (tx, rx) = mpsc::channel();
                            self.sftp_sudo_lease = Some(lease);
                            if std::thread::Builder::new()
                                .name("sftp-sudo-probe".into())
                                .spawn(move || {
                                    let stop = AtomicBool::new(false);
                                    let cancel = AtomicBool::new(false);
                                    let pw_opt = (!ssh_pw.is_empty()).then_some(ssh_pw.as_str());
                                    let pp_opt = (!ssh_pp.is_empty()).then_some(ssh_pp.as_str());
                                    let check_cmd = format!(
                                        "sudo -k -S -p {} -- test -x {}",
                                        sftp::shell_quote(
                                            crate::sftp_shell_adapter::SUDO_PROMPT_MARKER
                                        ),
                                        sftp::shell_quote(
                                            cmd_parts.last().map(String::as_str).unwrap_or("")
                                        )
                                    );
                                    let _ = remote_cmd;
                                    let outcome =
                                        match crate::openssh_sftp::run_openssh_remote_command(
                                            &profile,
                                            pw_opt,
                                            pp_opt,
                                            &check_cmd,
                                            Some(stdin_line.as_bytes()),
                                            8192,
                                            Some(stdin_line.trim_end_matches('\n')),
                                            &stop,
                                            &cancel,
                                        ) {
                                            Ok((0, _, _)) => Ok(()),
                                            Ok((_, _, stderr)) => {
                                                let ev =
                                                    crate::sftp_shell_adapter::classify_sudo_stderr(
                                                        &stderr,
                                                    );
                                                Err(ev)
                                            }
                                            Err(_) => Err(
                                                crate::sftp_shell_adapter::SudoStderrEvent::Other,
                                            ),
                                        };
                                    let _ = tx.send(outcome);
                                    crate::ui_widgets::wake_ui();
                                })
                                .is_ok()
                            {
                                self.sftp_sudo_probe = Some(rx);
                            }
                            return;
                        }
                        _ => {
                            prompt.error = crate::i18n::text("msg.e226a01936611c5e").to_owned();
                        }
                    }
                }
                Err(_) => {
                    prompt.error = crate::i18n::text("msg.e226a01936611c5e").to_owned();
                }
            }
        }
        self.sftp_sudo_prompt = Some(prompt);
    }

    pub(in crate::files) fn sync_transfer_keepawake(&mut self) {
        let active_transfer = self.jobs.iter().any(|job| job.copying && !job.finished)
            || self.parked.values().any(|saved| {
                saved
                    .jobs
                    .iter()
                    .any(|job| job.copying && !job.finished)
            })
            || self
                .commander
                .as_ref()
                .is_some_and(panel::Commander::has_active_transfer)
            || self
                .explorer_moves
                .as_ref()
                .is_some_and(panel::Commander::has_active_transfer)
            || self.has_active_local_work();
        if active_transfer {
            if self.keep_awake.is_none() {
                self.keep_awake = Some(crate::transfer_keepawake::KeepAwakeGuard::acquire(
                    "sftp-transfer",
                ));
            }
        } else if self.keep_awake.is_some() {
            self.keep_awake = None;
        }
    }
}

pub(in crate::files) fn decide_transfer_tar_stream(
    files: &[(String, u64)],
    is_resume: bool,
) -> crate::sftp_tar_stream::TarStreamDecision {
    crate::sftp_tar_stream::decide_tar_stream(files, is_resume)
}

pub(in crate::files) fn relay_sftp_file_direct<
    S: crate::openssh_sftp::SftpRelayClient,
    D: crate::openssh_sftp::SftpRelayClient,
>(
    src: &mut S,
    src_path: &str,
    dst: &mut D,
    dst_path: &str,
    max_buffer_bytes: usize,
    cancel: &AtomicBool,
    on_progress: impl FnMut(u64),
) -> Result<u64> {
    let _keep_awake = crate::transfer_keepawake::KeepAwakeGuard::acquire("sftp-transfer");
    crate::openssh_sftp::relay_file_pipelined(
        src,
        src_path,
        dst,
        dst_path,
        max_buffer_bytes,
        cancel,
        on_progress,
    )
}

impl Drop for Manager {
    fn drop(&mut self) {
        if let Some(prompt) = self.sftp_sudo_prompt.as_mut() {
            prompt.password.zeroize();
        }
        self.password.zeroize();
        self.passphrase.zeroize();
    }
}



fn bytes(value: u64) -> String {
    if value >= 1024 * 1024 * 1024 {
        crate::tr_format!(
            "msg.7f900d9591bee1ff",
            value as f64 / (1024.0 * 1024.0 * 1024.0)
        )
    } else if value >= 1024 * 1024 {
        crate::tr_format!("msg.8a0ee8f8085f436b", value as f64 / (1024.0 * 1024.0))
    } else if value >= 1024 {
        crate::tr_format!("msg.8d45ba26f03d1079", value as f64 / 1024.0)
    } else {
        crate::tr_format!("msg.42fbc0ec920c07db", value = value)
    }
}



pub(crate) fn remote_parent(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit_once('/')
        .map(|(p, _)| if p.is_empty() { "/".into() } else { p.into() })
        .unwrap_or_else(|| "/".into())
}

pub(crate) fn remote_child(parent: &str, name: &str) -> Result<String> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        bail!(crate::i18n::text("msg.26458df8786df00b"));
    }
    Ok(format!("{}/{}", parent.trim_end_matches('/'), name))
}

pub(crate) fn local_child(parent: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
        || name.ends_with('.')
        || name.ends_with(' ')
    {
        bail!(crate::i18n::text("msg.0655176851103f5d"));
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let device_port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || device_port.is_some_and(|port| {
        matches!(
            port,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
    }) {
        bail!(crate::i18n::text("msg.8899ab9ba30f7745"));
    }
    Ok(parent.join(name))
}



pub(crate) fn within_directory(root: &str, path: &str) -> bool {
    root == "/"
        || path == root
        || path
            .strip_prefix(root.trim_end_matches('/'))
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn directory_row_elided(
    ui: &mut egui::Ui,
    icon: Icon,
    name: &str,
    selected: bool,
    current: bool,
) -> (egui::Response, bool) {
    ui.scope(|ui| {
        let accent = ui.visuals().selection.stroke.color;
        if current {
            ui.visuals_mut().selection.bg_fill = accent.gamma_multiply(0.45);
            ui.visuals_mut().selection.stroke = egui::Stroke::new(1.5_f32, accent);
        }
        let (response, elided) = crate::ui_widgets::icon_label_elided(
            ui,
            icon,
            name,
            selected || current,
            ui.spacing().interact_size.y,
        );
        if current {
            let rect = response.rect.shrink(0.75);
            ui.painter()
                .rect_stroke(rect, 3.0, egui::Stroke::new(1.5_f32, accent), egui::StrokeKind::Inside);
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left() + 1.5, rect.top() + 2.0),
                    egui::pos2(rect.left() + 1.5, rect.bottom() - 2.0),
                ],
                egui::Stroke::new(3.0_f32, accent),
            );
        }
        (response, elided)
    })
    .inner
}

pub(crate) fn posix_cd_command(path: &str) -> Option<String> {
    if path.is_empty() || path.contains('\0') || path.contains('\r') || path.contains('\n') {
        return None;
    }
    let escaped = path.replace('\'', "'\"'\"'");
    Some(format!("cd -- '{escaped}'\r"))
}

fn same_remote_path(a: &str, b: &str) -> bool {
    fn normalize(value: &str) -> &str {
        let trimmed = value.trim_end_matches('/');
        if trimmed.is_empty() && value.starts_with('/') {
            "/"
        } else {
            trimmed
        }
    }
    normalize(a) == normalize(b)
}



fn openssh_join_remote(base: &str, name: &str) -> String {
    if base == "/" || base.is_empty() {
        format!("/{name}")
    } else {
        format!("{}/{name}", base.trim_end_matches('/'))
    }
}

fn openssh_list_entries(
    client: &mut crate::openssh_sftp::OpenSshSftpClient,
    dir: &str,
) -> Result<Vec<sftp::Entry>> {
    let raw = client.readdir(dir)?;
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw {
        if entry.filename == "." || entry.filename == ".." {
            continue;
        }
        let path = openssh_join_remote(dir, &entry.filename);
        out.push(sftp::Entry {
            path,
            name: entry.filename,
            directory: entry.attrs.is_dir(),
            regular: entry.attrs.is_file(),
            size: entry.attrs.size,
            mode: entry.attrs.permissions,
            modified: entry.attrs.mtime.map(u64::from),
        });
    }
    Ok(out)
}

fn openssh_remove_recursive(
    client: &mut crate::openssh_sftp::OpenSshSftpClient,
    path: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    for entry in client.readdir(path)? {
        if entry.filename == "." || entry.filename == ".." {
            continue;
        }
        let child = openssh_join_remote(path, &entry.filename);
        if entry.attrs.is_dir() {
            openssh_remove_recursive(client, &child, stop, cancel)?;
        } else {
            client.remove(&child)?;
        }
    }
    client.rmdir(path)
}

fn openssh_remove_transport_recursive<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    path: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    for entry in transport.readdir(path)? {
        if entry.filename == "." || entry.filename == ".." {
            continue;
        }
        let child = openssh_join_remote(path, &entry.filename);
        if entry.attrs.is_dir() {
            openssh_remove_transport_recursive(transport, &child, stop, cancel)?;
        } else {
            transport.remove(&child)?;
        }
    }
    transport.rmdir(path)
}

struct OpenSshTransferCtx<'a> {
    remote_host: &'a str,
    batch_id: u64,
    is_prod: bool,
    verify_checksum: bool,
    exclusive_create: bool,
    conflict_tx: &'a mpsc::Sender<WorkerConflictRequest>,
    next_conflict_id: &'a Arc<AtomicU64>,
    send: &'a sftp::EventSender,
    job_id: u64,
    stop: &'a AtomicBool,
    cancel: &'a AtomicBool,
    owner_tab: Option<u64>,
    endpoint: Option<Endpoint>,
}

fn openssh_upload_file<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    local: &Path,
    remote: &str,
    options: Options,
    ctx: &OpenSshTransferCtx<'_>,
) -> Result<u64> {
    if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let src_meta = std::fs::symlink_metadata(local)?;
    if sftp::local_link(&src_meta) || !src_meta.is_file() {
        bail!(crate::file_ops::LocalizedFileError("msg.079effccdec82473"));
    }
    let src_size = src_meta.len();
    let src_mtime = system_time_secs(src_meta.modified().ok());
    let src_atime = system_time_secs(src_meta.accessed().ok());
    let stamp = crate::transfer_stage::local_stamp(&src_meta);

    if ctx.exclusive_create {
        if transport.lstat(remote).is_ok() {
            bail!(crate::file_ops::LocalizedFileError("msg.aa988d7084f824e1"));
        }
        let mut file = std::fs::File::open(local)?;
        let combined_cancel = AtomicBool::new(
            ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed),
        );
        let written = match transport.write_file_from_reader_with_progress(
            remote,
            &mut file,
            true,
            &combined_cancel,
            |done| {
                if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
                    combined_cancel.store(true, Ordering::Relaxed);
                }
                let _ = ctx.send.send(Event::Progress {
                    id: ctx.job_id,
                    done,
                    total: src_size,
                });
            },
        ) {
            Ok(bytes) => bytes,
            Err(error) => {
                if transport.lstat(remote).is_ok() {
                    bail!(crate::file_ops::LocalizedFileError("msg.aa988d7084f824e1"));
                }
                return Err(error);
            }
        };
        let mut attrs = crate::openssh_sftp::FileAttrs::default();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            attrs.permissions = Some(src_meta.permissions().mode() & 0o777);
        }
        #[cfg(not(unix))]
        {
            attrs.permissions = Some(0o644);
        }
        if options.preserve_time {
            if let Some(mtime) = src_mtime {
                let mtime32 = u32::try_from(mtime).unwrap_or(u32::MAX);
                let atime32 = src_atime
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(mtime32);
                attrs.atime = Some(atime32);
                attrs.mtime = Some(mtime32);
            }
        }
        let _ = transport.setstat(remote, &attrs);
        if ctx.verify_checksum {
            transport.verify_upload_sha256(local, remote)?;
        }
        return Ok(written);
    }

    let mut target_remote = remote.to_owned();
    let mut effective_overwrite = options.overwrite;
    if let Ok(existing) = transport.lstat(remote) {
        if existing.is_symlink() || existing.is_dir() {
            bail!(crate::file_ops::LocalizedFileError("msg.dc2b104550f0ff2a"));
        }
        if !effective_overwrite {
            let prompt = crate::transfer_stage::ConflictPrompt {
                id: ctx.next_conflict_id.fetch_add(1, Ordering::Relaxed),
                batch_id: ctx.batch_id,
                source: crate::transfer_stage::ConflictSideMeta {
                    host: "local".to_owned(),
                    path: local.to_string_lossy().into_owned(),
                    size: Some(src_size),
                    mtime: src_mtime,
                },
                target: crate::transfer_stage::ConflictSideMeta {
                    host: ctx.remote_host.to_owned(),
                    path: remote.to_owned(),
                    size: existing.size,
                    mtime: existing.mtime.map(u64::from),
                },
                is_prod: ctx.is_prod,
            };
            let decision = request_worker_conflict_decision_scoped(
                ctx.conflict_tx,
                prompt.clone(),
                ctx.owner_tab,
                ctx.endpoint.clone(),
                ctx.stop,
                ctx.cancel,
            )?;
            match prompt.evaluate(decision, |candidate| transport.lstat(candidate).is_ok())? {
                crate::transfer_stage::ConflictResolution::Skip => {
                    let _ = ctx.send.send(Event::ConflictSkipped { id: ctx.job_id });
                    return Ok(0);
                }
                crate::transfer_stage::ConflictResolution::Overwrite => {
                    effective_overwrite = true;
                }
                crate::transfer_stage::ConflictResolution::RenameTo(new_path) => {
                    target_remote = new_path;
                    effective_overwrite = false;
                }
            }
        }
    }

    let checkpoint = crate::transfer_stage::Checkpoint::new(stamp)?;
    let part = checkpoint.remote_path(&target_remote);
    let mut file = std::fs::File::open(local)?;
    let combined_cancel = AtomicBool::new(
        ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed),
    );
    let written = match transport.write_file_from_reader_with_progress(
        &part,
        &mut file,
        true,
        &combined_cancel,
        |done| {
            if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
                combined_cancel.store(true, Ordering::Relaxed);
            }
            let _ = ctx.send.send(Event::Progress {
                id: ctx.job_id,
                done,
                total: src_size,
            });
        },
    ) {
        Ok(bytes) => bytes,
        Err(error) => {
            let _ = transport.remove(&part);
            return Err(error);
        }
    };
    if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
        let _ = transport.remove(&part);
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let mut attrs = crate::openssh_sftp::FileAttrs::default();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        attrs.permissions = Some(src_meta.permissions().mode() & 0o777);
    }
    #[cfg(not(unix))]
    {
        attrs.permissions = Some(0o644);
    }
    if options.preserve_time {
        if let Some(mtime) = src_mtime {
            let mtime32 = u32::try_from(mtime).unwrap_or(u32::MAX);
            let atime32 = src_atime
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(mtime32);
            attrs.atime = Some(atime32);
            attrs.mtime = Some(mtime32);
        }
    }
    let _ = transport.setstat(&part, &attrs);
    let publish_res = if effective_overwrite {
        match transport.posix_rename(&part, &target_remote) {
            Ok(()) => Ok(()),
            Err(_) if !transport.supports_posix_rename() && transport.lstat(&target_remote).is_ok() => {
                transport
                    .remove(&target_remote)
                    .and_then(|()| transport.rename(&part, &target_remote))
            }
            Err(error) => Err(error),
        }
    } else if transport.lstat(&target_remote).is_ok() {
        Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
            "msg.0bf181e39a14daff"
        )))
    } else {
        transport.rename(&part, &target_remote)
    };
    if let Err(error) = publish_res {
        let _ = transport.remove(&part);
        return Err(error);
    }
    if ctx.verify_checksum {
        transport.verify_upload_sha256(local, &target_remote)?;
    }
    Ok(written)
}

fn openssh_upload_recursive<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    local: &Path,
    remote: &str,
    options: Options,
    ctx: &OpenSshTransferCtx<'_>,
) -> Result<u64> {
    if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let _ = transport.mkdir(remote, 0o755);
    let mut total = 0u64;
    for entry in std::fs::read_dir(local)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_local = entry.path();
        let child_remote = openssh_join_remote(remote, &name);
        if entry.file_type()?.is_dir() {
            total += openssh_upload_recursive(transport, &child_local, &child_remote, options, ctx)?;
        } else {
            total += openssh_upload_file(transport, &child_local, &child_remote, options, ctx)?;
        }
    }
    Ok(total)
}

fn openssh_download_file<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    remote: &str,
    local: &Path,
    options: Options,
    ctx: &OpenSshTransferCtx<'_>,
) -> Result<u64> {
    if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    if let Some(parent) = local.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut target_local = crate::transfer_stage::local_destination(local)?;
    let remote_attrs = match transport.lstat(remote) {
        Ok(attrs) if attrs.is_symlink() => transport.stat(remote)?,
        Ok(attrs) => attrs,
        Err(error) => return Err(error),
    };
    if remote_attrs.is_dir() {
        bail!(crate::file_ops::LocalizedFileError("msg.83955971c9cad5f9"));
    }
    let remote_size = remote_attrs.size.unwrap_or(0);
    let remote_mtime = remote_attrs.mtime.map(u64::from);
    let remote_atime = remote_attrs.atime.map(u64::from);
    let stamp = crate::transfer_stage::Stamp {
        size: remote_size,
        modified_ns: remote_mtime.map(|secs| u128::from(secs) * 1_000_000_000),
    };

    let mut effective_overwrite = options.overwrite;
    if let Ok(existing_meta) = std::fs::symlink_metadata(&target_local) {
        if !existing_meta.is_file() || sftp::local_link(&existing_meta) {
            bail!(crate::file_ops::LocalizedFileError("msg.dc2b104550f0ff2a"));
        }
        if !effective_overwrite {
            let prompt = crate::transfer_stage::ConflictPrompt {
                id: ctx.next_conflict_id.fetch_add(1, Ordering::Relaxed),
                batch_id: ctx.batch_id,
                source: crate::transfer_stage::ConflictSideMeta {
                    host: ctx.remote_host.to_owned(),
                    path: remote.to_owned(),
                    size: remote_attrs.size,
                    mtime: remote_mtime,
                },
                target: crate::transfer_stage::ConflictSideMeta {
                    host: "local".to_owned(),
                    path: target_local.to_string_lossy().into_owned(),
                    size: Some(existing_meta.len()),
                    mtime: system_time_secs(existing_meta.modified().ok()),
                },
                is_prod: false,
            };
            let decision = request_worker_conflict_decision_scoped(
                ctx.conflict_tx,
                prompt.clone(),
                ctx.owner_tab,
                ctx.endpoint.clone(),
                ctx.stop,
                ctx.cancel,
            )?;
            match prompt.evaluate(decision, |candidate| Path::new(candidate).exists())? {
                crate::transfer_stage::ConflictResolution::Skip => {
                    let _ = ctx.send.send(Event::ConflictSkipped { id: ctx.job_id });
                    return Ok(0);
                }
                crate::transfer_stage::ConflictResolution::Overwrite => {
                    effective_overwrite = true;
                }
                crate::transfer_stage::ConflictResolution::RenameTo(new_path) => {
                    target_local = PathBuf::from(new_path);
                    effective_overwrite = false;
                }
            }
        }
    }

    let slot = crate::transfer_stage::Slot::open(
        "openssh-download",
        ctx.remote_host,
        remote,
        &target_local,
    )?;
    let (part, mut out_file, start_offset) =
        crate::transfer_stage::prepare_download(&slot, &target_local, stamp, options.resume)?;
    let combined_cancel = AtomicBool::new(
        ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed),
    );
    let downloaded = match transport.read_file_from_offset_to_writer_with_progress(
        remote,
        start_offset,
        &mut out_file,
        &combined_cancel,
        |done| {
            if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
                combined_cancel.store(true, Ordering::Relaxed);
            }
            let _ = ctx.send.send(Event::Progress {
                id: ctx.job_id,
                done,
                total: remote_size.max(done),
            });
        },
    ) {
        Ok(bytes) => bytes,
        Err(error) => {
            drop(out_file);
            if !options.resume {
                let _ = crate::transfer_stage::remove_local(&part);
                let _ = slot.clear();
            }
            return Err(error);
        }
    };
    if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
        drop(out_file);
        if !options.resume {
            let _ = crate::transfer_stage::remove_local(&part);
            let _ = slot.clear();
        }
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    if options.preserve_time {
        let mtime = remote_mtime
            .map(|t| filetime::FileTime::from_unix_time(t.min(i64::MAX as u64) as i64, 0));
        let atime = remote_atime
            .map(|t| filetime::FileTime::from_unix_time(t.min(i64::MAX as u64) as i64, 0));
        if let Err(error) = filetime::set_file_handle_times(&out_file, atime, mtime) {
            drop(out_file);
            if !options.resume {
                let _ = crate::transfer_stage::remove_local(&part);
                let _ = slot.clear();
            }
            return Err(error.into());
        }
    }
    if let Err(error) = out_file.sync_all() {
        drop(out_file);
        if !options.resume {
            let _ = crate::transfer_stage::remove_local(&part);
            let _ = slot.clear();
        }
        return Err(error.into());
    }
    drop(out_file);
    if ctx.verify_checksum {
        if let Err(error) = transport.verify_download_sha256(remote, &part) {
            let _ = crate::transfer_stage::remove_local(&part);
            let _ = slot.clear();
            return Err(error);
        }
    }
    if let Err(error) =
        crate::transfer_stage::publish_local(&part, &target_local, effective_overwrite)
    {
        if !options.resume {
            let _ = crate::transfer_stage::remove_local(&part);
            let _ = slot.clear();
        }
        return Err(error);
    }
    let _ = slot.clear();
    Ok(downloaded)
}

fn openssh_local_child(parent: &Path, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        bail!(crate::file_ops::LocalizedFileError("msg.dc2b104550f0ff2a"));
    }
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(parent.join(name)),
        _ => bail!(crate::file_ops::LocalizedFileError("msg.dc2b104550f0ff2a")),
    }
}

fn openssh_download_recursive<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    remote: &str,
    local: &Path,
    options: Options,
    ctx: &OpenSshTransferCtx<'_>,
) -> Result<u64> {
    openssh_download_recursive_inner(transport, remote, local, options, ctx, 0)
}

fn openssh_download_recursive_inner<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    remote: &str,
    local: &Path,
    options: Options,
    ctx: &OpenSshTransferCtx<'_>,
    depth: usize,
) -> Result<u64> {
    if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    if depth >= 128 {
        bail!(crate::i18n::text("msg.49988e9f7b545d2b"));
    }
    std::fs::create_dir_all(local)?;
    let mut total = 0u64;
    for entry in transport.readdir(remote)? {
        if entry.filename == "." || entry.filename == ".." {
            continue;
        }
        let child_remote = openssh_join_remote(remote, &entry.filename);
        let child_local = openssh_local_child(local, &entry.filename)?;
        if entry.attrs.is_dir() {
            total += openssh_download_recursive_inner(
                transport,
                &child_remote,
                &child_local,
                options,
                ctx,
                depth + 1,
            )?;
        } else {
            total += openssh_download_file(transport, &child_remote, &child_local, options, ctx)?;
        }
    }
    Ok(total)
}

fn openssh_search_recursive(
    client: &mut crate::openssh_sftp::OpenSshSftpClient,
    dir: &str,
    needle: &str,
    out: &mut Vec<sftp::Entry>,
    warnings: &mut Vec<String>,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) {
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) || out.len() >= 2000 {
        return;
    }
    match openssh_list_entries(client, dir) {
        Ok(entries) => {
            for entry in entries {
                if entry.name.to_lowercase().contains(needle) {
                    out.push(entry.clone());
                    if out.len() >= 2000 {
                        return;
                    }
                }
                if entry.directory {
                    openssh_search_recursive(
                        client,
                        &entry.path,
                        needle,
                        out,
                        warnings,
                        stop,
                        cancel,
                    );
                }
            }
        }
        Err(error) => warnings.push(format!("{dir}: {error:#}")),
    }
}

fn openssh_remove_verified<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    path: &str,
    staged: &Path,
    directory: bool,
    ctx: &OpenSshTransferCtx<'_>,
) -> Result<()> {
    if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
        bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
    }
    let _ = std::fs::symlink_metadata(staged)?;
    let temp = tempfile::tempdir()?;
    let checked = temp.path().join("verified-source");
    let token = crate::transfer_stage::Checkpoint::new(crate::transfer_stage::Stamp {
        size: 0,
        modified_ns: None,
    })?;
    let captured = format!("{}.move", token.remote_path(path));
    transport.rename(path, &captured)?;
    let verify_opts = Options {
        preserve_time: false,
        resume: false,
        overwrite: false,
    };
    let result = (|| -> Result<()> {
        if directory {
            let _ = openssh_download_recursive(transport, &captured, &checked, verify_opts, ctx)?;
        } else {
            let _ = openssh_download_file(transport, &captured, &checked, verify_opts, ctx)?;
        }
        crate::file_ops::verify_same_tree(&checked, staged, ctx.cancel)?;
        if ctx.stop.load(Ordering::Relaxed) || ctx.cancel.load(Ordering::Relaxed) {
            bail!(crate::file_ops::LocalizedFileError("msg.efdfb28539c04e04"));
        }
        if transport.lstat(path).is_ok() {
            bail!(crate::file_ops::LocalizedFileError("msg.70777488b7259898"));
        }
        if directory {
            openssh_remove_transport_recursive(transport, &captured, ctx.stop, ctx.cancel)?;
        } else {
            transport.remove(&captured)?;
        }
        Ok(())
    })();
    if result.is_err() {
        if transport.rename(&captured, path).is_err() {
            return result.with_context(|| {
                crate::tr_format!("msg.0e772a52bcd66da9", path = captured)
            });
        }
    }
    result
}

enum OpenSshEditorOutcome<T> {
    Ok(T),
    PermissionDenied,
    Err(anyhow::Error),
}

fn is_openssh_perm_denied(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<crate::openssh_sftp::SftpStatusError>()
        .is_some_and(|s| s.code == crate::openssh_sftp::SSH_FX_PERMISSION_DENIED)
}

fn is_openssh_perm_or_failure(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<crate::openssh_sftp::SftpStatusError>()
        .is_some_and(|s| matches!(s.code, crate::openssh_sftp::SSH_FX_PERMISSION_DENIED | 4))
}

fn openssh_sftp_read_text_transport<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    path: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> OpenSshEditorOutcome<String> {
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        return OpenSshEditorOutcome::Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
            "msg.efdfb28539c04e04"
        )));
    }
    let target_attrs = match transport.lstat(path) {
        Ok(attrs) if attrs.is_symlink() => match transport.realpath(path) {
            Ok(canonical) => match transport.stat(&canonical) {
                Ok(resolved) => resolved,
                Err(e) if is_openssh_perm_denied(&e) => return OpenSshEditorOutcome::PermissionDenied,
                Err(e) => return OpenSshEditorOutcome::Err(e),
            },
            Err(e) if is_openssh_perm_denied(&e) => return OpenSshEditorOutcome::PermissionDenied,
            Err(e) => return OpenSshEditorOutcome::Err(e),
        },
        Ok(attrs) => attrs,
        Err(e) if is_openssh_perm_denied(&e) => return OpenSshEditorOutcome::PermissionDenied,
        Err(e) => return OpenSshEditorOutcome::Err(e),
    };
    if target_attrs.is_dir()
        || target_attrs.is_symlink()
        || (target_attrs.permissions.is_some() && !target_attrs.is_file())
    {
        return OpenSshEditorOutcome::Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
            "msg.582f2f916f8ef4f9"
        )));
    }
    let combined_cancel =
        AtomicBool::new(stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed));
    let bytes = match transport.read_file_capped(path, 4 * 1024 * 1024, &combined_cancel) {
        Ok(bytes) => bytes,
        Err(e) if is_openssh_perm_denied(&e) => return OpenSshEditorOutcome::PermissionDenied,
        Err(e) => return OpenSshEditorOutcome::Err(e),
    };
    match sftp::validate_editor_bytes(bytes) {
        Ok(text) => OpenSshEditorOutcome::Ok(text),
        Err(e) => OpenSshEditorOutcome::Err(e),
    }
}

fn openssh_sftp_write_text_transport<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    path: &str,
    text: &str,
    original: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> OpenSshEditorOutcome<()> {
    if text.len() > 4 * 1024 * 1024 {
        return OpenSshEditorOutcome::Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
            "msg.116cbc28dfd2b361"
        )));
    }
    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
        return OpenSshEditorOutcome::Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
            "msg.efdfb28539c04e04"
        )));
    }
    let mut target_path = path.to_owned();
    let existing_mode = match transport.lstat(path) {
        Ok(attrs) if attrs.is_symlink() => {
            let canonical = match transport.realpath(path) {
                Ok(c) => c,
                Err(e) if is_openssh_perm_or_failure(&e) => {
                    return OpenSshEditorOutcome::PermissionDenied;
                }
                Err(e) => return OpenSshEditorOutcome::Err(e),
            };
            let resolved = match transport.stat(&canonical) {
                Ok(r) => r,
                Err(e) if is_openssh_perm_or_failure(&e) => {
                    return OpenSshEditorOutcome::PermissionDenied;
                }
                Err(e) => return OpenSshEditorOutcome::Err(e),
            };
            if resolved.is_dir()
                || resolved.is_symlink()
                || (resolved.permissions.is_some() && !resolved.is_file())
            {
                return OpenSshEditorOutcome::Err(anyhow::anyhow!(
                    crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9")
                ));
            }
            target_path = canonical;
            resolved.permissions.map(|m| m & 0o7777)
        }
        Ok(attrs) => {
            if attrs.is_dir() || (attrs.permissions.is_some() && !attrs.is_file()) {
                return OpenSshEditorOutcome::Err(anyhow::anyhow!(
                    crate::file_ops::LocalizedFileError("msg.582f2f916f8ef4f9")
                ));
            }
            attrs.permissions.map(|m| m & 0o7777)
        }
        Err(e) if is_openssh_perm_or_failure(&e) => return OpenSshEditorOutcome::PermissionDenied,
        Err(e) => return OpenSshEditorOutcome::Err(e),
    };

    let combined_cancel =
        AtomicBool::new(stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed));
    let current_bytes =
        match transport.read_file_capped(&target_path, 4 * 1024 * 1024, &combined_cancel) {
            Ok(bytes) => bytes,
            Err(e) if is_openssh_perm_or_failure(&e) => {
                return OpenSshEditorOutcome::PermissionDenied;
            }
            Err(e) => return OpenSshEditorOutcome::Err(e),
        };
    let current_text = match sftp::validate_editor_bytes(current_bytes) {
        Ok(t) => t,
        Err(e) => return OpenSshEditorOutcome::Err(e),
    };
    if current_text != original {
        return OpenSshEditorOutcome::Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
            "msg.402a437ce6a1ef86"
        )));
    }

    let part = match sftp::short_sibling_path(&target_path, ".quasar-edit-") {
        Ok(part) => part,
        Err(e) => return OpenSshEditorOutcome::Err(e),
    };

    if let Err(err) = transport.write_file_exclusive(&part, text.as_bytes()) {
        if is_openssh_perm_or_failure(&err) {
            return OpenSshEditorOutcome::PermissionDenied;
        }
        return OpenSshEditorOutcome::Err(err);
    }
    if let Some(mode) = existing_mode {
        if let Err(err) = transport.setstat(
            &part,
            &crate::openssh_sftp::FileAttrs {
                permissions: Some(mode),
                ..Default::default()
            },
        ) {
            if !is_openssh_perm_or_failure(&err) {
                let _ = transport.remove(&part);
                return OpenSshEditorOutcome::Err(err);
            }
        }
    }
    match transport.read_file_capped(&target_path, 4 * 1024 * 1024, &combined_cancel) {
        Ok(recheck_bytes) => match sftp::validate_editor_bytes(recheck_bytes) {
            Ok(recheck_text) if recheck_text != original => {
                let _ = transport.remove(&part);
                return OpenSshEditorOutcome::Err(anyhow::anyhow!(
                    crate::file_ops::LocalizedFileError("msg.402a437ce6a1ef86")
                ));
            }
            Ok(_) => {}
            Err(e) => {
                let _ = transport.remove(&part);
                return OpenSshEditorOutcome::Err(e);
            }
        },
        Err(e) => {
            let _ = transport.remove(&part);
            if is_openssh_perm_or_failure(&e) {
                return OpenSshEditorOutcome::PermissionDenied;
            }
            return OpenSshEditorOutcome::Err(e);
        }
    }

    let publish_res = match transport.posix_rename(&part, &target_path) {
        Ok(()) => Ok(()),
        Err(_) if !transport.supports_posix_rename() => {
            match sftp::short_sibling_path(&target_path, ".quasar-bak-") {
                Ok(backup) => match transport.rename(&target_path, &backup) {
                    Ok(()) => match transport.rename(&part, &target_path) {
                        Ok(()) => {
                            let _ = transport.remove(&backup);
                            Ok(())
                        }
                        Err(rename_err) => {
                            let _ = transport.rename(&backup, &target_path);
                            Err(rename_err)
                        }
                    },
                    Err(backup_err) => Err(backup_err),
                },
                Err(backup_err) => Err(backup_err),
            }
        }
        Err(e) => Err(e),
    };
    match publish_res {
        Ok(()) => OpenSshEditorOutcome::Ok(()),
        Err(e) => {
            let _ = transport.remove(&part);
            if is_openssh_perm_or_failure(&e) {
                return OpenSshEditorOutcome::PermissionDenied;
            }
            OpenSshEditorOutcome::Err(e)
        }
    }
}

fn openssh_read_text_privileged(
    profile: &Session,
    ssh_password: Option<&str>,
    ssh_passphrase: Option<&str>,
    session_sudo_rejected: &mut bool,
    path: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<String> {
    let inner = sftp::shell_quote(&sftp::privileged_read_inner(path));
    let budget = 4 * 1024 * 1024 + 65536;
    let sudo_n = format!(
        "/bin/sh -c {}",
        sftp::shell_quote(&format!("exec sudo -n /bin/sh -c {inner}"))
    );
    if let Ok((status, stdout, _)) = crate::openssh_sftp::run_openssh_remote_command(
        profile,
        ssh_password,
        ssh_passphrase,
        &sudo_n,
        None,
        budget,
        None,
        stop,
        cancel,
    ) {
        if status == 0 {
            return sftp::validate_editor_bytes(stdout);
        }
        if status == 75 {
            bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
        }
    }
    if let Some(pw) = ssh_password.filter(|s| !s.is_empty()) {
        if !*session_sudo_rejected && !pw.contains(['\n', '\r', '\0']) {
            let sudo_s = format!(
                "/bin/sh -c {}",
                sftp::shell_quote(&format!("exec sudo -k -S -p '' /bin/sh -c {inner}"))
            );
            let mut stdin_buf = Zeroizing::new(pw.as_bytes().to_vec());
            stdin_buf.push(b'\n');
            if let Ok((status, stdout, _)) = crate::openssh_sftp::run_openssh_remote_command(
                profile,
                ssh_password,
                ssh_passphrase,
                &sudo_s,
                Some(&stdin_buf),
                budget,
                Some(pw),
                stop,
                cancel,
            ) {
                if status == 0 {
                    return sftp::validate_editor_bytes(stdout);
                }
                if status == 75 {
                    bail!(crate::file_ops::LocalizedFileError("msg.4d67a7eba3ad539d"));
                }
                if status != 74 {
                    *session_sudo_rejected = true;
                }
            }
        }
    }
    bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"))
}

fn openssh_write_text_privileged(
    profile: &Session,
    ssh_password: Option<&str>,
    ssh_passphrase: Option<&str>,
    session_sudo_rejected: &mut bool,
    path: &str,
    text: &str,
    original: &str,
    sudo_creds: Option<&(String, Zeroizing<String>)>,
    request_id: u64,
    send: &sftp::EventSender,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<()> {
    if text.len() > 4 * 1024 * 1024 {
        bail!(crate::file_ops::LocalizedFileError("msg.116cbc28dfd2b361"));
    }
    if let Some((account, value)) = sudo_creds {
        if !sftp::valid_save_account(account) || value.contains(['\n', '\r', '\0']) {
            bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
        }
    }
    let build_payload = |sudo_pw: Option<&str>| -> Result<Zeroizing<Vec<u8>>> {
        let mut payload = Zeroizing::new(Vec::new());
        if let Some(pw) = sudo_pw {
            payload.extend_from_slice(pw.as_bytes());
            payload.push(b'\n');
        }
        sftp::write_alternate_payload([text, original], stop, cancel, |line| {
            payload.extend_from_slice(line);
            Ok(())
        })?;
        Ok(payload)
    };
    let run_strategy = |strategy: sftp::ElevationStrategy,
                        account: &str,
                        sudo_pw: Option<&str>|
     -> Result<(i32, String)> {
        let cmd = sftp::privileged_write_command(path, strategy, account);
        let payload = build_payload(sudo_pw)?;
        let (status, _stdout, stderr) = crate::openssh_sftp::run_openssh_remote_command(
            profile,
            ssh_password,
            ssh_passphrase,
            &cmd,
            Some(&payload),
            65536,
            sudo_pw,
            stop,
            cancel,
        )?;
        Ok((status, sftp::sanitize_stderr(&stderr, sudo_pw)))
    };

    let mut last_diag = String::new();
    if let Some((account, pw)) = sudo_creds {
        let (status, diag) =
            run_strategy(sftp::ElevationStrategy::SudoStdin, account, Some(pw.as_str()))?;
        match status {
            0 => {
                let _ = send.send(Event::TextSaved(path.to_owned()));
                return Ok(());
            }
            73 => bail!(crate::i18n::text("msg.402a437ce6a1ef86")),
            74 => {
                if diag.is_empty() {
                    bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                }
                bail!("{diag}");
            }
            _ => {
                last_diag = diag;
            }
        }
    } else {
        let (status, diag) = run_strategy(sftp::ElevationStrategy::SudoNoPass, "root", None)?;
        match status {
            0 => {
                let _ = send.send(Event::TextSaved(path.to_owned()));
                return Ok(());
            }
            73 => bail!(crate::i18n::text("msg.402a437ce6a1ef86")),
            74 => {
                if diag.is_empty() {
                    bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                }
                bail!("{diag}");
            }
            _ => {
                if !diag.is_empty() {
                    last_diag = diag;
                }
            }
        }
        if let Some(pw) = ssh_password.filter(|s| !s.is_empty()) {
            if !*session_sudo_rejected && !pw.contains(['\n', '\r', '\0']) {
                let (status, diag) = run_strategy(
                    sftp::ElevationStrategy::SudoSessionPassword,
                    "root",
                    Some(pw),
                )?;
                match status {
                    0 => {
                        let _ = send.send(Event::TextSaved(path.to_owned()));
                        return Ok(());
                    }
                    73 => bail!(crate::i18n::text("msg.402a437ce6a1ef86")),
                    74 => {
                        if diag.is_empty() {
                            bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
                        }
                        bail!("{diag}");
                    }
                    _ => {
                        *session_sudo_rejected = true;
                        if !diag.is_empty() {
                            last_diag = diag;
                        }
                    }
                }
            }
        }
    }

    let _ = send.send(Event::AdminRequired { id: request_id });
    if last_diag.is_empty() {
        bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
    }
    bail!(
        "{}: {last_diag}",
        crate::file_ops::LocalizedFileError("msg.e226a01936611c5e")
    );
}

fn collect_local_dir_for_tar(
    root: &Path,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Option<Vec<(String, PathBuf, u64, u32, u64, bool)>> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    let mut total_bytes = 0u64;
    while let Some((dir, prefix)) = stack.pop() {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
            return None;
        }
        let entries = std::fs::read_dir(&dir).ok()?;
        for entry in entries {
            let entry = entry.ok()?;
            let meta = std::fs::symlink_metadata(entry.path()).ok()?;
            if sftp::local_link(&meta) {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            if meta.is_dir() {
                out.push((rel.clone(), entry.path(), 0, 0o755, mtime, true));
                stack.push((entry.path(), rel));
            } else if meta.is_file() {
                let len = meta.len();
                if len >= crate::sftp_tar_stream::TAR_MAX_SINGLE_FILE_BYTES {
                    return None;
                }
                total_bytes = total_bytes.saturating_add(len);
                if total_bytes > 128 * 1024 * 1024 || out.len() > 20_000 {
                    return None;
                }
                #[cfg(unix)]
                let mode = {
                    use std::os::unix::fs::PermissionsExt;
                    meta.permissions().mode() & 0o7777
                };
                #[cfg(not(unix))]
                let mode = 0o644u32;
                out.push((rel, entry.path(), len, mode, mtime, false));
            } else {
                return None;
            }
        }
    }
    Some(out)
}

fn collect_remote_dir_for_tar<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    root: &str,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Option<Vec<(String, u64)>> {
    let mut files = Vec::new();
    let mut stack = vec![(root.to_owned(), String::new())];
    let mut total_bytes = 0u64;
    while let Some((dir, prefix)) = stack.pop() {
        if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
            return None;
        }
        let entries = transport.readdir(&dir).ok()?;
        for entry in entries {
            if entry.filename == "." || entry.filename == ".." {
                continue;
            }
            if entry.attrs.is_symlink() {
                return None;
            }
            let rel = if prefix.is_empty() {
                entry.filename.clone()
            } else {
                format!("{prefix}/{}", entry.filename)
            };
            let child_remote = openssh_join_remote(&dir, &entry.filename);
            if entry.attrs.is_dir() {
                stack.push((child_remote, rel));
            } else {
                let size = entry.attrs.size.unwrap_or(0);
                if size >= crate::sftp_tar_stream::TAR_MAX_SINGLE_FILE_BYTES {
                    return None;
                }
                total_bytes = total_bytes.saturating_add(size);
                if total_bytes > 128 * 1024 * 1024 || files.len() > 20_000 {
                    return None;
                }
                files.push((rel, size));
            }
        }
    }
    Some(files)
}

fn probe_remote_tar_command(
    profile: &Session,
    ssh_password: Option<&str>,
    ssh_passphrase: Option<&str>,
    need_gzip: bool,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> bool {
    let cmd = if need_gzip {
        "command -v tar >/dev/null 2>&1 && command -v gzip >/dev/null 2>&1"
    } else {
        "command -v tar >/dev/null 2>&1"
    };
    crate::openssh_sftp::run_openssh_remote_command(
        profile,
        ssh_password,
        ssh_passphrase,
        cmd,
        None,
        1024,
        None,
        stop,
        cancel,
    )
    .is_ok_and(|(status, _, _)| status == 0)
}

fn encode_local_entries_to_tar(
    entries: &[(String, PathBuf, u64, u32, u64, bool)],
    use_gzip: bool,
    cancel: &AtomicBool,
) -> Result<(Vec<u8>, u64)> {
    let mut watchdog = crate::sftp_tar_stream::TarStreamWatchdog::new();
    let mut payload_bytes = 0u64;
    if use_gzip {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut writer = crate::sftp_tar_stream::UstarWriter::new(encoder);
        for (rel, path, _size, mode, mtime, is_dir) in entries {
            watchdog.check(cancel)?;
            if *is_dir {
                writer.append_dir(rel, *mode, *mtime)?;
            } else {
                let bytes = std::fs::read(path)?;
                payload_bytes = payload_bytes.saturating_add(bytes.len() as u64);
                writer.append_file(rel, &bytes, *mode, *mtime)?;
            }
            watchdog.mark_progress();
        }
        let encoder = writer.finish()?;
        Ok((encoder.finish()?, payload_bytes))
    } else {
        let mut writer = crate::sftp_tar_stream::UstarWriter::new(Vec::new());
        for (rel, path, _size, mode, mtime, is_dir) in entries {
            watchdog.check(cancel)?;
            if *is_dir {
                writer.append_dir(rel, *mode, *mtime)?;
            } else {
                let bytes = std::fs::read(path)?;
                payload_bytes = payload_bytes.saturating_add(bytes.len() as u64);
                writer.append_file(rel, &bytes, *mode, *mtime)?;
            }
            watchdog.mark_progress();
        }
        Ok((writer.finish()?, payload_bytes))
    }
}

fn extract_tar_entries_to_local(
    tar_bytes: &[u8],
    use_gzip: bool,
    local_root: &Path,
    preserve_time: bool,
    cancel: &AtomicBool,
) -> Result<u64> {
    let mut watchdog = crate::sftp_tar_stream::TarStreamWatchdog::new();
    watchdog.check(cancel)?;
    let entries = crate::sftp_tar_stream::decode_tar_stream(
        tar_bytes,
        use_gzip,
        crate::sftp_tar_stream::TAR_MAX_SINGLE_FILE_BYTES as usize,
    )?;
    std::fs::create_dir_all(local_root)?;
    let mut total = 0u64;
    for entry in entries {
        watchdog.check(cancel)?;
        let mut dest = local_root.to_path_buf();
        for seg in entry.path.split('/') {
            dest = local_child(&dest, seg)?;
        }
        if entry.is_dir {
            std::fs::create_dir_all(&dest)?;
        } else {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&dest, &entry.data)?;
            if preserve_time && entry.mtime > 0 {
                let ft = filetime::FileTime::from_unix_time(
                    entry.mtime.min(i64::MAX as u64) as i64,
                    0,
                );
                let _ = filetime::set_file_mtime(&dest, ft);
            }
            total = total.saturating_add(entry.data.len() as u64);
        }
        watchdog.mark_progress();
    }
    Ok(total)
}

#[allow(clippy::too_many_arguments)]
fn openssh_upload_directory_smart<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    local: &Path,
    remote: &str,
    options: Options,
    ctx: &OpenSshTransferCtx<'_>,
    profile: &Session,
    ssh_password: Option<&str>,
    ssh_passphrase: Option<&str>,
    tar_caps: &crate::sftp_tar_stream::TarCapabilityCache,
) -> Result<u64> {
    let remote_non_empty = transport
        .readdir(remote)
        .is_ok_and(|list| list.iter().any(|e| e.filename != "." && e.filename != ".."));
    let allow_tar = !options.resume && (options.overwrite || (!remote_non_empty && !ctx.is_prod));
    if allow_tar {
        if let Some(local_entries) = collect_local_dir_for_tar(local, ctx.stop, ctx.cancel) {
            let file_summary: Vec<(String, u64)> = local_entries
                .iter()
                .filter(|(_, _, _, _, _, is_dir)| !*is_dir)
                .map(|(rel, _, size, _, _, _)| (rel.clone(), *size))
                .collect();
            let decision = decide_transfer_tar_stream(&file_summary, options.resume);
            if decision.use_tar && file_summary.len() >= 8 {
                let session_key = format!(
                    "{}@{}:{}:gz={}",
                    profile.user, profile.host, profile.port, decision.use_gzip
                );
                let cap = tar_caps.get_or_probe(&session_key, || {
                    probe_remote_tar_command(
                        profile,
                        ssh_password,
                        ssh_passphrase,
                        decision.use_gzip,
                        ctx.stop,
                        ctx.cancel,
                    )
                });
                if cap == crate::sftp_tar_stream::TarCapability::Available {
                    return crate::sftp_tar_stream::run_with_tar_fallback(
                        decision,
                        |use_gzip| {
                            let (archive, payload_bytes) =
                                encode_local_entries_to_tar(&local_entries, use_gzip, ctx.cancel)?;
                            let flag = if use_gzip { "-xzf" } else { "-xf" };
                            let quoted = sftp::shell_quote(remote);
                            let cmd = format!("mkdir -p {quoted} && tar {flag} - -C {quoted}");
                            let (status, _, stderr) =
                                crate::openssh_sftp::run_openssh_remote_command(
                                    profile,
                                    ssh_password,
                                    ssh_passphrase,
                                    &cmd,
                                    Some(&archive),
                                    65536,
                                    None,
                                    ctx.stop,
                                    ctx.cancel,
                                )?;
                            if status != 0 {
                                bail!("{stderr}");
                            }
                            Ok(payload_bytes)
                        },
                        || openssh_upload_recursive(transport, local, remote, options, ctx),
                    );
                }
            }
        }
    }
    openssh_upload_recursive(transport, local, remote, options, ctx)
}

#[allow(clippy::too_many_arguments)]
fn openssh_download_directory_smart<R: std::io::Read, W: std::io::Write>(
    transport: &mut crate::openssh_sftp::SftpTransport<R, W>,
    remote: &str,
    local: &Path,
    options: Options,
    ctx: &OpenSshTransferCtx<'_>,
    profile: &Session,
    ssh_password: Option<&str>,
    ssh_passphrase: Option<&str>,
    tar_caps: &crate::sftp_tar_stream::TarCapabilityCache,
) -> Result<u64> {
    let allow_tar = !options.resume && (options.overwrite || !local.exists());
    if allow_tar {
        if let Some(remote_files) =
            collect_remote_dir_for_tar(transport, remote, ctx.stop, ctx.cancel)
        {
            let decision = decide_transfer_tar_stream(&remote_files, options.resume);
            if decision.use_tar && remote_files.len() >= 8 {
                let session_key = format!(
                    "{}@{}:{}:gz={}",
                    profile.user, profile.host, profile.port, decision.use_gzip
                );
                let cap = tar_caps.get_or_probe(&session_key, || {
                    probe_remote_tar_command(
                        profile,
                        ssh_password,
                        ssh_passphrase,
                        decision.use_gzip,
                        ctx.stop,
                        ctx.cancel,
                    )
                });
                if cap == crate::sftp_tar_stream::TarCapability::Available {
                    return crate::sftp_tar_stream::run_with_tar_fallback(
                        decision,
                        |use_gzip| {
                            let flag = if use_gzip { "-czf" } else { "-cf" };
                            let quoted = sftp::shell_quote(remote);
                            let cmd = format!("tar {flag} - -C {quoted} .");
                            let (status, stdout, stderr) =
                                crate::openssh_sftp::run_openssh_remote_command(
                                    profile,
                                    ssh_password,
                                    ssh_passphrase,
                                    &cmd,
                                    None,
                                    128 * 1024 * 1024,
                                    None,
                                    ctx.stop,
                                    ctx.cancel,
                                )?;
                            if status != 0 {
                                bail!("{stderr}");
                            }
                            extract_tar_entries_to_local(
                                &stdout,
                                use_gzip,
                                local,
                                options.preserve_time,
                                ctx.cancel,
                            )
                        },
                        || openssh_download_recursive(transport, remote, local, options, ctx),
                    );
                }
            }
        }
    }
    openssh_download_recursive(transport, remote, local, options, ctx)
}

fn is_sftp_subsystem_missing(error: &anyhow::Error) -> bool {
    let lower = format!("{error:#}").to_ascii_lowercase();
    lower.contains("subsystem request failed")
        || lower.contains("sftp-server")
        || lower.contains("exit status 127")
        || lower.contains("command not found")
}

fn run_posix_shell_script(
    profile: &Session,
    ssh_password: Option<&str>,
    ssh_passphrase: Option<&str>,
    op_id: u64,
    body: &str,
    max_stdout: usize,
    stop: &AtomicBool,
    cancel: &AtomicBool,
) -> Result<String> {
    let (start_m, end_m, script) =
        crate::sftp_shell_adapter::build_framed_posix_script(op_id, body);
    let (status, stdout, stderr) = crate::openssh_sftp::run_openssh_remote_command(
        profile,
        ssh_password,
        ssh_passphrase,
        crate::sftp_shell_adapter::POSIX_SHELL_RUNNER,
        Some(script.as_bytes()),
        max_stdout,
        None,
        stop,
        cancel,
    )?;
    let stdout_str = String::from_utf8_lossy(&stdout);
    if let Some(framed) =
        crate::sftp_shell_adapter::extract_framed_output(&stdout_str, &start_m, &end_m)
    {
        if status == 0 {
            return Ok(framed.to_owned());
        }
    }
    if stderr.trim().is_empty() {
        bail!(crate::file_ops::LocalizedFileError("msg.e226a01936611c5e"));
    }
    bail!("{}", stderr.trim())
}

fn parse_posix_ls_entries(dir: &str, output: &str) -> Vec<sftp::Entry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() || trimmed.starts_with("total ") {
            continue;
        }
        let mut parts = trimmed.splitn(9, char::is_whitespace);
        let Some(perms) = parts.next() else { continue };
        if perms.len() < 10 {
            continue;
        }
        let Some(_) = parts.next().filter(|s| !s.is_empty()) else {
            continue;
        };
        let mut tokens = trimmed.split_whitespace();
        let Some(mode_str) = tokens.next() else { continue };
        let _links = tokens.next();
        let _owner = tokens.next();
        let _group = tokens.next();
        let size = tokens.next().and_then(|s| s.parse::<u64>().ok());
        let _m1 = tokens.next();
        let _m2 = tokens.next();
        let _m3 = tokens.next();
        let name = tokens.collect::<Vec<_>>().join(" ");
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let first = mode_str.as_bytes()[0];
        let directory = first == b'd';
        let regular = first == b'-';
        entries.push(sftp::Entry {
            path: openssh_join_remote(dir, &name),
            name,
            directory,
            regular,
            size,
            mode: None,
            modified: None,
        });
    }
    entries
}

fn run_posix_shell_sftp_loop(
    profile: &Session,
    ssh_password: Option<&str>,
    ssh_passphrase: Option<&str>,
    home: String,
    receive: mpsc::Receiver<Request>,
    send: sftp::EventSender,
    stop: Arc<AtomicBool>,
) {
    if send.send(Event::Connected { home }).is_err() {
        return;
    }
    let mut stat_cache = crate::sftp_shell_adapter::StatCache::default();
    let mut op_seq = 1u64;
    while !stop.load(Ordering::Relaxed) {
        let request = match receive.recv_timeout(Duration::from_millis(100)) {
            Ok(req) => req,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let id = request.id;
        let cancel = request.cancel.clone();
        let _ = send.send(Event::Started(id));
        op_seq = op_seq.wrapping_add(1);
        let res: Result<()> = match &request.operation {
            Operation::List(path) => {
                match crate::sftp_shell_adapter::sanitize_posix_arg_path(path) {
                    Ok(safe) => {
                        let enc = crate::sftp_shell_adapter::encode_octal_posix_script(&safe);
                        let body = format!("p=\"$({enc})\"\nls -la -- \"$p\"");
                        match run_posix_shell_script(
                            profile,
                            ssh_password,
                            ssh_passphrase,
                            op_seq,
                            &body,
                            8 * 1024 * 1024,
                            &stop,
                            &cancel,
                        ) {
                            Ok(output) => {
                                let entries = parse_posix_ls_entries(path, &output);
                                let now = std::time::Instant::now();
                                for e in &entries {
                                    stat_cache.insert_at(
                                        e.path.clone(),
                                        false,
                                        crate::sftp_shell_adapter::CachedStat {
                                            size: e.size.unwrap_or(0),
                                            modified: e.modified,
                                            mode: e.mode,
                                            directory: e.directory,
                                        },
                                        now,
                                    );
                                }
                                let _ = send.send(Event::Listed {
                                    id,
                                    path: path.clone(),
                                    entries,
                                });
                                Ok(())
                            }
                            Err(e) => Err(e),
                        }
                    }
                    Err(e) => Err(anyhow::anyhow!(e)),
                }
            }
            Operation::Mkdir(path) => {
                stat_cache.invalidate(path);
                crate::sftp_shell_adapter::sanitize_posix_arg_path(path)
                    .map_err(|e| anyhow::anyhow!(e))
                    .and_then(|safe| {
                        let enc = crate::sftp_shell_adapter::encode_octal_posix_script(&safe);
                        let body = format!("p=\"$({enc})\"\nmkdir -p -- \"$p\"");
                        run_posix_shell_script(
                            profile,
                            ssh_password,
                            ssh_passphrase,
                            op_seq,
                            &body,
                            4096,
                            &stop,
                            &cancel,
                        )
                        .map(|_| ())
                    })
            }
            Operation::CreateFile(path) => {
                stat_cache.invalidate(path);
                crate::sftp_shell_adapter::sanitize_posix_arg_path(path)
                    .map_err(|e| anyhow::anyhow!(e))
                    .and_then(|safe| {
                        let enc = crate::sftp_shell_adapter::encode_octal_posix_script(&safe);
                        let body = format!(
                            "p=\"$({enc})\"\nif [ -e \"$p\" ]; then exit 17; fi\n: > \"$p\""
                        );
                        run_posix_shell_script(
                            profile,
                            ssh_password,
                            ssh_passphrase,
                            op_seq,
                            &body,
                            4096,
                            &stop,
                            &cancel,
                        )
                        .map(|_| ())
                    })
            }
            Operation::Rename { from, to } => {
                stat_cache.invalidate(from);
                stat_cache.invalidate(to);
                let safe_from = crate::sftp_shell_adapter::sanitize_posix_arg_path(from)
                    .map_err(|e| anyhow::anyhow!(e));
                let safe_to = crate::sftp_shell_adapter::sanitize_posix_arg_path(to)
                    .map_err(|e| anyhow::anyhow!(e));
                safe_from.and_then(|sf| {
                    safe_to.and_then(|st| {
                        let ef = crate::sftp_shell_adapter::encode_octal_posix_script(&sf);
                        let et = crate::sftp_shell_adapter::encode_octal_posix_script(&st);
                        let body = format!("a=\"$({ef})\"\nb=\"$({et})\"\nmv -- \"$a\" \"$b\"");
                        run_posix_shell_script(
                            profile,
                            ssh_password,
                            ssh_passphrase,
                            op_seq,
                            &body,
                            4096,
                            &stop,
                            &cancel,
                        )
                        .map(|_| ())
                    })
                })
            }
            Operation::Remove {
                path,
                directory,
                recursive,
            } => {
                stat_cache.invalidate(path);
                crate::sftp_shell_adapter::sanitize_posix_arg_path(path)
                    .map_err(|e| anyhow::anyhow!(e))
                    .and_then(|safe| {
                        let enc = crate::sftp_shell_adapter::encode_octal_posix_script(&safe);
                        let cmd = if *directory && *recursive {
                            "rm -rf -- \"$p\""
                        } else if *directory {
                            "rmdir -- \"$p\""
                        } else {
                            "rm -f -- \"$p\""
                        };
                        let body = format!("p=\"$({enc})\"\n{cmd}");
                        run_posix_shell_script(
                            profile,
                            ssh_password,
                            ssh_passphrase,
                            op_seq,
                            &body,
                            4096,
                            &stop,
                            &cancel,
                        )
                        .map(|_| ())
                    })
            }
            Operation::ReadText(path) => {
                crate::sftp_shell_adapter::sanitize_posix_arg_path(path)
                    .map_err(|e| anyhow::anyhow!(e))
                    .and_then(|safe| {
                        let enc = crate::sftp_shell_adapter::encode_octal_posix_script(&safe);
                        let body = format!("p=\"$({enc})\"\ncat -- \"$p\"");
                        let text = run_posix_shell_script(
                            profile,
                            ssh_password,
                            ssh_passphrase,
                            op_seq,
                            &body,
                            4 * 1024 * 1024 + 4096,
                            &stop,
                            &cancel,
                        )?;
                        let _ = send.send(Event::Text {
                            path: path.clone(),
                            text,
                        });
                        Ok(())
                    })
            }
            _ => Err(anyhow::anyhow!(crate::i18n::text("msg.bca96f8e6dfc04a8"))),
        };
        match res {
            Ok(()) => {
                if let Some(done) = request.completion.as_ref() {
                    done.store(true, std::sync::atomic::Ordering::Release);
                }
                let _ = send.send(Event::Finished { id });
            }
            Err(error) => {
                if let Some(done) = request.completion.as_ref() {
                    done.store(false, std::sync::atomic::Ordering::Release);
                }
                let err = Arc::new(error);
                let _ = send.send(Event::FailureDetail {
                    id,
                    error: err.clone(),
                });
                let _ = send.send(Event::Failed {
                    id,
                    message: format!("{err:#}"),
                });
            }
        }
    }
    let _ = send.send(Event::Disconnected);
}

#[allow(clippy::too_many_arguments)]
fn start_openssh_sftp_connection(
    profile: Session,
    password: Zeroizing<String>,
    passphrase: Zeroizing<String>,
    conflict_tx: mpsc::Sender<WorkerConflictRequest>,
    next_conflict_id: Arc<AtomicU64>,
    is_prod: bool,
    verify_checksum: Arc<AtomicBool>,
    tar_capabilities: Arc<crate::sftp_tar_stream::TarCapabilityCache>,
    hardlink_caps: Arc<std::sync::Mutex<Vec<(Endpoint, bool)>>>,
    exclusive_upload_jobs: Arc<std::sync::Mutex<std::collections::HashSet<u64>>>,
    owner_tab: Option<u64>,
    endpoint: Option<Endpoint>,
) -> Connection {
    let conflict_ctx = sftp::SftpConflictContext::new(
        conflict_tx.clone(),
        Arc::clone(&next_conflict_id),
        profile.host.clone(),
        is_prod,
        owner_tab,
        endpoint.clone(),
    );
    let worker_conflict_ctx = conflict_ctx.clone();
    Connection::adapter_with_conflicts(Some(conflict_ctx), move |receive, send, stop| {
        let remote_host = profile.host.clone();
        let mut current_pw = password;
        let mut current_pp = passphrase;
        let mut prompted_password = false;
        let mut connected_client = None;
        for attempt in 0..3 {
            let pw = (!current_pw.is_empty()).then_some(current_pw.as_str());
            let pp = (!current_pp.is_empty()).then_some(current_pp.as_str());
            match crate::openssh_sftp::OpenSshSftpClient::connect_with_stop(
                &profile,
                pw,
                pp,
                Some(&stop),
            ) {
                Ok(client) => {
                    if prompted_password && !current_pw.is_empty() {
                        let _ = send.send(Event::PasswordAccepted {
                            profile: profile.clone(),
                            password: current_pw.clone(),
                        });
                    }
                    connected_client = Some(client);
                    break;
                }
                Err(error) => {
                    if attempt < 2 && !stop.load(Ordering::Relaxed) && sftp::is_auth_failure(&error)
                    {
                        let err_lower = format!("{error:#}").to_ascii_lowercase();
                        let source = if !profile.key.trim().is_empty()
                            && err_lower.contains("passphrase")
                        {
                            sftp::AuthSource::PrivateKey
                        } else {
                            sftp::AuthSource::Password
                        };
                        let had_secret = if source == sftp::AuthSource::PrivateKey {
                            !current_pp.is_empty()
                        } else {
                            !current_pw.is_empty()
                        };
                        if had_secret {
                            let _ = send.send(Event::AuthRejected {
                                profile: profile.clone(),
                            });
                        }
                        let instructions = if had_secret {
                            crate::i18n::text("msg.80fa428cb9f34ae4").into()
                        } else {
                            String::new()
                        };
                        let prompt_text = if source == sftp::AuthSource::PrivateKey {
                            crate::i18n::text("msg.8d10596ba7cc98fe").into()
                        } else {
                            crate::i18n::text("msg.ef0bd3590ecd08e1").into()
                        };
                        let (ans_tx, ans_rx) = mpsc::channel();
                        if send
                            .send(Event::Authentication {
                                source,
                                host: format!("{}:{}", profile.host, profile.port),
                                username: profile.user.clone(),
                                instructions,
                                prompts: vec![sftp::AuthPrompt {
                                    text: prompt_text,
                                    echo: false,
                                }],
                                answer: ans_tx,
                            })
                            .is_err()
                        {
                            return;
                        }
                        let auth_deadline =
                            std::time::Instant::now() + Duration::from_secs(180);
                        let mut got_response = None;
                        while !stop.load(Ordering::Relaxed)
                            && std::time::Instant::now() < auth_deadline
                        {
                            match ans_rx.recv_timeout(Duration::from_millis(100)) {
                                Ok(resp) => {
                                    got_response = Some(resp);
                                    break;
                                }
                                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        match got_response {
                            Some(Some(mut responses)) => {
                                let secret = responses.drain(..).next().unwrap_or_default();
                                if source == sftp::AuthSource::PrivateKey {
                                    current_pp = secret;
                                } else {
                                    current_pw = secret;
                                    prompted_password = true;
                                }
                                continue;
                            }
                            _ => {
                                let _ = send.send(Event::Disconnected);
                                return;
                            }
                        }
                    }
                    if !stop.load(Ordering::Relaxed)
                        && !sftp::is_auth_failure(&error)
                        && is_sftp_subsystem_missing(&error)
                    {
                        let pw = (!current_pw.is_empty()).then_some(current_pw.as_str());
                        let pp = (!current_pp.is_empty()).then_some(current_pp.as_str());
                        let probe_cancel = AtomicBool::new(false);
                        if let Ok(home_raw) = run_posix_shell_script(
                            &profile,
                            pw,
                            pp,
                            0,
                            "pwd",
                            4096,
                            &stop,
                            &probe_cancel,
                        ) {
                            let home = home_raw.trim().to_owned();
                            let home = if home.starts_with('/') {
                                home
                            } else {
                                "/".to_owned()
                            };
                            run_posix_shell_sftp_loop(
                                &profile,
                                pw,
                                pp,
                                home,
                                receive,
                                send,
                                stop,
                            );
                            return;
                        }
                    }
                    let err = Arc::new(error);
                    let _ = send.send(Event::ConnectionFailureDetail(err.clone()));
                    let _ = send.send(Event::ConnectionFailed(format!("{err:#}")));
                    let _ = send.send(Event::Disconnected);
                    return;
                }
            }
        }
        let Some(mut client) = connected_client else {
            let _ = send.send(Event::Disconnected);
            return;
        };
        if let Some(ep) = endpoint.as_ref() {
            if let Ok(mut caps) = hardlink_caps.lock() {
                let supported = client.supports_hardlink();
                if let Some((_, value)) = caps.iter_mut().find(|(key, _)| key == ep) {
                    *value = supported;
                } else {
                    caps.push((ep.clone(), supported));
                }
            }
        }
        let home = client.realpath(".").unwrap_or_else(|_| "/".to_owned());
        if send.send(Event::Connected { home }).is_err() {
            return;
        }
        let mut session_sudo_rejected = false;
        while !stop.load(Ordering::Relaxed) {
            let request = match receive.recv_timeout(Duration::from_millis(100)) {
                Ok(req) => req,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let id = request.id;
            let batch_id = worker_conflict_ctx.batch_id_for(id);
            let cancel = request.cancel.clone();
            let _ = send.send(Event::Started(id));
            let active_pw = (!current_pw.is_empty()).then_some(current_pw.as_str());
            let active_pp = (!current_pp.is_empty()).then_some(current_pp.as_str());
            let exclusive_create = matches!(request.operation, Operation::Upload { .. })
                && exclusive_upload_jobs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
            let mut res: Result<()> = Ok(());
            const MAX_RESPAWN_ATTEMPTS: u8 = 3;
            for attempt in 0..=MAX_RESPAWN_ATTEMPTS {
                if client.is_poisoned() {
                    if attempt > 1 {
                        let seconds = 1u8 << (attempt - 2).min(2);
                        let _ = send.send(Event::Retrying {
                            id,
                            attempt,
                            seconds,
                        });
                        let deadline = std::time::Instant::now()
                            + Duration::from_secs(u64::from(seconds));
                        while std::time::Instant::now() < deadline {
                            if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    } else if attempt == 1 {
                        let _ = send.send(Event::Retrying {
                            id,
                            attempt,
                            seconds: 0,
                        });
                    }
                    if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                        res = Err(anyhow::anyhow!(crate::file_ops::LocalizedFileError(
                            "msg.efdfb28539c04e04"
                        )));
                        break;
                    }
                    match crate::openssh_sftp::OpenSshSftpClient::connect_with_stop(
                        &profile,
                        active_pw,
                        active_pp,
                        Some(&stop),
                    ) {
                        Ok(fresh) => {
                            client = fresh;
                        }
                        Err(error) => {
                            let retryable = attempt < MAX_RESPAWN_ATTEMPTS
                                && !stop.load(Ordering::Relaxed)
                                && !cancel.load(Ordering::Relaxed)
                                && sftp::transient(&error);
                            res = Err(error);
                            if retryable {
                                continue;
                            }
                            break;
                        }
                    }
                }
                res = match &request.operation {
                Operation::List(path) => match openssh_list_entries(&mut client, path) {
                    Ok(entries) => {
                        let _ = send.send(Event::Listed {
                            id,
                            path: path.clone(),
                            entries,
                        });
                        Ok(())
                    }
                    Err(e) => Err(e),
                },
                Operation::SearchNames { root, query } => {
                    let needle = query.to_lowercase();
                    let mut entries = Vec::new();
                    let mut warnings = Vec::new();
                    openssh_search_recursive(
                        &mut client,
                        root,
                        &needle,
                        &mut entries,
                        &mut warnings,
                        &stop,
                        &cancel,
                    );
                    let _ = send.send(Event::SearchResults {
                        id,
                        entries,
                        warnings,
                    });
                    Ok(())
                }
                Operation::ReadText(path) => {
                    let outcome = match client.transport_mut() {
                        Ok(transport) => {
                            openssh_sftp_read_text_transport(transport, path, &stop, &cancel)
                        }
                        Err(e) => OpenSshEditorOutcome::Err(e),
                    };
                    match outcome {
                        OpenSshEditorOutcome::Ok(text) => {
                            let _ = send.send(Event::Text {
                                path: path.clone(),
                                text,
                            });
                            Ok(())
                        }
                        OpenSshEditorOutcome::PermissionDenied => openssh_read_text_privileged(
                            &profile,
                            active_pw,
                            active_pp,
                            &mut session_sudo_rejected,
                            path,
                            &stop,
                            &cancel,
                        )
                        .map(|text| {
                            let _ = send.send(Event::Text {
                                path: path.clone(),
                                text,
                            });
                        }),
                        OpenSshEditorOutcome::Err(e) => Err(e),
                    }
                }
                Operation::CreateFile(path) => client.write_file_exclusive(path, &[]),
                Operation::WriteText {
                    path,
                    text,
                    original,
                    password: sudo_password,
                } => {
                    let outcome = if sudo_password.is_some() {
                        OpenSshEditorOutcome::PermissionDenied
                    } else {
                        match client.transport_mut() {
                            Ok(transport) => openssh_sftp_write_text_transport(
                                transport, path, text, original, &stop, &cancel,
                            ),
                            Err(e) => OpenSshEditorOutcome::Err(e),
                        }
                    };
                    match outcome {
                        OpenSshEditorOutcome::Ok(()) => {
                            let _ = send.send(Event::TextSaved(path.clone()));
                            Ok(())
                        }
                        OpenSshEditorOutcome::PermissionDenied => openssh_write_text_privileged(
                            &profile,
                            active_pw,
                            active_pp,
                            &mut session_sudo_rejected,
                            path,
                            text,
                            original,
                            sudo_password.as_ref(),
                            id,
                            &send,
                            &stop,
                            &cancel,
                        ),
                        OpenSshEditorOutcome::Err(e) => Err(e),
                    }
                }
                Operation::Mkdir(path) => client.mkdir(path, 0o755),
                Operation::Rename { from, to } => client.posix_rename(from, to),
                Operation::Chmod { path, mode } => client.setstat(
                    path,
                    &crate::openssh_sftp::FileAttrs {
                        permissions: Some(*mode),
                        ..Default::default()
                    },
                ),
                Operation::Remove {
                    path,
                    directory,
                    recursive,
                } => {
                    if *directory && *recursive {
                        openssh_remove_recursive(&mut client, path, &stop, &cancel)
                    } else if *directory {
                        client.rmdir(path)
                    } else {
                        client.remove(path)
                    }
                }
                Operation::RemoveVerified {
                    path,
                    staged,
                    directory,
                } => {
                    let transfer_ctx = OpenSshTransferCtx {
                        remote_host: &remote_host,
                        batch_id,
                        is_prod,
                        verify_checksum: verify_checksum.load(Ordering::Relaxed),
                        exclusive_create: false,
                        conflict_tx: &conflict_tx,
                        next_conflict_id: &next_conflict_id,
                        send: &send,
                        job_id: id,
                        stop: &stop,
                        cancel: &cancel,
                        owner_tab,
                        endpoint: endpoint.clone(),
                    };
                    client.transport_mut().and_then(|transport| {
                        openssh_remove_verified(transport, path, staged, *directory, &transfer_ctx)
                    })
                }
                Operation::Upload {
                    local,
                    remote,
                    directory,
                    options,
                    ..
                } => {
                    let transfer_ctx = OpenSshTransferCtx {
                        remote_host: &remote_host,
                        batch_id,
                        is_prod,
                        verify_checksum: verify_checksum.load(Ordering::Relaxed),
                        exclusive_create,
                        conflict_tx: &conflict_tx,
                        next_conflict_id: &next_conflict_id,
                        send: &send,
                        job_id: id,
                        stop: &stop,
                        cancel: &cancel,
                        owner_tab,
                        endpoint: endpoint.clone(),
                    };
                    client.transport_mut().and_then(|transport| {
                        let done = if *directory {
                            openssh_upload_directory_smart(
                                transport,
                                local,
                                remote,
                                *options,
                                &transfer_ctx,
                                &profile,
                                active_pw,
                                active_pp,
                                &tar_capabilities,
                            )?
                        } else {
                            openssh_upload_file(
                                transport,
                                local,
                                remote,
                                *options,
                                &transfer_ctx,
                            )?
                        };
                        let _ = send.send(Event::Progress {
                            id,
                            done,
                            total: done,
                        });
                        Ok(())
                    })
                }
                Operation::Download {
                    remote,
                    local,
                    directory,
                    options,
                    ..
                } => {
                    let transfer_ctx = OpenSshTransferCtx {
                        remote_host: &remote_host,
                        batch_id,
                        is_prod,
                        verify_checksum: verify_checksum.load(Ordering::Relaxed),
                        exclusive_create: false,
                        conflict_tx: &conflict_tx,
                        next_conflict_id: &next_conflict_id,
                        send: &send,
                        job_id: id,
                        stop: &stop,
                        cancel: &cancel,
                        owner_tab,
                        endpoint: endpoint.clone(),
                    };
                    client.transport_mut().and_then(|transport| {
                        let done = if *directory {
                            openssh_download_directory_smart(
                                transport,
                                remote,
                                local,
                                *options,
                                &transfer_ctx,
                                &profile,
                                active_pw,
                                active_pp,
                                &tar_capabilities,
                            )?
                        } else {
                            openssh_download_file(
                                transport,
                                remote,
                                local,
                                *options,
                                &transfer_ctx,
                            )?
                        };
                        let _ = send.send(Event::Progress {
                            id,
                            done,
                            total: done,
                        });
                        Ok(())
                    })
                }
                Operation::BackupDownload {
                    remote,
                    local,
                    directory,
                    ..
                } => {
                    let transfer_ctx = OpenSshTransferCtx {
                        remote_host: &remote_host,
                        batch_id,
                        is_prod,
                        verify_checksum: verify_checksum.load(Ordering::Relaxed),
                        exclusive_create: false,
                        conflict_tx: &conflict_tx,
                        next_conflict_id: &next_conflict_id,
                        send: &send,
                        job_id: id,
                        stop: &stop,
                        cancel: &cancel,
                        owner_tab,
                        endpoint: endpoint.clone(),
                    };
                    let opts = Options {
                        overwrite: false,
                        resume: false,
                        preserve_time: true,
                    };
                    client.transport_mut().and_then(|transport| {
                        crate::file_ops::write_backup(local, |staged| {
                            if *directory {
                                let _ = openssh_download_recursive(
                                    transport,
                                    remote,
                                    staged,
                                    opts,
                                    &transfer_ctx,
                                )?;
                            } else {
                                let _ = openssh_download_file(
                                    transport,
                                    remote,
                                    staged,
                                    opts,
                                    &transfer_ctx,
                                )?;
                            }
                            Ok(())
                        })
                    })
                }
                Operation::Archive { .. }
                | Operation::Compress { .. }
                | Operation::CopyRemote { .. } => Err(anyhow::anyhow!(crate::i18n::text(
                    "msg.bca96f8e6dfc04a8"
                ))),
                };
                let should_retry = match &res {
                    Err(error)
                        if attempt < MAX_RESPAWN_ATTEMPTS
                            && request.operation.can_retry()
                            && !stop.load(Ordering::Relaxed)
                            && !cancel.load(Ordering::Relaxed)
                            && (client.is_poisoned() || sftp::transient(error)) =>
                    {
                        true
                    }
                    _ => false,
                };
                if should_retry {
                    if !client.is_poisoned() {
                        if let Ok(fresh) = crate::openssh_sftp::OpenSshSftpClient::connect_with_stop(
                            &profile,
                            active_pw,
                            active_pp,
                            Some(&stop),
                        ) {
                            client = fresh;
                        }
                    }
                    continue;
                }
                break;
            }
            match res {
                Ok(()) => {
                    if let Some(done) = request.completion.as_ref() {
                        done.store(true, std::sync::atomic::Ordering::Release);
                    }
                    let _ = send.send(Event::Finished { id });
                }
                Err(error) => {
                    if let Some(done) = request.completion.as_ref() {
                        done.store(false, std::sync::atomic::Ordering::Release);
                    }
                    let err = Arc::new(error);
                    let _ = send.send(Event::FailureDetail {
                        id,
                        error: err.clone(),
                    });
                    let _ = send.send(Event::Failed {
                        id,
                        message: format!("{err:#}"),
                    });
                }
            }
        }
        let _ = send.send(Event::Disconnected);
    })
}









































