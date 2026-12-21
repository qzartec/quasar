use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const AGENT_CONFIG_FILE: &str = "agent-control-config.json";
pub const AGENT_AUDIT_CAPACITY: usize = 256;
pub const DEFAULT_MAX_REQUESTS_PER_SEC: u32 = 30;
pub const MIN_ALLOWED_REQUESTS_PER_SEC: u32 = 1;
pub const MAX_ALLOWED_REQUESTS_PER_SEC: u32 = 120;
pub const MAX_AUDIT_FIELD_CHARS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentControlConfig {
    pub enabled: bool,
    pub read_only_mode: bool,
    pub allow_terminal_read: bool,
    pub allow_terminal_input: bool,
    pub allow_ui_invoke: bool,
    pub allow_screenshots: bool,
    pub max_requests_per_sec: u32,
}

impl Default for AgentControlConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            read_only_mode: true,
            allow_terminal_read: true,
            allow_terminal_input: false,
            allow_ui_invoke: true,
            allow_screenshots: false,
            max_requests_per_sec: DEFAULT_MAX_REQUESTS_PER_SEC,
        }
    }
}

impl AgentControlConfig {
    pub fn effective_max_requests_per_sec(&self) -> u32 {
        self.max_requests_per_sec
            .clamp(MIN_ALLOWED_REQUESTS_PER_SEC, MAX_ALLOWED_REQUESTS_PER_SEC)
    }

    pub fn normalized(&self) -> Self {
        let mut copy = self.clone();
        copy.max_requests_per_sec = copy.effective_max_requests_per_sec();
        copy
    }

    pub fn load() -> Result<Self> {
        let loaded: Self = crate::storage::load(AGENT_CONFIG_FILE)?;
        Ok(loaded.normalized())
    }

