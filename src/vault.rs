#[path = "vault_ui.rs"]
mod ui;
pub(crate) use ui::{factor_paths as transfer_factor_paths, transfer_factor_fields};
#[path = "vault_key_files.rs"]
mod key_files;
#[path = "vault_hardware.rs"]
mod hardware;
#[cfg(windows)]
pub(crate) use hardware::{run_helper as run_hardware_helper, HELPER_ARG as HARDWARE_HELPER_ARG};
#[path = "vault_clipboard.rs"]
mod clipboard;
#[path = "vault_keyring.rs"]
mod master_keyring;
use crate::{session::Session, storage};
use anyhow::{bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use eframe::egui::{self, Color32};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const FILE: &str = "credentials.vault.json";
const BACKUP_FILE: &str = "credentials.vault.bak";
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const VAULT_IO_ERROR: &str = "msg.6abad060af3bdcba";
const AAD: &[u8] = b"CodeBase/vault/v1/Argon2id-v19-m65536-t3-p1/XChaCha20Poly1305";





#[allow(unused_imports)]
pub use quasar_base::vault_types::{
    matches_host_pattern, named_credential_binding, named_credential_id, named_credential_key,
    CredentialField, CredentialSaveDraft, Credentials, NamedCredentialDeny, NamedCredentialMeta,
    VaultBridge, NAMED_CREDENTIAL_PREFIX, SSH_TOTP_SECRET_PREFIX,
};

#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct Record {
    key: String,
    label: String,
    credentials: Credentials,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

struct StoreRequest {
    record: Record,
    reply: mpsc::Sender<bool>,
}

#[derive(Clone)]
#[cfg_attr(test, derive(Serialize))]
struct SavedRecord {
    key: String,
    label: String,
    fields: Vec<CredentialField>,
    #[cfg_attr(test, serde(skip_serializing_if = "Option::is_none"))]
    hint: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct Contents {
    records: Vec<Record>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ssh_certificates: Vec<StoredCertificate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_certificate_cleanup: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct StoredCertificate {
    id: String,
    #[serde(serialize_with = "serialize_certificate_text", deserialize_with = "deserialize_certificate_text")]
    #[zeroize(skip)]
    openssh: Arc<CertificateText>,
}

#[derive(Zeroize, ZeroizeOnDrop)]
struct CertificateText {
    value: String,
    label: String,
}

impl StoredCertificate {
    fn display_name(&self) -> &str {
        if self.openssh.label.is_empty() { &self.id } else { &self.openssh.label }
    }

    fn openssh(&self) -> &str {
        &self.openssh.value
    }
}

fn serialize_certificate_text<S: serde::Serializer>(
    text: &Arc<CertificateText>,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&text.value)
}

fn deserialize_certificate_text<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Arc<CertificateText>, D::Error> {
    let value = String::deserialize(deserializer)?;
    let label = ssh_key::Certificate::from_openssh(&value)
        .map(|certificate| certificate.key_id().to_owned())
        .unwrap_or_default();
    Ok(Arc::new(CertificateText { value, label }))
}

fn read_ssh_certificate(path: &Path) -> Result<StoredCertificate> {
    const LIMIT: u64 = 64 * 1024;
    let read_error = crate::i18n::text("msg.8d87563eb5230b8f");
    let invalid = crate::i18n::text("msg.6c10bf2dab5f38e1");
    anyhow::ensure!(path.is_file(), read_error);
    let mut bytes = Zeroizing::new(Vec::new());
    storage::retry_fs_sharing(|| File::open(path))
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| anyhow::anyhow!(read_error))?;
    anyhow::ensure!(bytes.len() as u64 <= LIMIT, invalid);
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| anyhow::anyhow!(invalid))?
        .trim();
    anyhow::ensure!(!text.contains(['\r', '\n', '\0']), invalid);
    let certificate =
        ssh_key::Certificate::from_openssh(text).map_err(|_| anyhow::anyhow!(invalid))?;
    anyhow::ensure!(
        certificate.cert_type() == ssh_key::certificate::CertType::User,
        invalid
    );
    let openssh = certificate.to_openssh().map_err(|_| anyhow::anyhow!(invalid))?;
    Ok(StoredCertificate {
        id: format!("{:032x}", u128::from_le_bytes(random::<16>()?)),
        openssh: Arc::new(CertificateText { value: openssh, label: certificate.key_id().to_owned() }),
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    salt: Vec<u8>,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    slots: Vec<key_files::Slot>,
}

struct Unlocked {
    key: Zeroizing<[u8; 32]>,
    salt: Vec<u8>,
    contents: Contents,
    disk_sha256: Option<[u8; 32]>,
    touched: Instant,
    slots: Vec<key_files::Slot>,
    remembered: bool,
}

#[derive(Default)]
#[cfg_attr(test, derive(Serialize))]
enum VaultLocation {
    #[default]
    Unknown,
    Missing,
    Present,
    Unreadable(String),
}

#[derive(Default)]
#[cfg_attr(test, derive(Serialize))]
struct Snapshot {
    location: VaultLocation,
    unlocked: bool,
    entries: Vec<SavedRecord>,
    ssh_certificates: Vec<StoredCertificate>,
    pending_certificate_cleanup: bool,
    pending_factor_cleanup: bool,
    backup_available: bool,
    auto: bool,
    key_files: bool,
}

impl Snapshot {
    fn inspection_error(&self) -> &str {
        match &self.location {
            VaultLocation::Unreadable(error) => error,
            _ => "",
        }
    }
}

enum Command {
    Status,
    TryAutoUnlock,
    RefreshRemembered,
    Create(Zeroizing<String>, bool),
    Unlock(Zeroizing<String>, bool),
    UnlockWithFiles(Zeroizing<String>, Vec<PathBuf>, bool),
    UnlockWithFilesPin(Zeroizing<String>, Vec<PathBuf>, bool, Zeroizing<String>),
    VerifyConnectionTransfer {
        password: Zeroizing<String>,
        factors: Vec<PathBuf>,
        cancelled: Arc<AtomicBool>,
        reply: mpsc::Sender<bool>,
        repaint: egui::Context,
    },
    ChangeProtection {
        current: Zeroizing<String>,
        factors: Vec<PathBuf>,
        password: Zeroizing<String>,
        change: ProtectionChange,
    },
    Lock,
    Put(Record),
    PutExact(Record),
    PutNamed {
        record: Record,
        meta: NamedCredentialMeta,
    },
    UpdateHint {
        key: String,
        label: String,
        hint: Option<String>,
        named_meta: Option<NamedCredentialMeta>,
    },
    ReplaceKey {
        old_key: String,
        record: Record,
    },
    ClearField(String, CredentialField),
    MoveProfile(ProfileMove, mpsc::Sender<Result<bool>>),
    MigrateKey(KeyMigration),
    ImportSshCertificate(PathBuf, mpsc::Sender<Result<String>>),
    RemoveSshCertificate(String),
    RetryCertificateCleanup,
    RetryFactorCleanup,
    ForgetFactorCleanup,
    RestoreFromBackup,
    Remove(String),
    RemoveNamed(String),
    Get(String),
    GetSync(String, mpsc::Sender<Result<Credentials>>),
    CopyPassword(String, CredentialField),
    Remember(Option<(Zeroizing<String>, Vec<PathBuf>)>),
    SyncExternal,
}

#[derive(Clone)]
enum ProtectionChange {
    Rotate(Vec<PathBuf>),
    ReplaceFiles(key_files::Protection),
    PasswordOnly,
}

#[derive(Clone)]
enum DeleteRequest {
    Credential(String),
    Field(String, CredentialField),
    Certificate(String),
}

pub(crate) struct ProfileMove {
    pub old: String,
    pub new: String,
    pub label: String,
    pub shared_source_confirmed: bool,
}

#[derive(Clone)]
pub(crate) struct KeyMigration {
    pub old_key: String,
    pub new_key: String,
    pub new_label: String,
    pub clone_source: bool,
}

#[derive(Clone, Copy)]
enum FactorPathTarget {
    UnlockPrimary,
    UnlockSecond,
    RememberFirst,
    RememberSecond,
    CurrentFirst,
    CurrentSecond,
    OtherFirst,
    OtherSecond,
    NewPrimary,
    NewRecovery,
    NewExtra0,
    NewExtra1,
}

struct Message {
    generation: u64,
    command: Command,
    opening: Option<Arc<AtomicBool>>,
}
enum RetryWrite {
    Put(Record),
    PutNamed {
        record: Record,
        meta: NamedCredentialMeta,
    },
    UpdateHint {
        key: String,
        label: String,
        hint: Option<String>,
        named_meta: Option<NamedCredentialMeta>,
    },
    ReplaceKey {
        old_key: String,
        record: Record,
    },
}

#[derive(Clone)]
enum CommittedNamedMeta {
    Upsert {
        meta: NamedCredentialMeta,
        clear_rejected: bool,
    },
    Removed(String),
}

enum PendingRecordWrite {
    Standard(Record),
    Exact(Record),
    Named {
        record: Record,
        meta: NamedCredentialMeta,
    },
}

impl PendingRecordWrite {
    fn record_key(&self) -> &str {
        match self {
            Self::Standard(record) | Self::Exact(record) | Self::Named { record, .. } => {
                &record.key
            }
        }
    }

    fn record_mut(&mut self) -> &mut Record {
        match self {
            Self::Standard(record) | Self::Exact(record) | Self::Named { record, .. } => record,
        }
    }
}

enum PendingRemove {
    Standard(String),
    Named(String),
}

struct Response {
    generation: u64,
    snapshot: Snapshot,
    error: String,
    cleanup_warning: String,
    readout: Option<Readout>,
    written_record: Option<(String, String, Option<RetryWrite>)>,
    committed_named_meta: Option<CommittedNamedMeta>,
    cleared_certificate_refs: Vec<String>,
    preserve_remembered_for_factors: bool,
    mutated_vault: bool,
}

pub struct Retrieved {
    pub key: String,
    pub credentials: Credentials,
}

enum Readout {
    Credentials(Retrieved),
    Clipboard(Zeroizing<String>),
    Notice(&'static str),
    RememberedForFactors,
}

pub const NAMED_CREDENTIALS_META_FILE: &str = "named-credentials-meta.json";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum VaultTab {
    #[default]
    Standard,
    NamedCredentials,
}

pub fn parse_host_patterns(raw: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    for token in raw.split(|c| matches!(c, ',' | ';' | '\n' | '\r')) {
        let trimmed = token.trim();
        if !trimmed.is_empty() && !patterns.iter().any(|existing: &String| existing.eq_ignore_ascii_case(trimmed)) {
            patterns.push(trimmed.to_owned());
        }
    }
    patterns
}

pub fn load_named_credentials_meta() -> Result<Vec<NamedCredentialMeta>> {
    storage::load(NAMED_CREDENTIALS_META_FILE)
}

pub fn save_named_credentials_meta(items: &[NamedCredentialMeta]) -> Result<()> {
    storage::save(NAMED_CREDENTIALS_META_FILE, items)
}

fn stage_upsert_named_credentials_meta(meta: &NamedCredentialMeta) -> Result<Vec<NamedCredentialMeta>> {
    let mut items = load_named_credentials_meta()?;
    if let Some(existing) = items.iter_mut().find(|item| item.id == meta.id) {
        *existing = meta.clone();
    } else {
        items.push(meta.clone());
    }
    Ok(items)
}

fn stage_remove_named_credentials_meta(id: &str) -> Result<Option<Vec<NamedCredentialMeta>>> {
    let path = storage::path(NAMED_CREDENTIALS_META_FILE)?;
    if !path.exists() {
        return Ok(None);
    }
    let mut items = load_named_credentials_meta()?;
    let before = items.len();
    items.retain(|item| item.id != id);
    if items.len() == before {
        Ok(None)
    } else {
        Ok(Some(items))
    }
}

pub fn profile_key(profile: &Session) -> String {
    let bytes = serde_json::to_vec(&(&profile.host, profile.port, &profile.user, &profile.key))
        .unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn profile_label(profile: &Session) -> String {
    format!("{} · {}@{}:{}", profile.name, profile.user, profile.host, profile.port)
}

const SSH_TERMINAL_PASSWORD_PREFIX: &str = "ssh-term-pwd:";
const SSH_TERMINAL_PASSWORD_LABEL_SEP: &str = "  ·  ";

pub fn ssh_totp_key(profile: &Session) -> String {
    format!("{SSH_TOTP_SECRET_PREFIX}{}", profile_key(profile))
}

fn ssh_totp_label(profile: &Session) -> String {
    format!("TOTP{SSH_TERMINAL_PASSWORD_LABEL_SEP}{}", profile_label(profile))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SshTerminalPasswordEntry {
    pub key: String,
    pub hint: String,
}

pub(crate) fn ssh_terminal_password_prefix(profile: &Session) -> String {
    format!("{SSH_TERMINAL_PASSWORD_PREFIX}{}:", profile_key(profile))
}

pub(crate) fn ssh_terminal_password_key(profile: &Session, hint: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(hint.trim().as_bytes()));
    format!("{}{digest}", ssh_terminal_password_prefix(profile))
}

fn ssh_terminal_password_label(profile: &Session, hint: &str) -> String {
    format!("{}{SSH_TERMINAL_PASSWORD_LABEL_SEP}{}", hint.trim(), profile_label(profile))
}

fn ssh_terminal_password_hint<'a>(
    stored_hint: Option<&'a str>,
    label: &'a str,
    profile: Option<&Session>,
) -> &'a str {
    if let Some(hint) = stored_hint.filter(|hint| !hint.is_empty()) {
        return hint;
    }
    if let Some(profile) = profile {
        let suffix = format!("{SSH_TERMINAL_PASSWORD_LABEL_SEP}{}", profile_label(profile));
        if let Some(hint) = label.strip_suffix(&suffix) {
            return hint;
        }
    }
    label
        .rsplit_once(SSH_TERMINAL_PASSWORD_LABEL_SEP)
        .map_or(label, |(hint, _)| hint)
}

fn open_lock_file() -> Result<File> {
    let path = storage::path("credentials.vault.lock")?;
    (|| -> Result<File> {
        let directory = path.parent().context(crate::i18n::text("msg.74334ee333116f99"))?;
        std::fs::create_dir_all(directory)?;
        std::fs::read_dir(directory)?;
        Ok(storage::retry_fs_sharing(|| {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
        })?)
    })()
    .context(crate::i18n::text(VAULT_IO_ERROR))
}

fn file_lock() -> Result<File> {
    let file = open_lock_file()?;
    storage::lock_exclusive_with_timeout(&file, Duration::from_secs(2))
        .context(crate::i18n::text("msg.80efbbe4313d6175"))?;
    Ok(file)
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.611a671412c4195d")))?;
    Ok(bytes)
}

fn derive(password: &str, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(65_536, 3, 1, Some(32))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0; 32]);
    argon.hash_password_into(password.as_bytes(), salt, &mut key[..])?;
    Ok(key)
}

