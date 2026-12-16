use super::*;
use crate::ai_failure::InferenceFailure;
use std::collections::BTreeMap;
pub struct StreamDecoder {
    protocol: Protocol,
    bytes: Vec<u8>,
    failed: bool,
}
#[cfg_attr(not(test), allow(dead_code))]
impl StreamDecoder {
    pub fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            bytes: Vec::new(),
            failed: false,
        }
    }
    pub fn push(&mut self, chunk: &[u8]) -> Result<()> {
        ensure!(!self.failed, ProtocolPhrase("msg.43b5c45bd7753779"));
        if chunk.len() > MAX_ENVELOPE_BYTES.saturating_sub(self.bytes.len()) {
            self.failed = true;
            self.bytes.clear();
            bail!(ProtocolPhrase("msg.24090d24a628838f"));
        }
        self.bytes.extend_from_slice(chunk);
        Ok(())
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn finish(self) -> Result<ProviderResponse> {
        self.finish_recording(|_| {})
    }

    pub fn finish_recording(
        self,
        record: impl FnOnce(Option<Usage>),
    ) -> Result<ProviderResponse> {
        ensure!(!self.failed, ProtocolPhrase("msg.c507727937a69e54"));
        let (events, complete_frame) = if matches!(self.protocol, Protocol::Converse) {
            (bedrock_events(&self.bytes)?, true)
        } else {
            sse_events(&self.bytes)?
        };
        let mut usage = None;
        let mut result = finalize(&self.protocol, &events, &mut usage);
        if result.is_ok() && !complete_frame {
            result = Err(InferenceFailure::PartialStream.into());
        }
        if result.as_ref().err().and_then(InferenceFailure::from_error)
            == Some(InferenceFailure::PartialStream)
        {
            usage.get_or_insert_default().partial = true;
        }
        record(usage);
        result
    }
}
fn sse_events(bytes: &[u8]) -> Result<(Vec<(String, Value)>, bool)> {
    let text = std::str::from_utf8(bytes)
        .context(ProtocolPhrase("msg.0e436c76d57eb2e9"))?
        .replace("\r\n", "\n");
    let mut complete_frame = text.ends_with("\n\n");
    let (prefix, tail) = match text.rsplit_once("\n\n") {
        Some((prefix, tail)) => (prefix, tail),
        None => ("", text.as_str()),
    };
    let mut frames: Vec<&str> = prefix.split("\n\n").filter(|f| !f.is_empty()).collect();
    if !complete_frame && !tail.is_empty() && tail.ends_with('\n') {
        let non_comment: Vec<&str> = tail
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with(':'))
            .collect();
        if non_comment.is_empty() {
            complete_frame = true;
        } else {
            let terminal = non_comment.iter().any(|line| {
                let trimmed = line.trim();
                trimmed == "data: [DONE]"
                    || trimmed == "data:[DONE]"
                    || trimmed == "event: message_stop"
                    || trimmed == "event: response.completed"
                    || trimmed == "event: interaction.completed"
                    || trimmed == "event: message-end"
                    || (trimmed.starts_with("data:")
                        && (trimmed.contains("\"message_stop\"")
                            || trimmed.contains("\"response.completed\"")
                            || trimmed.contains("\"interaction.completed\"")
                            || trimmed.contains("\"message-end\"")))
            });
            if terminal {
                frames.push(tail.trim_end_matches('\n'));
                complete_frame = true;
            }
        }
    }
    let mut out = Vec::new();
    for frame in frames {
        ensure!(out.len() < 16384, ProtocolPhrase("msg.ace79620e17a0d69"));
        let mut data = Vec::new();
        let mut event = String::new();
        for line in frame.lines() {
            if line.starts_with(':') {
                continue;
            }
            if let Some(v) = line.strip_prefix("data:") {
                data.push(v.strip_prefix(' ').unwrap_or(v));
            } else if let Some(v) = line.strip_prefix("event:") {
                event = v.trim().into();
            } else if !(line.starts_with("id:") || line.starts_with("retry:")) {
                bail!(ProtocolPhrase("msg.46858e4099627492"));
            }
        }
        if data.is_empty() {
            continue;
        }
        let data = data.join("\n");
        if data == "[DONE]" {
            out.push(("done".into(), Value::Null));
            continue;
        }
        let value: Value = serde_json::from_str(&data)
            .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.94c9ca001bc9be6a")))?;
        reject_actions(&value)?;
        InferenceFailure::check_reason(value["error"]["code"].as_str())?;
        InferenceFailure::check_reason(value["error"]["type"].as_str())?;
        ensure!(
            value.get("error").is_none_or(Value::is_null),
            ProtocolPhrase("msg.c0370d521b574d23")
        );
        if event.is_empty() {
            event = value
                .get("type")
                .or_else(|| value.get("event_type"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .into();
        }
        out.push((event, value));
    }
    Ok((out, complete_frame))
}
fn finalize(
    protocol: &Protocol,
    events: &[(String, Value)],
    usage_so_far: &mut Option<Usage>,
) -> Result<ProviderResponse> {
    let mut final_response = None;
    let mut text = String::new();
    let mut done = false;
    let mut stopped = false;
    let mut started = false;
    let mut blocks: BTreeMap<u64, String> = BTreeMap::new();
    let mut block_kind: BTreeMap<u64, String> = BTreeMap::new();
    for (event, v) in events {
        ensure!(!done, ProtocolPhrase("msg.3764dc5b4f753da3"));
        match protocol {
            Protocol::ChatCompletions => {
                if event == "done" {
                    ensure!(stopped, InferenceFailure::PartialStream);
                    done = true;
                    continue;
                }
                let choices = array(v, "choices")?;
                if choices.is_empty() {
                    merge_usage(usage_so_far, usage(v));
                    continue;
                }
                ensure!(
                    !stopped
                        && choices.len() == 1
                        && choices[0]["index"].as_u64().unwrap_or(0) == 0,
                    ProtocolPhrase("msg.c6d00ec8e290c4cd")
                );
                let delta = &choices[0]["delta"];
                merge_usage(usage_so_far, usage(v));
                ensure!(delta.get("refusal").is_none_or(Value::is_null), InferenceFailure::Refused);
                if let Some(role) = delta.get("role").filter(|v| !v.is_null()) {
                    ensure!(role == "assistant", ProtocolPhrase("msg.fafa2d60479452d8"));
                    started = true;
                }
                if let Some(content) = delta.get("content").filter(|v| !v.is_null()) {
                    text.push_str(
                        content.as_str().ok_or_else(|| {
                            anyhow::anyhow!(ProtocolPhrase("msg.91572d4763619bee"))
                        })?,
                    );
                    started = true;
                }
                if let Some(reason) = choices[0].get("finish_reason").filter(|v| !v.is_null()) {
                    InferenceFailure::check_reason(reason.as_str())?;
                    ensure!(
                        matches!(
                            reason.as_str(),
                            Some("stop" | "stop_sequence" | "end_turn" | "eos")
                        ),
                        ProtocolPhrase("msg.f8d0fbee541ebedb")
                    );
                    stopped = true;
                }
            }
            Protocol::Responses => {
                if event == "response.completed" {
                    ensure!(!stopped, ProtocolPhrase("msg.4c5a59d62e6f4be4"));
                    merge_usage(usage_so_far, usage(&v["response"]));
                    final_response = Some(chat::decode(protocol, &v["response"])?);
                    done = true;
                    continue;
                }
                if event == "response.incomplete" || event == "response.failed" {
                    let response = &v["response"];
                    merge_usage(usage_so_far, usage(response));
                    InferenceFailure::check_reason(response["incomplete_details"]["reason"].as_str())?;
                    InferenceFailure::check_reason(response["error"]["code"].as_str())?;
                }
                ensure!(!event.starts_with("response.refusal."), InferenceFailure::Refused);
                ensure!(
                    !matches!(
                        event.as_str(),
                        "error" | "response.failed" | "response.incomplete"
                    ),
                    ProtocolPhrase("msg.abd21f4b6f6d465e")
                );
                ensure!(
                    event.starts_with("response.")
                        && !event.contains("function")
                        && !event.contains("tool")
                        && !event.contains("computer")
                        && !event.contains("code_interpreter")
                        && !event.contains("web_search"),
                    ProtocolPhrase("msg.272c78c10928802e")
                );
                if let Some(item) = v.get("item") {
                    if let Some(kind) = item.get("type").and_then(Value::as_str) {
                        ensure!(
                            matches!(kind, "message" | "reasoning"),
                            ProtocolPhrase("msg.9f2764fd87003e54")
                        );
                    }
                }
            }
            Protocol::Messages => match event.as_str() {
                "message_start" => {
                    ensure!(
                        !started && v["message"]["role"] == "assistant",
                        ProtocolPhrase("msg.0070ffc7228c410f")
                    );
                    started = true;
                    *usage_so_far = usage(&v["message"]);
                }
                "content_block_start" => {
                    let index = v["index"]
                        .as_u64()
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.d0e314e28da3f11f")))?;
                    let kind = string(&v["content_block"], "type")?;
                    ensure!(
                        matches!(kind, "text" | "thinking" | "redacted_thinking")
                            && !block_kind.contains_key(&index),
                        ProtocolPhrase("msg.ba09313819709b40")
                    );
                    block_kind.insert(index, kind.into());
                    blocks.insert(
                        index,
                        v["content_block"]["text"].as_str().unwrap_or("").into(),
                    );
                }
                "content_block_delta" => {
                    let index = v["index"]
                        .as_u64()
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.d0e314e28da3f11f")))?;
                    let kind = block_kind
                        .get(&index)
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.bdb7b0c2bd02cdd6")))?;
                    match string(&v["delta"], "type")? {
                        "text_delta" => {
                            ensure!(kind == "text", ProtocolPhrase("msg.a846e156e40f341c"));
                            blocks
                                .get_mut(&index)
                                .unwrap()
                                .push_str(string(&v["delta"], "text")?);
                        }
                        "thinking_delta" | "signature_delta" => {
                            ensure!(kind == "thinking", ProtocolPhrase("msg.958fd1372a21cc29"))
                        }
                        _ => bail!(ProtocolPhrase("msg.afb56ee28fce6981")),
                    }
                }
                "message_delta" => {
                    merge_usage(usage_so_far, usage(v));
                    InferenceFailure::check_reason(v["delta"]["stop_reason"].as_str())?;
                    ensure!(
                        matches!(
                            v["delta"]["stop_reason"].as_str(),
                            Some("end_turn" | "stop_sequence")
                        ),
                        ProtocolPhrase("msg.acc5ce891c40a5f5")
                    );
                    stopped = true;
                }
                "message_stop" => {
                    ensure!(started && stopped, InferenceFailure::PartialStream);
                    done = true;
                }
                "content_block_stop" | "ping" => {}
                _ => bail!(ProtocolPhrase("msg.c1d3cfd928adb52c")),
            },
            Protocol::GenerateContent => {
                ensure!(!stopped, ProtocolPhrase("msg.7bdedc7ba69bc83e"));
                ensure!(
                    v.pointer("/promptFeedback/blockReason").is_none(),
                    InferenceFailure::Refused
                );
                let candidates = array(v, "candidates")?;
                ensure!(
                    candidates.len() == 1,
                    ProtocolPhrase("msg.d40f2e5ec842feb9")
                );
                let c = &candidates[0];
                merge_usage(usage_so_far, usage(v));
                InferenceFailure::check_reason(c["finishReason"].as_str())?;
                if let Some(role) = c["content"].get("role") {
                    ensure!(role == "model", ProtocolPhrase("msg.98be9040bdb04fa7"));
                    started = true;
                }
                if let Some(parts) = c["content"]["parts"].as_array() {
                    for part in parts {
                        ensure!(
                            part.as_object()
                                .is_some_and(|o| o.keys().all(|key| matches!(
                                    key.as_str(),
                                    "text" | "thought" | "thoughtSignature" | "thoughtSummary"
                                ))),
                            ProtocolPhrase("msg.96cdf8ed954420e1")
                        );
                        if part["thought"] != true {
                            if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                                text.push_str(chunk);
                            }
                        }
                    }
                }
                if let Some(reason) = c.get("finishReason").filter(|v| !v.is_null()) {
                    ensure!(reason == "STOP", ProtocolPhrase("msg.5ec5182f693195f2"));
                    stopped = true;
                }
            }
            Protocol::CohereChat => match event.as_str() {
                "message-start" => {
                    ensure!(!started, ProtocolPhrase("msg.80d433dbbddb8aa8"));
                    started = true;
                }
                "content-start" | "content-delta" => {
                    if let Some(value) = v["delta"]["message"]["content"]["text"].as_str() {
                        text.push_str(value);
                    }
                }
                "content-end" => {}
                "message-end" => {
                    *usage_so_far = usage(&v["delta"]);
                    InferenceFailure::check_reason(v["delta"]["finish_reason"].as_str())?;
                    ensure!(
                        started
                            && matches!(
                                v["delta"]["finish_reason"].as_str(),
                                Some("COMPLETE" | "STOP_SEQUENCE")
                            ),
                        ProtocolPhrase("msg.bdad527330e69a82")
                    );
                    done = true;
                }
                _ => bail!(ProtocolPhrase("msg.d584ae26e48f55d7")),
            },
            Protocol::Interactions => match event.as_str() {
                "interaction.created" => {
                    ensure!(!started, ProtocolPhrase("msg.96a9a0608a6df353"));
                    started = true;
                }
                "step.start" => {
                    let index = v["index"]
                        .as_u64()
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.a18bb2127f3d263d")))?;
                    let kind = string(&v["step"], "type")?;
                    ensure!(
                        matches!(kind, "model_output" | "text" | "thought")
                            && !block_kind.contains_key(&index),
                        ProtocolPhrase("msg.98b1e56f0fc2f6db")
                    );
                    block_kind.insert(index, kind.into());
                    let mut initial = String::new();
                    if let Some(content) = v["step"]["content"].as_array() {
                        for part in content {
                            ensure!(
                                part["type"] == "text",
                                ProtocolPhrase("msg.ccd0c120ff026309")
                            );
                            initial.push_str(string(part, "text")?);
                        }
                    }
                    blocks.insert(index, initial);
                }
                "step.delta" => {
                    let index = v["index"]
                        .as_u64()
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.a18bb2127f3d263d")))?;
                    let kind = block_kind
                        .get(&index)
                        .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.5f9cea8d1253d533")))?;
                    match string(&v["delta"], "type")? {
                        "text" => {
                            ensure!(kind != "thought", ProtocolPhrase("msg.bae13ea0303b7680"));
                            blocks
                                .get_mut(&index)
                                .unwrap()
                                .push_str(string(&v["delta"], "text")?);
                        }
                        "thought_signature" | "thought_summary" => {
                            ensure!(kind == "thought", ProtocolPhrase("msg.83bdb8766ac24b76"))
                        }
                        _ => bail!(ProtocolPhrase("msg.54f79a36ffe394cb")),
                    }
                }
                "step.stop" => {}
                "interaction.status_update" => ensure!(
                    !matches!(
                        v["status"].as_str(),
                        Some("failed" | "cancelled" | "requires_action")
                    ),
                    ProtocolPhrase("msg.562b3be6b813e78d")
                ),
                "interaction.completed" => {
                    ensure!(
                        started && v["interaction"]["status"] == "completed",
                        ProtocolPhrase("msg.2aa3f6b5c59b7671")
                    );
                    done = true;
                    *usage_so_far = usage(&v["interaction"]);
                }
                _ => bail!(ProtocolPhrase("msg.fa10ce92d504dedc")),
            },
            Protocol::Converse => match event.as_str() {
                "messageStart" => {
                    ensure!(
                        !started && v["role"] == "assistant",
                        ProtocolPhrase("msg.7791a2c7f225072e")
                    );
                    started = true;
                }
                "contentBlockDelta" => {
                    let Some(obj) = v["delta"].as_object() else {
                        bail!(ProtocolPhrase("msg.a34b41c3c9709cd5"));
                    };
                    if obj.len() == 1 && obj.contains_key("reasoningContent") {
                        continue;
                    }
                    ensure!(
                        obj.len() == 1 && obj.contains_key("text"),
                        ProtocolPhrase("msg.a34b41c3c9709cd5")
                    );
                    text.push_str(string(&v["delta"], "text")?);
                }
                "contentBlockStart" => ensure!(
                    v["start"].as_object().is_some_and(|o| o.is_empty()
                        || (o.len() == 1 && o.contains_key("reasoningContent"))),
                    ProtocolPhrase("msg.45bc1c037f26fa59")
                ),
                "contentBlockStop" => {}
                "messageStop" => {
                    InferenceFailure::check_reason(v["stopReason"].as_str())?;
                    ensure!(
                        started
                            && matches!(
                                v["stopReason"].as_str(),
                                Some("end_turn" | "stop_sequence")
                            ),
                        ProtocolPhrase("msg.eab296048503e98f")
                    );
                    stopped = true;
                }
                "metadata" => {
                    ensure!(stopped, ProtocolPhrase("msg.62604ef1aad68939"));
                    done = true;
                    *usage_so_far = usage(v);
                }
                _ => bail!(ProtocolPhrase("msg.89b867201f694a9a")),
            },
            _ => bail!(ProtocolPhrase("msg.a4a84668980f6e0e")),
        }
        ensure!(
            text.len() <= MAX_FINAL_TEXT_BYTES
                && blocks.values().map(String::len).sum::<usize>() <= MAX_FINAL_TEXT_BYTES,
            ProtocolPhrase("msg.d51b1631384dc66c")
        );
    }
    if matches!(protocol, Protocol::GenerateContent) {
        done = stopped && started;
    }
    ensure!(done, InferenceFailure::PartialStream);
    if matches!(protocol, Protocol::ChatCompletions) {
        ensure!(started, ProtocolPhrase("msg.9a3971745a809fb5"));
    }
    if let Some(response) = final_response {
        return Ok(response);
    }
    if matches!(protocol, Protocol::Messages | Protocol::Interactions) {
        for (index, value) in blocks {
            if block_kind[&index] != "thought"
                && block_kind[&index] != "thinking"
                && block_kind[&index] != "redacted_thinking"
            {
                text.push_str(&value);
            }
        }
    }
    final_text(text, *usage_so_far)
}
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
        }
    }
    !crc
}
fn bedrock_events(bytes: &[u8]) -> Result<Vec<(String, Value)>> {
    let mut offset = 0;
    let mut out = Vec::new();
    while offset < bytes.len() {
        ensure!(
            bytes.len() - offset >= 16,
            ProtocolPhrase("msg.b83cd0c7d38a8e00")
        );
        let frame = &bytes[offset..];
        let length = u32::from_be_bytes(frame[..4].try_into()?) as usize;
        let hlen = u32::from_be_bytes(frame[4..8].try_into()?) as usize;
        ensure!(
            length >= 16 && length <= frame.len() && hlen <= length - 16,
            ProtocolPhrase("msg.db462365559fdbed")
        );
        let frame = &frame[..length];
        ensure!(
            crc32(&frame[..8]) == u32::from_be_bytes(frame[8..12].try_into()?)
                && crc32(&frame[..length - 4])
                    == u32::from_be_bytes(frame[length - 4..].try_into()?),
            ProtocolPhrase("msg.86196e07b0207fa1")
        );
        let mut headers = BTreeMap::new();
        let mut cursor = 12;
        while cursor < 12 + hlen {
            let n = frame[cursor] as usize;
            cursor += 1;
            ensure!(
                cursor + n + 1 <= 12 + hlen,
                ProtocolPhrase("msg.e0411e5b3a366113")
            );
            let key = std::str::from_utf8(&frame[cursor..cursor + n])?;
            cursor += n;
            let kind = frame[cursor];
            cursor += 1;
            let size = match kind {
                0 | 1 => 0,
                2 => 1,
                3 => 2,
                4 => 4,
                5 | 8 => 8,
                9 => 16,
                6 | 7 => {
                    ensure!(
                        cursor + 2 <= 12 + hlen,
                        ProtocolPhrase("msg.edde268c9fa856f4")
                    );
                    let size = u16::from_be_bytes(frame[cursor..cursor + 2].try_into()?) as usize;
                    cursor += 2;
                    size
                }
                _ => bail!(ProtocolPhrase("msg.1aadf053f06b583d")),
            };
            ensure!(
                cursor + size <= 12 + hlen,
                ProtocolPhrase("msg.9f54b171d7bbd6cd")
            );
            if kind == 7 {
                ensure!(
                    headers
                        .insert(
                            key.to_owned(),
                            std::str::from_utf8(&frame[cursor..cursor + size])?.to_owned()
                        )
                        .is_none(),
                    ProtocolPhrase("msg.2956cf63c98ce364")
                );
            }
            cursor += size;
        }
        if headers.get(":message-type").is_some_and(|v| v == "exception") {
            InferenceFailure::check_reason(headers.get(":exception-type").map(String::as_str))?;
            bail!(ProtocolPhrase("msg.de15aa5908fb6397"));
        }
        ensure!(
            headers.get(":message-type").is_some_and(|v| v == "event"),
            ProtocolPhrase("msg.de15aa5908fb6397")
        );
        let event = headers
            .remove(":event-type")
            .ok_or_else(|| anyhow::anyhow!(ProtocolPhrase("msg.1e52b54b502ce13f")))?;
        let value: Value = serde_json::from_slice(&frame[12 + hlen..length - 4])
            .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.dda0780e29c69886")))?;
        reject_actions(&value)?;
        out.push((event, value));
        ensure!(out.len() < 16384, ProtocolPhrase("msg.8c5a89857cbf1a12"));
        offset += length;
    }
    Ok(out)
}


