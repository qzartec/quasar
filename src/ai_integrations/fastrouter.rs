use super::digitalocean::ImageJobState;
use crate::ai_protocols::{
    DecodedResponse, EncodedRequest, GeneratedImage, ImageRequest, PendingImageJob,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
pub const ENDPOINT: &str = "https://api.fastrouter.ai/api/v1";
fn supported(model: &str) -> bool {
    matches!(
        model,
        "leonardo-ai/lucid-origin" | "leonardo-ai/lucid-realism"
    )
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
pub fn submission(model: &str, image: &ImageRequest) -> Result<EncodedRequest> {
    ensure!(supported(model), crate::i18n::text("msg.ce6b08f08d495b68"));
    ensure!(
        image.count == 1
            && image.size.is_none()
            && image.attachments.is_empty()
            && image.native_example.is_none(),
        crate::i18n::text("msg.177875ca0079dfc4")
    );
    ensure!(
        !image.prompt.trim().is_empty()
            && image.prompt.len() <= 64 * 1024
            && !image.prompt.contains('\0'),
        crate::i18n::text("msg.8d93234b091f3e3a")
    );
    Ok(EncodedRequest {
        relative_path: "images/generations".into(),
        body: json!({"model":model,"prompt":image.prompt,"n":1,"response_type":"async","response_format":"url"}),
        headers: vec![],
        streaming: false,
        media_body: None,
    })
}
fn envelope(bytes: &[u8]) -> Result<Value> {
    ensure!(
        bytes.len() <= 128 * 1024,
        crate::i18n::text("msg.4db40a8b0284d76f")
    );
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.153eab760619246b")))?;
    ensure!(
        value.is_object() && value.get("error").is_none_or(Value::is_null),
        crate::i18n::text("msg.2979c7b8b3627554")
    );
    crate::ai_protocols::reject_actions(&value)?;
    for key in [
        "candidates",
        "outputs",
        "output",
        "choices",
        "result",
        "predictions",
        "artifacts",
    ] {
        ensure!(
            value.get(key).is_none_or(Value::is_null),
            crate::i18n::text("msg.ddfec65bb7601600")
        );
    }
    Ok(value)
}
pub fn decode_submission(model: &str, bytes: &[u8]) -> Result<DecodedResponse> {
    ensure!(supported(model), crate::i18n::text("msg.ce6b08f08d495b68"));
    let value = envelope(bytes)?;
    let id = value["taskId"]
        .as_str()
        .context(crate::i18n::text("msg.5af5dbfa3d1d5d91"))?;
    ensure!(
        valid_id(id) && value.get("data").is_none_or(Value::is_null),
        crate::i18n::text("msg.83b87188c556d0d6")
    );
    ensure!(
        value.get("model").is_none_or(|v| v == model),
        crate::i18n::text("msg.f4102ced4ede5d57")
    );
    Ok(DecodedResponse::ImageJob(PendingImageJob {
        provider_id: "fastrouter".into(),
        request_id: id.into(),
        model_id: model.into(),
    }))
}
pub fn poll_urls(base: &str, job: &PendingImageJob) -> Result<Vec<url::Url>> {
    ensure!(
        job.provider_id == "fastrouter" && supported(&job.model_id) && valid_id(&job.request_id),
        crate::i18n::text("msg.6533fdb989bfc27e")
    );
    let base = super::validated_base(base)?;
    ensure!(
        base.as_str().trim_end_matches('/') == ENDPOINT,
        crate::i18n::text("msg.08f80fc08a9b7b90")
    );
    Ok(vec![super::append_operation(
        base.as_str(),
        &format!("images/{}", job.request_id),
    )?])
}
fn bound<'a>(job: &PendingImageJob, value: &'a Value) -> Result<&'a str> {
    ensure!(
        job.provider_id == "fastrouter" && supported(&job.model_id) && valid_id(&job.request_id),
        crate::i18n::text("msg.6533fdb989bfc27e")
    );
    ensure!(
        value.get("taskId").is_none_or(|v| v == &job.request_id)
            && value.get("model").is_none_or(|v| v == &job.model_id),
        crate::i18n::text("msg.94afaceef43d4afe")
    );
    let status = value
        .pointer("/fastrouter_assets/status")
        .and_then(Value::as_str)
        .context(crate::i18n::text("msg.dc397ef8dea6e49e"))?;
    ensure!(
        !status.is_empty() && status.len() <= 64 && !status.chars().any(char::is_control),
        crate::i18n::text("msg.a91ec44129eb38a0")
    );
    Ok(status)
}
pub fn decode_status(job: &PendingImageJob, bytes: &[u8]) -> Result<ImageJobState> {
    let value = envelope(bytes)?;
    Ok(if bound(job, &value)? == "ready" {
        ImageJobState::Completed
    } else {
        ImageJobState::InProgress
    })
}
pub fn decode_result(job: &PendingImageJob, bytes: &[u8]) -> Result<Vec<GeneratedImage>> {
    let value = envelope(bytes)?;
    ensure!(
        bound(job, &value)? == "ready",
        crate::i18n::text("msg.5c3e522e2f72416b")
    );
    let images = value["data"]
        .as_array()
        .context(crate::i18n::text("msg.daedc2116f99ecaf"))?;
    ensure!(images.len() == 1, crate::i18n::text("msg.192b35203296c435"));
    ensure!(
        images[0].get("b64_json").is_none_or(Value::is_null),
        crate::i18n::text("msg.6d11e452e4f038ec")
    );
    let raw = images[0]["url"]
        .as_str()
        .context(crate::i18n::text("msg.2d2c9ad8ca0d2fba"))?;
    ensure!(
        raw.len() <= 8192 && !raw.chars().any(char::is_control),
        crate::i18n::text("msg.afef5e6f9c874ddd")
    );
    let url = url::Url::parse(raw)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.afef5e6f9c874ddd")))?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        crate::i18n::text("msg.153255ac3c3ea0f7")
    );
    Ok(vec![GeneratedImage::Remote { url }])
}


