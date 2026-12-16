use crate::{ai_registry::Protocol, ai_transport::canonical_destination};
use anyhow::{bail, ensure, Result};
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AwsSigningScope {
    pub region: String,
    pub service: String,
}

pub struct CloudRoute {
    pub url: Url,
    pub protocol: Protocol,
    pub signing: Option<AwsSigningScope>,
    pub extra_body: Value,
    pub headers: HeaderMap,
    body_policy: BodyPolicy,
}
enum BodyPolicy {
    Standard,
    Deployment,
    VertexMessages,
    VertexMistral,
    Watsonx,
    WatsonxDeployment,
}

impl CloudRoute {
    pub fn select_image_operation(&mut self, provider_id: &str, relative_path: &str) -> Result<()> {
        ensure!(
            provider_id == "azure" && self.protocol == Protocol::Images,
            crate::ai_runtime::RuntimePhrase("msg.9a1262505b1f6c11")
        );
        let operation = match relative_path.trim_start_matches('/') {
            "images/generations" => "generations",
            "images/edits" => "edits",
            _ => bail!(crate::ai_runtime::RuntimePhrase("msg.4dfc6cc3a38e67dd")),
        };
        let prefix = self
            .url
            .path()
            .strip_suffix("/images/generations")
            .ok_or_else(|| {
                anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.a212cd0a4c329c71"))
            })?;
        let path = format!("{prefix}/images/{operation}");
        self.url.set_path(&path);
        self.url = canonical_destination(&self.url)?;
        Ok(())
    }
    pub fn apply_body(&self, body: &mut Value) -> Result<()> {
        let object = body.as_object_mut().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.55a483eaf28f92bd"))
        })?;
        ensure!(
            !object.contains_key("tools") && !object.contains_key("tool_choice"),
            crate::ai_runtime::RuntimePhrase("msg.63fe174fa8496496")
        );
        match self.body_policy {
            BodyPolicy::Deployment => {
                object.remove("model");
            }
            BodyPolicy::VertexMessages => {
                object.remove("model");
                object.insert("anthropic_version".into(), json!("vertex-2023-10-16"));
            }
            BodyPolicy::VertexMistral => {
                object.remove("prompt_cache_key");
            }
            BodyPolicy::Watsonx => {
                let model = object.remove("model").ok_or_else(|| {
                    anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.3735abf9bb0abe30"))
                })?;
                object.insert("model_id".into(), model);
            }
            BodyPolicy::WatsonxDeployment => {
                object.remove("model");
            }
            BodyPolicy::Standard => {}
        }
        for (key, value) in self.extra_body.as_object().ok_or_else(|| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.9b51d5a93c23d5a5"))
        })? {
            ensure!(
                !matches!(
                    key.as_str(),
                    "model" | "messages" | "tools" | "tool_choice" | "input" | "system" | "prompt"
                ),
                crate::ai_runtime::RuntimePhrase("msg.d4750ed58c5c6f45")
            );
            ensure!(
                !object.contains_key(key),
                crate::ai_runtime::RuntimePhrase("msg.0f32921638a7f7a3")
            );
            object.insert(key.clone(), value.clone());
        }
        Ok(())
    }
}

fn setting<'a>(settings: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str> {
    let value = settings
        .get(key)
        .map(String::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.74f895ef2ac00c72")))?;
    ensure!(
        value.len() <= 2048 && !value.chars().any(char::is_control),
        crate::ai_runtime::RuntimePhrase("msg.c13c08dd3e9a2892")
    );
    Ok(value)
}
fn label(value: &str) -> Result<&str> {
    ensure!(
        !value.is_empty()
            && value.len() <= 256
            && value
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
        crate::ai_runtime::RuntimePhrase("msg.d3d8097146182ea7")
    );
    Ok(value)
}
fn https(base: &str) -> Result<Url> {
    let url =
        canonical_destination(&Url::parse(base).map_err(|_| {
            anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.4fdd980c10829bf2"))
        })?)?;
    ensure!(
        url.scheme() == "https" && url.query().is_none(),
        crate::ai_runtime::RuntimePhrase("msg.674ccfdcf519bb8c")
    );
    Ok(url)
}
fn append(mut url: Url, segments: &[&str]) -> Result<Url> {
    let mut path = url
        .path_segments_mut()
        .map_err(|_| anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.597b210324b9c11d")))?;
    path.pop_if_empty();
    for segment in segments {
        ensure!(
            !segment.is_empty() && !matches!(*segment, "." | ".."),
            crate::ai_runtime::RuntimePhrase("msg.d97a19aed797cea5")
        );
        path.push(segment);
    }
    drop(path);
    canonical_destination(&url)
}
fn operation(protocol: &Protocol) -> Result<&'static [&'static str]> {
    Ok(match protocol {
        Protocol::ChatCompletions => &["chat", "completions"],
        Protocol::Responses => &["responses"],
        Protocol::Messages => &["messages"],
        Protocol::Interactions => &["interactions"],
        Protocol::Images => &["images", "generations"],
        _ => bail!(crate::ai_runtime::RuntimePhrase("msg.6b7303e6d20510fa")),
    })
}
fn operation_once(url: Url, protocol: &Protocol) -> Result<Url> {
    let tail = operation(protocol)?;
    if url
        .path()
        .trim_end_matches('/')
        .ends_with(&format!("/{}", tail.join("/")))
    {
        Ok(url)
    } else {
        append(url, tail)
    }
}

