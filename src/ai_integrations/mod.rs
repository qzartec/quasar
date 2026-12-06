use crate::{
    ai_protocols::{CodecCapabilities, EncodedRequest, Support},
    ai_registry::{ModelDefinition, Protocol, Route},
};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
pub mod digitalocean;
pub mod discovery;
pub mod fastrouter;
pub mod kling;
pub use crate::ai_protocols::ImageControls;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthStyle {
    None,
    Bearer,
    AnthropicKey,
    GoogleKey,
    CloudflareGateway,
    AzureKey,
}
#[derive(Clone, Debug)]
pub struct ResolvedPreset {
    pub url: url::Url,
    pub auth_style: AuthStyle,
    pub headers: Vec<(String, String)>,
    pub upstream_disclosure: bool,
}
pub fn resolve(
    provider: &str,
    route: &Route,
    model: &str,
    settings: &BTreeMap<String, String>,
    encoded: &mut EncodedRequest,
) -> Result<ResolvedPreset> {
    let mut base = settings
        .get("base_url")
        .cloned()
        .unwrap_or_else(|| route.base_url.clone());
    if provider == "nvidia"
        && matches!(route.protocol, Protocol::Images)
        && route.sdk.as_object().is_some_and(|sdk| sdk.is_empty())
    {
        let endpoint = crate::ai_protocols::nvidia_image_endpoint(model)
            .context(crate::i18n::text("msg.7af9ab18428881e3"))?;
        ensure!(
            base.trim_end_matches('/') == endpoint
                && route.base_url.trim_end_matches('/') == endpoint,
            crate::i18n::text("msg.1326611566de17aa")
        );
    }
    let gateway = matches!(
        provider,
        "openrouter"
            | "vercel"
            | "cloudflare-ai-gateway"
            | "merge-gateway"
            | "requesty"
            | "helicone"
            | "llmgateway"
            | "kilo"
            | "zenmux"
            | "aihubmix"
    );
    let mut headers = encoded.headers.clone();
    if gateway {
        headers.push(("x-title".into(), "QUASAR".into()));
    }
    if provider == "aihubmix" {
        let mut parsed = validated_base(&base)?;
        let root = parsed
            .path()
            .trim_end_matches('/')
            .trim_end_matches("/v1")
            .trim_end_matches("/gemini/v1beta")
            .to_owned();
        parsed.set_path(&format!(
            "{root}{}",
            if matches!(
                route.protocol,
                Protocol::GenerateContent | Protocol::Interactions
            ) {
                "/gemini/v1beta"
            } else {
                "/v1"
            }
        ));
        base = parsed.to_string();
        if let Some(code) = settings.get("app_code") {
            ensure!(
                !code.is_empty() && code.len() <= 128 && code.bytes().all(|b| b.is_ascii_graphic()),
                crate::i18n::text("msg.f01f43be624af331")
            );
            headers.push(("APP-Code".into(), code.clone()));
        }
    }
    if provider == "venice"
        && matches!(
            route.protocol,
            Protocol::ChatCompletions | Protocol::Responses
        )
    {
        encoded.body["venice_parameters"] = json!({"enable_web_search":"off","enable_web_scraping":false,"enable_web_citations":false,"enable_x_search":false,"include_venice_system_prompt":false});
    }
    if provider.starts_with("minimax") && matches!(route.protocol, Protocol::ChatCompletions) {
        encoded.body["reasoning_split"] = json!(true);
    }
    if provider == "salad-cloud" {
        if settings.get("reasoning").is_some_and(|v| v == "none") {
            encoded.body["chat_template_kwargs"] = json!({"enable_thinking":false});
        }
        if let Some(e) = settings.get("reasoning_effort") {
            ensure!(
                matches!(e.as_str(), "low" | "medium" | "high"),
                crate::i18n::text("msg.319dc25258c49afc")
            );
            encoded.body["reasoning_effort"] = json!(e);
        }
    }
    if provider == "merge-gateway" {
        if let Some(tags) = settings.get("tags") {
            ensure!(
                encoded.media_body.is_none(),
                crate::i18n::text("msg.51488eec4f046ca8")
            );
            let tags: Vec<String> =
                serde_json::from_str(tags).context(crate::i18n::text("msg.8e840862cbe74aec"))?;
            ensure!(
                tags.len() <= 16
                    && tags
                        .iter()
                        .all(|v| v.len() <= 128 && !v.chars().any(char::is_control)),
                crate::i18n::text("msg.8e840862cbe74aec")
            );
            encoded.body["tags"] = json!(tags);
        }
    }
    if provider == "openrouter" {
        let allow = settings
            .get("allow_fallbacks")
            .map(String::as_str)
            .unwrap_or("false");
        ensure!(
            matches!(allow, "true" | "false"),
            crate::i18n::text("msg.47010cc513815dc6")
        );
        ensure!(
            encoded.media_body.is_none(),
            crate::i18n::text("msg.ce247fe1a26d156f")
        );
        encoded.body["provider"] = json!({"allow_fallbacks":allow=="true"});
    }
    if provider == "fastrouter" && matches!(route.protocol, Protocol::Images) {
        ensure!(
            encoded.media_body.is_none(),
            crate::i18n::text("msg.5952cca723dd82a4")
        );
        if matches!(
            image_family(provider, route)?,
            crate::ai_protocols::ImageFamily::FastRouterAsync
        ) {
            ensure!(
                settings
                    .get("base_url")
                    .is_some_and(|value| value.trim_end_matches('/') == fastrouter::ENDPOINT)
                    && base.trim_end_matches('/') == fastrouter::ENDPOINT,
                crate::i18n::text("msg.93ab05bbdd75ed8b")
            );
            ensure!(
                encoded.body["response_type"] == "async",
                crate::i18n::text("msg.01b3f3b29abf66a5")
            );
        } else {
            encoded.body["response_type"] = json!("sync");
        }
    }
    if matches!(provider, "ollama" | "lmstudio" | "vllm" | "qvac") && base.is_empty() {
        base = match provider {
            "ollama" => "http://127.0.0.1:11434/v1",
            "lmstudio" => "http://127.0.0.1:1234/v1",
            "vllm" => "http://127.0.0.1:8000/v1",
            _ => bail!(crate::i18n::text("msg.ab2943b4ccd5e0dc")),
        }
        .into();
    }
    base = expand_public_placeholders(&base, settings)?;
    let url = append_operation(&base, &encoded.relative_path)?;
    if provider == "cloudflare-ai-gateway" {
        headers.push(("cf-aig-max-attempts".into(), "1".into()));
    }
    if provider == "cloudflare-ai-gateway" && url.host_str() == Some("api.cloudflare.com") {
        let gateway = settings
            .get("CLOUDFLARE_GATEWAY_ID")
            .or_else(|| settings.get("gateway_id"))
            .or_else(|| settings.get("gateway"))
            .or_else(|| settings.get("gatewayId"))
            .context(crate::i18n::text("msg.091a31d65fcb6e3a"))?;
        ensure!(
            !gateway.is_empty()
                && gateway.len() <= 128
                && gateway
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            crate::i18n::text("msg.4b4d1762b6d0d0d5")
        );
        headers.push(("cf-aig-gateway-id".into(), gateway.clone()));
    }
    let auth_style = if settings.get("auth_style").is_some_and(|v| v == "none") {
        ensure!(is_loopback(&url), crate::i18n::text("msg.8c0f6f3bf2fa4173"));
        AuthStyle::None
    } else if provider == "cloudflare-ai-gateway"
        && settings
            .get("gateway_mode")
            .is_some_and(|v| v == "passthrough")
    {
        AuthStyle::CloudflareGateway
    } else if provider.starts_with("minimax")
        || matches!(
            provider,
            "vercel"
                | "cloudflare-ai-gateway"
                | "cloudflare-workers-ai"
                | "github-copilot"
                | "snowflake-cortex"
                | "databricks"
                | "neon"
                | "gitlab"
        )
    {
        AuthStyle::Bearer
    } else if matches!(route.protocol, Protocol::Messages) {
        AuthStyle::AnthropicKey
    } else if matches!(
        route.protocol,
        Protocol::GenerateContent | Protocol::Interactions | Protocol::GeminiDecisions
    ) {
        AuthStyle::GoogleKey
    } else {
        AuthStyle::Bearer
    };
    ensure!(!model.is_empty(), crate::i18n::text("msg.7ed3a3bf2a0665c6"));
    Ok(ResolvedPreset {
        url,
        auth_style,
        headers,
        upstream_disclosure: gateway,
    })
}
pub fn capabilities_from(model: &ModelDefinition, route: &Route) -> Result<CodecCapabilities> {
    let support = |field: &str| {
        let value = route.capabilities.get(field).or_else(|| {
            model
                .metadata
                .get("capabilities")
                .and_then(|v| v.get(field))
        });
        match value.and_then(|v| {
            v.as_bool()
                .or_else(|| v.get("supported").and_then(Value::as_bool))
        }) {
            Some(true) => Support::Yes,
            Some(false) => Support::No,
            None => Support::Unknown,
        }
    };
    let field = route
        .metadata
        .get("compatibility")
        .and_then(|v| v.get("max_tokens_field"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(f) = &field {
        ensure!(
            matches!(f.as_str(), "max_tokens" | "max_completion_tokens"),
            crate::i18n::text("msg.6c67a465e50ead3b")
        );
    }
    let reason = route.capabilities.get("reasoning").or_else(|| {
        model
            .metadata
            .get("capabilities")
            .and_then(|v| v.get("reasoning"))
    });
    let reason_support = |key: &str| match reason.and_then(|v| v.get(key)).and_then(Value::as_bool)
    {
        Some(true) => Support::Yes,
        Some(false) => Support::No,
        None => Support::Unknown,
    };
    let image_input_mimes: Vec<String> = route
        .capabilities
        .get("image_input_mimes")
        .or_else(|| {
            model
                .metadata
                .get("modalities")
                .and_then(|v| v.get("input"))
        })
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .filter(|mime| matches!(*mime, "image/png" | "image/jpeg" | "image/webp"))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let explicit_image_input = support("image_input");
    let image_input = if model.metadata.get("manual") == Some(&Value::Bool(true))
        || matches!(explicit_image_input, Support::No)
    {
        Support::No
    } else if !image_input_mimes.is_empty() {
        Support::Yes
    } else {
        explicit_image_input
    };
    let image_input = if model.model_type == "image" {
        match image_family(&model.provider_id, route) {
            Ok(
                crate::ai_protocols::ImageFamily::Zai
                | crate::ai_protocols::ImageFamily::DigitalOceanAsync
                | crate::ai_protocols::ImageFamily::NvidiaGenai,
            ) => Support::No,
            Ok(crate::ai_protocols::ImageFamily::NvidiaKontext) => Support::No,
            Ok(_) if model.provider_id == "fastrouter" => Support::No,
            Ok(crate::ai_protocols::ImageFamily::CloudflareGateway)
                if !crate::ai_protocols::cloudflare_owned_input_supported(&model.wire_model_id) =>
            {
                if model.wire_model_id == "krea/krea-3" || image_input_mimes.is_empty() {
                    Support::No
                } else {
                    Support::Unknown
                }
            }
            Err(_) => Support::Unknown,
            _ => image_input,
        }
    } else {
        image_input
    };
    let manual = model.metadata.get("manual") == Some(&Value::Bool(true));
    let image_controls = if model.model_type == "image"
        && !manual
        && image_family(&model.provider_id, route).is_ok()
    {
        Some(image_controls(model, route)?)
    } else {
        None
    };
    let image_max_count = image_controls.as_ref().map(|controls| controls.max_count);
    let image_size = if image_controls
        .as_ref()
        .is_some_and(|controls| !controls.sizes.is_empty())
    {
        Support::Yes
    } else {
        Support::Unknown
    };
    Ok(CodecCapabilities {
        image_size,
        image_max_count,
        image_input,
        image_input_mimes,
        json_object: {
            let specific = support("json_object");
            if matches!(specific, Support::Unknown) {
                support("structured_output")
            } else {
                specific
            }
        },
        temperature: support("temperature"),
        system_role: support("system_role"),
        max_token_field: field,
        reasoning: crate::ai_protocols::ReasoningCapabilities {
            supported: reason_support("supported"),
            efforts: reason
                .and_then(|v| v.get("effort"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            toggle: reason_support("toggle"),
            budget: reason_support("budget"),
            adaptive: reason_support("adaptive"),
        },
        streaming_required: route
            .metadata
            .get("streaming_required")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub(crate) fn apply_batat_reply_schema(
    provider: &str,
    protocol: &Protocol,
    model: &str,
    destination: &url::Url,
    body: &mut Value,
) {
    if destination.scheme() != "https" || destination.port_or_known_default() != Some(443) {
        return;
    }
    let model = model.strip_prefix("models/").unwrap_or(model);
    let host_path = (destination.host_str(), destination.path());
    let openai = provider == "openai" && matches!(
        model,
        "gpt-4o-2024-08-06" | "gpt-4o-mini" | "gpt-4o-mini-2024-07-18"
            | "gpt-4.1" | "gpt-4.1-mini" | "gpt-4.1-nano"
            | "gpt-4.1-2025-04-14" | "gpt-4.1-mini-2025-04-14" | "gpt-4.1-nano-2025-04-14"
    );
    let google = provider == "google" && matches!(model,
        "gemini-3.8-flash" | "gemini-4-carbon" | "gemini-4-hydrogen"
    ) && destination.host_str() == Some("generativelanguage.googleapis.com");
    let schema = || serde_json::json!({
        "type":"object",
        "additionalProperties":false,
        "properties":{
            "action":{"type":"string","enum":["reply","read_terminal","terminal_command","terminal_commands"]},
            "message":{"type":"string"},
            "command":{"type":["string","null"]},
            "danger_rating":{"type":["integer","null"]},
            "commands":{"type":["array","null"],"items":{
                "type":"object","additionalProperties":false,
                "properties":{"command":{"type":"string"},"danger_rating":{"type":"integer"}},
                "required":["command","danger_rating"]
            }}
        },
        "required":["action","message","command","danger_rating","commands"]
    });
    match protocol {
        Protocol::ChatCompletions if openai && host_path == (Some("api.openai.com"), "/v1/chat/completions") => {
            body["response_format"] = serde_json::json!({
                "type":"json_schema",
                "json_schema":{"name":"batat_reply","strict":true,"schema":schema()}
            });
        }
        Protocol::Responses if openai && host_path == (Some("api.openai.com"), "/v1/responses") => {
            body["text"]["format"] = serde_json::json!({
                "type":"json_schema","name":"batat_reply","strict":true,"schema":schema()
            });
        }
        Protocol::Interactions if google && destination.path() == "/v1beta/interactions" => {
            body["response_format"] = serde_json::json!({
                "type":"text","mime_type":"application/json","schema":schema()
            });
        }
        Protocol::GenerateContent if google && ["generateContent", "streamGenerateContent"]
            .into_iter().any(|operation| destination.path() == format!("/v1beta/models/{model}:{operation}")) =>
        {
            if let Some(config) = body["generationConfig"].as_object_mut() {
                config.remove("responseMimeType");
            }
            body["generationConfig"]["responseFormat"]["text"] = serde_json::json!({
                "mimeType":"APPLICATION_JSON","schema":schema()
            });
        }
        _ => {}
    }
}

pub fn append_operation(base: &str, operation: &str) -> Result<url::Url> {
    let mut url = validated_base(base)?;
    ensure!(
        !operation.starts_with('/')
            && !operation.contains(['?', '#'])
            && !operation.split('/').any(|s| matches!(s, "." | "..")),
        crate::i18n::text("msg.7e66b165f4b3dfa9")
    );
    let path = url.path().trim_end_matches('/');
    if !operation.is_empty() && !path.ends_with(&format!("/{operation}")) {
        url.set_path(&format!("{path}/{operation}"));
    }
    Ok(url)
}
pub fn validated_base(base: &str) -> Result<url::Url> {
    ensure!(
        base.len() <= 8192 && !base.contains(['\r', '\n', '\0', '\\', '$']),
        crate::i18n::text("msg.ea04a227d826cebe")
    );
    let mut url = url::Url::parse(base).context(crate::i18n::text("msg.46fa86885682a554"))?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        crate::i18n::text("msg.e4ac30a91a83d1be")
    );
    if url.host_str() == Some("localhost") {
        url.set_host(Some("127.0.0.1"))
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.1d761ac674555069")))?;
    }
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && is_loopback(&url)),
        crate::i18n::text("msg.17909abb6cdfddd2")
    );
    ensure!(
        url.host_str().is_some(),
        crate::i18n::text("msg.ea4021f8b900c0cf")
    );
    Ok(url)
}
fn is_loopback(url: &url::Url) -> bool {
    url.host_str()
        .and_then(|h| h.trim_matches(['[', ']']).parse::<std::net::IpAddr>().ok())
        .is_some_and(|ip| ip.is_loopback())
}
fn expand_public_placeholders(base: &str, settings: &BTreeMap<String, String>) -> Result<String> {
    let mut out = base.to_owned();
    let marker = ['$', '{'].iter().collect::<String>();
    while let Some(start) = out.find(&marker) {
        let end = out[start + 2..]
            .find('}')
            .map(|i| start + 2 + i)
            .context(crate::i18n::text("msg.937e085b1cc4ad97"))?;
        let name = &out[start + 2..end];
        ensure!(
            matches!(
                name,
                "CLOUDFLARE_ACCOUNT_ID"
                    | "CLOUDFLARE_GATEWAY_ID"
                    | "accountId"
                    | "gatewayId"
                    | "project"
                    | "location"
                    | "region"
                    | "resource"
                    | "deployment"
                    | "DATABRICKS_HOST"
                    | "AZURE_RESOURCE_NAME"
                    | "INFOMANIAK_PRODUCT_ID"
                    | "SNOWFLAKE_ACCOUNT"
            ),
            crate::i18n::text("msg.7adbcfdd9dcf4708")
        );
        let value = settings
            .get(name)
            .context(crate::i18n::text("msg.2927ed7dc1d73ed8"))?;
        ensure!(
            !value.is_empty()
                && value.len() <= 256
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
            crate::i18n::text("msg.5cd249777ba50714")
        );
        out.replace_range(start..=end, value);
    }
    Ok(out)
}

pub fn image_family(provider: &str, route: &Route) -> Result<crate::ai_protocols::ImageFamily> {
    use crate::ai_protocols::ImageFamily;
    if provider == "fastrouter"
        && matches!(route.protocol, Protocol::Images)
        && route.sdk.as_object().is_some_and(|sdk| sdk.is_empty())
        && matches!(
            route.base_url.trim_end_matches('/'),
            "https://go.fastrouter.ai/api/v1" | fastrouter::ENDPOINT
        )
    {
        return Ok(ImageFamily::FastRouterAsync);
    }
    if provider == "klingai"
        && matches!(route.protocol, Protocol::Images)
        && route.sdk.as_object().is_some_and(|sdk| sdk.is_empty())
        && route.base_url.trim_end_matches('/') == "https://api-singapore.klingai.com/v1"
    {
        return Ok(ImageFamily::KlingAsync);
    }
    if provider == "nvidia"
        && matches!(route.protocol, Protocol::Images)
        && route.sdk.as_object().is_some_and(|sdk| sdk.is_empty())
        && route.base_url.trim_end_matches('/')
            == crate::ai_protocols::nvidia_image_endpoint("black-forest-labs/flux_1-kontext-dev")
                .unwrap()
    {
        return Ok(ImageFamily::NvidiaKontext);
    }
    if provider == "nvidia"
        && matches!(route.protocol, Protocol::Images)
        && route.sdk.as_object().is_some_and(|sdk| sdk.is_empty())
        && [
            "black-forest-labs/flux.1-dev",
            "black-forest-labs/flux_1-schnell",
            "black-forest-labs/flux_2-klein-4b",
        ]
        .iter()
        .any(|model| {
            crate::ai_protocols::nvidia_image_endpoint(model)
                == Some(route.base_url.trim_end_matches('/'))
        })
    {
        return Ok(ImageFamily::NvidiaGenai);
    }
    if provider == "digitalocean"
        && matches!(route.protocol, Protocol::Images)
        && route.sdk.as_object().is_some_and(|sdk| sdk.is_empty())
        && route.base_url.trim_end_matches('/') == "https://inference.do-ai.run/v1"
    {
        return Ok(ImageFamily::DigitalOceanAsync);
    }
    if matches!(route.protocol, Protocol::ChatCompletions) {
        return Ok(ImageFamily::Chat);
    }
    if matches!(route.protocol, Protocol::GenerateContent) {
        return Ok(ImageFamily::Gemini);
    }
    if provider == "zenmux"
        && matches!(route.protocol, Protocol::Images)
        && url::Url::parse(&route.base_url).is_ok_and(|url| {
            url.host_str() == Some("zenmux.ai")
                && url.path().trim_end_matches('/') == "/api/vertex-ai"
        })
    {
        return Ok(ImageFamily::VertexPredict);
    }
    let sdk = route
        .sdk
        .get("opencodeai")
        .and_then(Value::as_str)
        .unwrap_or("");
    let aisdk = route.sdk.get("aisdk").and_then(Value::as_str).unwrap_or("");
    if matches!(route.protocol, Protocol::Interactions)
        && matches!(aisdk, "@ai-sdk/google" | "@ai-sdk/google-vertex")
    {
        return Ok(ImageFamily::GeminiInteractions);
    }
    if provider == "cloudflare-ai-gateway"
        && aisdk == "ai-gateway-provider"
        && matches!(route.protocol, Protocol::WorkersAiRun)
    {
        return Ok(ImageFamily::CloudflareGateway);
    }
    Ok(match sdk {
        "@opencode/ai/providers/google/images" | "@opencode/ai/providers/google-vertex/images" => {
            ImageFamily::Gemini
        }
        "@opencode/ai/providers/alibaba/images" => ImageFamily::Alibaba,
        "@opencode/ai/providers/minimax/images" => ImageFamily::MiniMax,
        "@opencode/ai/providers/zai/images" => ImageFamily::Zai,
        "@opencode/ai/providers/xai/images" => ImageFamily::Xai,
        "@opencode/ai/providers/cloudflare-workers-ai/images" => ImageFamily::WorkersAi,
        "@opencode/ai/providers/meta/images" => ImageFamily::Meta,
        "@opencode/ai/providers/openai/images"
        | "@opencode/ai/providers/openai-compatible/images"
        | "@opencode/ai/providers/azure/images"
        | "@opencode/ai/providers/digitalocean/images"
        | "@opencode/ai/providers/vercel-ai-gateway/images" => ImageFamily::OpenAi,
        "@opencode/ai/providers/openrouter/images" => ImageFamily::OpenAiReferences,
        _ => bail!(crate::i18n::text("msg.287e35e25b70266b")),
    })
}



pub fn effective_protocol(provider: &str, route: &Route, wire_model: &str) -> Protocol {
    if provider == "aihubmix" && matches!(route.protocol, Protocol::ChatCompletions) {
        if wire_model.starts_with("claude-") {
            return Protocol::Messages;
        }
        if (wire_model.starts_with("gemini") || wire_model.starts_with("imagen"))
            && !wire_model.ends_with("-nothink")
            && !wire_model.ends_with("-search")
        {
            return Protocol::GenerateContent;
        }
    }
    route.protocol.clone()
}

pub fn reasoning_from(
    provider: &str,
    protocol: &Protocol,
    cap: &CodecCapabilities,
    settings: &BTreeMap<String, String>,
) -> Result<Option<crate::ai_protocols::ReasoningOptions>> {
    use crate::ai_protocols::{ReasoningOptions as R, ThinkingMode as T};
    let effort = settings
        .get("effort")
        .or_else(|| settings.get("reasoning_effort"))
        .filter(|v| !v.is_empty())
        .cloned();
    let mode = settings.get("thinking_mode").filter(|v| !v.is_empty());
    let budget = settings
        .get("thinking_budget")
        .filter(|v| !v.is_empty())
        .map(|v| {
            v.parse::<u32>()
                .context(crate::i18n::text("msg.14aa54ff200af2d1"))
        })
        .transpose()?;
    if effort.is_none() && mode.is_none() && budget.is_none() {
        return Ok(None);
    }
    ensure!(
        matches!(cap.reasoning.supported, Support::Yes),
        crate::i18n::text("msg.fea24780dfbf7e12")
    );
    ensure!(
        !(mode.is_some() && budget.is_some()),
        crate::i18n::text("msg.7e00d03ee79fb406")
    );
    let result = if provider == "deepseek" {
        ensure!(
            mode.is_none() && budget.is_none(),
            crate::i18n::text("msg.2a4ee55d0e2a57fb")
        );
        R::DeepSeek {
            effort: effort.context(crate::i18n::text("msg.bcea034c9702980c"))?,
        }
    } else {
        match protocol {
            Protocol::ChatCompletions | Protocol::Responses => {
                ensure!(
                    mode.is_none() && budget.is_none(),
                    crate::i18n::text("msg.cb544cd0fec54f30")
                );
                R::OpenAi {
                    effort: effort.context(crate::i18n::text("msg.8389ba387df4d19f"))?,
                }
            }
            Protocol::Messages => {
                let mut value = effort;
                let thinking = if let Some(tokens) = budget {
                    Some(T::Budget(tokens))
                } else if let Some(mode) = mode {
                    Some(match mode.as_str() {
                        "disabled" => T::Disabled,
                        "adaptive" => T::Adaptive,
                        _ => bail!(crate::i18n::text("msg.d0033b6df6bd74a1")),
                    })
                } else if value.as_deref() == Some("none") {
                    value = None;
                    Some(T::Disabled)
                } else {
                    None
                };
                R::Anthropic {
                    effort: value,
                    thinking,
                }
            }
            Protocol::GenerateContent | Protocol::Interactions => {
                ensure!(mode.is_none(), crate::i18n::text("msg.f6ba06cea0b650b8"));
                R::Gemini {
                    level: effort,
                    budget_tokens: budget,
                }
            }
            Protocol::CohereChat => {
                ensure!(
                    effort.is_none() && mode.is_none(),
                    crate::i18n::text("msg.e8325ee3269a301c")
                );
                R::Cohere {
                    budget_tokens: budget.context(crate::i18n::text("msg.9a8a95cee5d60be4"))?,
                }
            }
            Protocol::Converse => {
                ensure!(
                    effort.is_none() && mode.is_none(),
                    crate::i18n::text("msg.1e4e79035b40e1f9")
                );
                R::Bedrock {
                    budget_tokens: budget.context(crate::i18n::text("msg.bd87e1a661c6d761"))?,
                }
            }
            _ => bail!(crate::i18n::text("msg.535b75114cd3d61a")),
        }
    };
    Ok(Some(result))
}
pub fn available_efforts(protocol: &Protocol, cap: &CodecCapabilities) -> Vec<String> {
    if !matches!(cap.reasoning.supported, Support::Yes) {
        return Vec::new();
    }
    cap.reasoning
        .efforts
        .iter()
        .filter(|value| match protocol {
            Protocol::ChatCompletions | Protocol::Responses => matches!(
                value.as_str(),
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            ),
            Protocol::Messages => matches!(value.as_str(), "low" | "medium" | "high" | "max"),
            Protocol::GenerateContent | Protocol::Interactions => {
                matches!(value.as_str(), "minimal" | "low" | "medium" | "high")
            }
            _ => false,
        })
        .cloned()
        .collect()
}

pub fn effective_image_protocol(
    route: &Route,
    family: crate::ai_protocols::ImageFamily,
) -> Protocol {
    if matches!(family, crate::ai_protocols::ImageFamily::Gemini) {
        let sdk = route
            .sdk
            .get("opencodeai")
            .and_then(Value::as_str)
            .unwrap_or("");
        if sdk.contains("/google/images")
            || sdk.contains("/google-vertex/images")
            || matches!(route.protocol, Protocol::GenerateContent)
        {
            return Protocol::GenerateContent;
        }
    }
    route.protocol.clone()
}

pub fn image_attachment_limit(model: &ModelDefinition, route: &Route) -> usize {
    let Ok(capabilities) = capabilities_from(model, route) else {
        return 0;
    };
    if !matches!(capabilities.image_input, Support::Yes)
        || capabilities.image_input_mimes.is_empty()
    {
        return 0;
    }
    match image_family(&model.provider_id, route) {
        Ok(crate::ai_protocols::ImageFamily::KlingAsync) => {
            kling::attachment_limit(&model.wire_model_id)
        }
        Ok(crate::ai_protocols::ImageFamily::MiniMax) => 1,
        Ok(crate::ai_protocols::ImageFamily::WorkersAi)
            if !model
                .wire_model_id
                .starts_with("@cf/black-forest-labs/flux-2-") =>
        {
            1
        }
        Ok(crate::ai_protocols::ImageFamily::CloudflareGateway)
            if matches!(
                model.wire_model_id.as_str(),
                "black-forest-labs/flux-1-kontext-pro" | "black-forest-labs/flux-1-kontext-max"
            ) =>
        {
            1
        }
        Ok(crate::ai_protocols::ImageFamily::CloudflareGateway)
            if model.wire_model_id.starts_with("google/nano-banana") =>
        {
            3
        }
        Ok(crate::ai_protocols::ImageFamily::Zai) | Err(_) => 0,
        _ => crate::ai_protocols::MAX_IMAGE_ATTACHMENTS,
    }
}

pub fn image_controls(model: &ModelDefinition, route: &Route) -> Result<ImageControls> {
    use crate::ai_protocols::ImageFamily;
    let family = image_family(&model.provider_id, route)?;
    if model.metadata.get("manual") == Some(&Value::Bool(true)) {
        return Ok(ImageControls {
            native_examples: vec![],
            requires_example: false,
            max_count: 1,
            size_required: false,
            default_size: None,
            sizes: vec![],
            size_hint: "msg.2e1d2d717f00bee3".into(),
        });
    }
    let declared_count = route.capabilities.get("image_count_max").or_else(|| {
        model
            .metadata
            .get("capabilities")
            .and_then(|v| v.get("image_count_max"))
    });
    let declared_count = declared_count
        .map(|value| {
            value
                .as_u64()
                .filter(|n| (1..=8).contains(n))
                .context(crate::i18n::text("msg.283648a082e239fa"))
        })
        .transpose()?;
    let canonical = model
        .metadata
        .get("canonical_id")
        .and_then(Value::as_str)
        .unwrap_or(&model.wire_model_id);
    let dalle3 = matches!(canonical, "dall-e-3" | "openai/dall-e-3")
        || matches!(model.wire_model_id.as_str(), "dall-e-3" | "openai/dall-e-3");
    let dalle2 = matches!(canonical, "dall-e-2" | "openai/dall-e-2");
    let mut controls = ImageControls {
        native_examples: vec![],
        requires_example: false,
        max_count: 1,
        size_required: false,
        default_size: None,
        sizes: vec![],
        size_hint: "msg.68815d0514da49e0".into(),
    };
    let hard_count = if dalle3
        || matches!(
            family,
            ImageFamily::Gemini
                | ImageFamily::GeminiInteractions
                | ImageFamily::VertexPredict
                | ImageFamily::DigitalOceanAsync
                | ImageFamily::NvidiaGenai
                | ImageFamily::NvidiaKontext
                | ImageFamily::KlingAsync
                | ImageFamily::FastRouterAsync
                | ImageFamily::WorkersAi
                | ImageFamily::CloudflareGateway
                | ImageFamily::Chat
                | ImageFamily::Zai
                | ImageFamily::Meta
        ) {
        1
    } else {
        8
    };
    let mut sizes: Vec<&str> = match family {
        ImageFamily::OpenAi | ImageFamily::OpenAiReferences => {
            if matches!(model.provider_id.as_str(), "openai" | "azure") {
                controls.max_count = 8;
            }
            if dalle3 {
                controls.max_count = 1;
                vec!["1024x1024", "1024x1792", "1792x1024"]
            } else if dalle2 {
                vec!["256x256", "512x512", "1024x1024"]
            } else {
                vec!["1024x1024", "1024x1536", "1536x1024"]
            }
        }
        ImageFamily::Gemini => {
            controls.max_count = 1;
            controls.size_hint = "msg.83d11f188f5d7ae4".into();
            vec![
                "1:1", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16", "16:9", "21:9",
            ]
        }
        ImageFamily::NvidiaKontext => {
            controls.max_count = 1;
            controls.requires_example = true;
            controls.native_examples = (0..=2)
                .map(|id| {
                    (
                        crate::ai_protocols::NativeImageExample::NvidiaKontext(id),
                        format!("Предустановленный пример NVIDIA {} (не ваш файл)", id + 1),
                    )
                })
                .collect();
            controls.size_hint = "msg.1b3449b2fcacb022".into();
            vec![]
        }
        ImageFamily::VertexPredict
        | ImageFamily::DigitalOceanAsync
        | ImageFamily::KlingAsync
        | ImageFamily::FastRouterAsync => {
            controls.max_count = 1;
            controls.size_hint = "msg.9e9cf6832da634c2".into();
            vec![]
        }
        ImageFamily::NvidiaGenai => {
            controls.max_count = 1;
            controls.default_size = Some("1024x1024".into());
            controls.size_hint = "msg.23369e95a9e2cbc4".into();
            vec!["1024x1024"]
        }
        ImageFamily::GeminiInteractions => {
            controls.max_count = 1;
            controls.size_hint = "msg.8155da68eeda8f03".into();
            vec![]
        }
        ImageFamily::Chat => {
            controls.max_count = 1;
            controls.size_hint = "msg.8155da68eeda8f03".into();
            vec![]
        }
        ImageFamily::WorkersAi => {
            controls.max_count = 1;
            controls.size_hint = "msg.db6a6ce912f45ef7".into();
            vec!["512x512", "768x1024", "1024x768", "1024x1024", "2048x2048"]
        }
        ImageFamily::CloudflareGateway => {
            controls.max_count = 1;
            match model.wire_model_id.as_str() {
                "krea/krea-3" => {
                    controls.size_required = true;
                    controls.size_hint = "msg.ad65f5a5a63d0106".into();
                    vec!["1K", "2K"]
                }
                "alibaba/qwen-image-3.0-pro" => {
                    controls.default_size = Some("1024x1024".into());
                    vec!["512x512", "1024x1024", "1536x1024", "1024x1536"]
                }
                "openai/gpt-image-1.5" => {
                    vec!["256x256", "512x512", "1024x1024", "1792x1024", "1024x1792"]
                }
                "openai/gpt-image-2"
                | "openai/gpt-image-2.5-flare"
                | "openai/gpt-image-2.5-sunburst" => vec!["1024x1024", "1024x1536", "1536x1024"],
                "google/nano-banana"
                | "google/nano-banana-pro"
                | "google/nano-banana-2"
                | "google/nano-banana-2-lite"
                | "google/nano-banana-2.1" => {
                    controls.size_hint = "msg.ea682bc1d777ebf8".into();
                    vec!["1K", "2K", "4K", "1:1", "16:9", "9:16", "4:3", "3:4"]
                }
                "bytedance/seedream-4.5" => vec!["2K", "4K"],
                "bytedance/seedream-5-lite" => vec!["2K", "3K"],
                "bytedance/seedream-5-pro" => vec!["2K", "3K", "4K"],
                "black-forest-labs/flux-2-max" | "black-forest-labs/flux-2-flex" => {
                    vec!["1024x1024", "1536x1024", "1024x1536", "2048x2048"]
                }
                "black-forest-labs/flux-1-kontext-pro" | "black-forest-labs/flux-1-kontext-max" => {
                    controls.size_hint = "msg.83d11f188f5d7ae4".into();
                    vec!["1:1", "16:9", "9:16", "4:3", "3:4"]
                }
                "black-forest-labs/flux-3-image-klein" => {
                    vec!["768sq", "1k", "1.5k", "2k", "4k", "1:1", "16:9", "9:16"]
                }
                "xai/grok-imagine-image"
                | "xai/grok-imagine-image-quality"
                | "xai/grok-imagine-image-2.0" => {
                    vec!["1K", "2K", "1:1", "16:9", "9:16", "4:3", "3:4"]
                }
                _ => {
                    controls.size_hint = "msg.9e9cf6832da634c2".into();
                    vec![]
                }
            }
        }
        ImageFamily::Alibaba => {
            controls.size_hint = "msg.d6d07e8cc1b20cde".into();
            vec![
                "512x512",
                "1024x1024",
                "1536x1024",
                "1024x1536",
                "2048x2048",
            ]
        }
        ImageFamily::MiniMax => {
            controls.size_hint = "msg.83d11f188f5d7ae4".into();
            let mut presets = vec!["1:1", "16:9", "4:3", "3:2", "2:3", "3:4", "9:16"];
            if model.wire_model_id == "image-01" {
                presets.push("21:9");
                presets.extend(["512x512", "1024x1024"]);
            }
            presets
        }
        ImageFamily::Meta => {
            controls.max_count = 1;
            controls.size_hint = "msg.936c770c1c322f2f".into();
            vec!["1024x1024", "1536x1024", "1024x1536"]
        }
        ImageFamily::Xai => {
            if model.provider_id == "xai" {
                controls.max_count = 8;
            }
            controls.size_hint = "msg.83d11f188f5d7ae4".into();
            vec!["1:1", "16:9", "9:16", "4:3", "3:4", "3:2", "2:3"]
        }
        ImageFamily::Zai => {
            controls.max_count = 1;
            if model.wire_model_id.starts_with("glm-image") {
                controls.size_hint = "msg.c12aed29dbd73878".into();
                vec!["1024x1024", "1536x1024", "1024x1536", "2048x2048"]
            } else {
                controls.size_hint = "msg.46c559c64723b532".into();
                vec!["512x512", "1024x1024", "1536x1024", "1024x1536"]
            }
        }
    };
    controls.max_count = declared_count
        .map(|n| n as u8)
        .unwrap_or(controls.max_count)
        .min(hard_count);
    sizes.dedup();
    controls.sizes = sizes.into_iter().map(str::to_owned).collect();
    Ok(controls)
}
