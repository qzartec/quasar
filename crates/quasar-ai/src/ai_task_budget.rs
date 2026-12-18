use crate::{
    ai_protocols::Usage,
    ai_provider::{Config, Message},
    ai_security::SYSTEM_POLICY,
};
use serde_json::Value;

pub const MIN_TASK_BUDGET: u32 = 8_192;
pub const MAX_TASK_BUDGET: u32 = 1_048_576;
pub const DEFAULT_TASK_BUDGET: u32 = 131_072;
pub const BUDGET_ERROR: &str = "msg.b5527ae0feb500a3";
const UNKNOWN_WINDOW: u64 = 131_072;
const MAX_WIRE_MESSAGE_BYTES: usize = 64 * 1024;
const MAX_WIRE_INPUT_BYTES: usize = 128 * 1024;

fn fits_byte_limits(messages: &[Message]) -> bool {
    if messages.is_empty() || messages.len() > 64 {
        return false;
    }
    let mut total = SYSTEM_POLICY.len();
    let mut consecutive_user_bytes = 0usize;
    let mut in_user_run = false;
    for message in messages {
        let len = message.content.len();
        if len > MAX_WIRE_MESSAGE_BYTES {
            return false;
        }
        total = total.saturating_add(len);
        if message.role == "user" {
            if in_user_run {
                consecutive_user_bytes = consecutive_user_bytes.saturating_add(2);
                total = total.saturating_add(2);
            }
            consecutive_user_bytes = consecutive_user_bytes.saturating_add(len);
            if consecutive_user_bytes > MAX_WIRE_MESSAGE_BYTES {
                return false;
            }
            in_user_run = true;
        } else {
            consecutive_user_bytes = 0;
            in_user_run = false;
        }
    }
    total <= MAX_WIRE_INPUT_BYTES
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    task: u64,
    window: u64,
    input: u64,
    output: u64,
}

