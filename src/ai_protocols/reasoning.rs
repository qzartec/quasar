use super::*;
#[derive(Clone, Debug, Default)]
pub struct ReasoningCapabilities {
    pub supported: Support,
    pub efforts: Vec<String>,
    pub toggle: Support,
    pub budget: Support,
    pub adaptive: Support,
}
#[derive(Clone, Debug)]
pub enum ThinkingMode {
    Disabled,
    Adaptive,
    Budget(u32),
}
#[derive(Clone, Debug)]
pub enum ReasoningOptions {
    OpenAi {
        effort: String,
    },
    Anthropic {
        effort: Option<String>,
        thinking: Option<ThinkingMode>,
    },
    Gemini {
        level: Option<String>,
        budget_tokens: Option<u32>,
    },
    DeepSeek {
        effort: String,
    },
    Cohere {
        budget_tokens: u32,
    },
    Bedrock {
        budget_tokens: u32,
    },
}
fn effort(value: &str, cap: &ReasoningCapabilities) -> Result<()> {
    ensure!(
        matches!(
            value,
            "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
        ),
        ProtocolPhrase("msg.c52045a944ffd847")
    );
    ensure!(
        cap.efforts.iter().any(|v| v == value)
            || (value == "none" && matches!(cap.toggle, Support::Yes)),
        ProtocolPhrase("msg.a469a1e514afc212")
    );
    Ok(())
}
fn budget(value: u32, r: &CodecRequest) -> Result<()> {
    ensure!(
        matches!(r.capabilities.reasoning.budget, Support::Yes),
        ProtocolPhrase("msg.b9695b58af707c0f")
    );
    if value == 0 {
        ensure!(
            matches!(r.capabilities.reasoning.toggle, Support::Yes),
            ProtocolPhrase("msg.85b8222e8b23507f")
        );
    }
    ensure!(
        value < r.max_output_tokens && (value == 0 || value >= 1024),
        ProtocolPhrase("msg.1fa62649c0bb4892")
    );
    Ok(())
}
pub(super) fn apply(protocol: &Protocol, r: &CodecRequest, body: &mut Value) -> Result<()> {
    let Some(options) = &r.reasoning else {
        return Ok(());
    };
    ensure!(
        matches!(r.operation, Operation::Chat),
        ProtocolPhrase("msg.b7f07aac5154d1fc")
    );
    let cap = &r.capabilities.reasoning;
    ensure!(
        matches!(cap.supported, Support::Yes),
        ProtocolPhrase("msg.11e9a4113aedf3a8")
    );
    match options {
        ReasoningOptions::OpenAi { effort: value } => {
            effort(value, cap)?;
            match protocol {
                Protocol::Responses => body["reasoning"] = json!({"effort":value}),
                Protocol::ChatCompletions => body["reasoning_effort"] = json!(value),
                _ => bail!(ProtocolPhrase("msg.687dceaefcc57b2d")),
            }
        }
        ReasoningOptions::Anthropic {
            effort: value,
            thinking,
        } => {
            ensure!(
                matches!(protocol, Protocol::Messages),
                ProtocolPhrase("msg.c6b866ba2aa2198b")
            );
            if let Some(thinking) = thinking {
                match thinking {
                    ThinkingMode::Disabled => {
                        ensure!(
                            matches!(cap.toggle, Support::Yes),
                            ProtocolPhrase("msg.d349b8a9cc7a8e6c")
                        );
                        body["thinking"] = json!({"type":"disabled"});
                    }
                    ThinkingMode::Adaptive => {
                        ensure!(
                            matches!(cap.adaptive, Support::Yes),
                            ProtocolPhrase("msg.d04eeba9774c17c8")
                        );
                        body["thinking"] = json!({"type":"adaptive"});
                    }
                    ThinkingMode::Budget(tokens) => {
                        budget(*tokens, r)?;
                        ensure!(*tokens > 0, ProtocolPhrase("msg.e8f56f9dc410d2d9"));
                        body["thinking"] = json!({"type":"enabled","budget_tokens":tokens});
                    }
                }
            }
            if let Some(value) = value {
                effort(value, cap)?;
                ensure!(
                    matches!(value.as_str(), "low" | "medium" | "high" | "max"),
                    ProtocolPhrase("msg.4f4ea9547e98ab84")
                );
                body["output_config"] = json!({"effort":value});
            }
        }
        ReasoningOptions::Gemini {
            level,
            budget_tokens,
        } => {
            ensure!(
                level.is_some() != budget_tokens.is_some(),
                ProtocolPhrase("msg.3ef6a6e04dcdada0")
            );
            if let Some(level) = level {
                effort(level, cap)?;
                ensure!(
                    matches!(level.as_str(), "minimal" | "low" | "medium" | "high"),
                    ProtocolPhrase("msg.151e83765b3bc115")
                );
                match protocol {
                    Protocol::GenerateContent => {
                        body["generationConfig"]["thinkingConfig"] = json!({"thinkingLevel":level})
                    }
                    Protocol::Interactions => {
                        body["generation_config"]["thinking_level"] = json!(level)
                    }
                    _ => bail!(ProtocolPhrase("msg.68bfae13a96c88c8")),
                }
            }
            if let Some(tokens) = budget_tokens {
                budget(*tokens, r)?;
                ensure!(
                    matches!(protocol, Protocol::GenerateContent),
                    ProtocolPhrase("msg.b0f3b8b4374a859a")
                );
                body["generationConfig"]["thinkingConfig"] = json!({"thinkingBudget":tokens});
            }
        }
        ReasoningOptions::DeepSeek { effort: value } => {
            ensure!(
                matches!(protocol, Protocol::ChatCompletions)
                    && matches!(value.as_str(), "none" | "low" | "high" | "max"),
                ProtocolPhrase("msg.31cffc03b2cb1713")
            );
            effort(value, cap)?;
            apply_deepseek(body, Some(value));
        }
        ReasoningOptions::Cohere { budget_tokens } => {
            ensure!(
                matches!(protocol, Protocol::CohereChat),
                ProtocolPhrase("msg.6d314c7dfc033677")
            );
            budget(*budget_tokens, r)?;
            body["thinking"] = json!({"type":"enabled","token_budget":budget_tokens});
        }
        ReasoningOptions::Bedrock { budget_tokens } => {
            ensure!(
                matches!(protocol, Protocol::Converse),
                ProtocolPhrase("msg.c4c2daa36c1d7d27")
            );
            budget(*budget_tokens, r)?;
            body["additionalModelRequestFields"] =
                json!({"thinking":{"type":"enabled","budget_tokens":budget_tokens}});
        }
    }
    Ok(())
}

pub(crate) fn apply_deepseek(body: &mut serde_json::Value, effort: Option<&str>) {
    let enabled = matches!(effort, Some("low" | "high" | "max"));
    body["thinking"] = json!({"type": if enabled { "enabled" } else { "disabled" }});
    if enabled {
        body["reasoning_effort"] = json!(if effort == Some("max") { "max" } else { "high" });
    }
}
