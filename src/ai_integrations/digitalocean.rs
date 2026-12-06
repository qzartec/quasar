use crate::ai_protocols::{DecodedResponse, EncodedRequest, GeneratedImage};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingImageJob {
    pub provider_id: String,
    pub request_id: String,
    pub model_id: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageJobState {
    Queued,
    InProgress,
    Completed,
}
fn supported(model: &str) -> bool {
    matches!(model, "fal-ai/fast-sdxl" | "fal-ai/flux/schnell")
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
pub fn submission(model: &str, prompt: &str) -> Result<EncodedRequest> {
    ensure!(supported(model), crate::i18n::text("msg.5615591a5162fc27"));
    ensure!(
        !prompt.trim().is_empty() && prompt.len() <= 32 * 1024 && !prompt.contains('\0'),
        crate::i18n::text("msg.8d93234b091f3e3a")
    );
    Ok(EncodedRequest {
        relative_path: "async-invoke".into(),
        body: json!({"model_id":model,"input":{"prompt":prompt,"num_images":1,"enable_safety_checker":true}}),
        headers: vec![],
        streaming: false,
        media_body: None,
    })
}
fn envelope(bytes: &[u8]) -> Result<Value> {
    ensure!(
        bytes.len() <= 128 * 1024,
        crate::i18n::text("msg.f389c102431ed31f")
    );
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.013fdbc50740dab5")))?;
    crate::ai_protocols::reject_actions(&value)?;
    ensure!(value.is_object(), crate::i18n::text("msg.3f836f99b19715e9"));
    for key in [
        "data",
        "candidates",
        "outputs",
        "choices",
        "result",
        "predictions",
        "tools",
        "tool_calls",
        "function_call",
    ] {
        ensure!(
            value.get(key).is_none_or(Value::is_null),
            crate::i18n::text("msg.9c893fdc804d4eac")
        );
    }
    ensure!(
        value.get("error").is_none_or(Value::is_null),
        crate::i18n::text("msg.e779bce49d504d9b")
    );
    Ok(value)
}
fn state(value: &Value) -> Result<ImageJobState> {
    Ok(match value["status"].as_str() {
        Some("QUEUED") => ImageJobState::Queued,
        Some("IN_PROGRESS") => ImageJobState::InProgress,
        Some("COMPLETED") => ImageJobState::Completed,
        _ => anyhow::bail!(crate::i18n::text("msg.a14ef38a029d4e1d")),
    })
}
fn receipt(value: &Value) -> Result<PendingImageJob> {
    let id = value["request_id"]
        .as_str()
        .context(crate::i18n::text("msg.2142726912cfc963"))?;
    let model = value["model_id"]
        .as_str()
        .context(crate::i18n::text("msg.8b8e4bac674391e4"))?;
    ensure!(
        valid_id(id) && supported(model),
        crate::i18n::text("msg.cb9063257155b91d")
    );
    Ok(PendingImageJob {
        provider_id: "digitalocean".into(),
        request_id: id.into(),
        model_id: model.into(),
    })
}
fn images(value: &Value) -> Result<Vec<GeneratedImage>> {
    let images = value
        .pointer("/output/images")
        .and_then(Value::as_array)
        .context(crate::i18n::text("msg.ad399a24f51e387f"))?;
    ensure!(images.len() == 1, crate::i18n::text("msg.dae039e8d7298a72"));
    let image = &images[0];
    let mime = image["content_type"]
        .as_str()
        .context(crate::i18n::text("msg.52e9fbdfd2ada057"))?;
    ensure!(
        matches!(mime, "image/png" | "image/jpeg" | "image/webp"),
        crate::i18n::text("msg.f64d21f5c7c71c8b")
    );
    for key in ["width", "height"] {
        ensure!(
            image[key].as_u64().is_some_and(|n| n > 0 && n <= 16384),
            crate::i18n::text("msg.6420f48674bf102e")
        );
    }
    let raw = image["url"]
        .as_str()
        .context(crate::i18n::text("msg.16b4701c415c433a"))?;
    ensure!(
        raw.len() <= 8192 && !raw.chars().any(char::is_control),
        crate::i18n::text("msg.f995ba9ebc51f4a5")
    );
    let url = url::Url::parse(raw)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.f995ba9ebc51f4a5")))?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        crate::i18n::text("msg.60e675f373ad8b54")
    );
    Ok(vec![GeneratedImage::Remote { url }])
}
pub fn decode_submission(expected_model: &str, bytes: &[u8]) -> Result<DecodedResponse> {
    let value = envelope(bytes)?;
    let job = receipt(&value)?;
    ensure!(
        job.model_id == expected_model,
        crate::i18n::text("msg.c1a64a179a834558")
    );
    if state(&value)? == ImageJobState::Completed {
        Ok(DecodedResponse::Images(images(&value)?))
    } else {
        ensure!(
            value.get("output").is_none_or(Value::is_null),
            crate::i18n::text("msg.c0059cefab8a4d16")
        );
        Ok(DecodedResponse::ImageJob(job))
    }
}
pub(crate) fn decode_unbound_submission(bytes: &[u8]) -> Result<DecodedResponse> {
    let value = envelope(bytes)?;
    let model = receipt(&value)?.model_id;
    decode_submission(&model, bytes)
}
pub fn poll_urls(base: &str, job: &PendingImageJob) -> Result<[url::Url; 2]> {
    ensure!(
        job.provider_id == "digitalocean" && supported(&job.model_id) && valid_id(&job.request_id),
        crate::i18n::text("msg.65f3a396a7566689")
    );
    let base = super::validated_base(base)?;
    ensure!(
        base.scheme() == "https"
            && base.host_str() == Some("inference.do-ai.run")
            && base.port_or_known_default() == Some(443)
            && base.path().trim_end_matches('/') == "/v1",
        crate::i18n::text("msg.da90f0bfe40c7933")
    );
    let result =
        super::append_operation(base.as_str(), &format!("async-invoke/{}", job.request_id))?;
    let status = super::append_operation(
        base.as_str(),
        &format!("async-invoke/{}/status", job.request_id),
    )?;
    Ok([status, result])
}
pub fn decode_status(job: &PendingImageJob, bytes: &[u8]) -> Result<ImageJobState> {
    let value = envelope(bytes)?;
    ensure!(
        receipt(&value)? == *job,
        crate::i18n::text("msg.308d3051f995ec30")
    );
    state(&value)
}
pub fn decode_result(job: &PendingImageJob, bytes: &[u8]) -> Result<Vec<GeneratedImage>> {
    let value = envelope(bytes)?;
    ensure!(
        receipt(&value)? == *job && state(&value)? == ImageJobState::Completed,
        crate::i18n::text("msg.42f7a91f01017071")
    );
    images(&value)
}


