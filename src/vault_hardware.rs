use super::*;

pub(super) const MAGIC: &[u8; 8] = b"BATATHW1";
const FILE_ERROR: &str = "msg.57e01695163fe00f";
const KEY_POLICY_ERROR: &str = "msg.21321c79e3e18dd0";
const HARDWARE_ERROR: &str = "msg.f004bc1a7612d6bb";
#[allow(dead_code)]
const TIMEOUT_ERROR: &str = "msg.87fac3cf2998037d";
#[cfg_attr(not(test), allow(dead_code))]
const MAX_HARDWARE_OUTPUT_BYTES: usize = 4096;

#[cfg(windows)]
#[path = "vault_hardware_process.rs"]
mod process;

#[cfg(windows)]
pub(crate) use process::{run_helper, HELPER_ARG};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Provider {
    SmartCard,
    Tpm,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Wrapper {
    provider: Provider,
    key: String,
    ciphertext: Vec<u8>,
}

fn suitable_key<T>(hardware_binding: bool, export_policy: std::result::Result<u32, T>) -> bool {
    hardware_binding && matches!(export_policy, Ok(0))
}

fn valid_key_name(key: &str) -> bool {
    !key.is_empty() && key.len() <= 256 && !key.starts_with('-') && !key.contains('\0')
}

#[cfg(any(target_os = "linux", test))]
fn zeroize_file_path(path: &std::path::Path) {
    use std::io::{Seek, SeekFrom, Write};
    if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open(path) {
        if let Ok(meta) = file.metadata() {
            let len = meta.len().min(1024 * 1024) as usize;
            if len > 0 {
                let _ = file.seek(SeekFrom::Start(0));
                let _ = file.write_all(&vec![0u8; len]);
                let _ = file.sync_all();
            }
        }
    }
    let _ = std::fs::remove_file(path);
}

#[cfg(any(target_os = "linux", test))]
struct ZeroizeFile(std::path::PathBuf);

#[cfg(any(target_os = "linux", test))]
impl Drop for ZeroizeFile {
    fn drop(&mut self) {
        zeroize_file_path(&self.0);
    }
}

#[cfg(any(target_os = "linux", test))]
fn read_bounded_output(path: &std::path::Path, max_bytes: usize) -> Result<Zeroizing<Vec<u8>>> {
    use std::io::Read;
    let file = std::fs::File::open(path)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text(HARDWARE_ERROR)))?;
    let mut output = Zeroizing::new(Vec::new());
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text(HARDWARE_ERROR)))?;
    anyhow::ensure!(
        output.len() <= max_bytes,
        crate::i18n::text(HARDWARE_ERROR)
    );
    Ok(output)
}

