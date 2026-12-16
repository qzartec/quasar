use super::*;
use base64::Engine;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ChoiceValue {
    String(String),
    Bool(bool),
}
impl ChoiceValue {
    fn key(&self) -> String {
        match self {
            Self::String(v) => v.clone(),
            Self::Bool(v) => v.to_string(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionChoice {
    pub value: ChoiceValue,
    pub description: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoreLevel {
    pub label: String,
    pub description: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DecisionQuestion {
    Predicate {
        name: String,
        instructions: String,
        true_meaning: Option<String>,
        false_meaning: Option<String>,
    },
    Choice {
        name: String,
        instructions: String,
        choices: Vec<DecisionChoice>,
    },
    Score {
        name: String,
        instructions: String,
        levels: Vec<ScoreLevel>,
    },
}
impl DecisionQuestion {
    pub fn name(&self) -> &str {
        match self {
            Self::Predicate { name, .. } | Self::Choice { name, .. } | Self::Score { name, .. } => {
                name
            }
        }
    }
    fn instructions(&self) -> &str {
        match self {
            Self::Predicate { instructions, .. }
            | Self::Choice { instructions, .. }
            | Self::Score { instructions, .. } => instructions,
        }
    }
}
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Debug)]
pub struct DecisionResponse {
    pub answers: BTreeMap<String, DecisionAnswer>,
    #[allow(dead_code)]
    pub usage: Option<Usage>,
}
#[derive(Clone, Debug)]
pub enum DecisionAnswer {
    Predicate {
        probability: f64,
    },
    Choice {
        choice: ChoiceValue,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    Score {
        score: f64,
        confidence: f64,
        probabilities: BTreeMap<String, f64>,
    },
    Refusal,
}
impl DecisionResponse {
    pub fn normalize_for(&mut self, questions: &[DecisionQuestion]) -> Result<()> {
        for question in questions {
            if let DecisionQuestion::Choice { choices, .. } = question {
                if let Some(DecisionAnswer::Choice { choice, .. }) =
                    self.answers.get_mut(question.name())
                {
                    let selected = choices
                        .iter()
                        .find(|candidate| candidate.value.key() == choice.key())
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.114aab0a9880b14d")))?;
                    *choice = selected.value.clone();
                }
            }
        }
        self.validate_for(questions)
    }
    pub fn validate_for(&self, questions: &[DecisionQuestion]) -> Result<()> {
        ensure!(
            self.answers.len() == questions.len()
                && questions
                    .iter()
                    .all(|q| self.answers.contains_key(q.name())),
            ProtocolPhrase("msg.6aa156e52c03867c")
        );
        for q in questions {
            match (q, &self.answers[q.name()]) {
                (_, DecisionAnswer::Refusal) => {}
                (DecisionQuestion::Predicate { .. }, DecisionAnswer::Predicate { .. }) => {}
                (
                    DecisionQuestion::Choice { choices, .. },
                    DecisionAnswer::Choice {
                        choice,
                        probabilities,
                        ..
                    },
                ) => {
                    ensure!(
                        choices.iter().any(|c| &c.value == choice),
                        ProtocolPhrase("msg.114aab0a9880b14d")
                    );
                    ensure!(
                        probabilities
                            .keys()
                            .all(|key| choices.iter().any(|c| c.value.key() == *key)),
                        ProtocolPhrase("msg.c1594788f7fd4aa3")
                    );
                }
                (
                    DecisionQuestion::Score { levels, .. },
                    DecisionAnswer::Score {
                        score,
                        probabilities,
                        ..
                    },
                ) => {
                    ensure!(
                        *score >= 0.0 && *score <= levels.len().saturating_sub(1) as f64,
                        ProtocolPhrase("msg.d2a69ad963b80dde")
                    );
                    ensure!(
                        probabilities.keys().all(|key| levels
                            .iter()
                            .enumerate()
                            .any(|(i, l)| l.label == *key || i.to_string() == *key)),
                        ProtocolPhrase("msg.1498a4adf6b0519a")
                    );
                }
                _ => bail!(ProtocolPhrase("msg.f243ffaafda883a8")),
            }
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFamily {
    OpenAi,
    OpenAiReferences,
    Gemini,
    GeminiInteractions,
    VertexPredict,
    DigitalOceanAsync,
    NvidiaGenai,
    NvidiaKontext,
    KlingAsync,
    FastRouterAsync,
    Alibaba,
    Zai,
    Xai,
    WorkersAi,
    CloudflareGateway,
    MiniMax,
    Meta,
    Chat,
}
#[derive(Clone, Debug)]
pub struct ImageRequest {
    pub prompt: String,
    pub count: u8,
    pub size: Option<String>,
    pub family: ImageFamily,
    pub attachments: Vec<ImageAttachment>,
    pub native_example: Option<NativeImageExample>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "provider",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum NativeImageExample {
    NvidiaKontext(u8),
}
#[derive(Clone)]
pub enum GeneratedImage {
    Inline {
        mime: String,
        bytes: Vec<u8>,
    },
    Remote {
        url: url::Url,
    },
    Svg {
        svg: Vec<u8>,
        preview_png: Vec<u8>,
        preview_warning: Option<&'static str>,
    },
}
impl std::fmt::Debug for GeneratedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inline { mime, bytes } => f
                .debug_struct("InlineImage")
                .field("mime", mime)
                .field("byte_count", &bytes.len())
                .finish(),
            Self::Remote { .. } => f.write_str("RemoteImage(<separate consent required>)"),
            Self::Svg {
                svg,
                preview_png,
                preview_warning,
            } => f
                .debug_struct("SvgArtifact")
                .field("svg_bytes", &svg.len())
                .field("preview_bytes", &preview_png.len())
                .field("warning", preview_warning)
                .finish(),
        }
    }
}

pub(super) fn encode(protocol: &Protocol, r: &CodecRequest) -> Result<EncodedRequest> {
    let mut media_body = None;
    let (path, mut body) = match &r.operation {
        Operation::Decision { questions } => {
            ensure!(
                !questions.is_empty() && questions.len() <= 64,
                ProtocolPhrase("msg.7dd2658ab1e4e49b")
            );
            let mut names = BTreeSet::new();
            let mut system_questions = serde_json::Map::new();
            let mut openai_questions = Vec::new();
            for q in questions {
                ensure!(
                    !q.name().is_empty()
                        && q.name().len() <= 128
                        && !q.name().chars().any(char::is_control)
                        && names.insert(q.name()),
                    ProtocolPhrase("msg.e0a7ed0d2b8e5ac0")
                );
                ensure!(
                    q.instructions().len() <= 16 * 1024,
                    ProtocolPhrase("msg.d71bdcbf3aab9c9f")
                );
                let (system, openai) = match q {
                    DecisionQuestion::Predicate {
                        name,
                        instructions,
                        true_meaning,
                        false_meaning,
                    } => {
                        let mut expanded = instructions.clone();
                        if let Some(v) = true_meaning {
                            expanded.push_str(&format!("\nTrue means: {v}"));
                        }
                        if let Some(v) = false_meaning {
                            expanded.push_str(&format!("\nFalse means: {v}"));
                        }
                        let criteria = if matches!(protocol, Protocol::GeminiDecisions) {
                            json!({"true_description":true_meaning,"false_description":false_meaning})
                        } else {
                            json!({"true":true_meaning,"false":false_meaning})
                        };
                        (
                            json!({"type":"noul","instructions":instructions,"criteria":criteria}),
                            json!({"type":"predicate","name":name,"instructions":expanded}),
                        )
                    }
                    DecisionQuestion::Choice {
                        name,
                        instructions,
                        choices,
                    } => {
                        ensure!(
                            (2..=64).contains(&choices.len()),
                            ProtocolPhrase("msg.fcb85ad06ea8b161")
                        );
                        let mut keys = BTreeSet::new();
                        for choice in choices {
                            ensure!(
                                keys.insert(choice.value.key()),
                                ProtocolPhrase("msg.cca9e816c7eec5c3")
                            );
                        }
                        let criteria = choices
                            .iter()
                            .map(|c| (c.value.key(), json!(c.description)))
                            .collect::<serde_json::Map<_, _>>();
                        (
                            json!({"type":"choice","instructions":instructions,"criteria":criteria}),
                            json!({"type":"choice","name":name,"instructions":instructions,"choices":choices}),
                        )
                    }
                    DecisionQuestion::Score {
                        name,
                        instructions,
                        levels,
                    } => {
                        ensure!(
                            (2..=64).contains(&levels.len()),
                            ProtocolPhrase("msg.5da5005b24e93bf2")
                        );
                        let values = levels.iter().map(|v| &v.label).collect::<BTreeSet<_>>();
                        ensure!(
                            values.len() == levels.len(),
                            ProtocolPhrase("msg.832c6da1948b05c0")
                        );
                        let criteria = levels
                            .iter()
                            .map(|l| {
                                l.description
                                    .as_ref()
                                    .map(|d| format!("{}: {}", l.label, d))
                                    .unwrap_or_else(|| l.label.clone())
                            })
                            .collect::<Vec<_>>();
                        (
                            json!({"type":"score","instructions":instructions,"criteria":criteria}),
                            json!({"type":"score","name":name,"instructions":instructions,"levels":levels}),
                        )
                    }
                };
                system_questions.insert(q.name().into(), system);
                openai_questions.push(openai);
            }
            let input = r
                .messages
                .iter()
                .map(|m| m.content.clone())
                .collect::<Vec<_>>();
            match protocol {
                Protocol::Decisions => (
                    "decisions".into(),
                    json!({"model":r.model,"input":[{"role":"user","content":input.iter().map(|text|json!({"type":"input_text","text":text})).collect::<Vec<_>>()}],"questions":openai_questions}),
                ),
                Protocol::GeminiDecisions => (
                    "decisions".into(),
                    json!({"model":r.model,"input":input.iter().map(|text|json!({"type":"text","text":text})).collect::<Vec<_>>(),"questions":system_questions}),
                ),
                Protocol::Systemone => (
                    "systemone".into(),
                    json!({"model":r.model,"state":input,"questions":system_questions}),
                ),
                Protocol::WorkersAiRun => (
                    String::new(),
                    json!({"model":r.model,"input":{"state":input,"questions":system_questions}}),
                ),
                _ => bail!(ProtocolPhrase("msg.c3ef82a80e8f160d")),
            }
        }
        Operation::Image(image) => {
            ensure!(
                image.native_example.is_none()
                    || matches!(image.family, ImageFamily::NvidiaKontext),
                ProtocolPhrase("msg.fa43e2768ce9564b")
            );
            ensure!(
                image_protocol_matches(image.family, protocol),
                ProtocolPhrase("msg.74116330d4531f5b")
            );
            super::attachments::validate_attachments(&image.attachments)?;
            ensure!(
                image.count <= r.capabilities.image_max_count.unwrap_or(1),
                ProtocolPhrase("msg.4403a76ef4056108")
            );
            if matches!(image.family, ImageFamily::Meta) {
                ensure!(image.count == 1, ProtocolPhrase("msg.6edc9cbc0386ef5d"));
            }
            if !image.attachments.is_empty() {
                ensure!(
                    matches!(r.capabilities.image_input, Support::Yes),
                    ProtocolPhrase("msg.8030b51a3753269a")
                );
                ensure!(
                    image.attachments.iter().all(|a| r
                        .capabilities
                        .image_input_mimes
                        .iter()
                        .any(|mime| mime == a.mime())),
                    "Image input MIME is unsupported or unknown"
                );
                ensure!(
                    matches!(
                        image.family,
                        ImageFamily::OpenAi
                            | ImageFamily::OpenAiReferences
                            | ImageFamily::Gemini
                            | ImageFamily::GeminiInteractions
                            | ImageFamily::Chat
                            | ImageFamily::WorkersAi
                            | ImageFamily::Alibaba
                            | ImageFamily::MiniMax
                            | ImageFamily::KlingAsync
                            | ImageFamily::Meta
                            | ImageFamily::Xai
                            | ImageFamily::CloudflareGateway
                    ),
                    "This native image route does not provide audited attachment inputs"
                );
            }
            ensure!(
                !image.prompt.trim().is_empty()
                    && !image.prompt.contains('\0')
                    && image.prompt.len() <= 64 * 1024
                    && (1..=8).contains(&image.count),
                ProtocolPhrase("msg.12cdd65b42916840")
            );
            if let Some(size) = &image.size {
                ensure!(
                    matches!(r.capabilities.image_size, Support::Yes),
                    ProtocolPhrase("msg.983955e29a198f10")
                );
                ensure!(
                    size.len() <= 32
                        && size.chars().all(|c| c.is_ascii_digit()
                            || matches!(
                                c,
                                'x' | ':' | 'a' | 'u' | 't' | 'o' | 'K' | 'k' | '.' | 's' | 'q'
                            )),
                    "Invalid image size"
                );
            }
            match image.family {
                ImageFamily::Gemini => {
                    ensure!(image.count == 1, ProtocolPhrase("msg.10a13ecc99f80ad5"));
                    ensure!(
                        matches!(protocol, Protocol::GenerateContent | Protocol::Images),
                        ProtocolPhrase("msg.e583ad10916f8c6a")
                    );
                    ensure!(
                        image.size.as_deref().is_none_or(|v| v == "auto"
                            || matches!(
                                v,
                                "1:1"
                                    | "2:3"
                                    | "3:2"
                                    | "3:4"
                                    | "4:3"
                                    | "4:5"
                                    | "5:4"
                                    | "9:16"
                                    | "16:9"
                                    | "21:9"
                            )),
                        "Unsupported Gemini image aspect ratio"
                    );
                    let model = url::form_urlencoded::byte_serialize(
                        r.model
                            .strip_prefix("models/")
                            .unwrap_or(&r.model)
                            .as_bytes(),
                    )
                    .collect::<String>();
                    (
                        format!("models/{model}:generateContent"),
                        json!({"contents":[{"role":"user","parts":[{"text":image.prompt}]}],"generationConfig":{"responseModalities":["TEXT","IMAGE"]}}),
                    )
                }
                ImageFamily::GeminiInteractions => {
                    ensure!(
                        matches!(protocol, Protocol::Interactions) && image.count == 1,
                        ProtocolPhrase("msg.97aeada4a43e9fe6")
                    );
                    ensure!(
                        image.size.as_deref().is_none_or(|v| v == "auto"),
                        ProtocolPhrase("msg.596ba66043532b79")
                    );
                    (
                        "interactions".into(),
                        json!({"model":r.model,"input":[{"type":"user_input","content":[{"type":"text","text":image.prompt}]}],"response_modalities":["image"],"store":false,"stream":false}),
                    )
                }
                ImageFamily::KlingAsync => {
                    let encoded = crate::ai_integrations::kling::submission(&r.model, image)?;
                    (encoded.relative_path, encoded.body)
                }
                ImageFamily::FastRouterAsync => {
                    let encoded = crate::ai_integrations::fastrouter::submission(&r.model, image)?;
                    (encoded.relative_path, encoded.body)
                }
                ImageFamily::NvidiaKontext | ImageFamily::NvidiaGenai => {
                    (String::new(), super::nvidia::encode(&r.model, image)?)
                }
                ImageFamily::DigitalOceanAsync => {
                    ensure!(
                        image.count == 1 && image.size.is_none() && image.attachments.is_empty(),
                        ProtocolPhrase("msg.fb5490d4b6536100")
                    );
                    let encoded =
                        crate::ai_integrations::digitalocean::submission(&r.model, &image.prompt)?;
                    (encoded.relative_path, encoded.body)
                }
                ImageFamily::VertexPredict => {
                    ensure!(image.count == 1, ProtocolPhrase("msg.86a08f30c0d22af7"));
                    let (publisher, model) = r
                        .model
                        .split_once('/')
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.3fbfab5a2bb0669e")))?;
                    ensure!(
                        !publisher.is_empty() && !model.is_empty() && !model.contains('/'),
                        ProtocolPhrase("msg.d771231ffbbb10ff")
                    );
                    let segment = |value: &str| {
                        url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
                    };
                    let mut parameters =
                        json!({"sampleCount":1,"outputOptions":{"mimeType":"image/png"}});
                    if let Some(size) = image.size.as_deref().filter(|v| *v != "auto") {
                        if matches!(size, "1K" | "2K") {
                            parameters["sampleImageSize"] = json!(size);
                        } else {
                            ensure!(
                                matches!(
                                    size,
                                    "1:1"
                                        | "4:3"
                                        | "3:4"
                                        | "16:9"
                                        | "9:16"
                                        | "2:3"
                                        | "3:2"
                                        | "21:9"
                                ),
                                "Unsupported Vertex image aspect ratio"
                            );
                            parameters["aspectRatio"] = json!(size);
                        }
                    }
                    (
                        format!(
                            "v1/publishers/{}/models/{}:predict",
                            segment(publisher),
                            segment(model)
                        ),
                        json!({"instances":[{"prompt":image.prompt}],"parameters":parameters}),
                    )
                }
                ImageFamily::Alibaba => (
                    "services/aigc/multimodal-generation/generation".into(),
                    json!({"model":r.model,"input":{"messages":[{"role":"user","content":[{"text":image.prompt}]}]},"parameters":{"n":image.count}}),
                ),
                ImageFamily::WorkersAi => {
                    let sizing = if let Some(size) = image.size.as_deref().filter(|v| *v != "auto")
                    {
                        let (w, h) = size.split_once('x').ok_or_else(|| {
                            anyhow::anyhow!(ProtocolPhrase("msg.4ce53d56607ac702"))
                        })?;
                        let w: u32 = w
                            .parse()
                            .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.919e6689950f1af1")))?;
                        let h: u32 = h
                            .parse()
                            .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.0c5357635e7fd9db")))?;
                        ensure!(
                            (256..=2048).contains(&w)
                                && (256..=2048).contains(&h)
                                && w % 16 == 0
                                && h % 16 == 0,
                            "Workers AI dimensions require multiples of16 within256..2048"
                        );
                        Some((w, h))
                    } else {
                        None
                    };
                    ensure!(image.count == 1, ProtocolPhrase("msg.411be3d4076af660"));
                    ensure!(
                        r.model
                            .split('/')
                            .all(|part| !part.is_empty() && !matches!(part, "." | "..")),
                        ProtocolPhrase("msg.ed706d6d5e5821dc")
                    );
                    let path = r
                        .model
                        .split('/')
                        .map(|part| {
                            url::form_urlencoded::byte_serialize(part.as_bytes())
                                .collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join("/");
                    if r.model.starts_with("@cf/black-forest-labs/flux-2-") {
                        let names: Vec<String> = (0..image.attachments.len())
                            .map(|i| format!("input_image_{i}"))
                            .collect();
                        let files: Vec<_> = names
                            .iter()
                            .zip(&image.attachments)
                            .map(|(name, a)| (name.as_str(), a))
                            .collect();
                        let mut fields = vec![("prompt", image.prompt.clone())];
                        if let Some((w, h)) = sizing {
                            fields.push(("width", w.to_string()));
                            fields.push(("height", h.to_string()));
                        }
                        media_body = Some(super::attachments::multipart(&fields, &files)?);
                        (path, json!({"prompt":image.prompt}))
                    } else {
                        ensure!(
                            image.attachments.len() <= 1,
                            ProtocolPhrase("msg.331259cb005cd074")
                        );
                        let mut body = json!({"prompt":image.prompt});
                        if let Some((w, h)) = sizing {
                            body["width"] = json!(w);
                            body["height"] = json!(h);
                        }
                        if let Some(attachment) = image.attachments.first() {
                            body["image_b64"] = attachment.inline_data()["data"].clone();
                        }
                        (path, body)
                    }
                }
                ImageFamily::CloudflareGateway => (
                    "run".into(),
                    json!({"model":r.model,"input":super::cloudflare_images::input(&r.model,image)?}),
                ),
                ImageFamily::MiniMax => (
                    "image_generation".into(),
                    json!({"model":r.model,"prompt":image.prompt,"n":image.count,"response_format":"base64"}),
                ),
                ImageFamily::Meta => (
                    "images/generations".into(),
                    json!({"model":r.model,"prompt":image.prompt,"n":image.count,"tool_enablement":{"enable_image_search":false,"enable_web_search":false,"enable_shell":false}}),
                ),
                ImageFamily::Chat => {
                    ensure!(image.count == 1, ProtocolPhrase("msg.b40b6bd101efdda1"));
                    ensure!(
                        image.size.as_deref().is_none_or(|v| v == "auto"),
                        ProtocolPhrase("msg.df5fa85c7475620f")
                    );
                    (
                        "chat/completions".into(),
                        json!({"model":r.model,"messages":[{"role":"user","content":image.prompt}],"modalities":["image","text"],"stream":false}),
                    )
                }
                ImageFamily::OpenAi
                | ImageFamily::OpenAiReferences
                | ImageFamily::Zai
                | ImageFamily::Xai => {
                    let mut body = json!({"model":r.model,"prompt":image.prompt,"n":image.count});
                    if let Some(size) = &image.size {
                        if !matches!(image.family, ImageFamily::Xai)
                            && (!matches!(image.family, ImageFamily::Zai) || size != "auto")
                        {
                            body["size"] = json!(size);
                        }
                    }
                    if matches!(image.family, ImageFamily::Xai) {
                        body["response_format"] = json!("b64_json");
                    }
                    ("images/generations".into(), body)
                }
            }
        }
        Operation::Chat => bail!(ProtocolPhrase("msg.12d249416883cb66")),
    };
    if let Operation::Image(image) = &r.operation {
        if matches!(image.family, ImageFamily::Zai) {
            ensure!(image.count == 1, ProtocolPhrase("msg.575b23641b743b95"));
            body.as_object_mut()
                .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.a0714ab5c5305851")))?
                .remove("n");
        }
        if let Some(size) = image.size.as_deref().filter(|v| *v != "auto") {
            match image.family {
                ImageFamily::Alibaba => {
                    let (w, h) = pixel_size(size)?;
                    let pixels = u64::from(w) * u64::from(h);
                    ensure!(
                        w % 16 == 0 && h % 16 == 0 && (512 * 512..=2048 * 2048).contains(&pixels),
                        ProtocolPhrase("msg.75cdad880989fab4")
                    );
                    body["parameters"]["size"] = json!(format!("{w}*{h}"));
                }
                ImageFamily::MiniMax => {
                    if size.contains(':') {
                        ensure!(
                            size != "21:9" || r.model == "image-01",
                            ProtocolPhrase("msg.480e34cb91a74063")
                        );
                        ensure!(
                            matches!(
                                size,
                                "1:1" | "16:9" | "9:16" | "4:3" | "3:4" | "3:2" | "2:3" | "21:9"
                            ),
                            "Unsupported MiniMax ratio"
                        );
                        body["aspect_ratio"] = json!(size);
                    } else {
                        ensure!(
                            r.model == "image-01",
                            ProtocolPhrase("msg.cda5fa2ca2851ecd")
                        );
                        let (w, h) = pixel_size(size)?;
                        ensure!(
                            (512..=2048).contains(&w)
                                && (512..=2048).contains(&h)
                                && w % 8 == 0
                                && h % 8 == 0,
                            "Invalid MiniMax image dimensions"
                        );
                        body["width"] = json!(w);
                        body["height"] = json!(h);
                    }
                }
                ImageFamily::Meta => {
                    let (w, h) = pixel_size(size)?;
                    ensure!(
                        w <= 8192 && h <= 8192,
                        ProtocolPhrase("msg.712b08c5d117fc40")
                    );
                    body["size"] = json!(size);
                }
                ImageFamily::Xai => {
                    ensure!(
                        matches!(
                            size,
                            "1:1" | "16:9" | "9:16" | "4:3" | "3:4" | "3:2" | "2:3" | "21:9"
                        ),
                        ProtocolPhrase("msg.b7119885c70d1e4a")
                    );
                    body.as_object_mut().unwrap().remove("size");
                    body["aspect_ratio"] = json!(size);
                }
                ImageFamily::Zai => {
                    let (w, h) = pixel_size(size)?;
                    let (step, min, max_pixels) = if r.model.starts_with("glm-image") {
                        (32, 1024, 1u64 << 22)
                    } else {
                        (16, 512, 1u64 << 21)
                    };
                    ensure!(
                        (min..=2048).contains(&w)
                            && (min..=2048).contains(&h)
                            && w % step == 0
                            && h % step == 0
                            && u64::from(w) * u64::from(h) <= max_pixels,
                        "Z.ai image dimensions exceed native limits"
                    );
                }
                _ => {}
            }
        }
        if matches!(image.family, ImageFamily::Gemini) {
            if let Some(size) = image.size.as_deref().filter(|v| *v != "auto") {
                body["generationConfig"]["imageConfig"]["aspectRatio"] = json!(size);
            }
        }
        if !image.attachments.is_empty() {
            match image.family {
                ImageFamily::KlingAsync => {}
                ImageFamily::Gemini => {
                    let parts = body["contents"][0]["parts"]
                        .as_array_mut()
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.5d4f661740d51d34")))?;
                    parts.extend(
                        image
                            .attachments
                            .iter()
                            .map(|a| json!({"inlineData":a.inline_data()})),
                    );
                }
                ImageFamily::GeminiInteractions => {
                    let parts = body["input"][0]["content"]
                        .as_array_mut()
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.45d175f0f9e50af6")))?;
                    parts.extend(image.attachments.iter().map(|a|json!({"type":"image","mime_type":a.mime(),"data":a.inline_data()["data"]})));
                }
                ImageFamily::Chat => {
                    let mut content = vec![json!({"type":"text","text":image.prompt})];
                    content.extend(
                        image
                            .attachments
                            .iter()
                            .map(|a| json!({"type":"image_url","image_url":{"url":a.data_uri()}})),
                    );
                    body["messages"][0]["content"] = json!(content);
                }
                ImageFamily::Alibaba => {
                    let mut content = image
                        .attachments
                        .iter()
                        .map(|a| json!({"image":a.data_uri()}))
                        .collect::<Vec<_>>();
                    content.push(json!({"text":image.prompt}));
                    body["input"]["messages"][0]["content"] = json!(content);
                }
                ImageFamily::MiniMax => {
                    ensure!(
                        image.attachments.len() == 1,
                        ProtocolPhrase("msg.bdc179428102cbd2")
                    );
                    body["subject_reference"] =
                        json!([{"type":"character","image_file":image.attachments[0].data_uri()}]);
                }
                ImageFamily::Meta => {
                    body["images"] = json!(image
                        .attachments
                        .iter()
                        .map(|a| json!({"image_url":a.data_uri()}))
                        .collect::<Vec<_>>());
                }
                ImageFamily::Xai => {
                    let values = image
                        .attachments
                        .iter()
                        .map(|a| json!({"type":"image_url","url":a.data_uri()}))
                        .collect::<Vec<_>>();
                    if values.len() == 1 {
                        body["image"] = values[0].clone();
                    } else {
                        body["images"] = json!(values);
                    }
                }
                ImageFamily::OpenAiReferences => {
                    body["input_references"] = json!(image
                        .attachments
                        .iter()
                        .map(|a| json!({"type":"image_url","image_url":{"url":a.data_uri()}}))
                        .collect::<Vec<_>>());
                }
                ImageFamily::OpenAi => {
                    let mut fields = vec![
                        ("model", r.model.clone()),
                        ("prompt", image.prompt.clone()),
                        ("n", image.count.to_string()),
                    ];
                    if let Some(size) = &image.size {
                        fields.push(("size", size.clone()));
                    }
                    let name = "image[]";
                    let files: Vec<_> = image.attachments.iter().map(|a| (name, a)).collect();
                    media_body = Some(super::attachments::multipart(&fields, &files)?);
                }
                ImageFamily::WorkersAi | ImageFamily::CloudflareGateway => {}
                _ => bail!(ProtocolPhrase("msg.0100a9984eb62435")),
            }
        }
    }
    let path = if let Operation::Image(image) = &r.operation {
        if !image.attachments.is_empty()
            && matches!(
                image.family,
                ImageFamily::OpenAi | ImageFamily::Meta | ImageFamily::Xai
            )
        {
            "images/edits".into()
        } else {
            path
        }
    } else {
        path
    };
    Ok(EncodedRequest {
        relative_path: path,
        body,
        headers: if matches!(&r.operation,Operation::Image(image) if matches!(image.family,ImageFamily::NvidiaGenai|ImageFamily::NvidiaKontext))
        {
            vec![("accept".into(), "application/json".into())]
        } else {
            Vec::new()
        },
        streaming: false,
        media_body,
    })
}
fn probability(v: &Value) -> Result<f64> {
    let n = v
        .as_f64()
        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.b863b29950dae879")))?;
    ensure!(
        n.is_finite() && (0.0..=1.0).contains(&n),
        ProtocolPhrase("msg.633104fd03b0f5e9")
    );
    Ok(n)
}
fn probs(v: &Value) -> Result<BTreeMap<String, f64>> {
    if let Some(map) = v.as_object() {
        return map
            .iter()
            .map(|(k, v)| Ok((k.clone(), probability(v)?)))
            .collect();
    }
    let mut out = BTreeMap::new();
    for value in v
        .as_array()
        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.95e91693094fc94d")))?
    {
        let key = value
            .get("label")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                value["value"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value["value"].to_string())
            });
        ensure!(
            out.insert(key, probability(&value["probability"])?)
                .is_none(),
            ProtocolPhrase("msg.53f8a88a10ab79b6")
        );
    }
    Ok(out)
}
fn answer(v: &Value) -> Result<DecisionAnswer> {
    let kind = string(v, "type")?;
    let allowed: &[&str] = match kind {
        "predicate" => &["type", "name", "probability"],
        "noul" => &["type", "noul"],
        "choice" => &["type", "name", "choice", "probabilities", "confidence"],
        "score" => &["type", "name", "score", "probabilities", "confidence"],
        "refusal" => &["type", "name", "message"],
        _ => bail!(ProtocolPhrase("msg.3d2f10f2c499ae6b")),
    };
    ensure!(
        v.as_object()
            .is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str()))),
        ProtocolPhrase("msg.11d3549d7d5ff516")
    );
    Ok(match kind {
        "predicate" => DecisionAnswer::Predicate {
            probability: probability(&v["probability"])?,
        },
        "noul" => DecisionAnswer::Predicate {
            probability: probability(&v["noul"])?,
        },
        "choice" => DecisionAnswer::Choice {
            choice: serde_json::from_value(v["choice"].clone())
                .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.b7c8555717ca51fe")))?,
            confidence: probability(&v["confidence"])?,
            probabilities: probs(&v["probabilities"])?,
        },
        "score" => {
            let score = v["score"]
                .as_f64()
                .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.b5f9879323c84aec")))?;
            ensure!(score.is_finite(), ProtocolPhrase("msg.1f7ac682efdaa8e6"));
            DecisionAnswer::Score {
                score,
                confidence: probability(&v["confidence"])?,
                probabilities: probs(&v["probabilities"])?,
            }
        }
        "refusal" => DecisionAnswer::Refusal,
        _ => unreachable!(),
    })
}
pub(super) fn decode(
    protocol: &Protocol,
    kind: OperationKind,
    value: &Value,
) -> Result<DecodedResponse> {
    if kind == OperationKind::Image {
        return Ok(DecodedResponse::Images(images(value)?));
    }
    ensure!(
        kind == OperationKind::Decision
            && matches!(
                protocol,
                Protocol::Decisions
                    | Protocol::GeminiDecisions
                    | Protocol::Systemone
                    | Protocol::WorkersAiRun
            ),
        "Invalid decision protocol"
    );
    let v = if matches!(protocol, Protocol::WorkersAiRun) {
        let result = &value["result"];
        if result.get("state").is_some() {
            ensure!(
                result["state"] == "Completed",
                ProtocolPhrase("msg.6049b9d83d13e799")
            );
            &result["result"]
        } else {
            result
        }
    } else {
        value
    };
    let mut answers = BTreeMap::new();
    if matches!(protocol, Protocol::Decisions) {
        for value in array(v, "answers")? {
            ensure!(
                answers
                    .insert(string(value, "name")?.into(), answer(value)?)
                    .is_none(),
                ProtocolPhrase("msg.7e4cd0458cbdb0ba")
            );
        }
    } else {
        for (name, value) in v["answers"]
            .as_object()
            .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.891681bbd4013ba3")))?
        {
            answers.insert(name.clone(), answer(value)?);
        }
    }
    ensure!(
        !answers.is_empty() && answers.len() <= 64,
        ProtocolPhrase("msg.603a21cbb784b7fc")
    );
    Ok(DecodedResponse::Decision(DecisionResponse {
        answers,
        usage: usage(v),
    }))
}
pub(super) fn image(
    data: Option<&str>,
    remote: Option<&str>,
    mime: &str,
) -> Result<GeneratedImage> {
    ensure!(
        matches!(
            mime,
            "image/png" | "image/jpeg" | "image/webp" | "image/auto" | "image/svg+xml"
        ),
        ProtocolPhrase("msg.f507276fc56e8b9d")
    );
    match (data, remote) {
        (Some(data), None) => {
            ensure!(
                data.len() <= 24 * 1024 * 1024,
                ProtocolPhrase("msg.716f8cd47b7975dd")
            );
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.d6edc1395f73269e")))?;
            ensure!(
                !bytes.is_empty() && bytes.len() <= 16 * 1024 * 1024,
                ProtocolPhrase("msg.355a0dfdec5df773")
            );
            if mime == "image/svg+xml" {
                return super::render_svg(bytes);
            }
            let (_, _, mime) = super::validate_image_bytes(mime, &bytes, 16 * 1024 * 1024)?;
            Ok(GeneratedImage::Inline {
                mime: mime.into(),
                bytes,
            })
        }
        (None, Some(remote)) => {
            let url = url::Url::parse(remote)
                .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.f995ba9ebc51f4a5")))?;
            ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none(),
                ProtocolPhrase("msg.009d2d75c29f55df")
            );
            ensure!(
                public_artifact_host(&url),
                ProtocolPhrase("msg.622b72f7734dbe02")
            );
            Ok(GeneratedImage::Remote { url })
        }
        _ => bail!(ProtocolPhrase("msg.61f8ab5b15af416b")),
    }
}
fn images(v: &Value) -> Result<Vec<GeneratedImage>> {
    if let Some(state) = v.get("state") {
        ensure!(state == "Completed", ProtocolPhrase("msg.5a46e6e5480ed260"));
    }
    ensure!(
        v.pointer("/base_resp/status_code")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            == 0
            && v.get("success") != Some(&Value::Bool(false)),
        ProtocolPhrase("msg.1ff18a331054d74b")
    );
    let mut out = Vec::new();
    if let Some(data) = v.get("data").filter(|data| data.is_object()) {
        ensure!(
            v.pointer("/base_resp/status_code")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                == 0,
            ProtocolPhrase("msg.1ff18a331054d74b")
        );
        if let Some(values) = data.get("image_base64").and_then(Value::as_array) {
            for value in values {
                out.push(image(value.as_str(), None, "image/auto")?);
            }
        }
        if let Some(values) = data.get("image_urls").and_then(Value::as_array) {
            for value in values {
                out.push(image(None, value.as_str(), "image/png")?);
            }
        }
    } else if let Some(data) = v.get("data").and_then(Value::as_array) {
        for part in data {
            out.push(image(
                part["b64_json"].as_str(),
                part["url"].as_str(),
                v["output_format"]
                    .as_str()
                    .map(|format| match format {
                        "jpeg" => "image/jpeg",
                        "webp" => "image/webp",
                        "svg" => "image/svg+xml",
                        _ => "image/png",
                    })
                    .unwrap_or("image/auto"),
            )?);
        }
    } else if let Some(outputs) = v.get("outputs").and_then(Value::as_array) {
        ensure!(
            v["status"] == "completed",
            ProtocolPhrase("msg.d011867a184613ff")
        );
        for part in outputs {
            match part["type"].as_str() {
                Some("image") => out.push(image(
                    part["data"].as_str(),
                    part["uri"].as_str(),
                    part["mime_type"]
                        .as_str()
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.1edcefde4dc85c93")))?,
                )?),
                Some("text" | "thought") => {}
                _ => bail!(ProtocolPhrase("msg.60025a08d0fe503d")),
            }
        }
    } else if let Some(predictions) = v.get("predictions").and_then(Value::as_array) {
        for prediction in predictions {
            ensure!(
                prediction
                    .get("raiFilteredReason")
                    .is_none_or(|value| value.is_null() || value.as_str() == Some("")),
                ProtocolPhrase("msg.a59c0ae99ef77ac3")
            );
            let mime = prediction
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("image/png");
            out.push(image(
                prediction["bytesBase64Encoded"].as_str(),
                prediction["gcsUri"].as_str(),
                mime,
            )?);
        }
    } else if let Some(candidates) = v.get("candidates").and_then(Value::as_array) {
        ensure!(
            candidates.len() == 1,
            ProtocolPhrase("msg.d2dc328acc058a47")
        );
        for c in candidates {
            ensure!(
                c["content"]["role"] == "model",
                ProtocolPhrase("msg.f5dfdabf81301294")
            );
            ensure!(
                c["finishReason"] == "STOP",
                ProtocolPhrase("msg.8bae4f7db5511f00")
            );
            for part in array(&c["content"], "parts")? {
                if let Some(data) = part.get("inlineData").or_else(|| part.get("inline_data")) {
                    out.push(image(
                        data["data"].as_str(),
                        None,
                        data.get("mimeType")
                            .or_else(|| data.get("mime_type"))
                            .and_then(Value::as_str)
                            .ok_or_else(|| {
                                anyhow::anyhow!(ProtocolPhrase("msg.1edcefde4dc85c93"))
                            })?,
                    )?);
                } else {
                    ensure!(
                        part.get("text").is_some(),
                        ProtocolPhrase("msg.fe8f004d3af33910")
                    );
                }
            }
        }
    } else if let Some(choices) = v.pointer("/output/choices").and_then(Value::as_array) {
        for c in choices {
            for part in array(&c["message"], "content")? {
                out.push(image(None, part["image"].as_str(), "image/png")?);
            }
        }
    } else if let Some(choices) = v.get("choices").and_then(Value::as_array) {
        ensure!(
            choices.len() == 1
                && choices[0]["finish_reason"] == "stop"
                && choices[0]["message"]["role"] == "assistant",
            ProtocolPhrase("msg.e239851af9b43a4b")
        );
        for part in array(&choices[0]["message"], "images")? {
            let url = part
                .pointer("/image_url/url")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.fb848e1e65ecaaca")))?;
            if let Some(uri) = url.strip_prefix("data:") {
                let (mime, encoded) = uri
                    .split_once(";base64,")
                    .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.3581d9fb164a77a1")))?;
                ensure!(
                    matches!(mime, "image/png" | "image/jpeg" | "image/webp"),
                    ProtocolPhrase("msg.f507276fc56e8b9d")
                );
                out.push(image(Some(encoded), None, mime)?);
            } else {
                out.push(image(None, Some(url), "image/png")?);
            }
        }
    } else if let Some(result) = v.get("result") {
        if let Some(values) = result
            .get("images")
            .or_else(|| result.get("urls"))
            .and_then(Value::as_array)
        {
            ensure!(
                v.get("status").is_none_or(|value| value == "completed"),
                ProtocolPhrase("msg.2bbb0129cf8caa53")
            );
            for value in values {
                out.push(image(None, value.as_str(), "image/auto")?);
            }
        } else if let Some(data) = result.get("image").and_then(Value::as_str) {
            if data.starts_with("https://") {
                out.push(image(None, Some(data), "image/auto")?);
            } else if let Some(uri) = data.strip_prefix("data:") {
                let (mime, encoded) = uri
                    .split_once(";base64,")
                    .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.3581d9fb164a77a1")))?;
                out.push(image(Some(encoded), None, mime)?);
            } else {
                out.push(image(Some(data), None, "image/auto")?);
            }
        } else {
            out.push(image(
                None,
                result.get("url").and_then(Value::as_str),
                "image/png",
            )?);
        }
    } else {
        bail!(ProtocolPhrase("msg.2ee47a8a587cb6da"));
    }
    ensure!(
        !out.is_empty() && out.len() <= 8,
        ProtocolPhrase("msg.f76708395882960f")
    );
    let total = out
        .iter()
        .map(|v| match v {
            GeneratedImage::Inline { bytes, .. } => bytes.len(),
            GeneratedImage::Svg {
                svg, preview_png, ..
            } => svg.len() + preview_png.len(),
            _ => 0,
        })
        .sum::<usize>();
    ensure!(
        total <= 24 * 1024 * 1024,
        ProtocolPhrase("msg.0d2c7a1b49fc187b")
    );
    Ok(out)
}

fn public_artifact_host(url: &url::Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_matches(['[', ']']);
    if host.eq_ignore_ascii_case("localhost")
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return false;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => public_v4(ip),
        Ok(std::net::IpAddr::V6(ip)) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                public_v4(v4)
            } else {
                !ip.is_loopback()
                    && !ip.is_unspecified()
                    && !ip.is_multicast()
                    && !ip.is_unique_local()
                    && !ip.is_unicast_link_local()
                    && !(ip.segments()[0] == 0x2001 && ip.segments()[1] == 0xdb8)
            }
        }
        Err(_) => true,
    }
}
fn public_v4(ip: std::net::Ipv4Addr) -> bool {
    let n = u32::from(ip);
    n >> 24 != 0
        && !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_broadcast()
        && !ip.is_documentation()
        && !ip.is_unspecified()
        && !ip.is_multicast()
        && (n & 0xffc00000) != 0x64400000
        && (n & 0xfffe0000) != 0xc6120000
        && (n & 0xf0000000) != 0xf0000000
}

fn pixel_size(size: &str) -> Result<(u32, u32)> {
    let (w, h) = size
        .split_once('x')
        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.64262692670a742a")))?;
    let w: u32 = w
        .parse()
        .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.919e6689950f1af1")))?;
    let h: u32 = h
        .parse()
        .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.0c5357635e7fd9db")))?;
    ensure!(
        w > 0 && h > 0 && w <= 8192 && h <= 8192,
        ProtocolPhrase("msg.5886a7db6340c828")
    );
    Ok((w, h))
}

pub(super) fn image_protocol_matches(family: ImageFamily, protocol: &Protocol) -> bool {
    match family {
        ImageFamily::Gemini => matches!(protocol, Protocol::GenerateContent | Protocol::Images),
        ImageFamily::GeminiInteractions => matches!(protocol, Protocol::Interactions),
        ImageFamily::WorkersAi => matches!(protocol, Protocol::WorkersAiRun | Protocol::Images),
        ImageFamily::CloudflareGateway => matches!(protocol, Protocol::WorkersAiRun),
        ImageFamily::Chat => matches!(protocol, Protocol::ChatCompletions),
        _ => matches!(protocol, Protocol::Images),
    }
}


