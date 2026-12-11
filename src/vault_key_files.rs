use super::*;
use std::io::Write;

#[path = "vault_factor_cleanup.rs"]
mod factor_cleanup;

pub(super) fn cleanup_pending() -> bool {
    factor_cleanup::exists()
}

pub(super) fn finish_cleanup(key: &[u8; 32]) -> Result<()> {
    factor_cleanup::finish(key)
}

const MAGIC: &[u8; 8] = b"BATATKF1";
const SLOT_AAD: &[u8] = b"QUASAR/vault/v2/slot/Argon2id-v19-m65536-t3-p1/XChaCha20Poly1305";
pub(super) const DATA_AAD: &[u8] = b"QUASAR/vault/v2/data/XChaCha20Poly1305";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Slot {
    salt: [u8; 16],
    nonce: [u8; 24],
    wrapped: Vec<u8>,
}

impl Slot {
    pub(super) fn valid(&self) -> bool {
        self.wrapped.len() == 48
    }

    fn cipher(&self, password: &str, factor: &[u8; 32]) -> Result<XChaCha20Poly1305> {
        let params = Params::new(65_536, 3, 1, Some(32))?;
        let argon = Argon2::new_with_secret(factor, Algorithm::Argon2id, Version::V0x13, params)?;
        let mut key = Zeroizing::new([0; 32]);
        argon.hash_password_into(password.as_bytes(), &self.salt, &mut key[..])?;
        Ok(XChaCha20Poly1305::new((&*key).into()))
    }

    pub(super) fn wrap(password: &str, factor: &[u8; 32], data_key: &[u8; 32]) -> Result<Self> {
        let mut slot = Self {
            salt: random()?,
            nonce: random()?,
            wrapped: Vec::new(),
        };
        slot.wrapped = slot
            .cipher(password, factor)?
            .encrypt(
                XNonce::from_slice(&slot.nonce),
                Payload {
                    msg: data_key,
                    aad: SLOT_AAD,
                },
            )
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.3411502266bef78f")))?;
        Ok(slot)
    }

    fn unwrap(&self, password: &str, factor: &[u8; 32]) -> Result<Option<Zeroizing<[u8; 32]>>> {
        let Ok(plaintext) = self.cipher(password, factor)?.decrypt(
            XNonce::from_slice(&self.nonce),
            Payload { msg: &self.wrapped, aad: SLOT_AAD },
        ) else {
            return Ok(None);
        };
        let plaintext = Zeroizing::new(plaintext);
        let Ok(bytes) = <&[u8; 32]>::try_from(plaintext.as_slice()) else {
            return Ok(None);
        };
        Ok(Some(Zeroizing::new(*bytes)))
    }
}

const SHARE_MAGIC: &[u8; 8] = b"BATATSS1";
const MAX_FACTOR_FILE: u64 = 4096;
const FILE_ERROR: &str = "msg.57e01695163fe00f";
const ROLLBACK_FILE: &str = "credentials.vault.rollback";

#[derive(Clone)]
pub(super) struct Protection {
    pub primary: PathBuf,
    pub recovery: Vec<PathBuf>,
    pub hardware: Option<(hardware::Provider, String)>,
}

fn read_bytes(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let file = File::open(path)?;
    anyhow::ensure!(file.metadata()?.is_file());
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_FACTOR_FILE as usize + 1));
    file.take(MAX_FACTOR_FILE + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= MAX_FACTOR_FILE);
    Ok(bytes)
}



