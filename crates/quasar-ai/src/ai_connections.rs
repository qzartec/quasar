use crate::ai_registry::{AuthMethod, ModelRef, Protocol};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
const PUBLIC_SETTINGS: &[&str] = &[
    "sso_region",
    "role_arn",
    "role_session_name",
    "gitlab_gateway",
    "discovery_kind",
    "region",
    "project",
    "location",
    "publisher",
    "deployment",
    "resource",
    "tenant",
    "subscription",
    "account",
    "role",
    "resource_group",
    "gateway",
    "upstream_provider",
    "billing_mode",
    "api_version",
    "version",
    "organization",
    "root_namespace",
    "root_namespace_id",
    "namespace_id",
    "project_id",
    "instance",
    "issuer",
    "audience",
    "client_id",
    "scope",
    "env_reference",
    "external_profile",
    "cli_executable",
    "effort",
    "max_tokens",
    "confirmation_threshold",
    "routing_policy",
    "legacy_provider",
    "legacy_binding",
    "manual_model",
    "discovery_mode",
    "service_endpoint",
    "oauth_authorize_url",
    "oauth_token_url",
    "oauth_device_url",
    "oauth_scope",
    "auth_client_approved",
    "external_source_path",
    "azure_audience",
    "sso_start_url",
    "endpoint_override",
    "product",
    "endpoint_host",
    "databricks_host",
    "account_id",
    "role_name",
    "base_url",
    "auth_style",
    "gateway_mode",
    "app_code",
    "reasoning",
    "reasoning_effort",
    "thinking_mode",
    "thinking_budget",
    "tags",
    "allow_fallbacks",
    "accountId",
    "gatewayId",
    "gateway_id",
    "CLOUDFLARE_ACCOUNT_ID",
    "CLOUDFLARE_GATEWAY_ID",
    "DATABRICKS_HOST",
    "AZURE_RESOURCE_NAME",
];

