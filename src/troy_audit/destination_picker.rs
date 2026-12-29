//! Saved-connection remote destination picker (`QuasarDestinationPicker`) implementing
//! [`troy_ui::DestinationPickerProvider`] for embedded Troy Disk Auditor inside QUASAR.
//!
//! Features:
//! - Lists saved QUASAR endpoints across SSH, SFTP, FTP/FTPS, S3, and SMB.
//! - Enforces Enterprise Policy (`allow_ssh`, `allow_sftp`, `allow_ftp`, `allow_s3`, `allow_smb`,
//!   and `hide_disabled_ui`) across listing, browsing, probing, and final destination resolution.
//! - Enforces Streamer Mode masking so hostnames, buckets, and sensitive paths never leak.
//! - Resolves credentials in strict priority order: active session -> Vault -> ephemeral inline
//!   `Zeroizing` password (never persisted or logged) -> `RemoteBrowseOutcome::AuthRequired`.
//! - Strictly non-blocking UI browsing: returns `RemoteBrowseOutcome::Loading` immediately while
//!   a background worker thread fetches remote directories and triggers an egui repaint callback.

#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use quasar_base::enterprise_policy::{self, Policy};
use sha2::{Digest, Sha256};
use troy_platform::query_available_space;
use troy_ui::{
    mask_path_for_streamer, DestinationPickerProvider, RemoteBrowseOutcome,
    RemoteDestinationSelection, RemoteDirEntry, SavedDestinationProfile,
};
use zeroize::Zeroizing;

use crate::streamer_mode::StreamerModeConfig;
use crate::troy_audit::s3::{S3AuditConfig, S3StorageBackend};
use crate::troy_audit::types::{
    AuditAuthInput, AuditProtocol, EndpointCatalogEntry, QuasarEndpoint, RemoteDestination,
};

const HIDDEN_TOKEN: &str = "[hidden]";

/// Callback that looks up an active live-session or Vault credential for a saved endpoint.
pub type SecretResolver = Arc<dyn Fn(&EndpointCatalogEntry) -> Option<AuditAuthInput> + Send + Sync>;

/// Optional repaint hook invoked when a background directory browse finishes.
pub type RepaintCallback = Arc<dyn Fn() + Send + Sync>;

/// Pluggable remote directory browser & free-space prober executed on background worker threads.
pub trait RemoteBrowser: Send + Sync {
    /// Lists child directories under `path` on `entry` using `auth`.
    fn browse(
        &self,
        entry: &EndpointCatalogEntry,
        path: &str,
        auth: &AuditAuthInput,
    ) -> RemoteBrowseOutcome;

    /// Probes available free bytes at `path` on `entry` (`Ok(None)` when unsupported, e.g. S3).
    fn probe_free_space(
        &self,
        entry: &EndpointCatalogEntry,
        path: &str,
        auth: &AuditAuthInput,
    ) -> Result<Option<u64>, String>;

    /// Lists child directories and best-effort pre-fetches available free space in the same
    /// background operation so the UI thread never blocks on a follow-up `probe_free_space`.
    fn browse_with_free_space(
        &self,
        entry: &EndpointCatalogEntry,
        path: &str,
        auth: &AuditAuthInput,
    ) -> (RemoteBrowseOutcome, Option<Result<Option<u64>, String>>) {
        let outcome = self.browse(entry, path, auth);
        let free_space = if matches!(outcome, RemoteBrowseOutcome::Entries(_)) {
            Some(self.probe_free_space(entry, path, auth))
        } else {
            None
        };
        (outcome, free_space)
    }
}