pub(super) fn read_factors_cancellable(
    paths: &[PathBuf],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Zeroizing<[u8; 32]>> {
    check_cancelled()?;
    let file_error = |_| anyhow::anyhow!(crate::i18n::text(FILE_ERROR));
    let ordinary = |bytes: &[u8]| bytes.len() == 40 && bytes.starts_with(MAGIC);
    match paths {
        [path] => {
            let bytes = read_bytes(path).map_err(file_error)?;
            if bytes.starts_with(hardware::MAGIC) {
                return hardware::unwrap(&bytes, check_cancelled);
            }
            anyhow::ensure!(ordinary(&bytes), crate::i18n::text(FILE_ERROR));
            let mut factor = Zeroizing::new([0; 32]);
            factor.copy_from_slice(&bytes[8..]);
            Ok(factor)
        }
        [left, right] => {
            let left = read_bytes(left).map_err(file_error)?;
            let right = read_bytes(right).map_err(file_error)?;
            anyhow::ensure!(
                !(ordinary(&left) && ordinary(&right)),
                crate::i18n::text("msg.8bda28167aa63478")
            );
            decode_recovery_pair(&left, &right).map_err(file_error)
        }
        _ => bail!(crate::i18n::text(FILE_ERROR)),
    }
}

fn decode_recovery_pair(left: &[u8], right: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    fn mnemonic(bytes: &[u8]) -> Result<&str> {
        let phrase = std::str::from_utf8(bytes.strip_prefix(SHARE_MAGIC).context("share header")?)?.trim();
        anyhow::ensure!(phrase.split_ascii_whitespace().count() == 33);
        let share = slip39_core::Share::from_mnemonic(phrase)?;
        let header = share.header();
        anyhow::ensure!(
            header.iteration_exponent == 1
                && header.group_threshold == 1
                && header.group_count == 1
                && header.member_threshold == 2
        );
        Ok(phrase)
    }

    let combined = Zeroizing::new(slip39_core::combine_mnemonics(&[mnemonic(left)?, mnemonic(right)?], b"")?);
    anyhow::ensure!(combined.len() == 32);
    let mut factor = Zeroizing::new([0; 32]);
    factor.copy_from_slice(&combined);
    Ok(factor)
}

fn file_bytes(prefix: &[u8; 8], payload: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut encoded = Zeroizing::new(Vec::with_capacity(prefix.len() + payload.len()));
    encoded.extend_from_slice(prefix);
    encoded.extend_from_slice(payload);
    encoded
}

fn split_recovery(factor: &[u8; 32]) -> Result<Vec<Zeroizing<Vec<u8>>>> {
    let groups = Zeroizing::new(slip39_core::generate_mnemonics(
        1,
        &[slip39_core::GroupSpec::new(2, 3)],
        factor,
        b"",
        true,
        1,
    )?);
    Ok(groups[0]
        .iter()
        .map(|phrase| file_bytes(SHARE_MAGIC, phrase.as_bytes()))
        .collect())
}

pub(super) fn unlock(
    slots: &[Slot],
    password: &str,
    factor: &[u8; 32],
) -> Result<Zeroizing<[u8; 32]>> {
    for slot in slots {
        if let Some(key) = slot.unwrap(password, factor)? {
            return Ok(key);
        }
    }
    bail!(crate::i18n::text("msg.8d053bb498c4e234"))
}

pub(super) fn verify_slot(unlocked: &Unlocked, password: &str, factor: &[u8; 32]) -> Result<usize> {
    for (index, slot) in unlocked.slots.iter().enumerate() {
        if let Some(key) = slot.unwrap(password, factor)? {
            if bool::from(key[..].ct_eq(&unlocked.key[..])) {
                return Ok(index);
            }
        }
    }
    bail!(crate::i18n::text("msg.8d053bb498c4e234"))
}

pub(super) fn rewrap(
    unlocked: &Unlocked,
    current: &str,
    new_password: &str,
    first_paths: &[PathBuf],
    second_paths: &[PathBuf],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<Vec<Slot>> {
    let first = read_factors_cancellable(first_paths, check_cancelled)?;
    let first_index = verify_slot(unlocked, current, &first)?;
    let second = read_factors_cancellable(second_paths, check_cancelled)?;
    let second_index = verify_slot(unlocked, current, &second)?;
    anyhow::ensure!(first_index != second_index, crate::i18n::text("msg.87f0cc15bc6ef07d"));
    let mut factors = [&first, &second];
    if first_index > second_index {
        factors.swap(0, 1);
    }
    factors.into_iter().map(|factor| Slot::wrap(new_password, factor, &unlocked.key)).collect()
}

fn destination(path: &Path) -> Result<PathBuf> {
    let phrase = crate::i18n::text("msg.265b520da0456145");
    anyhow::ensure!(path.is_absolute(), phrase);
    let name = path.file_name().context(phrase)?;
    let parent = path.parent().context(phrase)?.canonicalize()?;
    let vault_directory = storage::path(FILE)?
        .parent()
        .context(phrase)?
        .canonicalize()?;
    anyhow::ensure!(!parent.starts_with(vault_directory), phrase);
    if let Err(error) = crate::ssh_server::validate_factor_directory(&parent) {
        if error.kind() == std::io::ErrorKind::Unsupported {
            return Err(error.into());
        }
        return Err(error).context(crate::i18n::text("msg.329db27a95352a62"));
    }
    Ok(parent.join(name))
}

fn publish_factor_file(stage: &Path, path: &Path) -> Result<()> {
    match std::fs::hard_link(stage, path) {
        Ok(()) => Ok(()),
        Err(error)
            if error.kind() == std::io::ErrorKind::Unsupported
                || error.raw_os_error() == Some(1) =>
        {
            anyhow::ensure!(
                !path.try_exists()?,
                crate::i18n::text("msg.265b520da0456145")
            );
            std::fs::rename(stage, path)?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}



pub(super) fn restore_pending_envelope() -> Result<()> {
    let backup = storage::path(ROLLBACK_FILE)?;
    match std::fs::symlink_metadata(&backup) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context(crate::i18n::text(VAULT_IO_ERROR)),
        Ok(metadata) => anyhow::ensure!(metadata.is_file(), crate::i18n::text("msg.3a249e48ab4c90e7")),
    }
    validate_envelope(&read_envelope_json(&backup)?)?;
    std::fs::rename(backup, storage::path(FILE)?)
        .context(crate::i18n::text("msg.3a249e48ab4c90e7"))
}

pub(super) fn protect(
    state: &mut Option<Unlocked>,
    password: &str,
    options: Protection,
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<()> {
    let _lock = file_lock()?;
    let unlocked = refresh_or_lock(state)?;
    protect_with(unlocked, password, options, check_cancelled, |envelope| {
        write_envelope(envelope, false, check_cancelled).map(|_| ())
    })?;
    unlocked.disk_sha256 = read_envelope_with_hash().ok().map(|(_, hash)| hash);
    Ok(())
}

fn protect_with(
    unlocked: &mut Unlocked,
    password: &str,
    options: Protection,
    check_cancelled: &impl Fn() -> Result<()>,
    publish_envelope: impl FnOnce(&Envelope) -> Result<()>,
) -> Result<()> {
    check_cancelled()?;
    restore_pending_envelope()?;
    finish_cleanup(&unlocked.key)?;
    let primary = destination(&options.primary)?;
    let recovery = options
        .recovery
        .iter()
        .map(|path| destination(path))
        .collect::<Result<Vec<_>>>()?;
    anyhow::ensure!(matches!(recovery.len(), 1 | 3));
    if recovery.len() == 3 && recovery.iter().all(|path| path.parent() == recovery[0].parent()) {
        let paths = recovery.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("\n");
        bail!(crate::tr_format!("msg.c26e7f1fd9b50d03", paths = paths));
    }
    let paths: Vec<&PathBuf> = std::iter::once(&primary).chain(&recovery).collect();
    for (index, path) in paths.iter().enumerate() {
        anyhow::ensure!(
            !paths[..index].contains(path) && !path.try_exists()?,
            crate::i18n::text("msg.265b520da0456145")
        );
    }

    let primary_factor = Zeroizing::new(random::<32>()?);
    let recovery_factor = Zeroizing::new(random::<32>()?);
    let data_key = Zeroizing::new(random::<32>()?);
    let primary_bytes = match options.hardware {
        Some((provider, key)) => Zeroizing::new(hardware::wrap(
            provider, &key, &primary_factor, check_cancelled,
        )?),
        None => file_bytes(MAGIC, &primary_factor[..]),
    };
    let recovery_bytes = if recovery.len() == 3 {
        split_recovery(&recovery_factor)?
    } else {
        vec![file_bytes(MAGIC, &recovery_factor[..])]
    };
    let slots = vec![
        Slot::wrap(password, &primary_factor, &data_key)?,
        Slot::wrap(password, &recovery_factor, &data_key)?,
    ];
    let envelope = encrypt_with_slots(&data_key[..], &unlocked.salt, &unlocked.contents, &slots)?;
    check_cancelled()?;
    let stages = paths.iter()
        .map(|path| crate::ssh_server::private_factor_temporary(path.parent().expect("resolved factor path")))
        .collect::<std::io::Result<Vec<_>>>()?;
    let staged: Vec<_> = stages.iter().map(|file| file.path().to_path_buf()).collect();
    let encoded = std::iter::once(&primary_bytes).chain(&recovery_bytes);
    factor_cleanup::record(
        &unlocked.key, &data_key,
        stages.iter().zip(&paths).zip(encoded.clone())
            .map(|((stage, destination), bytes)| (stage, destination.as_path(), &bytes[..])),
    )?;

    let commit = (|| -> Result<()> {
        for (stage, bytes) in stages.into_iter().zip(encoded) {
            let (mut file, _) = stage.keep().map_err(|error| error.error)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        validate_staged_factors(&staged, &primary_factor, &recovery_factor, check_cancelled)?;
        check_cancelled()?;
        let live = storage::path(FILE)?;
        let backup = storage::path(ROLLBACK_FILE)?;
        let mut previous = Vec::new();
        File::open(&live)?.take(MAX_BYTES + 1).read_to_end(&mut previous)?;
        anyhow::ensure!(previous.len() as u64 <= MAX_BYTES, crate::i18n::text("msg.87c1f75f6d0bf4b8"));
        validate_envelope(&serde_json::from_slice(&previous)?)?;
        storage::write_atomic(&backup, &previous, true, || Ok(()))?;
        publish_envelope(&envelope)?;
        for (stage, path) in staged.iter().zip(&paths) {
            publish_factor_file(stage, path)?;
        }
        check_cancelled()?;
        std::fs::remove_file(backup)?;
        Ok(())
    })();
    if let Err(error) = commit {
        let rollback_err = restore_pending_envelope().err();
        let _ = finish_cleanup(&unlocked.key);
        if let Some(rollback) = rollback_err {
            return Err(anyhow::anyhow!("{error:#}; {rollback:#}"));
        }
        return Err(error);
    }
    unlocked.key = data_key;
    unlocked.slots = slots;
    unlocked.touched = Instant::now();
    let _ = finish_cleanup(&unlocked.key);
    Ok(())
}

fn validate_staged_factors(
    staged: &[PathBuf],
    primary_factor: &[u8; 32],
    recovery_factor: &[u8; 32],
    check_cancelled: &impl Fn() -> Result<()>,
) -> Result<()> {
    let actual_primary = read_factors_cancellable(&staged[..1], check_cancelled)?;
    anyhow::ensure!(
        *actual_primary == *primary_factor,
        crate::i18n::text(FILE_ERROR)
    );
    if let [first, second, third] = &staged[1..] {
        for (left, right) in [(first, second), (first, third), (second, third)] {
            let actual = read_factors_cancellable(&[left.clone(), right.clone()], check_cancelled)?;
            anyhow::ensure!(*actual == *recovery_factor, crate::i18n::text(FILE_ERROR));
        }
    } else {
        let actual = read_factors_cancellable(&staged[1..], check_cancelled)?;
        anyhow::ensure!(*actual == *recovery_factor, crate::i18n::text(FILE_ERROR));
    }
    Ok(())
}


