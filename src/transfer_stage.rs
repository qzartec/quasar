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
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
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
    } else if let Some(previous) = slot.load()? {
        let part = previous.local_path(destination);
        previous.verify_source(stamp)?;
        match open_local(&part, false) {
            Ok(file) => {
                previous.verify_local(&file)?;
                let offset = file.metadata()?.len();
                return Ok((part, file, offset));
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {}
            Err(error) => return Err(error),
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
    let mut path = tempfile::TempPath::try_from_path(part)?;
    path.disable_cleanup(true);
    let result = if overwrite {
        path.persist(destination)
    } else {
        path.persist_noclobber(destination)
    };
    result
        .map_err(|error| error.error)
        .context(crate::i18n::text("msg.8c2ea888e9fa786f"))
}


