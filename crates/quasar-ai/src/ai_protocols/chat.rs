use super::*;

fn merge_adjacent_roles(messages: &[CodecMessage]) -> Vec<CodecMessage> {
    let mut merged: Vec<CodecMessage> = Vec::with_capacity(messages.len());
    for message in messages {
        if let Some(last) = merged.last_mut() {
            if last.role.as_str() == message.role.as_str() {
                if !last.content.is_empty() && !message.content.is_empty() {
                    last.content.push_str("\n\n");
                }
                last.content.push_str(&message.content);
                continue;
            }
        }
        merged.push(message.clone());
    }
    merged
}

pub(super) fn encode(protocol: &Protocol, r: &CodecRequest) -> Result<EncodedRequest> {
    let mut headers = Vec::new();
    let stream = r.capabilities.streaming_required || matches!(protocol, Protocol::Interactions);
    let normalized = merge_adjacent_roles(&r.messages);
    let with_system = |block: bool| {
        let mut out = Vec::new();
        if !r.system.is_empty() {
            out.push(json!({"role":"system","content":if block {json!([{"type":"text","text":r.system}])}else{json!(r.system)}}));
        }
        out.extend(normalized.iter().map(|m|json!({"role":m.role.as_str(),"content":if block{json!([{"type":"text","text":m.content}])}else{json!(m.content)}})));
        out
    };
    let (path, mut body) = match protocol {
        Protocol::ChatCompletions => {
            let mut body = json!({"model":r.model,"messages":with_system(false),"stream":stream});
            let field = r
                .capabilities
                .max_token_field
                .as_deref()
                .unwrap_or("max_tokens");
            ensure!(
                matches!(field, "max_tokens" | "max_completion_tokens"),
                ProtocolPhrase("msg.718e437cde4a0c76")
            );
            body[field] = json!(r.max_output_tokens);
            if r.structured_output && matches!(r.capabilities.json_object, Support::Yes) {
                body["response_format"] = json!({"type":"json_object"});
            }
            ("chat/completions".into(), body)
        }
        Protocol::Responses => {
            let input=normalized.iter().map(|m|json!({"role":m.role.as_str(),"content":[{"type":if matches!(m.role,Role::Assistant){"output_text"}else{"input_text"},"text":m.content}]})).collect::<Vec<_>>();
            let mut body = json!({"model":r.model,"instructions":r.system,"input":input,"max_output_tokens":r.max_output_tokens,"stream":stream,"store":false});
            if r.structured_output && matches!(r.capabilities.json_object, Support::Yes) {
                body["text"] = json!({"format":{"type":"json_object"}});
            }
            ("responses".into(), body)
        }
        Protocol::Messages => {
            headers.push(("anthropic-version".into(), "2023-06-01".into()));
            let messages=normalized.iter().map(|m|json!({"role":m.role.as_str(),"content":[{"type":"text","text":m.content}]})).collect::<Vec<_>>();
            (
                "messages".into(),
                json!({"model":r.model,"system":r.system,"messages":messages,"max_tokens":r.max_output_tokens,"stream":stream}),
            )
        }
        Protocol::GenerateContent => {
            let contents=normalized.iter().map(|m|json!({"role":if matches!(m.role,Role::Assistant){"model"}else{"user"},"parts":[{"text":m.content}]})).collect::<Vec<_>>();
            let mut config = json!({"maxOutputTokens":r.max_output_tokens});
            if r.structured_output && matches!(r.capabilities.json_object, Support::Yes) {
                config["responseMimeType"] = json!("application/json");
            }
            let model = r.model.strip_prefix("models/").unwrap_or(&r.model);
            let escaped =
                url::form_urlencoded::byte_serialize(model.as_bytes()).collect::<String>();
            (
                format!(
                    "models/{escaped}:{}",
                    if stream {
                        "streamGenerateContent"
                    } else {
                        "generateContent"
                    }
                ),
                json!({"systemInstruction":{"parts":[{"text":r.system}]},"contents":contents,"generationConfig":config}),
            )
        }
        Protocol::Interactions => {
            let input=normalized.iter().map(|m|json!({"type":if matches!(m.role,Role::Assistant){"model_output"}else{"user_input"},"content":[{"type":"text","text":m.content}]})).collect::<Vec<_>>();
            (
                "interactions".into(),
                json!({"model":r.model,"input":input,"system_instruction":r.system,"generation_config":{"max_output_tokens":r.max_output_tokens},"store":false,"stream":true}),
            )
        }
        Protocol::CohereChat => (
            "chat".into(),
            json!({"model":r.model,"messages":with_system(false),"max_tokens":r.max_output_tokens,"stream":stream}),
        ),
        Protocol::Converse => {
            let messages = normalized
                .iter()
                .map(|m| json!({"role":m.role.as_str(),"content":[{"text":m.content}]}))
                .collect::<Vec<_>>();
            let model =
                url::form_urlencoded::byte_serialize(r.model.as_bytes()).collect::<String>();
            (
                format!(
                    "model/{model}/{}",
                    if stream {
                        "converse-stream"
                    } else {
                        "converse"
                    }
                ),
                json!({"system":[{"text":r.system}],"messages":messages,"inferenceConfig":{"maxTokens":r.max_output_tokens}}),
            )
        }
        _ => bail!(ProtocolPhrase("msg.dfa245ce08452f13")),
    };
    if let Some(t) = r
        .temperature
        .filter(|_| matches!(r.capabilities.temperature, Support::Yes))
    {
        match protocol {
            Protocol::GenerateContent => body["generationConfig"]["temperature"] = json!(t),
            Protocol::Interactions => body["generation_config"]["temperature"] = json!(t),
            Protocol::Converse => body["inferenceConfig"]["temperature"] = json!(t),
            _ => body["temperature"] = json!(t),
        }
    }
    Ok(EncodedRequest {
        relative_path: path,
        body,
        headers,
        streaming: stream,
        media_body: None,
    })
}

