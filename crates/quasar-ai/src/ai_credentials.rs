use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};
const FILE: &str = "ai-credentials-v2.json";
const PURPOSE: &[u8] = b"QzartecTerminal/ai-credentials/v2";
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialBinding {
    pub connection_id: String,
    pub provider_id: String,
    pub issuer: String,
    pub audience: String,
    pub tenant: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CredentialKind {
    ApiKey,
    #[serde(rename = "oauth-tokens")]
    OAuthTokens,
    ServiceAccountJson,
    SapServiceKey,
    ClientSecret,
    AwsSession,
    GatewayKeys,
    SensitiveHeaders,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Persistence {
    MemoryOnly,
    DpapiApproved,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Slot {
    binding: String,
    generation: u64,
    ciphertext: Vec<u8>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    slots: BTreeMap<String, Slot>,
}
impl Default for Envelope {
    fn default() -> Self {
        Self {
            version: 2,
            slots: BTreeMap::new(),
        }
    }
}
#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
struct Payload {
    purpose: String,
    id: String,
    binding: String,
    kind: String,
    secret: String,
    generation: u64,
}
struct MemorySlot {
    binding: String,
    generation: u64,
    kind: CredentialKind,
    secret: Zeroizing<String>,
}
pub struct CredentialValue {
    pub kind: CredentialKind,
    pub secret: Zeroizing<String>,
    pub generation: u64,
}
pub struct Store {
    disk: Envelope,
    memory: BTreeMap<String, MemorySlot>,
    snapshot: Option<Vec<u8>>,
    generations: BTreeMap<String, u64>,
}
impl CredentialBinding {
    pub fn validate(&self) -> Result<()> {
        for v in [&self.connection_id, &self.provider_id] {
            ensure!(
                !v.is_empty() && v.len() <= 512 && !v.chars().any(char::is_control),
                crate::ai_runtime::RuntimePhrase("msg.319239b09a89ed26")
            );
        }
        for v in [&self.issuer, &self.audience, &self.tenant] {
            ensure!(
                v.len() <= 4096 && !v.chars().any(char::is_control),
                crate::ai_runtime::RuntimePhrase("msg.a5701522c62204aa")
            );
        }
        Ok(())
    }
    fn digest(&self) -> Result<String> {
        self.validate()?;
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }
}
fn validate_secret(kind: &CredentialKind, secret: &str) -> Result<()> {
    ensure!(
        !secret.is_empty() && secret.len() <= 256 * 1024 && !secret.contains('\0'),
        crate::ai_runtime::RuntimePhrase("msg.75698d2d4e759a6f")
    );
    match kind {
        CredentialKind::ApiKey => ensure!(
            secret.len() <= 8192 && secret.bytes().all(|b| b.is_ascii_graphic()),
            crate::ai_runtime::RuntimePhrase("msg.9bdd4562831d2ffe")
        ),
        CredentialKind::ClientSecret => ensure!(
            secret.len() <= 65536 && !secret.chars().any(char::is_control),
            crate::ai_runtime::RuntimePhrase("msg.31f89c965add6f01")
        ),
        _ => {
            let mut value: serde_json::Value = serde_json::from_str(secret).map_err(|_| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.6fd162bf8577710e"))
            })?;
            let nonempty = |name: &str| value[name].as_str().is_some_and(|v| !v.is_empty());
            let valid = value.is_object()
                && match kind {
                    CredentialKind::OAuthTokens => nonempty("access_token"),
                    CredentialKind::ServiceAccountJson => match value["type"].as_str() {
                        Some("service_account") => {
                            nonempty("private_key") && nonempty("client_email")
                        }
                        Some("authorized_user") => {
                            nonempty("client_id")
                                && nonempty("client_secret")
                                && nonempty("refresh_token")
                        }
                        Some("external_account") => {
                            nonempty("audience")
                                && nonempty("token_url")
                                && nonempty("subject_token_type")
                                && value["credential_source"]["file"]
                                    .as_str()
                                    .is_some_and(|v| !v.is_empty())
                                && value["credential_source"].get("url").is_none()
                                && value["credential_source"].get("executable").is_none()
                                && value["credential_source"].get("environment_id").is_none()
                        }
                        _ => false,
                    },
                    CredentialKind::SapServiceKey => {
                        nonempty("clientid") && nonempty("clientsecret")
                    }
                    CredentialKind::SensitiveHeaders => validate_header_bundle_shape(&value),
                    CredentialKind::GatewayKeys => {
                        nonempty("gateway_key")
                            && nonempty("upstream_key")
                            && nonempty("upstream_provider")
                    }
                    CredentialKind::AwsSession => {
                        nonempty("access_key_id") && nonempty("secret_access_key")
                    }
                    _ => false,
                };
            zeroize_json(&mut value);
            ensure!(
                valid,
                crate::ai_runtime::RuntimePhrase("msg.30b5576a444c208c")
            );
        }
    }
    Ok(())
}
fn validate_header_bundle_shape(value: &serde_json::Value) -> bool {
    let origin = value["origin"]
        .as_str()
        .and_then(|s| url::Url::parse(s).ok());
    let Some(origin) = origin else { return false };
    if crate::ai_transport::canonical_destination(&origin).is_err()
        || origin.path() != "/"
        || origin.query().is_some()
    {
        return false;
    }
    let Some(path) = value["path_prefix"].as_str() else {
        return false;
    };
    if !path.starts_with('/')
        || path.len() > 2048
        || path.contains(['?', '#', '\\', '%'])
        || path.chars().any(char::is_control)
        || path.split('/').any(|p| matches!(p, "." | ".."))
    {
        return false;
    }
    let Some(headers) = value["headers"].as_object() else {
        return false;
    };
    if headers.is_empty() || headers.len() > 16 {
        return false;
    }
    let mut total = 0usize;
    let mut names = std::collections::BTreeSet::new();
    for (name, value) in headers {
        let Ok(name) = reqwest::header::HeaderName::from_bytes(name.as_bytes()) else {
            return false;
        };
        if name.as_str().len() > 128
            || !names.insert(name.as_str().to_owned())
            || matches!(
                name.as_str(),
                "host"
                    | "content-length"
                    | "proxy-authorization"
                    | "connection"
                    | "transfer-encoding"
                    | "content-type"
                    | "te"
                    | "trailer"
                    | "upgrade"
                    | "expect"
                    | "accept-encoding"
                    | "forwarded"
                    | "x-forwarded-host"
                    | "x-forwarded-proto"
                    | "x-original-url"
                    | "x-rewrite-url"
                    | "x-envoy-original-path"
                    | "x-http-method-override"
                    | "x-method-override"
                    | "user-agent"
                    | "origin"
                    | "referer"
                    | "http-referer"
                    | "x-title"
                    | "x-amz-target"
            )
        {
            return false;
        }
        let Some(value) = value.as_str() else {
            return false;
        };
        total = total.saturating_add(value.len());
        if value.is_empty()
            || value.len() > 8192
            || total > 65536
            || reqwest::header::HeaderValue::from_str(value).is_err()
        {
            return false;
        }
    }
    true
}
pub fn validate_sensitive_headers(secret: &str) -> Result<()> {
    validate_secret(&CredentialKind::SensitiveHeaders, secret)
}
fn zeroize_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => s.zeroize(),
        serde_json::Value::Array(a) => {
            for v in a {
                zeroize_json(v);
            }
        }
        serde_json::Value::Object(o) => {
            for v in o.values_mut() {
                zeroize_json(v);
            }
        }
        _ => {}
    }
}
fn validate_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
        crate::ai_runtime::RuntimePhrase("msg.b79dc3709f551884")
    );
    Ok(())
}
pub fn read_selected_env(reference: &str, kind: &CredentialKind) -> Result<Zeroizing<String>> {
    ensure!(
        !reference.is_empty()
            && reference.len() <= 128
            && reference
                .bytes()
                .enumerate()
                .all(|(i, b)| b.is_ascii_alphabetic()
                    || b == b'_'
                    || (i > 0 && b.is_ascii_digit())),
        crate::ai_runtime::RuntimePhrase("msg.fe3f9615a6b44edc")
    );
    let value =
        Zeroizing::new(std::env::var(reference).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.3ae24cad4c82ad6a"))
        })?);
    validate_secret(kind, &value)?;
    Ok(value)
}