fn encrypt(key: &[u8], salt: &[u8], contents: &Contents) -> Result<Envelope> {
    encrypt_with_slots(key, salt, contents, &[])
}

fn estimate_contents_json_capacity(contents: &Contents) -> usize {
    let mut estimated: usize = 64;
    for record in &contents.records {
        estimated = estimated.saturating_add(160);
        estimated = estimated.saturating_add(record.key.len().saturating_mul(2));
        estimated = estimated.saturating_add(record.label.len().saturating_mul(2));
        estimated = estimated.saturating_add(record.credentials.password.len().saturating_mul(2));
        estimated = estimated.saturating_add(record.credentials.passphrase.len().saturating_mul(2));
        estimated = estimated.saturating_add(record.credentials.gateway_password.len().saturating_mul(2));
        if let Some(hint) = &record.hint {
            estimated = estimated.saturating_add(16).saturating_add(hint.len().saturating_mul(2));
        }
    }
    for cert in &contents.ssh_certificates {
        estimated = estimated.saturating_add(64);
        estimated = estimated.saturating_add(cert.id.len().saturating_mul(2));
        estimated = estimated.saturating_add(cert.openssh.value.len().saturating_mul(2));
    }
    for pending in &contents.pending_certificate_cleanup {
        estimated = estimated.saturating_add(8).saturating_add(pending.len().saturating_mul(2));
    }
    estimated.clamp(256, (MAX_BYTES / 8) as usize + 1024)
}

fn serialize_contents_zeroizing(contents: &Contents) -> Result<Zeroizing<Vec<u8>>> {
    let estimated = estimate_contents_json_capacity(contents);
    let mut buf = Zeroizing::new(Vec::with_capacity(estimated));
    serde_json::to_writer(&mut *buf, contents)?;
    Ok(buf)
}

fn encrypt_with_slots(key: &[u8], salt: &[u8], contents: &Contents, slots: &[key_files::Slot]) -> Result<Envelope> {
    let plaintext = serialize_contents_zeroizing(contents)?;
    if plaintext.len() as u64 > MAX_BYTES / 8 {
        bail!(crate::i18n::text("msg.09c9b225ac5bd861"));
    }
    let nonce = random::<24>()?;
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.88996ed88aa8b547")))?;
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &plaintext,
                aad: if slots.is_empty() { AAD } else { key_files::DATA_AAD },
            },
        )
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.3411502266bef78f")))?;
    Ok(Envelope {
        version: if slots.is_empty() { 1 } else { 2 },
        salt: salt.to_vec(),
        nonce: nonce.to_vec(),
        ciphertext,
        slots: slots.to_vec(),
    })
}



fn read_envelope_with_hash() -> Result<(Envelope, [u8; 32])> {
    let path = storage::path(FILE)?;
    let file = storage::retry_fs_sharing(|| File::open(&path))
        .context(crate::i18n::text(VAULT_IO_ERROR))?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .context(crate::i18n::text(VAULT_IO_ERROR))?;
    if bytes.len() as u64 > MAX_BYTES {
        bail!(crate::i18n::text("msg.87c1f75f6d0bf4b8"));
    }
    let hash: [u8; 32] = Sha256::digest(&bytes).into();
    let parsed: Envelope =
        serde_json::from_slice(&bytes).context(crate::i18n::text("msg.3a7f3a151a83b58c"))?;
    validate_envelope(&parsed)?;
    Ok((parsed, hash))
}

#[derive(Debug)]
struct VaultAuthenticationFailed;

impl std::fmt::Display for VaultAuthenticationFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text("msg.8d053bb498c4e234"))
    }
}

impl std::error::Error for VaultAuthenticationFailed {}

fn decrypt_contents(key: &[u8; 32], envelope: &Envelope) -> Result<Contents> {
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..])
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.b7bc969f767173cd")))?;
    let plaintext = Zeroizing::new(
        cipher
            .decrypt(
                XNonce::from_slice(&envelope.nonce),
                Payload {
                    msg: &envelope.ciphertext,
                    aad: if envelope.version == 1 {
                        AAD
                    } else {
                        key_files::DATA_AAD
                    },
                },
            )
            .map_err(|_| VaultAuthenticationFailed)?,
    );
    serde_json::from_slice(&plaintext).context(crate::i18n::text("msg.2a407cf5210f12b6"))
}

fn read_envelope_json(path: &Path) -> Result<Envelope> {
    let file = storage::retry_fs_sharing(|| File::open(path))
        .context(crate::i18n::text(VAULT_IO_ERROR))?;
    read_envelope_from(file, &mut false)
}

fn read_envelope_from(file: File, key_files: &mut bool) -> Result<Envelope> {
    let mut bytes = Vec::new();
    let read = file.take(MAX_BYTES + 1).read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > MAX_BYTES {
        *key_files = v2_header(&bytes);
    }
    read.context(crate::i18n::text(VAULT_IO_ERROR))?;
    if bytes.len() as u64 > MAX_BYTES {
        bail!(crate::i18n::text("msg.87c1f75f6d0bf4b8"));
    }
    let parsed: serde_json::Result<Envelope> = serde_json::from_slice(&bytes);
    *key_files = match &parsed {
        Ok(envelope) => envelope.version == 2,
        Err(_) => v2_header(&bytes),
    };
    parsed.context(crate::i18n::text("msg.3a7f3a151a83b58c"))
}

fn v2_header(bytes: &[u8]) -> bool {
    use serde::de::{IgnoredAny, MapAccess, Visitor};
    use serde::Deserializer as _;

    struct Version<'a>(&'a mut bool);
    impl<'de> Visitor<'de> for Version<'_> {
        type Value = ();

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("vault envelope")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut fields: M) -> std::result::Result<(), M::Error> {
            while let Some(name) = fields.next_key::<String>()? {
                if name == "version" {
                    *self.0 = fields.next_value::<u32>()? == 2;
                    return Ok(());
                }
                fields.next_value::<IgnoredAny>()?;
            }
            Ok(())
        }
    }

    let mut v2 = false;
    let _ = serde_json::Deserializer::from_slice(bytes).deserialize_map(Version(&mut v2));
    v2
}

fn validate_envelope(envelope: &Envelope) -> Result<()> {
    if !matches!(envelope.version, 1 | 2) {
        bail!(crate::i18n::text("msg.74fb1b30508bdb83"));
    }
    if envelope.salt.len() != 16 || envelope.nonce.len() != 24 || envelope.ciphertext.len() < 16 {
        bail!(crate::i18n::text("msg.b8523fe75e2a1eeb"));
    }
    if (envelope.version == 1 && !envelope.slots.is_empty())
        || (envelope.version == 2 && (envelope.slots.len() != 2 || envelope.slots.iter().any(|slot| !slot.valid())))
    {
        bail!(crate::i18n::text("msg.b8523fe75e2a1eeb"));
    }
    Ok(())
}

fn save_envelope(envelope: &Envelope) -> Result<[u8; 32]> {
    save_envelope_cancellable(envelope, &|| Ok(()))
}

fn save_envelope_cancellable(
    envelope: &Envelope,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<[u8; 32]> {
    check_cancelled()?;
    key_files::restore_pending_envelope()?;
    write_envelope(envelope, false, check_cancelled)
}

fn write_backup_if_valid(live: &Path) {
    let Ok(file) = storage::retry_fs_sharing(|| File::open(live)) else {
        return;
    };
    let mut existing = Vec::new();
    if file.take(MAX_BYTES + 1).read_to_end(&mut existing).is_err() {
        return;
    }
    if existing.len() as u64 > MAX_BYTES {
        return;
    }
    let Ok(parsed) = serde_json::from_slice::<Envelope>(&existing) else {
        return;
    };
    if validate_envelope(&parsed).is_err() {
        return;
    }
    if let Ok(backup_path) = storage::path(BACKUP_FILE) {
        let _ = storage::write_atomic(&backup_path, &existing, false, || Ok(()));
    }
}

fn write_envelope(
    envelope: &Envelope,
    exclusive: bool,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<[u8; 32]> {
    let bytes = serde_json::to_vec(envelope)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        crate::i18n::text("msg.87c1f75f6d0bf4b8")
    );
    let hash: [u8; 32] = Sha256::digest(&bytes).into();
    let live = storage::path(FILE)?;
    if !exclusive {
        write_backup_if_valid(&live);
    }
    storage::write_atomic(&live, &bytes, exclusive, before_commit)?;
    Ok(hash)
}

fn restore_from_backup() -> Result<()> {
    let _lock = file_lock()?;
    let backup_path = storage::path(BACKUP_FILE)?;
    let mut bytes = Vec::new();
    storage::retry_fs_sharing(|| File::open(&backup_path))
        .context(crate::i18n::text(VAULT_IO_ERROR))?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .context(crate::i18n::text(VAULT_IO_ERROR))?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        crate::i18n::text("msg.87c1f75f6d0bf4b8")
    );
    let parsed: Envelope =
        serde_json::from_slice(&bytes).context(crate::i18n::text("msg.3a7f3a151a83b58c"))?;
    validate_envelope(&parsed)?;
    let rollback = storage::path("credentials.vault.rollback")?;
    if rollback.try_exists().unwrap_or(false) {
        let mut quarantined = false;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        for attempt in 0..16u32 {
            let suffix = if attempt == 0 {
                format!("credentials.vault.rollback.corrupt-{stamp}")
            } else {
                format!("credentials.vault.rollback.corrupt-{stamp}-{attempt}")
            };
            let corrupt_path = storage::path(&suffix)?;
            if !corrupt_path.try_exists().unwrap_or(true) {
                if storage::retry_fs_sharing(|| std::fs::rename(&rollback, &corrupt_path)).is_ok() {
                    quarantined = true;
                }
                break;
            }
        }
        if !quarantined {
            let _ = std::fs::remove_file(&rollback);
        }
        anyhow::ensure!(
            !rollback.try_exists().unwrap_or(true),
            crate::i18n::text(VAULT_IO_ERROR)
        );
    }
    let live = storage::path(FILE)?;
    if live.try_exists().unwrap_or(false) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        for attempt in 0..16u32 {
            let suffix = if attempt == 0 {
                format!("credentials.vault.corrupt-{stamp}")
            } else {
                format!("credentials.vault.corrupt-{stamp}-{attempt}")
            };
            let corrupt_path = storage::path(&suffix)?;
            if !corrupt_path.try_exists().unwrap_or(true) {
                let _ = storage::retry_fs_sharing(|| std::fs::rename(&live, &corrupt_path));
                break;
            }
        }
    }
    storage::write_atomic(&live, &bytes, false, || Ok(()))?;
    Ok(())
}

pub(crate) fn export_encrypted_vault_with_named_meta(
) -> Result<(Option<Vec<u8>>, Vec<NamedCredentialMeta>)> {
    let _lock = file_lock()?;
    key_files::restore_pending_envelope()?;
    let live = storage::path(FILE)?;
    let file = match storage::retry_fs_sharing(|| File::open(&live)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((None, Vec::new()))
        }
        Err(error) => return Err(error).context(crate::i18n::text(VAULT_IO_ERROR)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .context(crate::i18n::text(VAULT_IO_ERROR))?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        crate::i18n::text("msg.87c1f75f6d0bf4b8")
    );
    let parsed: Envelope =
        serde_json::from_slice(&bytes).context(crate::i18n::text("msg.3a7f3a151a83b58c"))?;
    validate_envelope(&parsed)?;
    let mut named_meta = Vec::new();
    for item in load_named_credentials_meta()? {
        let normalized = item.normalized();
        if !normalized.id.is_empty()
            && !normalized.label.is_empty()
            && !normalized.host_patterns.is_empty()
            && !named_meta
                .iter()
                .any(|existing: &NamedCredentialMeta| existing.id == normalized.id)
        {
            named_meta.push(normalized);
        }
    }
    Ok((Some(bytes), named_meta))
}

pub(crate) fn validate_restored_named_credentials_meta(
    named_meta: &[NamedCredentialMeta],
) -> Result<Vec<NamedCredentialMeta>> {
    anyhow::ensure!(
        named_meta.len() <= 10_000,
        crate::i18n::text("msg.3a7f3a151a83b58c")
    );
    let mut seen = std::collections::HashSet::new();
    let mut normalized_items = Vec::with_capacity(named_meta.len());
    for item in named_meta {
        let norm = item.normalized();
        anyhow::ensure!(
            !norm.id.is_empty()
                && norm.id.len() <= 128
                && !norm.id.chars().any(char::is_control)
                && !norm.label.is_empty()
                && norm.label.len() <= 256
                && !norm.label.chars().any(char::is_control)
                && norm.username.len() <= 256
                && !norm.username.chars().any(char::is_control)
                && !norm.host_patterns.is_empty()
                && norm.host_patterns.len() <= 128
                && norm
                    .host_patterns
                    .iter()
                    .all(|p| !p.is_empty() && p.len() <= 512 && !p.chars().any(char::is_control)),
            crate::i18n::text("msg.3a7f3a151a83b58c")
        );
        anyhow::ensure!(
            seen.insert(norm.id.clone()),
            crate::i18n::text("msg.3a7f3a151a83b58c")
        );
        normalized_items.push(norm);
    }
    Ok(normalized_items)
}

pub(crate) fn import_encrypted_vault_with_named_meta(
    bytes: &[u8],
    named_meta: &[NamedCredentialMeta],
) -> Result<bool> {
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        crate::i18n::text("msg.87c1f75f6d0bf4b8")
    );
    let parsed: Envelope =
        serde_json::from_slice(bytes).context(crate::i18n::text("msg.3a7f3a151a83b58c"))?;
    validate_envelope(&parsed)?;
    let validated_meta = validate_restored_named_credentials_meta(named_meta)?;
    let _lock = file_lock()?;
    key_files::restore_pending_envelope()?;
    let live = storage::path(FILE)?;
    if live.try_exists()? {
        return Ok(false);
    }
    storage::write_atomic(&live, bytes, true, || Ok(()))?;
    if !validated_meta.is_empty() {
        save_named_credentials_meta(&validated_meta)?;
    }
    Ok(true)
}

pub(crate) fn migrate_keyring_for_directory(old_dir: &Path, new_dir: &Path) {
    master_keyring::migrate_directory(old_dir, new_dir);
}





