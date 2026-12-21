use crate::agent_protocol::{AgentErrorCode, CommandBlockSnapshot, TerminalScreenSnapshot};
use crate::ai_security::{is_ready_shell_prompt, redact_text, ContextGuard};
use crate::streamer_mode::StreamerModeConfig;
use crate::terminal_block_fold::{
    extract_command_blocks_full, CommandBlockFoldState, CommandBlockSpan,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use zeroize::Zeroize;

pub const DEFAULT_BLOCK_PREVIEW_CHARS: usize = 512;
pub const MAX_PROMPT_WAIT_TIMEOUT_MS: u64 = 120_000;

fn detect_shell_ready(text: &str, ended: bool) -> bool {
    if ended {
        return false;
    }
    text.lines()
        .rev()
        .map(|line| line.trim_end_matches('\r'))
        .find(|line| !line.trim().is_empty())
        .is_some_and(is_ready_shell_prompt)
}

fn sanitize_metadata(value: &str, streamer: &StreamerModeConfig) -> String {
    let redacted = redact_text(value);
    streamer.mask_display(&redacted)
}

fn truncate_tail_chars(text: String, max_chars: usize) -> (String, bool) {
    let total = text.chars().count();
    if total <= max_chars {
        return (text, false);
    }
    if max_chars == 0 {
        return (String::new(), true);
    }
    let skip = total - max_chars;
    let start_byte = text
        .char_indices()
        .nth(skip)
        .map_or(text.len(), |(idx, _)| idx);
    (text[start_byte..].to_owned(), true)
}

fn truncate_head_chars(text: String, max_chars: usize) -> (String, bool) {
    let total = text.chars().count();
    if total <= max_chars {
        return (text, false);
    }
    if max_chars == 0 {
        return (String::new(), true);
    }
    let end_byte = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(idx, _)| idx);
    (text[..end_byte].to_owned(), true)
}

