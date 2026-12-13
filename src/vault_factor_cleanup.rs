use super::*;

const FILE_NAME: &str = "credentials.vault.factor-cleanup";
const MAX_JOURNAL_BYTES: u64 = 1024 * 1024;
const OLD_AAD: &[u8] = b"QUASAR/vault/factor-cleanup/v1/rolled-back";
const NEW_AAD: &[u8] = b"QUASAR/vault/factor-cleanup/v1/committed";
const ERROR: &str = "msg.351987c4ebc67679";

#[derive(Serialize, Deserialize)]
struct Entry {
    staged: PathBuf,
    destination: PathBuf,
    identity: [u64; 3],
    digest: [u8; 32],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sealed {
    nonce: [u8; 24],
    ciphertext: Vec<u8>,
}

impl Sealed {
    fn write(key: &[u8; 32], aad: &[u8], data: &[u8]) -> Result<Self> {
        let nonce = random()?;
        let ciphertext = XChaCha20Poly1305::new(key.into())
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: data, aad })
            .map_err(|_| anyhow::anyhow!(crate::i18n::text(ERROR)))?;
        Ok(Self { nonce, ciphertext })
    }

    fn open(&self, key: &[u8; 32], aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        XChaCha20Poly1305::new(key.into())
            .decrypt(
                XNonce::from_slice(&self.nonce),
                Payload {
                    msg: &self.ciphertext,
                    aad,
                },
            )
            .ok()
            .map(Zeroizing::new)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    rollback: Sealed,
    committed: Sealed,
}

pub(super) fn exists() -> bool {
    storage::path(FILE_NAME)
        .and_then(|path| Ok(path.try_exists()?))
        .unwrap_or(true)
}