/// Optional hooks allowing Stage 4 host integration to attach live SSH/SFTP and FTP browsers
/// without tight module coupling.
#[derive(Clone, Default)]
pub struct ProtocolBrowseHooks {
    pub ssh_sftp_browse: Option<
        Arc<
            dyn Fn(&EndpointCatalogEntry, &str, &AuditAuthInput) -> RemoteBrowseOutcome
                + Send
                + Sync,
        >,
    >,
    pub ssh_sftp_free_space: Option<
        Arc<
            dyn Fn(&EndpointCatalogEntry, &str, &AuditAuthInput) -> Result<Option<u64>, String>
                + Send
                + Sync,
        >,
    >,
    /// Combined single-channel SSH/SFTP browse + `statvfs` hook (zero extra round-trips).
    pub ssh_sftp_browse_with_space: Option<
        Arc<
            dyn Fn(
                    &EndpointCatalogEntry,
                    &str,
                    &AuditAuthInput,
                )
                    -> (RemoteBrowseOutcome, Option<Result<Option<u64>, String>>)
                + Send
                + Sync,
        >,
    >,
    pub ftp_browse: Option<
        Arc<
            dyn Fn(&EndpointCatalogEntry, &str, &AuditAuthInput) -> RemoteBrowseOutcome
                + Send
                + Sync,
        >,
    >,
    /// Combined single-session FTP/FTPS browse + `AVBL` hook (replaces multi-worker scan storm).
    pub ftp_browse_with_space: Option<
        Arc<
            dyn Fn(
                    &EndpointCatalogEntry,
                    &str,
                    &AuditAuthInput,
                )
                    -> (RemoteBrowseOutcome, Option<Result<Option<u64>, String>>)
                + Send
                + Sync,
        >,
    >,
}

/// Default [`RemoteBrowser`] supporting Local, SMB/UNC, pooled S3 (`Delimiter="/"` prefix listing),
/// plus pluggable SSH/SFTP and FTP hooks.
#[derive(Clone)]
pub struct DefaultRemoteBrowser {
    hooks: ProtocolBrowseHooks,
    s3_backends: Arc<Mutex<HashMap<(String, [u8; 32]), Arc<S3StorageBackend>>>>,
    s3_cache_salt: u64,
}

impl Default for DefaultRemoteBrowser {
    fn default() -> Self {
        Self::new()
    }
}

impl DefaultRemoteBrowser {
    /// Creates a browser with default Local, SMB, and S3 support.
    #[must_use]
    pub fn new() -> Self {
        Self::with_hooks(ProtocolBrowseHooks::default())
    }

    /// Creates a browser with custom SSH/SFTP and FTP hooks attached.
    #[must_use]
    pub fn with_hooks(hooks: ProtocolBrowseHooks) -> Self {
        Self {
            hooks,
            s3_backends: Arc::new(Mutex::new(HashMap::new())),
            s3_cache_salt: next_picker_cache_salt(),
        }
    }

    fn get_or_create_s3_backend(
        &self,
        entry: &EndpointCatalogEntry,
        auth: &AuditAuthInput,
    ) -> Result<Arc<S3StorageBackend>, String> {
        let key = (
            entry.id.clone(),
            compute_auth_fingerprint(
                self.s3_cache_salt,
                auth,
                entry.has_active_session,
                entry.has_vault_secret,
            ),
        );
        if let Ok(guard) = self.s3_backends.lock() {
            if let Some(existing) = guard.get(&key) {
                return Ok(Arc::clone(existing));
            }
        }
        let cfg = S3AuditConfig::from_endpoint(&entry.endpoint, auth.clone())
            .map_err(|e| e.to_string())?;
        let backend = Arc::new(S3StorageBackend::new(cfg, None).map_err(|e| e.to_string())?);
        if let Ok(mut guard) = self.s3_backends.lock() {
            if guard.len() >= 16 && !guard.contains_key(&key) {
                guard.clear();
            }
            guard.insert(key, Arc::clone(&backend));
        }
        Ok(backend)
    }
}

impl RemoteBrowser for DefaultRemoteBrowser {
    fn browse(
        &self,
        entry: &EndpointCatalogEntry,
        path: &str,
        auth: &AuditAuthInput,
    ) -> RemoteBrowseOutcome {
        match entry.protocol {
            AuditProtocol::Local => browse_local_or_smb_dir(path),
            AuditProtocol::Smb => {
                if let Err(msg) = ensure_smb_entry_accessible(entry, path, auth) {
                    return RemoteBrowseOutcome::Error(msg);
                }
                browse_local_or_smb_dir(path)
            }
            AuditProtocol::S3 => {
                let backend = match self.get_or_create_s3_backend(entry, auth) {
                    Ok(b) => b,
                    Err(e) => return RemoteBrowseOutcome::Error(e),
                };
                match backend.browse_prefixes(path) {
                    Ok(entries) => RemoteBrowseOutcome::Entries(entries),
                    Err(err) => RemoteBrowseOutcome::Error(err),
                }
            }
            AuditProtocol::Ssh | AuditProtocol::Sftp => {
                if let Some(hook) = &self.hooks.ssh_sftp_browse_with_space {
                    hook(entry, path, auth).0
                } else if let Some(hook) = &self.hooks.ssh_sftp_browse {
                    hook(entry, path, auth)
                } else {
                    RemoteBrowseOutcome::Error(
                        "SSH/SFTP destination browser hook is not attached".to_string(),
                    )
                }
            }
            AuditProtocol::Ftp => {
                if let Some(hook) = &self.hooks.ftp_browse_with_space {
                    hook(entry, path, auth).0
                } else if let Some(hook) = &self.hooks.ftp_browse {
                    hook(entry, path, auth)
                } else {
                    RemoteBrowseOutcome::Error(
                        "FTP/FTPS destination browser hook is not attached".to_string(),
                    )
                }
            }
        }
    }

