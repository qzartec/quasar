use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static BREAKER_SEED_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardDescriptor {
    pub id: String,
    pub active: bool,
    pub manually_stopped: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraceSnapshot {
    pub cwd: Option<String>,
    pub active_forward_ids: Vec<String>,
    pub sftp_remote_path: Option<String>,
    pub has_unsaved_editor: bool,
}

impl GraceSnapshot {
    pub fn capture(
        cwd: Option<String>,
        forwards: &[ForwardDescriptor],
        sftp_remote_path: Option<String>,
        has_unsaved_editor: bool,
    ) -> Self {
        let mut seen = HashSet::new();
        let mut active_forward_ids = Vec::new();
        for entry in forwards {
            if entry.active
                && !entry.manually_stopped
                && !entry.id.is_empty()
                && seen.insert(entry.id.clone())
            {
                active_forward_ids.push(entry.id.clone());
            }
        }
        Self {
            cwd: cwd.filter(|dir| !dir.trim().is_empty()),
            active_forward_ids,
            sftp_remote_path: sftp_remote_path.filter(|path| !path.trim().is_empty()),
            has_unsaved_editor,
        }
    }

    pub fn forwards_to_restore(&self, current_forwards: &[ForwardDescriptor]) -> Vec<String> {
        let manually_stopped: HashSet<&str> = current_forwards
            .iter()
            .filter(|entry| entry.manually_stopped)
            .map(|entry| entry.id.as_str())
            .collect();
        self.active_forward_ids
            .iter()
            .filter(|id| !manually_stopped.contains(id.as_str()))
            .cloned()
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct ReconnectBreaker {
    connected_at: Option<Instant>,
    offline_attempts: u32,
    post_auth_flap_drops: u32,
    circuit_open: bool,
    immediate_delay: Duration,
    base_backoff: Duration,
    max_backoff: Duration,
    rng_state: u64,
}

impl Default for ReconnectBreaker {
    fn default() -> Self {
        Self::new()
    }
}

impl ReconnectBreaker {
    pub const MAX_UNSTABLE: u32 = 5;
    pub const MAX_OFFLINE_ATTEMPTS: u32 = 8;
    pub const STABLE_UPTIME: Duration = Duration::from_secs(60);
    pub const DEFAULT_IMMEDIATE_DELAY: Duration = Duration::from_millis(50);
    pub const MAX_IMMEDIATE_DELAY: Duration = Duration::from_millis(80);
    pub const BACKOFF_SCHEDULE_MS: [u64; 7] = [
        1_000, 2_000, 4_000, 8_000, 15_000, 30_000, 30_000,
    ];
    pub const JITTER_PERCENT: u64 = 20;

    pub fn new() -> Self {
        let seq = BREAKER_SEED_COUNTER.fetch_add(1, Ordering::Relaxed);
        let seed = seq
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(0xBF58_476D_1CE4_E5B9);
        Self::with_seed(seed)
    }

    pub fn with_seed(seed: u64) -> Self {
        Self {
            connected_at: None,
            offline_attempts: 0,
            post_auth_flap_drops: 0,
            circuit_open: false,
            immediate_delay: Self::DEFAULT_IMMEDIATE_DELAY,
            base_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
            rng_state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    pub fn record_connected(&mut self, now: Instant) {
        self.connected_at = Some(now);
        self.offline_attempts = 0;
        self.circuit_open = false;
    }

    #[allow(dead_code)]
    pub fn reset_manual(&mut self) {
        self.connected_at = None;
        self.offline_attempts = 0;
        self.post_auth_flap_drops = 0;
        self.circuit_open = false;
    }

    pub fn on_disconnect(&mut self, now: Instant) -> Option<Duration> {
        if let Some(connected_at) = self.connected_at.take() {
            if now.saturating_duration_since(connected_at) >= Self::STABLE_UPTIME {
                self.post_auth_flap_drops = 0;
                self.circuit_open = false;
            } else {
                self.post_auth_flap_drops = self.post_auth_flap_drops.saturating_add(1);
                if self.post_auth_flap_drops >= Self::MAX_UNSTABLE {
                    self.circuit_open = true;
                    return None;
                }
            }
            self.offline_attempts = 0;
        }
        if self.circuit_open {
            return None;
        }
        if self.offline_attempts >= Self::MAX_OFFLINE_ATTEMPTS {
            return None;
        }
        self.offline_attempts = self.offline_attempts.saturating_add(1);
        if self.offline_attempts == 1 {
            return Some(self.immediate_delay.min(Self::MAX_IMMEDIATE_DELAY));
        }
        let idx = ((self.offline_attempts - 2) as usize).min(Self::BACKOFF_SCHEDULE_MS.len() - 1);
        let scheduled_ms = Self::BACKOFF_SCHEDULE_MS[idx];
        let min_ms = self.base_backoff.as_millis().min(u128::from(u64::MAX)) as u64;
        let max_ms = self.max_backoff.as_millis().min(u128::from(u64::MAX)) as u64;
        let clamped_ms = scheduled_ms.clamp(min_ms.min(max_ms), max_ms.max(1));
        let jittered_ms = self.apply_jitter_ms(clamped_ms);
        Some(Duration::from_millis(jittered_ms))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        x
    }

    fn apply_jitter_ms(&mut self, base_ms: u64) -> u64 {
        if base_ms == 0 {
            return 0;
        }
        let span = base_ms.saturating_mul(Self::JITTER_PERCENT) / 100;
        if span == 0 {
            return base_ms;
        }
        let range = span.saturating_mul(2).saturating_add(1);
        let offset = self.next_u64() % range;
        base_ms.saturating_sub(span).saturating_add(offset).max(1)
    }

    pub fn is_open(&self) -> bool {
        self.circuit_open
    }

    #[allow(dead_code)]
    pub fn offline_attempts(&self) -> u32 {
        self.offline_attempts
    }

    #[allow(dead_code)]
    pub fn post_auth_flap_drops(&self) -> u32 {
        self.post_auth_flap_drops
    }

    
}



pub fn is_prod_environment_with_registry(
    environment: &str,
    registry: Option<&crate::env_labels::Registry>,
) -> bool {
    crate::env_labels::is_prod_environment(environment, registry)
}

pub fn posix_single_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

pub fn build_reconnect_cwd_command(cwd: &str) -> Option<String> {
    let trimmed = cwd.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(format!("cd -- {}\n", posix_single_quote(trimmed)))
}



pub fn build_post_reconnect_commands_with_registry(
    snapshot: &GraceSnapshot,
    environment: &str,
    registry: Option<&crate::env_labels::Registry>,
    interrupted_command: Option<&str>,
) -> Vec<String> {
    build_post_reconnect_commands_for_prod(
        snapshot,
        is_prod_environment_with_registry(environment, registry),
        interrupted_command,
    )
}

pub fn build_post_reconnect_commands_for_prod(
    snapshot: &GraceSnapshot,
    is_prod: bool,
    interrupted_command: Option<&str>,
) -> Vec<String> {
    let _ = (is_prod, interrupted_command);
    let mut commands = Vec::new();
    if let Some(cwd) = snapshot.cwd.as_deref() {
        if let Some(cd_cmd) = build_reconnect_cwd_command(cwd) {
            commands.push(cd_cmd);
        }
    }
    commands
}

pub fn extract_trailing_sgr_state(scrollback: &[u8]) -> Vec<u8> {
    let mut active_params: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < scrollback.len() {
        if scrollback[i] == 0x1b && i + 1 < scrollback.len() && scrollback[i + 1] == b'[' {
            let mut j = i + 2;
            while j < scrollback.len() && (0x30..=0x3f).contains(&scrollback[j]) {
                j += 1;
            }
            let param_end = j;
            while j < scrollback.len() && (0x20..=0x2f).contains(&scrollback[j]) {
                j += 1;
            }
            if j < scrollback.len() && (0x40..=0x7e).contains(&scrollback[j]) {
                if scrollback[j] == b'm' {
                    let params_str = std::str::from_utf8(&scrollback[i + 2..param_end])
                        .unwrap_or("");
                    if params_str.is_empty() {
                        active_params.clear();
                    } else {
                        let parts: Vec<&str> = params_str.split(';').collect();
                        let mut k = 0usize;
                        while k < parts.len() {
                            let token = parts[k];
                            if token.is_empty() || token == "0" {
                                active_params.clear();
                                k += 1;
                            } else if (token == "38" || token == "48") && k + 1 < parts.len() {
                                if parts[k + 1] == "5" && k + 2 < parts.len() {
                                    active_params.push(format!(
                                        "{};5;{}",
                                        token,
                                        parts[k + 2]
                                    ));
                                    k += 3;
                                } else if parts[k + 1] == "2" && k + 4 < parts.len() {
                                    active_params.push(format!(
                                        "{};2;{};{};{}",
                                        token,
                                        parts[k + 2],
                                        parts[k + 3],
                                        parts[k + 4]
                                    ));
                                    k += 5;
                                } else {
                                    active_params.push(token.to_owned());
                                    k += 1;
                                }
                            } else {
                                active_params.push(token.to_owned());
                                k += 1;
                            }
                        }
                    }
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    if active_params.is_empty() {
        Vec::new()
    } else {
        format!("\x1b[{}m", active_params.join(";")).into_bytes()
    }
}

#[allow(dead_code)]
pub fn strip_scrollback_clear_sequences(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && bytes[i + 1] == b'c' {
                i += 2;
                continue;
            }
            if i + 3 < bytes.len()
                && bytes[i + 1] == b'['
                && bytes[i + 2] == b'3'
                && bytes[i + 3] == b'J'
            {
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub fn format_reconnect_scrollback_marker(banner_text: &str, prior_scrollback: &[u8]) -> Vec<u8> {
    let clean_banner: String = banner_text
        .chars()
        .filter(|ch| !ch.is_control())
        .collect();
    let mut out = Vec::with_capacity(clean_banner.len() + 64);
    out.extend_from_slice(b"\r\n\x1b[0m\x1b[33m");
    out.extend_from_slice(clean_banner.as_bytes());
    out.extend_from_slice(b"\x1b[0m\r\n");
    out.extend_from_slice(&extract_trailing_sgr_state(prior_scrollback));
    out
}