pub(super) fn wrap(
    provider: Provider,
    key: &str,
    factor: &[u8; 32],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Vec<u8>> {
    anyhow::ensure!(valid_key_name(key), crate::i18n::text(KEY_POLICY_ERROR));
    let ciphertext = crypt_with_pin(provider, key, factor, false, None, check_cancelled)?;
    let mut data = MAGIC.to_vec();
    serde_json::to_writer(
        &mut data,
        &Wrapper {
            provider,
            key: key.to_owned(),
            ciphertext: ciphertext.to_vec(),
        },
    )?;
    anyhow::ensure!(data.len() <= 4096);
    Ok(data)
}

#[allow(dead_code)]
pub(super) fn unwrap(
    data: &[u8],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Zeroizing<[u8; 32]>> {
    unwrap_with_pin(data, None, check_cancelled)
}

pub(super) fn unwrap_with_pin(
    data: &[u8],
    pin: Option<&Zeroizing<String>>,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Zeroizing<[u8; 32]>> {
    let wrapper: Wrapper =
        serde_json::from_slice(data.strip_prefix(MAGIC).context(crate::i18n::text(FILE_ERROR))?)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text(FILE_ERROR)))?;
    anyhow::ensure!(
        valid_key_name(&wrapper.key) && (256..=512).contains(&wrapper.ciphertext.len()),
        crate::i18n::text(FILE_ERROR)
    );
    let plaintext =
        crypt_with_pin(wrapper.provider, &wrapper.key, &wrapper.ciphertext, true, pin, check_cancelled)?;
    anyhow::ensure!(plaintext.len() == 32, crate::i18n::text(HARDWARE_ERROR));
    let mut factor = Zeroizing::new([0; 32]);
    factor.copy_from_slice(&plaintext);
    Ok(factor)
}

#[cfg(windows)]
fn crypt_with_pin(
    provider: Provider,
    key: &str,
    input: &[u8],
    decrypt: bool,
    _pin: Option<&Zeroizing<String>>,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Zeroizing<Vec<u8>>> {
    process::crypt(provider, key, input, decrypt, check_cancelled)
}

#[cfg(target_os = "linux")]
fn crypt_with_pin(
    provider: Provider,
    key: &str,
    input: &[u8],
    decrypt: bool,
    pin: Option<&Zeroizing<String>>,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Zeroizing<Vec<u8>>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    check_cancelled()?;
    let shm = std::path::Path::new("/dev/shm");
    let temp = if shm.is_dir() {
        tempfile::tempdir_in(shm).or_else(|_| tempfile::tempdir())?
    } else {
        tempfile::tempdir()?
    };
    let in_path = temp.path().join("in.bin");
    let out_path = temp.path().join("out.bin");
    let _in_guard = ZeroizeFile(in_path.clone());
    let _out_guard = ZeroizeFile(out_path.clone());
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&in_path)?;
        f.write_all(input)?;
    }

    let mut cmd = match provider {
        Provider::Tpm => {
            let tool = if decrypt {
                "tpm2_rsadecrypt"
            } else {
                "tpm2_rsaencrypt"
            };
            let mut c = Command::new(tool);
            c.args(["-c", key, "-s", "oaep-sha256", "-o"])
                .arg(&out_path)
                .arg(&in_path);
            c
        }
        Provider::SmartCard => {
            let mut c = Command::new("pkcs11-tool");
            c.arg(if decrypt { "--decrypt" } else { "--encrypt" });
            if decrypt {
                if let Some(pin_value) = pin.filter(|value| !value.is_empty()) {
                    c.env("QUASAR_PKCS11_PIN", pin_value.as_str());
                    c.args(["--login", "--pin", "env:QUASAR_PKCS11_PIN"]);
                } else if std::env::var_os("QUASAR_PKCS11_PIN").is_some() {
                    c.args(["--login", "--pin", "env:QUASAR_PKCS11_PIN"]);
                } else if std::env::var_os("PKCS11_PIN").is_some() {
                    c.args(["--login", "--pin", "env:PKCS11_PIN"]);
                } else {
                    c.arg("--login");
                }
            }
            c.args([
                "--mechanism",
                "RSA-PKCS-OAEP",
                "--hash-algorithm",
                "sha256",
                "--mgf",
                "MGF1-SHA256",
                "--label",
                key,
                "--input-file",
            ])
            .arg(&in_path)
            .arg("--output-file")
            .arg(&out_path);
            c
        }
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|_| anyhow::anyhow!(crate::i18n::text(HARDWARE_ERROR)))?;
    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.take(4096).read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).trim().to_owned()
        })
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Err(err) = check_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!(crate::i18n::text(TIMEOUT_ERROR));
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let stderr_tail = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let base = crate::i18n::text(HARDWARE_ERROR);
        if stderr_tail.is_empty() {
            bail!("{base}");
        }
        let first_line = stderr_tail.lines().next().unwrap_or("").trim();
        if first_line.is_empty() {
            bail!("{base}");
        }
        bail!("{base}: {first_line}");
    }
    read_bounded_output(&out_path, MAX_HARDWARE_OUTPUT_BYTES)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn crypt_with_pin(
    _: Provider,
    _: &str,
    _: &[u8],
    _: bool,
    _: Option<&Zeroizing<String>>,
    _: &impl Fn() -> Result<()>,
) -> Result<Zeroizing<Vec<u8>>> {
    bail!(crate::i18n::text(HARDWARE_ERROR))
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::Cryptography::*;

    struct Handle(usize);

    impl Drop for Handle {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe { NCryptFreeObject(self.0) };
            }
        }
    }

    fn property(handle: &Handle, name: windows_sys::core::PCWSTR) -> Result<u32> {
        let mut value = 0u32;
        let mut len = 0u32;
        let status = unsafe {
            NCryptGetProperty(
                handle.0,
                name,
                (&mut value as *mut u32).cast(),
                4,
                &mut len,
                0,
            )
        };
        anyhow::ensure!(status == 0 && len == 4);
        Ok(value)
    }

    fn hardware_binding(key: &Handle, provider: Provider) -> bool {
        let property = match provider {
            Provider::SmartCard => NCRYPT_SMARTCARD_GUID_PROPERTY,
            Provider::Tpm => NCRYPT_PCP_TPM2BNAME_PROPERTY,
        };
        let mut bytes = [0u8; 128];
        let mut size = 0;
        let status = unsafe {
            NCryptGetProperty(key.0, property, bytes.as_mut_ptr(), bytes.len() as u32, &mut size, 0)
        };
        let valid_size = match provider {
            Provider::SmartCard => size == 16,
            Provider::Tpm => (20..=bytes.len() as u32).contains(&size),
        };
        status == 0 && valid_size && bytes[..size as usize].iter().any(|&byte| byte != 0)
    }

    #[derive(Debug)]
    pub(super) enum Failure {
        UnsuitableKey,
        Unavailable,
    }

    pub(super) fn crypt(
        provider: Provider,
        name: &str,
        input: &[u8],
        decrypt: bool,
    ) -> std::result::Result<Zeroizing<Vec<u8>>, Failure> {
        let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let provider_name = match provider {
            Provider::SmartCard => MS_SMART_CARD_KEY_STORAGE_PROVIDER,
            Provider::Tpm => MS_PLATFORM_CRYPTO_PROVIDER,
        };
        let mut storage = Handle(0);
        let status = unsafe { NCryptOpenStorageProvider(&mut storage.0, provider_name, 0) };
        if status != 0 || storage.0 == 0 {
            return Err(Failure::Unavailable);
        }
        let mut key = Handle(0);
        let status = unsafe { NCryptOpenKey(storage.0, &mut key.0, name.as_ptr(), 0, 0) };
        if status != 0 || key.0 == 0 {
            return Err(Failure::Unavailable);
        }
        let hardware_provider = property(&storage, NCRYPT_IMPL_TYPE_PROPERTY)
            .is_ok_and(|flags| flags & NCRYPT_IMPL_HARDWARE_FLAG != 0);
        let supported_length = property(&key, NCRYPT_LENGTH_PROPERTY)
            .is_ok_and(|bits| (2048..=4096).contains(&bits));
        if !hardware_provider || !supported_length || !suitable_key(
            hardware_binding(&key, provider),
            property(&key, NCRYPT_EXPORT_POLICY_PROPERTY),
        ) {
            return Err(Failure::UnsuitableKey);
        }
        let padding = BCRYPT_OAEP_PADDING_INFO {
            pszAlgId: BCRYPT_SHA256_ALGORITHM,
            pbLabel: null_mut(),
            cbLabel: 0,
        };
        let mut result = Zeroizing::new(vec![0; 512]);
        let mut len = 0;
        let operation = if decrypt {
            NCryptDecrypt
        } else {
            NCryptEncrypt
        };
        let status = unsafe {
            operation(
                key.0,
                input.as_ptr(),
                input.len() as u32,
                (&padding as *const BCRYPT_OAEP_PADDING_INFO).cast(),
                result.as_mut_ptr(),
                result.len() as u32,
                &mut len,
                NCRYPT_PAD_OAEP_FLAG,
            )
        };
        let valid_length = if decrypt { len == 32 } else { (256..=512).contains(&len) };
        if status != 0 || !valid_length {
            return Err(Failure::Unavailable);
        }
        result.truncate(len as usize);
        Ok(result)
    }
}