    pub fn load_or_default() -> Self {
        match Self::load() {
            Ok(config) => config,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Failed to load agent control config; failing closed to default disabled state"
                );
                Self::default()
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        crate::storage::save(AGENT_CONFIG_FILE, &self.normalized())
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        let loaded: Self = crate::storage::read_json(path)?;
        Ok(loaded.normalized())
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        crate::storage::write_json(path, &self.normalized())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentActionClass {
    ReadOnly,
    TerminalRead,
    NavigateUi,
    MutateUi,
    TerminalInput,
    Screenshot,
    ForbiddenSecret,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentDenial {
    DisabledByPolicy,
    DisabledByUser,
    ReadOnlyMode,
    TerminalReadDisabled,
    TerminalInputDisabled,
    UiInvokeDisabled,
    ScreenshotsDisabled,
    SecretWindowBlocked,
    SecretControlBlocked,
    ProtectedModalBlocked,
    RateLimited,
}

impl AgentDenial {
    pub fn code(self) -> &'static str {
        match self {
            Self::DisabledByPolicy => "disabled_by_policy",
            Self::DisabledByUser => "disabled_by_user",
            Self::ReadOnlyMode => "read_only_mode",
            Self::TerminalReadDisabled => "terminal_read_disabled",
            Self::TerminalInputDisabled => "terminal_input_disabled",
            Self::UiInvokeDisabled => "ui_invoke_disabled",
            Self::ScreenshotsDisabled => "screenshots_disabled",
            Self::SecretWindowBlocked => "secret_window_blocked",
            Self::SecretControlBlocked => "secret_control_blocked",
            Self::ProtectedModalBlocked => "protected_modal_blocked",
            Self::RateLimited => "rate_limited",
        }
    }

    pub fn is_policy_block(self) -> bool {
        matches!(self, Self::DisabledByPolicy)
    }

    pub fn is_secret_block(self) -> bool {
        matches!(self, Self::SecretWindowBlocked | Self::SecretControlBlocked)
    }
}

impl fmt::Display for AgentDenial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for AgentDenial {}

pub fn effective_agent_control_allowed(
    policy: &crate::enterprise_policy::Policy,
    config: &AgentControlConfig,
) -> bool {
    policy.local_cli_ctl
        && policy.allow_agent_control
        && !policy.is_airgapped()
        && config.enabled
}

pub fn authorize_agent_call(
    policy: &crate::enterprise_policy::Policy,
    config: &AgentControlConfig,
    action_class: AgentActionClass,
    target_window_security: crate::ui_automation::WindowSecurityClass,
    target_node_security: Option<crate::ui_automation::UiNodeSecurityClass>,
) -> std::result::Result<(), AgentDenial> {
    use crate::ui_automation::{UiNodeSecurityClass, WindowSecurityClass};

    if policy.is_airgapped() || !policy.local_cli_ctl || !policy.allow_agent_control {
        return Err(AgentDenial::DisabledByPolicy);
    }

    if !config.enabled {
        return Err(AgentDenial::DisabledByUser);
    }

    if action_class == AgentActionClass::ForbiddenSecret {
        return Err(AgentDenial::SecretControlBlocked);
    }

    match target_window_security {
        WindowSecurityClass::SecretVault | WindowSecurityClass::AuthChallenge => {
            return Err(AgentDenial::SecretWindowBlocked);
        }
        WindowSecurityClass::ProtectedConfirm => {
            if matches!(
                action_class,
                AgentActionClass::MutateUi
                    | AgentActionClass::NavigateUi
                    | AgentActionClass::TerminalInput
            ) {
                return Err(AgentDenial::ProtectedModalBlocked);
            }
        }
        WindowSecurityClass::Normal => {}
    }

    if let Some(node_security) = target_node_security {
        match node_security {
            UiNodeSecurityClass::ForbiddenVault | UiNodeSecurityClass::MaskedSecret => {
                return Err(AgentDenial::SecretControlBlocked);
            }
            UiNodeSecurityClass::ProtectedModal => {
                if matches!(
                    action_class,
                    AgentActionClass::MutateUi
                        | AgentActionClass::NavigateUi
                        | AgentActionClass::TerminalInput
                ) {
                    return Err(AgentDenial::ProtectedModalBlocked);
                }
            }
            UiNodeSecurityClass::Public => {}
        }
    }

    match action_class {
        AgentActionClass::ReadOnly => Ok(()),
        AgentActionClass::TerminalRead => {
            if config.allow_terminal_read {
                Ok(())
            } else {
                Err(AgentDenial::TerminalReadDisabled)
            }
        }
        AgentActionClass::Screenshot => {
            if config.allow_screenshots {
                Ok(())
            } else {
                Err(AgentDenial::ScreenshotsDisabled)
            }
        }
        AgentActionClass::NavigateUi => {
            if config.read_only_mode {
                Err(AgentDenial::ReadOnlyMode)
            } else {
                Ok(())
            }
        }
        AgentActionClass::MutateUi => {
            if config.read_only_mode {
                Err(AgentDenial::ReadOnlyMode)
            } else if !config.allow_ui_invoke {
                Err(AgentDenial::UiInvokeDisabled)
            } else {
                Ok(())
            }
        }
        AgentActionClass::TerminalInput => {
            if config.read_only_mode {
                Err(AgentDenial::ReadOnlyMode)
            } else if !config.allow_terminal_input {
                Err(AgentDenial::TerminalInputDisabled)
            } else {
                Ok(())
            }
        }
        AgentActionClass::ForbiddenSecret => Err(AgentDenial::SecretControlBlocked),
    }
}

#[derive(Clone, Debug)]
pub struct TokenBucketRateLimiter {
    capacity: f64,
    tokens: f64,
    refill_per_sec: f64,
    last_refill: Instant,
}

impl TokenBucketRateLimiter {
    pub fn new(max_requests_per_sec: u32) -> Self {
        Self::new_at(max_requests_per_sec, Instant::now())
    }

    pub fn new_at(max_requests_per_sec: u32, now: Instant) -> Self {
        let clamped = max_requests_per_sec
            .clamp(MIN_ALLOWED_REQUESTS_PER_SEC, MAX_ALLOWED_REQUESTS_PER_SEC);
        let rate = f64::from(clamped);
        Self {
            capacity: rate,
            tokens: rate,
            refill_per_sec: rate,
            last_refill: now,
        }
    }

    pub fn set_rate(&mut self, max_requests_per_sec: u32) {
        let clamped = max_requests_per_sec
            .clamp(MIN_ALLOWED_REQUESTS_PER_SEC, MAX_ALLOWED_REQUESTS_PER_SEC);
        let rate = f64::from(clamped);
        self.capacity = rate;
        self.refill_per_sec = rate;
        if self.tokens > self.capacity {
            self.tokens = self.capacity;
        }
    }

    pub fn rate_per_sec(&self) -> u32 {
        self.capacity.round() as u32
    }

    pub fn try_acquire(&mut self) -> bool {
        self.try_acquire_at(Instant::now())
    }

    pub fn try_acquire_at(&mut self, now: Instant) -> bool {
        if now >= self.last_refill {
            let elapsed = now.duration_since(self.last_refill).as_secs_f64();
            self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity);
            self.last_refill = now;
        }
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    pub fn available_tokens(&self) -> u32 {
        self.tokens.max(0.0).floor() as u32
    }

    pub fn reset_at(&mut self, now: Instant) {
        self.tokens = self.capacity;
        self.last_refill = now;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAuditEntry {
    pub unix_ms: u64,
    pub request_id: String,
    pub method: String,
    pub action_class: AgentActionClass,
    pub allowed: bool,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct AgentAuditLog {
    capacity: usize,
    entries: VecDeque<AgentAuditEntry>,
    total_recorded: u64,
}

impl Default for AgentAuditLog {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentAuditLog {
    pub fn new() -> Self {
        Self::with_capacity(AGENT_AUDIT_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            entries: VecDeque::with_capacity(cap),
            total_recorded: 0,
        }
    }

    pub fn record(
        &mut self,
        request_id: &str,
        method: &str,
        action_class: AgentActionClass,
        allowed: bool,
        reason: &str,
    ) {
        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.record_at(unix_ms, request_id, method, action_class, allowed, reason);
    }

    pub fn record_at(
        &mut self,
        unix_ms: u64,
        request_id: &str,
        method: &str,
        action_class: AgentActionClass,
        allowed: bool,
        reason: &str,
    ) {
        self.push_entry(AgentAuditEntry {
            unix_ms,
            request_id: request_id.to_string(),
            method: method.to_string(),
            action_class,
            allowed,
            reason: reason.to_string(),
        });
    }

    pub fn push_entry(&mut self, entry: AgentAuditEntry) {
        let sanitized = AgentAuditEntry {
            unix_ms: entry.unix_ms,
            request_id: sanitize_audit_field(&entry.request_id, MAX_AUDIT_FIELD_CHARS),
            method: sanitize_audit_field(&entry.method, MAX_AUDIT_FIELD_CHARS),
            action_class: entry.action_class,
            allowed: entry.allowed,
            reason: sanitize_audit_field(&entry.reason, MAX_AUDIT_FIELD_CHARS),
        };
        if self.entries.len() == self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(sanitized);
        self.total_recorded = self.total_recorded.saturating_add(1);
    }

    pub fn entries(&self) -> Vec<AgentAuditEntry> {
        self.entries.iter().cloned().collect()
    }

    pub fn recent(&self, limit: usize) -> Vec<AgentAuditEntry> {
        self.entries.iter().rev().take(limit).cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn total_recorded(&self) -> u64 {
        self.total_recorded
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

pub fn sanitize_audit_field(raw: &str, max_chars: usize) -> String {
    let redacted = crate::ai_security::redact_text(raw);
    let mut cleaned = String::with_capacity(redacted.len().min(max_chars.saturating_mul(4)));
    let mut count = 0usize;
    for ch in redacted.chars() {
        let mapped = match ch {
            '\r' | '\n' | '\t' => Some(' '),
            c if c.is_control()
                || matches!(
                    c,
                    '\u{061c}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{feff}'
                ) =>
            {
                None
            }
            c => Some(c),
        };
        if let Some(safe_ch) = mapped {
            if count >= max_chars {
                break;
            }
            cleaned.push(safe_ch);
            count += 1;
        }
    }
    cleaned
}


