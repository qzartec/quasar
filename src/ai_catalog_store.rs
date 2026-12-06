use crate::ai_registry::{
    Catalog, CatalogDiff, ModelDefinition, Protocol, ProviderDefinition, Route,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    sync::{Arc, Mutex, OnceLock},
};
const FILE: &str = "ai-catalog-v1.json";
const MAX_BYTES: usize = 64 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogSource {
    pub source: String,
    pub source_sha256: String,
    pub observed_at: String,
    pub license_attribution: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogData {
    providers: Vec<ProviderDefinition>,
    models: Vec<ModelDefinition>,
    dynamic_providers: Vec<Value>,
}
impl From<&Catalog> for CatalogData {
    fn from(c: &Catalog) -> Self {
        Self {
            providers: c.providers.clone(),
            models: c.models.clone(),
            dynamic_providers: c.dynamic_providers.clone(),
        }
    }
}
impl From<CatalogData> for Catalog {
    fn from(c: CatalogData) -> Self {
        Self {
            providers: c.providers,
            models: c.models,
            dynamic_providers: c.dynamic_providers,
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    fingerprint: String,
    source: CatalogSource,
    catalog: CatalogData,
}
#[derive(Clone)]
pub struct CatalogPreview {
    pub catalog: Catalog,
    pub diff: CatalogDiff,
    pub source: CatalogSource,
    pub fingerprint: String,
    pub expected_current_fingerprint: String,
}
struct Cached {
    bytes_sha: String,
    catalog: Arc<Catalog>,
}
static CACHE: OnceLock<Mutex<Option<Cached>>> = OnceLock::new();
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn fingerprint(catalog: &Catalog) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&CatalogData::from(catalog))?))
}
fn checked(catalog: &Catalog) -> Result<()> {
    ensure!(
        catalog.providers.len() <= 4096 && catalog.models.len() <= 100_000,
        crate::i18n::text("msg.834e87162b594394")
    );
    catalog.validate()
}
pub fn load_active() -> Result<Arc<Catalog>> {
    let path = crate::storage::path(FILE)?;
    let mut bytes = Vec::new();
    match std::fs::File::open(path) {
        Ok(file) => {
            file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            static BUNDLED: OnceLock<std::result::Result<Arc<Catalog>, ()>> = OnceLock::new();
            return BUNDLED
                .get_or_init(|| Catalog::bundled().map(Arc::new).map_err(|_| ()))
                .as_ref()
                .map(Arc::clone)
                .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.3e2b972a269cb3ad")));
        }
        Err(e) => return Err(e.into()),
    }
    ensure!(
        bytes.len() <= MAX_BYTES,
        crate::i18n::text("msg.539328d5e38b8bc6")
    );
    let bytes_sha = digest(&bytes);
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Some(cached) = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .filter(|c| c.bytes_sha == bytes_sha)
    {
        return Ok(cached.catalog.clone());
    }
    let envelope: Envelope = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.dddcfd9f1b2b1b30")))?;
    ensure!(
        envelope.version == 1,
        crate::i18n::text("msg.040daa0a490f1b40")
    );
    validate_source(&envelope.source)?;
    let catalog: Catalog = envelope.catalog.into();
    checked(&catalog)?;
    ensure!(
        fingerprint(&catalog)? == envelope.fingerprint,
        crate::i18n::text("msg.b5265eca50b553f1")
    );
    let catalog = Arc::new(catalog);
    *cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Cached {
        bytes_sha,
        catalog: catalog.clone(),
    });
    Ok(catalog)
}
pub fn active_fingerprint() -> Result<String> {
    let active = load_active()?;
    fingerprint(&active)
}
fn validate_source(source: &CatalogSource) -> Result<()> {
    ensure!(
        !source.source.is_empty()
            && source.source.len() <= 8192
            && !source.source.chars().any(char::is_control),
        crate::i18n::text("msg.fb88689a1ee6941c")
    );
    ensure!(
        source.source_sha256.len() == 64
            && source.source_sha256.bytes().all(|c| c.is_ascii_hexdigit()),
        crate::i18n::text("msg.c43c5a3015dbf001")
    );
    ensure!(
        !source.observed_at.is_empty()
            && source.observed_at.len() <= 128
            && !source.observed_at.chars().any(char::is_control)
            && !source.license_attribution.is_empty()
            && source.license_attribution.len() <= 4096,
        crate::i18n::text("msg.16cbbb85243c388d")
    );
    Ok(())
}
pub fn preview_raw(bytes: &[u8], mut source: CatalogSource) -> Result<CatalogPreview> {
    let catalog = import_raw_v2(bytes)?;
    source.source_sha256 = digest(bytes);
    validate_source(&source)?;
    let current = load_active()?;
    Ok(CatalogPreview {
        diff: current.diff(&catalog),
        fingerprint: fingerprint(&catalog)?,
        expected_current_fingerprint: fingerprint(&current)?,
        catalog,
        source,
    })
}
pub fn save_reviewed(preview: &CatalogPreview) -> Result<()> {
    checked(&preview.catalog)?;
    validate_source(&preview.source)?;
    ensure!(
        fingerprint(&preview.catalog)? == preview.fingerprint,
        crate::i18n::text("msg.f49f776e49bd7c98")
    );
    let lock_path = crate::storage::path("ai-catalog-v1.lock")?;
    std::fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::i18n::text("msg.f69f6260bda9522b"))?,
    )?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    fs2::FileExt::try_lock_exclusive(&lock).context(crate::i18n::text("msg.cc2d55bf2fc27ca3"))?;
    ensure!(
        active_fingerprint()? == preview.expected_current_fingerprint,
        crate::i18n::text("msg.c67532994014d48b")
    );
    let current_path = crate::storage::path(FILE)?;
    let before = match std::fs::read(&current_path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if let Some(bytes) = &before {
        let backup_dir = crate::storage::path("ai-catalog-backups")?;
        std::fs::create_dir_all(&backup_dir)?;
        let backup = backup_dir.join(format!("{}.json", digest(bytes)));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
        {
            Ok(mut file) => {
                file.write_all(bytes)?;
                file.sync_all()?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => ensure!(
                std::fs::read(&backup)? == *bytes,
                crate::i18n::text("msg.2935efc94655b959")
            ),
            Err(e) => return Err(e.into()),
        }
        ensure!(
            std::fs::read(backup)? == *bytes,
            crate::i18n::text("msg.d5958da00de80f8e")
        );
    }
    let envelope = Envelope {
        version: 1,
        fingerprint: preview.fingerprint.clone(),
        source: preview.source.clone(),
        catalog: CatalogData::from(&preview.catalog),
    };
    ensure!(
        serde_json::to_vec(&envelope)?.len() <= MAX_BYTES,
        crate::i18n::text("msg.cacb1cf11e955a25")
    );
    crate::storage::save(FILE, &envelope)?;
    let verified = load_active().and_then(|catalog| {
        ensure!(
            fingerprint(&catalog)? == preview.fingerprint,
            crate::i18n::text("msg.8a7fcfcd5466d1b2")
        );
        Ok(())
    });
    if let Err(error) = verified {
        if let Some(bytes) = before {
            let mut temp = tempfile::NamedTempFile::new_in(
                current_path
                    .parent()
                    .context(crate::i18n::text("msg.f69f6260bda9522b"))?,
            )?;
            temp.write_all(&bytes)?;
            temp.as_file().sync_all()?;
            temp.persist(&current_path).map_err(|e| e.error)?;
        }
        return Err(error.context(crate::i18n::text("msg.4720c53198230f4b")));
    }
    Ok(())
}
struct Ordered<T>(Vec<(String, T)>);
impl<T> Default for Ordered<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Ordered<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
            type Value = Ordered<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("catalog object with unique keys")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                let mut seen = BTreeSet::new();
                while let Some((key, value)) = map.next_entry::<String, T>()? {
                    if !seen.insert(key.clone()) {
                        return Err(serde::de::Error::custom("Duplicate catalog key"));
                    }
                    values.push((key, value));
                    if values.len() > 100_000 {
                        return Err(serde::de::Error::custom("Catalog map exceeds limit"));
                    }
                }
                Ok(Ordered(values))
            }
        }
        d.deserialize_map(Visitor(std::marker::PhantomData))
    }
}
#[derive(Deserialize)]
struct RawProvider {
    name: String,
    #[serde(default)]
    env: Vec<String>,
    models: Ordered<RawModel>,
    #[serde(flatten)]
    metadata: BTreeMap<String, Value>,
}
#[derive(Deserialize)]
struct RawModel {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    api: Ordered<Value>,
    #[serde(flatten)]
    metadata: BTreeMap<String, Value>,
}
fn recipe(package: &str, protocol: &str, model_type: &str) -> &'static str {
    if model_type == "image" {
        return "P20";
    }
    if model_type == "decision" {
        return "P19";
    }
    for (part, recipe) in [
        ("amazon-bedrock", "P07"),
        ("azure", "P08"),
        ("google-vertex", "P09"),
        ("aihubmix", "P14"),
        ("gitlab-ai-provider", "P12"),
        ("sap-ai", "P13"),
        ("watsonx", "P15"),
        ("merge-gateway", "P16"),
        ("qvac", "P17"),
        ("salad", "P18"),
        ("cloudflare", "P10"),
        ("openrouter", "P11"),
        ("vercel", "P11"),
        ("mistral", "P05"),
        ("cohere", "P06"),
    ] {
        if package.contains(part) {
            return recipe;
        }
    }
    match protocol {
        "chat-completions" => "P01",
        "responses" => "P02",
        "messages" => "P03",
        _if_google if package.contains("google") => "P04",
        _if_decision if protocol.contains("decision") || package.contains("decision") => "P19",
        _if_image if protocol.contains("image") || package.contains("image") => "P20",
        _ => "PX",
    }
}
pub fn import_raw_v2(bytes: &[u8]) -> Result<Catalog> {
    ensure!(
        bytes.len() <= MAX_BYTES,
        crate::i18n::text("msg.a7e251cb2bdae611")
    );
    let raw: Ordered<RawProvider> = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.d2fcb1fa3319b90a")))?;
    ensure!(
        !raw.0.is_empty() && raw.0.len() <= 4096,
        crate::i18n::text("msg.07f2cbff480da164")
    );
    let mut models = Vec::new();
    let mut providers = Vec::new();
    for (pid, provider) in raw.0 {
        ensure!(
            !pid.is_empty() && pid.len() <= 512,
            crate::i18n::text("msg.cd529fc2ac192262")
        );
        if let Some(id) = provider.metadata.get("id").and_then(Value::as_str) {
            ensure!(id == pid, crate::i18n::text("msg.dde03d3e3056c7e5"));
        }
        let mut groups: BTreeMap<(String, String, String, String), usize> = BTreeMap::new();
        let mut route_groups: Vec<Value> = Vec::new();
        let start = models.len();
        let mut text_count = 0;
        for (key, mut raw) in provider.models.0 {
            ensure!(
                !key.is_empty()
                    && key.len() <= 4096
                    && models.len() < 100_000
                    && raw.api.0.len() <= 64,
                crate::i18n::text("msg.eb038fe696a8fe69")
            );
            let id = raw.id.clone().unwrap_or_else(|| key.clone());
            if let Some(original) = raw.id {
                raw.metadata.insert("id".into(), Value::String(original));
            }
            let model_type = raw
                .metadata
                .remove("type")
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "unknown".into());
            let text_candidate = model_type == "chat"
                && raw.metadata.get("status").and_then(Value::as_str) != Some("deprecated")
                && ["input", "output"].iter().all(|kind| {
                    raw.metadata
                        .get("modalities")
                        .and_then(|v| v.get(*kind))
                        .and_then(Value::as_array)
                        .is_some_and(|v| v.iter().any(|v| v == "text"))
                });
            text_count += usize::from(text_candidate);
            let mut api_routes = Vec::new();
            for (protocol, api) in raw.api.0 {
                let mut metadata: BTreeMap<String, Value> = api
                    .as_object()
                    .context(crate::i18n::text("msg.8c9b17bc8113c159"))?
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let base_url = metadata
                    .remove("base_url")
                    .map(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .context(crate::i18n::text("msg.ae386904b4aa08a2"))
                    })
                    .transpose()?
                    .unwrap_or_default();
                let sdk = metadata.remove("sdk").unwrap_or(Value::Null);
                let capabilities = metadata.remove("capabilities").unwrap_or(Value::Null);
                let package = sdk
                    .get("opencodeai")
                    .or_else(|| sdk.get("aisdk"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let recipe = recipe(package, &protocol, &model_type);
                let group_key = (
                    protocol.clone(),
                    base_url.clone(),
                    package.to_owned(),
                    recipe.to_owned(),
                );
                let group_index = if let Some(index) = groups.get(&group_key) {
                    *index
                } else {
                    let index = route_groups.len();
                    groups.insert(group_key, index);
                    route_groups.push(json!({"id":format!("R{:02}",index+1),"protocol":protocol,"base_url":base_url,"package":package,"recipe":recipe,"models_count":0,"text_count":0,"example_models":[]}));
                    index
                };
                let group = &mut route_groups[group_index];
                group["models_count"] = json!(group["models_count"].as_u64().unwrap_or(0) + 1);
                group["text_count"] =
                    json!(group["text_count"].as_u64().unwrap_or(0) + u64::from(text_candidate));
                if group["example_models"].as_array().unwrap().len() < 3 {
                    group["example_models"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(key));
                }
                api_routes.push(Route {
                    protocol: Protocol::parse(&protocol),
                    recipe: recipe.into(),
                    route_id: format!("R{:02}", group_index + 1),
                    base_url,
                    sdk,
                    capabilities,
                    metadata,
                });
            }
            models.push(ModelDefinition {
                provider_id: pid.clone(),
                catalog_key: key,
                wire_model_id: id,
                model_type,
                text_candidate,
                api_routes,
                metadata: raw.metadata,
            });
        }
        providers.push(ProviderDefinition {
            id: pid,
            name: provider.name,
            models_count: models.len() - start,
            text_count,
            env_catalog: provider.env,
            routes: route_groups,
            metadata: provider.metadata,
        });
    }
    let catalog = Catalog {
        providers,
        models,
        dynamic_providers: Catalog::bundled()?.dynamic_providers,
    };
    checked(&catalog)?;
    Ok(catalog)
}

