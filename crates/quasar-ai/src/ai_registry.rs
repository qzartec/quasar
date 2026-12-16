#![cfg_attr(not(test), allow(dead_code))]
#[path = "ai_catalog_store.rs"]
pub mod catalog_store;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Protocol {
    ChatCompletions,
    Responses,
    Messages,
    GenerateContent,
    Interactions,
    CohereChat,
    Converse,
    Decisions,
    GeminiDecisions,
    Images,
    WorkersAiRun,
    Systemone,
    Fim,
    Moderations,
    Ocr,
    Unknown(String),
}
impl Protocol {
    pub fn as_str(&self) -> &str {
        match self {
            Self::ChatCompletions => "chat-completions",
            Self::Responses => "responses",
            Self::Messages => "messages",
            Self::GenerateContent => "generate-content",
            Self::Interactions => "interactions",
            Self::CohereChat => "cohere-chat",
            Self::Converse => "converse",
            Self::Decisions => "decisions",
            Self::GeminiDecisions => "gemini-decisions",
            Self::Images => "images",
            Self::WorkersAiRun => "workers-ai-run",
            Self::Systemone => "systemone",
            Self::Fim => "fim",
            Self::Moderations => "moderations",
            Self::Ocr => "ocr",
            Self::Unknown(s) => s,
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "chat-completions" => Self::ChatCompletions,
            "responses" => Self::Responses,
            "messages" => Self::Messages,
            "generate-content" => Self::GenerateContent,
            "interactions" => Self::Interactions,
            "cohere-chat" => Self::CohereChat,
            "converse" => Self::Converse,
            "decisions" => Self::Decisions,
            "gemini-decisions" => Self::GeminiDecisions,
            "images" => Self::Images,
            "workers-ai-run" => Self::WorkersAiRun,
            "systemone" => Self::Systemone,
            "fim" => Self::Fim,
            "moderations" => Self::Moderations,
            "ocr" => Self::Ocr,
            _ => Self::Unknown(s.into()),
        }
    }
}
impl Serialize for Protocol {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}
impl<'de> Deserialize<'de> for Protocol {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(Self::parse(&String::deserialize(d)?))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthMethod {
    None,
    ApiKey,
    SensitiveHeaders,
    EnvReference,
    #[serde(rename = "oauth-pkce")]
    OAuthPkce,
    #[serde(rename = "oauth-device")]
    OAuthDevice,
    ExternalProfile,
    ExternalCli,
    AwsProfile,
    AwsSso,
    AzureCli,
    GoogleAdc,
    ServiceAccount,
    ClientCredentials,
    BedrockBearer,
    #[serde(rename = "chatgpt")]
    ChatGpt,
    LegacyCodex,
    CopilotDevice,
    #[serde(rename = "gitlab-pat")]
    GitLabPat,
    SnowflakePat,
    #[serde(rename = "poe-oauth")]
    PoeOAuth,
    #[serde(rename = "digitalocean-oauth")]
    DigitalOceanOAuth,
    ConsoleDevice,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRef {
    pub provider_id: String,
    pub catalog_key: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub protocol: Protocol,
    pub recipe: String,
    pub route_id: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub sdk: Value,
    #[serde(default)]
    pub capabilities: Value,
    #[serde(flatten)]
    pub metadata: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelDefinition {
    pub provider_id: String,
    pub catalog_key: String,
    pub wire_model_id: String,
    #[serde(rename = "type")]
    pub model_type: String,
    pub text_candidate: bool,
    pub api_routes: Vec<Route>,
    #[serde(flatten)]
    pub metadata: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderDefinition {
    pub id: String,
    pub name: String,
    pub models_count: usize,
    pub text_count: usize,
    pub env_catalog: Vec<String>,
    pub routes: Vec<Value>,
    #[serde(flatten)]
    pub metadata: BTreeMap<String, Value>,
}
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    Supported,
    Unsupported,
    Unknown,
}
#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapabilityEvidence {
    pub support: Capability,
    pub source: String,
    pub observed_at: String,
}
impl ModelDefinition {
    #[allow(dead_code)]
    pub fn capability(&self, name: &str) -> CapabilityEvidence {
        let value = self.metadata.get("capabilities").and_then(|v| v.get(name));
        let supported = value.and_then(|v| {
            v.as_bool()
                .or_else(|| v.get("supported").and_then(Value::as_bool))
        });
        CapabilityEvidence {
            support: match supported {
                Some(true) => Capability::Supported,
                Some(false) => Capability::Unsupported,
                None => Capability::Unknown,
            },
            source: "models.opencode.ai pinned snapshot; metadata is not live evidence".into(),
            observed_at: "2026-11-13".into(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FieldChange {
    pub field: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelChange {
    pub model: ModelRef,
    pub fields: Vec<FieldChange>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderChange {
    pub provider_id: String,
    pub fields: Vec<FieldChange>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DynamicProviderChange {
    pub id: String,
    pub kind: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub fields: Vec<FieldChange>,
}
fn field_changes(before: Value, after: Value) -> Vec<FieldChange> {
    let before = before.as_object().cloned().unwrap_or_default();
    let after = after.as_object().cloned().unwrap_or_default();
    before
        .keys()
        .chain(after.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|key| before.get(*key) != after.get(*key))
        .map(|key| FieldChange {
            field: key.clone(),
            before: before.get(key).cloned(),
            after: after.get(key).cloned(),
        })
        .collect()
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CatalogDiff {
    pub added: Vec<ModelRef>,
    pub removed: Vec<ModelRef>,
    pub changed_routes: Vec<ModelRef>,
    pub changed_models: Vec<ModelChange>,
    pub added_providers: Vec<String>,
    pub removed_providers: Vec<String>,
    pub changed_providers: Vec<ProviderChange>,
    pub dynamic_changes: Vec<DynamicProviderChange>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoverageStatus {
    CatalogOnly,
    Mapped,
    FixtureTested,
    LiveTested,
    IncompatibleJson,
    NeedsAdapter,
    NeedsSettings,
    VendorRestricted,
    Deprecated,
    UnavailableForAccount,
    Nonchat,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CoverageRecord {
    pub provider_id: String,
    pub catalog_key: String,
    pub wire_id: String,
    pub route_index: Option<usize>,
    pub route: String,
    pub protocol: Option<Protocol>,
    pub auth_family: Vec<AuthMethod>,
    pub adapter_version: Option<String>,
    pub status: CoverageStatus,
    pub evidence: Vec<String>,
}
#[derive(Clone, Debug)]
pub struct Catalog {
    pub providers: Vec<ProviderDefinition>,
    pub models: Vec<ModelDefinition>,
    pub dynamic_providers: Vec<Value>,
}
#[derive(Deserialize)]
struct ProviderFile {
    schema_version: u32,
    providers: Vec<ProviderDefinition>,
    builtin_dynamic_providers: Vec<Value>,
}
#[derive(Deserialize)]
struct ModelFile {
    schema_version: u32,
    models: Vec<ModelDefinition>,
}
impl Catalog {
    pub fn bundled() -> Result<Self> {
        let providers = include_bytes!("../../../assets/ai/providers.json");
        let models = include_bytes!("../../../assets/ai/models.json.gz");
        ensure!(
            format!("{:x}", Sha256::digest(providers))
                == "f85a9993cc57ac0ff4bba92de2422e41e333e5ad05cd93c6f003c41d327a09e5",
            crate::i18n::text("msg.b17fba07a4e34b25")
        );
        ensure!(
            format!("{:x}", Sha256::digest(models))
                == "1fc69635f4c8ab96221e94c386c77a31846b36efcb95f7aa25e5fd49d2c2a7a1",
            crate::i18n::text("msg.08c106bbbfaf2537")
        );
        let p: ProviderFile = serde_json::from_slice(providers)?;
        let m: ModelFile = serde_json::from_slice(&inflate(models)?)?;
        ensure!(
            p.schema_version == 1 && m.schema_version == 1,
            crate::i18n::text("msg.e60d65d3903b115b")
        );
        let mut value = Self {
            providers: p.providers,
            models: m.models,
            dynamic_providers: p.builtin_dynamic_providers,
        };
        let supplement_bytes = include_bytes!("../../../assets/ai/supplement.json.gz");
        ensure!(
            format!("{:x}", Sha256::digest(supplement_bytes))
                == "089dfd099d7b968d613c6ee92129f1e3359b2f7b48caf4fad161aa30e5d8e769",
            crate::i18n::text("msg.bd5266780a7e2ded")
        );
        let supplement: Value = serde_json::from_slice(&inflate(supplement_bytes)?)?;
        if let Some(providers) = supplement["providers"].as_object() {
            for p in &mut value.providers {
                if let Some(raw) = providers.get(&p.id).and_then(Value::as_object) {
                    for (key, v) in raw {
                        p.metadata.entry(key.clone()).or_insert_with(|| v.clone());
                    }
                }
            }
        }
        let descriptions: BTreeMap<_, _> = supplement["descriptions"]
            .as_array()
            .context(crate::i18n::text("msg.2da13d5ada16494e"))?
            .iter()
            .filter_map(|v| {
                Some((
                    (
                        v["provider_id"].as_str()?.to_owned(),
                        v["catalog_key"].as_str()?.to_owned(),
                    ),
                    v["description"].clone(),
                ))
            })
            .collect();
        for m in &mut value.models {
            if let Some(description) =
                descriptions.get(&(m.provider_id.clone(), m.catalog_key.clone()))
            {
                m.metadata.insert("description".into(), description.clone());
            }
        }
        value.validate()?;
        ensure!(
            value.providers.len() == 235 && value.models.len() == 9005,
            crate::i18n::text("msg.06134766bf2b0cde")
        );
        Ok(value)
    }
    #[allow(dead_code)]
    pub fn from_normalized(providers_json: &[u8], models_json: &[u8]) -> Result<Self> {
        ensure!(
            providers_json.len() <= 4 * 1024 * 1024 && models_json.len() <= 64 * 1024 * 1024,
            crate::i18n::text("msg.ac57f66b5940fc04")
        );
        let p: ProviderFile = serde_json::from_slice(providers_json)?;
        let m: ModelFile = serde_json::from_slice(models_json)?;
        ensure!(
            p.schema_version == 1 && m.schema_version == 1,
            crate::i18n::text("msg.e60d65d3903b115b")
        );
        let catalog = Self {
            providers: p.providers,
            models: m.models,
            dynamic_providers: p.builtin_dynamic_providers,
        };
        catalog.validate()?;
        Ok(catalog)
    }
    pub fn diff(&self, next: &Catalog) -> CatalogDiff {
        let key = |m: &ModelDefinition| (m.provider_id.clone(), m.catalog_key.clone());
        let before: BTreeMap<_, _> = self.models.iter().map(|m| (key(m), m)).collect();
        let after: BTreeMap<_, _> = next.models.iter().map(|m| (key(m), m)).collect();
        let reference = |(p, k): &(String, String)| ModelRef {
            provider_id: p.clone(),
            catalog_key: k.clone(),
        };
        CatalogDiff {
            added: after
                .keys()
                .filter(|k| !before.contains_key(*k))
                .map(reference)
                .collect(),
            removed: before
                .keys()
                .filter(|k| !after.contains_key(*k))
                .map(reference)
                .collect(),
            changed_routes: after
                .iter()
                .filter(|(k, m)| {
                    before.get(*k).is_some_and(|old| {
                        old.wire_model_id != m.wire_model_id
                            || serde_json::to_vec(&old.api_routes).ok()
                                != serde_json::to_vec(&m.api_routes).ok()
                    })
                })
                .map(|(k, _)| reference(k))
                .collect(),
            changed_models: after
                .iter()
                .filter_map(|(key, model)| {
                    let old = before.get(key)?;
                    let fields = field_changes(
                        serde_json::to_value(old).expect("catalog definitions serialize"),
                        serde_json::to_value(model).expect("catalog definitions serialize"),
                    );
                    (!fields.is_empty()).then(|| ModelChange {
                        model: reference(key),
                        fields,
                    })
                })
                .collect(),
            added_providers: next
                .providers
                .iter()
                .filter(|p| self.provider(&p.id).is_none())
                .map(|p| p.id.clone())
                .collect(),
            removed_providers: self
                .providers
                .iter()
                .filter(|p| next.provider(&p.id).is_none())
                .map(|p| p.id.clone())
                .collect(),
            changed_providers: next
                .providers
                .iter()
                .filter_map(|p| {
                    let old = self.provider(&p.id)?;
                    let fields = field_changes(
                        serde_json::to_value(old).expect("provider definitions serialize"),
                        serde_json::to_value(p).expect("provider definitions serialize"),
                    );
                    (!fields.is_empty()).then(|| ProviderChange {
                        provider_id: p.id.clone(),
                        fields,
                    })
                })
                .collect(),
            dynamic_changes: {
                let keyed = |values: &[Value]| {
                    values
                        .iter()
                        .enumerate()
                        .map(|(index, v)| {
                            (
                                v.get("id")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("unknown-{index}")),
                                v.clone(),
                            )
                        })
                        .collect::<BTreeMap<_, _>>()
                };
                let old = keyed(&self.dynamic_providers);
                let new = keyed(&next.dynamic_providers);
                old.keys()
                    .chain(new.keys())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .filter(|key| old.get(*key) != new.get(*key))
                    .map(|key| {
                        let before = old.get(key).cloned();
                        let after = new.get(key).cloned();
                        DynamicProviderChange {
                            id: key.clone(),
                            kind: if before.is_none() {
                                "added"
                            } else if after.is_none() {
                                "removed"
                            } else {
                                "changed"
                            }
                            .into(),
                            fields: field_changes(
                                before.clone().unwrap_or(Value::Null),
                                after.clone().unwrap_or(Value::Null),
                            ),
                            before,
                            after,
                        }
                    })
                    .collect()
            },
        }
    }
    pub fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        for p in &self.providers {
            ensure!(
                ids.insert(&p.id) && !p.id.is_empty(),
                crate::i18n::text("msg.3ef20d29f2eedd0a")
            );
        }
        let mut dynamic_ids = BTreeSet::new();
        for provider in &self.dynamic_providers {
            let id = provider
                .get("id")
                .and_then(Value::as_str)
                .context(crate::i18n::text("msg.2c45250233bb7241"))?;
            ensure!(
                !id.is_empty() && id.len() <= 512 && dynamic_ids.insert(id),
                crate::i18n::text("msg.b4f191f8fa63fb19")
            );
        }
        let mut keys = BTreeSet::new();
        for m in &self.models {
            ensure!(
                ids.contains(&m.provider_id),
                crate::i18n::text("msg.b8891be39bfd319d")
            );
            ensure!(
                keys.insert((&m.provider_id, &m.catalog_key)),
                crate::i18n::text("msg.9c1dab0b3d029140")
            );
            ensure!(
                !m.wire_model_id.is_empty(),
                crate::i18n::text("msg.fbb09bf4a85c1ecc")
            );
            for r in &m.api_routes {
                ensure!(
                    self.provider(&m.provider_id)
                        .unwrap()
                        .routes
                        .iter()
                        .any(|v| v["id"] == r.route_id),
                    crate::i18n::text("msg.4c3810d4a333ad99")
                );
            }
        }
        for p in &self.providers {
            ensure!(
                self.models.iter().filter(|m| m.provider_id == p.id).count() == p.models_count,
                crate::i18n::text("msg.95ead513f3efdba8")
            );
        }
        Ok(())
    }
    pub fn provider(&self, id: &str) -> Option<&ProviderDefinition> {
        self.providers.iter().find(|p| p.id == id)
    }
    pub fn model(&self, reference: &ModelRef) -> Option<&ModelDefinition> {
        self.models.iter().find(|m| {
            m.provider_id == reference.provider_id && m.catalog_key == reference.catalog_key
        })
    }
    pub fn search<'a>(&'a self, provider: Option<&str>, needle: &str) -> Vec<&'a ModelDefinition> {
        let needle = needle.to_lowercase();
        self.models
            .iter()
            .filter(|m| {
                provider.is_none_or(|p| p == m.provider_id)
                    && format!("{} {} {}", m.provider_id, m.catalog_key, m.wire_model_id)
                        .to_lowercase()
                        .contains(&needle)
            })
            .collect()
    }
    pub fn coverage(
        &self,
        adapters: &BTreeMap<Protocol, (String, Vec<String>)>,
    ) -> Vec<CoverageRecord> {
        let mut out = Vec::new();
        for m in &self.models {
            let routes: Vec<_> = if m.api_routes.is_empty() {
                vec![None]
            } else {
                m.api_routes.iter().enumerate().map(Some).collect()
            };
            for route in routes {
                let evidence = route.and_then(|(_, r)| adapters.get(&r.protocol));
                let status =
                    if m.metadata.get("status").and_then(Value::as_str) == Some("deprecated") {
                        CoverageStatus::Deprecated
                    } else if m.model_type != "chat" {
                        CoverageStatus::Nonchat
                    } else if route.is_none() {
                        CoverageStatus::CatalogOnly
                    } else if evidence.is_some_and(|(_, e)| {
                        e.iter().any(|item| {
                            item == &format!(
                                "route:{}:{}",
                                m.provider_id,
                                route.map(|(_, r)| r.route_id.as_str()).unwrap_or_default()
                            )
                        })
                    }) {
                        CoverageStatus::FixtureTested
                    } else if evidence.is_some() {
                        CoverageStatus::Mapped
                    } else {
                        CoverageStatus::NeedsAdapter
                    };
                out.push(CoverageRecord {
                    provider_id: m.provider_id.clone(),
                    catalog_key: m.catalog_key.clone(),
                    wire_id: m.wire_model_id.clone(),
                    route_index: route.map(|(i, _)| i),
                    route: route.map(|(_, r)| r.route_id.clone()).unwrap_or_default(),
                    protocol: route.map(|(_, r)| r.protocol.clone()),
                    auth_family: auth_methods(&m.provider_id),
                    adapter_version: evidence.map(|e| e.0.clone()),
                    status,
                    evidence: evidence.map(|e| e.1.clone()).unwrap_or_else(|| {
                        vec!["assets/ai/provenance.json (catalog only; no live inference)".into()]
                    }),
                });
            }
        }
        out
    }
}
pub fn auth_methods(provider: &str) -> Vec<AuthMethod> {
    use AuthMethod::*;
    match provider {
        "github-copilot" => vec![CopilotDevice],
        "amazon-bedrock" => vec![BedrockBearer, AwsProfile, AwsSso],
        "azure" => vec![ApiKey, AzureCli],
        "google-vertex" => vec![ApiKey, GoogleAdc, ServiceAccount],
        "gitlab" => vec![GitLabPat, OAuthPkce],
        "sap-ai-core" => vec![ClientCredentials],
        "watsonx" => vec![ClientCredentials],
        "snowflake-cortex" => vec![SnowflakePat, OAuthPkce],
        "openai" => vec![ApiKey, ChatGpt, LegacyCodex],
        "poe" => vec![ApiKey, PoeOAuth],
        "digitalocean" => vec![ApiKey, DigitalOceanOAuth],
        "opencode" => vec![ApiKey, ConsoleDevice],
        "ollama" | "vllm" | "lmstudio" => vec![None, ApiKey],
        "claude-agent" | "codex-cli" | "grok-cli" => vec![ExternalCli],
        _ => vec![ApiKey, EnvReference],
    }
}
fn inflate(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut result = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut result)
        .context(crate::i18n::text("msg.17c2c0d714c43202"))?;
    ensure!(
        result.len() <= 64 * 1024 * 1024,
        crate::i18n::text("msg.99fd201b4cf57646")
    );
    Ok(result)
}

