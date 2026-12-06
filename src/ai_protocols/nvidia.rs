use super::*;
use base64::Engine;
pub fn endpoint(model: &str) -> Option<&'static str> {
    Some(match model {
        "black-forest-labs/flux_1-kontext-dev" => {
            "https://ai.api.nvidia.com/v1/genai/black-forest-labs/flux.1-kontext-dev"
        }
        "black-forest-labs/flux.1-dev" => {
            "https://ai.api.nvidia.com/v1/genai/black-forest-labs/flux.1-dev"
        }
        "black-forest-labs/flux_1-schnell" => {
            "https://ai.api.nvidia.com/v1/genai/black-forest-labs/flux.1-schnell"
        }
        "black-forest-labs/flux_2-klein-4b" => {
            "https://ai.api.nvidia.com/v1/genai/black-forest-labs/flux.2-klein-4b"
        }
        _ => return None,
    })
}
pub(super) fn encode(model: &str, image: &ImageRequest) -> Result<Value> {
    ensure!(
        endpoint(model).is_some(),
        crate::i18n::text("msg.64003c5f99a6ba6c")
    );
    ensure!(
        image.count == 1
            && image.attachments.is_empty()
            && image.size.as_deref().is_none_or(|s| s == "1024x1024"),
        crate::i18n::text("msg.707c3d3f9442ba91")
    );
    ensure!(
        image.prompt.chars().count() <= 10000,
        crate::i18n::text("msg.fe1804c2da124cbf")
    );
    if model == "black-forest-labs/flux_1-kontext-dev" {
        ensure!(
            matches!(image.family, ImageFamily::NvidiaKontext) && image.size.is_none(),
            crate::i18n::text("msg.663efdad49a1440f")
        );
        let Some(NativeImageExample::NvidiaKontext(id)) = image.native_example else {
            bail!(crate::i18n::text("msg.af6f56f478dd97f0"))
        };
        ensure!(id <= 2, crate::i18n::text("msg.ca1a319995a004bc"));
        return Ok(
            json!({"prompt":image.prompt,"image":format!("data:image/png;example_id,{id}"),"samples":1}),
        );
    }
    ensure!(
        matches!(image.family, ImageFamily::NvidiaGenai) && image.native_example.is_none(),
        crate::i18n::text("msg.5b30efc804e8d05e")
    );
    let mode = if model == "black-forest-labs/flux_2-klein-4b" {
        "Image Generation"
    } else {
        "base"
    };
    Ok(json!({"prompt":image.prompt,"samples":1,"width":1024,"height":1024,"mode":mode}))
}
pub(super) fn decode(bytes: &[u8]) -> Result<DecodedResponse> {
    ensure!(
        bytes.len() <= MAX_IMAGE_ENVELOPE_BYTES,
        crate::i18n::text("msg.9909381e7bc69d7d")
    );
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.c5d74a39aaf95cc2")))?;
    super::reject_actions(&value)?;
    ensure!(
        value.get("error").is_none_or(Value::is_null),
        crate::i18n::text("msg.71f02dfb2bb9e001")
    );
    for key in [
        "data",
        "candidates",
        "outputs",
        "output",
        "choices",
        "result",
        "predictions",
        "tools",
        "tool_calls",
        "function_call",
    ] {
        ensure!(
            value.get(key).is_none_or(Value::is_null),
            crate::i18n::text("msg.ce2ca57910c7d322")
        );
    }
    let artifacts = value["artifacts"]
        .as_array()
        .context(crate::i18n::text("msg.2a566e9e3df7e5ca"))?;
    ensure!(
        artifacts.len() == 1,
        crate::i18n::text("msg.df3f86e5042d4d6c")
    );
    let artifact = &artifacts[0];
    ensure!(
        artifact["finishReason"] == "SUCCESS",
        crate::i18n::text("msg.a4d252e1b89c1762")
    );
    ensure!(
        artifact.get("url").is_none_or(Value::is_null),
        crate::i18n::text("msg.56029423772177e4")
    );
    let encoded = artifact["base64"]
        .as_str()
        .context(crate::i18n::text("msg.a7925965c1b86e20"))?;
    ensure!(
        encoded.len() <= 24 * 1024 * 1024,
        crate::i18n::text("msg.1d7db741b2826db1")
    );
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.63734d37e3756daf")))?;
    let (_, _, mime) = validate_image_bytes("image/auto", &bytes, 16 * 1024 * 1024)?;
    Ok(DecodedResponse::Images(vec![GeneratedImage::Inline {
        mime: mime.into(),
        bytes,
    }]))
}
