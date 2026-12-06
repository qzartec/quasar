use super::digitalocean::ImageJobState;
use crate::ai_protocols::{
    DecodedResponse, EncodedRequest, GeneratedImage, ImageRequest, PendingImageJob,
};
use anyhow::{ensure, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
pub fn operation(model: &str) -> Result<&'static str> {
    Ok(match model {
        "kling-image-o1" | "kling-v3-omni" => "images/omni-image",
        "kling-v2-1" | "kling-v3" => "images/generations",
        _ => anyhow::bail!(crate::i18n::text("msg.ef16bbf546264f1c")),
    })
}
pub fn attachment_limit(model: &str) -> usize {
    match model {
        "kling-image-o1" | "kling-v3-omni" => 4,
        "kling-v2-1" | "kling-v3" => 1,
        _ => 0,
    }
}
pub fn submission(model: &str, image: &ImageRequest) -> Result<EncodedRequest> {
    let path = operation(model)?;
    ensure!(
        image.count == 1 && image.size.is_none() && image.native_example.is_none(),
        crate::i18n::text("msg.4025041c5facd99c")
    );
    ensure!(
        !image.prompt.trim().is_empty() && image.prompt.chars().count() <= 2500,
        crate::i18n::text("msg.ed200feba2e575ab")
    );
    ensure!(
        image.attachments.len() <= attachment_limit(model),
        crate::i18n::text("msg.8f49ea002a1fa87e")
    );
    let mut refs = vec![];
    for attachment in &image.attachments {
        ensure!(
            matches!(attachment.mime(), "image/png" | "image/jpeg")
                && attachment.width() >= 300
                && attachment.height() >= 300,
            crate::i18n::text("msg.ee470c29207f8496")
        );
        let w = u64::from(attachment.width());
        let h = u64::from(attachment.height());
        ensure!(
            w * 2 <= h * 5 && h * 2 <= w * 5,
            crate::i18n::text("msg.984a46b65e25c5ae")
        );
        refs.push(base64::engine::general_purpose::STANDARD.encode(attachment.bytes()));
    }
    let mut body = json!({"model_name":model,"prompt":image.prompt,"n":1});
    if path == "images/omni-image" {
        if !refs.is_empty() {
            body["image_list"] = json!(refs
                .iter()
                .map(|image| json!({"image":image}))
                .collect::<Vec<_>>());
        }
        body["result_type"] = json!("single");
    } else if let Some(image) = refs.first() {
        body["image"] = json!(image);
    }
    Ok(EncodedRequest {
        relative_path: path.into(),
        body,
        headers: vec![],
        streaming: false,
        media_body: None,
    })
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn envelope(bytes: &[u8]) -> Result<Value> {
    ensure!(
        bytes.len() <= 128 * 1024,
        crate::i18n::text("msg.6b556ceff6342b4f")
    );
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.aff3449b97d1662b")))?;
    crate::ai_protocols::reject_actions(&value)?;
    ensure!(
        value["code"].as_i64() == Some(0) && value.get("error").is_none_or(Value::is_null),
        crate::i18n::text("msg.8fa0920afc80f9ad")
    );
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
            crate::i18n::text("msg.c32208d4c7a0ed44")
        );
    }
    ensure!(
        value["data"].is_object(),
        crate::i18n::text("msg.abda96d607f03609")
    );
    Ok(value)
}
fn receipt(model: &str, value: &Value) -> Result<PendingImageJob> {
    operation(model)?;
    let id = value
        .pointer("/data/task_id")
        .and_then(Value::as_str)
        .context(crate::i18n::text("msg.dd2096ff2e53e492"))?;
    ensure!(valid_id(id), crate::i18n::text("msg.5547c1f230390bf4"));
    ensure!(
        value.pointer("/data/model_name").is_none_or(|v| v == model),
        crate::i18n::text("msg.11769b0626e79864")
    );
    Ok(PendingImageJob {
        provider_id: "klingai".into(),
        request_id: id.into(),
        model_id: model.into(),
    })
}
fn state(value: &Value) -> Result<ImageJobState> {
    Ok(
        match value.pointer("/data/task_status").and_then(Value::as_str) {
            Some("submitted") => ImageJobState::Queued,
            Some("processing") => ImageJobState::InProgress,
            Some("succeed") => ImageJobState::Completed,
            _ => anyhow::bail!(crate::i18n::text("msg.25c5150d50e754bc")),
        },
    )
}
fn images(value: &Value) -> Result<Vec<GeneratedImage>> {
    ensure!(
        value
            .pointer("/data/task_result/result_type")
            .is_none_or(|value| value == "single"),
        crate::i18n::text("msg.5edc051360766e87")
    );
    ensure!(
        value
            .pointer("/data/task_result/series_images")
            .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty)),
        crate::i18n::text("msg.cd4360c2d105abd5")
    );
    let images = value
        .pointer("/data/task_result/images")
        .and_then(Value::as_array)
        .context(crate::i18n::text("msg.6e0d72d93ba274b5"))?;
    ensure!(images.len() == 1, crate::i18n::text("msg.9ee15199c69963cb"));
    let raw = images[0]["url"]
        .as_str()
        .context(crate::i18n::text("msg.eb8b40a1fb26b585"))?;
    ensure!(
        raw.len() <= 8192 && !raw.chars().any(char::is_control),
        crate::i18n::text("msg.048e44f78641dc8f")
    );
    let url = url::Url::parse(raw)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.048e44f78641dc8f")))?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        crate::i18n::text("msg.573fa39ad9ae8813")
    );
    Ok(vec![GeneratedImage::Remote { url }])
}
pub fn decode_submission(expected_model: &str, bytes: &[u8]) -> Result<DecodedResponse> {
    let value = envelope(bytes)?;
    let job = receipt(expected_model, &value)?;
    if state(&value)? == ImageJobState::Completed {
        Ok(DecodedResponse::Images(images(&value)?))
    } else {
        ensure!(
            value
                .pointer("/data/task_result")
                .is_none_or(Value::is_null),
            crate::i18n::text("msg.07ab0f84558e3c3b")
        );
        Ok(DecodedResponse::ImageJob(job))
    }
}
pub fn poll_urls(base: &str, job: &PendingImageJob) -> Result<Vec<url::Url>> {
    ensure!(
        job.provider_id == "klingai" && valid_id(&job.request_id),
        crate::i18n::text("msg.4d2f27628f791e95")
    );
    let base = super::validated_base(base)?;
    ensure!(
        base.as_str().trim_end_matches('/') == "https://api-singapore.klingai.com/v1",
        crate::i18n::text("msg.6d26cb03aebb9a09")
    );
    Ok(vec![super::append_operation(
        base.as_str(),
        &format!("{}/{}", operation(&job.model_id)?, job.request_id),
    )?])
}
pub fn decode_status(job: &PendingImageJob, bytes: &[u8]) -> Result<ImageJobState> {
    let value = envelope(bytes)?;
    ensure!(
        receipt(&job.model_id, &value)? == *job,
        crate::i18n::text("msg.26fb4aad9e6bccc1")
    );
    state(&value)
}
pub fn decode_result(job: &PendingImageJob, bytes: &[u8]) -> Result<Vec<GeneratedImage>> {
    let value = envelope(bytes)?;
    ensure!(
        receipt(&job.model_id, &value)? == *job && state(&value)? == ImageJobState::Completed,
        crate::i18n::text("msg.fbb688b5558df126")
    );
    images(&value)
}