pub(super) fn record<'a>(
    old_key: &[u8; 32],
    new_key: &[u8; 32],
    files: impl Iterator<Item = (&'a tempfile::NamedTempFile, &'a Path, &'a [u8])>,
) -> Result<()> {
    let entries = files
        .map(|(staged, destination, bytes)| {
            Ok(Entry {
                staged: staged.path().to_path_buf(),
                destination: destination.to_path_buf(),
                identity: file_identity(staged.as_file())?,
                digest: Sha256::digest(bytes).into(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let plaintext = Zeroizing::new(serde_json::to_vec(&entries)?);
    let bytes = serde_json::to_vec(&Journal {
        rollback: Sealed::write(old_key, OLD_AAD, &plaintext)?,
        committed: Sealed::write(new_key, NEW_AAD, &plaintext)?,
    })?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_JOURNAL_BYTES,
        crate::i18n::text(ERROR)
    );
    storage::write_atomic(&storage::path(FILE_NAME)?, &bytes, true, || Ok(()))
}

pub(super) fn finish(key: &[u8; 32]) -> Result<()> {
    finish_inner(key, CleanupMode::Strict).context(crate::i18n::text(ERROR))
}

pub(super) fn finish_for_protection_change(key: &[u8; 32]) -> Result<()> {
    finish_inner(key, CleanupMode::AllowMissingParent).context(crate::i18n::text(ERROR))
}

pub(super) fn forget_unreachable(key: &[u8; 32]) -> Result<()> {
    finish_inner(key, CleanupMode::ForgetUnreachable).context(crate::i18n::text(ERROR))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CleanupMode {
    Strict,
    AllowMissingParent,
    ForgetUnreachable,
}

fn finish_inner(key: &[u8; 32], mode: CleanupMode) -> Result<()> {
    let path = storage::path(FILE_NAME)?;
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(file.metadata()?.is_file(), crate::i18n::text(ERROR));
    let mut bytes = Vec::new();
    file.take(MAX_JOURNAL_BYTES + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_JOURNAL_BYTES,
        crate::i18n::text(ERROR)
    );
    let journal: Journal = serde_json::from_slice(&bytes)?;
    let (rollback, plaintext) = if let Some(data) = journal.rollback.open(key, OLD_AAD) {
        (true, data)
    } else {
        (
            false,
            journal
                .committed
                .open(key, NEW_AAD)
                .context(crate::i18n::text(ERROR))?,
        )
    };
    let entries: Vec<Entry> = serde_json::from_slice(&plaintext)?;
    anyhow::ensure!(matches!(entries.len(), 2 | 4), crate::i18n::text(ERROR));
    let mut first_error = None;
    for entry in entries {
        let missing_parent = entry
            .destination
            .parent()
            .is_some_and(|parent| !parent.exists());
        if let Err(error) = cleanup_entry(entry, rollback) {
            let skip = match mode {
                CleanupMode::Strict => false,
                CleanupMode::AllowMissingParent => missing_parent,
                CleanupMode::ForgetUnreachable => true,
            };
            if !skip {
                first_error.get_or_insert(error);
            }
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn cleanup_entry(entry: Entry, rollback: bool) -> Result<()> {
    anyhow::ensure!(
        destination(&entry.destination)? == entry.destination
            && entry.staged.parent() == entry.destination.parent()
            && entry
                .staged
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(".batat-factor-"))
            && entry.staged != entry.destination,
        crate::i18n::text(ERROR)
    );
    if rollback {
        remove_owned(&entry.destination, entry.identity, Some(entry.digest))?;
    }
    remove_owned(&entry.staged, entry.identity, None)
}

fn remove_owned(path: &Path, identity: [u64; 3], digest: Option<[u8; 32]>) -> Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !is_regular(&metadata) {
        return Ok(());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        };
        options
            .access_mode(FILE_GENERIC_READ | DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        #[cfg(unix)]
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !is_regular(&file.metadata()?) || file_identity(&file)? != identity {
        return Ok(());
    }
    if let Some(digest) = digest {
        let mut contents = Zeroizing::new(Vec::new());
        (&mut file)
            .take(MAX_FACTOR_FILE + 1)
            .read_to_end(&mut contents)?;
        if contents.len() as u64 > MAX_FACTOR_FILE || Sha256::digest(&*contents)[..] != digest {
            return Ok(());
        }
    }
    remove_file_handle(path, &file)
}

fn is_regular(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    metadata.is_file()
}

#[cfg(windows)]
fn file_identity(file: &File) -> std::io::Result<[u64; 3]> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if index == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            crate::i18n::text("msg.4d9c169f1ba3824e"),
        ));
    }
    let created = (u64::from(info.ftCreationTime.dwHighDateTime) << 32)
        | u64::from(info.ftCreationTime.dwLowDateTime);
    Ok([u64::from(info.dwVolumeSerialNumber), index, created])
}

#[cfg(any(unix, test))]
fn unix_created_stamp(created: std::io::Result<std::time::SystemTime>) -> std::io::Result<u64> {
    match created {
        Ok(time) => {
            let duration = time
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(std::io::Error::other)?;
            u64::try_from(duration.as_nanos()).map_err(std::io::Error::other)
        }
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => Ok(0),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn file_identity(file: &File) -> std::io::Result<[u64; 3]> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    let created = unix_created_stamp(metadata.created())?;
    Ok([metadata.dev(), metadata.ino(), created])
}

#[cfg(not(any(windows, unix)))]
fn file_identity(_: &File) -> std::io::Result<[u64; 3]> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

#[cfg(windows)]
fn remove_file_handle(_: &Path, file: &File) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
    };
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(unix)]
fn remove_file_handle(path: &Path, file: &File) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let path_meta = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !is_regular(&path_meta) {
        return Ok(());
    }
    let file_meta = file.metadata()?;
    if path_meta.dev() == file_meta.dev() && path_meta.ino() == file_meta.ino() {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

#[cfg(not(any(windows, unix)))]
fn remove_file_handle(path: &Path, file: &File) -> Result<()> {
    let path_meta = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if !is_regular(&path_meta) {
        return Ok(());
    }
    if same_file::Handle::from_file(file.try_clone()?)? == same_file::Handle::from_path(path)? {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}


