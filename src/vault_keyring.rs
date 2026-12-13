
use super::{storage, FILE};
use anyhow::Result;
use keyring::{Entry, Error};
use sha2::{Digest, Sha256};
use std::path::Path;
use zeroize::{Zeroize, Zeroizing};

const SERVICE: &str = "QUASAR.vault.master-password";

fn access_error() -> anyhow::Error {
    anyhow::anyhow!(crate::i18n::text("msg.bf04d7db77104996"))
}

fn map_keyring_error(error: Error) -> anyhow::Error {
    let base = crate::i18n::text("msg.bf04d7db77104996");
    match error {
        Error::TooLong(_, limit) => {
            anyhow::anyhow!("{base} (limit {limit} bytes)")
        }
        Error::NoStorageAccess(_) => {
            anyhow::anyhow!("{base} (storage access unavailable)")
        }
        _ => access_error(),
    }
}

fn vault_id(path: &Path) -> Result<String> {
    let canonical = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or_else(access_error)?;
            let name = path.file_name().ok_or_else(access_error)?;
            parent.canonicalize().map_err(|_| access_error())?.join(name)
        }
        Err(_) => return Err(access_error()),
    };
    Ok(format!("{:x}", Sha256::digest(canonical.as_os_str().as_encoded_bytes())))
}

pub(super) fn supported() -> bool {
    
    #[cfg(all(not(test), any(windows, target_os = "linux")))]
    return !storage::is_temporary();
    #[cfg(not(any(test, windows, target_os = "linux")))]
    return false;
}

pub(super) fn entry() -> Result<Entry> {
    if !supported() {
        return Err(access_error());
    }
    let id = vault_id(&storage::path(FILE).map_err(|_| access_error())?)?;
    entry_for_id(&id)
}

fn entry_for_id(id: &str) -> Result<Entry> {
    
    #[cfg(all(not(test), any(windows, target_os = "linux")))]
    return Entry::new(SERVICE, id).map_err(map_keyring_error);
    #[cfg(not(any(test, windows, target_os = "linux")))]
    {
        let _ = id;
        Err(access_error())
    }
}

pub(super) fn migrate_directory(old_dir: &Path, new_dir: &Path) {
    if !supported() {
        return;
    }
    let old_vault = old_dir.join(FILE);
    let new_vault = new_dir.join(FILE);
    if !new_vault.is_file() {
        return;
    }
    let Ok(old_id) = vault_id(&old_vault) else {
        return;
    };
    let Ok(new_id) = vault_id(&new_vault) else {
        return;
    };
    if old_id == new_id {
        return;
    }
    let (Ok(old_entry), Ok(new_entry)) = (entry_for_id(&old_id), entry_for_id(&new_id)) else {
        return;
    };
    if matches!(exists(&new_entry), Ok(true)) {
        return;
    }
    if let Ok(Some(password)) = read(&old_entry) {
        if !password.is_empty() {
            let _ = save(&new_entry, &password);
        }
    }
}





#[cfg(target_os = "linux")]
fn clear_ambiguous(entry: &Entry) -> Result<()> {
    let credential = entry.get_credential();
    let ss = credential
        .downcast_ref::<keyring::secret_service::SsCredential>()
        .ok_or_else(access_error)?;
    ss.delete_all_passwords().map_err(|_| access_error())
}

pub(super) fn exists(entry: &Entry) -> Result<bool> {
    match entry.get_attributes() {
        Ok(_) => Ok(true),
        Err(Error::NoEntry) => Ok(false),
        Err(Error::Ambiguous(_)) => Ok(true),
        Err(error) => Err(map_keyring_error(error)),
    }
}

pub(super) fn read(entry: &Entry) -> Result<Option<Zeroizing<String>>> {
    match entry.get_password() {
        Ok(password) => Ok(Some(Zeroizing::new(password))),
        Err(Error::NoEntry) => Ok(None),
        #[cfg(target_os = "linux")]
        Err(Error::Ambiguous(_)) => {
            clear_ambiguous(entry)?;
            Ok(None)
        }
        Err(Error::BadEncoding(mut raw)) => {
            raw.zeroize();
            delete(entry)?;
            Ok(None)
        }
        Err(error) => Err(map_keyring_error(error)),
    }
}

pub(super) fn save(entry: &Entry, password: &str) -> Result<()> {
    match entry.set_password(password) {
        Ok(()) => Ok(()),
        #[cfg(target_os = "linux")]
        Err(Error::Ambiguous(_)) => {
            clear_ambiguous(entry)?;
            entry.set_password(password).map_err(map_keyring_error)
        }
        Err(error) => Err(map_keyring_error(error)),
    }
}

pub(super) fn delete(entry: &Entry) -> Result<()> {
    match entry.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        #[cfg(target_os = "linux")]
        Err(Error::Ambiguous(_)) => clear_ambiguous(entry),
        Err(error) => Err(map_keyring_error(error)),
    }
}


