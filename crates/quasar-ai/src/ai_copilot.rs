use crate::ai_integrations::discovery::DiscoveredModel;
use crate::ai_registry::Protocol;
use crate::ai_transport::{self, Consent, HttpRequest, Operation, RequestLease};
use anyhow::{ensure, Result};
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{json, Value};
use url::Url;
use zeroize::Zeroizing;

pub fn parse_account(bytes: &[u8]) -> Result<crate::ai_auth::AuthAccount> {
    ensure!(
        bytes.len() <= 64 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.182e37bc43e84264")
    );
    let mut value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.218bf2511bb53d87")))?;
    let result = (|| -> Result<crate::ai_auth::AuthAccount> {
        let id = value["id"].as_u64().filter(|id| *id > 0).ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.f16f5392c8e9360d"))
        })?;
        let login = value["login"].as_str().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.ff77596bdbcc29f9"))
        })?;
        ensure!(
            !login.is_empty()
                && login.len() <= 256
                && login
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
            crate::ai_runtime::RuntimePhrase("msg.64bee5d138edc4a7")
        );
        Ok(crate::ai_auth::AuthAccount {
            subject: format!("github:{id}"),
            workspace: None,
            label: Some(login.into()),
        })
    })();
    wipe(&mut value);
    result
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoBinding {
    pub target_id: u64,
    pub session_epoch: u64,
    pub ssh_fingerprint: String,
    pub connection_id: String,
    pub account_scope: String,
    pub credential_generation: u64,
    pub access_generation: u64,
    pub revision: u64,
    pub proxy_binding: String,
    pub prompt_digest: String,
}
impl AutoBinding {
    pub fn from_consent(c: &Consent, prompt_digest: String) -> Self {
        Self {
            target_id: c.target_id,
            session_epoch: c.session_epoch,
            ssh_fingerprint: c.ssh_fingerprint.clone(),
            connection_id: c.connection_id.clone(),
            account_scope: c.account_scope.clone(),
            credential_generation: c.credential_generation,
            access_generation: c.access_generation,
            revision: c.revision,
            proxy_binding: c.proxy_binding.clone(),
            prompt_digest,
        }
    }
    fn check(&self, lease: &RequestLease) -> Result<()> {
        lease.check()?;
        ensure!(
            self.prompt_digest.len() == 64
                && self.prompt_digest.bytes().all(|b| b.is_ascii_hexdigit()),
            crate::ai_runtime::RuntimePhrase("msg.9120e863d22a9d0b")
        );
        ensure!(
            lease.consent().operation == Operation::Inference
                && *self == Self::from_consent(lease.consent(), self.prompt_digest.clone()),
            crate::ai_runtime::RuntimePhrase("msg.df5b1fcf02b7051d")
        );
        Ok(())
    }
}
#[derive(Clone)]
pub struct AutoRoute {
    pub model_id: String,
    pub protocol: Protocol,
    pub url: Url,
    pub expires_at: u64,
    binding: AutoBinding,
    selected_model: DiscoveredModel,
    original_url: Url,
    original_expiry: u64,
    session_token: Zeroizing<String>,
}
fn route_url(base: &str, protocol: &Protocol) -> Result<Url> {
    let mut url =
        ai_transport::canonical_destination(&Url::parse(base).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.f46571f7bce04c03"))
        })?)?;
    ensure!(
        url.scheme() == "https" && url.query().is_none(),
        crate::ai_runtime::RuntimePhrase("msg.47823e11755e5f94")
    );
    let tail = match protocol {
        Protocol::ChatCompletions => "chat/completions",
        Protocol::Responses => "responses",
        Protocol::Messages => "v1/messages",
        _ => anyhow::bail!(crate::ai_runtime::RuntimePhrase("msg.20c4542fa9c59332")),
    };
    let root = url.path().trim_end_matches('/');
    url.set_path(&format!("{root}/{tail}"));
    ai_transport::canonical_destination(&url)
}
pub fn routing_request(base: &str, filtered_prompt: &str, has_image: bool) -> Result<HttpRequest> {
    ensure!(
        filtered_prompt.len() <= 256 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.49fdfceee3796c50")
    );
    let mut url =
        ai_transport::canonical_destination(&Url::parse(base).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.f46571f7bce04c03"))
        })?)?;
    ensure!(
        url.scheme() == "https" && url.query().is_none(),
        crate::ai_runtime::RuntimePhrase("msg.fef20c84265bdbc2")
    );
    let path = format!("{}/auto", url.path().trim_end_matches('/'));
    url.set_path(&path);
    let body =
        json!({"prompt":crate::ai_security::redact_text(filtered_prompt),"has_image":has_image});
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    headers.insert(
        "x-github-api-version",
        HeaderValue::from_static("2026-08-01"),
    );
    Ok(HttpRequest {
        method: reqwest::Method::POST,
        url,
        headers,
        body: serde_json::to_vec(&body)?,
        max_response_bytes: 64 * 1024,
    })
}
fn model_protocol(model: &DiscoveredModel) -> Result<Protocol> {
    ensure!(
        model.metadata.get("available").and_then(Value::as_bool) != Some(false),
        crate::ai_runtime::RuntimePhrase("msg.e34248b61a531c5c")
    );
    ensure!(
        model
            .metadata
            .get("model_picker_enabled")
            .and_then(Value::as_bool)
            != Some(false),
        crate::ai_runtime::RuntimePhrase("msg.e01aff36e30b62bc")
    );
    ensure!(
        model
            .metadata
            .pointer("/policy/state")
            .and_then(Value::as_str)
            .is_none_or(|v| matches!(v, "enabled" | "unconfigured")),
        crate::ai_runtime::RuntimePhrase("msg.26f824848469c698")
    );
    let endpoints = model.metadata["supported_endpoints"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.862fcacd8d566b29")))?;
    ensure!(
        endpoints.len() <= 8,
        crate::ai_runtime::RuntimePhrase("msg.5c239d41fc490458")
    );
    for (wire, protocol) in [
        ("/responses", Protocol::Responses),
        ("/v1/messages", Protocol::Messages),
        ("/chat/completions", Protocol::ChatCompletions),
    ] {
        if endpoints.iter().any(|v| v.as_str() == Some(wire)) {
            return Ok(protocol);
        }
    }
    anyhow::bail!(crate::ai_runtime::RuntimePhrase("msg.1700d7c95a9d0318"))
}
pub fn parse_route(
    bytes: &[u8],
    base: &str,
    models: &[DiscoveredModel],
    binding: AutoBinding,
    now: u64,
) -> Result<AutoRoute> {
    ensure!(
        bytes.len() <= 64 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.c4ba947620c3cdc9")
    );
    let mut value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.610bc51969e8f5d8")))?;
    let result = (|| -> Result<AutoRoute> {
        let id = value
            .pointer("/selected_model/id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.cc9ea11698d7e4f8"))
            })?;
        ensure!(
            !id.is_empty() && id.len() <= 2048 && !id.chars().any(char::is_control),
            crate::ai_runtime::RuntimePhrase("msg.9d846994d0d350f2")
        );
        let model = models.iter().find(|m| m.id == id).ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.fb657f2bc29c99d2"))
        })?;
        let protocol = model_protocol(model)?;
        let expiry = value["expires_at"].as_u64().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.a82810328f41dc0e"))
        })?;
        ensure!(
            expiry > now.saturating_add(30) && expiry <= now.saturating_add(86400),
            crate::ai_runtime::RuntimePhrase("msg.c47ded17bb03612c")
        );
        let token = value["session_token"].as_str().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.ef6f867fee89053a"))
        })?;
        ensure!(
            !token.is_empty()
                && token.len() <= 32 * 1024
                && !token.chars().any(|c| c.is_control() || c.is_whitespace()),
            crate::ai_runtime::RuntimePhrase("msg.bf7fb63cfd04cae7")
        );
        Ok(AutoRoute {
            model_id: id.into(),
            url: route_url(base, &protocol)?,
            protocol: protocol.clone(),
            expires_at: expiry,
            binding,
            selected_model: model.clone(),
            original_url: route_url(base, &protocol)?,
            original_expiry: expiry,
            session_token: Zeroizing::new(token.into()),
        })
    })();
    wipe(&mut value);
    result
}
impl AutoRoute {
    fn integrity(&self) -> Result<()> {
        ensure!(
            self.model_id == self.selected_model.id
                && self.protocol == model_protocol(&self.selected_model)?
                && self.url == self.original_url
                && self.expires_at == self.original_expiry,
            crate::ai_runtime::RuntimePhrase("msg.f190568b35a07184")
        );
        Ok(())
    }
    pub fn validate_models(&self, models: &[DiscoveredModel]) -> Result<()> {
        self.integrity()?;
        let current = models
            .iter()
            .find(|model| model.id == self.model_id)
            .ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.32fb9989bfc78ff4"))
            })?;
        ensure!(
            model_protocol(current)? == self.protocol
                && current.context == self.selected_model.context
                && current.output == self.selected_model.output
                && current.metadata == self.selected_model.metadata,
            crate::ai_runtime::RuntimePhrase("msg.b9af06605577e45b")
        );
        Ok(())
    }
    pub fn model_snapshot(&self) -> &DiscoveredModel {
        &self.selected_model
    }
    pub fn binding(&self) -> &AutoBinding {
        &self.binding
    }
    pub fn known_secrets(&self) -> Vec<Zeroizing<String>> {
        vec![self.session_token.clone()]
    }
    pub fn apply(
        &self,
        lease: &RequestLease,
        destination: &Url,
        model: &str,
        now: u64,
        headers: &mut HeaderMap,
    ) -> Result<()> {
        self.integrity()?;
        self.binding.check(lease)?;
        ensure!(
            now.saturating_add(30) < self.expires_at
                && model == self.model_id
                && destination == &self.url,
            crate::ai_runtime::RuntimePhrase("msg.6820dbf742580758")
        );
        ensure!(
            lease
                .consent()
                .destinations
                .iter()
                .any(|url| url == self.url.as_str()),
            crate::ai_runtime::RuntimePhrase("msg.0a69df40744121d9")
        );
        let mut token = HeaderValue::from_str(&self.session_token).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.bf7fb63cfd04cae7"))
        })?;
        token.set_sensitive(true);
        headers.insert("copilot-session-token", token);
        Ok(())
    }
}
pub async fn resolve(
    mut request: HttpRequest,
    access: &str,
    base: &str,
    models: &[DiscoveredModel],
    binding: AutoBinding,
    lease: &RequestLease,
    now: u64,
) -> Result<AutoRoute> {
    binding.check(lease)?;
    let expected = routing_request(base, "", false)?.url.clone();
    ensure!(
        request.url == expected && request.method == reqwest::Method::POST,
        crate::ai_runtime::RuntimePhrase("msg.f22e53b90a27eebc")
    );
    crate::ai_cloud_auth::bearer(&mut request.headers, access)?;
    let response = ai_transport::execute(request, lease).await?;
    lease.record_usage(crate::ai_protocols::usage_from_json(&response.body));
    binding.check(lease)?;
    parse_route(&response.body, base, models, binding, now)
}
fn wipe(value: &mut Value) {
    match value {
        Value::String(s) => {
            use zeroize::Zeroize;
            s.zeroize()
        }
        Value::Array(a) => {
            for v in a {
                wipe(v)
            }
        }
        Value::Object(o) => {
            for v in o.values_mut() {
                wipe(v)
            }
        }
        _ => {}
    }
}
#[derive(Default)]
pub struct AutoCache {
    routes: std::collections::BTreeMap<String, AutoRoute>,
}
impl AutoCache {
    pub fn clear(&mut self) {
        self.routes.clear();
    }
    pub fn insert(&mut self, key: String, route: AutoRoute) {
        if self.routes.len() >= 64 {
            self.routes.clear();
        }
        self.routes.insert(key, route);
    }
    pub fn get(&self, key: &str, binding: &AutoBinding, now: u64) -> Option<&AutoRoute> {
        self.routes
            .get(key)
            .filter(|route| &route.binding == binding && route.expires_at > now.saturating_add(30))
    }
}
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn qa_route(binding: AutoBinding) -> AutoRoute {
    let model = DiscoveredModel {
        id: "qa-copilot-model".into(),
        name: "Синтетическая Copilot модель".into(),
        model_type: "chat".into(),
        context: Some(128000),
        output: Some(8192),
        metadata: json!({"model_picker_enabled":true,"policy":{"state":"enabled"},"supported_endpoints":["/chat/completions"],"capabilities":{"supports":{"structured_outputs":true,"streaming":true}}}),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    parse_route(&serde_json::to_vec(&json!({"selected_model":{"id":model.id},"session_token":"qa-synthetic-session-token","expires_at":now+3600})).unwrap(),"https://api.githubcopilot.com",&[model],binding,now).unwrap()
}