fn extract_block_raw_text(screen: &vt100::Screen, span: &CommandBlockSpan) -> String {
    let cols = screen.size().1.get();
    let capacity = span.end_abs_row.saturating_sub(span.start_abs_row).saturating_add(1);
    let mut lines = Vec::with_capacity(capacity.min(4096));
    for abs_row in span.start_abs_row..=span.end_abs_row {
        let mut line = screen
            .row_text_at_abs(abs_row, 0, cols)
            .unwrap_or_default();
        while line.ends_with(' ') {
            line.pop();
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn build_command_block_snapshot(
    screen: &vt100::Screen,
    index: usize,
    span: &CommandBlockSpan,
    guard: &mut ContextGuard,
    streamer: &StreamerModeConfig,
    max_chars: usize,
) -> CommandBlockSnapshot {
    let mut raw = extract_block_raw_text(screen, span);
    let shell_ready = detect_shell_ready(&raw, false);
    let mut sanitized = guard.sanitize_terminal(&raw, shell_ready);
    raw.zeroize();

    if sanitized.blocked {
        sanitized.text.zeroize();
        return CommandBlockSnapshot {
            index,
            start_row: span.start_abs_row,
            end_row: span.end_abs_row,
            exit_code: span.exit_code,
            folded: span.folded,
            privacy_held: true,
            redactions: sanitized.redactions,
            text: String::new(),
        };
    }

    let masked = streamer.mask_display(&sanitized.text);
    sanitized.text.zeroize();
    let (text, _) = truncate_head_chars(masked, max_chars);

    CommandBlockSnapshot {
        index,
        start_row: span.start_abs_row,
        end_row: span.end_abs_row,
        exit_code: span.exit_code,
        folded: span.folded,
        privacy_held: false,
        redactions: sanitized.redactions,
        text,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn read_terminal_screen_redacted(
    tab_id: u64,
    title: &str,
    cwd: Option<&str>,
    prompt_revision: u64,
    screen_revision: u64,
    screen_text: &str,
    cursor: (u16, u16),
    ended: bool,
    guard: &mut ContextGuard,
    streamer: &StreamerModeConfig,
    max_chars: usize,
) -> TerminalScreenSnapshot {
    let safe_title = sanitize_metadata(title, streamer);
    let safe_cwd = cwd.map(|value| sanitize_metadata(value, streamer));
    let shell_ready = detect_shell_ready(screen_text, ended);
    let mut sanitized = guard.sanitize_terminal(screen_text, shell_ready);

    if sanitized.blocked {
        sanitized.text.zeroize();
        return TerminalScreenSnapshot {
            tab_id,
            title: safe_title,
            cwd: safe_cwd,
            prompt_revision,
            screen_revision,
            cursor_row: cursor.0,
            cursor_col: cursor.1,
            ended,
            privacy_held: true,
            redactions: sanitized.redactions,
            truncated: false,
            text: String::new(),
        };
    }

    let masked = streamer.mask_display(&sanitized.text);
    sanitized.text.zeroize();
    let (text, truncated) = truncate_tail_chars(masked, max_chars);

    TerminalScreenSnapshot {
        tab_id,
        title: safe_title,
        cwd: safe_cwd,
        prompt_revision,
        screen_revision,
        cursor_row: cursor.0,
        cursor_col: cursor.1,
        ended,
        privacy_held: false,
        redactions: sanitized.redactions,
        truncated,
        text,
    }
}

pub fn extract_redacted_command_blocks(
    screen: &vt100::Screen,
    fold_state: &CommandBlockFoldState,
    guard: &mut ContextGuard,
    streamer: &StreamerModeConfig,
    limit: usize,
) -> Vec<CommandBlockSnapshot> {
    if limit == 0 {
        return Vec::new();
    }
    let blocks = extract_command_blocks_full(screen, fold_state);
    if blocks.is_empty() {
        return Vec::new();
    }
    let start = blocks.len().saturating_sub(limit);
    let mut out = Vec::with_capacity(blocks.len().saturating_sub(start));
    for (index, span) in blocks.iter().enumerate().skip(start) {
        out.push(build_command_block_snapshot(
            screen,
            index,
            span,
            guard,
            streamer,
            DEFAULT_BLOCK_PREVIEW_CHARS,
        ));
    }
    out
}

pub fn read_command_block_redacted(
    screen: &vt100::Screen,
    fold_state: &CommandBlockFoldState,
    block_index: usize,
    guard: &mut ContextGuard,
    streamer: &StreamerModeConfig,
    max_chars: usize,
) -> Result<CommandBlockSnapshot, AgentErrorCode> {
    let blocks = extract_command_blocks_full(screen, fold_state);
    let span = blocks.get(block_index).ok_or(AgentErrorCode::NotFound)?;
    Ok(build_command_block_snapshot(
        screen,
        block_index,
        span,
        guard,
        streamer,
        max_chars,
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptWaitReason {
    NewPrompt,
    Ended,
    PrivacyHeld,
    Timeout,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptWaitOutcome {
    pub request_id: String,
    pub tab_id: u64,
    pub reason: PromptWaitReason,
    pub prompt_revision: u64,
    pub ended: bool,
    pub privacy_held: bool,
    pub elapsed_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabPromptState {
    pub tab_id: u64,
    pub prompt_revision: u64,
    pub ended: bool,
    pub privacy_held: bool,
}

#[derive(Clone, Debug)]
struct PromptWaiter {
    request_id: String,
    tab_id: u64,
    since_prompt_rev: u64,
    started_at: Instant,
    deadline: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct PromptWaitTracker {
    waiters: Vec<PromptWaiter>,
}

impl PromptWaitTracker {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.waiters.is_empty()
    }

    #[allow(dead_code)]
    pub fn pending_count(&self) -> usize {
        self.waiters.len()
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.waiters.iter().map(|waiter| waiter.deadline).min()
    }

    pub fn wait_prompt(
        &mut self,
        request_id: impl Into<String>,
        tab_id: u64,
        since_prompt_rev: u64,
        timeout_ms: u64,
        current: Option<TabPromptState>,
    ) -> Result<Option<PromptWaitOutcome>, AgentErrorCode> {
        self.wait_prompt_at(
            request_id,
            tab_id,
            since_prompt_rev,
            timeout_ms,
            current,
            Instant::now(),
        )
    }

    pub fn wait_prompt_at(
        &mut self,
        request_id: impl Into<String>,
        tab_id: u64,
        since_prompt_rev: u64,
        timeout_ms: u64,
        current: Option<TabPromptState>,
        now: Instant,
    ) -> Result<Option<PromptWaitOutcome>, AgentErrorCode> {
        let request_id = request_id.into();
        if request_id.is_empty() || request_id.chars().any(char::is_control) {
            return Err(AgentErrorCode::InvalidRequest);
        }
        if self.waiters.iter().any(|w| w.request_id == request_id) {
            return Err(AgentErrorCode::InvalidRequest);
        }
        let clamped_ms = timeout_ms.min(MAX_PROMPT_WAIT_TIMEOUT_MS);
        let waiter = PromptWaiter {
            request_id,
            tab_id,
            since_prompt_rev,
            started_at: now,
            deadline: now + Duration::from_millis(clamped_ms),
        };
        if let Some(outcome) = evaluate_waiter(&waiter, current, now) {
            return Ok(Some(outcome));
        }
        self.waiters.push(waiter);
        Ok(None)
    }

    #[allow(dead_code)]
    pub fn register(
        &mut self,
        request_id: impl Into<String>,
        tab_id: u64,
        since_prompt_rev: u64,
        timeout_ms: u64,
    ) -> Result<(), AgentErrorCode> {
        self.register_at(request_id, tab_id, since_prompt_rev, timeout_ms, Instant::now())
    }

    #[allow(dead_code)]
    pub fn register_at(
        &mut self,
        request_id: impl Into<String>,
        tab_id: u64,
        since_prompt_rev: u64,
        timeout_ms: u64,
        now: Instant,
    ) -> Result<(), AgentErrorCode> {
        let request_id = request_id.into();
        if request_id.is_empty() || request_id.chars().any(char::is_control) {
            return Err(AgentErrorCode::InvalidRequest);
        }
        if self.waiters.iter().any(|w| w.request_id == request_id) {
            return Err(AgentErrorCode::InvalidRequest);
        }
        let clamped_ms = timeout_ms.min(MAX_PROMPT_WAIT_TIMEOUT_MS);
        self.waiters.push(PromptWaiter {
            request_id,
            tab_id,
            since_prompt_rev,
            started_at: now,
            deadline: now + Duration::from_millis(clamped_ms),
        });
        Ok(())
    }

    pub fn poll(&mut self, states: &[TabPromptState]) -> Vec<PromptWaitOutcome> {
        self.poll_at(states, Instant::now())
    }

    pub fn poll_at(&mut self, states: &[TabPromptState], now: Instant) -> Vec<PromptWaitOutcome> {
        if self.waiters.is_empty() {
            return Vec::new();
        }
        let state_map: Option<HashMap<u64, TabPromptState>> = if states.len() > 8 {
            Some(states.iter().copied().map(|s| (s.tab_id, s)).collect())
        } else {
            None
        };
        let mut completed = Vec::new();
        let mut remaining = Vec::with_capacity(self.waiters.len());
        for waiter in self.waiters.drain(..) {
            let current = match &state_map {
                Some(map) => map.get(&waiter.tab_id).copied(),
                None => states.iter().copied().find(|s| s.tab_id == waiter.tab_id),
            };
            if let Some(outcome) = evaluate_waiter(&waiter, current, now) {
                completed.push(outcome);
            } else {
                remaining.push(waiter);
            }
        }
        self.waiters = remaining;
        completed
    }

    #[allow(dead_code)]
    pub fn cancel_tab(&mut self, tab_id: u64) -> Vec<PromptWaitOutcome> {
        self.cancel_tab_at(tab_id, Instant::now())
    }

    #[allow(dead_code)]
    pub fn cancel_tab_at(&mut self, tab_id: u64, now: Instant) -> Vec<PromptWaitOutcome> {
        let mut completed = Vec::new();
        let mut remaining = Vec::with_capacity(self.waiters.len());
        for waiter in self.waiters.drain(..) {
            if waiter.tab_id == tab_id {
                completed.push(PromptWaitOutcome {
                    request_id: waiter.request_id,
                    tab_id: waiter.tab_id,
                    reason: PromptWaitReason::Ended,
                    prompt_revision: waiter.since_prompt_rev,
                    ended: true,
                    privacy_held: false,
                    elapsed_ms: elapsed_millis(waiter.started_at, now),
                });
            } else {
                remaining.push(waiter);
            }
        }
        self.waiters = remaining;
        completed
    }

    pub fn cancel_request(&mut self, request_id: &str) -> bool {
        let before = self.waiters.len();
        self.waiters.retain(|waiter| waiter.request_id != request_id);
        self.waiters.len() != before
    }
}

fn elapsed_millis(started_at: Instant, now: Instant) -> u64 {
    let ms = now.saturating_duration_since(started_at).as_millis();
    ms.min(u128::from(u64::MAX)) as u64
}

fn evaluate_waiter(
    waiter: &PromptWaiter,
    current: Option<TabPromptState>,
    now: Instant,
) -> Option<PromptWaitOutcome> {
    if let Some(state) = current {
        let reason = if state.privacy_held {
            Some(PromptWaitReason::PrivacyHeld)
        } else if state.ended {
            Some(PromptWaitReason::Ended)
        } else if state.prompt_revision > waiter.since_prompt_rev {
            Some(PromptWaitReason::NewPrompt)
        } else if now >= waiter.deadline {
            Some(PromptWaitReason::Timeout)
        } else {
            None
        };
        return reason.map(|reason| PromptWaitOutcome {
            request_id: waiter.request_id.clone(),
            tab_id: waiter.tab_id,
            reason,
            prompt_revision: state.prompt_revision,
            ended: state.ended,
            privacy_held: state.privacy_held,
            elapsed_ms: elapsed_millis(waiter.started_at, now),
        });
    }
    if now >= waiter.deadline {
        return Some(PromptWaitOutcome {
            request_id: waiter.request_id.clone(),
            tab_id: waiter.tab_id,
            reason: PromptWaitReason::Timeout,
            prompt_revision: waiter.since_prompt_rev,
            ended: false,
            privacy_held: false,
            elapsed_ms: elapsed_millis(waiter.started_at, now),
        });
    }
    None
}


