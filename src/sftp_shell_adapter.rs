use std::collections::HashMap;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub const SUDO_PROMPT_MARKER: &str = "[QUASAR_SUDO]";
pub const POSIX_SHELL_RUNNER: &str = "exec sh -s";
pub const DEFAULT_STAT_CACHE_TTL_SECS: u64 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SudoLeaseError {
    InvalidPassword,
    ProdConfirmationRequired,
    AuthFailedNoRetry,
    Expired,
    InvalidServerPath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SudoStderrEvent {
    Prompt,
    AuthFailure,
    Other,
}

pub struct SftpSudoLease {
    password: Zeroizing<String>,
    sftp_server_path: String,
    prod_environment: bool,
    prod_confirmed: bool,
    pub sudo_failed: bool,
    created_at: Instant,
    ttl: Duration,
}

impl SftpSudoLease {
    pub fn new(
        password: Zeroizing<String>,
        sftp_server_path: impl Into<String>,
        prod_environment: bool,
        ttl: Duration,
    ) -> Result<Self, SudoLeaseError> {
        validate_sudo_password(&password)?;
        let server_path = sftp_server_path.into();
        if !is_valid_server_path(&server_path) {
            return Err(SudoLeaseError::InvalidServerPath);
        }
        Ok(Self {
            password,
            sftp_server_path: server_path,
            prod_environment,
            prod_confirmed: false,
            sudo_failed: false,
            created_at: Instant::now(),
            ttl,
        })
    }

    pub fn confirm_prod(&mut self) {
        self.prod_confirmed = true;
    }

    pub fn record_auth_failure(&mut self) {
        self.sudo_failed = true;
        self.password = Zeroizing::new(String::new());
    }

    pub fn can_attempt_at(&self, now: Instant) -> Result<(), SudoLeaseError> {
        if self.sudo_failed {
            return Err(SudoLeaseError::AuthFailedNoRetry);
        }
        if self.prod_environment && !self.prod_confirmed {
            return Err(SudoLeaseError::ProdConfirmationRequired);
        }
        if now.saturating_duration_since(self.created_at) > self.ttl {
            return Err(SudoLeaseError::Expired);
        }
        validate_sudo_password(&self.password)?;
        Ok(())
    }

    pub fn can_attempt(&self) -> Result<(), SudoLeaseError> {
        self.can_attempt_at(Instant::now())
    }

    pub fn build_non_pty_command(&self) -> Result<Vec<String>, SudoLeaseError> {
        self.can_attempt()?;
        Ok(vec![
            "sudo".to_owned(),
            "-k".to_owned(),
            "-S".to_owned(),
            "-p".to_owned(),
            SUDO_PROMPT_MARKER.to_owned(),
            "--".to_owned(),
            self.sftp_server_path.clone(),
        ])
    }

    pub fn password_stdin_line(&self) -> Result<Zeroizing<String>, SudoLeaseError> {
        self.can_attempt()?;
        Ok(Zeroizing::new(format!("{}\n", &*self.password)))
    }
}

pub fn validate_sudo_password(password: &str) -> Result<(), SudoLeaseError> {
    if password.is_empty()
        || password.contains('\n')
        || password.contains('\r')
        || password.contains('\0')
    {
        return Err(SudoLeaseError::InvalidPassword);
    }
    Ok(())
}

fn is_valid_server_path(path: &str) -> bool {
    !path.is_empty()
        && path.starts_with('/')
        && !path.contains('\0')
        && !path.contains('\n')
        && !path.contains('\r')
        && !path.chars().any(char::is_whitespace)
}

pub fn classify_sudo_stderr(stderr_chunk: &str) -> SudoStderrEvent {
    if stderr_chunk.contains(SUDO_PROMPT_MARKER) {
        return SudoStderrEvent::Prompt;
    }
    let lower = stderr_chunk.to_ascii_lowercase();
    if lower.contains("sorry, try again")
        || lower.contains("incorrect password")
        || lower.contains("authentication failure")
        || lower.contains("not in the sudoers")
        || lower.contains("permission denied")
    {
        return SudoStderrEvent::AuthFailure;
    }
    SudoStderrEvent::Other
}

pub fn encode_octal_posix_script(script: &str) -> String {
    let mut out = String::with_capacity(10 + script.len() * 4);
    out.push_str("printf '");
    for b in script.as_bytes() {
        out.push('\\');
        out.push(char::from(b'0' + ((b >> 6) & 7)));
        out.push(char::from(b'0' + ((b >> 3) & 7)));
        out.push(char::from(b'0' + (b & 7)));
    }
    out.push('\'');
    out
}



pub fn sanitize_posix_arg_path(path: &str) -> Result<String, &'static str> {
    if path.is_empty() || path.contains('\0') {
        return Err("invalid_posix_path");
    }
    if path.starts_with('-') {
        Ok(format!("./{path}"))
    } else {
        Ok(path.to_owned())
    }
}

