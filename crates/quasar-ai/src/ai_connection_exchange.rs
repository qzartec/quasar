#![cfg_attr(not(test), allow(dead_code))]
use super::*;
use sha2::{Digest, Sha256};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclarativeProvider {
    pub name: String,
    pub endpoint: String,
    pub protocol: Protocol,
    pub auth: AuthMethod,
    pub models: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomProviderDocument {
    pub schema_version: u32,
    pub providers: Vec<DeclarativeProvider>,
}
#[derive(Clone)]
pub struct ImportPreview {
    pub document: CustomProviderDocument,
    pub profiles: Vec<ConnectionProfile>,
    expected_fingerprint: String,
    document_fingerprint: String,
}
pub fn validate_model_ids(models: &[String]) -> Result<()> {
    ensure!(
        !models.is_empty() && models.len() <= 512,
        "Custom model list must contain1–512 models"
    );
    let mut unique = BTreeSet::new();
    for id in models {
        ensure!(
            !id.trim().is_empty()
                && id.len() <= 2048
                && !id.chars().any(char::is_control)
                && unique.insert(id),
            crate::ai_runtime::RuntimePhrase("msg.958ec760a3756f5b")
        );
    }
    Ok(())
}
fn no_key_endpoint_allowed(endpoint: &str) -> bool {
    url::Url::parse(endpoint)
        .ok()
        .and_then(|url| crate::ai_transport::canonical_destination(&url).ok())
        .is_some_and(|url| {
            url.host_str().is_some_and(|host| {
                host.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback())
            })
        })
}
fn validate_provider(value: &DeclarativeProvider) -> Result<()> {
    ensure!(
        matches!(
            value.auth,
            AuthMethod::ApiKey | AuthMethod::None | AuthMethod::SensitiveHeaders
        ),
        crate::ai_runtime::RuntimePhrase("msg.d8ae78d108654f0d")
    );
    ensure!(
        matches!(
            value.protocol,
            Protocol::ChatCompletions
                | Protocol::Responses
                | Protocol::Messages
                | Protocol::GenerateContent
                | Protocol::Interactions
                | Protocol::CohereChat
                | Protocol::Converse
                | Protocol::Images
                | Protocol::Decisions
                | Protocol::GeminiDecisions
        ),
        crate::ai_runtime::RuntimePhrase("msg.a2a59ecc9489aada")
    );
    validate_model_ids(&value.models)?;
    let profile = ConnectionProfile::new(
        "custom-import-validation".into(),
        value.name.clone(),
        value.endpoint.clone(),
        value.protocol.clone(),
        value.auth.clone(),
    )?;
    if value.auth == AuthMethod::None {
        ensure!(
            no_key_endpoint_allowed(&profile.endpoint),
            crate::ai_runtime::RuntimePhrase("msg.09c64e3803202391")
        );
    }
    Ok(())
}
fn validate_document(value: &CustomProviderDocument) -> Result<()> {
    ensure!(
        value.schema_version == 1 && !value.providers.is_empty() && value.providers.len() <= 64,
        crate::ai_runtime::RuntimePhrase("msg.4593d2edaab577ad")
    );
    let mut unique = BTreeSet::new();
    for p in &value.providers {
        validate_provider(p)?;
        let endpoint = crate::ai_transport::canonical_destination(&url::Url::parse(&p.endpoint)?)?;
        ensure!(
            unique.insert((
                p.name.clone(),
                endpoint.to_string(),
                p.protocol.as_str().to_owned()
            )),
            crate::ai_runtime::RuntimePhrase("msg.bce8e2a60cb693a5")
        );
    }
    Ok(())
}
fn fingerprint(store: &ConnectionStore) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(store)?)))
}
fn document_fingerprint(document: &CustomProviderDocument) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(document)?)
    ))
}
pub fn preview_import(bytes: &[u8], store: &ConnectionStore) -> Result<ImportPreview> {
    ensure!(
        bytes.len() <= 1024 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.e58e8791720c7708")
    );
    store.validate()?;
    let document: CustomProviderDocument = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.d7de5a15f716e27c")))?;
    validate_document(&document)?;
    ensure!(
        store.profiles.len() + document.providers.len() <= 1024,
        crate::ai_runtime::RuntimePhrase("msg.b08e031c23e21baf")
    );
    let profiles = document
        .providers
        .iter()
        .map(|p| {
            let mut profile = ConnectionProfile::new(
                "custom-import".into(),
                p.name.clone(),
                p.endpoint.clone(),
                p.protocol.clone(),
                p.auth.clone(),
            )?;
            profile.provider_id = format!("custom-{}", profile.id);
            Ok(profile)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ImportPreview {
        expected_fingerprint: fingerprint(store)?,
        document_fingerprint: document_fingerprint(&document)?,
        document,
        profiles,
    })
}
pub fn apply_reviewed_import(preview: &ImportPreview) -> Result<ConnectionStore> {
    validate_document(&preview.document)?;
    ensure!(
        document_fingerprint(&preview.document)? == preview.document_fingerprint,
        crate::ai_runtime::RuntimePhrase("msg.7e9a70e5b19a28bc")
    );
    let mut store = ConnectionStore::load()?;
    ensure!(
        fingerprint(&store)? == preview.expected_fingerprint,
        crate::ai_runtime::RuntimePhrase("msg.147e2850fc48b5f4")
    );
    ensure!(
        preview.profiles.len() == preview.document.providers.len(),
        crate::ai_runtime::RuntimePhrase("msg.e072a3db3e89e5ea")
    );
    for (profile, source) in preview.profiles.iter().zip(&preview.document.providers) {
        ensure!(
            profile.name == source.name
                && profile.endpoint == source.endpoint
                && profile.protocol == source.protocol
                && profile.auth == source.auth
                && profile.provider_id == format!("custom-{}", profile.id)
                && profile.credential_id.is_none()
                && profile.access_credential_id.is_none()
                && profile.public_settings.is_empty()
                && profile.revision == 1,
            crate::ai_runtime::RuntimePhrase("msg.000d9013cb938530")
        );
        ensure!(
            !store.profiles.iter().any(|p| p.id == profile.id),
            crate::ai_runtime::RuntimePhrase("msg.e787a221decb4d6e")
        );
        store
            .custom_models
            .insert(profile.id.clone(), source.models.clone());
        store.upsert(profile.clone(), None)?;
    }
    store.save()?;
    Ok(store)
}
pub fn export_supported(profile: &ConnectionProfile) -> bool {
    (matches!(
        profile.provider_id.as_str(),
        "custom" | "ollama" | "lmstudio" | "vllm"
    ) || profile.provider_id.starts_with("custom-"))
        && profile.validate().is_ok()
        && (profile.auth != AuthMethod::None || no_key_endpoint_allowed(&profile.endpoint))
        && matches!(
            profile.auth,
            AuthMethod::None | AuthMethod::ApiKey | AuthMethod::SensitiveHeaders
        )
        && matches!(
            profile.protocol,
            Protocol::ChatCompletions
                | Protocol::Responses
                | Protocol::Messages
                | Protocol::GenerateContent
                | Protocol::Interactions
                | Protocol::CohereChat
                | Protocol::Converse
                | Protocol::Images
                | Protocol::Decisions
                | Protocol::GeminiDecisions
        )
}
pub fn export_provider(profile: &ConnectionProfile, models: &[String]) -> Result<Vec<u8>> {
    profile.validate()?;
    ensure!(
        export_supported(profile),
        crate::ai_runtime::RuntimePhrase("msg.6cbac56a6d7bf903")
    );
    let document = CustomProviderDocument {
        schema_version: 1,
        providers: vec![DeclarativeProvider {
            name: profile.name.clone(),
            endpoint: profile.endpoint.clone(),
            protocol: profile.protocol.clone(),
            auth: profile.auth.clone(),
            models: models.to_vec(),
        }],
    };
    validate_document(&document)?;
    let bytes = serde_json::to_vec_pretty(&document)?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.b31766ba39031232")
    );
    Ok(bytes)
}

