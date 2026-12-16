use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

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
    
    
}

impl GraceSnapshot {
    pub fn capture(
        cwd: Option<String>,
        forwards: &[ForwardDescriptor],
        sftp_remote_path: Option<String>,
        has_unsaved_editor: bool,
    ) -> Self {
        #[cfg(not(test))]
        let _ = (sftp_remote_path, has_unsaved_editor);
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
    unstable_drops: u32,
    circuit_open: bool,
    base_backoff: Duration,
    max_backoff: Duration,
}

impl Default for ReconnectBreaker {
    fn default() -> Self {
        Self::new()
    }
}

impl ReconnectBreaker {
    pub const MAX_UNSTABLE: u32 = 5;
    pub const STABLE_UPTIME: Duration = Duration::from_secs(60);

    pub fn new() -> Self {
        Self {
            connected_at: None,
            unstable_drops: 0,
            circuit_open: false,
            base_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
        }
    }

    pub fn record_connected(&mut self, now: Instant) {
        self.connected_at = Some(now);
        self.circuit_open = false;
    }

    pub fn on_disconnect(&mut self, now: Instant) -> Option<Duration> {
        if let Some(connected_at) = self.connected_at.take() {
            if now.saturating_duration_since(connected_at) >= Self::STABLE_UPTIME {
                self.unstable_drops = 0;
                self.circuit_open = false;
            }
        }
        if self.circuit_open {
            return None;
        }
        self.unstable_drops = self.unstable_drops.saturating_add(1);
        if self.unstable_drops >= Self::MAX_UNSTABLE {
            self.circuit_open = true;
            return None;
        }
        let shift = self.unstable_drops.saturating_sub(1).min(10);
        let factor = 1u32 << shift;
        let delay = self
            .base_backoff
            .saturating_mul(factor)
            .min(self.max_backoff);
        Some(delay)
    }

    pub fn is_open(&self) -> bool {
        self.circuit_open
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
    let mut commands = Vec::new();
    if let Some(cwd) = snapshot.cwd.as_deref() {
        if let Some(cd_cmd) = build_reconnect_cwd_command(cwd) {
            commands.push(cd_cmd);
        }
    }
    if !is_prod {
        if let Some(cmd) = interrupted_command {
            let trimmed = cmd.trim();
            if !trimmed.is_empty() && !trimmed.chars().any(char::is_control) {
                commands.push(format!("{trimmed}\n"));
            }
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


