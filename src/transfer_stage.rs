use crate::storage;
use anyhow::{bail, Context, Result};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Options {
    pub preserve_time: bool,
    pub resume: bool,
    pub overwrite: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            preserve_time: true,
            resume: true,
            overwrite: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub modified_ns: Option<u128>,
}
pub fn local_stamp(metadata: &std::fs::Metadata) -> Stamp {
    Stamp {
        size: metadata.len(),
        modified_ns: metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos()),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    version: u32,
    token: String,
    pub source: Stamp,
    local_identity: Option<FileIdentity>,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct FileIdentity {
    creation: Option<SystemTime>,
    device: Option<u64>,
    inode: Option<u64>,
}
fn file_identity(file: &File) -> Result<FileIdentity> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        bail!(crate::i18n::text("msg.784c9a69d0099d21"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            bail!(crate::i18n::text("msg.4991d5a5c0fd0e98"));
        }
        Ok(FileIdentity {
            creation: metadata.created().ok(),
            device: Some(metadata.dev()),
            inode: Some(metadata.ino()),
        })
    }
    #[cfg(windows)]
    {
        if crate::sftp::local_link_handle(file, &metadata) {
            bail!(crate::i18n::text("msg.25ccf765c2630076"));
        }
        Ok(FileIdentity {
            creation: metadata.created().ok(),
            device: None,
            inode: None,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(FileIdentity {
            creation: metadata.created().ok(),
            device: None,
            inode: None,
        })
    }
}

impl Checkpoint {
    pub fn new(source: Stamp) -> Result<Self> {
        let mut random = [0u8; 16];
        OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.611a671412c4195d")))?;
        let token = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .concat();
        Ok(Self {
            version: 1,
            token,
            source,
            local_identity: None,
        })
    }
    fn validate(&self) -> Result<()> {
        if self.version != 1
            || self.token.len() != 32
            || !self.token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            bail!(crate::i18n::text("msg.9154fa88131c160b"));
        }
        Ok(())
    }
    pub fn local_path(&self, destination: &Path) -> PathBuf {
        destination.with_file_name(format!(".codebase-{}.part", self.token))
    }
    pub fn remote_path(&self, destination: &str) -> String {
        let parent = destination.rsplit_once('/').map(|(p, _)| p).unwrap_or(".");
        format!("{parent}/.codebase-{}.part", self.token)
    }
    pub fn bind_local(&mut self, file: &File) -> Result<()> {
        self.local_identity = Some(file_identity(file)?);
        Ok(())
    }
    pub fn verify_local(&self, file: &File) -> Result<()> {
        if self.local_identity.as_ref() != Some(&file_identity(file)?) {
            bail!(crate::i18n::text("msg.1f88e71a42b4a10d"));
        }
        Ok(())
    }
    pub fn verify_source(&self, stamp: Stamp) -> Result<()> {
        if self.source != stamp {
            bail!(crate::i18n::text("msg.1befdd5947fb5797"));
        }
        Ok(())
    }
}

pub struct Slot {
    name: String,
    _lock: File,
}
impl Slot {
    pub fn open(direction: &str, server: &str, remote: &str, local: &Path) -> Result<Self> {
        let key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(direction, server, remote, local))?)
        );
        let lock = storage::path(&format!("transfers/{key}.lock"))?;
        std::fs::create_dir_all(
            lock.parent()
                .context(crate::i18n::text("msg.4964748cabe49b2e"))?,
        )?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock)?;
        fs2::FileExt::try_lock_exclusive(&file)
            .context(crate::i18n::text("msg.2123978ece610704"))?;
        Ok(Self {
            name: format!("transfers/{key}.json"),
            _lock: file,
        })
    }
    pub fn load(&self) -> Result<Option<Checkpoint>> {
        let value: Option<Checkpoint> = storage::load(&self.name)?;
        if let Some(value) = &value {
            value.validate()?;
        }
        Ok(value)
    }
    pub fn load_or_clear_corrupt(&self) -> Result<Option<Checkpoint>> {
        match self.load() {
            Ok(value) => Ok(value),
            Err(_) => {
                self.clear()?;
                Ok(None)
            }
        }
    }
    pub fn save(&self, checkpoint: &Checkpoint) -> Result<()> {
        storage::save(&self.name, checkpoint)
    }
    pub fn clear(&self) -> Result<()> {
        remove_local(&storage::path(&self.name)?)
    }
}

pub fn open_local(path: &Path, create: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    Ok(options.open(path)?)
}

