use crate::connection_errors::{FailureCategory, RecoveryAttemptRecord};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const DEFAULT_MAX_OFFLINE_ATTEMPTS: u16 = 8;
pub const DEFAULT_MAX_POST_AUTH_FLAP_DROPS: u16 = 5;
pub const DEFAULT_STABLE_UPTIME_SECS: u64 = 60;
pub const DEFAULT_IMMEDIATE_DELAY_MS: u64 = 50;
pub const MAX_IMMEDIATE_DELAY_MS: u64 = 80;
pub const DEFAULT_JITTER_PERCENT: u8 = 20;
pub const NETWORK_WATCH_WAKE_DELAY_MS: u64 = 150;
pub const DEFAULT_BACKOFF_SCHEDULE_MS: [u64; 7] = [
    1_000, 2_000, 4_000, 8_000, 15_000, 30_000, 30_000,
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResilientSessionConfig {
    pub max_offline_attempts: u16,
    pub max_post_auth_flap_drops: u16,
    pub stable_uptime_secs: u64,
    pub immediate_delay_ms: u64,
    pub jitter_percent: u8,
    pub retry_initial_connect: bool,
}

impl Default for ResilientSessionConfig {
    fn default() -> Self {
        Self {
            max_offline_attempts: DEFAULT_MAX_OFFLINE_ATTEMPTS,
            max_post_auth_flap_drops: DEFAULT_MAX_POST_AUTH_FLAP_DROPS,
            stable_uptime_secs: DEFAULT_STABLE_UPTIME_SECS,
            immediate_delay_ms: DEFAULT_IMMEDIATE_DELAY_MS,
            jitter_percent: DEFAULT_JITTER_PERCENT,
            retry_initial_connect: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPhase {
    Connecting,
    Connected,
    ReconnectingImmediate,
    ReconnectingBackoff,
    AwaitingVaultOrAuth,
    RecoveryExhausted,
    FatalError,
    ClosedByUser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExhaustedReason {
    OfflineBudgetExhausted,
    PostAuthFlapCircuitOpen,
    InitialConnectNotRetryable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconnectDecision {
    RetryAfter {
        attempt: u16,
        max_attempts: u16,
        delay: Duration,
        next_attempt_at: Instant,
        immediate: bool,
    },
    AwaitVaultOrAuth,
    StopFatal {
        category: FailureCategory,
    },
    Exhausted {
        reason: ExhaustedReason,
        offline_attempts: u16,
        post_auth_flap_drops: u16,
    },
}

#[derive(Clone, Debug)]
pub struct ResilientSessionEngine {
    config: ResilientSessionConfig,
    phase: SessionPhase,
    ever_authenticated: bool,
    authenticated_at: Option<Instant>,
    offline_attempts: u16,
    post_auth_flap_drops: u16,
    circuit_open: bool,
    next_attempt_at: Option<Instant>,
    disconnect_started_at: Option<Instant>,
    rng_state: u64,
    attempts: Vec<RecoveryAttemptRecord>,
}

impl ResilientSessionEngine {
    pub fn new(session_seed: u64, config: ResilientSessionConfig) -> Self {
        let seed = if session_seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            session_seed
        };
        Self {
            config,
            phase: SessionPhase::Connecting,
            ever_authenticated: false,
            authenticated_at: None,
            offline_attempts: 0,
            post_auth_flap_drops: 0,
            circuit_open: false,
            next_attempt_at: None,
            disconnect_started_at: None,
            rng_state: seed,
            attempts: Vec::new(),
        }
    }

    pub fn with_defaults(session_seed: u64) -> Self {
        Self::new(session_seed, ResilientSessionConfig::default())
    }

    pub fn config(&self) -> &ResilientSessionConfig {
        &self.config
    }

    pub fn phase(&self) -> SessionPhase {
        self.phase
    }

    pub fn offline_attempts(&self) -> u16 {
        self.offline_attempts
    }

    pub fn post_auth_flap_drops(&self) -> u16 {
        self.post_auth_flap_drops
    }

    pub fn is_circuit_open(&self) -> bool {
        self.circuit_open
    }

    pub fn ever_authenticated(&self) -> bool {
        self.ever_authenticated
    }

    pub fn is_recovering(&self) -> bool {
        matches!(
            self.phase,
            SessionPhase::ReconnectingImmediate
                | SessionPhase::ReconnectingBackoff
                | SessionPhase::AwaitingVaultOrAuth
        )
    }

    pub fn next_attempt_at(&self) -> Option<Instant> {
        self.next_attempt_at
    }

    pub fn disconnect_started_at(&self) -> Option<Instant> {
        self.disconnect_started_at
    }

    pub fn attempts(&self) -> &[RecoveryAttemptRecord] {
        &self.attempts
    }

    pub fn is_attempt_due(&self, now: Instant) -> bool {
        self.next_attempt_at.is_some_and(|at| now >= at)
    }

    pub fn time_until_next_attempt(&self, now: Instant) -> Option<Duration> {
        self.next_attempt_at
            .map(|at| at.saturating_duration_since(now))
    }

    pub fn record_authenticated(&mut self, now: Instant) {
        self.phase = SessionPhase::Connected;
        self.ever_authenticated = true;
        self.authenticated_at = Some(now);
        self.offline_attempts = 0;
        self.next_attempt_at = None;
        self.disconnect_started_at = None;
    }

    pub fn check_stable_uptime(&mut self, now: Instant) -> bool {
        if self.phase != SessionPhase::Connected {
            return false;
        }
        let stable = Duration::from_secs(self.config.stable_uptime_secs);
        if self
            .authenticated_at
            .is_some_and(|at| now.saturating_duration_since(at) >= stable)
        {
            self.post_auth_flap_drops = 0;
            self.circuit_open = false;
            return true;
        }
        false
    }

    pub fn on_closed_by_user(&mut self) {
        self.phase = SessionPhase::ClosedByUser;
        self.next_attempt_at = None;
        self.authenticated_at = None;
    }

    pub fn on_vault_locked(&mut self) {
        self.phase = SessionPhase::AwaitingVaultOrAuth;
        self.next_attempt_at = None;
    }

    pub fn on_vault_or_auth_ready(&mut self, now: Instant) -> Option<ReconnectDecision> {
        if self.phase != SessionPhase::AwaitingVaultOrAuth {
            return None;
        }
        let delay = Duration::from_millis(self.config.immediate_delay_ms.min(MAX_IMMEDIATE_DELAY_MS));
        let next_attempt_at = now + delay;
        self.phase = SessionPhase::ReconnectingImmediate;
        self.next_attempt_at = Some(next_attempt_at);
        Some(ReconnectDecision::RetryAfter {
            attempt: self.offline_attempts.max(1),
            max_attempts: self.config.max_offline_attempts,
            delay,
            next_attempt_at,
            immediate: true,
        })
    }

    pub fn on_network_change(&mut self, now: Instant) -> bool {
        if self.phase != SessionPhase::ReconnectingBackoff {
            return false;
        }
        let wake_at = now + Duration::from_millis(NETWORK_WATCH_WAKE_DELAY_MS);
        let should_update = self
            .next_attempt_at
            .is_none_or(|scheduled| wake_at < scheduled);
        if should_update {
            self.next_attempt_at = Some(wake_at);
            return true;
        }
        false
    }

    pub fn reset_manual(&mut self) {
        self.offline_attempts = 0;
        self.post_auth_flap_drops = 0;
        self.circuit_open = false;
        self.authenticated_at = None;
        self.next_attempt_at = None;
        self.disconnect_started_at = None;
        self.attempts.clear();
        self.phase = SessionPhase::Connecting;
    }

    pub fn on_failure(
        &mut self,
        now: Instant,
        category: FailureCategory,
        outcome_code: &str,
        action_summary: &str,
    ) -> ReconnectDecision {
        if category.is_non_retryable_stop_guard() {
            self.phase = if matches!(category, FailureCategory::UserCancelled) {
                SessionPhase::ClosedByUser
            } else {
                SessionPhase::FatalError
            };
            self.next_attempt_at = None;
            self.authenticated_at = None;
            return ReconnectDecision::StopFatal { category };
        }

        if matches!(category, FailureCategory::AuthTokenExpiredRefreshable) {
            self.phase = SessionPhase::AwaitingVaultOrAuth;
            self.next_attempt_at = None;
            return ReconnectDecision::AwaitVaultOrAuth;
        }

        if self.phase == SessionPhase::Connected {
            let uptime = self
                .authenticated_at
                .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
            self.authenticated_at = None;
            let stable = Duration::from_secs(self.config.stable_uptime_secs);
            if uptime >= stable {
                self.post_auth_flap_drops = 0;
                self.circuit_open = false;
            } else {
                self.post_auth_flap_drops = self.post_auth_flap_drops.saturating_add(1);
                if self.post_auth_flap_drops >= self.config.max_post_auth_flap_drops {
                    self.circuit_open = true;
                    self.phase = SessionPhase::RecoveryExhausted;
                    self.next_attempt_at = None;
                    return ReconnectDecision::Exhausted {
                        reason: ExhaustedReason::PostAuthFlapCircuitOpen,
                        offline_attempts: self.offline_attempts,
                        post_auth_flap_drops: self.post_auth_flap_drops,
                    };
                }
            }
            self.offline_attempts = 0;
            self.disconnect_started_at = Some(now);
            self.attempts.clear();
        } else {
            if !self.ever_authenticated && !self.config.retry_initial_connect {
                self.phase = SessionPhase::RecoveryExhausted;
                self.next_attempt_at = None;
                return ReconnectDecision::Exhausted {
                    reason: ExhaustedReason::InitialConnectNotRetryable,
                    offline_attempts: self.offline_attempts,
                    post_auth_flap_drops: self.post_auth_flap_drops,
                };
            }
            if self.circuit_open {
                self.phase = SessionPhase::RecoveryExhausted;
                self.next_attempt_at = None;
                return ReconnectDecision::Exhausted {
                    reason: ExhaustedReason::PostAuthFlapCircuitOpen,
                    offline_attempts: self.offline_attempts,
                    post_auth_flap_drops: self.post_auth_flap_drops,
                };
            }
            if self.disconnect_started_at.is_none() {
                self.disconnect_started_at = Some(now);
            }
        }

        if self.offline_attempts >= self.config.max_offline_attempts {
            self.phase = SessionPhase::RecoveryExhausted;
            self.next_attempt_at = None;
            return ReconnectDecision::Exhausted {
                reason: ExhaustedReason::OfflineBudgetExhausted,
                offline_attempts: self.offline_attempts,
                post_auth_flap_drops: self.post_auth_flap_drops,
            };
        }

        self.offline_attempts = self.offline_attempts.saturating_add(1);
        let attempt = self.offline_attempts;
        let (immediate, mut delay_ms) = if attempt == 1 {
            self.phase = SessionPhase::ReconnectingImmediate;
            (true, self.config.immediate_delay_ms.min(MAX_IMMEDIATE_DELAY_MS))
        } else {
            self.phase = SessionPhase::ReconnectingBackoff;
            let idx = usize::from(attempt - 2).min(DEFAULT_BACKOFF_SCHEDULE_MS.len() - 1);
            let base = DEFAULT_BACKOFF_SCHEDULE_MS[idx];
            (false, self.apply_jitter(base))
        };

        if let Some(retry_after) = category.retry_after_ms() {
            delay_ms = delay_ms.max(retry_after);
        }

        let delay = Duration::from_millis(delay_ms);
        let next_attempt_at = now + delay;
        self.next_attempt_at = Some(next_attempt_at);
        self.attempts.push(RecoveryAttemptRecord {
            attempt,
            delay_ms,
            action_summary: action_summary.to_owned(),
            outcome_code: outcome_code.to_owned(),
        });

        ReconnectDecision::RetryAfter {
            attempt,
            max_attempts: self.config.max_offline_attempts,
            delay,
            next_attempt_at,
            immediate,
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        if x == 0 {
            x = 0x9E37_79B9_7F4A_7C15;
        }
        self.rng_state = x;
        x
    }

    fn apply_jitter(&mut self, base_ms: u64) -> u64 {
        let pct = u64::from(self.config.jitter_percent.min(50));
        if pct == 0 || base_ms == 0 {
            return base_ms;
        }
        let span = pct.saturating_mul(2);
        let roll = self.next_u64() % (span + 1);
        let factor_pct = 100u64.saturating_sub(pct).saturating_add(roll);
        base_ms.saturating_mul(factor_pct) / 100
    }
}