#[cfg_attr(not(test), allow(dead_code))]
impl Store {
    pub fn load() -> Result<Self> {
        let path = crate::storage::path(FILE)?;
        match crate::storage::read_profile_bytes(&path)? {
            Some(bytes) => {
                ensure!(
                    bytes.len() <= 4 * 1024 * 1024,
                    crate::ai_runtime::RuntimePhrase("msg.cea87e2e40d7352e")
                );
                let disk: Envelope = serde_json::from_slice(&bytes).map_err(|_| {
                    anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.ca352e44bb6ae16f"))
                })?;
                ensure!(
                    disk.version == 2 && disk.slots.len() <= 1024,
                    crate::ai_runtime::RuntimePhrase("msg.b0088ce7e754e06c")
                );
                for (id, slot) in &disk.slots {
                    validate_id(id)?;
                    ensure!(
                        slot.generation > 0
                            && slot.binding.len() == 64
                            && slot.ciphertext.len() <= 512 * 1024,
                        crate::ai_runtime::RuntimePhrase("msg.fd193953559f848c")
                    );
                }
                let generations = disk
                    .slots
                    .iter()
                    .map(|(id, slot)| (id.clone(), slot.generation))
                    .collect();
                Ok(Self {
                    generations,
                    disk,
                    memory: BTreeMap::new(),
                    snapshot: Some(bytes),
                })
            }
            None => Ok(Self {
                disk: Envelope::default(),
                memory: BTreeMap::new(),
                snapshot: None,
                generations: BTreeMap::new(),
            }),
        }
    }
    pub fn is_persisted(&self, id: &str) -> bool {
        self.disk
            .slots
            .get(id)
            .is_some_and(|s| !s.ciphertext.is_empty())
    }
    pub fn generation(&self, id: &str) -> u64 {
        self.generations
            .get(id)
            .copied()
            .unwrap_or(0)
            .max(self.memory.get(id).map(|s| s.generation).unwrap_or(0))
            .max(self.disk.slots.get(id).map(|s| s.generation).unwrap_or(0))
    }
    pub fn put(
        &mut self,
        id: &str,
        binding: &CredentialBinding,
        kind: CredentialKind,
        secret: Zeroizing<String>,
        persistence: Persistence,
    ) -> Result<u64> {
        validate_id(id)?;
        validate_secret(&kind, &secret)?;
        let hash = binding.digest()?;
        let generation = self.generation(id).checked_add(1).ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.4d57cc010568aa57"))
        })?;
        if persistence == Persistence::MemoryOnly {
            ensure!(
                self.disk
                    .slots
                    .get(id)
                    .is_none_or(|s| s.ciphertext.is_empty()),
                crate::ai_runtime::RuntimePhrase("msg.a86126861e6a14df")
            );
            self.memory.insert(
                id.into(),
                MemorySlot {
                    binding: hash,
                    generation,
                    kind,
                    secret,
                },
            );
            self.generations.insert(id.into(), generation);
            return Ok(generation);
        }
        ensure!(
            crate::enterprise_policy::current().allow_password_saving,
            crate::ai_runtime::RuntimePhrase("msg.fd9341dd73ff831d")
        );
        let payload = Payload {
            purpose: String::from_utf8_lossy(PURPOSE).into_owned(),
            id: id.into(),
            binding: hash.clone(),
            kind: serde_json::to_string(&kind)?,
            secret: secret.to_string(),
            generation,
        };
        let plain = Zeroizing::new(serde_json::to_vec(&payload)?);
        let cipher = crate::dpapi::protect_for(&plain, PURPOSE).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.8c88937b1fa582ad"))
        })?;
        let verified = crate::dpapi::unprotect_for(&cipher, PURPOSE).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.383cf01bba0de347"))
        })?;
        ensure!(
            plain.as_slice() == verified.as_slice(),
            crate::ai_runtime::RuntimePhrase("msg.6c10fa04684f37e8")
        );
        let mut next = self.disk.clone();
        next.slots.insert(
            id.into(),
            Slot {
                binding: hash,
                generation,
                ciphertext: cipher,
            },
        );
        self.persist(next)?;
        self.memory.remove(id);
        self.generations.insert(id.into(), generation);
        Ok(generation)
    }
    pub fn get(&self, id: &str, binding: &CredentialBinding) -> Result<Option<CredentialValue>> {
        validate_id(id)?;
        let hash = binding.digest()?;
        if let Some(slot) = self.memory.get(id) {
            ensure!(
                slot.binding == hash,
                crate::ai_runtime::RuntimePhrase("msg.8df9034344b246ef")
            );
            return Ok(Some(CredentialValue {
                kind: slot.kind.clone(),
                secret: Zeroizing::new(slot.secret.to_string()),
                generation: slot.generation,
            }));
        }
        let Some(slot) = self.disk.slots.get(id) else {
            return Ok(None);
        };
        if slot.ciphertext.is_empty() {
            return Ok(None);
        }
        ensure!(
            slot.binding == hash,
            crate::ai_runtime::RuntimePhrase("msg.8df9034344b246ef")
        );
        let plain = crate::dpapi::unprotect_for(&slot.ciphertext, PURPOSE).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.c25297112da2ab8a"),)
        })?;
        let mut payload: Payload = serde_json::from_slice(&plain).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.0ed52066836fba2a"))
        })?;
        ensure!(
            payload.purpose.as_bytes() == PURPOSE
                && payload.id == id
                && payload.binding == hash
                && payload.generation == slot.generation,
            crate::ai_runtime::RuntimePhrase("msg.c7a9110245b585f3")
        );
        let kind: CredentialKind = serde_json::from_str(&payload.kind)?;
        validate_secret(&kind, &payload.secret)?;
        Ok(Some(CredentialValue {
            kind,
            secret: Zeroizing::new(std::mem::take(&mut payload.secret)),
            generation: slot.generation,
        }))
    }
    pub fn remove(&mut self, id: &str) -> Result<()> {
        validate_id(id)?;
        let generation = self.generation(id).checked_add(1).ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.4d57cc010568aa57"))
        })?;
        if let Some(slot) = self.disk.slots.get(id) {
            let mut next = self.disk.clone();
            next.slots.insert(
                id.into(),
                Slot {
                    binding: slot.binding.clone(),
                    generation,
                    ciphertext: Vec::new(),
                },
            );
            self.persist(next)?;
        }
        self.memory.remove(id);
        self.generations.insert(id.into(), generation);
        Ok(())
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn clear_memory(&mut self) {
        for (id, slot) in &self.memory {
            self.generations
                .insert(id.clone(), slot.generation.saturating_add(1));
        }
        self.memory.clear();
    }
    pub fn migrate_v1(
        &mut self,
        legacy_binding: &str,
        id: &str,
        binding: &CredentialBinding,
        persistence: Persistence,
    ) -> Result<bool> {
        let Some(secret) = crate::ai_security::load_api_key(legacy_binding)? else {
            return Ok(false);
        };
        let expected = Zeroizing::new(secret.to_string());
        self.put(id, binding, CredentialKind::ApiKey, secret, persistence)?;
        let recovered = self.get(id, binding)?.ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.3602b44fc9e32fed"))
        })?;
        ensure!(
            recovered.secret.as_str() == expected.as_str(),
            crate::ai_runtime::RuntimePhrase("msg.de88b488e7b72218")
        );
        Ok(true)
    }
    fn persist(&mut self, next: Envelope) -> Result<()> {
        let path = crate::storage::path("ai-credentials-v2.lock")?;
        std::fs::create_dir_all(path.parent().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.c893df5b7078c05f"))
        })?)?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        crate::storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))
            .context(crate::ai_runtime::RuntimePhrase("msg.f418f5b5241ad468"))?;
        let file = crate::storage::path(FILE)?;
        let current = crate::storage::read_profile_bytes(&file)?;
        let merged = if current == self.snapshot {
            next
        } else {
            let mut on_disk = match &current {
                Some(bytes) => {
                    ensure!(
                        bytes.len() <= 4 * 1024 * 1024,
                        crate::ai_runtime::RuntimePhrase("msg.cea87e2e40d7352e")
                    );
                    let parsed: Envelope = serde_json::from_slice(bytes).map_err(|_| {
                        anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.ca352e44bb6ae16f"))
                    })?;
                    ensure!(
                        parsed.version == 2 && parsed.slots.len() <= 1024,
                        crate::ai_runtime::RuntimePhrase("msg.b0088ce7e754e06c")
                    );
                    parsed
                }
                None => Envelope::default(),
            };
            let mut touched_ids: std::collections::BTreeSet<String> = self
                .disk
                .slots
                .keys()
                .chain(next.slots.keys())
                .cloned()
                .collect();
            touched_ids.retain(|id| self.disk.slots.get(id) != next.slots.get(id));
            for id in touched_ids {
                if let Some(disk_slot) = on_disk.slots.get(&id) {
                    let expected_gen = self.disk.slots.get(&id).map_or(0, |s| s.generation);
                    ensure!(
                        disk_slot.generation <= expected_gen,
                        crate::ai_runtime::RuntimePhrase("msg.d297b5cd2c6192be")
                    );
                }
                match next.slots.get(&id) {
                    Some(slot) => {
                        on_disk.slots.insert(id, slot.clone());
                    }
                    None => {
                        on_disk.slots.remove(&id);
                    }
                }
            }
            ensure!(
                on_disk.slots.len() <= 1024,
                crate::ai_runtime::RuntimePhrase("msg.b0088ce7e754e06c")
            );
            on_disk
        };
        crate::storage::save(FILE, &merged)?;
        self.snapshot = crate::storage::read_profile_bytes(&file)?;
        for (id, slot) in &merged.slots {
            let entry = self.generations.entry(id.clone()).or_insert(0);
            *entry = (*entry).max(slot.generation);
        }
        self.disk = merged;
        Ok(())
    }
}