pub fn prepare_download(
    slot: &Slot,
    destination: &Path,
    stamp: Stamp,
    resume: bool,
) -> Result<(PathBuf, File, u64)> {
    if !resume {
        discard_download(slot, destination)?;
    } else if let Some(previous) = slot.load_or_clear_corrupt()? {
        let part = previous.local_path(destination);
        if previous.verify_source(stamp).is_err() {
            let _ = discard_download(slot, destination);
        } else {
            match open_local(&part, false) {
                Ok(mut file) => {
                    if previous.verify_local(&file).is_ok() {
                        use std::io::{Seek, SeekFrom};
                        let offset = file.metadata()?.len();
                        if offset <= stamp.size {
                            file.seek(SeekFrom::Start(offset))?;
                            return Ok((part, file, offset));
                        }
                    }
                    drop(file);
                    let _ = discard_download(slot, destination);
                }
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    let _ = slot.clear();
                }
                Err(_) => {
                    let _ = discard_download(slot, destination);
                }
            }
        }
    }
    let mut checkpoint = Checkpoint::new(stamp)?;
    let part = checkpoint.local_path(destination);
    let file = open_local(&part, true)?;
    if let Err(error) = checkpoint
        .bind_local(&file)
        .and_then(|_| slot.save(&checkpoint))
    {
        drop(file);
        let _ = remove_local(&part);
        return Err(error);
    }
    Ok((part, file, 0))
}

pub fn discard_download(slot: &Slot, destination: &Path) -> Result<()> {
    let Some(previous) = slot.load_or_clear_corrupt()? else {
        return Ok(());
    };
    let part = previous.local_path(destination);
    match open_local(&part, false) {
        Ok(file) => {
            if previous.verify_local(&file).is_ok() {
                drop(file);
                remove_local(&part)?;
            }
        }
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {}
        Err(error) => return Err(error),
    }
    slot.clear()
}

