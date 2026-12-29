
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

#[cfg(target_os = "linux")]
const KEYRING_OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

#[cfg(any(target_os = "linux", test))]
fn keyring_timeout_error() -> anyhow::Error {
    let base = crate::i18n::text("msg.bf04d7db77104996");
    anyhow::anyhow!("{base} (keyring timeout)")
}

#[cfg(any(target_os = "linux", test))]
fn run_with_timeout<T: Send + 'static>(
    timeout: std::time::Duration,
    op: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("quasar-keyring-op".into())
        .spawn(move || {
            let _ = tx.send(op());
        })
        .map_err(|_| access_error())?;
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => Err(keyring_timeout_error()),
    }
}

fn entry_for_id(id: &str) -> Result<Entry> {
    
    #[cfg(all(not(test), target_os = "linux"))]
    {
        let id = id.to_owned();
        return run_with_timeout(KEYRING_OP_TIMEOUT, move || {
            Entry::new(SERVICE, &id).map_err(map_keyring_error)
        });
    }
    #[cfg(all(not(test), windows))]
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

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_dbus_locked_reply(output: &str) -> Option<bool> {
    for line in output.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("variant")
            .map(str::trim_start)
            .unwrap_or(trimmed);
        if let Some(value) = rest.strip_prefix("boolean ") {
            match value.trim() {
                "true" => return Some(true),
                "false" => return Some(false),
                _ => {}
            }
        }
    }
    None
}

#[cfg(any(target_os = "linux", test))]
fn run_bounded_stdout(program: &str, args: &[&str], timeout: std::time::Duration) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut stdout = child.stdout.take()?;
                let mut buf = Vec::new();
                let _ = stdout.by_ref().take(4096).read_to_end(&mut buf);
                return String::from_utf8(buf).ok();
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn probe_dbus_locked_with_program(program: &str, timeout: std::time::Duration) -> Option<bool> {
    let stdout = run_bounded_stdout(
        program,
        &[
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.secrets",
            "/org/freedesktop/secrets/aliases/default",
            "org.freedesktop.DBus.Properties.Get",
            "string:org.freedesktop.Secret.Collection",
            "string:Locked",
        ],
        timeout,
    )?;
    parse_dbus_locked_reply(&stdout)
}

#[cfg(target_os = "linux")]
fn try_unlock_default_collection() -> bool {
    let timeout = KEYRING_OP_TIMEOUT;
    if probe_dbus_locked_with_program("dbus-send", timeout) != Some(true) {
        return false;
    }
    if run_bounded_stdout(
        "dbus-send",
        &[
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.secrets",
            "/org/freedesktop/secrets",
            "org.freedesktop.Secret.Service.Unlock",
            "array:objpath:/org/freedesktop/secrets/aliases/default",
        ],
        timeout,
    )
    .is_some()
    {
        return true;
    }
    run_bounded_stdout("secret-tool", &["unlock"], timeout).is_some()
}

fn exists_sync(entry: &Entry) -> Result<bool> {
    match entry.get_attributes() {
        Ok(_) => Ok(true),
        #[cfg(target_os = "linux")]
        Err(Error::NoEntry) => {
            if try_unlock_default_collection() {
                match entry.get_attributes() {
                    Ok(_) => Ok(true),
                    Err(Error::NoEntry) => Ok(false),
                    Err(Error::Ambiguous(_)) => Ok(true),
                    Err(error) => Err(map_keyring_error(error)),
                }
            } else {
                Ok(false)
            }
        }
        #[cfg(not(target_os = "linux"))]
        Err(Error::NoEntry) => Ok(false),
        Err(Error::Ambiguous(_)) => Ok(true),
        Err(error) => Err(map_keyring_error(error)),
    }
}

#[cfg(all(not(test), target_os = "linux"))]
fn clone_linux_entry(entry: &Entry) -> Option<Entry> {
    entry
        .get_credential()
        .downcast_ref::<keyring::secret_service::SsCredential>()
        .map(|ss| Entry::new_with_credential(Box::new(ss.clone())))
}

pub(super) fn exists(entry: &Entry) -> Result<bool> {
    #[cfg(all(not(test), target_os = "linux"))]
    if let Some(cloned) = clone_linux_entry(entry) {
        return run_with_timeout(KEYRING_OP_TIMEOUT, move || exists_sync(&cloned));
    }
    exists_sync(entry)
}

fn read_sync(entry: &Entry) -> Result<Option<Zeroizing<String>>> {
    match entry.get_password() {
        Ok(password) => Ok(Some(Zeroizing::new(password))),
        #[cfg(target_os = "linux")]
        Err(Error::NoEntry) => {
            if try_unlock_default_collection() {
                match entry.get_password() {
                    Ok(password) => Ok(Some(Zeroizing::new(password))),
                    Err(Error::NoEntry) => Ok(None),
                    Err(Error::Ambiguous(_)) => {
                        clear_ambiguous(entry)?;
                        Ok(None)
                    }
                    Err(Error::BadEncoding(mut raw)) => {
                        raw.zeroize();
                        delete_sync(entry)?;
                        Ok(None)
                    }
                    Err(error) => Err(map_keyring_error(error)),
                }
            } else {
                Ok(None)
            }
        }
        #[cfg(not(target_os = "linux"))]
        Err(Error::NoEntry) => Ok(None),
        #[cfg(target_os = "linux")]
        Err(Error::Ambiguous(_)) => {
            clear_ambiguous(entry)?;
            Ok(None)
        }
        Err(Error::BadEncoding(mut raw)) => {
            raw.zeroize();
            delete_sync(entry)?;
            Ok(None)
        }
        Err(error) => Err(map_keyring_error(error)),
    }
}

pub(super) fn read(entry: &Entry) -> Result<Option<Zeroizing<String>>> {
    #[cfg(all(not(test), target_os = "linux"))]
    if let Some(cloned) = clone_linux_entry(entry) {
        return run_with_timeout(KEYRING_OP_TIMEOUT, move || read_sync(&cloned));
    }
    read_sync(entry)
}

fn save_sync(entry: &Entry, password: &str) -> Result<()> {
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

pub(super) fn save(entry: &Entry, password: &str) -> Result<()> {
    #[cfg(all(not(test), target_os = "linux"))]
    if let Some(cloned) = clone_linux_entry(entry) {
        let secret = Zeroizing::new(password.to_owned());
        return run_with_timeout(KEYRING_OP_TIMEOUT, move || save_sync(&cloned, &secret));
    }
    save_sync(entry, password)
}

fn delete_sync(entry: &Entry) -> Result<()> {
    match entry.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        #[cfg(target_os = "linux")]
        Err(Error::Ambiguous(_)) => clear_ambiguous(entry),
        Err(error) => Err(map_keyring_error(error)),
    }
}

pub(super) fn delete(entry: &Entry) -> Result<()> {
    #[cfg(all(not(test), target_os = "linux"))]
    if let Some(cloned) = clone_linux_entry(entry) {
        return run_with_timeout(KEYRING_OP_TIMEOUT, move || delete_sync(&cloned));
    }
    delete_sync(entry)
}