pub fn build_framed_posix_script(op_id: u64, body: &str) -> (String, String, String) {
    let start_marker = format!("__QUASAR_SH_BEGIN_{op_id}__");
    let end_marker = format!("__QUASAR_SH_END_{op_id}__");
    let script = format!(
        "printf '%s\\n' '{start_marker}'\n{body}\nprintf '\\n%s\\n' '{end_marker}'\n"
    );
    (start_marker, end_marker, script)
}

pub fn extract_framed_output<'a>(
    raw_stdout: &'a str,
    start_marker: &str,
    end_marker: &str,
) -> Option<&'a str> {
    let begin_pos = raw_stdout.find(start_marker)? + start_marker.len();
    let after_begin = &raw_stdout[begin_pos..];
    let payload_start = after_begin
        .strip_prefix("\r\n")
        .or_else(|| after_begin.strip_prefix('\n'))
        .unwrap_or(after_begin);
    let end_pos = payload_start.find(end_marker)?;
    let payload = &payload_start[..end_pos];
    Some(
        payload
            .strip_suffix("\r\n")
            .or_else(|| payload.strip_suffix('\n'))
            .unwrap_or(payload),
    )
}



#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedStat {
    pub size: u64,
    pub modified: Option<u64>,
    pub mode: Option<u32>,
    pub directory: bool,
}

pub struct StatCache {
    
    entries: HashMap<(String, bool), (Instant, CachedStat)>,
}

impl Default for StatCache {
    fn default() -> Self {
        Self::new(Duration::from_secs(DEFAULT_STAT_CACHE_TTL_SECS))
    }
}

impl StatCache {
    pub fn new(ttl: Duration) -> Self {
        #[cfg(not(test))]
        let _ = ttl;
        Self {
            
            entries: HashMap::new(),
        }
    }

    

    pub fn insert_at(&mut self, path: impl Into<String>, lstat: bool, stat: CachedStat, now: Instant) {
        let key = (path.into(), lstat);
        if let Some((ts, existing)) = self.entries.get_mut(&key) {
            if existing.size == stat.size
                && existing.modified == stat.modified
                && existing.mode == stat.mode
                && existing.directory == stat.directory
            {
                *ts = now;
                return;
            }
        }
        self.entries.insert(key, (now, stat));
    }

    

    pub fn invalidate(&mut self, path: &str) {
        self.entries.remove(&(path.to_owned(), false));
        self.entries.remove(&(path.to_owned(), true));
    }
}

fn normalize_posix_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let replaced = trimmed.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            parts.pop();
        } else {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        Some("/".to_owned())
    } else {
        Some(format!("/{}", parts.join("/")))
    }
}

fn strip_synology_volume_prefix(normalized: &str) -> Option<String> {
    let rest = normalized.strip_prefix("/volume")?;
    let (vol_tag, remainder) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    let digits_part = vol_tag
        .strip_prefix("USB")
        .or_else(|| vol_tag.strip_prefix("SATA"))
        .unwrap_or(vol_tag);
    if digits_part.is_empty() || !digits_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if remainder.is_empty() {
        Some("/".to_owned())
    } else {
        Some(remainder.to_owned())
    }
}

pub fn map_shell_cwd_to_sftp_path(shell_cwd: &str, sftp_root_prefix: Option<&str>) -> String {
    let Some(normalized) = normalize_posix_path(shell_cwd) else {
        return "/".to_owned();
    };
    if let Some(prefix_raw) = sftp_root_prefix {
        if let Some(prefix) = normalize_posix_path(prefix_raw) {
            if prefix != "/" {
                if normalized == prefix {
                    return "/".to_owned();
                }
                if let Some(rest) = normalized.strip_prefix(&prefix) {
                    if rest.starts_with('/') {
                        return rest.to_owned();
                    }
                }
            }
        }
    }
    if let Some(mapped) = strip_synology_volume_prefix(&normalized) {
        return mapped;
    }
    normalized
}

#[derive(Clone, Debug)]
pub struct ShellCwdMapper {
    sftp_root_prefix: Option<String>,
    last_valid_path: String,
}

impl ShellCwdMapper {
    pub fn new(sftp_root_prefix: Option<String>, initial_path: impl Into<String>) -> Self {
        let initial = initial_path.into();
        let valid = if initial.starts_with('/') {
            initial
        } else {
            "/".to_owned()
        };
        Self {
            sftp_root_prefix,
            last_valid_path: valid,
        }
    }

    

    pub fn resolve(&mut self, shell_cwd: &str) -> &str {
        let trimmed = shell_cwd.trim();
        if trimmed.is_empty()
            || !trimmed.starts_with('/')
            || trimmed.contains('\0')
            || trimmed.contains('\n')
            || trimmed.contains('\r')
        {
            return &self.last_valid_path;
        }
        let mapped = map_shell_cwd_to_sftp_path(trimmed, self.sftp_root_prefix.as_deref());
        self.last_valid_path = mapped;
        &self.last_valid_path
    }
}