pub fn remove_local(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub fn staging_name(name: &str) -> bool {
    name.strip_prefix(".codebase-")
        .and_then(|name| name.strip_suffix(".part"))
        .is_some_and(|token| {
            token.len() == 32 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

pub fn local_destination(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let basename = path
        .file_name()
        .context(crate::i18n::text("msg.a943a14641c3f82b"))?;
    Ok(std::fs::canonicalize(parent)?.join(basename))
}

pub fn require_new_local_destination(path: &Path, overwrite: bool) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() || crate::sftp::local_link(&metadata) => {
            bail!(crate::i18n::text("msg.dc2b104550f0ff2a"))
        }
        Ok(_) if !overwrite => bail!(crate::i18n::text("msg.a45ee17f681f2c89")),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub fn publish_local(part: &Path, destination: &Path, overwrite: bool) -> Result<()> {
    if !overwrite {
        return publish_local_atomic_skip(part, destination);
    }
    let mut path = tempfile::TempPath::try_from_path(part)?;
    path.disable_cleanup(true);
    path.persist(destination)
        .map_err(|error| error.error)
        .context(crate::i18n::text("msg.8c2ea888e9fa786f"))
}

#[cfg(any(unix, test))]
fn is_noclobber_fallback_error(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    if let Some(code) = error.raw_os_error() {
        if code == libc::EOPNOTSUPP
            || code == libc::ENOTSUP
            || code == libc::ENOSYS
            || code == libc::EXDEV
            || code == libc::EPERM
            || code == libc::EINVAL
        {
            return true;
        }
    }
    matches!(
        error.kind(),
        std::io::ErrorKind::Unsupported | std::io::ErrorKind::InvalidInput
    )
}

#[cfg(any(unix, test))]
fn publish_local_exclusive_rename_fallback(part: &Path, destination: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(destination) {
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "destination exists",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let marker = options.open(destination)?;
    drop(marker);
    if let Err(error) = std::fs::rename(part, destination) {
        let _ = std::fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}

#[cfg(any(unix, test))]
fn publish_local_noclobber_with<F>(part: &Path, destination: &Path, hard_link_fn: F) -> Result<()>
where
    F: FnOnce(&Path, &Path) -> std::io::Result<()>,
{
    match hard_link_fn(part, destination) {
        Ok(()) => {
            let _ = std::fs::remove_file(part);
            Ok(())
        }
        Err(error) if is_noclobber_fallback_error(&error) => {
            publish_local_exclusive_rename_fallback(part, destination)
                .context(crate::i18n::text("msg.8c2ea888e9fa786f"))
        }
        Err(error) => Err(error).context(crate::i18n::text("msg.8c2ea888e9fa786f")),
    }
}

fn publish_local_atomic_skip(part: &Path, destination: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        publish_local_noclobber_with(part, destination, |src, dst| std::fs::hard_link(src, dst))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
        let src: Vec<u16> = part
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `src` and `dst` are valid null-terminated UTF-16 strings for the duration of `MoveFileExW`.
        let ok = unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error())
                .context(crate::i18n::text("msg.8c2ea888e9fa786f"));
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let mut path = tempfile::TempPath::try_from_path(part)?;
        path.disable_cleanup(true);
        path.persist_noclobber(destination)
            .map_err(|error| error.error)
            .context(crate::i18n::text("msg.8c2ea888e9fa786f"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub struct RemoteReplacePlan {
    pub target_path: String,
    pub stage_path: String,
    pub backup_path: String,
}

#[allow(dead_code)]
impl RemoteReplacePlan {
    pub fn new(target_path: &str, stage_path: &str) -> Result<Self> {
        let mut random = [0u8; 8];
        OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.611a671412c4195d")))?;
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let parent = target_path.rsplit_once('/').map(|(p, _)| p).unwrap_or(".");
        let backup_path = if parent.is_empty() {
            format!("/.quasar-bak-{suffix}")
        } else {
            format!("{parent}/.quasar-bak-{suffix}")
        };
        Ok(Self {
            target_path: target_path.to_owned(),
            stage_path: stage_path.to_owned(),
            backup_path,
        })
    }
}

#[derive(Debug)]
#[allow(dead_code)]
pub struct RemoteReplaceRollbackError {
    pub source: anyhow::Error,
    pub recovery_path: String,
}

impl std::fmt::Display for RemoteReplaceRollbackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} (recovery_path: {})",
            self.source, self.recovery_path
        )
    }
}

impl std::error::Error for RemoteReplaceRollbackError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

#[allow(dead_code)]
pub fn execute_remote_replace_temp<R, U>(
    plan: &RemoteReplacePlan,
    mut rename: R,
    mut unlink: U,
) -> Result<()>
where
    R: FnMut(&str, &str) -> Result<()>,
    U: FnMut(&str) -> Result<()>,
{
    rename(&plan.target_path, &plan.backup_path)?;
    match rename(&plan.stage_path, &plan.target_path) {
        Ok(()) => {
            let _ = unlink(&plan.backup_path);
            Ok(())
        }
        Err(promote_err) => {
            if rename(&plan.backup_path, &plan.target_path).is_err() {
                return Err(anyhow::Error::new(RemoteReplaceRollbackError {
                    source: promote_err,
                    recovery_path: plan.backup_path.clone(),
                }));
            }
            Err(promote_err)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictSideMeta {
    pub host: String,
    pub path: String,
    pub size: Option<u64>,
    pub mtime: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictAction {
    Overwrite,
    Skip,
    RenameNew,
    OnlyIfNewer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictDecision {
    pub action: ConflictAction,
    pub apply_to_all: bool,
}

impl ConflictDecision {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(action: ConflictAction, apply_to_all: bool) -> Self {
        Self {
            action,
            apply_to_all,
        }
    }

    pub fn validate(&self, is_prod: bool) -> Result<()> {
        if !allows_apply_to_all(self.action, is_prod) && self.apply_to_all {
            bail!(crate::i18n::text(
                "msg.f3d2c63b2b9f9a2f"
            ));
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn sanitized(mut self, is_prod: bool) -> Self {
        if !allows_apply_to_all(self.action, is_prod) {
            self.apply_to_all = false;
        }
        self
    }
}

pub fn allows_apply_to_all(action: ConflictAction, is_prod: bool) -> bool {
    !(is_prod && action == ConflictAction::Overwrite)
}

#[allow(dead_code)]
pub fn is_prod_environment(environment: &str) -> bool {
    crate::env_labels::is_prod_environment(environment, None)
}

pub fn is_prod_environment_with_registry(
    environment: &str,
    registry: Option<&crate::env_labels::Registry>,
) -> bool {
    crate::env_labels::is_prod_environment(environment, registry)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictResolution {
    Overwrite,
    Skip,
    RenameTo(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictPrompt {
    pub id: u64,
    pub batch_id: u64,
    pub source: ConflictSideMeta,
    pub target: ConflictSideMeta,
    pub is_prod: bool,
}

impl ConflictPrompt {
    #[allow(dead_code)]
    pub fn allows_apply_to_all(&self, action: ConflictAction) -> bool {
        allows_apply_to_all(action, self.is_prod)
    }

    pub fn evaluate<F>(&self, decision: ConflictDecision, exists: F) -> Result<ConflictResolution>
    where
        F: FnMut(&str) -> bool,
    {
        decision.validate(self.is_prod)?;
        match decision.action {
            ConflictAction::Overwrite => Ok(ConflictResolution::Overwrite),
            ConflictAction::Skip => Ok(ConflictResolution::Skip),
            ConflictAction::OnlyIfNewer => match (self.source.mtime, self.target.mtime) {
                (Some(src), Some(dst)) if src > dst => Ok(ConflictResolution::Overwrite),
                _ => Ok(ConflictResolution::Skip),
            },
            ConflictAction::RenameNew => Ok(ConflictResolution::RenameTo(unique_conflict_path(
                &self.target.path,
                exists,
            ))),
        }
    }
}

pub fn unique_conflict_path<F>(target_path: &str, mut exists: F) -> String
where
    F: FnMut(&str) -> bool,
{
    let sep = if target_path.contains('\\') && !target_path.contains('/') {
        '\\'
    } else {
        '/'
    };
    let (parent, filename) = match target_path.rsplit_once(sep) {
        Some((p, f)) => (Some(p), f),
        None => (None, target_path),
    };
    let (stem, ext) = match filename.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (filename, None),
    };
    for index in 1..=9_999usize {
        let candidate_name = match ext {
            Some(e) => format!("{stem} ({index}).{e}"),
            None => format!("{stem} ({index})"),
        };
        let candidate = match parent {
            Some("") if sep == '/' => format!("/{candidate_name}"),
            Some(p) => format!("{p}{sep}{candidate_name}"),
            None => candidate_name,
        };
        if !exists(&candidate) {
            return candidate;
        }
    }
    match ext {
        Some(e) => format!("{target_path}.new.{e}"),
        None => format!("{target_path}.new"),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConflictBatchPolicy {
    remembered: Option<ConflictAction>,
    is_prod: bool,
}

impl ConflictBatchPolicy {
    pub fn new(is_prod: bool) -> Self {
        Self {
            remembered: None,
            is_prod,
        }
    }

    pub fn is_prod(&self) -> bool {
        self.is_prod
    }

    pub fn record(&mut self, decision: ConflictDecision) -> Result<()> {
        decision.validate(self.is_prod)?;
        if decision.apply_to_all {
            self.remembered = Some(decision.action);
        }
        Ok(())
    }

    pub fn remembered_action(&self) -> Option<ConflictAction> {
        self.remembered
            .filter(|&action| allows_apply_to_all(action, self.is_prod))
    }

    pub fn reset_remembered(&mut self) {
        self.remembered = None;
    }

    pub fn auto_decision(&self) -> Option<ConflictDecision> {
        self.remembered_action().map(|action| ConflictDecision {
            action,
            apply_to_all: true,
        })
    }
}

pub struct PendingConflict {
    pub prompt: ConflictPrompt,
    pub apply_to_all_checked: bool,
    pub error: String,
    pub owner_tab: Option<u64>,
    pub endpoint: Option<crate::transfer_queue::Endpoint>,
    reply: Option<std::sync::mpsc::SyncSender<Option<ConflictDecision>>>,
}

impl PendingConflict {
    pub fn new(
        prompt: ConflictPrompt,
    ) -> (Self, std::sync::mpsc::Receiver<Option<ConflictDecision>>) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        (Self::with_reply(prompt, tx), rx)
    }

    pub fn with_reply(
        prompt: ConflictPrompt,
        reply: std::sync::mpsc::SyncSender<Option<ConflictDecision>>,
    ) -> Self {
        Self {
            prompt,
            apply_to_all_checked: false,
            error: String::new(),
            owner_tab: None,
            endpoint: None,
            reply: Some(reply),
        }
    }

    pub fn with_scope(
        mut self,
        owner_tab: Option<u64>,
        endpoint: Option<crate::transfer_queue::Endpoint>,
    ) -> Self {
        self.owner_tab = owner_tab;
        self.endpoint = endpoint;
        self
    }

    pub fn submit(&mut self, action: ConflictAction) -> Result<ConflictDecision> {
        let decision = ConflictDecision {
            action,
            apply_to_all: self.apply_to_all_checked,
        };
        if let Err(error) = decision.validate(self.prompt.is_prod) {
            self.error = format!("{error:#}");
            return Err(error);
        }
        self.error.clear();
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(Some(decision));
        }
        Ok(decision)
    }

    pub fn cancel(&mut self) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(None);
        }
    }
}

impl Drop for PendingConflict {
    fn drop(&mut self) {
        self.cancel();
    }
}


