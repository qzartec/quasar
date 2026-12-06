use crate::ai_integrations::discovery::DiscoveredModel;
use crate::ai_transport::{canonical_destination, HttpRequest};
use anyhow::{ensure, Context, Result};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{json, Value};
use url::Url;
use zeroize::Zeroizing;

fn instance(base: &str) -> Result<Url> {
    let url =
        canonical_destination(&Url::parse(base).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.3b51cf23a7ff3cfb"))
        })?)?;
    ensure!(
        url.scheme() == "https" && url.query().is_none() && matches!(url.path(), "" | "/"),
        crate::ai_runtime::RuntimePhrase("msg.346e320a822ccc2a")
    );
    Ok(url)
}
fn scope_id(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 20
            && value.bytes().all(|b| b.is_ascii_digit())
            && value != "0",
        crate::ai_runtime::RuntimePhrase("msg.7fe95aec18301725")
    );
    Ok(())
}
fn request(base: &str, path: &str, body: Value) -> Result<HttpRequest> {
    let mut url = instance(base)?;
    url.set_path(path);
    let mut headers = HeaderMap::new();
    headers.insert("content-type", HeaderValue::from_static("application/json"));
    Ok(HttpRequest {
        method: reqwest::Method::POST,
        url,
        headers,
        body: serde_json::to_vec(&body)?,
        max_response_bytes: 2 * 1024 * 1024,
    })
}
pub fn gateway_base(value: &str) -> Result<Url> {
    let url =
        canonical_destination(&Url::parse(value).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.df4a93c37455f853"))
        })?)?;
    ensure!(
        url.scheme() == "https"
            && url.query().is_none()
            && !url.path().contains("/api/v4")
            && !url.path().contains("/proxy/"),
        crate::ai_runtime::RuntimePhrase("msg.fcd5e07e079a560b")
    );
    Ok(url)
}
pub fn inference_route(gateway: &str, protocol: &crate::ai_registry::Protocol) -> Result<Url> {
    use crate::ai_registry::Protocol;
    let mut url = gateway_base(gateway)?;
    let base = url.path().trim_end_matches('/');
    let suffix = match protocol {
        Protocol::Messages => "ai/v1/proxy/anthropic/messages",
        Protocol::ChatCompletions => "ai/v1/proxy/openai/v1/chat/completions",
        Protocol::Responses => "ai/v1/proxy/openai/v1/responses",
        _ => anyhow::bail!(crate::ai_runtime::RuntimePhrase("msg.040442a25c016ebd")),
    };
    url.set_path(&format!("{base}/{suffix}"));
    canonical_destination(&url)
}
pub fn direct_access_request(instance_url: &str) -> Result<HttpRequest> {
    request(
        instance_url,
        "/api/v4/ai/third_party_agents/direct_access",
        json!({}),
    )
}
pub fn discovery_request(
    instance_url: &str,
    root: &str,
    namespace: Option<&str>,
    project: Option<&str>,
) -> Result<HttpRequest> {
    scope_id(root)?;
    for id in [namespace, project].into_iter().flatten() {
        scope_id(id)?;
    }
    request(
        instance_url,
        "/api/graphql",
        json!({"query":"query QzartecDuoModels($root: GroupID!, $namespace: GroupID, $project: ProjectID) { aiChatAvailableModels(rootNamespaceId: $root, namespaceId: $namespace, projectId: $project) { defaultModel { name ref } pinnedModel { name ref } selectableModels { name ref } } }","variables":{"root":format!("gid://gitlab/Group/{root}"),"namespace":namespace.map(|v|format!("gid://gitlab/Group/{v}")),"project":project.map(|v|format!("gid://gitlab/Project/{v}"))}}),
    )
}
fn valid_text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn allowed_header(name: &str) -> bool {
    matches!(
        name,
        "x-gitlab-authentication-type"
            | "x-gitlab-unit-primitive"
            | "x-gitlab-instance-id"
            | "x-gitlab-instance-uuid"
            | "x-gitlab-global-user-id"
            | "x-gitlab-user-id"
            | "x-gitlab-version"
            | "x-gitlab-host-name"
            | "x-gitlab-realm"
            | "x-gitlab-namespace-id"
            | "x-gitlab-root-namespace-id"
            | "x-gitlab-organization-id"
            | "x-gitlab-project-id"
            | "x-gitlab-feature-enablement-type"
    )
}
pub fn direct_access_payload(
    bytes: &[u8],
    gateway: &str,
    root: &str,
    now: u64,
) -> Result<Zeroizing<String>> {
    scope_id(root)?;
    let gateway = gateway_base(gateway)?;
    ensure!(
        bytes.len() <= 256 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.656b9955b809149c")
    );
    let mut value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.d352fbe2fd2f2655")))?;
    let result = (|| -> Result<Zeroizing<String>> {
        let token = value["token"].as_str().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.39c62d99f27c175f"))
        })?;
        ensure!(
            valid_text(token, 128 * 1024) && !token.chars().any(char::is_whitespace),
            crate::ai_runtime::RuntimePhrase("msg.fa1ba77e1b1235e1")
        );
        let expiry = value["expires_at"].as_u64().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.26dbfa1b4fec74f0"))
        })?;
        ensure!(
            expiry > now.saturating_add(30) && expiry <= now.saturating_add(86400),
            crate::ai_runtime::RuntimePhrase("msg.efb5c49da8c5058a")
        );
        let raw = value["headers"].as_object().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.8b5fb0eafee00513"))
        })?;
        ensure!(
            raw.len() <= 32,
            crate::ai_runtime::RuntimePhrase("msg.1c5ee4509337d7fd")
        );
        let mut headers = serde_json::Map::new();
        let mut total = 0usize;
        for (name, value) in raw {
            let name = name.to_ascii_lowercase();
            let text = value.as_str().ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.24a63b55b3eeef4a"))
            })?;
            ensure!(
                text.len() <= 8192 && !text.chars().any(char::is_control),
                crate::ai_runtime::RuntimePhrase("msg.a06e2cb7b7d8277c")
            );
            total += name.len() + text.len();
            ensure!(
                total <= 64 * 1024,
                crate::ai_runtime::RuntimePhrase("msg.f104c4d08c989bb0")
            );
            if name == "x-gitlab-enabled-instance-verbose-ai-logs" {
                ensure!(
                    text == "false",
                    crate::ai_runtime::RuntimePhrase("msg.6db338c262897c79")
                );
                continue;
            }
            if allowed_header(&name) {
                headers.insert(name, Value::String(text.into()));
            }
        }
        ensure!(
            headers
                .get("x-gitlab-authentication-type")
                .and_then(Value::as_str)
                == Some("oidc"),
            crate::ai_runtime::RuntimePhrase("msg.7f46500470fb55f7")
        );
        ensure!(
            headers
                .get("x-gitlab-unit-primitive")
                .and_then(Value::as_str)
                == Some("ai_gateway_model_provider_proxy"),
            crate::ai_runtime::RuntimePhrase("msg.82dcd11f75466121")
        );
        ensure!(
            headers
                .get("x-gitlab-root-namespace-id")
                .and_then(Value::as_str)
                == Some(root),
            crate::ai_runtime::RuntimePhrase("msg.3b70636002ab7abd")
        );
        let mut payload = json!({"access_token":token,"token_type":"Bearer","expires_at":expiry,"gateway":gateway.as_str(),"root_namespace_id":root,"gitlab_headers":headers});
        let result = serde_json::to_string(&payload)
            .map(Zeroizing::new)
            .map_err(Into::into);
        wipe(&mut payload);
        result
    })();
    wipe(&mut value);
    result
}
pub fn apply_gateway_headers(
    payload: &str,
    destination: &Url,
    expected_gateway: &str,
    root: &str,
    headers: &mut HeaderMap,
) -> Result<()> {
    scope_id(root)?;
    let mut value: Value = serde_json::from_str(payload)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.623bb6a44a420dc8")))?;
    let result = (|| -> Result<()> {
        let base = canonical_destination(&Url::parse(expected_gateway)?)?;
        let saved = value["gateway"].as_str().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.7aae57115f7f539b"))
        })?;
        ensure!(
            saved == base.as_str() && value["root_namespace_id"].as_str() == Some(root),
            crate::ai_runtime::RuntimePhrase("msg.57f46a756957a887")
        );
        let prefix = base.path().trim_end_matches('/');
        ensure!(
            destination.origin() == base.origin()
                && (destination.path() == prefix
                    || destination
                        .path()
                        .strip_prefix(prefix)
                        .is_some_and(|tail| tail.starts_with('/'))),
            crate::ai_runtime::RuntimePhrase("msg.ed5d92ec86825cf6")
        );
        let map = value["gitlab_headers"].as_object().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.6bb79fcc51d00874"))
        })?;
        ensure!(
            map.len() <= 32,
            crate::ai_runtime::RuntimePhrase("msg.af7e8331ba44b20a")
        );
        for (name, value) in map {
            ensure!(
                allowed_header(name),
                crate::ai_runtime::RuntimePhrase("msg.efbc7a2a69e2c625")
            );
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.a06e2cb7b7d8277c"))
            })?;
            let mut value = HeaderValue::from_str(value.as_str().ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.a06e2cb7b7d8277c"))
            })?)
            .map_err(|_| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.a06e2cb7b7d8277c"))
            })?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        Ok(())
    })();
    wipe(&mut value);
    result
}
pub fn decode_models(bytes: &[u8]) -> Result<Vec<DiscoveredModel>> {
    ensure!(
        bytes.len() <= 2 * 1024 * 1024,
        crate::ai_runtime::RuntimePhrase("msg.6494ea50111e1328")
    );
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.bc9bd9f8c28ff618")))?;
    ensure!(
        value
            .get("errors")
            .is_none_or(|e| e.as_array().is_some_and(Vec::is_empty)),
        crate::ai_runtime::RuntimePhrase("msg.e3932450c3620d4d")
    );
    let models = value
        .pointer("/data/aiChatAvailableModels")
        .filter(|v| v.is_object())
        .ok_or_else(|| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.78174f3ebdc7949a")))?;
    let mut out = Vec::new();
    for item in models
        .get("selectableModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .chain(
            [models.get("defaultModel"), models.get("pinnedModel")]
                .into_iter()
                .flatten()
                .filter(|v| !v.is_null()),
        )
    {
        ensure!(
            out.len() < 20000,
            crate::ai_runtime::RuntimePhrase("msg.53a3a422a351ecd2")
        );
        let id = item["ref"]
            .as_str()
            .filter(|v| valid_text(v, 2048))
            .ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.b677c64b9065c1cb"))
            })?;
        let name = item["name"]
            .as_str()
            .filter(|v| valid_text(v, 4096))
            .ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.2ef0cfd180e3d7e9"))
            })?;
        if !out.iter().any(|v: &DiscoveredModel| v.id == id) {
            out.push(DiscoveredModel {
                id: id.into(),
                name: name.into(),
                model_type: "model".into(),
                context: None,
                output: None,
                metadata: json!({"source":"gitlab-duo-account","live_inference_tested":false}),
            });
        }
    }
    Ok(out)
}
fn wipe(v: &mut Value) {
    match v {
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