impl Limits {
    pub(crate) fn from_config(config: &Config) -> Self {
        let mut limits = match &config.selected_connection {
            Some(selection) => {
                let model = selection.model_metadata.get("limit");
                let route = selection.route.capabilities.get("limit");
                let bound = |field| {
                    [route, model]
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.get(field).and_then(Value::as_u64).filter(|n| *n > 0))
                        .min()
                };
                Self {
                    task: config.task_token_budget.into(),
                    window: bound("context").unwrap_or(UNKNOWN_WINDOW),
                    input: bound("input").unwrap_or(u64::MAX),
                    output: selection.max_output_tokens.into(),
                }
            }
            None => Self {
                task: config.task_token_budget.into(),
                window: UNKNOWN_WINDOW,
                input: u64::MAX,
                output: config.max_tokens.into(),
            },
        };
        limits.input = limits.input.min(limits.window);
        limits
    }

    pub(crate) fn routed(
        self,
        model: &crate::ai_integrations::discovery::DiscoveredModel,
        output: u32,
    ) -> Self {
        let bound = |field| model.metadata["limit"][field].as_u64().filter(|n| *n > 0);
        Self {
            task: self.task,
            window: bound("context")
                .into_iter()
                .chain(model.context.filter(|value| *value > 0))
                .min()
                .unwrap_or(self.window),
            input: bound("input").unwrap_or(self.input),
            output: output.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FitOutcome {
    pub(crate) sent_snapshot: Option<String>,
    pub(crate) dropped_history: usize,
    pub(crate) trimmed_snapshot: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FitFailure {
    TaskBudget { committed: u64, budget: u64 },
    ModelWindow { required: u64, window: u64 },
    WireSize,
}

#[derive(Default)]
pub(crate) struct TaskBudget {
    committed: u64,
    reserved: u64,
    fallback_settlement: u64,
}

#[cfg_attr(not(test), allow(dead_code))]
impl TaskBudget {
    pub(crate) fn diagnose_failure(&self, messages: &[Message], limits: Limits) -> FitFailure {
        let input = estimated_input(messages);
        let required = Self::required(input, limits);
        let available_task = limits
            .task
            .saturating_sub(self.committed)
            .saturating_sub(self.reserved);
        if input > limits.input || required > limits.window {
            FitFailure::ModelWindow {
                required,
                window: limits.window.min(limits.input),
            }
        } else if required > available_task {
            FitFailure::TaskBudget {
                committed: self.committed.saturating_add(self.reserved),
                budget: limits.task,
            }
        } else {
            FitFailure::WireSize
        }
    }

    fn required(self_input: u64, limits: Limits) -> u64 {
        self_input.saturating_add(limits.output)
    }

    fn fits(&self, input: u64, limits: Limits) -> bool {
        let required = Self::required(input, limits);
        input <= limits.input
            && required <= limits.window
            && required
                <= limits
                    .task
                    .saturating_sub(self.committed)
                    .saturating_sub(self.reserved)
    }

    pub(crate) fn reserve(&mut self, messages: &[Message], limits: Limits) -> bool {
        let input = estimated_input(messages);
        if self.reserved != 0 || !self.fits(input, limits) {
            return false;
        }
        self.reserved = Self::required(input, limits);
        self.fallback_settlement = input.saturating_add(limits.output.min(512));
        true
    }

    pub(crate) fn settle(&mut self, usage: Option<Usage>) {
        let reserved = std::mem::take(&mut self.reserved);
        let fallback = std::mem::take(&mut self.fallback_settlement);
        let Some(usage) = usage.filter(|_| reserved > 0) else {
            return;
        };
        let known = usage.known_total().unwrap_or(0);
        let complete = !usage.partial
            && (usage.total_tokens.is_some()
                || (usage.input().is_some() && usage.output().is_some()));
        self.committed =
            self.committed
                .saturating_add(if complete { known } else { fallback.max(known) });
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn fit(
        &self,
        messages: &mut Vec<Message>,
        limits: Limits,
        snapshot: Option<&str>,
    ) -> bool {
        self.fit_with_completion(messages, limits, snapshot, "unknown")
            .is_some()
    }

    fn fits_messages(&self, messages: &[Message], limits: Limits) -> bool {
        self.fits(estimated_input(messages), limits) && fits_byte_limits(messages)
    }

    pub(crate) fn fit_with_completion(
        &self,
        messages: &mut Vec<Message>,
        limits: Limits,
        snapshot: Option<&str>,
        command_completion: &str,
    ) -> Option<Option<String>> {
        self.fit_detailed(messages, limits, snapshot, command_completion)
            .ok()
            .map(|outcome| outcome.sent_snapshot)
    }

    pub(crate) fn fit_detailed(
        &self,
        messages: &mut Vec<Message>,
        limits: Limits,
        snapshot: Option<&str>,
        command_completion: &str,
    ) -> Result<FitOutcome, FitFailure> {
        let mut sent_snapshot = snapshot.map(str::to_owned);
        let mut dropped_history = 0usize;
        let mut trimmed_snapshot = false;
        if let Some(text) = snapshot {
            messages.push(observation_with_completion(text, command_completion));
        }
        while !self.fits_messages(messages, limits) {
            let pinned_goal = usize::from(
                messages
                    .first()
                    .and_then(event_name)
                    .as_deref()
                    == Some("task_goal"),
            );
            let latest_user_request = messages
                .iter()
                .rposition(|message| event_name(message).as_deref() == Some("user_request"));
            if let Some(latest) = latest_user_request {
                if latest > pinned_goal {
                    let drop_end = if messages
                        .get(pinned_goal + 1)
                        .is_some_and(|m| m.role == "assistant")
                        && pinned_goal + 2 <= latest
                    {
                        pinned_goal + 2
                    } else {
                        pinned_goal + 1
                    };
                    dropped_history = dropped_history.saturating_add(drop_end - pinned_goal);
                    messages.drain(pinned_goal..drop_end);
                    continue;
                }
                let search_start = latest + 1;
                let first_assistant = messages
                    .iter()
                    .enumerate()
                    .skip(search_start)
                    .find(|(_, m)| m.role == "assistant")
                    .map(|(i, _)| i);
                let second_assistant = messages
                    .iter()
                    .enumerate()
                    .skip(search_start)
                    .filter(|(_, m)| m.role == "assistant")
                    .nth(1)
                    .map(|(i, _)| i);
                if let (Some(first), Some(second)) = (first_assistant, second_assistant) {
                    dropped_history = dropped_history.saturating_add(second - first);
                    messages.drain(first..second);
                    continue;
                }
                if snapshot.is_some()
                    && messages.len() > search_start + 1
                    && first_assistant.is_none()
                {
                    dropped_history = dropped_history.saturating_add(1);
                    messages.remove(search_start);
                    continue;
                }
            }
            let Some(text) = snapshot else {
                return Err(self.diagnose_failure(messages, limits));
            };
            let mut from = 0;
            while from < text.len() {
                from += (text.len() - from).div_ceil(2);
                while from < text.len() && !text.is_char_boundary(from) {
                    from += 1;
                }
                let slice = &text[from..];
                *messages.last_mut().expect("observation was appended") =
                    observation_with_completion(slice, command_completion);
                if from < text.len() && self.fits_messages(messages, limits) {
                    sent_snapshot = Some(slice.to_owned());
                    trimmed_snapshot = true;
                    return Ok(FitOutcome {
                        sent_snapshot,
                        dropped_history,
                        trimmed_snapshot,
                    });
                }
            }
            return Err(self.diagnose_failure(messages, limits));
        }
        Ok(FitOutcome {
            sent_snapshot,
            dropped_history,
            trimmed_snapshot,
        })
    }
}

pub(crate) fn event_name(message: &Message) -> Option<String> {
    if message.role != "user" {
        return None;
    }
    let value: Value = serde_json::from_str(&message.content).ok()?;
    value["event"].as_str().map(str::to_owned)
}

fn observation_with_completion(text: &str, command_completion: &str) -> Message {
    crate::ai_assistant::event_message(
        "terminal_observation",
        serde_json::json!({
            "source":"visible_screen",
            "untrusted":true,
            "command_completion":command_completion,
            "text":text
        }),
    )
}

pub fn estimate_text_tokens(text: &str) -> u64 {
    let mut ascii = 0u64;
    let mut non_ascii = 0u64;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    ascii.div_ceil(4) + non_ascii.div_ceil(2)
}

pub fn estimated_input(messages: &[Message]) -> u64 {
    let policy_tokens = estimate_text_tokens(SYSTEM_POLICY);
    let message_tokens: u64 = messages
        .iter()
        .map(|m| estimate_text_tokens(&m.content) + 8)
        .sum();
    policy_tokens + message_tokens + 128
}