pub fn public_setting_names() -> &'static [&'static str] {
    PUBLIC_SETTINGS
}
pub fn provider_auth_methods(provider: &str) -> Vec<AuthMethod> {
    use AuthMethod::*;
    match provider {
        "github-copilot" => vec![CopilotDevice],
        "claude-agent" | "codex-cli" | "grok-cli" => vec![ExternalCli],
        _ => vec![
            None,
            ApiKey,
            SensitiveHeaders,
            EnvReference,
            OAuthPkce,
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
            ChatGpt,
            LegacyCodex,
            CopilotDevice,
            GitLabPat,
            SnowflakePat,
            PoeOAuth,
            DigitalOceanOAuth,
            ConsoleDevice,
        ],
    }
}
pub fn default_auth_method(provider: &str) -> AuthMethod {
    match provider {
        "github-copilot" => AuthMethod::CopilotDevice,
        "claude-agent" | "codex-cli" | "grok-cli" => AuthMethod::ExternalCli,
        "ollama" | "vllm" | "lmstudio" => AuthMethod::None,
        _ => AuthMethod::ApiKey,
    }
}
#[path = "ai_connection_exchange.rs"]
pub mod exchange;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionProfile {
    pub id: String,
    pub provider_id: String,
    pub name: String,
    pub endpoint: String,
    pub protocol: Protocol,
    pub auth: AuthMethod,
    pub credential_id: Option<String>,
    #[serde(default)]
    pub access_credential_id: Option<String>,
    #[serde(default)]
    pub public_settings: BTreeMap<String, String>,
    pub revision: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelBinding {
    pub connection_id: String,
    pub model: ModelRef,
    pub route_index: usize,
    pub wire_model_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionStore {
    pub version: u32,
    pub profiles: Vec<ConnectionProfile>,
    pub active: Option<ModelBinding>,
    #[serde(default)]
    pub custom_models: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    disk_snapshot: Option<Vec<u8>>,
}
impl Default for ConnectionStore {
    fn default() -> Self {
        Self {
            version: 2,
            profiles: Vec::new(),
            active: None,
            custom_models: BTreeMap::new(),
            disk_snapshot: None,
        }
    }
}
const FILE: &str = "ai-connections-v2.json";
#[cfg_attr(not(test), allow(dead_code))]
impl ConnectionProfile {
    pub fn new(
        provider_id: String,
        name: String,
        endpoint: String,
        protocol: Protocol,
        auth: AuthMethod,
    ) -> Result<Self> {
        let mut random = [0u8; 16];
        rand_core::RngCore::try_fill_bytes(&mut rand_core::OsRng, &mut random)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.1276ccbd8a462f65")))?;
        let id = format!(
            "c-{}",
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let value = Self {
            id,
            provider_id,
            name,
            endpoint,
            protocol,
            auth,
            credential_id: None,
            access_credential_id: None,
            public_settings: BTreeMap::new(),
            revision: 1,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn validate(&self) -> Result<()> {
        for value in [&self.id, &self.provider_id, &self.name] {
            ensure!(
                !value.trim().is_empty()
                    && value.len() <= 512
                    && !value.chars().any(char::is_control),
                crate::i18n::text("msg.9368fe138701d18e")
            );
        }
        ensure!(
            self.provider_id != "claude-agent" || self.auth == AuthMethod::ExternalCli,
            crate::i18n::text("msg.0c617ddea1f4e5cd")
        );
        ensure!(
            self.provider_id != "github-copilot" || self.auth == AuthMethod::CopilotDevice,
            crate::i18n::text("msg.0df6a5e140382b0c")
        );
        ensure!(self.revision > 0, crate::i18n::text("msg.46dd13d0cc0fe9db"));
        ensure!(
            !matches!(self.protocol, Protocol::Unknown(_)),
            crate::i18n::text("msg.264de64e2cd71b5f")
        );
        if self.auth != AuthMethod::ExternalCli {
            crate::ai_transport::canonical_destination(
                &url::Url::parse(&self.endpoint)
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.3f935db04ed2218f")))?,
            )?;
        } else {
            ensure!(
                self.endpoint.len() <= 2048 && !self.endpoint.chars().any(char::is_control),
                crate::i18n::text("msg.4e3a9b0764643db7")
            );
        }
        ensure!(
            self.public_settings.len() <= 64,
            crate::i18n::text("msg.5c84f40989482896")
        );
        for (key, value) in &self.public_settings {
            ensure!(
                PUBLIC_SETTINGS.contains(&key.as_str()),
                crate::i18n::text("msg.2a5ab13c3d6be8bc")
            );
            ensure!(
                value.len() <= 4096 && !value.chars().any(char::is_control),
                crate::i18n::text("msg.fb2d4a5b3b2ef41f")
            );
        }
        for id in self
            .credential_id
            .iter()
            .chain(self.access_credential_id.iter())
        {
            ensure!(
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
                crate::i18n::text("msg.b8d698d2aae0c746")
            );
        }
        Ok(())
    }
    #[allow(dead_code)]
    pub fn binding_digest(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        self.validate()?;
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self)?)))
    }
}
fn read_store_file(path: &std::path::Path) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        file.metadata()?.len() <= 4 * 1024 * 1024,
        crate::i18n::text("msg.e4fd48efc177a602")
    );
    let mut bytes = Vec::new();
    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 4 * 1024 * 1024,
        crate::i18n::text("msg.e4fd48efc177a602")
    );
    Ok(Some(bytes))
}
#[cfg_attr(not(test), allow(dead_code))]
impl ConnectionStore {
    pub fn load() -> Result<Self> {
        let path = crate::storage::path(FILE)?;
        match read_store_file(&path)? {
            Some(bytes) => {
                let mut value: Self = serde_json::from_slice(&bytes)
                    .context(crate::i18n::text("msg.3ed8ee4d9d0afc26"))?;
                value.validate()?;
                value.disk_snapshot = Some(bytes);
                Ok(value)
            }
            None => Ok(Self::default()),
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 2 && self.profiles.len() <= 1024,
            crate::i18n::text("msg.8e119ee3fee9ac0e")
        );
        let mut ids = BTreeSet::new();
        for p in &self.profiles {
            p.validate()?;
            ensure!(ids.insert(&p.id), crate::i18n::text("msg.62c38ec969aa9a4e"));
        }
        for (id, models) in &self.custom_models {
            ensure!(
                self.profiles.iter().any(|p| &p.id == id),
                crate::i18n::text("msg.d13764bfc16c4085")
            );
            exchange::validate_model_ids(models)?;
        }
        if let Some(active) = &self.active {
            let profile = self
                .profiles
                .iter()
                .find(|p| p.id == active.connection_id)
                .context(crate::i18n::text("msg.15edc7f4c06a1ba7"))?;
            ensure!(
                profile.provider_id == active.model.provider_id
                    && !active.model.catalog_key.is_empty()
                    && (!active.wire_model_id.is_empty()
                        || profile.auth == AuthMethod::ExternalCli),
                crate::i18n::text("msg.2fa78831021b9f4e")
            );
        }
        Ok(())
    }
    pub fn save(&mut self) -> Result<()> {
        self.validate()?;
        let path = crate::storage::path("ai-connections-v2.lock")?;
        std::fs::create_dir_all(
            path.parent()
                .context(crate::i18n::text("msg.ce4c01b2d14a6975"))?,
        )?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .context(crate::i18n::text("msg.bd8492c63df6e2c8"))?;
        let path = crate::storage::path(FILE)?;
        let actual = read_store_file(&path)?;
        ensure!(
            actual == self.disk_snapshot,
            crate::i18n::text("msg.7021c0b96d434a1a")
        );
        let next = serde_json::to_vec_pretty(self)?;
        ensure!(
            next.len() <= 4 * 1024 * 1024,
            crate::i18n::text("msg.c1b78ffd6e525ad0")
        );
        if actual.as_ref() == Some(&next) {
            self.disk_snapshot = actual;
            return Ok(());
        }
        if let Some(original) = &actual {
            use sha2::{Digest, Sha256};
            use std::io::Write;
            let backup = path.with_file_name(format!(
                "ai-connections-v2.{:x}.backup.json",
                Sha256::digest(original)
            ));
            let mut temporary = tempfile::NamedTempFile::new_in(
                path.parent()
                    .context(crate::i18n::text("msg.ce4c01b2d14a6975"))?,
            )?;
            temporary.write_all(original)?;
            temporary.as_file().sync_all()?;
            match temporary.persist_noclobber(&backup) {
                Ok(_) => {}
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.error.into()),
            }
            ensure!(
                read_store_file(&backup)?.as_ref() == Some(original),
                crate::i18n::text("msg.b4d7dc10111f2a8f")
            );
        }
        crate::storage::save(FILE, self)?;
        ensure!(
            read_store_file(&path)?.as_ref() == Some(&next),
            crate::i18n::text("msg.6d25b5877c56cb10")
        );
        self.disk_snapshot = Some(next);
        Ok(())
    }
    pub fn upsert(
        &mut self,
        mut profile: ConnectionProfile,
        expected_revision: Option<u64>,
    ) -> Result<()> {
        profile.validate()?;
        if let Some(index) = self.profiles.iter().position(|p| p.id == profile.id) {
            ensure!(
                expected_revision == Some(self.profiles[index].revision),
                crate::i18n::text("msg.08416250ba96445c")
            );
            profile.revision = self.profiles[index]
                .revision
                .checked_add(1)
                .context(crate::i18n::text("msg.8cea6c63cece5e5e"))?;
            self.profiles[index] = profile;
        } else {
            ensure!(
                expected_revision.is_none(),
                crate::i18n::text("msg.1a5ee499319a247c")
            );
            self.profiles.push(profile);
        }
        Ok(())
    }
    pub fn remove(&mut self, id: &str) -> bool {
        let old = self.profiles.len();
        self.profiles.retain(|p| p.id != id);
        self.custom_models.remove(id);
        if self.active.as_ref().is_some_and(|b| b.connection_id == id) {
            self.active = None;
        }
        old != self.profiles.len()
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn legacy_preview(
        config: &crate::ai_provider::Config,
    ) -> Result<(ConnectionProfile, ModelBinding)> {
        config.validate()?;
        let (provider, protocol, auth) = match config.provider {
            crate::ai_provider::Provider::DeepSeek => {
                ("deepseek", Protocol::ChatCompletions, AuthMethod::ApiKey)
            }
            crate::ai_provider::Provider::Qwen => {
                ("alibaba", Protocol::ChatCompletions, AuthMethod::ApiKey)
            }
            crate::ai_provider::Provider::Local => (
                "custom-legacy",
                Protocol::ChatCompletions,
                AuthMethod::ApiKey,
            ),
            crate::ai_provider::Provider::ClaudeCli => {
                ("claude-agent", Protocol::Messages, AuthMethod::ExternalCli)
            }
            crate::ai_provider::Provider::CodexCli => {
                ("codex-cli", Protocol::Responses, AuthMethod::ExternalCli)
            }
            crate::ai_provider::Provider::GrokCli => (
                "grok-cli",
                Protocol::ChatCompletions,
                AuthMethod::ExternalCli,
            ),
        };
        let endpoint = if config.provider.is_cli() {
            config.cli_executable.clone()
        } else {
            config.base_url.clone()
        };
        let mut p = ConnectionProfile::new(
            provider.into(),
            format!("{} (legacy)", config.provider.label()),
            endpoint,
            protocol,
            auth,
        )?;
        if !config.provider.is_cli() {
            p.public_settings
                .insert("legacy_binding".into(), config.binding()?);
        }
        p.public_settings
            .insert("legacy_provider".into(), format!("{:?}", config.provider));
        p.public_settings
            .insert("max_tokens".into(), config.max_tokens.to_string());
        p.public_settings.insert(
            "confirmation_threshold".into(),
            config.confirmation_threshold.to_string(),
        );
        if let Some(effort) = &config.effort {
            p.public_settings.insert("effort".into(), effort.clone());
        }
        let binding = ModelBinding {
            connection_id: p.id.clone(),
            model: ModelRef {
                provider_id: provider.into(),
                catalog_key: if config.model.is_empty() && config.provider.is_cli() {
                    "__cli_default__".into()
                } else {
                    config.model.clone()
                },
            },
            wire_model_id: config.model.clone(),
            route_index: 0,
        };
        Ok((p, binding))
    }
}

