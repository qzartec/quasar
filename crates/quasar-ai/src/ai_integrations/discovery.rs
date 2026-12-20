use super::*;
use sha2::{Digest, Sha256};
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug)]
pub enum DiscoveryKind {
    OllamaTags,
    #[allow(dead_code)]
    OllamaShow { model: String },
    LmStudio,
    OpenAiModels,
    Modal,
    DigitalOceanRouters,
    CopilotModels,
}
#[derive(Clone, Debug)]
pub struct DiscoveryRequest {
    pub url: url::Url,
    pub method: reqwest::Method,
    pub body: Option<Value>,
}
#[derive(Clone, Debug)]
pub struct DiscoveredModel {
    pub id: String,
    pub name: String,
    pub model_type: String,
    pub context: Option<u64>,
    pub output: Option<u64>,
    pub metadata: Value,
}
pub fn prepare(base: &str, kind: &DiscoveryKind) -> Result<DiscoveryRequest> {
    let mut root = validated_base(base)?;
    let tail = match kind {
        DiscoveryKind::OllamaTags | DiscoveryKind::OllamaShow { .. } | DiscoveryKind::LmStudio => {
            let path = root
                .path()
                .trim_end_matches('/')
                .trim_end_matches("/v1")
                .trim_end_matches("/api")
                .to_owned();
            root.set_path(&path);
            match kind {
                DiscoveryKind::OllamaTags => "api/tags",
                DiscoveryKind::OllamaShow { .. } => "api/show",
                _ => "api/v1/models",
            }
        }
        DiscoveryKind::DigitalOceanRouters => "v2/gen-ai/models/routers",
        DiscoveryKind::OpenAiModels | DiscoveryKind::Modal | DiscoveryKind::CopilotModels => {
            "models"
        }
    };
    let body = match kind {
        DiscoveryKind::OllamaShow { model } => {
            ensure!(
                !model.is_empty() && model.len() <= 2048 && !model.chars().any(char::is_control),
                crate::i18n::text("msg.b0d7e87372441c09")
            );
            Some(json!({"model":model}))
        }
        _ => None,
    };
    Ok(DiscoveryRequest {
        url: append_operation(root.as_str(), tail)?,
        method: if body.is_some() {
            reqwest::Method::POST
        } else {
            reqwest::Method::GET
        },
        body,
    })
}
pub fn decode(kind: &DiscoveryKind, bytes: &[u8]) -> Result<Vec<DiscoveredModel>> {
    ensure!(
        bytes.len() <= 4 * 1024 * 1024,
        crate::i18n::text("msg.027457cbfed55f8c")
    );
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.375f664ade7d6372")))?;
    ensure!(
        v.get("error").is_none_or(Value::is_null),
        crate::i18n::text("msg.9269c53585a3d9ce")
    );
    if matches!(kind, DiscoveryKind::OllamaShow { .. }) {
        let context = v["model_info"]
            .as_object()
            .map(|o| {
                o.iter()
                    .filter(|(k, _)| k.ends_with(".context_length"))
                    .filter_map(|(_, v)| limit(v))
                    .min()
            })
            .flatten();
        let id = match kind {
            DiscoveryKind::OllamaShow { model } => model.clone(),
            _ => unreachable!(),
        };
        return Ok(vec![DiscoveredModel {
            id: id.clone(),
            name: id,
            model_type: "chat".into(),
            context,
            output: None,
            metadata: json!({"capabilities":v.get("capabilities"),"details":v.get("details")}),
        }]);
    }
    let items = match kind {
        DiscoveryKind::OllamaTags | DiscoveryKind::LmStudio => v.get("models"),
        DiscoveryKind::DigitalOceanRouters => v.get("routers"),
        _ => v.get("data"),
    }
    .and_then(Value::as_array)
    .context(crate::i18n::text("msg.7dd16e12e95cb4dd"))?;
    ensure!(
        items.len() <= 20000,
        crate::i18n::text("msg.9ca3801637cc2c5b")
    );
    let mut out = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    for item in items {
        let id = match kind {
            DiscoveryKind::OllamaTags => item.get("name").or_else(|| item.get("model")),
            DiscoveryKind::LmStudio => item.get("key"),
            _ => item.get("id"),
        }
        .and_then(Value::as_str)
        .context(crate::i18n::text("msg.e5b711736952f054"))?;
        ensure!(
            !id.is_empty()
                && id.len() <= 2048
                && !id.chars().any(char::is_control)
                && ids.insert(id),
            crate::i18n::text("msg.824ae0bf6046d24f")
        );
        let name = item
            .get("display_name")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(id);
        ensure!(
            name.len() <= 4096,
            crate::i18n::text("msg.d5c254ed606cb341")
        );
        let mut context = item
            .get("max_context_length")
            .or_else(|| item.get("context_length"))
            .and_then(limit);
        if matches!(kind, DiscoveryKind::LmStudio) {
            if let Some(instances) = item.get("loaded_instances").and_then(Value::as_array) {
                if !instances.is_empty() {
                    let values = instances
                        .iter()
                        .map(|v| {
                            limit(&v["config"]["context_length"])
                                .context(crate::i18n::text("msg.9ace575b307f32ef"))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    context = values.into_iter().min();
                }
            }
        }
        let mut output = item.get("max_output_length").and_then(limit);
        if matches!(kind, DiscoveryKind::CopilotModels) {
            if let Some(value) = item.pointer("/capabilities/limits/max_context_window_tokens") {
                context = Some(limit(value).context(crate::i18n::text("msg.dad1aa72d4e91348"))?);
            }
            if let Some(value) = item.pointer("/capabilities/limits/max_output_tokens") {
                output = Some(limit(value).context(crate::i18n::text("msg.754082ad045153da"))?);
            }
            if let Some(endpoints) = item.get("supported_endpoints") {
                let endpoints = endpoints
                    .as_array()
                    .context(crate::i18n::text("msg.b4351531dfb2502c"))?;
                ensure!(
                    endpoints.len() <= 64
                        && endpoints.iter().all(|value| value
                            .as_str()
                            .is_some_and(|s| !s.is_empty()
                                && s.len() <= 256
                                && !s.chars().any(char::is_control))),
                    crate::i18n::text("msg.1f12af358384a9c8")
                );
            }
        }
        let model_type = if item.get("type").and_then(Value::as_str) == Some("decision") {
            "decision"
        } else if item
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| matches!(t, "embedding" | "image"))
        {
            item["type"].as_str().unwrap()
        } else {
            "chat"
        };
        let mut metadata = serde_json::Map::new();
        for key in [
            "base_model_id",
            "hugging_face_id",
            "architecture",
            "input_modalities",
            "output_modalities",
            "pricing",
            "supported_sampling_parameters",
            "supported_features",
            "reasoning_options",
            "interleaved",
            "capabilities",
            "details",
            "digest",
            "loaded_instances",
        ] {
            if let Some(value) = item.get(key) {
                metadata.insert(key.into(), value.clone());
            }
        }
        if matches!(kind, DiscoveryKind::CopilotModels) {
            for key in [
                "supported_endpoints",
                "model_picker_enabled",
                "policy",
                "billing",
                "is_chat_fallback",
                "version",
                "preview",
            ] {
                if let Some(value) = item.get(key) {
                    metadata.insert(key.into(), value.clone());
                }
            }
            let unavailable = item.get("model_picker_enabled") == Some(&Value::Bool(false))
                || item.pointer("/policy/state").and_then(Value::as_str) == Some("disabled");
            if unavailable {
                metadata.insert("available".into(), Value::Bool(false));
            }
        }
        out.push(DiscoveredModel {
            id: id.into(),
            name: name.into(),
            model_type: model_type.into(),
            context,
            output,
            metadata: Value::Object(metadata),
        });
    }
    Ok(out)
}
fn limit(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n > 0 && *n <= 1_000_000_000)
}
#[cfg_attr(not(test), allow(dead_code))]
pub fn cache_key(connection: &str, account: &str, endpoint: &url::Url, region: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(connection, account, endpoint.as_str(), region))
                .unwrap_or_default()
        )
    )
}