    fn probe_free_space(
        &self,
        entry: &EndpointCatalogEntry,
        path: &str,
        auth: &AuditAuthInput,
    ) -> Result<Option<u64>, String> {
        match entry.protocol {
            AuditProtocol::Local => query_available_space(Path::new(path)).map(Some),
            AuditProtocol::Smb => {
                ensure_smb_entry_accessible(entry, path, auth)?;
                query_available_space(Path::new(path)).map(Some)
            }
            AuditProtocol::S3 | AuditProtocol::Ftp => Ok(None),
            AuditProtocol::Ssh | AuditProtocol::Sftp => {
                if let Some(hook) = &self.hooks.ssh_sftp_free_space {
                    hook(entry, path, auth)
                } else {
                    Ok(None)
                }
            }
        }
    }

    fn browse_with_free_space(
        &self,
        entry: &EndpointCatalogEntry,
        path: &str,
        auth: &AuditAuthInput,
    ) -> (RemoteBrowseOutcome, Option<Result<Option<u64>, String>>) {
        match entry.protocol {
            AuditProtocol::Local => {
                let outcome = browse_local_or_smb_dir(path);
                let space = if matches!(outcome, RemoteBrowseOutcome::Entries(_)) {
                    Some(query_available_space(Path::new(path)).map(Some))
                } else {
                    None
                };
                (outcome, space)
            }
            AuditProtocol::Smb => {
                if let Err(msg) = ensure_smb_entry_accessible(entry, path, auth) {
                    return (RemoteBrowseOutcome::Error(msg), None);
                }
                let outcome = browse_local_or_smb_dir(path);
                let space = if matches!(outcome, RemoteBrowseOutcome::Entries(_)) {
                    Some(query_available_space(Path::new(path)).map(Some))
                } else {
                    None
                };
                (outcome, space)
            }
            AuditProtocol::S3 => (self.browse(entry, path, auth), Some(Ok(None))),
            AuditProtocol::Ssh | AuditProtocol::Sftp => {
                if let Some(hook) = &self.hooks.ssh_sftp_browse_with_space {
                    hook(entry, path, auth)
                } else {
                    let outcome = self.browse(entry, path, auth);
                    let space = if matches!(outcome, RemoteBrowseOutcome::Entries(_)) {
                        Some(self.probe_free_space(entry, path, auth))
                    } else {
                        None
                    };
                    (outcome, space)
                }
            }
            AuditProtocol::Ftp => {
                if let Some(hook) = &self.hooks.ftp_browse_with_space {
                    hook(entry, path, auth)
                } else {
                    (self.browse(entry, path, auth), Some(Ok(None)))
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BrowseCacheKey {
    profile_id: String,
    path: String,
    auth_fingerprint: [u8; 32],
}

fn next_picker_cache_salt() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn compute_auth_fingerprint(
    salt: u64,
    auth: &AuditAuthInput,
    has_active_session: bool,
    has_vault_secret: bool,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(salt.to_le_bytes());
    hasher.update([u8::from(has_active_session), u8::from(has_vault_secret)]);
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

#[derive(Debug, Clone)]
enum BrowseCacheEntry {
    Loading,
    Ready(RemoteBrowseOutcome),
}

#[derive(Debug, Clone)]
enum FreeSpaceCacheEntry {
    Loading,
    Ready(Result<Option<u64>, String>),
}

/// Evaluates QUASAR Enterprise Policy for `protocol`, returning `Some(reason)` when blocked.
#[must_use]
pub fn policy_block_reason(protocol: AuditProtocol, policy: &Policy) -> Option<String> {
    match protocol {
        AuditProtocol::Local => None,
        AuditProtocol::Ssh if !policy.allow_ssh => {
            Some("SSH is disabled by enterprise policy".to_string())
        }
        AuditProtocol::Sftp if !policy.allow_sftp => {
            Some("SFTP is disabled by enterprise policy".to_string())
        }
        AuditProtocol::Ftp if !policy.allow_ftp => {
            Some("FTP/FTPS is disabled by enterprise policy".to_string())
        }
        AuditProtocol::S3 if !policy.allow_s3 => {
            Some("S3 is disabled by enterprise policy".to_string())
        }
        AuditProtocol::Smb if !policy.allow_smb => {
            Some("SMB is disabled by enterprise policy".to_string())
        }
        _ => None,
    }
}

/// QUASAR saved-connection destination picker implementing [`DestinationPickerProvider`].
pub struct QuasarDestinationPicker {
    catalog: Vec<EndpointCatalogEntry>,
    streamer_mode: bool,
    streamer_cfg: StreamerModeConfig,
    secret_resolver: Option<SecretResolver>,
    browser: Arc<dyn RemoteBrowser>,
    repaint: Option<RepaintCallback>,
    cache: Arc<Mutex<HashMap<BrowseCacheKey, BrowseCacheEntry>>>,
    free_space_cache: Arc<Mutex<HashMap<BrowseCacheKey, FreeSpaceCacheEntry>>>,
    cache_salt: u64,
}

impl QuasarDestinationPicker {
    /// Creates a new destination picker backed by `catalog` and [`DefaultRemoteBrowser`].
    #[must_use]
    pub fn new(
        catalog: Vec<EndpointCatalogEntry>,
        streamer_mode: bool,
        streamer_cfg: StreamerModeConfig,
        secret_resolver: Option<SecretResolver>,
        repaint: Option<RepaintCallback>,
    ) -> Self {
        Self::with_browser(
            catalog,
            streamer_mode,
            streamer_cfg,
            secret_resolver,
            Arc::new(DefaultRemoteBrowser::new()),
            repaint,
        )
    }

    /// Creates a destination picker with a custom [`RemoteBrowser`] implementation.
    #[must_use]
    pub fn with_browser(
        catalog: Vec<EndpointCatalogEntry>,
        streamer_mode: bool,
        streamer_cfg: StreamerModeConfig,
        secret_resolver: Option<SecretResolver>,
        browser: Arc<dyn RemoteBrowser>,
        repaint: Option<RepaintCallback>,
    ) -> Self {
        Self {
            catalog,
            streamer_mode,
            streamer_cfg,
            secret_resolver,
            browser,
            repaint,
            cache: Arc::new(Mutex::new(HashMap::new())),
            free_space_cache: Arc::new(Mutex::new(HashMap::new())),
            cache_salt: next_picker_cache_salt(),
        }
    }

    /// Clears cached directory listings and pre-fetched free-space entries (e.g. on Refresh).
    pub fn invalidate_cache(&self) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.free_space_cache.lock() {
            guard.clear();
        }
    }

    /// Finds a catalog entry by `profile_id`.
    #[must_use]
    pub fn find_entry(&self, profile_id: &str) -> Option<&EndpointCatalogEntry> {
        self.catalog.iter().find(|e| e.id == profile_id)
    }

    /// Converts a confirmed [`RemoteDestinationSelection`] into a ready [`RemoteDestination`],
    /// re-verifying Enterprise Policy and wrapping any inline secret in [`Zeroizing`].
    pub fn resolve_destination(
        &self,
        selection: &RemoteDestinationSelection,
    ) -> Result<RemoteDestination, String> {
        let entry = self
            .find_entry(&selection.profile_id)
            .ok_or_else(|| format!("Unknown destination profile: {}", selection.profile_id))?;

        let policy = enterprise_policy::current();
        if let Some(reason) = entry
            .blocked_by_policy
            .clone()
            .or_else(|| policy_block_reason(entry.protocol, &policy))
        {
            return Err(reason);
        }

        let auth = self
            .resolve_auth(entry, selection.inline_secret.as_deref())
            .map_err(|msg| msg)?;

        let remote_path = if entry.protocol.is_posix_remote() {
            selection.remote_path.replace('\\', "/")
        } else {
            selection.remote_path.clone()
        };
        Ok(RemoteDestination {
            endpoint: entry.endpoint.clone(),
            remote_path,
            auth,
            profile_id: Some(entry.id.clone()),
            profile_name: if self.streamer_mode {
                entry.endpoint.masked_label()
            } else {
                entry.name.clone()
            },
        })
    }

    /// Resolves authentication for `entry` in priority order:
    /// 1. Live active session (`has_active_session`)
    /// 2. Vault credential (`has_vault_secret`)
    /// 3. Ephemeral inline secret (wrapped in [`Zeroizing`], never persisted)
    /// 4. If password is required and none is available -> `Err(prompt_message)`
    fn resolve_auth(
        &self,
        entry: &EndpointCatalogEntry,
        inline_secret: Option<&str>,
    ) -> Result<AuditAuthInput, String> {
        if entry.has_active_session {
            if let Some(resolver) = &self.secret_resolver {
                if let Some(auth) = resolver(entry) {
                    return Ok(auth);
                }
            }
            return Ok(AuditAuthInput::None);
        }

        if entry.has_vault_secret {
            if let Some(resolver) = &self.secret_resolver {
                if let Some(auth) = resolver(entry) {
                    return Ok(auth);
                }
            }
        }

        if let Some(secret) = inline_secret.filter(|s| !s.is_empty()) {
            return build_inline_auth(entry, secret);
        }

        if entry.requires_password_prompt {
            let label = if self.streamer_mode {
                entry.endpoint.masked_label()
            } else {
                entry.name.clone()
            };
            return Err(format!("Authentication required for {label}"));
        }

        Ok(AuditAuthInput::None)
    }

    fn mask_outcome(&self, outcome: RemoteBrowseOutcome) -> RemoteBrowseOutcome {
        if !self.streamer_mode {
            return outcome;
        }
        match outcome {
            RemoteBrowseOutcome::Entries(entries) => {
                let masked = entries
                    .into_iter()
                    .map(|mut e| {
                        let cfg = StreamerModeConfig {
                            enabled: true,
                            salt: self.streamer_cfg.salt,
                        };
                        e.name = cfg.mask_display(&e.name);
                        e
                    })
                    .collect();
                RemoteBrowseOutcome::Entries(masked)
            }
            RemoteBrowseOutcome::Error(_) => {
                RemoteBrowseOutcome::Error("Remote browse failed [hidden]".to_string())
            }
            other => other,
        }
    }
}

impl DestinationPickerProvider for QuasarDestinationPicker {
    fn list_profiles(&self) -> Vec<SavedDestinationProfile> {
        let policy = enterprise_policy::current();
        let mut out = Vec::with_capacity(self.catalog.len());

        for (idx, entry) in self.catalog.iter().enumerate() {
            let block_reason = entry
                .blocked_by_policy
                .clone()
                .or_else(|| policy_block_reason(entry.protocol, &policy));

            if block_reason.is_some() && policy.hide_disabled_ui {
                continue;
            }

            let mut profile = entry.to_saved_destination_profile();
            profile.blocked_by_policy = block_reason;

            if self.streamer_mode {
                profile.name = format!("{} · {HIDDEN_TOKEN} #{}", entry.protocol.badge(), idx + 1);
                profile.default_path = mask_path_for_streamer(&entry.default_path, HIDDEN_TOKEN);
            }
            out.push(profile);
        }

        out
    }

    fn browse_subfolders(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> RemoteBrowseOutcome {
        let Some(entry) = self.find_entry(profile_id).cloned() else {
            return RemoteBrowseOutcome::Error(format!("Profile not found: {profile_id}"));
        };

        // Enforce Enterprise Policy before touching credentials or spawning any worker.
        let policy = enterprise_policy::current();
        if let Some(reason) = entry
            .blocked_by_policy
            .clone()
            .or_else(|| policy_block_reason(entry.protocol, &policy))
        {
            return RemoteBrowseOutcome::Error(reason);
        }

        let auth = match self.resolve_auth(&entry, inline_secret) {
            Ok(a) => a,
            Err(prompt) => return RemoteBrowseOutcome::AuthRequired(prompt),
        };

        let normalized_path = if path.trim().is_empty() {
            entry.default_path.clone()
        } else {
            path.to_string()
        };
        let cache_key = BrowseCacheKey {
            profile_id: profile_id.to_string(),
            path: normalized_path.clone(),
            auth_fingerprint: compute_auth_fingerprint(
                self.cache_salt,
                &auth,
                entry.has_active_session,
                entry.has_vault_secret,
            ),
        };

        {
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            match guard.get(&cache_key) {
                Some(BrowseCacheEntry::Loading) => return RemoteBrowseOutcome::Loading,
                Some(BrowseCacheEntry::Ready(outcome)) => {
                    let is_ephemeral = matches!(
                        outcome,
                        RemoteBrowseOutcome::Error(_) | RemoteBrowseOutcome::AuthRequired(_)
                    );
                    let cloned = outcome.clone();
                    if is_ephemeral {
                        guard.remove(&cache_key);
                    }
                    return self.mask_outcome(cloned);
                }
                None => {
                    guard.insert(cache_key.clone(), BrowseCacheEntry::Loading);
                }
            }
        }

        // Spawn non-blocking background worker thread; never persist inline_secret.
        // Pre-fetches free space on the same background worker so `probe_free_space` on the
        // UI thread hits cache in 0 ms without blocking the UI.
        let cache = Arc::clone(&self.cache);
        let free_space_cache = Arc::clone(&self.free_space_cache);
        let browser = Arc::clone(&self.browser);
        let repaint = self.repaint.clone();
        let worker_path = normalized_path;
        let spawn_cleanup_key = cache_key.clone();

        let spawn_res = thread::Builder::new()
            .name("quasar-troy-dest-browse".to_string())
            .spawn(move || {
                let (outcome, free_space) =
                    browser.browse_with_free_space(&entry, &worker_path, &auth);
                // Store free space BEFORE publishing `Ready(outcome)` so the UI's immediate
                // follow-up `probe_free_space` call is guaranteed to hit cache.
                if let Some(space_res) = free_space {
                    let mut fs_guard = free_space_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    fs_guard.insert(cache_key.clone(), FreeSpaceCacheEntry::Ready(space_res));
                }
                // `auth` (holding any `Zeroizing` secret) is dropped at end of worker closure.
                {
                    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
                    guard.insert(cache_key, BrowseCacheEntry::Ready(outcome));
                }
                if let Some(cb) = repaint {
                    cb();
                }
            });

        if let Err(err) = spawn_res {
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(&spawn_cleanup_key);
            return RemoteBrowseOutcome::Error(format!(
                "Failed to start destination browser worker: {err}"
            ));
        }

        RemoteBrowseOutcome::Loading
    }

    fn probe_free_space(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> Result<Option<u64>, String> {
        let entry = self
            .find_entry(profile_id)
            .cloned()
            .ok_or_else(|| format!("Profile not found: {profile_id}"))?;

        let policy = enterprise_policy::current();
        if let Some(reason) = entry
            .blocked_by_policy
            .clone()
            .or_else(|| policy_block_reason(entry.protocol, &policy))
        {
            return Err(reason);
        }

        let auth = self.resolve_auth(&entry, inline_secret)?;
        let normalized_path = if path.trim().is_empty() {
            entry.default_path.clone()
        } else {
            path.to_string()
        };
        let cache_key = BrowseCacheKey {
            profile_id: profile_id.to_string(),
            path: normalized_path.clone(),
            auth_fingerprint: compute_auth_fingerprint(
                self.cache_salt,
                &auth,
                entry.has_active_session,
                entry.has_vault_secret,
            ),
        };
        {
            let mut guard = self
                .free_space_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match guard.get(&cache_key) {
                Some(FreeSpaceCacheEntry::Ready(res)) => return res.clone(),
                Some(FreeSpaceCacheEntry::Loading) => return Ok(None),
                None => {
                    if entry.protocol == AuditProtocol::S3 {
                        guard.insert(cache_key, FreeSpaceCacheEntry::Ready(Ok(None)));
                        return Ok(None);
                    }
                    if entry.protocol != AuditProtocol::Local {
                        guard.insert(cache_key.clone(), FreeSpaceCacheEntry::Loading);
                    }
                }
            }
        }

        // Local filesystem stat is fast and safe to run directly; ALL remote protocols
        // (SSH/SFTP/FTP/SMB) MUST NEVER block the UI thread on cache miss.
        if entry.protocol == AuditProtocol::Local {
            let res = self.browser.probe_free_space(&entry, &normalized_path, &auth);
            if let Ok(mut guard) = self.free_space_cache.lock() {
                guard.insert(cache_key, FreeSpaceCacheEntry::Ready(res.clone()));
            }
            return res;
        }

        let free_space_cache = Arc::clone(&self.free_space_cache);
        let browser = Arc::clone(&self.browser);
        let repaint = self.repaint.clone();
        let spawn_cleanup_key = cache_key.clone();
        let spawn_res = thread::Builder::new()
            .name("quasar-troy-free-space".to_string())
            .spawn(move || {
                let res = browser.probe_free_space(&entry, &normalized_path, &auth);
                {
                    let mut guard = free_space_cache
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    guard.insert(cache_key, FreeSpaceCacheEntry::Ready(res));
                }
                if let Some(cb) = repaint {
                    cb();
                }
            });
        if spawn_res.is_err() {
            if let Ok(mut guard) = self.free_space_cache.lock() {
                guard.remove(&spawn_cleanup_key);
            }
        }
        Ok(None)
    }
}

/// Builds an [`EndpointCatalogEntry`] from a saved QUASAR SSH [`crate::session::Session`].
#[must_use]
pub fn catalog_entry_from_ssh_session(
    id: impl Into<String>,
    session: &crate::session::Session,
    protocol: AuditProtocol,
    has_active_session: bool,
    has_vault_secret: bool,
) -> EndpointCatalogEntry {
    let key_path = (!session.key.trim().is_empty()).then(|| PathBuf::from(session.key.trim()));
    let default_path = "/".to_string();
    let trimmed_name = session.name.trim();
    let display_name = if !trimmed_name.is_empty() {
        trimmed_name.to_owned()
    } else {
        let host = session.host.trim();
        let user = session.user.trim();
        let port_suffix = if session.port != 0 && session.port != 22 {
            format!(":{}", session.port)
        } else {
            String::new()
        };
        if !user.is_empty() && !host.is_empty() {
            format!("{user}@{host}{port_suffix}")
        } else if !host.is_empty() {
            format!("{host}{port_suffix}")
        } else {
            "SSH".to_string()
        }
    };
    let endpoint = match protocol {
        AuditProtocol::Sftp => QuasarEndpoint::Sftp {
            profile_name: display_name.clone(),
            host: session.host.clone(),
            port: session.port,
            username: session.user.clone(),
            root_path: default_path.clone(),
            key_path,
        },
        _ => QuasarEndpoint::Ssh {
            profile_name: display_name.clone(),
            host: session.host.clone(),
            port: session.port,
            username: session.user.clone(),
            root_path: default_path.clone(),
            key_path,
            allow_exec: true,
        },
    };
    let requires_password_prompt = !has_active_session && !has_vault_secret;
    EndpointCatalogEntry {
        id: id.into(),
        name: display_name,
        protocol: endpoint.protocol(),
        endpoint,
        default_path,
        has_active_session,
        has_vault_secret,
        requires_password_prompt,
        blocked_by_policy: None,
    }
}

/// Builds an [`EndpointCatalogEntry`] for a saved FTP/FTPS destination.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn catalog_entry_from_ftp(
    id: impl Into<String>,
    name: impl Into<String>,
    host: impl Into<String>,
    port: u16,
    username: impl Into<String>,
    security: crate::ftp::Security,
    default_path: impl Into<String>,
    has_active_session: bool,
    has_vault_secret: bool,
) -> EndpointCatalogEntry {
    let name_str = name.into();
    let path_str = default_path.into();
    EndpointCatalogEntry {
        id: id.into(),
        name: name_str.clone(),
        protocol: AuditProtocol::Ftp,
        endpoint: QuasarEndpoint::Ftp {
            profile_name: name_str,
            host: host.into(),
            port,
            username: username.into(),
            security,
            root_path: path_str.clone(),
        },
        default_path: path_str,
        has_active_session,
        has_vault_secret,
        requires_password_prompt: !has_active_session && !has_vault_secret,
        blocked_by_policy: None,
    }
}

/// Builds an [`EndpointCatalogEntry`] for a saved S3 destination bucket/prefix.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn catalog_entry_from_s3(
    id: impl Into<String>,
    name: impl Into<String>,
    endpoint_url: Option<String>,
    region: impl Into<String>,
    bucket: impl Into<String>,
    prefix: impl Into<String>,
    force_path_style: bool,
    has_active_session: bool,
    has_vault_secret: bool,
) -> EndpointCatalogEntry {
    let name_str = name.into();
    let prefix_str = prefix.into();
    EndpointCatalogEntry {
        id: id.into(),
        name: name_str.clone(),
        protocol: AuditProtocol::S3,
        endpoint: QuasarEndpoint::S3 {
            profile_name: name_str,
            endpoint_url,
            region: region.into(),
            bucket: bucket.into(),
            prefix: prefix_str.clone(),
            force_path_style,
        },
        default_path: prefix_str,
        has_active_session,
        has_vault_secret,
        requires_password_prompt: !has_active_session && !has_vault_secret,
        blocked_by_policy: None,
    }
}

/// Builds an [`EndpointCatalogEntry`] for a saved SMB/UNC share destination.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn catalog_entry_from_smb(
    id: impl Into<String>,
    name: impl Into<String>,
    share_root: PathBuf,
    mount_path: PathBuf,
    host: impl Into<String>,
    share: impl Into<String>,
    domain: Option<String>,
    username: Option<String>,
    is_active_lease: bool,
    has_vault_secret: bool,
) -> EndpointCatalogEntry {
    let name_str = name.into();
    let default_path = mount_path.display().to_string();
    EndpointCatalogEntry {
        id: id.into(),
        name: name_str.clone(),
        protocol: AuditProtocol::Smb,
        endpoint: QuasarEndpoint::Smb {
            profile_name: name_str,
            share_root,
            mount_path,
            host: host.into(),
            share: share.into(),
            domain,
            username,
            is_active_lease,
        },
        default_path,
        has_active_session: is_active_lease,
        has_vault_secret,
        requires_password_prompt: !is_active_lease && !has_vault_secret,
        blocked_by_policy: None,
    }
}

fn build_inline_auth(entry: &EndpointCatalogEntry, secret: &str) -> Result<AuditAuthInput, String> {
    let zeroized = Zeroizing::new(secret.to_string());
    match &entry.endpoint {
        QuasarEndpoint::Ssh { key_path: Some(_), .. }
        | QuasarEndpoint::Sftp { key_path: Some(_), .. } => Ok(AuditAuthInput::Passphrase(zeroized)),
        QuasarEndpoint::Smb {
            username, domain, ..
        } => Ok(AuditAuthInput::Credentials {
            username: username.clone().unwrap_or_default(),
            password: zeroized,
            domain: domain.clone(),
        }),
        QuasarEndpoint::S3 { .. } => {
            if let Some((ak, sk)) = secret.split_once(':') {
                let ak = ak.trim();
                if !ak.is_empty() && !sk.is_empty() {
                    return Ok(AuditAuthInput::S3Keys {
                        access_key_id: ak.to_owned(),
                        secret_access_key: Zeroizing::new(sk.to_owned()),
                        session_token: None,
                    });
                }
            }
            Err(
                "S3 requires Access Key and Secret Key (access_key:secret_key), or unlock Vault / connect in S3 Browser"
                    .to_string(),
            )
        }
        _ => Ok(AuditAuthInput::Password(zeroized)),
    }
}

fn ensure_smb_entry_accessible(
    entry: &EndpointCatalogEntry,
    path: &str,
    auth: &AuditAuthInput,
) -> Result<(), String> {
    let (share_root, is_active_lease) = match &entry.endpoint {
        QuasarEndpoint::Smb {
            share_root,
            is_active_lease,
            ..
        } => (share_root.clone(), *is_active_lease),
        _ => (
            crate::troy_audit::local_smb::extract_smb_share_root(Path::new(path))
                .unwrap_or_else(|| PathBuf::from(path)),
            entry.has_active_session,
        ),
    };
    let lease = crate::troy_audit::local_smb::SmbLeaseContext {
        is_active_lease,
        share_root,
    };
    lease.ensure_accessible(Path::new(path), auth)
}

fn browse_local_or_smb_dir(path: &str) -> RemoteBrowseOutcome {
    let target = Path::new(path);
    let read_dir = match fs::read_dir(target) {
        Ok(rd) => rd,
        Err(err) => return RemoteBrowseOutcome::Error(err.to_string()),
    };
    let mut dirs = Vec::new();
    for item in read_dir.flatten() {
        let Ok(ft) = item.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let name = item.file_name().to_string_lossy().into_owned();
        let full_path = item.path().to_string_lossy().into_owned();
        dirs.push(RemoteDirEntry {
            name,
            full_path,
            is_dir: true,
        });
    }
    dirs.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| crate::file_picker::natural_cmp(&a.name, &b.name))
            .then_with(|| a.full_path.cmp(&b.full_path))
    });
    RemoteBrowseOutcome::Entries(dirs)
}