fn open_cancellable(
    password: &str,
    create: bool,
    key_files: &[PathBuf],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Unlocked> {
    open_cancellable_with_pin(password, create, key_files, None, check_cancelled)
}

fn open_cancellable_with_pin(
    password: &str,
    create: bool,
    key_files: &[PathBuf],
    pin: Option<&Zeroizing<String>>,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Unlocked> {
    check_cancelled()?;
    if password.is_empty() {
        bail!(crate::i18n::text("msg.71bab099884dc06d"));
    }
    if create {
        {
            let _lock = file_lock()?;
            key_files::restore_pending_envelope()?;
            if storage::path(FILE)?.try_exists()? {
                bail!(crate::i18n::text("msg.163030c8c607b05a"));
            }
        }
        if password.is_empty() {
            bail!(crate::i18n::text("msg.71bab099884dc06d"));
        }
        let salt = random::<16>()?.to_vec();
        let key = derive(password, &salt)?;
        
        let contents = Contents::default();
        let envelope = encrypt(&key[..], &salt, &contents)?;
        check_cancelled()?;
        let hash = {
            let _lock = file_lock()?;
            key_files::restore_pending_envelope()?;
            if storage::path(FILE)?.try_exists()? {
                bail!(crate::i18n::text("msg.163030c8c607b05a"));
            }
            write_envelope(&envelope, true, check_cancelled)?
        };
        check_cancelled()?;
        return Ok(Unlocked {
            key,
            salt,
            contents,
            disk_sha256: Some(hash),
            touched: Instant::now(),
            slots: Vec::new(),
            remembered: false,
        });
    }
    let (envelope, hash) = {
        let _lock = file_lock()?;
        key_files::restore_pending_envelope()?;
        read_envelope_with_hash()?
    };
    unlock_envelope_with_pin(password, key_files, pin, envelope, hash, check_cancelled)
}

fn unlock_envelope(
    password: &str,
    key_files: &[PathBuf],
    envelope: Envelope,
    hash: [u8; 32],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Unlocked> {
    unlock_envelope_with_pin(password, key_files, None, envelope, hash, check_cancelled)
}

fn unlock_envelope_with_pin(
    password: &str,
    key_files: &[PathBuf],
    pin: Option<&Zeroizing<String>>,
    envelope: Envelope,
    hash: [u8; 32],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Unlocked> {
    let key = if envelope.version == 2 {
        let factor = key_files::read_factors_cancellable_with_pin(key_files, pin, check_cancelled)?;
        check_cancelled()?;
        key_files::unlock(&envelope.slots, password, &factor)?
    } else {
        derive(password, &envelope.salt)?
    };
    
    check_cancelled()?;
    let contents = decrypt_contents(&key, &envelope)?;
    if let Ok(_lock) = file_lock() {
        let _ = key_files::finish_cleanup(&key);
    }
    Ok(Unlocked {
        key,
        salt: envelope.salt,
        contents,
        disk_sha256: Some(hash),
        touched: Instant::now(),
        slots: envelope.slots,
        remembered: false,
    })
}

fn verify_transfer_password(
    unlocked: &Unlocked,
    password: &str,
    factors: &[PathBuf],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<()> {
    anyhow::ensure!(!password.is_empty(), VaultAuthenticationFailed);
    if unlocked.slots.is_empty() {
        let key = derive(password, &unlocked.salt)?;
        anyhow::ensure!(
            bool::from(key[..].ct_eq(&unlocked.key[..])),
            VaultAuthenticationFailed
        );
    } else {
        let factor = key_files::read_factors_cancellable(factors, check_cancelled)?;
        key_files::verify_slot(unlocked, password, &factor)?;
    }
    check_cancelled()
}

fn forget_auto() {
    crate::system_store::forget();
}

fn refresh_remembered(unlocked: &mut Unlocked) {
    if let Ok(present) = master_keyring::entry().and_then(|entry| master_keyring::exists(&entry)) {
        unlocked.remembered = present;
    }
}

fn save_remembered(unlocked: &mut Unlocked, password: &str) -> Result<()> {
    save_remembered_to(unlocked, password, None)
}

fn save_remembered_to(
    unlocked: &mut Unlocked,
    password: &str,
    entry: Option<&keyring::Entry>,
) -> Result<()> {
    let owned;
    let entry = match entry {
        Some(entry) => entry,
        None => {
            owned = master_keyring::entry()?;
            &owned
        }
    };
    master_keyring::save(entry, password)?;
    unlocked.remembered = true;
    Ok(())
}

fn try_saved_password(
    entry: &keyring::Entry,
    envelope: Envelope,
    hash: [u8; 32],
    check_cancelled: &impl Fn() -> Result<()>,
    still_current: &impl Fn() -> bool,
) -> Result<(Option<Unlocked>, Option<Readout>)> {
    let Some(password) = master_keyring::read(entry)? else {
        return Ok((None, None));
    };
    check_cancelled()?;
    if password.is_empty() {
        master_keyring::delete(entry)?;
        return Ok((None, None));
    }
    if envelope.version == 2 {
        return Ok((None, Some(Readout::RememberedForFactors)));
    }
    match unlock_envelope(&password, &[], envelope, hash, check_cancelled) {
        Ok(mut unlocked) => {
            if !still_current() {
                let refreshed = file_lock()
                    .and_then(|_lock| refresh_unlocked_from_disk(&mut unlocked))
                    .is_ok();
                if !refreshed {
                    return Ok((None, None));
                }
            }
            unlocked.remembered = true;
            Ok((Some(unlocked), None))
        }
        Err(error) if error.is::<VaultAuthenticationFailed>() => {
            check_cancelled()?;
            if still_current()
                && master_keyring::read(entry)?
                    .is_some_and(|saved| bool::from(saved.as_bytes().ct_eq(password.as_bytes())))
            {
                master_keyring::delete(entry)?;
            }
            Ok((None, None))
        }
        Err(error) => Err(error),
    }
}

fn unlock_manual(
    state: &mut Option<Unlocked>,
    password: Zeroizing<String>,
    create: bool,
    factors: &[PathBuf],
    remember: bool,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<()> {
    unlock_manual_with_entry_and_pin(
        state,
        password,
        create,
        factors,
        remember,
        None,
        None,
        check_cancelled,
    )
}

fn unlock_manual_with_pin(
    state: &mut Option<Unlocked>,
    password: Zeroizing<String>,
    create: bool,
    factors: &[PathBuf],
    remember: bool,
    pin: Option<&Zeroizing<String>>,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<()> {
    unlock_manual_with_entry_and_pin(
        state,
        password,
        create,
        factors,
        remember,
        None,
        pin,
        check_cancelled,
    )
}



fn unlock_manual_with_entry_and_pin(
    state: &mut Option<Unlocked>,
    password: Zeroizing<String>,
    create: bool,
    factors: &[PathBuf],
    remember: bool,
    saved_entry: Option<&keyring::Entry>,
    pin: Option<&Zeroizing<String>>,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<()> {
    let use_saved = !factors.is_empty() && password.is_empty();
    let password = if use_saved {
        let owned;
        let entry = match saved_entry {
            Some(entry) => entry,
            None => {
                owned = master_keyring::entry()?;
                &owned
            }
        };
        let saved = master_keyring::read(entry)?.ok_or(VaultAuthenticationFailed)?;
        if saved.is_empty() {
            let _ = master_keyring::delete(entry);
            return Err(anyhow::Error::new(VaultAuthenticationFailed));
        }
        saved
    } else {
        password
    };
    let mut unlocked = open_cancellable_with_pin(&password, create, factors, pin, check_cancelled)?;
    check_cancelled()?;
    if use_saved {
        unlocked.remembered = true;
    } else if !create && !remember {
        let owned = if saved_entry.is_none() {
            master_keyring::entry().ok()
        } else {
            None
        };
        if let Some(entry) = saved_entry.or(owned.as_ref()) {
            match master_keyring::read(entry) {
                Ok(Some(saved)) => {
                    if bool::from(saved.as_bytes().ct_eq(password.as_bytes())) {
                        unlocked.remembered = true;
                    } else if master_keyring::delete(entry).is_ok() {
                        unlocked.remembered = false;
                    } else {
                        unlocked.remembered = true;
                    }
                }
                Ok(None) => unlocked.remembered = false,
                Err(_) => {}
            }
        }
    }
    *state = Some(unlocked);
    let unlocked = state.as_mut().unwrap();
    if remember {
        check_cancelled()?;
        save_remembered_to(unlocked, &password, saved_entry)?;
        if check_cancelled().is_err() {
            if create {
                let owned = if saved_entry.is_none() {
                    master_keyring::entry().ok()
                } else {
                    None
                };
                if let Some(entry) = saved_entry.or(owned.as_ref()) {
                    let _ = master_keyring::delete(entry);
                }
            }
            check_cancelled()?;
        }
    } else if create {
        let owned = if saved_entry.is_none() {
            master_keyring::entry().ok()
        } else {
            None
        };
        if let Some(entry) = saved_entry.or(owned.as_ref()) {
            let _ = master_keyring::delete(entry);
        }
    }
    Ok(())
}

fn snapshot(state: &Option<Unlocked>) -> Snapshot {
    let mut key_files = state.as_ref().is_some_and(|s| !s.slots.is_empty());
    let inspection: Result<bool> = (|| {
        if state.is_some() {
            return Ok(true);
        }
        let _lock = file_lock()?;
        key_files::restore_pending_envelope()?;
        let live = storage::path(FILE)?;
        let file = match storage::retry_fs_sharing(|| File::open(&live)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error).context(crate::i18n::text(VAULT_IO_ERROR)),
        };
        let envelope = read_envelope_from(file, &mut key_files)?;
        validate_envelope(&envelope)?;
        Ok(true)
    })();
    let location = match inspection {
        Ok(false) => VaultLocation::Missing,
        Ok(true) => VaultLocation::Present,
        Err(error) => VaultLocation::Unreadable(format!("{error:#}")),
    };
    Snapshot {
        location,
        unlocked: state.is_some(),
        entries: state
            .as_ref()
            .map(|s| {
                s.contents
                    .records
                    .iter()
                    .map(|r| SavedRecord {
                        key: r.key.clone(),
                        label: r.label.clone(),
                        fields: CredentialField::ALL.into_iter()
                            .filter(|field| !field.value(&r.credentials).is_empty())
                            .collect(),
                        hint: r.hint.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        auto: state.as_ref().is_some_and(|unlocked| unlocked.remembered),
        key_files,
        pending_factor_cleanup: state.is_some() && key_files::cleanup_pending(),
        backup_available: is_valid_backup_available(),
        ssh_certificates: state
            .as_ref()
            .map(|s| s.contents.ssh_certificates.clone())
            .unwrap_or_default(),
        pending_certificate_cleanup: state.as_ref().is_some_and(|unlocked| {
            !unlocked.contents.pending_certificate_cleanup.is_empty()
        }),
    }
}



fn refresh_unlocked_from_disk(unlocked: &mut Unlocked) -> Result<bool> {
    let Some(known) = unlocked.disk_sha256 else {
        return Ok(false);
    };
    key_files::restore_pending_envelope()?;
    let (envelope, hash) = read_envelope_with_hash()?;
    if hash == known {
        return Ok(false);
    }
    let contents = decrypt_contents(&unlocked.key, &envelope)?;
    unlocked.contents = contents;
    unlocked.salt = envelope.salt;
    unlocked.slots = envelope.slots;
    unlocked.disk_sha256 = Some(hash);
    Ok(true)
}

fn is_valid_backup_available() -> bool {
    let Ok(path) = storage::path(BACKUP_FILE) else {
        return false;
    };
    if !path.is_file() {
        return false;
    }
    read_envelope_json(&path)
        .and_then(|envelope| validate_envelope(&envelope))
        .is_ok()
}

fn should_lock_on_refresh_error(error: &anyhow::Error) -> bool {
    let mut saw_io = false;
    let mut saw_not_found = false;
    for cause in error.chain() {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            saw_io = true;
            if io.kind() == std::io::ErrorKind::NotFound {
                saw_not_found = true;
            }
        }
    }
    !saw_io || saw_not_found
}

fn refresh_or_lock(state: &mut Option<Unlocked>) -> Result<&mut Unlocked> {
    if let Some(unlocked) = state.as_mut() {
        if let Err(error) = refresh_unlocked_from_disk(unlocked) {
            if should_lock_on_refresh_error(&error) {
                *state = None;
            }
            return Err(error);
        }
    }
    state
        .as_mut()
        .context(crate::i18n::text("msg.27ca27e9592bb3e2"))
}

fn import_ssh_certificate(
    state: &mut Option<Unlocked>,
    path: &Path,
    now: Instant,
) -> Result<String> {
    if state.is_none() {
        bail!(crate::i18n::text("msg.27ca27e9592bb3e2"));
    }
    let certificate = read_ssh_certificate(path)?;
    let _lock = file_lock()?;
    let unlocked = refresh_or_lock(state)?;
    let id = if let Some(existing) = unlocked
        .contents
        .ssh_certificates
        .iter()
        .find(|item| item.openssh() == certificate.openssh())
    {
        existing.id.clone()
    } else {
        let id = certificate.id.clone();
        let mut updated = unlocked.contents.clone();
        updated.ssh_certificates.push(certificate);
        commit_contents(unlocked, updated, now)?;
        id
    };
    unlocked.touched = now;
    Ok(id)
}

fn commit_contents(unlocked: &mut Unlocked, updated: Contents, now: Instant) -> Result<()> {
    let hash = save_envelope(&encrypt_with_slots(
        &unlocked.key[..],
        &unlocked.salt,
        &updated,
        &unlocked.slots,
    )?)?;
    unlocked.disk_sha256 = Some(hash);
    unlocked.contents = updated;
    unlocked.touched = now;
    Ok(())
}

fn move_profile_record(
    state: &mut Option<Unlocked>,
    transfer: ProfileMove,
    now: Instant,
) -> Result<bool> {
    if transfer.old == transfer.new {
        return Ok(false);
    }
    if state.is_none() {
        bail!(crate::i18n::text("msg.27ca27e9592bb3e2"));
    }
    crate::session::with_locked_profiles(|profiles| {
        let _lock = file_lock()?;
        let unlocked = refresh_or_lock(state)?;
        let old_term_prefix = format!("{SSH_TERMINAL_PASSWORD_PREFIX}{}:", transfer.old);
        let new_term_prefix = format!("{SSH_TERMINAL_PASSWORD_PREFIX}{}:", transfer.new);
        let old_totp_key = format!("{SSH_TOTP_SECRET_PREFIX}{}", transfer.old);
        let new_totp_key = format!("{SSH_TOTP_SECRET_PREFIX}{}", transfer.new);
        let primary_index = unlocked
            .contents
            .records
            .iter()
            .position(|record| record.key == transfer.old);
        let totp_index = unlocked
            .contents
            .records
            .iter()
            .position(|record| record.key == old_totp_key);
        let terminal_indices: Vec<usize> = unlocked
            .contents
            .records
            .iter()
            .enumerate()
            .filter_map(|(idx, record)| record.key.starts_with(&old_term_prefix).then_some(idx))
            .collect();
        if primary_index.is_none() && totp_index.is_none() && terminal_indices.is_empty() {
            return Ok(false);
        }
        if primary_index.is_some() {
            anyhow::ensure!(
                !unlocked
                    .contents
                    .records
                    .iter()
                    .any(|record| record.key == transfer.new),
                crate::i18n::text("msg.89c5bb4c31e14b1d")
            );
        }
        if totp_index.is_some() {
            anyhow::ensure!(
                !unlocked
                    .contents
                    .records
                    .iter()
                    .any(|record| record.key == new_totp_key),
                crate::i18n::text("msg.89c5bb4c31e14b1d")
            );
        }
        for &idx in &terminal_indices {
            let suffix = &unlocked.contents.records[idx].key[old_term_prefix.len()..];
            let new_key = format!("{new_term_prefix}{suffix}");
            anyhow::ensure!(
                !unlocked
                    .contents
                    .records
                    .iter()
                    .any(|record| record.key == new_key),
                crate::i18n::text("msg.89c5bb4c31e14b1d")
            );
        }
        anyhow::ensure!(
            profiles.iter().any(|profile| profile_key(profile) == transfer.new)
                && (transfer.shared_source_confirmed
                    || !profiles.iter().any(|profile| profile_key(profile) == transfer.old)),
            crate::i18n::text("msg.f52d0530446cda13")
        );
        let mut updated = unlocked.contents.clone();
        if let Some(index) = primary_index {
            updated.records[index].key = transfer.new.clone();
            updated.records[index].label = transfer.label.clone();
        }
        let mut cloned_extra = Vec::new();
        if let Some(index) = totp_index {
            let new_label = format!("TOTP{SSH_TERMINAL_PASSWORD_LABEL_SEP}{}", transfer.label);
            if transfer.shared_source_confirmed {
                let mut copy = updated.records[index].clone();
                copy.key = new_totp_key;
                copy.label = new_label;
                cloned_extra.push(copy);
            } else {
                updated.records[index].key = new_totp_key;
                updated.records[index].label = new_label;
            }
        }
        let mut cloned_terminal = cloned_extra;
        for idx in terminal_indices {
            let suffix = updated.records[idx].key[old_term_prefix.len()..].to_owned();
            let hint = ssh_terminal_password_hint(
                updated.records[idx].hint.as_deref(),
                &updated.records[idx].label,
                None,
            )
            .to_owned();
            let new_key = format!("{new_term_prefix}{suffix}");
            let new_label = format!("{hint}{SSH_TERMINAL_PASSWORD_LABEL_SEP}{}", transfer.label);
            if transfer.shared_source_confirmed {
                let mut copy = updated.records[idx].clone();
                copy.key = new_key;
                copy.label = new_label;
                copy.hint = Some(hint);
                cloned_terminal.push(copy);
            } else {
                updated.records[idx].key = new_key;
                updated.records[idx].label = new_label;
                updated.records[idx].hint = Some(hint);
            }
        }
        updated.records.extend(cloned_terminal);
        commit_contents(unlocked, updated, now)?;
        Ok(true)
    })
}

fn migrate_key_record(
    state: &mut Option<Unlocked>,
    migration: KeyMigration,
    now: Instant,
) -> Result<()> {
    if migration.old_key == migration.new_key || migration.old_key.is_empty() || migration.new_key.is_empty() {
        return Ok(());
    }
    let _lock = file_lock()?;
    let unlocked = refresh_or_lock(state)?;
    let Some(index) = unlocked
        .contents
        .records
        .iter()
        .position(|record| record.key == migration.old_key)
    else {
        return Ok(());
    };
    if unlocked
        .contents
        .records
        .iter()
        .any(|record| record.key == migration.new_key)
    {
        return Ok(());
    }
    let mut updated = unlocked.contents.clone();
    if migration.clone_source {
        let mut copy = updated.records[index].clone();
        copy.key = migration.new_key;
        copy.label = migration.new_label;
        updated.records.push(copy);
    } else {
        updated.records[index].key = migration.new_key;
        updated.records[index].label = migration.new_label;
    }
    commit_contents(unlocked, updated, now)
}

fn remove_ssh_certificate(state: &mut Option<Unlocked>, id: String, now: Instant) -> Result<()> {
    let _lock = file_lock()?;
    let unlocked = refresh_or_lock(state)?;
    let mut updated = unlocked.contents.clone();
    let count = updated.ssh_certificates.len();
    updated.ssh_certificates.retain(|certificate| certificate.id != id);
    anyhow::ensure!(updated.ssh_certificates.len() != count, crate::i18n::text("msg.6282324c263a0082"));
    updated.pending_certificate_cleanup.push(id);
    commit_contents(unlocked, updated, now)
}

fn finish_certificate_cleanup(
    state: &mut Option<Unlocked>,
    cleared: &mut Vec<String>,
    now: Instant,
) -> Result<()> {
    let removed = {
        let Some(unlocked) = state.as_ref() else {
            return Ok(());
        };
        unlocked.contents.pending_certificate_cleanup.clone()
    };
    if removed.is_empty() {
        return Ok(());
    }
    let original = crate::session::load()?;
    let mut updated = original.clone();
    crate::session::clear_vault_certificate_references(&mut updated, &removed);
    if original != updated {
        crate::session::save(&original, &updated)?;
    }
    let _lock = file_lock()?;
    let unlocked = refresh_or_lock(state)?;
    cleared.extend(removed.iter().cloned());
    let mut contents = unlocked.contents.clone();
    contents
        .pending_certificate_cleanup
        .retain(|id| !removed.contains(id));
    commit_contents(unlocked, contents, now)
}





fn execute_cancellable(
    state: &mut Option<Unlocked>,
    command: Command,
    now: Instant,
    opening: Option<&AtomicBool>,
    post_commit_warning: &mut String,
) -> Result<Option<Readout>> {
    let check_cancelled = || {
        anyhow::ensure!(
            !opening.is_some_and(|open| open.load(Ordering::Acquire)),
            crate::i18n::text("msg.8fbe9b75cbdfbfa6")
        );
        Ok(())
    };
    match command {
        Command::Status => {}
        Command::TryAutoUnlock => {
            if state.is_none() {
                let maybe_envelope = {
                    let _lock = file_lock()?;
                    key_files::restore_pending_envelope()?;
                    if !storage::path(FILE)?.try_exists()? {
                        None
                    } else {
                        Some(read_envelope_with_hash()?)
                    }
                };
                if let Some((envelope, hash)) = maybe_envelope {
                    if master_keyring::supported() {
                        let still_current = || {
                            file_lock()
                                .and_then(|_lock| read_envelope_with_hash())
                                .is_ok_and(|(_, current_hash)| current_hash == hash)
                        };
                        let result = master_keyring::entry().and_then(|entry| {
                            try_saved_password(
                                &entry,
                                envelope,
                                hash,
                                &check_cancelled,
                                &still_current,
                            )
                        });
                        match result {
                            Ok((opened, readout)) => {
                                check_cancelled()?;
                                *state = opened;
                                return Ok(readout);
                            }
                            Err(error) => {
                                check_cancelled()?;
                                return Err(error);
                            }
                        }
                    }
                }
            }
        }
        Command::RefreshRemembered => {
            if let Some(unlocked) = state.as_mut() {
                refresh_remembered(unlocked);
            }
        }
        Command::Create(password, remember) => {
            if state.is_some() {
                bail!(crate::i18n::text("msg.d739b11098ab34f6"));
            }
            unlock_manual(state, password, true, &[], remember, &check_cancelled)?;
        }
        Command::Unlock(password, remember) => {
            if state.is_some() {
                bail!(crate::i18n::text("msg.0693dcadf9ba3716"));
            }
            unlock_manual(state, password, false, &[], remember, &check_cancelled)?;
        }
        Command::UnlockWithFiles(password, paths, remember) => {
            anyhow::ensure!(state.is_none(), crate::i18n::text("msg.0693dcadf9ba3716"));
            unlock_manual(state, password, false, &paths, remember, &check_cancelled)?;
        }
        Command::UnlockWithFilesPin(password, paths, remember, pin) => {
            anyhow::ensure!(state.is_none(), crate::i18n::text("msg.0693dcadf9ba3716"));
            unlock_manual_with_pin(state, password, false, &paths, remember, Some(&pin), &check_cancelled)?;
        }
        Command::VerifyConnectionTransfer { password, factors, cancelled, reply, repaint } => {
            let check = || {
                anyhow::ensure!(!cancelled.load(Ordering::Acquire));
                Ok(())
            };
            let verified = (|| -> Result<Option<Unlocked>> {
                check()?;
                if let Some(unlocked) = state.as_ref() {
                    verify_transfer_password(unlocked, &password, &factors, &check)?;
                    Ok(None)
                } else {
                    open_cancellable(&password, false, &factors, &check).map(Some)
                }
            })();
            let accepted = match verified {
                Ok(opened) if check().is_ok() => {
                    if let Some(unlocked) = opened {
                        *state = Some(unlocked);
                    }
                    true
                }
                _ => false,
            };
            let _ = reply.send(accepted);
            repaint.request_repaint();
        }
        Command::ChangeProtection { current, factors, password, change } => {
            check_cancelled()?;
            let unlocked = state.as_ref().context(crate::i18n::text("msg.27ca27e9592bb3e2"))?;
            anyhow::ensure!(!password.is_empty(), crate::i18n::text("msg.71bab099884dc06d"));
            let notice = match change {
                ProtectionChange::Rotate(second) if !unlocked.slots.is_empty() => {
                    let slots = key_files::rewrap(unlocked, &current, &password, &factors, &second, &check_cancelled)?;
                    let _lock = file_lock()?;
                    let unlocked = refresh_or_lock(state)?;
                    let hash = save_envelope_cancellable(&encrypt_with_slots(
                        &unlocked.key[..], &unlocked.salt, &unlocked.contents, &slots,
                    )?, &check_cancelled)?;
                    unlocked.slots = slots;
                    unlocked.disk_sha256 = Some(hash);
                    unlocked.touched = now;
                    None
                }
                change => {
                    if unlocked.slots.is_empty() {
                        let current_key = derive(&current, &unlocked.salt)?;
                        anyhow::ensure!(
                            bool::from(current_key[..].ct_eq(&unlocked.key[..])),
                            crate::i18n::text("msg.8d053bb498c4e234")
                        );
                    } else {
                        let factor = key_files::read_factors_cancellable(&factors, &check_cancelled)?;
                        key_files::verify_slot(unlocked, &current, &factor)?;
                    }
                    match change {
                        ProtectionChange::ReplaceFiles(options) => {
                            key_files::protect(state, &password, options, &check_cancelled)?;
                            None
                        }
                        ProtectionChange::Rotate(_) | ProtectionChange::PasswordOnly => {
                            let salt = random::<16>()?.to_vec();
                            let key = derive(&password, &salt)?;
                            let _lock = file_lock()?;
                            let unlocked = refresh_or_lock(state)?;
                            key_files::restore_pending_envelope()?;
                            key_files::finish_cleanup_for_protection_change(&unlocked.key)?;
                            let hash = save_envelope_cancellable(&encrypt(&key[..], &salt, &unlocked.contents)?, &check_cancelled)?;
                            let downgraded = !unlocked.slots.is_empty();
                            unlocked.key = key;
                            unlocked.salt = salt;
                            unlocked.slots.clear();
                            unlocked.disk_sha256 = Some(hash);
                            unlocked.touched = now;
                            downgraded.then_some("msg.72549ab8362ed469")
                        }
                    }
                }
            };
            let unlocked = state.as_mut().unwrap();
            
            #[cfg(not(test))]
            let skip_refresh = false;
            if !skip_refresh {
                refresh_remembered(unlocked);
            }
            if unlocked.remembered {
                
                #[cfg(not(test))]
                let keyring_result = save_remembered(unlocked, &password);
                if let Err(error) = keyring_result {
                    if master_keyring::entry().and_then(|entry| master_keyring::delete(&entry)).is_ok() {
                        unlocked.remembered = false;
                    }
                    *post_commit_warning = crate::tr_format!(
                        "msg.40edec8be517960c",
                        error = format!("{error:#}")
                    );
                }
            }
            return Ok(notice.map(Readout::Notice));
        }
        Command::Remember(password) => {
            if let Some((password, factors)) = password {
                {
                    let _lock = file_lock()?;
                    refresh_or_lock(state)?;
                }
                let unlocked = state.as_mut().unwrap();
                verify_transfer_password(unlocked, &password, &factors, &check_cancelled)?;
                check_cancelled()?;
                save_remembered(unlocked, &password)?;
                if check_cancelled().is_err() {
                    if let Ok(entry) = master_keyring::entry() {
                        let _ = master_keyring::delete(&entry);
                    }
                    unlocked.remembered = false;
                    check_cancelled()?;
                }
            } else {
                let unlocked = state.as_mut().context(crate::i18n::text("msg.27ca27e9592bb3e2"))?;
                master_keyring::delete(&master_keyring::entry()?)?;
                unlocked.remembered = false;
            }
        }
        Command::Lock => *state = None,
        Command::SyncExternal => {
            if let Some(unlocked) = state.as_mut() {
                if let Ok(_lock) = file_lock() {
                    let mut last_err = None;
                    for attempt in 0..3 {
                        match refresh_unlocked_from_disk(unlocked) {
                            Ok(_) => {
                                last_err = None;
                                break;
                            }
                            Err(error) => {
                                let is_auth = error.is::<VaultAuthenticationFailed>();
                                last_err = Some(error);
                                if is_auth || attempt == 2 {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(50));
                            }
                        }
                    }
                    if let Some(error) = last_err {
                        if should_lock_on_refresh_error(&error) {
                            *state = None;
                        }
                        return Err(error);
                    }
                }
            }
        }
        Command::GetSync(ref key, ref reply) => {
            let result = (|| -> Result<Credentials> {
                let unlocked = state
                    .as_mut()
                    .context(crate::i18n::text("msg.27ca27e9592bb3e2"))?;
                let record = unlocked
                    .contents
                    .records
                    .iter()
                    .find(|r| r.key == *key)
                    .context(crate::i18n::text("msg.e2b4b9c7c464dfc1"))?;
                unlocked.touched = now;
                Ok(record.credentials.clone())
            })();
            let _ = reply.send(result);
            return Ok(None);
        }
        Command::Get(ref key) | Command::CopyPassword(ref key, _) => {
            let unlocked = state
                .as_mut()
                .context(crate::i18n::text("msg.27ca27e9592bb3e2"))?;
            let record = unlocked
                .contents
                .records
                .iter()
                .find(|r| r.key == *key)
                .context(crate::i18n::text("msg.e2b4b9c7c464dfc1"))?;
            let readout = match command {
                Command::CopyPassword(_, field) => {
                    Readout::Clipboard(Zeroizing::new(field.value(&record.credentials).to_owned()))
                }
                _ => Readout::Credentials(Retrieved {
                    key: key.clone(),
                    credentials: record.credentials.clone(),
                }),
            };

            unlocked.touched = now;
            return Ok(Some(readout));
        }
        Command::ImportSshCertificate(path, reply) => {
            let _ = reply.send(import_ssh_certificate(state, &path, now));
        }
        Command::MoveProfile(transfer, reply) => {
            let result = move_profile_record(state, transfer, now);
            let _ = reply.send(result);
        }
        Command::MigrateKey(migration) => {
            migrate_key_record(state, migration, now)?;
        }
        Command::RemoveSshCertificate(id) => {
            remove_ssh_certificate(state, id, now)?;
        }
        Command::RetryCertificateCleanup => {}
        Command::RetryFactorCleanup => {
            let unlocked = state.as_ref().context(crate::i18n::text("msg.27ca27e9592bb3e2"))?;
            let _lock = file_lock()?;
            key_files::restore_pending_envelope()?;
            key_files::finish_cleanup(&unlocked.key)?;
        }
        Command::ForgetFactorCleanup => {
            let unlocked = state.as_ref().context(crate::i18n::text("msg.27ca27e9592bb3e2"))?;
            let _lock = file_lock()?;
            key_files::restore_pending_envelope()?;
            key_files::forget_cleanup(&unlocked.key)?;
        }
        Command::RestoreFromBackup => {
            anyhow::ensure!(state.is_none(), crate::i18n::text("msg.0693dcadf9ba3716"));
            restore_from_backup()?;
            return Ok(Some(Readout::Notice("msg.df6b415e82362e3c")));
        }
        Command::Put(mut record) => {
            anyhow::ensure!(
                !record.credentials.is_empty(),
                crate::i18n::text("msg.be329b6b77ef08fe")
            );
            let _lock = file_lock()?;
            let unlocked = refresh_or_lock(state)?;
            let mut updated = unlocked.contents.clone();
            if let Some(stored) = updated.records.iter_mut().find(|r| r.key == record.key) {
                if !record.label.is_empty() && named_credential_id(&record.key).is_none() {
                    std::mem::swap(&mut stored.label, &mut record.label);
                }
                if record.hint.is_some() {
                    stored.hint = record.hint.take();
                }
                stored.credentials.merge_from(&mut record.credentials);
            } else {
                updated.records.push(record);
            }
            commit_contents(unlocked, updated, now)?;
        }
        Command::PutExact(mut record) => {
            anyhow::ensure!(
                !record.credentials.is_empty(),
                crate::i18n::text("msg.be329b6b77ef08fe")
            );
            let _lock = file_lock()?;
            let unlocked = refresh_or_lock(state)?;
            let mut updated = unlocked.contents.clone();
            if let Some(stored) = updated.records.iter_mut().find(|r| r.key == record.key) {
                if !record.label.is_empty() {
                    std::mem::swap(&mut stored.label, &mut record.label);
                }
                if record.hint.is_some() {
                    stored.hint = record.hint.take();
                }
                stored.credentials.zeroize();
                std::mem::swap(&mut stored.credentials, &mut record.credentials);
            } else {
                updated.records.push(record);
            }
            commit_contents(unlocked, updated, now)?;
        }
        Command::PutNamed { mut record, meta } => {
            anyhow::ensure!(
                !record.credentials.is_empty(),
                crate::i18n::text("msg.be329b6b77ef08fe")
            );
            let _lock = file_lock()?;
            let unlocked = refresh_or_lock(state)?;
            let staged_meta = stage_upsert_named_credentials_meta(&meta)?;
            let mut updated = unlocked.contents.clone();
            if let Some(stored) = updated.records.iter_mut().find(|r| r.key == record.key) {
                std::mem::swap(&mut stored.label, &mut record.label);
                if record.hint.is_some() {
                    stored.hint = record.hint.take();
                }
                stored.credentials.merge_from(&mut record.credentials);
            } else {
                updated.records.push(record);
            }
            commit_contents(unlocked, updated, now)?;
            save_named_credentials_meta(&staged_meta)?;
        }
        Command::UpdateHint {
            key,
            label,
            hint,
            named_meta,
        } => {
            let _lock = file_lock()?;
            let unlocked = refresh_or_lock(state)?;
            let staged_meta = match &named_meta {
                Some(meta) => Some(stage_upsert_named_credentials_meta(meta)?),
                None => None,
            };
            let mut updated = unlocked.contents.clone();
            let stored = updated
                .records
                .iter_mut()
                .find(|r| r.key == key)
                .context(crate::i18n::text("msg.e2b4b9c7c464dfc1"))?;
            stored.label = label;
            stored.hint = hint;
            commit_contents(unlocked, updated, now)?;
            if let Some(items) = &staged_meta {
                save_named_credentials_meta(items)?;
            }
        }
        Command::ReplaceKey {
            old_key,
            mut record,
        } => {
            anyhow::ensure!(
                !record.credentials.is_empty(),
                crate::i18n::text("msg.be329b6b77ef08fe")
            );
            let _lock = file_lock()?;
            let unlocked = refresh_or_lock(state)?;
            let mut updated = unlocked.contents.clone();
            if old_key != record.key {
                updated.records.retain(|r| r.key != old_key);
            }
            if let Some(stored) = updated.records.iter_mut().find(|r| r.key == record.key) {
                std::mem::swap(&mut stored.label, &mut record.label);
                if record.hint.is_some() {
                    stored.hint = record.hint.take();
                }
                stored.credentials.merge_from(&mut record.credentials);
            } else {
                updated.records.push(record);
            }
            commit_contents(unlocked, updated, now)?;
        }
        Command::ClearField(key, field) => {
            let _lock = file_lock()?;
            let unlocked = refresh_or_lock(state)?;
            let mut updated = unlocked.contents.clone();
            if let Some(index) = updated.records.iter().position(|record| record.key == key) {
                let credentials = &mut updated.records[index].credentials;
                if !field.value(credentials).is_empty() {
                    field.clear(credentials);
                    if credentials.is_empty() {
                        updated.records.remove(index);
                    }
                    commit_contents(unlocked, updated, now)?;
                }
            }
        }
        Command::Remove(key) => {
            let _lock = file_lock()?;
            let unlocked = refresh_or_lock(state)?;
            let mut updated = unlocked.contents.clone();
            updated.records.retain(|r| r.key != key);
            commit_contents(unlocked, updated, now)?;
        }
        Command::RemoveNamed(id) => {
            let _lock = file_lock()?;
            let unlocked = refresh_or_lock(state)?;
            let staged_meta = stage_remove_named_credentials_meta(&id)?;
            let key = named_credential_key(&id);
            let mut updated = unlocked.contents.clone();
            updated.records.retain(|r| r.key != key);
            commit_contents(unlocked, updated, now)?;
            if let Some(items) = &staged_meta {
                save_named_credentials_meta(items)?;
            }
        }
    }
    Ok(None)
}

#[cfg(all(windows, not(test)))]
pub(crate) fn run_clipboard_probe(report: &std::path::Path) -> anyhow::Result<()> {
    clipboard::probe(report)
}

pub struct Manager {
    pub visible: bool,
    focus_password: bool,
    requests: Option<SyncSender<Message>>,
    worker: Option<thread::JoinHandle<()>>,
    responses: Receiver<Response>,
    generation: u64,
    state: Snapshot,
    busy: bool,
    locking: bool,
    worker_dead: bool,
    error: String,
    master: String,
    confirmation: String,
    current_master: Zeroizing<String>,
    current_factors: [String; 2],
    other_factors: [String; 2],
    new_master: String,
    new_confirmation: String,
    key_file_input: String,
    second_share_input: String,
    smartcard_pin: Zeroizing<String>,
    new_key_file: String,
    recovery_file: String,
    extra_recovery_files: [String; 2],
    threshold_recovery: bool,
    hardware_provider: Option<hardware::Provider>,
    hardware_key: String,
    credentials: Credentials,
    selected_profile: Option<String>,
    cleared_certificate_refs: Vec<String>,
    delete: Option<DeleteRequest>,
    record_edit: Option<(String, String, CredentialField, Zeroizing<String>)>,
    record_save_confirm: bool,
    protect_confirmation: Option<ProtectionChange>,
    forget_cleanup_confirm: bool,
    restore_backup_confirm: bool,
    key_migration_prompt: Option<KeyMigration>,
    queued_migration_prompts: std::collections::VecDeque<KeyMigration>,
    pending_key_migrations: std::collections::VecDeque<KeyMigration>,
    factor_picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        FactorPathTarget,
    )>,
    notice: Option<&'static str>,
    copy_pending: Option<String>,
    copy_ready: Option<Zeroizing<String>>,
    clipboard: clipboard::Clipboard,
    remember_on_unlock: bool,
    allow_auto_unlock: bool,
    auto_unlock_checked: bool,
    auto_unlock_pending: bool,
    remembered_for_factors: bool,
    remember_password: Option<Zeroizing<String>>,
    focus_remember_password: bool,
    remember_factors: [String; 2],
    settings_checked: bool,
    keep_open_on_unlock: bool,
    cancellation_epoch: u64,
    unlock_epoch: u64,
    vault_revision: u64,
    ignored_get_generation: Option<u64>,
    opening: Option<Arc<AtomicBool>>,
    change_protection_cancel: Option<Arc<AtomicBool>>,
    lock_requested: Arc<AtomicBool>,
    sync_external_pending: bool,
    pending_records: std::collections::VecDeque<PendingRecordWrite>,
    pending_hint_updates: std::collections::VecDeque<(String, String, Option<String>, Option<NamedCredentialMeta>)>,
    pending_replaces: std::collections::VecDeque<(String, Record)>,
    pending_removes: std::collections::VecDeque<PendingRemove>,
    store_requests: std::collections::VecDeque<StoreRequest>,
    ssh_store_reply: Option<Receiver<bool>>,
    pending_profile_move: Option<(ProfileMove, mpsc::Sender<Result<bool>>)>,
    write_errors: std::collections::BTreeMap<String, (String, String, Option<RetryWrite>)>,
    pending_get: std::collections::VecDeque<String>,
    rejected_ids: std::collections::HashSet<String>,
    named_credentials: Vec<NamedCredentialMeta>,
    named_meta_loaded: bool,
    buffered_retrieved: Vec<Retrieved>,
    active_tab: VaultTab,
    named_edit_id: Option<String>,
    named_draft_label: String,
    named_draft_username: String,
    named_draft_patterns: String,
    named_draft_allow_unencrypted: bool,
    named_draft_password: Zeroizing<String>,
    named_draft_passphrase: Zeroizing<String>,
    named_delete_confirm: Option<String>,
}

impl Manager {
    pub fn new() -> Self {
        Self::new_inner(!cfg!(test))
    }

    fn new_inner(allow_auto_unlock: bool) -> Self {
        let (requests, receive) = mpsc::sync_channel::<Message>(8);
        let (send, responses) = mpsc::channel();
        let lock_requested = Arc::new(AtomicBool::new(false));
        let worker_lock = lock_requested.clone();
        let _ = thread::Builder::new()
            .name("vault-legacy-forget".into())
            .spawn(forget_auto);
        let worker = thread::spawn(move || {
            let mut state: Option<Unlocked> = None;
            let mut last_opening: Option<Arc<AtomicBool>> = None;
            let apply_lock = |state: &mut Option<Unlocked>,
                              last_opening: &mut Option<Arc<AtomicBool>>| {
                if worker_lock.swap(false, Ordering::AcqRel) {
                    *state = None;
                    *last_opening = None;
                    return true;
                }
                false
            };
            loop {
                let message = receive.recv_timeout(Duration::from_millis(250));
                if last_opening.as_ref().is_some_and(|open| open.load(Ordering::Acquire)) {
                    state = None;
                    last_opening = None;
                }
                let is_lock_msg = matches!(&message, Ok(m) if matches!(&m.command, Command::Lock));
                let is_write_mutation = matches!(
                    &message,
                    Ok(m) if matches!(
                        &m.command,
                        Command::Put(_)
                            | Command::PutExact(_)
                            | Command::PutNamed { .. }
                            | Command::UpdateHint { .. }
                            | Command::ReplaceKey { .. }
                            | Command::ClearField(..)
                            | Command::Remove(_)
                            | Command::RemoveNamed(_)
                            | Command::MoveProfile(..)
                            | Command::MigrateKey(_)
                    )
                );
                let locked_on_wake = if is_lock_msg {
                    worker_lock.store(false, Ordering::Release);
                    false
                } else if is_write_mutation {
                    false
                } else {
                    apply_lock(&mut state, &mut last_opening)
                };
                match message {
                    Ok(message) => {
                        let retry_cleanup = matches!(
                            &message.command, Command::RemoveSshCertificate(_) | Command::RetryCertificateCleanup
                        );
                        let is_lock_command = matches!(&message.command, Command::Lock);
                        let is_unlock_with_files = matches!(
                            &message.command,
                            Command::UnlockWithFiles(..) | Command::UnlockWithFilesPin(..)
                        );
                        let is_passive_status =
                            matches!(&message.command, Command::Status | Command::SyncExternal);
                        let is_read_only = matches!(
                            &message.command,
                            Command::Status
                                | Command::Get(_)
                                | Command::GetSync(..)
                                | Command::CopyPassword(..)
                                | Command::VerifyConnectionTransfer { .. }
                                | Command::RefreshRemembered
                        );
                        let committed_named_candidate = match &message.command {
                            Command::PutNamed { meta, .. } => Some(CommittedNamedMeta::Upsert {
                                meta: meta.clone(),
                                clear_rejected: true,
                            }),
                            Command::UpdateHint {
                                named_meta: Some(meta),
                                ..
                            } => Some(CommittedNamedMeta::Upsert {
                                meta: meta.clone(),
                                clear_rejected: false,
                            }),
                            Command::RemoveNamed(id) => Some(CommittedNamedMeta::Removed(id.clone())),
                            _ => None,
                        };
                        let write_backup = match &message.command {
                            Command::Put(record) => Some((
                                record.key.clone(),
                                record.label.clone(),
                                Some(RetryWrite::Put(record.clone())),
                            )),
                            Command::PutExact(record) => Some((
                                record.key.clone(),
                                record.label.clone(),
                                None,
                            )),
                            Command::PutNamed { record, meta } => Some((
                                record.key.clone(),
                                record.label.clone(),
                                Some(RetryWrite::PutNamed {
                                    record: record.clone(),
                                    meta: meta.clone(),
                                }),
                            )),
                            Command::UpdateHint {
                                key,
                                label,
                                hint,
                                named_meta,
                            } => Some((
                                key.clone(),
                                label.clone(),
                                Some(RetryWrite::UpdateHint {
                                    key: key.clone(),
                                    label: label.clone(),
                                    hint: hint.clone(),
                                    named_meta: named_meta.clone(),
                                }),
                            )),
                            Command::ReplaceKey { old_key, record } => Some((
                                record.key.clone(),
                                record.label.clone(),
                                Some(RetryWrite::ReplaceKey {
                                    old_key: old_key.clone(),
                                    record: record.clone(),
                                }),
                            )),
                            _ => None,
                        };
                        let was_unlocked = state.is_some();
                        let mut post_commit_warning = String::new();
                        let mut result = execute_cancellable(
                            &mut state,
                            message.command,
                            Instant::now(),
                            message.opening.as_deref(),
                            &mut post_commit_warning,
                        );
                        if !was_unlocked && state.is_some() {
                            last_opening = message.opening;
                            if last_opening.as_ref().is_some_and(|open| open.load(Ordering::Acquire)) {
                                state = None;
                                last_opening = None;
                            }
                        }
                        if !is_lock_command && apply_lock(&mut state, &mut last_opening) && !is_write_mutation {
                            result = Ok(None);
                        }
                        let mut cleared_certificate_refs = Vec::new();
                        let mut cleanup_warning = post_commit_warning;
                        if (!was_unlocked && state.is_some()) || (result.is_ok() && retry_cleanup) {
                            if state.is_some() {
                                if let Err(error) = finish_certificate_cleanup(
                                    &mut state, &mut cleared_certificate_refs, Instant::now(),
                                ) {
                                    let wrapped = error.context(crate::i18n::text("msg.ec6cb38ed2f49b0a"));
                                    if retry_cleanup {
                                        result = Err(wrapped);
                                    } else if cleanup_warning.is_empty() {
                                        cleanup_warning = format!("{wrapped:#}");
                                    }
                                }
                            }
                        }
                        let preserve_remembered_for_factors = if state.is_some() {
                            false
                        } else if is_passive_status {
                            true
                        } else if is_unlock_with_files {
                            matches!(&result, Err(error) if !error.is::<VaultAuthenticationFailed>())
                        } else {
                            false
                        };
                        let (readout, error) = match result {
                            Ok(value) => (value, String::new()),
                            Err(e) => (None, format!("{e:#}")),
                        };
                        let written_record = write_backup.map(|(key, label, retry_write)| {
                            let retry = if error.is_empty() { None } else { retry_write };
                            (key, label, retry)
                        });
                        let committed_named_meta = if error.is_empty() {
                            committed_named_candidate
                        } else {
                            None
                        };
                        if send
                            .send(Response {
                                generation: message.generation,
                                snapshot: snapshot(&state),
                                error,
                                cleanup_warning,
                                readout,
                                written_record,
                                committed_named_meta,
                                cleared_certificate_refs,
                                preserve_remembered_for_factors,
                                mutated_vault: !is_read_only,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if locked_on_wake {
                            let _ = send.send(Response {
                                generation: 0,
                                snapshot: snapshot(&state),
                                error: String::new(),
                                cleanup_warning: String::new(),
                                readout: None,
                                written_record: None,
                                committed_named_meta: None,
                                cleared_certificate_refs: Vec::new(),
                                preserve_remembered_for_factors: false,
                                mutated_vault: true,
                            });
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let mut manager = Self {
            visible: false,
            focus_password: true,
            requests: Some(requests),
            worker: Some(worker),
            responses,
            generation: 0,
            state: Snapshot::default(),
            busy: false,
            locking: false,
            worker_dead: false,
            error: String::new(),
            master: String::new(),
            confirmation: String::new(),
            current_master: Zeroizing::default(),
            current_factors: Default::default(),
            other_factors: Default::default(),
            new_master: String::new(),
            new_confirmation: String::new(),
            key_file_input: String::new(),
            second_share_input: String::new(),
            smartcard_pin: Zeroizing::default(),
            new_key_file: String::new(),
            recovery_file: String::new(),
            extra_recovery_files: Default::default(),
            threshold_recovery: false,
            hardware_provider: None,
            hardware_key: String::new(),
            credentials: Credentials::default(),
            selected_profile: None,
            cleared_certificate_refs: Vec::new(),
            delete: None,
            record_edit: None,
            record_save_confirm: false,
            protect_confirmation: None,
            forget_cleanup_confirm: false,
            restore_backup_confirm: false,
            key_migration_prompt: None,
            queued_migration_prompts: Default::default(),
            pending_key_migrations: Default::default(),
            factor_picker: None,
            notice: None,
            copy_pending: None,
            copy_ready: None,
            clipboard: clipboard::Clipboard::default(),
            remember_on_unlock: false,
            allow_auto_unlock,
            auto_unlock_checked: false,
            auto_unlock_pending: false,
            remembered_for_factors: false,
            remember_password: None,
            focus_remember_password: false,
            remember_factors: Default::default(),
            settings_checked: false,
            keep_open_on_unlock: false,
            cancellation_epoch: 0,
            unlock_epoch: 0,
            vault_revision: 0,
            ignored_get_generation: None,
            opening: None,
            change_protection_cancel: None,
            lock_requested,
            sync_external_pending: false,
            pending_records: Default::default(),
            pending_hint_updates: Default::default(),
            pending_replaces: Default::default(),
            pending_removes: Default::default(),
            store_requests: Default::default(),
            ssh_store_reply: None,
            pending_profile_move: None,
            write_errors: Default::default(),
            pending_get: Default::default(),
            rejected_ids: Default::default(),
            named_credentials: Vec::new(),
            named_meta_loaded: false,
            buffered_retrieved: Vec::new(),
            active_tab: VaultTab::Standard,
            named_edit_id: None,
            named_draft_label: String::new(),
            named_draft_username: String::new(),
            named_draft_patterns: String::new(),
            named_draft_allow_unencrypted: false,
            named_draft_password: Zeroizing::default(),
            named_draft_passphrase: Zeroizing::default(),
            named_delete_confirm: None,
        };
        manager.reload_named_credentials();
        manager.submit(Command::Status);
        manager
    }

    

    

    

    

    

    

    

    

    

    

    fn submit(&mut self, command: Command) -> bool {
        if self.worker_dead {
            self.error = crate::i18n::text("msg.cf2753a1a0692709").into();
            return false;
        }
        let Some(requests) = self.requests.as_ref() else {
            self.error = crate::i18n::text("msg.cf2753a1a0692709").into();
            return false;
        };
        let generation = self.generation.wrapping_add(1);
        let (opening, change_protection_cancel) = match &command {
            Command::VerifyConnectionTransfer { cancelled, .. } => (Some(cancelled.clone()), None),
            Command::TryAutoUnlock
            | Command::Create(..)
            | Command::Unlock(..)
            | Command::UnlockWithFiles(..)
            | Command::UnlockWithFilesPin(..) => (Some(Arc::new(AtomicBool::new(false))), None),
            Command::ChangeProtection { .. } | Command::Remember(_) => {
                (None, Some(Arc::new(AtomicBool::new(false))))
            }
            _ => (None, None),
        };
        let worker_cancel = opening.clone().or_else(|| change_protection_cancel.clone());
        match requests.try_send(Message {
            generation,
            command,
            opening: worker_cancel,
        }) {
            Ok(()) => {
                self.generation = generation;
                if opening.is_some() {
                    self.opening = opening;
                }
                if change_protection_cancel.is_some() {
                    self.change_protection_cancel = change_protection_cancel;
                }
                self.busy = true;
                self.error.clear();
                true
            }
            Err(_) => {
                self.error = crate::i18n::text("msg.20b0b20553541456").into();
                false
            }
        }
    }

    pub fn open_settings(&mut self) {
        self.keep_open_on_unlock = true;
        self.visible = true;
    }

    pub(crate) fn open_unlock(&mut self) {
        if !self.state.unlocked {
            self.keep_open_on_unlock = false;
            self.visible = true;
        }
    }

    pub fn is_window_shown(&self) -> bool {
        self.visible && !self.auto_unlock_pending
    }

    pub fn available(&self) -> bool {
        self.state.unlocked && !self.busy
    }

    pub(crate) fn transfer_factors_required(&self) -> bool {
        self.state.key_files
    }

    pub(crate) fn verify_connection_transfer(
        &mut self,
        password: Zeroizing<String>,
        factors: Vec<PathBuf>,
        cancelled: Arc<AtomicBool>,
        repaint: egui::Context,
    ) -> Option<Receiver<bool>> {
        if self.busy || password.is_empty() {
            return None;
        }
        let (reply, receiver) = mpsc::channel();
        self.submit(Command::VerifyConnectionTransfer {
            password, factors, cancelled, reply, repaint,
        }).then_some(receiver)
    }
    pub fn needs_unlock(&self) -> bool {
        self.may_have_vault() && !self.state.unlocked && !self.busy
    }
    pub fn is_unlocked(&self) -> bool {
        self.state.unlocked
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.busy || !self.pending_get.is_empty()
    }

    pub(crate) fn ssh_certificate(&self, id: &str) -> Option<&str> {
        if !self.is_unlocked() {
            return None;
        }
        self.state
            .ssh_certificates
            .iter()
            .find(|item| item.id == id)
            .map(StoredCertificate::openssh)
    }

    pub(crate) fn import_ssh_certificate(
        &mut self,
        path: PathBuf,
    ) -> Result<Receiver<Result<String>>> {
        anyhow::ensure!(self.available(), crate::i18n::text("msg.20b0b20553541456"));
        let (reply, receive) = mpsc::channel();
        anyhow::ensure!(
            self.submit(Command::ImportSshCertificate(path, reply)),
            self.error.clone()
        );
        Ok(receive)
    }

    pub(crate) fn take_cleared_certificate_refs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.cleared_certificate_refs)
    }

    pub(crate) fn may_have_vault(&self) -> bool {
        !matches!(self.state.location, VaultLocation::Missing)
    }

    pub(crate) fn is_status_loaded(&self) -> bool {
        !matches!(self.state.location, VaultLocation::Unknown)
    }

    pub(crate) fn unlock_epoch(&self) -> u64 {
        self.unlock_epoch
    }

    pub(crate) fn vault_revision(&self) -> u64 {
        self.vault_revision
    }

    pub fn mark_rejected(&mut self, id: &str) {
        let id = id.trim();
        if !id.is_empty() {
            self.rejected_ids.insert(id.to_owned());
        }
    }

    pub fn clear_rejected(&mut self, id: &str) {
        self.rejected_ids.remove(id.trim());
    }

    pub fn is_rejected(&self, id: &str) -> bool {
        self.rejected_ids.contains(id.trim())
    }

    pub fn reload_named_credentials(&mut self) {
        if let Ok(items) = load_named_credentials_meta() {
            self.named_credentials = items;
        }
        self.named_meta_loaded = true;
    }

    pub fn ensure_named_credentials_loaded(&mut self) {
        if !self.named_meta_loaded {
            self.reload_named_credentials();
        }
    }

    pub fn named_credentials(&self) -> &[NamedCredentialMeta] {
        &self.named_credentials
    }

    pub fn named_credential(&self, id: &str) -> Option<&NamedCredentialMeta> {
        let id = id.trim();
        self.named_credentials.iter().find(|item| item.id == id)
    }

    pub fn named_credential_integrity_ok(&self, meta: &NamedCredentialMeta) -> bool {
        let key = named_credential_key(&meta.id);
        let expected = meta.binding_checksum();
        self.state
            .entries
            .iter()
            .find(|record| record.key == key)
            .is_some_and(|record| record.hint.as_deref() == Some(expected.as_str()))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn verify_all_named_credentials_integrity(
        &self,
    ) -> std::result::Result<(), NamedCredentialDeny> {
        if !self.state.unlocked {
            return Err(NamedCredentialDeny::VaultLocked);
        }
        for meta in &self.named_credentials {
            if !self.named_credential_integrity_ok(meta) {
                return Err(NamedCredentialDeny::IntegrityMismatch);
            }
        }
        Ok(())
    }

    pub fn can_use_named_credential(
        &self,
        id: &str,
        host: &str,
        encrypted_transport: bool,
    ) -> std::result::Result<&NamedCredentialMeta, NamedCredentialDeny> {
        let id = id.trim();
        if self.is_rejected(id) {
            return Err(NamedCredentialDeny::Rejected);
        }
        let meta = self
            .named_credential(id)
            .ok_or(NamedCredentialDeny::NotFound)?;
        if !meta.allows_target(host, encrypted_transport) {
            if !encrypted_transport && !meta.allow_unencrypted {
                return Err(NamedCredentialDeny::UnencryptedDisallowed);
            }
            return Err(NamedCredentialDeny::HostPatternMismatch);
        }
        if !self.state.unlocked {
            return Err(NamedCredentialDeny::VaultLocked);
        }
        if !self.named_credential_integrity_ok(meta) {
            return Err(NamedCredentialDeny::IntegrityMismatch);
        }
        Ok(meta)
    }

    pub fn request_named_credential(
        &mut self,
        id: &str,
        host: &str,
        encrypted_transport: bool,
    ) -> std::result::Result<bool, NamedCredentialDeny> {
        self.ensure_named_credentials_loaded();
        let meta_id = match self.can_use_named_credential(id, host, encrypted_transport) {
            Ok(meta) => meta.id.clone(),
            Err(NamedCredentialDeny::VaultLocked) => {
                if self.may_have_vault() {
                    self.open_unlock();
                }
                return Err(NamedCredentialDeny::VaultLocked);
            }
            Err(deny) => return Err(deny),
        };
        Ok(self.request_key(named_credential_key(&meta_id)))
    }

    pub fn resolve_key_now(&mut self, key: &str) -> Option<Credentials> {
        if !self.available() || !self.has_key(key) {
            return None;
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        if !self.submit(Command::GetSync(key.to_owned(), reply_tx)) {
            return None;
        }
        let deadline = Instant::now() + Duration::from_millis(250);
        let result = reply_rx
            .recv_timeout(Duration::from_millis(250))
            .ok()
            .and_then(Result::ok);
        while self.busy && !self.worker_dead && Instant::now() < deadline {
            let extra = self.poll();
            self.buffered_retrieved.extend(extra);
            if !self.busy {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        result
    }

    pub fn resolve_named_credential_now(
        &mut self,
        id: &str,
        host: &str,
        encrypted_transport: bool,
    ) -> std::result::Result<Option<Credentials>, NamedCredentialDeny> {
        self.ensure_named_credentials_loaded();
        let meta_id = match self.can_use_named_credential(id, host, encrypted_transport) {
            Ok(meta) => meta.id.clone(),
            Err(NamedCredentialDeny::VaultLocked) => {
                if self.may_have_vault() {
                    self.open_unlock();
                }
                return Err(NamedCredentialDeny::VaultLocked);
            }
            Err(deny) => return Err(deny),
        };
        let key = named_credential_key(&meta_id);
        if self.available() {
            if let Some(creds) = self.resolve_key_now(&key) {
                return Ok(Some(creds));
            }
        }
        let _ = self.request_key(key);
        Ok(None)
    }

    fn apply_committed_named_meta(&mut self, committed: CommittedNamedMeta) {
        match committed {
            CommittedNamedMeta::Upsert {
                meta,
                clear_rejected,
            } => {
                if clear_rejected {
                    self.clear_rejected(&meta.id);
                }
                if let Some(existing) = self
                    .named_credentials
                    .iter_mut()
                    .find(|item| item.id == meta.id)
                {
                    *existing = meta;
                } else {
                    self.named_credentials.push(meta);
                }
            }
            CommittedNamedMeta::Removed(id) => {
                self.named_credentials.retain(|item| item.id != id);
                self.clear_rejected(&id);
            }
        }
        self.named_meta_loaded = true;
    }

    pub fn save_named_credential(
        &mut self,
        meta: NamedCredentialMeta,
        mut credentials: Credentials,
    ) -> Result<String> {
        anyhow::ensure!(
            crate::enterprise_policy::current().allow_password_saving,
            crate::i18n::text("msg.fd9341dd73ff831d")
        );
        self.ensure_named_credentials_loaded();
        let mut normalized = meta.normalized();
        if normalized.id.is_empty() {
            normalized.id = format!("{:032x}", u128::from_le_bytes(random::<16>()?));
        }
        anyhow::ensure!(
            !normalized.label.is_empty(),
            crate::i18n::text("msg.0dc0624322592c0e")
        );
        anyhow::ensure!(
            !normalized.host_patterns.is_empty(),
            crate::i18n::text("msg.6f87d04515cbada8")
        );
        let key = named_credential_key(&normalized.id);
        let checksum = normalized.binding_checksum();
        let updating_secret = !credentials.is_empty();
        if updating_secret {
            anyhow::ensure!(
                !self.worker_dead && !self.locking,
                crate::i18n::text("msg.20b0b20553541456")
            );
            if let Some(pending) = self
                .pending_records
                .iter_mut()
                .find(|entry| entry.record_key() == key)
            {
                let mut merged = std::mem::take(&mut pending.record_mut().credentials);
                merged.merge_from(&mut credentials);
                *pending = PendingRecordWrite::Named {
                    record: Record {
                        key,
                        label: normalized.label.clone(),
                        credentials: merged,
                        hint: Some(checksum),
                    },
                    meta: normalized.clone(),
                };
            } else if self.available() && self.pending_records.is_empty() {
                anyhow::ensure!(
                    self.submit(Command::PutNamed {
                        record: Record {
                            key,
                            label: normalized.label.clone(),
                            credentials,
                            hint: Some(checksum),
                        },
                        meta: normalized.clone(),
                    }),
                    crate::i18n::text("msg.20b0b20553541456")
                );
            } else {
                self.pending_records.push_back(PendingRecordWrite::Named {
                    record: Record {
                        key,
                        label: normalized.label.clone(),
                        credentials,
                        hint: Some(checksum),
                    },
                    meta: normalized.clone(),
                });
                if !self.state.unlocked {
                    self.visible = true;
                }
            }
        } else {
            anyhow::ensure!(
                self.has_key(&key),
                crate::i18n::text("msg.be329b6b77ef08fe")
            );
            anyhow::ensure!(
                self.state.unlocked && !self.worker_dead && !self.locking,
                crate::i18n::text("msg.20b0b20553541456")
            );
            if self.available() && self.pending_hint_updates.is_empty() {
                anyhow::ensure!(
                    self.submit(Command::UpdateHint {
                        key,
                        label: normalized.label.clone(),
                        hint: Some(checksum),
                        named_meta: Some(normalized.clone()),
                    }),
                    crate::i18n::text("msg.20b0b20553541456")
                );
            } else {
                self.pending_hint_updates.push_back((
                    key,
                    normalized.label.clone(),
                    Some(checksum),
                    Some(normalized.clone()),
                ));
            }
        }
        Ok(normalized.id)
    }

    pub fn remove_named_credential(&mut self, id: &str) -> Result<bool> {
        self.ensure_named_credentials_loaded();
        let id = id.trim();
        if id.is_empty() || !self.state.unlocked || self.worker_dead || self.locking {
            return Ok(false);
        }
        let key = named_credential_key(id);
        self.pending_records.retain(|entry| entry.record_key() != key);
        self.pending_hint_updates
            .retain(|(queued_key, ..)| queued_key != &key);
        let accepted = if self.available() && self.pending_removes.is_empty() {
            self.submit(Command::RemoveNamed(id.to_owned()))
        } else {
            self.pending_removes
                .push_back(PendingRemove::Named(id.to_owned()));
            true
        };
        Ok(accepted)
    }

    fn reset_named_draft(&mut self) {
        self.named_edit_id = None;
        self.named_draft_label.clear();
        self.named_draft_username.clear();
        self.named_draft_patterns.clear();
        self.named_draft_allow_unencrypted = false;
        self.named_draft_password.zeroize();
        self.named_draft_passphrase.zeroize();
    }

    pub fn request(&mut self, profile: &Session) -> bool {
        self.request_key(profile_key(profile))
    }

    pub fn request_key(&mut self, key: String) -> bool {
        if !self.available() {
            if !self.pending_get.contains(&key) {
                self.pending_get.push_back(key);
            }
            if !self.state.unlocked {
                self.visible = true;
            }
            return true;
        }
        self.submit(Command::Get(key))
    }

    pub fn has_saved(&self, profile: &Session) -> bool {
        let key = profile_key(profile);
        self.has_key(&key)
    }

    pub(crate) fn should_offer_profile_move(&self, old: &Session, new: &Session) -> bool {
        profile_key(old) != profile_key(new)
            && (self.has_saved(old)
                || self.has_ssh_totp_secret(old)
                || !self.ssh_terminal_passwords(old).is_empty()
                || (!self.is_unlocked() && self.may_have_vault()))
    }

    pub(crate) fn move_saved_profile(&mut self, transfer: ProfileMove) -> Result<Receiver<Result<bool>>> {
        anyhow::ensure!(
            !self.worker_dead && !self.locking && self.pending_profile_move.is_none(),
            crate::i18n::text("msg.20b0b20553541456")
        );
        let (send, receive) = mpsc::channel();
        if self.available() && self.pending_records.is_empty() {
            anyhow::ensure!(self.submit(Command::MoveProfile(transfer, send)), self.error.clone());
        } else {
            self.pending_profile_move = Some((transfer, send));
            if !self.is_unlocked() {
                self.visible = true;
            }
        }
        Ok(receive)
    }

    fn selected_credential_profile<'a>(&mut self, profiles: &'a [Session]) -> Option<&'a Session> {
        if self.selected_profile.is_none() {
            self.selected_profile = profiles.first().map(profile_key);
        }
        let selected = self.selected_profile.as_ref()?;
        let profile = profiles.iter().find(|profile| profile_key(profile) == *selected);
        if profile.is_none() {
            self.credentials.zeroize();
        }
        profile
    }

    pub(crate) fn has_key(&self, key: &str) -> bool {
        self.state.entries.iter().any(|record| record.key == key)
    }

    pub(crate) fn has_pending_writes(&self) -> bool {
        !self.pending_records.is_empty()
            || !self.pending_hint_updates.is_empty()
            || !self.pending_replaces.is_empty()
            || !self.pending_removes.is_empty()
            || self.pending_profile_move.is_some()
            || !self.pending_key_migrations.is_empty()
    }

    pub(crate) fn offer_key_migration(
        &mut self,
        old_key: String,
        new_key: String,
        new_label: String,
        clone_source: bool,
    ) {
        if old_key.is_empty() || new_key.is_empty() || old_key == new_key {
            return;
        }
        let should_offer =
            self.has_key(&old_key) || (!self.is_unlocked() && self.may_have_vault());
        if !should_offer || self.has_key(&new_key) {
            return;
        }
        let migration = KeyMigration {
            old_key,
            new_key,
            new_label,
            clone_source,
        };
        if self.key_migration_prompt.is_none() {
            self.key_migration_prompt = Some(migration);
        } else if self
            .key_migration_prompt
            .as_ref()
            .is_some_and(|existing| existing.new_key == migration.new_key)
        {
            self.key_migration_prompt = Some(migration);
        } else {
            self.queued_migration_prompts
                .retain(|existing| existing.new_key != migration.new_key);
            self.queued_migration_prompts.push_back(migration);
        }
    }

    pub(crate) fn migrate_key_now(
        &mut self,
        old_key: String,
        new_key: String,
        new_label: String,
        clone_source: bool,
    ) -> bool {
        if old_key.is_empty() || new_key.is_empty() || old_key == new_key || self.worker_dead || self.locking {
            return false;
        }
        let migration = KeyMigration {
            old_key,
            new_key,
            new_label,
            clone_source,
        };
        if self.available() && self.pending_records.is_empty() && self.pending_key_migrations.is_empty() {
            self.submit(Command::MigrateKey(migration))
        } else {
            self.pending_key_migrations.push_back(migration);
            if !self.state.unlocked {
                self.visible = true;
            }
            true
        }
    }

    pub(crate) fn ssh_terminal_passwords(&self, profile: &Session) -> Vec<SshTerminalPasswordEntry> {
        let prefix = ssh_terminal_password_prefix(profile);
        let mut entries: Vec<SshTerminalPasswordEntry> = self
            .state
            .entries
            .iter()
            .filter(|record| record.key.starts_with(&prefix))
            .map(|record| SshTerminalPasswordEntry {
                key: record.key.clone(),
                hint: ssh_terminal_password_hint(
                    record.hint.as_deref(),
                    &record.label,
                    Some(profile),
                )
                .to_owned(),
            })
            .collect();
        entries.sort_by(|a, b| {
            a.hint
                .to_lowercase()
                .cmp(&b.hint.to_lowercase())
                .then_with(|| a.hint.cmp(&b.hint))
                .then_with(|| a.key.cmp(&b.key))
        });
        entries
    }

    pub(crate) fn store_ssh_terminal_password(
        &mut self,
        profile: &Session,
        hint: &str,
        mut password: Zeroizing<String>,
    ) -> bool {
        let hint = hint.trim();
        if hint.is_empty() || password.is_empty() {
            return false;
        }
        let key = ssh_terminal_password_key(profile, hint);
        let label = ssh_terminal_password_label(profile, hint);
        self.store_with_hint(
            key,
            label,
            Credentials::password_only(std::mem::take(&mut *password)),
            Some(hint.to_owned()),
        )
    }

    pub(crate) fn replace_ssh_terminal_password(
        &mut self,
        profile: &Session,
        old_key: String,
        new_hint: &str,
        password: Zeroizing<String>,
    ) -> bool {
        let hint = new_hint.trim();
        if hint.is_empty() || password.is_empty() || self.worker_dead || self.locking || !self.state.unlocked {
            return false;
        }
        let mut credentials = Credentials::default();
        credentials.password = password.as_str().to_owned();
        let record = Record {
            key: ssh_terminal_password_key(profile, hint),
            label: ssh_terminal_password_label(profile, hint),
            credentials,
            hint: Some(hint.to_owned()),
        };
        if self.available() {
            self.submit(Command::ReplaceKey { old_key, record })
        } else {
            self.pending_replaces.push_back((old_key, record));
            true
        }
    }

    pub(crate) fn remove_key(&mut self, key: String) -> bool {
        if !self.state.unlocked || self.worker_dead || self.locking {
            return false;
        }
        if self.available() && self.pending_removes.is_empty() {
            self.submit(Command::Remove(key))
        } else {
            self.pending_removes.push_back(PendingRemove::Standard(key));
            true
        }
    }

    

    pub(crate) fn store_other_password(
        &mut self,
        key: String,
        label: String,
        mut password: Zeroizing<String>,
    ) -> bool {
        self.store(key, label, Credentials::password_only(std::mem::take(&mut *password)))
    }

    fn store_credential_field(
        &mut self,
        key: String,
        label: String,
        field: CredentialField,
        mut secret: Zeroizing<String>,
    ) -> bool {
        let mut credentials = Credentials::default();
        let value = std::mem::take(&mut *secret);
        match field {
            CredentialField::Password => credentials.password = value,
            CredentialField::Passphrase => credentials.passphrase = value,
            CredentialField::Gateway => credentials.gateway_password = value,
        }
        if let Some(named_id) = named_credential_id(&key) {
            self.clear_rejected(named_id);
        }
        self.store(key, label, credentials)
    }

    pub fn has_ssh_totp_secret(&self, profile: &Session) -> bool {
        self.has_key(&ssh_totp_key(profile))
    }

    #[allow(dead_code)]
    pub fn store_ssh_totp_secret(
        &mut self,
        profile: &Session,
        mut secret: Zeroizing<String>,
    ) -> bool {
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            return false;
        }
        let normalized = trimmed.to_owned();
        secret.zeroize();
        self.store(
            ssh_totp_key(profile),
            ssh_totp_label(profile),
            Credentials::password_only(normalized),
        )
    }

    #[allow(dead_code)]
    pub fn remove_ssh_totp_secret(&mut self, profile: &Session) -> bool {
        self.remove_key(ssh_totp_key(profile))
    }

    #[allow(dead_code)]
    pub fn resolve_ssh_totp_secret_now(&mut self, profile: &Session) -> Option<Zeroizing<String>> {
        let creds = self.resolve_key_now(&ssh_totp_key(profile))?;
        let trimmed = creds.password.trim();
        (!trimmed.is_empty()).then(|| Zeroizing::new(trimmed.to_owned()))
    }

    #[allow(dead_code)]
    pub fn request_ssh_totp_secret(&mut self, profile: &Session) -> bool {
        self.request_key(ssh_totp_key(profile))
    }

    pub fn store_password(&mut self, profile: &Session, password: Zeroizing<String>) {
        let key = profile_key(profile);
        self.store_other_password(key, profile_label(profile), password);
    }

    

    pub(crate) fn request_store(&mut self, key: String, label: String, credentials: Credentials) -> Option<Receiver<bool>> {
        if !crate::enterprise_policy::current().allow_password_saving {
            return None;
        }
        if credentials.is_empty() || self.worker_dead || self.locking {
            return None;
        }
        let (reply, receive) = mpsc::channel();
        self.store_requests.push_back(StoreRequest {
            record: Record { key, label, credentials, hint: None },
            reply,
        });
        Some(receive)
    }

    fn request_ssh_store(&mut self, profile: &Session) {
        if self.ssh_store_reply.is_none() {
            self.ssh_store_reply = self.request_store(
                profile_key(profile), profile_label(profile), self.credentials.clone(),
            );
        }
    }

    fn resolve_store_request(&mut self, confirmed: bool) {
        if let Some(StoreRequest { mut record, reply }) = self.store_requests.pop_front() {
            let accepted = confirmed && self.store(
                std::mem::take(&mut record.key),
                std::mem::take(&mut record.label),
                std::mem::take(&mut record.credentials),
            );
            let _ = reply.send(accepted);
        }
    }

    pub fn store(&mut self, key: String, label: String, credentials: Credentials) -> bool {
        self.store_with_hint(key, label, credentials, None)
    }

    pub fn store_exact(&mut self, key: String, label: String, credentials: Credentials) -> bool {
        if !crate::enterprise_policy::current().allow_password_saving {
            return false;
        }
        if credentials.is_empty() || self.worker_dead || self.locking {
            return false;
        }
        if let Some(named_id) = named_credential_id(&key) {
            self.clear_rejected(named_id);
        }
        if let Some(pending) = self
            .pending_records
            .iter_mut()
            .find(|entry| entry.record_key() == key)
        {
            let hint = pending.record_mut().hint.take();
            *pending = PendingRecordWrite::Exact(Record {
                key,
                label,
                credentials,
                hint,
            });
        } else if self.available() && self.pending_records.is_empty() {
            return self.submit(Command::PutExact(Record {
                key,
                label,
                credentials,
                hint: None,
            }));
        } else {
            self.pending_records.push_back(PendingRecordWrite::Exact(Record {
                key,
                label,
                credentials,
                hint: None,
            }));
        }
        if !self.state.unlocked {
            self.visible = true;
        }
        true
    }

    fn store_with_hint(
        &mut self,
        key: String,
        label: String,
        mut credentials: Credentials,
        hint: Option<String>,
    ) -> bool {
        if !crate::enterprise_policy::current().allow_password_saving {
            return false;
        }
        if credentials.is_empty() || self.worker_dead || self.locking {
            return false;
        }
        if let Some(named_id) = named_credential_id(&key) {
            self.clear_rejected(named_id);
        }
        if let Some(pending) = self
            .pending_records
            .iter_mut()
            .find(|entry| entry.record_key() == key)
        {
            let record = pending.record_mut();
            record.label = label;
            if hint.is_some() {
                record.hint = hint;
            }
            record.credentials.merge_from(&mut credentials);
        } else if self.available() && self.pending_records.is_empty() {
            return self.submit(Command::Put(Record { key, label, credentials, hint }));
        } else {
            self.pending_records.push_back(PendingRecordWrite::Standard(Record {
                key,
                label,
                credentials,
                hint,
            }));
        }
        if !self.state.unlocked {
            self.visible = true;
        }
        true
    }

    fn clear_fields(&mut self) {
        self.delete = None;
        self.record_edit = None;
        self.record_save_confirm = false;
        self.ssh_store_reply = None;
        self.protect_confirmation = None;
        self.forget_cleanup_confirm = false;
        self.restore_backup_confirm = false;
        self.factor_picker = None;
        self.remember_password = None;
        self.focus_remember_password = false;
        self.remember_factors.iter_mut().for_each(String::clear);
        self.remember_on_unlock = false;
        self.remembered_for_factors = false;
        self.copy_pending = None;
        self.copy_ready = None;
        self.master.zeroize();
        self.confirmation.zeroize();
        self.new_master.zeroize();
        self.new_confirmation.zeroize();
        self.current_master.zeroize();
        self.smartcard_pin.zeroize();
        self.current_factors.iter_mut().for_each(String::clear);
        self.other_factors.iter_mut().for_each(String::clear);
        self.key_file_input.clear();
        self.second_share_input.clear();
        self.new_key_file.clear();
        self.recovery_file.clear();
        self.extra_recovery_files.iter_mut().for_each(String::clear);
        self.hardware_key.clear();
        self.notice = None;
        self.credentials.zeroize();
        self.named_delete_confirm = None;
        self.reset_named_draft();
    }

    pub(crate) fn cancellation_epoch(&self) -> u64 {
        self.cancellation_epoch
    }
    
    pub(crate) fn cancel_window_close_requests(&mut self) {
        if !self.state.unlocked {
            self.cancel_pending_requests();
            return;
        }
        if let Some(opening) = &self.opening {
            opening.store(true, Ordering::Release);
        }
        if let Some(change_cancel) = &self.change_protection_cancel {
            change_cancel.store(true, Ordering::Release);
        }
        self.cancellation_epoch = self.cancellation_epoch.wrapping_add(1);
        self.ignored_get_generation = self.busy.then_some(self.generation);
        self.store_requests.clear();
        self.pending_get.clear();
    }

    fn cancel_pending_requests(&mut self) {
        if let Some(opening) = &self.opening {
            opening.store(true, Ordering::Release);
        }
        if let Some(change_cancel) = &self.change_protection_cancel {
            change_cancel.store(true, Ordering::Release);
        }
        self.cancellation_epoch = self.cancellation_epoch.wrapping_add(1);
        self.ignored_get_generation = self.busy.then_some(self.generation);
        self.pending_records.clear();
        self.pending_hint_updates.clear();
        self.pending_replaces.clear();
        self.pending_removes.clear();
        self.store_requests.clear();
        self.pending_profile_move = None;
        self.pending_key_migrations.clear();
        self.pending_get.clear();
    }

    pub(crate) fn clear_clipboard(&mut self) {
        self.copy_pending = None;
        self.copy_ready = None;
        self.clipboard.clear();
    }

    pub fn sync_external(&mut self) {
        if self.locking || self.worker_dead || (!self.state.unlocked && self.visible) {
            return;
        }
        if self.busy
            || self.opening.is_some()
            || self.change_protection_cancel.is_some()
            || !self.error.is_empty()
            || !self.pending_records.is_empty()
            || !self.pending_hint_updates.is_empty()
            || !self.pending_replaces.is_empty()
            || !self.pending_removes.is_empty()
            || self.pending_profile_move.is_some()
            || !self.pending_key_migrations.is_empty()
            || !self.pending_get.is_empty()
        {
            if self.state.unlocked {
                self.sync_external_pending = true;
            }
            return;
        }
        self.sync_external_pending = false;
        let _ = self.submit(Command::SyncExternal);
    }

    pub fn flush_and_lock(&mut self, timeout: Duration, shutdown: bool) {
        self.clear_clipboard();
        let deadline = Instant::now() + timeout;
        if self.state.unlocked && !self.worker_dead && !self.locking {
            while Instant::now() < deadline {
                let _ = self.poll();
                if !self.state.unlocked || self.worker_dead {
                    break;
                }
                if !self.busy
                    && self.pending_records.is_empty()
                    && self.pending_hint_updates.is_empty()
                    && self.pending_replaces.is_empty()
                    && self.pending_removes.is_empty()
                    && self.pending_profile_move.is_none()
                    && self.pending_key_migrations.is_empty()
                {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
        self.lock();
        while self.busy && !self.worker_dead && Instant::now() < deadline {
            let _ = self.poll();
            thread::sleep(Duration::from_millis(10));
        }
        if shutdown {
            self.requests = None;
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    pub fn lock(&mut self) {
        self.clear_clipboard();
        if self.locking {
            return;
        }
        self.lock_requested.store(true, Ordering::Release);
        self.cancel_pending_requests();
        self.clear_fields();
        self.pending_records.clear();
        self.pending_hint_updates.clear();
        self.pending_replaces.clear();
        self.pending_removes.clear();
        self.pending_key_migrations.clear();
        self.queued_migration_prompts.clear();
        self.key_migration_prompt = None;
        self.pending_get.clear();
        self.buffered_retrieved.clear();
        self.sync_external_pending = false;
        if self.state.unlocked {
            self.vault_revision = self.vault_revision.wrapping_add(1);
        }
        self.state.unlocked = false;
        self.auto_unlock_pending = false;
        self.keep_open_on_unlock = false;
        self.auto_unlock_checked = self.visible;
        self.settings_checked = false;
        self.state.entries.clear();
        self.state.ssh_certificates.clear();
        for (_, _, retry) in self.write_errors.values_mut() {
            *retry = None;
        }
        self.locking = true;
        if !self.submit(Command::Lock) {
            self.generation = self.generation.wrapping_add(1);
            self.busy = false;
            self.locking = false;
            self.auto_unlock_pending = false;
        }
    }

    pub fn poll(&mut self) -> Vec<Retrieved> {
        let mut retrieved = std::mem::take(&mut self.buffered_retrieved);
        loop {
            let response = match self.responses.try_recv() {
                Ok(response) => response,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !self.worker_dead {
                        self.clear_clipboard();
                        self.clear_fields();
                        self.pending_profile_move = None;
                        self.buffered_retrieved.clear();
                        if self.state.unlocked {
                            self.vault_revision = self.vault_revision.wrapping_add(1);
                        }
                        self.state.unlocked = false;
                        self.state.entries.clear();
                        self.state.ssh_certificates.clear();
                        self.busy = false;
                        self.auto_unlock_pending = false;
                        self.locking = false;
                        self.worker_dead = true;
                        self.error = crate::i18n::text("msg.3d972afae77b6ef3").into();
                    }
                    break;
                }
            };
            self.cleared_certificate_refs.extend(response.cleared_certificate_refs);
            if let Some(committed) = response.committed_named_meta {
                self.apply_committed_named_meta(committed);
            }
            if response.generation != self.generation {
                if let Some((key, label, retry)) = response.written_record {
                    if response.error.is_empty() {
                        self.write_errors.remove(&key);
                    } else {
                        let stored_retry = if self.state.unlocked { retry } else { None };
                        self.write_errors.insert(key, (label, response.error, stored_retry));
                    }
                }
                continue;
            }
            self.busy = false;
            self.locking = false;
            self.auto_unlock_pending = false;
            let previous_remembered_for_factors = self.remembered_for_factors;
            if !response.snapshot.unlocked {
                self.clear_fields();
                for (_, _, retry) in self.write_errors.values_mut() {
                    *retry = None;
                }
            }
            let was_unlocked = self.state.unlocked;
            let opened = !was_unlocked && response.snapshot.unlocked;
            let cancelled_opening = self.opening.take().is_some_and(|open| open.load(Ordering::Acquire));
            let _ = self.change_protection_cancel.take();
            if cancelled_opening {
                self.state.location = response.snapshot.location;
                self.state.key_files = response.snapshot.key_files;
                self.state.backup_available = response.snapshot.backup_available;
                self.error.clear();
                continue;
            }
            self.state = response.snapshot;
            if opened {
                self.unlock_epoch = self.unlock_epoch.wrapping_add(1);
                self.reload_named_credentials();
            }
            if opened || (was_unlocked && !self.state.unlocked) || response.mutated_vault {
                self.vault_revision = self.vault_revision.wrapping_add(1);
            }
            if let Some((key, label, retry)) = response.written_record {
                if response.error.is_empty() {
                    self.write_errors.remove(&key);
                } else {
                    let stored_retry = if self.state.unlocked { retry } else { None };
                    self.write_errors.insert(key, (label, response.error, stored_retry));
                    self.visible = true;
                }
            } else {
                self.error = response.error;
            }
            if opened {
                self.visible = self.keep_open_on_unlock
                    || !self.error.is_empty()
                    || self.state.pending_factor_cleanup
                    || !response.cleanup_warning.is_empty();
                self.keep_open_on_unlock = false;
                self.master.zeroize();
                self.confirmation.zeroize();
                self.remember_on_unlock = false;
                self.remembered_for_factors = false;
            }
            if !response.cleanup_warning.is_empty() && self.error.is_empty() {
                self.error = response.cleanup_warning;
            }
            if !self.error.is_empty() {
                if !self.state.unlocked {
                    self.focus_password = true;
                }
                self.copy_pending = None;
                self.visible = true;
            }
            if !self.state.unlocked {
                self.remembered_for_factors = match response.readout {
                    Some(Readout::RememberedForFactors) => true,
                    _ => {
                        response.preserve_remembered_for_factors
                            && previous_remembered_for_factors
                            && self.state.key_files
                    }
                };
            } else {
                if let Some(value) = response
                    .readout
                    .filter(|_| self.ignored_get_generation != Some(response.generation))
                {
                    match value {
                        Readout::Credentials(value) => retrieved.push(value),
                        Readout::Clipboard(password) if self.copy_pending.take().is_some() => {
                            self.copy_ready = Some(password);
                        }
                        Readout::Clipboard(_) => {}
                        Readout::Notice(key) => self.notice = Some(key),
                        Readout::RememberedForFactors => {}
                    }
                }
            }
        }
        if !self.state.unlocked {
            retrieved.clear();
        }
        if self.available() {
            if let Some(pending) = self.pending_records.pop_front() {
                match pending {
                    PendingRecordWrite::Standard(record) => {
                        self.submit(Command::Put(record));
                    }
                    PendingRecordWrite::Exact(record) => {
                        self.submit(Command::PutExact(record));
                    }
                    PendingRecordWrite::Named { record, meta } => {
                        self.submit(Command::PutNamed { record, meta });
                    }
                }
            } else if let Some((key, label, hint, named_meta)) =
                self.pending_hint_updates.pop_front()
            {
                self.submit(Command::UpdateHint {
                    key,
                    label,
                    hint,
                    named_meta,
                });
            } else if let Some((old_key, record)) = self.pending_replaces.pop_front() {
                self.submit(Command::ReplaceKey { old_key, record });
            } else if let Some(pending) = self.pending_removes.pop_front() {
                match pending {
                    PendingRemove::Standard(key) => {
                        self.submit(Command::Remove(key));
                    }
                    PendingRemove::Named(id) => {
                        self.submit(Command::RemoveNamed(id));
                    }
                }
            } else if let Some((transfer, send)) = self.pending_profile_move.take() {
                self.submit(Command::MoveProfile(transfer, send));
            } else if let Some(migration) = self.pending_key_migrations.pop_front() {
                self.submit(Command::MigrateKey(migration));
            } else if let Some(key) = self.pending_get.pop_front() {
                self.submit(Command::Get(key));
            } else if self.sync_external_pending {
                self.sync_external_pending = false;
                self.submit(Command::SyncExternal);
            }
        }
        retrieved
    }
}

impl Drop for Manager {
    fn drop(&mut self) {
        self.clear_clipboard();
        self.cancel_pending_requests();
        self.clear_fields();
    }
}

impl VaultBridge for Manager {
    fn is_unlocked(&self) -> bool {
        self.is_unlocked()
    }

    fn available(&self) -> bool {
        self.available()
    }

    fn may_have_vault(&self) -> bool {
        self.may_have_vault()
    }

    fn is_status_loaded(&self) -> bool {
        self.is_status_loaded()
    }

    fn show_unlock_prompt(&mut self) {
        self.open_unlock();
    }

    fn unlock_epoch(&self) -> u64 {
        self.unlock_epoch()
    }

    fn cancellation_epoch(&self) -> u64 {
        self.cancellation_epoch()
    }

    fn has_key(&self, key: &str) -> bool {
        self.has_key(key)
    }

    fn remove_key(&mut self, key: String) -> bool {
        self.remove_key(key)
    }

    fn request_key(&mut self, key: String) -> bool {
        self.request_key(key)
    }

    fn store_other_password(
        &mut self,
        key: String,
        label: String,
        password: Zeroizing<String>,
    ) -> bool {
        self.store_other_password(key, label, password)
    }

    fn request_store(
        &mut self,
        key: String,
        label: String,
        credentials: Credentials,
    ) -> Option<Receiver<bool>> {
        self.request_store(key, label, credentials)
    }

    fn request_named_credential(
        &mut self,
        id: &str,
        host: &str,
        encrypted_transport: bool,
    ) -> std::result::Result<bool, NamedCredentialDeny> {
        self.request_named_credential(id, host, encrypted_transport)
    }

    fn named_credentials(&self) -> &[NamedCredentialMeta] {
        self.named_credentials()
    }

    fn reload_named_credentials(&mut self) {
        self.reload_named_credentials();
    }

    fn is_rejected(&self, id: &str) -> bool {
        self.is_rejected(id)
    }

    fn mark_rejected(&mut self, id: &str) {
        self.mark_rejected(id);
    }

    fn offer_key_migration(
        &mut self,
        old_key: String,
        new_key: String,
        new_label: String,
        clone_source: bool,
    ) {
        self.offer_key_migration(old_key, new_key, new_label, clone_source);
    }
}













