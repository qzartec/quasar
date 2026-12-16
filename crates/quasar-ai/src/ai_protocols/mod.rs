pub use crate::ai_registry::Protocol;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[derive(Debug)]
struct ProtocolPhrase(&'static str);
impl std::fmt::Display for ProtocolPhrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for ProtocolPhrase {}
pub(crate) fn direct_phrase(error: &anyhow::Error) -> Option<&'static str> {
    error
        .chain()
        .next()?
        .downcast_ref::<ProtocolPhrase>()
        .map(|phrase| phrase.0)
}
mod attachments;
pub use attachments::{
    validate_image_bytes, ImageAttachment, MediaBody, MAX_IMAGE_ATTACHMENTS,
    MAX_IMAGE_ATTACHMENTS_BYTES, MAX_IMAGE_ATTACHMENT_BYTES, MAX_IMAGE_REQUEST_BYTES,
};
mod chat;
mod cloudflare_images;
pub use cloudflare_images::owned_input_supported as cloudflare_owned_input_supported;
mod nonchat;
mod nvidia;
pub use nvidia::endpoint as nvidia_image_endpoint;
pub(crate) mod reasoning;
pub use reasoning::{ReasoningCapabilities, ReasoningOptions, ThinkingMode};
mod svg;
pub use svg::{render_svg, MAX_SVG_BYTES};
mod stream;
pub use crate::ai_integrations::digitalocean::PendingImageJob;
pub use nonchat::{
    ChoiceValue, DecisionAnswer, DecisionChoice, DecisionQuestion, DecisionResponse,
    GeneratedImage, ImageFamily, ImageRequest, NativeImageExample, ScoreLevel,
};
pub use stream::StreamDecoder;

pub const MAX_ENVELOPE_BYTES: usize = 1024 * 1024;
pub const MAX_FINAL_TEXT_BYTES: usize = MAX_ENVELOPE_BYTES;
pub const MAX_IMAGE_ENVELOPE_BYTES: usize = 32 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationKind {
    Chat,
    Decision,
    Image,
}
#[derive(Clone, Debug)]
pub enum Operation {
    Chat,
    Decision { questions: Vec<DecisionQuestion> },
    Image(ImageRequest),
}
impl Operation {
    pub fn kind(&self) -> OperationKind {
        match self {
            Self::Chat => OperationKind::Chat,
            Self::Decision { .. } => OperationKind::Decision,
            Self::Image(_) => OperationKind::Image,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}
impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}
#[derive(Clone, Debug)]
pub struct CodecMessage {
    pub role: Role,
    pub content: String,
}
#[derive(Clone, Copy, Debug, Default)]
pub enum Support {
    Yes,
    No,
    #[default]
    Unknown,
}
#[derive(Clone, Debug)]
pub struct ImageControls {
    pub native_examples: Vec<(NativeImageExample, String)>,
    pub requires_example: bool,
    pub max_count: u8,
    pub size_required: bool,
    pub default_size: Option<String>,
    pub sizes: Vec<String>,
    pub size_hint: String,
}
#[derive(Clone, Debug, Default)]
pub struct CodecCapabilities {
    pub json_object: Support,
    pub image_input: Support,
    pub image_input_mimes: Vec<String>,
    pub image_max_count: Option<u8>,
    pub image_size: Support,
    pub temperature: Support,
    pub system_role: Support,
    pub max_token_field: Option<String>,
    pub streaming_required: bool,
    pub reasoning: ReasoningCapabilities,
}
#[derive(Clone, Debug)]
pub struct CodecRequest {
    pub model: String,
    pub system: String,
    pub messages: Vec<CodecMessage>,
    pub max_output_tokens: u32,
    pub temperature: Option<f64>,
    pub structured_output: bool,
    pub capabilities: CodecCapabilities,
    pub operation: Operation,
    pub reasoning: Option<ReasoningOptions>,
}
#[derive(Clone, Debug)]
pub struct EncodedRequest {
    pub relative_path: String,
    pub body: Value,
    pub headers: Vec<(String, String)>,
    pub streaming: bool,
    pub media_body: Option<MediaBody>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub thoughts_tokens: Option<u64>,
    pub partial: bool,
}
impl Usage {
    pub fn input(self) -> Option<u64> {
        self.input_tokens.map(|count| {
            count.saturating_add(self.cache_read_input_tokens.unwrap_or_default())
                .saturating_add(self.cache_creation_input_tokens.unwrap_or_default())
        })
    }

