use crate::{session::Session, sftp::Operation, storage, vault};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
};

const FILE_NAME: &str = "sftp-queue.json";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Endpoint {
    profile: String,
    route: String,
    #[serde(default)]
    proxy: Option<crate::ssh_proxy::Proxy>,
    #[serde(default)]
    global_proxy: String,
}

impl Endpoint {
    pub fn from_profile(profile: &Session) -> Self {
        Self {
            profile: vault::profile_key(profile),
            route: profile.jump.clone(),
            proxy: profile.file_proxy.clone(),
            global_proxy: crate::network_proxy::connection_binding(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub endpoint: Endpoint,
    pub label: String,
    pub operation: Operation,
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u8,
    entries: Vec<Entry>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            version: 1,
            entries: Vec::new(),
        }
    }
}

pub struct Journal {
    _lock: File,
}

impl Journal {
    pub fn open() -> Result<(Self, Vec<Entry>)> {
        let path = storage::path("sftp-queue.lock")?;
        fs::create_dir_all(
            path.parent()
                .context(crate::i18n::text("msg.6ed8ee35709e2d77"))?,
        )?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .context(crate::i18n::text("msg.d3ce58254f63ca8c"))?;
        let Snapshot { version, entries } = storage::load(FILE_NAME)?;
        let mut ids = HashSet::new();
        if version != 1
            || entries.iter().any(|entry| {
                entry.id == 0
                    || entry.id >= u64::MAX / 2
                    || !ids.insert(entry.id)
                    || !entry.operation.is_transfer()
            })
        {
            bail!(crate::i18n::text("msg.4d507dc66685de63"));
        }
        Ok((Self { _lock: lock }, entries))
    }

    pub fn save(&self, entries: impl Iterator<Item = Entry>) -> Result<()> {
        storage::save(
            FILE_NAME,
            &Snapshot {
                version: 1,
                entries: entries.collect(),
            },
        )
    }
}


