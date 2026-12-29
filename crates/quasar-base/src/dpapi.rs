
#[cfg(windows)]
mod imp {
    use anyhow::{bail, Context, Result};
    use std::{ffi::c_void, ptr};

    #[repr(C)]
    struct DataBlob {
        size: u32,
        data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            data_in: *const DataBlob,
            description: *const u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            data_in: *const DataBlob,
            description: *mut *mut u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(pointer: *mut c_void) -> *mut c_void;
    }

    const ENTROPY: &[u8] = b"CodeBase/vault/auto-unlock/v1";
    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    fn blob(bytes: &[u8]) -> Result<DataBlob> {
        Ok(DataBlob {
            size: u32::try_from(bytes.len()).context(crate::i18n::text("msg.926169dbe9e9e06c"))?,
            data: bytes.as_ptr() as *mut u8,
        })
    }

    struct LocalFreeGuard {
        data: *mut u8,
        size: usize,
        zeroize: bool,
    }

    impl Drop for LocalFreeGuard {
        fn drop(&mut self) {
            unsafe {
                if self.zeroize && self.size > 0 && !self.data.is_null() {
                    use zeroize::Zeroize;
                    std::slice::from_raw_parts_mut(self.data, self.size).zeroize();
                }
                if !self.data.is_null() {
                    LocalFree(self.data.cast());
                }
            }
        }
    }

    fn copy_blob_bytes(output: &DataBlob) -> Vec<u8> {
        if output.size > 0 && !output.data.is_null() {
            unsafe { std::slice::from_raw_parts(output.data, output.size as usize).to_vec() }
        } else {
            Vec::new()
        }
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        protect_for(data, ENTROPY)
    }

    pub fn protect_for(data: &[u8], purpose: &[u8]) -> Result<Vec<u8>> {
        unsafe {
            let input = blob(data)?;
            let entropy = blob(purpose)?;
            let mut output = DataBlob {
                size: 0,
                data: ptr::null_mut(),
            };
            if CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ) == 0
            {
                bail!(crate::tr_format!(
                    "msg.d4c443bf2ea6a8e2",
                    std::io::Error::last_os_error()
                ));
            }
            let _guard = LocalFreeGuard {
                data: output.data,
                size: output.size as usize,
                zeroize: false,
            };
            Ok(copy_blob_bytes(&output))
        }
    }

    pub fn unprotect(data: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        unprotect_for(data, ENTROPY)
    }

    pub fn unprotect_for(data: &[u8], purpose: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        unsafe {
            let input = blob(data)?;
            let entropy = blob(purpose)?;
            let mut output = DataBlob {
                size: 0,
                data: ptr::null_mut(),
            };
            if CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ) == 0
            {
                bail!(crate::tr_format!(
                    "msg.181ca81401a8041e",
                    std::io::Error::last_os_error()
                ));
            }
            let _guard = LocalFreeGuard {
                data: output.data,
                size: output.size as usize,
                zeroize: true,
            };
            Ok(zeroize::Zeroizing::new(copy_blob_bytes(&output)))
        }
    }
}

#[allow(dead_code)]
const PORTABLE_MAGIC: &[u8; 4] = b"QDP1";

#[allow(dead_code)]
fn derive_purpose_key(master: &[u8; 32], purpose: &[u8]) -> zeroize::Zeroizing<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(master);
    hasher.update([0u8]);
    hasher.update(purpose);
    let mut out = zeroize::Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&hasher.finalize());
    out
}

#[allow(dead_code)]
fn seal_with_key(master: &[u8; 32], data: &[u8], purpose: &[u8]) -> anyhow::Result<Vec<u8>> {
    use chacha20poly1305::{
        aead::{Aead, KeyInit, Payload},
        ChaCha20Poly1305, Nonce,
    };
    use rand_core::RngCore;
    let subkey = derive_purpose_key(master, purpose);
    let cipher = ChaCha20Poly1305::new((&*subkey).into());
    let mut nonce_bytes = [0u8; 12];
    rand_core::OsRng.fill_bytes(&mut nonce_bytes);
    let encrypted = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: data,
                aad: purpose,
            },
        )
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ea198ea8c24edb99")))?;
    let mut out = Vec::with_capacity(PORTABLE_MAGIC.len() + nonce_bytes.len() + encrypted.len());
    out.extend_from_slice(PORTABLE_MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&encrypted);
    Ok(out)
}

