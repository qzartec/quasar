#![cfg_attr(not(test), allow(dead_code))]
use crate::{
    ai_connections::{ConnectionProfile, ConnectionStore, ModelBinding},
    ai_provider::Config,
};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroizing;
const FILES: [&str; 5] = [
    "ai-settings.json",
    "ai-key.json",
    "ai-connections-v2.json",
    "ai-credentials-v2.json",
    "ai-permissions.json",
];
pub struct Plan {
    pub profile: ConnectionProfile,
    pub model_binding: ModelBinding,
    pub legacy_binding: Option<String>,
    pub can_copy_key: bool,
}
pub struct Prepared {
    pub plan: Plan,
    snapshots: Vec<Snapshot>,
    config: Config,
    plan_digest: String,
}
struct Snapshot {
    name: &'static str,
    bytes: Option<Zeroizing<Vec<u8>>>,
}
pub struct Applied {
    pub profile: ConnectionProfile,
    #[allow(dead_code)]
    pub model_binding: ModelBinding,
    pub key_copied: bool,
    #[allow(dead_code)]
    pub credential_generation: u64,
    pub backup_directory: PathBuf,
}
fn cancelled(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::SeqCst),
        crate::ai_runtime::RuntimePhrase("msg.0e33aaae9c3dbc0b")
    );
    Ok(())
}
fn token() -> Result<String> {
    let mut bytes = [0u8; 16];
    rand_core::RngCore::try_fill_bytes(&mut rand_core::OsRng, &mut bytes)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.fd96745aae2954ce")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn read_file(name: &str, guarded: bool) -> Result<(Option<Zeroizing<Vec<u8>>>, Option<File>)> {
    let path = crate::storage::path(name)?;
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) => {
            ensure!(
                metadata.is_file() && !metadata.file_type().is_symlink(),
                crate::ai_runtime::RuntimePhrase("msg.818b79b1563d5f56")
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    metadata.file_attributes() & 0x400 == 0,
                    crate::ai_runtime::RuntimePhrase("msg.dfb420d4fee7af59")
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(error) => return Err(error.into()),
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    if guarded {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let mut file = options
        .open(&path)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.bd30b996c72d26e5")))?;
    let mut bytes = Zeroizing::new(Vec::new());
    (&mut file)
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.bbdb149af1327499")))?;
    ensure!(
        bytes.len() <= 4 * 1024 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.b2fba0d7f0aca31f")
    );
    Ok((Some(bytes), guarded.then_some(file)))
}
fn matches(s: &Snapshot) -> Result<()> {
    let (current, _) = read_file(s.name, false)?;
    ensure!(
        current == s.bytes,
        crate::ai_runtime::RuntimePhrase("msg.5d00896b81f962a8")
    );
    Ok(())
}
fn plan_digest(plan: &Plan) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            &plan.profile,
            &plan.model_binding,
            &plan.legacy_binding,
            plan.can_copy_key
        ))?)
    ))
}
pub fn preview(config: &Config) -> Result<Plan> {
    ensure!(
        config.selected_connection.is_none(),
        crate::ai_runtime::RuntimePhrase("msg.9c9be9b98cd50d21")
    );
    let (profile, model_binding) = ConnectionStore::legacy_preview(config)?;
    let legacy_binding = if config.provider.is_cli() {
        None
    } else {
        Some(config.binding()?)
    };
    Ok(Plan {
        profile,
        model_binding,
        can_copy_key: legacy_binding.is_some(),
        legacy_binding,
    })
}
pub fn load_preview() -> Result<Prepared> {
    let mut snapshots = Vec::new();
    for name in FILES {
        let (bytes, _) = read_file(name, false)?;
        snapshots.push(Snapshot { name, bytes });
    }
    let bytes = snapshots[0]
        .bytes
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.a71803f1db76764c")))?;
    let config: Config = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.b9cf3bf90ebfdfcb")))?;
    let mut plan = preview(&config)?;
    plan.can_copy_key &= snapshots[1].bytes.is_some();
    ConnectionStore::load()?;
    crate::ai_credentials::Store::load()?;
    let plan_digest = plan_digest(&plan)?;
    Ok(Prepared {
        plan,
        snapshots,
        config,
        plan_digest,
    })
}
fn backup(snapshots: &[Snapshot], cancel: &AtomicBool) -> Result<PathBuf> {
    cancelled(cancel)?;
    let parent = crate::storage::path("ai-v1-migration-backups")?;
    match std::fs::symlink_metadata(&parent) {
        Ok(metadata) => {
            ensure!(
                metadata.is_dir() && !metadata.file_type().is_symlink(),
                crate::ai_runtime::RuntimePhrase("msg.d72577206924975d")
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    metadata.file_attributes() & 0x400 == 0,
                    crate::ai_runtime::RuntimePhrase("msg.32b6d990f4eed2f8")
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&parent)?,
        Err(error) => return Err(error.into()),
    }
    let directory = parent.join(token()?);
    std::fs::create_dir(&directory)?;
    let mut manifest = serde_json::Map::new();
    for snapshot in snapshots {
        cancelled(cancel)?;
        if let Some(bytes) = &snapshot.bytes {
            let path = directory.join(snapshot.name);
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
            output.write_all(bytes)?;
            output.sync_all()?;
            drop(output);
            let read = Zeroizing::new(std::fs::read(&path)?);
            ensure!(
                Sha256::digest(read.as_slice()) == Sha256::digest(bytes.as_slice()),
                crate::ai_runtime::RuntimePhrase("msg.b056ee7554bcb664")
            );
            manifest.insert(snapshot.name.into(),serde_json::json!({"sha256":format!("{:x}",Sha256::digest(bytes.as_slice())),"bytes":bytes.len()}));
        } else {
            manifest.insert(snapshot.name.into(), serde_json::Value::Null);
        }
    }
    let mut manifest_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("manifest.json"))?;
    manifest_file.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
    manifest_file.sync_all()?;
    Ok(directory)
}
fn rollback_new_slot(
    id: &str,
    generation: u64,
    binding: &crate::ai_credentials::CredentialBinding,
) -> Result<()> {
    let mut store = crate::ai_credentials::Store::load()?;
    ensure!(
        store.generation(id) == generation && store.get(id, binding)?.is_some(),
        crate::ai_runtime::RuntimePhrase("msg.e4785476b37757b6")
    );
    store.remove(id)
}
pub fn apply(prepared: Prepared, copy_key_dpapi: bool, cancel: &AtomicBool) -> Result<Applied> {
    apply_with(prepared, copy_key_dpapi, cancel, || Ok(()))
}
fn apply_with(
    mut prepared: Prepared,
    copy_key_dpapi: bool,
    cancel: &AtomicBool,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<Applied> {
    cancelled(cancel)?;
    ensure!(
        plan_digest(&prepared.plan)? == prepared.plan_digest,
        crate::ai_runtime::RuntimePhrase("msg.f5af2121f9398afe")
    );
    ensure!(
        !copy_key_dpapi || prepared.plan.can_copy_key,
        crate::ai_runtime::RuntimePhrase("msg.6a1bb3661490b61f")
    );
    let lock_path = crate::storage::path("ai-v1-migration.lock")?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .context(crate::ai_runtime::RuntimePhrase("msg.e93a95b98530fa2f"))?;
    let mut guards = Vec::new();
    for snapshot in &prepared.snapshots {
        let (bytes, guard) = read_file(
            snapshot.name,
            matches!(
                snapshot.name,
                "ai-settings.json" | "ai-key.json" | "ai-permissions.json"
            ),
        )?;
        ensure!(
            bytes == snapshot.bytes,
            crate::ai_runtime::RuntimePhrase("msg.740f313819428023")
        );
        if let Some(guard) = guard {
            guards.push(guard);
        }
    }
    prepared.config.validate()?;
    let backup_directory = backup(&prepared.snapshots, cancel)?;
    for snapshot in &prepared.snapshots {
        matches(snapshot)?;
    }
    cancelled(cancel)?;
    let mut connections = ConnectionStore::load()?;
    ensure!(
        !connections
            .profiles
            .iter()
            .any(|p| p.id == prepared.plan.profile.id),
        crate::ai_runtime::RuntimePhrase("msg.5af42d5dc09f3435")
    );
    let mut written = None;
    let binding = crate::ai_runtime::credential_binding(&prepared.plan.profile)?;
    if copy_key_dpapi {
        let id = format!("migrated-{}", token()?);
        let mut credentials = crate::ai_credentials::Store::load()?;
        let result = credentials.migrate_v1(
            prepared.plan.legacy_binding.as_deref().ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.fc8f82b95551ccbb"))
            })?,
            &id,
            &binding,
            crate::ai_credentials::Persistence::DpapiApproved,
        );
        let generation = credentials.generation(&id);
        if generation > 0 {
            written = Some((id.clone(), generation));
        }
        match result {
            Ok(true) => {}
            Ok(false) => anyhow::bail!(crate::ai_runtime::RuntimePhrase("msg.6b6a6b65f42ed9eb")),
            Err(error) => {
                if let Some((id, generation)) = &written {
                    if rollback_new_slot(id, *generation, &binding).is_err() {
                        anyhow::bail!(crate::ai_runtime::RuntimePhrase("msg.3bcffd35565024ec"));
                    }
                }
                return Err(error.context(crate::ai_runtime::RuntimePhrase("msg.d0a6ca82cdc3ec6b")));
            }
        }
        prepared.plan.profile.credential_id = Some(id);
    }
    let commit = (|| -> Result<()> {
        before_commit()?;
        for snapshot in prepared
            .snapshots
            .iter()
            .filter(|s| s.name != "ai-credentials-v2.json" || written.is_none())
        {
            matches(snapshot)?;
        }
        cancelled(cancel)?;
        if let Some((id, generation)) = &written {
            let current = crate::ai_credentials::Store::load()?;
            ensure!(
                current.generation(id) == *generation && current.get(id, &binding)?.is_some(),
                crate::ai_runtime::RuntimePhrase("msg.a37fbef52719c8c4")
            );
        }
        connections.upsert(prepared.plan.profile.clone(), None)?;
        if !prepared.plan.model_binding.wire_model_id.is_empty() {
            connections.custom_models.insert(
                prepared.plan.profile.id.clone(),
                vec![prepared.plan.model_binding.wire_model_id.clone()],
            );
        }
        connections.save()?;
        Ok(())
    })();
    if let Err(error) = commit {
        if let Some((id, generation)) = &written {
            if rollback_new_slot(id, *generation, &binding).is_err() {
                anyhow::bail!(crate::ai_runtime::RuntimePhrase("msg.583a0826a37732ce"));
            }
        }
        return Err(error.context(crate::ai_runtime::RuntimePhrase("msg.397fbff36f2f5ae0")));
    }
    drop(guards);
    Ok(Applied {
        profile: prepared.plan.profile,
        model_binding: prepared.plan.model_binding,
        key_copied: written.is_some(),
        credential_generation: written.map(|(_, g)| g).unwrap_or(0),
        backup_directory,
    })
}
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn qa_prepared() -> Prepared {
    let config = Config {
        provider: crate::ai_provider::Provider::DeepSeek,
        base_url: "https://api.deepseek.com/v1".into(),
        model: "qa-synthetic-legacy-model".into(),
        ..Config::default()
    };
    let mut plan = preview(&config).unwrap();
    plan.profile.name = "Синтетическое legacy подключение".into();
    plan.can_copy_key = true;
    let snapshots = FILES
        .into_iter()
        .map(|name| Snapshot {
            name,
            bytes: match name {
                "ai-settings.json" => Some(Zeroizing::new(serde_json::to_vec(&config).unwrap())),
                "ai-key.json" => Some(Zeroizing::new(
                    b"synthetic-encrypted-envelope-not-a-user-key".to_vec(),
                )),
                _ => None,
            },
        })
        .collect();
    let plan_digest = plan_digest(&plan).unwrap();
    Prepared {
        plan,
        snapshots,
        config,
        plan_digest,
    }
}