    pub fn output(self) -> Option<u64> {
        self.output_tokens.map(|count| count.saturating_add(self.thoughts_tokens.unwrap_or_default()))
    }

    pub fn known_total(self) -> Option<u64> {
        match (self.input(), self.output()) {
            (Some(input), Some(output)) => Some(input.saturating_add(output)),
            _ => self.total_tokens.or_else(|| self.input().or(self.output())),
        }
    }
}
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug)]
pub struct ProviderResponse {
    pub assistant_text: String,
    pub completed: bool,
    pub refusal: bool,
    pub usage: Option<Usage>,
    #[allow(dead_code)]
    pub diagnostics_code: Option<&'static str>,
}
#[derive(Clone, Debug)]
pub enum DecodedResponse {
    Chat(ProviderResponse),
    Decision(DecisionResponse),
    Images(Vec<GeneratedImage>),
    ImageJob(PendingImageJob),
}

pub fn encode(protocol: &Protocol, request: &CodecRequest) -> Result<EncodedRequest> {
    ensure!(
        !request.model.is_empty()
            && request.model.len() <= 2048
            && !request.model.chars().any(char::is_control),
        crate::i18n::text("msg.3e6906e806cdfa49")
    );
    ensure!(
        request.max_output_tokens > 0 && request.max_output_tokens <= 1_000_000,
        crate::i18n::text("msg.fe1b70d90d3b5268")
    );
    ensure!(
        request.messages.len() <= 256,
        crate::i18n::text("msg.50b90b16afd36c0d")
    );
    let input = request.system.len()
        + request
            .messages
            .iter()
            .map(|m| m.content.len())
            .sum::<usize>();
    ensure!(
        input <= 128 * 1024
            && !request.system.contains('\0')
            && request.messages.iter().all(|m| !m.content.contains('\0')),
        crate::i18n::text("msg.33a18a0ef2118f8e")
    );
    if matches!(request.operation, Operation::Chat) && !request.system.is_empty() {
        ensure!(
            !matches!(request.capabilities.system_role, Support::No),
            crate::i18n::text("msg.99ac9878956db77b")
        );
    }
    if let Some(t) = request.temperature {
        ensure!(
            matches!(request.operation, Operation::Chat)
                && matches!(request.capabilities.temperature, Support::Yes),
            crate::i18n::text("msg.3463b41c2c50db0e")
        );
        ensure!(
            t.is_finite() && (0.0..=2.0).contains(&t),
            crate::i18n::text("msg.13e008935dafa6ae")
        );
    }
    let mut result = match &request.operation {
        Operation::Chat => chat::encode(protocol, request),
        _ => nonchat::encode(protocol, request),
    }?;
    reasoning::apply(protocol, request, &mut result.body)?;
    ensure!(
        serde_json::to_vec(&result.body)?.len()
            <= if matches!(request.operation, Operation::Image(_)) {
                MAX_IMAGE_REQUEST_BYTES
            } else {
                MAX_ENVELOPE_BYTES
            },
        crate::i18n::text("msg.7ec4f85c22533487")
    );
    Ok(result)
}
pub fn decode(protocol: &Protocol, kind: OperationKind, bytes: &[u8]) -> Result<DecodedResponse> {
    ensure!(
        bytes.len()
            <= if matches!(kind, OperationKind::Image) {
                MAX_IMAGE_ENVELOPE_BYTES
            } else {
                MAX_ENVELOPE_BYTES
            },
        crate::i18n::text("msg.780a58a6927e965f")
    );
    if kind == OperationKind::Image
        && std::str::from_utf8(bytes).is_ok_and(|text| {
            text.trim_start_matches(['\u{feff}', ' ', '\n', '\r', '\t'])
                .starts_with('<')
        })
    {
        return render_svg(bytes.to_vec()).map(|artifact| DecodedResponse::Images(vec![artifact]));
    }
    if kind == OperationKind::Image
        && (bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || bytes.starts_with(&[0xff, 0xd8, 0xff])
            || bytes.starts_with(b"RIFF"))
    {
        let (_, _, mime) = validate_image_bytes("image/auto", bytes, 16 * 1024 * 1024)?;
        return Ok(DecodedResponse::Images(vec![GeneratedImage::Inline {
            mime: mime.into(),
            bytes: bytes.to_vec(),
        }]));
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.f87d0b7f25e21c27")))?;
    decode_value(protocol, kind, &value)
}
fn decode_value(
    protocol: &Protocol,
    kind: OperationKind,
    value: &Value,
) -> Result<DecodedResponse> {
    reject_actions(value)?;
    ensure!(
        value.get("error").is_none_or(Value::is_null)
            && value
                .get("errors")
                .is_none_or(|v| v.is_null() || v.as_array().is_some_and(Vec::is_empty)),
        crate::i18n::text("msg.13300f6eaddec3a7")
    );
    match kind {
        OperationKind::Chat => Ok(DecodedResponse::Chat(chat::decode(protocol, value)?)),
        _ => nonchat::decode(protocol, kind, value),
    }
}
pub fn decode_image(
    family: ImageFamily,
    protocol: &Protocol,
    bytes: &[u8],
) -> Result<DecodedResponse> {
    ensure!(
        nonchat::image_protocol_matches(family, protocol),
        "Image protocol/family mismatch"
    );
    enum Envelope {
        Gemini,
        VertexPredict,
        Interactions,
        Alibaba,
        MiniMax,
        Workers,
        Gateway,
        Chat,
        Zai,
        Data,
    }
    let envelope = match family {
        ImageFamily::DigitalOceanAsync => {
            return crate::ai_integrations::digitalocean::decode_unbound_submission(bytes)
        }
        ImageFamily::NvidiaGenai | ImageFamily::NvidiaKontext => return nvidia::decode(bytes),
        ImageFamily::KlingAsync | ImageFamily::FastRouterAsync => {
            bail!(crate::i18n::text("msg.652117dc0bfa307f"))
        }
        ImageFamily::Gemini => Envelope::Gemini,
        ImageFamily::VertexPredict => Envelope::VertexPredict,
        ImageFamily::GeminiInteractions => Envelope::Interactions,
        ImageFamily::Alibaba => Envelope::Alibaba,
        ImageFamily::MiniMax => Envelope::MiniMax,
        ImageFamily::WorkersAi => Envelope::Workers,
        ImageFamily::CloudflareGateway => Envelope::Gateway,
        ImageFamily::Chat => Envelope::Chat,
        ImageFamily::Zai => Envelope::Zai,
        ImageFamily::OpenAi
        | ImageFamily::OpenAiReferences
        | ImageFamily::Xai
        | ImageFamily::Meta => Envelope::Data,
    };
    ensure!(
        bytes.len() <= MAX_IMAGE_ENVELOPE_BYTES,
        "Image envelope exceeds budget"
    );
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xff, 0xd8, 0xff])
        || bytes.starts_with(b"RIFF")
    {
        ensure!(
            matches!(envelope, Envelope::Workers),
            crate::i18n::text("msg.ca2789fac478236a")
        );
        return decode(protocol, OperationKind::Image, bytes);
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.1713292e63551432")))?;
    let root = match envelope {
        Envelope::Gemini => "candidates",
        Envelope::VertexPredict => "predictions",
        Envelope::Interactions => "outputs",
        Envelope::Alibaba => "output",
        Envelope::Workers | Envelope::Gateway => "result",
        Envelope::Chat => "choices",
        Envelope::MiniMax | Envelope::Zai | Envelope::Data => "data",
    };
    for other in [
        "data",
        "candidates",
        "outputs",
        "output",
        "choices",
        "result",
        "predictions",
        "artifacts",
        "taskId",
    ] {
        ensure!(
            other == root || value.get(other).is_none_or(Value::is_null),
            crate::i18n::text("msg.96f466f4e196378b")
        );
    }
    if matches!(envelope, Envelope::Workers | Envelope::Gateway) {
        let result = &value["result"];
        ensure!(
            result.get("error").is_none_or(Value::is_null),
            crate::i18n::text("msg.7a6c735fb88cb10c")
        );
        let variants = ["image", "images", "urls", "url"]
            .iter()
            .filter(|key| result.get(**key).is_some_and(|v| !v.is_null()))
            .count();
        ensure!(variants == 1, crate::i18n::text("msg.13e510d7fb5c6428"));
    }
    let shape = match envelope {
        Envelope::Gemini => value.get("candidates").is_some_and(Value::is_array),
        Envelope::VertexPredict => value
            .get("predictions")
            .and_then(Value::as_array)
            .is_some_and(|values| values.len() == 1),
        Envelope::Interactions => {
            value["status"] == "completed" && value.get("outputs").is_some_and(Value::is_array)
        }
        Envelope::Alibaba => value
            .pointer("/output/choices")
            .is_some_and(Value::is_array),
        Envelope::MiniMax => {
            value.get("data").is_some_and(Value::is_object)
                && (value
                    .pointer("/data/image_base64")
                    .is_some_and(Value::is_array)
                    || value
                        .pointer("/data/image_urls")
                        .is_some_and(Value::is_array))
        }
        Envelope::Workers => value
            .pointer("/result/image")
            .and_then(Value::as_str)
            .is_some_and(|data| !data.starts_with("https:") && !data.starts_with("data:")),
        Envelope::Gateway => {
            (value["state"] == "Completed" || value["status"] == "completed")
                && value.get("result").is_some_and(Value::is_object)
        }
        Envelope::Chat => value.get("choices").is_some_and(Value::is_array),
        Envelope::Zai => value
            .get("data")
            .and_then(Value::as_array)
            .is_some_and(|parts| {
                parts.iter().all(|p| {
                    p.get("url").and_then(Value::as_str).is_some()
                        && p.get("b64_json").is_none_or(Value::is_null)
                })
            }),
        Envelope::Data => value.get("data").is_some_and(Value::is_array),
    };
    ensure!(shape, crate::i18n::text("msg.1465fd01d231afc6"));
    decode_value(protocol, OperationKind::Image, &value)
}
pub fn decode_image_for_model(
    family: ImageFamily,
    protocol: &Protocol,
    expected_model: &str,
    bytes: &[u8],
) -> Result<DecodedResponse> {
    ensure!(
        nonchat::image_protocol_matches(family, protocol),
        "Image protocol/family mismatch"
    );
    match family {
        ImageFamily::KlingAsync => {
            crate::ai_integrations::kling::decode_submission(expected_model, bytes)
        }
        ImageFamily::FastRouterAsync => {
            crate::ai_integrations::fastrouter::decode_submission(expected_model, bytes)
        }
        ImageFamily::DigitalOceanAsync => {
            crate::ai_integrations::digitalocean::decode_submission(expected_model, bytes)
        }
        _ => decode_image(family, protocol, bytes),
    }
}
pub fn decode_chat(protocol: &Protocol, bytes: &[u8]) -> Result<ProviderResponse> {
    match decode(protocol, OperationKind::Chat, bytes)? {
        DecodedResponse::Chat(v) => Ok(v),
        _ => unreachable!(),
    }
}
fn final_text(text: String, usage: Option<Usage>) -> Result<ProviderResponse> {
    ensure!(
        !text.trim().is_empty() && text.len() <= MAX_FINAL_TEXT_BYTES && !text.contains('\0'),
        crate::i18n::text("msg.ca5b2368928cb72a")
    );
    Ok(ProviderResponse {
        assistant_text: text,
        completed: true,
        refusal: false,
        usage,
        diagnostics_code: None,
    })
}
fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>> {
    value
        .get(key)
        .and_then(Value::as_array)
        .context(crate::i18n::text("msg.1ba44a6c2f8ae854"))
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .context(crate::i18n::text("msg.27733128c07635b5"))
}
pub(crate) fn usage_from_json(bytes: &[u8]) -> Option<Usage> {
    #[derive(serde::Deserialize)]
    struct UsageEnvelope {
        usage: Option<Value>,
        #[serde(rename = "usageMetadata")]
        usage_metadata: Option<Value>,
    }
    let fields: UsageEnvelope = serde_json::from_slice(bytes).ok()?;
    usage_counts(fields.usage.as_ref().or(fields.usage_metadata.as_ref())?)
}
fn merge_usage(current: &mut Option<Usage>, latest: Option<Usage>) {
    if let Some(latest) = latest {
        let totals = current.get_or_insert_default();
        totals.input_tokens = latest.input_tokens.or(totals.input_tokens);
        totals.output_tokens = latest.output_tokens.or(totals.output_tokens);
        totals.total_tokens = latest.total_tokens.or(totals.total_tokens);
        totals.cache_read_input_tokens = latest.cache_read_input_tokens.or(totals.cache_read_input_tokens);
        totals.cache_creation_input_tokens = latest.cache_creation_input_tokens.or(totals.cache_creation_input_tokens);
        totals.thoughts_tokens = latest.thoughts_tokens.or(totals.thoughts_tokens);
        totals.partial |= latest.partial;
    }
}
pub(crate) fn usage(value: &Value) -> Option<Usage> {
    let envelope = value.get("usage").filter(|value| !value.is_null())
        .or_else(|| value.get("usageMetadata"))?;
    usage_counts(envelope)
}