#[allow(dead_code)]
fn open_with_key(
    master: &[u8; 32],
    data: &[u8],
    purpose: &[u8],
) -> anyhow::Result<zeroize::Zeroizing<Vec<u8>>> {
    use chacha20poly1305::{
        aead::{Aead, KeyInit, Payload},
        ChaCha20Poly1305, Nonce,
    };
    if data.len() < PORTABLE_MAGIC.len() + 12 + 16 || &data[..4] != PORTABLE_MAGIC {
        anyhow::bail!(crate::i18n::text("msg.ea198ea8c24edb99"));
    }
    let subkey = derive_purpose_key(master, purpose);
    let cipher = ChaCha20Poly1305::new((&*subkey).into());
    let decrypted = cipher
        .decrypt(
            Nonce::from_slice(&data[4..16]),
            Payload {
                msg: &data[16..],
                aad: purpose,
            },
        )
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ea198ea8c24edb99")))?;
    Ok(zeroize::Zeroizing::new(decrypted))
}

#[cfg(all(not(windows), target_os = "linux"))]
const KEYRING_OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

#[cfg(any(all(not(windows), target_os = "linux"), test))]
fn run_keyring_with_timeout<T: Send + 'static>(
    timeout: std::time::Duration,
    op: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("quasar-dpapi-keyring".into())
        .spawn(move || {
            let _ = tx.send(op());
        })
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ea198ea8c24edb99")))?;
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => {
            let base = crate::i18n::text("msg.ea198ea8c24edb99");
            Err(anyhow::anyhow!("{base} (keyring timeout)"))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{open_with_key, seal_with_key};
    use anyhow::{bail, Result};
    use std::path::Path;
    use std::sync::{Mutex, OnceLock};

    const ENTROPY: &[u8] = b"CodeBase/vault/auto-unlock/v1";
    const KEYRING_SERVICE: &str = "CodeBase-dpapi-wrap";

    fn profile_account_for_dir_raw(dir: &Path) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
        let mut hex = String::with_capacity(24);
        for byte in &digest[..12] {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        format!("profile-{hex}")
    }

    fn profile_account_for_dir(dir: &Path) -> String {
        let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        profile_account_for_dir_raw(&canonical)
    }

    fn profile_accounts() -> Result<Vec<String>> {
        let marker = crate::storage::path("profile-scope")?;
        let dir = marker.parent().unwrap_or(marker.as_path());
        let primary = profile_account_for_dir(dir);
        let legacy = profile_account_for_dir_raw(dir);
        let mut accounts = vec![primary];
        if !accounts.contains(&legacy) {
            accounts.push(legacy);
        }
        Ok(accounts)
    }

    fn profile_account() -> Result<String> {
        let marker = crate::storage::path("profile-scope")?;
        let dir = marker.parent().unwrap_or(marker.as_path());
        Ok(profile_account_for_dir(dir))
    }

    #[cfg(any(test, feature = "test-support"))]
    fn test_keys() -> &'static Mutex<std::collections::HashMap<String, [u8; 32]>> {
        static TEST_KEYS: OnceLock<Mutex<std::collections::HashMap<String, [u8; 32]>>> =
            OnceLock::new();
        TEST_KEYS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
    }

    #[cfg(any(test, feature = "test-support"))]
    fn master_key(_create: bool) -> Result<zeroize::Zeroizing<[u8; 32]>> {
        let accounts = profile_accounts()?;
        let mut guard = test_keys().lock().unwrap_or_else(|e| e.into_inner());
        for account in &accounts {
            if let Some(key) = guard.get(account).copied() {
                return Ok(zeroize::Zeroizing::new(key));
            }
        }
        let Some(account) = accounts.into_iter().next() else {
            bail!(crate::i18n::text("msg.ea198ea8c24edb99"));
        };
        let key = guard.entry(account).or_insert_with(|| {
            use rand_core::RngCore;
            let mut buf = [0u8; 32];
            rand_core::OsRng.fill_bytes(&mut buf);
            buf
        });
        Ok(zeroize::Zeroizing::new(*key))
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn map_keyring_error(error: keyring::Error) -> anyhow::Error {
        let base = crate::i18n::text("msg.ea198ea8c24edb99");
        match error {
            keyring::Error::NoStorageAccess(_) => {
                anyhow::anyhow!("{base} (keyring storage access unavailable)")
            }
            keyring::Error::Ambiguous(_) => {
                anyhow::anyhow!("{base} (ambiguous keyring entry)")
            }
            _ => anyhow::anyhow!("{base}"),
        }
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn decode_master_key(raw: String) -> Result<zeroize::Zeroizing<[u8; 32]>> {
        use base64::Engine;
        let encoded = zeroize::Zeroizing::new(raw);
        let decoded = zeroize::Zeroizing::new(
            base64::engine::general_purpose::STANDARD
                .decode(encoded.trim())
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.ea198ea8c24edb99")))?,
        );
        if decoded.len() != 32 {
            bail!(crate::i18n::text("msg.ea198ea8c24edb99"));
        }
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&decoded);
        Ok(key)
    }

    #[cfg(all(not(any(test, feature = "test-support")), target_os = "linux"))]
    fn clear_ambiguous_entry(entry: &keyring::Entry) -> Result<()> {
        let credential = entry.get_credential();
        let ss = credential
            .downcast_ref::<keyring::secret_service::SsCredential>()
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.ea198ea8c24edb99")))?;
        ss.delete_all_passwords().map_err(map_keyring_error)
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn candidate_keys_for_account_sync(account: &str) -> Result<Vec<zeroize::Zeroizing<[u8; 32]>>> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, account).map_err(map_keyring_error)?;
        match entry.get_password() {
            Ok(raw) => Ok(vec![decode_master_key(raw)?]),
            Err(keyring::Error::NoEntry) => Ok(Vec::new()),
            Err(keyring::Error::Ambiguous(candidates)) => {
                let mut keys = Vec::new();
                for candidate in candidates {
                    if let Ok(raw) = candidate.get_password() {
                        if let Ok(key) = decode_master_key(raw) {
                            keys.push(key);
                        }
                    }
                }
                Ok(keys)
            }
            Err(error) => Err(map_keyring_error(error)),
        }
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn candidate_keys_for_account(account: &str) -> Result<Vec<zeroize::Zeroizing<[u8; 32]>>> {
        #[cfg(target_os = "linux")]
        {
            let account = account.to_owned();
            return super::run_keyring_with_timeout(super::KEYRING_OP_TIMEOUT, move || {
                candidate_keys_for_account_sync(&account)
            });
        }
        #[cfg(not(target_os = "linux"))]
        candidate_keys_for_account_sync(account)
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn save_master_key_for_account_sync(account: &str, encoded: &str) -> Result<()> {
        let entry = keyring::Entry::new(KEYRING_SERVICE, account).map_err(map_keyring_error)?;
        match entry.set_password(encoded) {
            Ok(()) => Ok(()),
            #[cfg(target_os = "linux")]
            Err(keyring::Error::Ambiguous(_)) => {
                clear_ambiguous_entry(&entry)?;
                entry.set_password(encoded).map_err(map_keyring_error)?;
                Ok(())
            }
            Err(error) => Err(map_keyring_error(error)),
        }
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn save_master_key_for_account(
        account: &str,
        encoded: zeroize::Zeroizing<String>,
    ) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            let account = account.to_owned();
            return super::run_keyring_with_timeout(super::KEYRING_OP_TIMEOUT, move || {
                save_master_key_for_account_sync(&account, &encoded)
            });
        }
        #[cfg(not(target_os = "linux"))]
        save_master_key_for_account_sync(account, &encoded)
    }

    #[cfg(not(any(test, feature = "test-support")))]
    fn master_key(create: bool) -> Result<zeroize::Zeroizing<[u8; 32]>> {
        use base64::Engine;
        static MASTER_KEY_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let _guard = MASTER_KEY_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let _file_lock = if create {
            if let Ok(lock_path) = crate::storage::path("dpapi-master.lock") {
                if let Some(parent) = lock_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(file) = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&lock_path)
                {
                    let _ = crate::storage::lock_exclusive_with_timeout(
                        &file,
                        std::time::Duration::from_secs(5),
                    );
                    Some(file)
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let accounts = profile_accounts()?;
        for account in &accounts {
            let keys = candidate_keys_for_account(account)?;
            if let Some(key) = keys.into_iter().next() {
                return Ok(key);
            }
        }
        if !create {
            return Err(map_keyring_error(keyring::Error::NoEntry));
        }
        let account = profile_account()?;
        use rand_core::RngCore;
        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        rand_core::OsRng.fill_bytes(&mut *key);
        let encoded =
            zeroize::Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(&*key));
        save_master_key_for_account(&account, encoded)?;
        Ok(key)
    }

    pub fn migrate_profile_key(old_dir: &Path, new_dir: &Path) {
        let mut old_accounts = vec![profile_account_for_dir(old_dir)];
        let old_raw = profile_account_for_dir_raw(old_dir);
        if !old_accounts.contains(&old_raw) {
            old_accounts.push(old_raw);
        }
        let new_account = profile_account_for_dir(new_dir);
        if old_accounts.iter().any(|a| a == &new_account) {
            return;
        }
        #[cfg(any(test, feature = "test-support"))]
        {
            let mut guard = test_keys().lock().unwrap_or_else(|e| e.into_inner());
            for old_account in &old_accounts {
                if let Some(key) = guard.get(old_account).copied() {
                    guard.entry(new_account).or_insert(key);
                    break;
                }
            }
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            use base64::Engine;
            let Ok(existing_new) = candidate_keys_for_account(&new_account) else {
                return;
            };
            if !existing_new.is_empty() {
                return;
            }
            for old_account in &old_accounts {
                let Ok(keys) = candidate_keys_for_account(old_account) else {
                    continue;
                };
                let Some(key) = keys.into_iter().next() else {
                    continue;
                };
                let encoded = zeroize::Zeroizing::new(
                    base64::engine::general_purpose::STANDARD.encode(&*key),
                );
                let _ = save_master_key_for_account(&new_account, encoded);
                break;
            }
        }
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        protect_for(data, ENTROPY)
    }

    pub fn unprotect(data: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        unprotect_for(data, ENTROPY)
    }

    pub fn protect_for(data: &[u8], purpose: &[u8]) -> Result<Vec<u8>> {
        let key = master_key(true)?;
        seal_with_key(&key, data, purpose)
    }

    pub fn unprotect_for(data: &[u8], purpose: &[u8]) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        #[cfg(not(any(test, feature = "test-support")))]
        {
            let accounts = profile_accounts()?;
            let mut last_error = None;
            for account in &accounts {
                match candidate_keys_for_account(account) {
                    Ok(keys) => {
                        for key in keys {
                            match open_with_key(&key, data, purpose) {
                                Ok(plain) => return Ok(plain),
                                Err(error) => last_error = Some(error),
                            }
                        }
                    }
                    Err(error) => last_error = Some(error),
                }
            }
            return Err(last_error.unwrap_or_else(|| map_keyring_error(keyring::Error::NoEntry)));
        }
        #[cfg(any(test, feature = "test-support"))]
        {
            let key = master_key(false)?;
            open_with_key(&key, data, purpose)
        }
    }
}

#[cfg(windows)]
pub fn migrate_profile_key(_old_dir: &std::path::Path, _new_dir: &std::path::Path) {}

#[cfg(not(windows))]
pub use imp::migrate_profile_key;

pub use imp::{protect, protect_for, unprotect, unprotect_for};




