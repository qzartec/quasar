use std::time::{Duration, Instant};

pub const NEEDS_INPUT_IDLE_DELAY: Duration = Duration::from_millis(1200);
pub const MAX_PROMPT_INSPECT_BYTES: usize = 256;
pub const CLI_AGENT_POLL_INTERVAL: Duration = Duration::from_secs(3);

pub const I18N_NOTIFY_NEEDS_INPUT: &str = "msg.34cf9f14f4e855bb";
pub const I18N_NOTIFY_COMPLETED_OK: &str = "msg.b332732336c9b3ac";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabActivity {
    #[default]
    Idle,
    Running,
    NeedsInput,
    CompletedOk,
    CompletedFailed(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetectedCliAgent {
    ClaudeCode,
    Codex,
    GeminiCli,
    OpenCode,
    Aider,
    Antigravity,
}

impl DetectedCliAgent {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude",
            Self::Codex => "Codex",
            Self::GeminiCli => "Gemini",
            Self::OpenCode => "OpenCode",
            Self::Aider => "Aider",
            Self::Antigravity => "Antigravity",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationSeverity {
    Info,
    Warning,
    Error,
}

impl NotificationSeverity {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Info => 0,
            Self::Warning => 1,
            Self::Error => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafeNotification {
    pub title: String,
    pub body: String,
    pub severity: NotificationSeverity,
}

#[derive(Clone, Debug)]
pub struct TabActivityTracker {
    activity: TabActivity,
    last_output_at: Option<Instant>,
    needs_input_checked: bool,
    detected_agent: Option<DetectedCliAgent>,
    last_agent_check_at: Option<Instant>,
}

impl Default for TabActivityTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl TabActivityTracker {
    pub fn new() -> Self {
        Self {
            activity: TabActivity::Idle,
            last_output_at: None,
            needs_input_checked: false,
            detected_agent: None,
            last_agent_check_at: None,
        }
    }

    pub fn activity(&self) -> TabActivity {
        self.activity
    }

    pub fn detected_agent(&self) -> Option<DetectedCliAgent> {
        self.detected_agent
    }

    pub fn on_command_started(&mut self, now: Instant) {
        self.activity = TabActivity::Running;
        self.last_output_at = Some(now);
        self.needs_input_checked = false;
    }

    pub fn on_input_submitted(&mut self, now: Instant) {
        self.on_command_started(now);
    }

    pub fn on_prompt_ready(&mut self) {
        if matches!(self.activity, TabActivity::Running | TabActivity::NeedsInput) {
            self.activity = TabActivity::Idle;
        }
        self.needs_input_checked = true;
    }

    pub fn on_output(&mut self, now: Instant) {
        self.last_output_at = Some(now);
        self.needs_input_checked = false;
        if matches!(self.activity, TabActivity::NeedsInput) {
            self.activity = TabActivity::Running;
        }
    }

    

    pub fn time_until_needs_input_check(&self, now: Instant) -> Option<Duration> {
        if self.activity != TabActivity::Running || self.needs_input_checked {
            return None;
        }
        let last_output = self.last_output_at?;
        let elapsed = now.saturating_duration_since(last_output);
        Some(NEEDS_INPUT_IDLE_DELAY.saturating_sub(elapsed))
    }

    pub fn on_command_finished(&mut self, exit_code: u8) {
        self.activity = if exit_code == 0 {
            TabActivity::CompletedOk
        } else {
            TabActivity::CompletedFailed(exit_code)
        };
        self.needs_input_checked = true;
    }

    pub fn mark_seen(&mut self) {
        if !matches!(self.activity, TabActivity::Running) {
            self.activity = TabActivity::Idle;
        }
    }

    pub fn poll_needs_input(&mut self, now: Instant, last_visible_line: &str) -> bool {
        if self.activity != TabActivity::Running || self.needs_input_checked {
            return false;
        }
        let Some(last_output) = self.last_output_at else {
            return false;
        };
        if now.saturating_duration_since(last_output) < NEEDS_INPUT_IDLE_DELAY {
            return false;
        }
        self.needs_input_checked = true;
        if detect_needs_input_prompt(last_visible_line) {
            self.activity = TabActivity::NeedsInput;
            return true;
        }
        false
    }

    pub fn poll_cli_agent(
        &mut self,
        now: Instant,
        osc_title: Option<&str>,
        process_name: Option<&str>,
    ) -> Option<DetectedCliAgent> {
        if let Some(last_check) = self.last_agent_check_at {
            if now.saturating_duration_since(last_check) < CLI_AGENT_POLL_INTERVAL {
                return self.detected_agent;
            }
        }
        self.last_agent_check_at = Some(now);
        self.detected_agent = detect_cli_agent(osc_title, process_name);
        self.detected_agent
    }
}

fn is_bidi_or_format_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

pub fn sanitize_tab_title(tab_title: &str) -> String {
    let mut cleaned = String::with_capacity(tab_title.len().min(64));
    let mut prev_space = false;
    for ch in tab_title.chars() {
        if ch.is_control() || is_bidi_or_format_char(ch) {
            continue;
        }
        if ch.is_whitespace() {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
        if cleaned.chars().count() >= 64 {
            break;
        }
    }
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Terminal".to_string()
    } else {
        trimmed.to_string()
    }
}

fn bounded_tail_slice(line: &str, max_bytes: usize) -> &str {
    if line.len() <= max_bytes {
        return line;
    }
    let mut start = line.len() - max_bytes;
    while start < line.len() && !line.is_char_boundary(start) {
        start += 1;
    }
    &line[start..]
}

fn contains_ascii_word(haystack_lower: &str, needle: &str) -> bool {
    let bytes = haystack_lower.as_bytes();
    let nlen = needle.len();
    if nlen == 0 || bytes.len() < nlen {
        return false;
    }
    let mut offset = 0;
    while let Some(pos) = haystack_lower[offset..].find(needle) {
        let abs = offset + pos;
        let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let right = abs + nlen;
        let right_ok = right == bytes.len() || !bytes[right].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        offset = abs + 1;
    }
    false
}

pub fn detect_needs_input_prompt(last_visible_line: &str) -> bool {
    let tail = bounded_tail_slice(last_visible_line, MAX_PROMPT_INSPECT_BYTES);
    let cleaned: String = tail
        .chars()
        .filter(|&c| !c.is_control() && !is_bidi_or_format_char(c))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();

    if lower.contains("[y/n]")
        || lower.contains("(y/n)")
        || lower.contains("[yes/no]")
        || lower.contains("(yes/no)")
        || lower.contains("continue connecting (yes/no")
    {
        return true;
    }

    if lower.contains("touch your") || lower.contains("confirm user presence") {
        return true;
    }

    if lower.contains("[sudo]")
        || (contains_ascii_word(&lower, "sudo")
            && (lower.contains("password") || lower.ends_with(':')))
    {
        return true;
    }

    if lower.contains("password:")
        || lower.contains("passphrase:")
        || lower.contains("passphrase for ")
        || lower.contains("enter pin")
        || lower.ends_with("pin:")
    {
        return true;
    }

    if (contains_ascii_word(&lower, "otp")
        && (lower.ends_with(':')
            || lower.ends_with('?')
            || lower.contains("enter otp")
            || lower.contains("otp:")
            || lower.contains("otp code")))
        || lower.contains("one-time password")
        || lower.contains("verification code:")
    {
        return true;
    }

    if lower.contains("run command?")
        || lower.contains("execute command?")
        || lower.contains("do you want to proceed")
        || lower.contains("allow once")
        || lower.contains("allow always")
        || lower.contains("approve?")
        || (contains_ascii_word(&lower, "approve")
            && (lower.ends_with('?') || lower.ends_with(':') || lower.contains('[')))
        || (contains_ascii_word(&lower, "allow")
            && (lower.ends_with('?') || lower.ends_with(':') || lower.contains('[')))
    {
        return true;
    }

    false
}

fn normalize_executable_name(raw: &str) -> String {
    let base = raw
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".ps1", ".sh"] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    base
}

pub fn detect_cli_agent(
    osc_title: Option<&str>,
    process_name: Option<&str>,
) -> Option<DetectedCliAgent> {
    if let Some(proc_name) = process_name {
        match normalize_executable_name(proc_name).as_str() {
            "claude" | "claude-code" => return Some(DetectedCliAgent::ClaudeCode),
            "codex" | "openai-codex" => return Some(DetectedCliAgent::Codex),
            "gemini" | "gemini-cli" => return Some(DetectedCliAgent::GeminiCli),
            "opencode" | "open-code" => return Some(DetectedCliAgent::OpenCode),
            "aider" => return Some(DetectedCliAgent::Aider),
            "antigravity" | "agy" => return Some(DetectedCliAgent::Antigravity),
            _ => {}
        }
    }
    if let Some(title) = osc_title {
        let lower = title.to_ascii_lowercase();
        if lower.contains("claude code") || lower.contains("claude-code") {
            return Some(DetectedCliAgent::ClaudeCode);
        }
        if lower.contains("antigravity") {
            return Some(DetectedCliAgent::Antigravity);
        }
        if lower.contains("opencode") || lower.contains("open-code") {
            return Some(DetectedCliAgent::OpenCode);
        }
        if lower.contains("gemini cli") || lower.contains("gemini-cli") {
            return Some(DetectedCliAgent::GeminiCli);
        }
        if contains_ascii_word(&lower, "codex") {
            return Some(DetectedCliAgent::Codex);
        }
        if contains_ascii_word(&lower, "aider") {
            return Some(DetectedCliAgent::Aider);
        }
    }
    None
}

pub fn build_safe_notification_payload(
    tab_title: &str,
    activity: TabActivity,
) -> Option<SafeNotification> {
    let title = sanitize_tab_title(tab_title);
    match activity {
        TabActivity::Idle | TabActivity::Running => None,
        TabActivity::NeedsInput => Some(SafeNotification {
            title,
            body: crate::i18n::text(I18N_NOTIFY_NEEDS_INPUT).to_string(),
            severity: NotificationSeverity::Warning,
        }),
        TabActivity::CompletedOk => Some(SafeNotification {
            title,
            body: crate::i18n::text(I18N_NOTIFY_COMPLETED_OK).to_string(),
            severity: NotificationSeverity::Info,
        }),
        TabActivity::CompletedFailed(code) => Some(SafeNotification {
            title,
            body: crate::tr_format!("msg.8875db192ecf6801", code = code),
            severity: NotificationSeverity::Error,
        }),
    }
}

pub fn current_process_is_elevated() -> bool {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows_sys::Win32::{
            Foundation::{CloseHandle, HANDLE},
            Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };

        struct TokenGuard(HANDLE);
        impl Drop for TokenGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: `self.0` is a valid process token handle returned by `OpenProcessToken`.
                    unsafe {
                        CloseHandle(self.0);
                    }
                }
            }
        }

        let mut raw_token: HANDLE = std::ptr::null_mut();
        // SAFETY: `GetCurrentProcess()` returns a valid pseudo-handle and `raw_token` is an aligned out-pointer.
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) };
        if opened == 0 || raw_token.is_null() {
            return false;
        }
        let token = TokenGuard(raw_token);

        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned_len = 0u32;
        // SAFETY: `token.0` is a valid TOKEN_QUERY handle and `elevation` matches `TOKEN_ELEVATION` size.
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast::<c_void>(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned_len,
            )
        };
        ok != 0 && elevation.TokenIsElevated != 0
    }
    #[cfg(unix)]
    {
        // SAFETY: `libc::geteuid` is a thread-safe POSIX call with no pointer arguments.
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

pub fn detect_shell_tag(executable: &str, args: &[String]) -> &'static str {
    let name = normalize_executable_name(executable);
    if name == "env" {
        for arg in args {
            let trimmed = arg.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.contains('=') {
                continue;
            }
            return detect_shell_tag(trimmed, &[]);
        }
        return "shell";
    }
    match name.as_str() {
        "pwsh" | "powershell" | "pwsh-preview" => "pwsh",
        "cmd" | "command" => "cmd",
        "wsl" | "wslg" | "ubuntu" | "debian" | "fedora" | "kali" | "opensuse" => "wsl",
        "bash" | "rbash" | "git-bash" | "mintty" => "bash",
        "zsh" => "zsh",
        "fish" => "fish",
        "nu" | "nushell" => "nu",
        "sh" | "dash" | "ash" => "sh",
        "ksh" | "mksh" | "pdksh" => "ksh",
        "csh" | "tcsh" => "csh",
        "elvish" => "elvish",
        "xonsh" => "xonsh",
        "ssh" => "ssh",
        _ => "shell",
    }
}