pub fn inference_route(
    provider_id: &str,
    protocol: &Protocol,
    settings: &BTreeMap<String, String>,
    base: &str,
    model_id: &str,
) -> Result<CloudRoute> {
    inference_route_with_streaming(provider_id, protocol, settings, base, model_id, false)
}

pub fn inference_route_with_streaming(
    provider_id: &str,
    protocol: &Protocol,
    settings: &BTreeMap<String, String>,
    base: &str,
    model_id: &str,
    streaming: bool,
) -> Result<CloudRoute> {
    ensure!(
        !model_id.is_empty() && model_id.len() <= 2048 && !model_id.chars().any(char::is_control),
        crate::ai_runtime::RuntimePhrase("msg.3f41d1156c8fb12b")
    );
    let mut url = https(base)?;
    let mut signing = None;
    let mut body_policy = BodyPolicy::Standard;
    let mut extra_body = json!({});
    let mut headers = HeaderMap::new();
    match provider_id {
        "amazon-bedrock" => {
            ensure!(
                !matches!(
                    protocol,
                    Protocol::Images | Protocol::Decisions | Protocol::GeminiDecisions
                ),
                crate::ai_runtime::RuntimePhrase("msg.312d69c7d28dbe12")
            );
            let region = label(setting(settings, "region")?)?;
            let mantle = url
                .host_str()
                .is_some_and(|h| h.starts_with("bedrock-mantle."));
            let service = if mantle {
                "bedrock-mantle"
            } else if url
                .host_str()
                .is_some_and(|h| h.starts_with("bedrock-runtime."))
            {
                "bedrock"
            } else {
                match setting(settings, "service_endpoint")? {
                    "bedrock" => "bedrock",
                    "bedrock-mantle" => "bedrock-mantle",
                    _ => bail!(crate::ai_runtime::RuntimePhrase("msg.7627a041dcd28db9")),
                }
            };
            signing = Some(AwsSigningScope {
                region: region.into(),
                service: service.into(),
            });
            url = if *protocol == Protocol::Converse {
                ensure!(
                    service == "bedrock",
                    crate::ai_runtime::RuntimePhrase("msg.451c1089f5229d8d")
                );
                append(
                    url,
                    &[
                        "model",
                        model_id,
                        if streaming {
                            "converse-stream"
                        } else {
                            "converse"
                        },
                    ],
                )?
            } else {
                operation_once(url, protocol)?
            };
        }
        "azure" => {
            if let Some(version) = settings.get("api_version") {
                let deployment = setting(settings, "deployment")?;
                ensure!(
                    !url.path().contains("/v1")
                        && matches!(protocol, Protocol::ChatCompletions | Protocol::Responses),
                    crate::ai_runtime::RuntimePhrase("msg.72c01e7dc2b8e290")
                );
                if url.path().trim_end_matches('/') == "/openai" {
                    url.set_path("");
                }
                url = append(url, &["openai", "deployments", deployment])?;
                url = operation_once(url, protocol)?;
                url.query_pairs_mut()
                    .append_pair("api-version", label(version)?);
                url = canonical_destination(&url)?;
                body_policy = BodyPolicy::Deployment;
            } else {
                url = operation_once(url, protocol)?;
            }
        }
        "google-vertex" => {
            setting(settings, "project")?;
            let location = label(setting(settings, "location")?)?;
            if location == "global" {
                ensure!(
                    !url.host_str()
                        .is_some_and(|h| h.starts_with("global-aiplatform.")),
                    crate::ai_runtime::RuntimePhrase("msg.bd337cba93b191ce")
                );
            }
            let project = label(setting(settings, "project")?)?;
            let project_marker = format!("/projects/{project}/");
            ensure!(
                url.path().contains(&project_marker)
                    && (url.path().contains(&format!("/locations/{location}/"))
                        || url.path().ends_with(&format!("/locations/{location}"))),
                crate::ai_runtime::RuntimePhrase("msg.3c9adea6cb1a4b68")
            );
            url = match protocol {
                Protocol::GenerateContent | Protocol::GeminiDecisions => {
                    if url
                        .path()
                        .trim_end_matches('/')
                        .ends_with("/publishers/google")
                    {
                        url = append(url, &["models"])?;
                    }
                    let is_stream = streaming && *protocol == Protocol::GenerateContent;
                    let mut built = append(
                        url,
                        &[&format!(
                            "{model_id}:{}",
                            if is_stream {
                                "streamGenerateContent"
                            } else {
                                "generateContent"
                            }
                        )],
                    )?;
                    if is_stream {
                        built.query_pairs_mut().append_pair("alt", "sse");
                        built = canonical_destination(&built)?;
                    }
                    built
                }
                Protocol::Messages => {
                    ensure!(
                        url.path().contains("/publishers/anthropic/models"),
                        crate::ai_runtime::RuntimePhrase("msg.b0c362f960e67382")
                    );
                    body_policy = BodyPolicy::VertexMessages;
                    headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
                    append(
                        url,
                        &[&format!(
                            "{model_id}:{}",
                            if streaming {
                                "streamRawPredict"
                            } else {
                                "rawPredict"
                            }
                        )],
                    )?
                }
                Protocol::ChatCompletions
                    if url.path().contains("/publishers/mistralai/models") =>
                {
                    body_policy = BodyPolicy::VertexMistral;
                    append(
                        url,
                        &[&format!(
                            "{model_id}:{}",
                            if streaming {
                                "streamRawPredict"
                            } else {
                                "rawPredict"
                            }
                        )],
                    )?
                }
                Protocol::Images => bail!(crate::ai_runtime::RuntimePhrase("msg.21fda00b2174c4c3")),
                _ => operation_once(url, protocol)?,
            };
        }
        "neon"
            if matches!(
                protocol,
                Protocol::GenerateContent | Protocol::GeminiDecisions
            ) =>
        {
            let is_stream = streaming && *protocol == Protocol::GenerateContent;
            let mut built = append(
                url,
                &[
                    "models",
                    &format!(
                        "{model_id}:{}",
                        if is_stream {
                            "streamGenerateContent"
                        } else {
                            "generateContent"
                        }
                    ),
                ],
            )?;
            if is_stream {
                built.query_pairs_mut().append_pair("alt", "sse");
                built = canonical_destination(&built)?;
            }
            url = built;
        }
        "databricks" | "neon" => {
            url = operation_once(url, protocol)?;
        }
        "sap-ai-core" => {
            let resource_group = setting(settings, "resource_group")?;
            ensure!(
                resource_group.len() <= 256,
                crate::ai_runtime::RuntimePhrase("msg.d82e52613d34204e")
            );
            headers.insert(
                "ai-resource-group",
                HeaderValue::from_str(resource_group).map_err(|_| {
                    anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.057e48c4f4543640"))
                })?,
            );
            ensure!(
                url.path().contains("/deployments/"),
                crate::ai_runtime::RuntimePhrase("msg.4451fd6f4f6112fa")
            );
            url = operation_once(url, protocol)?;
        }
        "watsonx" => {
            ensure!(
                *protocol == Protocol::ChatCompletions,
                crate::ai_runtime::RuntimePhrase("msg.3129f0b52ea5e6ab")
            );
            let version = label(setting(settings, "version")?)?;
            let project = settings.get("project").filter(|v| !v.is_empty());
            let deployment = settings.get("deployment").filter(|v| !v.is_empty());
            ensure!(
                project.is_some() ^ deployment.is_some(),
                crate::ai_runtime::RuntimePhrase("msg.d5719833a7597ad5")
            );
            if let Some(project) = project {
                extra_body = json!({"project_id":project});
                url = append(url, &["ml", "v1", "text", "chat"])?;
            } else {
                url = append(
                    url,
                    &[
                        "ml",
                        "v1",
                        "deployments",
                        deployment.unwrap(),
                        "text",
                        "chat",
                    ],
                )?;
            }
            url.query_pairs_mut().append_pair("version", version);
            url = canonical_destination(&url)?;
            body_policy = if project.is_some() {
                BodyPolicy::Watsonx
            } else {
                BodyPolicy::WatsonxDeployment
            };
        }
        _ => bail!(crate::ai_runtime::RuntimePhrase("msg.a22c9fbd01463d24")),
    }
    Ok(CloudRoute {
        url,
        protocol: protocol.clone(),
        signing,
        extra_body,
        headers,
        body_policy,
    })
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy)]
pub enum VertexMediaOperation {
    GenerateContent,
    Predict,
}
#[cfg_attr(not(test), allow(dead_code))]
pub fn vertex_media_route(
    base: &str,
    model_id: &str,
    operation: VertexMediaOperation,
) -> Result<Url> {
    ensure!(
        !model_id.is_empty() && model_id.len() <= 2048 && !model_id.chars().any(char::is_control),
        crate::ai_runtime::RuntimePhrase("msg.7530f6d2c01614e2")
    );
    let mut url = https(base)?;
    ensure!(
        url.path().contains("/publishers/google"),
        crate::ai_runtime::RuntimePhrase("msg.e31b1aa4fd1224bd")
    );
    if url
        .path()
        .trim_end_matches('/')
        .ends_with("/publishers/google")
    {
        url = append(url, &["models"])?;
    }
    ensure!(
        url.path().trim_end_matches('/').ends_with("/models"),
        crate::ai_runtime::RuntimePhrase("msg.7d0602179a8b812a")
    );
    let operation = match operation {
        VertexMediaOperation::GenerateContent => "generateContent",
        VertexMediaOperation::Predict => "predict",
    };
    append(url, &[&format!("{model_id}:{operation}")])
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn vertex_base(project: &str, location: &str, publisher: &str, version: &str) -> Result<Url> {
    label(project)?;
    label(location)?;
    label(publisher)?;
    ensure!(
        matches!(version, "v1" | "v1beta1"),
        crate::ai_runtime::RuntimePhrase("msg.8d9d1e6172fb6fb7")
    );
    let host = match location {
        "global" => "aiplatform.googleapis.com".to_owned(),
        "eu" | "us" => format!("aiplatform.{location}.rep.googleapis.com"),
        _ => format!("{location}-aiplatform.googleapis.com"),
    };
    append(
        https(&format!("https://{host}"))?,
        &[
            version,
            "projects",
            project,
            "locations",
            location,
            "publishers",
            publisher,
            "models",
        ],
    )
}

pub enum CloudDiscovery {
    BedrockModels {
        region: String,
    },
    BedrockInferenceProfiles {
        region: String,
    },
    MantleModels {
        base: String,
    },
    AzureDeployments {
        subscription: String,
        resource_group: String,
        resource: String,
    },
    VertexModels {
        project: String,
        location: String,
        publisher: String,
    },
    DatabricksEndpoints {
        host: String,
    },
    SapDeployments {
        service_url: String,
        resource_group: String,
    },
}
pub fn discovery_request(kind: &CloudDiscovery) -> Result<crate::ai_transport::HttpRequest> {
    use crate::ai_transport::HttpRequest;
    let mut headers = HeaderMap::new();
    let url = match kind {
        CloudDiscovery::BedrockModels { region } => append(
            https(&format!("https://bedrock.{}.amazonaws.com", label(region)?))?,
            &["foundation-models"],
        )?,
        CloudDiscovery::BedrockInferenceProfiles { region } => append(
            https(&format!("https://bedrock.{}.amazonaws.com", label(region)?))?,
            &["inference-profiles"],
        )?,
        CloudDiscovery::MantleModels { base } => append(https(base)?, &["models"])?,
        CloudDiscovery::AzureDeployments {
            subscription,
            resource_group,
            resource,
        } => {
            let mut url = append(
                https("https://management.azure.com")?,
                &[
                    "subscriptions",
                    label(subscription)?,
                    "resourceGroups",
                    resource_group,
                    "providers",
                    "Microsoft.CognitiveServices",
                    "accounts",
                    label(resource)?,
                    "deployments",
                ],
            )?;
            url.query_pairs_mut()
                .append_pair("api-version", "2024-10-01");
            canonical_destination(&url)?
        }
        CloudDiscovery::VertexModels {
            project,
            location,
            publisher,
        } => {
            label(project)?;
            label(location)?;
            label(publisher)?;
            append(
                https("https://aiplatform.googleapis.com")?,
                &["v1beta1", "publishers", publisher, "models"],
            )?
        }
        CloudDiscovery::DatabricksEndpoints { host } => append(
            normalize_databricks_host(host)?,
            &["api", "2.0", "serving-endpoints"],
        )?,
        CloudDiscovery::SapDeployments {
            service_url,
            resource_group,
        } => {
            headers.insert(
                "ai-resource-group",
                HeaderValue::from_str(resource_group).map_err(|_| {
                    anyhow::anyhow!(crate::ai_runtime::RuntimePhrase("msg.057e48c4f4543640"))
                })?,
            );
            let base = https(service_url)?;
            if base.path().trim_end_matches('/').ends_with("/v2") {
                append(base, &["lm", "deployments"])?
            } else {
                append(base, &["v2", "lm", "deployments"])?
            }
        }
    };
    Ok(HttpRequest {
        method: reqwest::Method::GET,
        url,
        headers,
        body: Vec::new(),
        max_response_bytes: 4 * 1024 * 1024,
    })
}
pub fn normalize_databricks_host(host: &str) -> Result<Url> {
    let url = https(&if host.contains("://") {
        host.to_owned()
    } else {
        format!("https://{host}")
    })?;
    ensure!(
        url.path().trim_matches('/').is_empty(),
        crate::ai_runtime::RuntimePhrase("msg.557cfb7a6defa15f")
    );
    Ok(url)
}


