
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

#[cfg(not(windows))]
mod imp {
    use super::{open_with_key, seal_with_key};
    use anyhow::{bail, Result};
    use std::path::Path;
    use std::sync::{Mutex, OnceLock};

    const ENTROPY: &[u8] = b"CodeBase/vault/auto-unlock/v1";
    const KEYRING_SERVICE: &str = "CodeBase-dpapi-wrap";

    fn profile_account_for_dir(dir: &Path) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
        let mut hex = String::with_capacity(24);
        for byte in &digest[..12] {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        format!("profile-{hex}")
    }

    fn profile_account() -> Result<String> {
        let marker = crate::storage::path("profile-scope")?;
        let dir = marker.parent().unwrap_or(marker.as_path());
        Ok(profile_account_for_dir(dir))
    }

    

    

    #[cfg(not(test))]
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

    #[cfg(not(test))]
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

        let account = profile_account()?;
        let entry = keyring::Entry::new(KEYRING_SERVICE, &account).map_err(map_keyring_error)?;
        match entry.get_password() {
            Ok(raw) => {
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
            Err(keyring::Error::NoEntry) if create => {
                use rand_core::RngCore;
                let mut key = zeroize::Zeroizing::new([0u8; 32]);
                rand_core::OsRng.fill_bytes(&mut *key);
                let encoded =
                    zeroize::Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(&*key));
                entry.set_password(&encoded).map_err(map_keyring_error)?;
                Ok(key)
            }
            Err(error) => Err(map_keyring_error(error)),
        }
    }

    pub(crate) fn migrate_profile_key(old_dir: &Path, new_dir: &Path) {
        let old_account = profile_account_for_dir(old_dir);
        let new_account = profile_account_for_dir(new_dir);
        if old_account == new_account {
            return;
        }
        
        #[cfg(not(test))]
        {
            let Ok(old_entry) = keyring::Entry::new(KEYRING_SERVICE, &old_account) else {
                return;
            };
            let Ok(raw) = old_entry.get_password() else {
                return;
            };
            let encoded = zeroize::Zeroizing::new(raw);
            let Ok(new_entry) = keyring::Entry::new(KEYRING_SERVICE, &new_account) else {
                return;
            };
            if matches!(new_entry.get_password(), Err(keyring::Error::NoEntry)) {
                let _ = new_entry.set_password(&encoded);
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
        let key = master_key(false)?;
        open_with_key(&key, data, purpose)
    }
}

#[cfg(windows)]
pub(crate) fn migrate_profile_key(_old_dir: &std::path::Path, _new_dir: &std::path::Path) {}

#[cfg(not(windows))]
pub(crate) use imp::migrate_profile_key;

pub use imp::{protect, protect_for, unprotect, unprotect_for};