fn usage_counts(envelope: &Value) -> Option<Usage> {
    let v = envelope.get("tokens").unwrap_or(envelope);
    let counts = Usage {
        input_tokens: v
            .get("input_tokens")
            .or_else(|| v.get("prompt_tokens"))
            .or_else(|| v.get("promptTokenCount"))
            .or_else(|| v.get("inputTokens"))
            .or_else(|| v.get("total_input_tokens"))
            .and_then(Value::as_u64),
        output_tokens: v
            .get("output_tokens")
            .or_else(|| v.get("completion_tokens"))
            .or_else(|| v.get("candidatesTokenCount"))
            .or_else(|| v.get("outputTokens"))
            .or_else(|| v.get("total_output_tokens"))
            .and_then(Value::as_u64),
        total_tokens: v.get("total_tokens").or_else(|| v.get("totalTokens")).or_else(|| v.get("totalTokenCount")).and_then(Value::as_u64),
        cache_read_input_tokens: v.get("cache_read_input_tokens").and_then(Value::as_u64),
        cache_creation_input_tokens: v.get("cache_creation_input_tokens").and_then(Value::as_u64),
        thoughts_tokens: v.get("thoughtsTokenCount").and_then(Value::as_u64),
        partial: false,
    };
    (counts != Usage::default()).then_some(counts)
}
pub(crate) fn reject_actions(value: &Value) -> Result<()> {
    match value {
        Value::Object(map) => {
            if let Some(kind) = map.get("type").and_then(Value::as_str) {
                ensure!(
                    !(kind.contains("tool")
                        || kind.contains("function_call")
                        || kind.contains("computer_call")
                        || kind.contains("code_interpreter")
                        || kind.contains("web_search")
                        || kind.contains("mcp_call")),
                    crate::i18n::text("msg.e984549c27ea9abe")
                );
            }
            for key in [
                "tool_calls",
                "function_call",
                "functionCall",
                "tool_use",
                "server_tool_use",
                "executableCode",
                "codeExecutionResult",
                "computer_call",
                "mcp_call",
                "toolUse",
            ] {
                if let Some(v) = map.get(key) {
                    ensure!(
                        v.is_null() || v.as_array().is_some_and(Vec::is_empty),
                        crate::i18n::text("msg.7bf701806fe8f2c9")
                    );
                }
            }
            for value in map.values() {
                reject_actions(value)?;
            }
        }
        Value::Array(items) => {
            for value in items {
                reject_actions(value)?;
            }
        }
        _ => {}
    }
    Ok(())
}