pub(super) fn decode(protocol: &Protocol, v: &Value) -> Result<ProviderResponse> {
    use crate::ai_failure::InferenceFailure;

    reject_actions(v)?;
    let mut text = String::new();
    match protocol {
        Protocol::ChatCompletions => {
            let choices = array(v, "choices")?;
            ensure!(choices.len() == 1, ProtocolPhrase("msg.079d2efa01daa3a8"));
            InferenceFailure::check_reason(choices[0]["finish_reason"].as_str())?;
            ensure!(
                matches!(
                    string(&choices[0], "finish_reason")?,
                    "stop" | "stop_sequence" | "end_turn" | "eos"
                ),
                ProtocolPhrase("msg.de5d135384be3364")
            );
            let message = &choices[0]["message"];
            ensure!(message.get("refusal").is_none_or(Value::is_null), InferenceFailure::Refused);
            ensure!(string(message, "role")? == "assistant", ProtocolPhrase("msg.d73d36dea6c1ddbf"));
            match &message["content"] {
                Value::String(value) => text.push_str(value),
                Value::Array(parts) => {
                    for part in parts {
                        ensure!(
                            part["type"] == "text",
                            ProtocolPhrase("msg.7adf74f4a013abd4")
                        );
                        text.push_str(string(part, "text")?);
                    }
                }
                _ => bail!(ProtocolPhrase("msg.e2f9861a6e876d5f")),
            }
        }
        Protocol::Responses => {
            InferenceFailure::check_reason(v["incomplete_details"]["reason"].as_str())?;
            InferenceFailure::check_reason(v["error"]["code"].as_str())?;
            ensure!(
                v["status"] == "completed"
                    && v.get("incomplete_details").is_none_or(Value::is_null),
                ProtocolPhrase("msg.10feacbaa8380748")
            );
            let mut messages = 0;
            for item in array(v, "output")? {
                match string(item, "type")? {
                    "message" => {
                        messages += 1;
                        ensure!(
                            item["role"] == "assistant"
                                && item.get("status").is_none_or(|s| s == "completed"),
                            ProtocolPhrase("msg.ab08e20787a4cb91")
                        );
                        for part in array(item, "content")? {
                            ensure!(part["type"] != "refusal", InferenceFailure::Refused);
                            ensure!(
                                part["type"] == "output_text",
                                ProtocolPhrase("msg.cbb1cb63f5771d3f")
                            );
                            text.push_str(string(part, "text")?);
                        }
                    }
                    "reasoning" => {}
                    _ => bail!(ProtocolPhrase("msg.4ecb0596880ddf90")),
                }
            }
            ensure!(messages == 1, ProtocolPhrase("msg.22b66139dd5078d9"));
        }
        Protocol::Messages => {
            InferenceFailure::check_reason(v["stop_reason"].as_str())?;
            ensure!(
                v["role"] == "assistant"
                    && matches!(
                        v["stop_reason"].as_str(),
                        Some("end_turn" | "stop_sequence")
                    ),
                ProtocolPhrase("msg.450e56efe090bf56")
            );
            for part in array(v, "content")? {
                match string(part, "type")? {
                    "text" => text.push_str(string(part, "text")?),
                    "thinking" | "redacted_thinking" => {}
                    _ => bail!(ProtocolPhrase("msg.5b507b4210d1093c")),
                }
            }
        }
        Protocol::GenerateContent => {
            ensure!(
                v.get("promptFeedback")
                    .and_then(|v| v.get("blockReason"))
                    .is_none(),
                InferenceFailure::Refused
            );
            let candidates = array(v, "candidates")?;
            ensure!(
                candidates.len() == 1,
                ProtocolPhrase("msg.ed737806be1e348f")
            );
            let c = &candidates[0];
            InferenceFailure::check_reason(c["finishReason"].as_str())?;
            ensure!(
                !c.get("safetyRatings")
                    .and_then(Value::as_array)
                    .is_some_and(|a| a.iter().any(|v| v["blocked"] == true)),
                InferenceFailure::Refused
            );
            ensure!(
                c["finishReason"] == "STOP" && c["content"]["role"] == "model",
                ProtocolPhrase("msg.54c0afd5f3b2b7dc")
            );
            for part in array(&c["content"], "parts")? {
                ensure!(
                    part.as_object()
                        .is_some_and(|o| o.keys().all(|key| matches!(
                            key.as_str(),
                            "text" | "thought" | "thoughtSignature" | "thoughtSummary"
                        ))),
                    "Unexpected Gemini content"
                );
                if part["thought"] != true {
                    if let Some(chunk) = part.get("text").and_then(Value::as_str) {
                        text.push_str(chunk);
                    }
                }
            }
        }
        Protocol::Interactions => {
            InferenceFailure::check_reason(v["incomplete_details"]["reason"].as_str())?;
            ensure!(
                v["status"] == "completed",
                ProtocolPhrase("msg.4d7629805b2d1c6d")
            );
            for output in array(v, "outputs")? {
                match string(output, "type")? {
                    "text" => text.push_str(string(output, "text")?),
                    "model_output" => {
                        for part in array(output, "content")? {
                            ensure!(
                                part["type"] == "text",
                                ProtocolPhrase("msg.ab0ded829b4ae6b9")
                            );
                            text.push_str(string(part, "text")?);
                        }
                    }
                    "thought" => {}
                    _ => bail!(ProtocolPhrase("msg.a4da91203627388a")),
                }
            }
        }
        Protocol::CohereChat => {
            InferenceFailure::check_reason(v["finish_reason"].as_str())?;
            ensure!(
                matches!(
                    v["finish_reason"].as_str(),
                    Some("COMPLETE" | "STOP_SEQUENCE")
                ),
                ProtocolPhrase("msg.1960baffd491f3c5")
            );
            ensure!(
                v["message"]["role"] == "assistant",
                ProtocolPhrase("msg.5eaeed21b97553ce")
            );
            for part in array(&v["message"], "content")? {
                ensure!(
                    part["type"] == "text",
                    ProtocolPhrase("msg.3807cb529e2611dc")
                );
                text.push_str(string(part, "text")?);
            }
        }
        Protocol::Converse => {
            InferenceFailure::check_reason(v["stopReason"].as_str())?;
            ensure!(
                matches!(v["stopReason"].as_str(), Some("end_turn" | "stop_sequence")),
                ProtocolPhrase("msg.4c398de91fc83162")
            );
            let message = &v["output"]["message"];
            ensure!(
                message["role"] == "assistant",
                ProtocolPhrase("msg.bd903446b1bba2bf")
            );
            for part in array(message, "content")? {
                let Some(obj) = part.as_object() else {
                    bail!(ProtocolPhrase("msg.36f35e91f82c32cf"));
                };
                if obj.len() == 1 && obj.contains_key("reasoningContent") {
                    continue;
                }
                ensure!(
                    obj.len() == 1 && obj.contains_key("text"),
                    ProtocolPhrase("msg.36f35e91f82c32cf")
                );
                text.push_str(string(part, "text")?);
            }
        }
        _ => bail!(ProtocolPhrase("msg.8c50754f9ae87482")),
    }
    final_text(text, usage(v))
}
