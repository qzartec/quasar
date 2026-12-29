use super::*;
use crate::ai_failure::InferenceFailure;
use std::collections::BTreeMap;
pub struct StreamDecoder {
    protocol: Protocol,
    total_bytes: usize,
    utf8_carry: Vec<u8>,
    text_buf: String,
    pending_cr: bool,
    binary_buf: Vec<u8>,
    events: Vec<(String, Value)>,
    failed: bool,
}
impl StreamDecoder {
    pub fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            total_bytes: 0,
            utf8_carry: Vec::with_capacity(4),
            text_buf: String::new(),
            pending_cr: false,
            binary_buf: Vec::new(),
            events: Vec::new(),
            failed: false,
        }
    }
    pub fn push(&mut self, chunk: &[u8]) -> Result<()> {
        ensure!(!self.failed, ProtocolPhrase("msg.43b5c45bd7753779"));
        if chunk.len() > MAX_ENVELOPE_BYTES.saturating_sub(self.total_bytes) {
            self.failed = true;
            self.utf8_carry.clear();
            self.text_buf.clear();
            self.binary_buf.clear();
            self.events.clear();
            bail!(ProtocolPhrase("msg.24090d24a628838f"));
        }
        self.total_bytes += chunk.len();
        if matches!(self.protocol, Protocol::Converse) {
            self.binary_buf.extend_from_slice(chunk);
            if let Err(err) = self.drain_bedrock_frames() {
                self.failed = true;
                return Err(err);
            }
            return Ok(());
        }
        if let Err(err) = self.push_sse_utf8(chunk) {
            self.failed = true;
            return Err(err);
        }
        if let Err(err) = self.drain_sse_frames() {
            self.failed = true;
            return Err(err);
        }
        Ok(())
    }

    fn append_normalized_text(&mut self, slice: &str) {
        for ch in slice.chars() {
            if self.pending_cr {
                self.pending_cr = false;
                if ch == '\n' {
                    self.text_buf.push('\n');
                    continue;
                }
                self.text_buf.push('\r');
            }
            if ch == '\r' {
                self.pending_cr = true;
            } else {
                self.text_buf.push(ch);
            }
        }
    }

    fn push_sse_utf8(&mut self, chunk: &[u8]) -> Result<()> {
        if chunk.is_empty() {
            return Ok(());
        }
        let mut combined = Vec::new();
        let slice = if self.utf8_carry.is_empty() {
            chunk
        } else {
            combined.reserve(self.utf8_carry.len() + chunk.len());
            combined.extend_from_slice(&self.utf8_carry);
            combined.extend_from_slice(chunk);
            self.utf8_carry.clear();
            combined.as_slice()
        };
        match std::str::from_utf8(slice) {
            Ok(valid) => {
                self.append_normalized_text(valid);
                Ok(())
            }
            Err(err) => {
                let valid_up_to = err.valid_up_to();
                if valid_up_to > 0 {
                    if let Ok(valid) = std::str::from_utf8(&slice[..valid_up_to]) {
                        self.append_normalized_text(valid);
                    }
                }
                if err.error_len().is_none() {
                    self.utf8_carry.extend_from_slice(&slice[valid_up_to..]);
                    Ok(())
                } else {
                    bail!(ProtocolPhrase("msg.0e436c76d57eb2e9"));
                }
            }
        }
    }

    fn drain_sse_frames(&mut self) -> Result<()> {
        while let Some(pos) = self.text_buf.find("\n\n") {
            let frame = self.text_buf[..pos].to_owned();
            self.text_buf.drain(..pos + 2);
            if !frame.is_empty() {
                parse_sse_frame(&frame, &mut self.events, false)?;
            }
        }
        Ok(())
    }

    fn drain_bedrock_frames(&mut self) -> Result<()> {
        let mut offset = 0;
        while offset < self.binary_buf.len() {
            let remaining = &self.binary_buf[offset..];
            if remaining.len() < 12 {
                break;
            }
            let length = u32::from_be_bytes([
                remaining[0],
                remaining[1],
                remaining[2],
                remaining[3],
            ]) as usize;
            let hlen = u32::from_be_bytes([
                remaining[4],
                remaining[5],
                remaining[6],
                remaining[7],
            ]) as usize;
            let prelude_crc = u32::from_be_bytes([
                remaining[8],
                remaining[9],
                remaining[10],
                remaining[11],
            ]);
            ensure!(
                length >= 16 && length <= MAX_ENVELOPE_BYTES && hlen <= length - 16,
                ProtocolPhrase("msg.db462365559fdbed")
            );
            ensure!(
                crc32(&remaining[..8]) == prelude_crc,
                ProtocolPhrase("msg.86196e07b0207fa1")
            );
            if remaining.len() < length {
                break;
            }
            let event = parse_bedrock_frame(&remaining[..length], false)?;
            self.events.push(event);
            ensure!(self.events.len() < 16384, ProtocolPhrase("msg.8c5a89857cbf1a12"));
            offset += length;
        }
        if offset > 0 {
            self.binary_buf.drain(..offset);
        }
        Ok(())
    }

    pub fn partial_snapshot(&self) -> (String, Option<Usage>) {
        let mut usage = None;
        let text = collect_partial_text_and_usage(&self.protocol, &self.events, &mut usage);
        if !text.is_empty() || usage.is_some() || self.total_bytes > 0 {
            usage.get_or_insert_default().partial = true;
        }
        (text, usage)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn finish(self) -> Result<ProviderResponse> {
        self.finish_recording(|_| {})
    }

    pub fn finish_recording(
        mut self,
        record: impl FnOnce(Option<Usage>),
    ) -> Result<ProviderResponse> {
        ensure!(!self.failed, ProtocolPhrase("msg.c507727937a69e54"));
        let complete_frame = if matches!(self.protocol, Protocol::Converse) {
            self.drain_bedrock_frames()?;
            self.binary_buf.is_empty()
        } else {
            if self.pending_cr {
                self.pending_cr = false;
                self.text_buf.push('\r');
            }
            self.drain_sse_frames()?;
            if !self.utf8_carry.is_empty() {
                false
            } else if self.text_buf.is_empty() {
                true
            } else if self.text_buf.ends_with('\n') {
                let tail = self.text_buf.clone();
                let non_comment: Vec<&str> = tail
                    .lines()
                    .filter(|line| !line.is_empty() && !line.starts_with(':'))
                    .collect();
                if non_comment.is_empty() {
                    true
                } else if is_terminal_sse_tail(&non_comment) {
                    parse_sse_frame(tail.trim_end_matches('\n'), &mut self.events, false)?;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        let mut usage = None;
        let mut result = finalize(&self.protocol, &self.events, &mut usage);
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

fn is_terminal_sse_tail(non_comment: &[&str]) -> bool {
    non_comment.iter().any(|line| {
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
    })
}

fn parse_sse_frame(
    frame: &str,
    out: &mut Vec<(String, Value)>,
    check_actions: bool,
) -> Result<()> {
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
        return Ok(());
    }
    let data = data.join("\n");
    if data == "[DONE]" {
        out.push(("done".into(), Value::Null));
        return Ok(());
    }
    let value: Value = serde_json::from_str(&data)
        .map_err(|_| anyhow::anyhow!(ProtocolPhrase("msg.94c9ca001bc9be6a")))?;
    if check_actions {
        reject_actions(&value)?;
    }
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
    Ok(())
}

#[allow(dead_code)]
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
        } else if is_terminal_sse_tail(&non_comment) {
            frames.push(tail.trim_end_matches('\n'));
            complete_frame = true;
        }
    }
    let mut out = Vec::new();
    for frame in frames {
        parse_sse_frame(frame, &mut out, true)?;
    }
    Ok((out, complete_frame))
}

fn collect_partial_text_and_usage(
    protocol: &Protocol,
    events: &[(String, Value)],
    usage_so_far: &mut Option<Usage>,
) -> String {
    let mut text = String::new();
    let mut blocks: BTreeMap<u64, String> = BTreeMap::new();
    let mut block_kind: BTreeMap<u64, String> = BTreeMap::new();
    for (event, v) in events {
        match protocol {
            Protocol::ChatCompletions => {
                if event == "done" {
                    continue;
                }
                merge_usage(usage_so_far, usage(v));
                if let Some(content) = v
                    .get("choices")
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                    .and_then(|c| c.get("delta"))
                    .and_then(|d| d.get("content"))
                    .and_then(Value::as_str)
                {
                    text.push_str(content);
                }
            }
            Protocol::Responses => {
                if event == "response.output_text.delta" {
                    if let Some(delta) = v.get("delta").and_then(Value::as_str) {
                        text.push_str(delta);
                    }
                } else if matches!(
                    event.as_str(),
                    "response.completed" | "response.incomplete" | "response.failed"
                ) {
                    merge_usage(usage_so_far, usage(&v["response"]));
                }
            }
            Protocol::Messages => match event.as_str() {
                "message_start" => {
                    *usage_so_far = usage(&v["message"]);
                }
                "content_block_start" => {
                    if let (Some(index), Some(kind)) = (
                        v["index"].as_u64(),
                        v["content_block"]["type"].as_str(),
                    ) {
                        block_kind.insert(index, kind.into());
                        blocks.insert(
                            index,
                            v["content_block"]["text"].as_str().unwrap_or("").into(),
                        );
                    }
                }
                "content_block_delta" => {
                    if let (Some(index), Some("text_delta"), Some(chunk)) = (
                        v["index"].as_u64(),
                        v["delta"]["type"].as_str(),
                        v["delta"]["text"].as_str(),
                    ) {
                        blocks.entry(index).or_default().push_str(chunk);
                    }
                }
                "message_delta" => {
                    merge_usage(usage_so_far, usage(v));
                }
                _ => {}
            },
            Protocol::GenerateContent => {
                merge_usage(usage_so_far, usage(v));
                if let Some(parts) = v
                    .get("candidates")
                    .and_then(Value::as_array)
                    .and_then(|c| c.first())
                    .and_then(|c| c["content"]["parts"].as_array())
                {
                    for part in parts {
                        if part["thought"] != true {
                            if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                                text.push_str(chunk);
                            }
                        }
                    }
                }
            }
            Protocol::CohereChat => match event.as_str() {
                "content-start" | "content-delta" => {
                    if let Some(value) = v["delta"]["message"]["content"]["text"].as_str() {
                        text.push_str(value);
                    }
                }
                "message-end" => {
                    *usage_so_far = usage(&v["delta"]);
                }
                _ => {}
            },
            Protocol::Interactions => match event.as_str() {
                "step.start" => {
                    if let (Some(index), Some(kind)) =
                        (v["index"].as_u64(), v["step"]["type"].as_str())
                    {
                        block_kind.insert(index, kind.into());
                        let mut initial = String::new();
                        if let Some(content) = v["step"]["content"].as_array() {
                            for part in content {
                                if part["type"] == "text" {
                                    if let Some(chunk) = part["text"].as_str() {
                                        initial.push_str(chunk);
                                    }
                                }
                            }
                        }
                        blocks.insert(index, initial);
                    }
                }
                "step.delta" => {
                    if let (Some(index), Some("text"), Some(chunk)) = (
                        v["index"].as_u64(),
                        v["delta"]["type"].as_str(),
                        v["delta"]["text"].as_str(),
                    ) {
                        blocks.entry(index).or_default().push_str(chunk);
                    }
                }
                "interaction.completed" => {
                    *usage_so_far = usage(&v["interaction"]);
                }
                _ => {}
            },
            Protocol::Converse => match event.as_str() {
                "contentBlockDelta" => {
                    if let Some(chunk) = v["delta"]["text"].as_str() {
                        text.push_str(chunk);
                    }
                }
                "metadata" => {
                    *usage_so_far = usage(v);
                }
                _ => {}
            },
            _ => {}
        }
        if text.len() > MAX_FINAL_TEXT_BYTES {
            break;
        }
    }
    if matches!(protocol, Protocol::Messages | Protocol::Interactions) {
        for (index, value) in blocks {
            if !matches!(
                block_kind.get(&index).map(String::as_str),
                Some("thought" | "thinking" | "redacted_thinking")
            ) {
                text.push_str(&value);
            }
        }
    }
    text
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
        if !v.is_null() {
            reject_actions(v)?;
        }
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
                                .ok_or_else(|| {
                                    anyhow::anyhow!(ProtocolPhrase("msg.bdb7b0c2bd02cdd6"))
                                })?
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
                                .ok_or_else(|| {
                                    anyhow::anyhow!(ProtocolPhrase("msg.5f9cea8d1253d533"))
                                })?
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
fn parse_bedrock_frame(frame: &[u8], check_actions: bool) -> Result<(String, Value)> {
    let length = frame.len();
    let hlen = u32::from_be_bytes([frame[4], frame[5], frame[6], frame[7]]) as usize;
    ensure!(
        length >= 16 && hlen <= length - 16,
        ProtocolPhrase("msg.db462365559fdbed")
    );
    ensure!(
        crc32(&frame[..8]) == u32::from_be_bytes([frame[8], frame[9], frame[10], frame[11]])
            && crc32(&frame[..length - 4])
                == u32::from_be_bytes([
                    frame[length - 4],
                    frame[length - 3],
                    frame[length - 2],
                    frame[length - 1],
                ]),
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
                let size = u16::from_be_bytes([frame[cursor], frame[cursor + 1]]) as usize;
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
    if check_actions {
        reject_actions(&value)?;
    }
    Ok((event, value))
}

#[allow(dead_code)]
fn bedrock_events(bytes: &[u8]) -> Result<Vec<(String, Value)>> {
    let mut offset = 0;
    let mut out = Vec::new();
    while offset < bytes.len() {
        let frame = &bytes[offset..];
        if frame.len() < 16 {
            bail!(InferenceFailure::PartialStream);
        }
        let length = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
        let hlen = u32::from_be_bytes([frame[4], frame[5], frame[6], frame[7]]) as usize;
        ensure!(
            length >= 16 && hlen <= length - 16,
            ProtocolPhrase("msg.db462365559fdbed")
        );
        if length > frame.len() {
            bail!(InferenceFailure::PartialStream);
        }
        out.push(parse_bedrock_frame(&frame[..length], true)?);
        ensure!(out.len() < 16384, ProtocolPhrase("msg.8c5a89857cbf1a12"));
        offset += length;
    }
    Ok(out)
}


