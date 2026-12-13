use crate::terminal_io::{Connection, Control, Event, Kind};
use crate::terminal_queries::{ScreenEvents, TerminalParser};
use crate::text_codec::{Codec, TextEncoding};
use anyhow::Result;
use portable_pty::CommandBuilder;

fn new_parser(rows: u16, cols: u16, history: usize) -> TerminalParser {
    TerminalParser::new_with_callbacks(
        rows.try_into().expect("terminal rows are nonzero"),
        cols.try_into().expect("terminal columns are nonzero"),
        history,
        ScreenEvents::default(),
    )
}

fn is_exit_command(line: &[u8]) -> bool {
    let Ok(line) = std::str::from_utf8(line) else {
        return false;
    };
    let mut words = line.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some("exit" | "logout"), None, None) => true,
        (Some("exit"), Some(code), None) => {
            !code.is_empty() && code.len() <= 4 && code.bytes().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    }
}

fn is_reboot_command(line: &[u8]) -> bool {
    let Ok(line) = std::str::from_utf8(line) else { return false };
    let mut words = line.split_whitespace().peekable();
    if words.peek() == Some(&"sudo") {
        words.next();
        while matches!(words.peek(), Some(&"-n") | Some(&"-S") | Some(&"-i") | Some(&"-E")) {
            words.next();
        }
    }
    let first = words.next().map(|w| w.rsplit('/').next().unwrap_or(w));
    matches!(
        (first, words.next(), words.next()),
        (Some("reboot"), None | Some("-f" | "--force" | "-n" | "-p"), None)
            | (Some("systemctl"), Some("reboot"), None | Some("--force" | "-i"))
            | (Some("shutdown"), Some("-r"), _)
            | (Some("init" | "telinit"), Some("6"), None)
    )
}

fn output_indicates_reboot(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("system will reboot")
        || lower.contains("system is rebooting")
        || lower.contains("going down for reboot")
        || lower.contains("restarting system")
        || lower.contains("rebooting now")
        || (lower.contains("broadcast message") && lower.contains("reboot"))
}

struct HistoryPrompt {
    text: zeroize::Zeroizing<String>,
    row: usize,
    column: u16,
}

struct HistoryEcho {
    prompt: zeroize::Zeroizing<String>,
    expected: Option<zeroize::Zeroizing<String>>,
    snapshot: Option<zeroize::Zeroizing<String>>,
    row: usize,
    column: u16,
    submitted: std::time::Instant,
}

fn logical_line_from(screen: &vt100::Screen, abs_row: usize) -> Option<(String, usize, usize)> {
    let start_row = abs_row.checked_sub(screen.history_position())?;
    let (rows, columns) = screen.size();
    let rows = usize::from(rows.get());
    let columns = columns.get();
    if start_row >= rows {
        return None;
    }
    let mut text = String::new();
    let mut end_row = start_row;
    loop {
        for col in 0..columns {
            if let Some(cell) = screen.cell(end_row as u16, col) {
                if !cell.is_wide_continuation() {
                    if cell.has_contents() {
                        text.push_str(cell.contents());
                    } else {
                        text.push(' ');
                    }
                }
            }
        }
        if !screen.row_wrapped(end_row as u16) || end_row + 1 >= rows {
            break;
        }
        end_row += 1;
    }
    Some((text, start_row, end_row))
}

fn is_history_shell_prompt(text: &str) -> bool {
    if text.chars().any(char::is_control) {
        return false;
    }
    let line = text.trim();
    if line.is_empty() {
        return false;
    }
    if crate::ai_security::is_ready_shell_prompt(text) {
        return true;
    }
    let lower = line.to_ascii_lowercase();
    if (line.ends_with(':') || lower.contains("password") || lower.contains("passphrase") || lower.contains("парол"))
        && !line.ends_with(['$', '#', '%'])
    {
        return false;
    }
    let mut trimmed = line;
    while let Some(rest) = trimmed.strip_prefix('(') {
        let Some((env_name, after)) = rest.split_once(") ") else {
            break;
        };
        if env_name.is_empty()
            || env_name.len() > 48
            || env_name.chars().any(|c| c.is_whitespace() || matches!(c, '|' | ';' | '&' | '`'))
        {
            break;
        }
        trimmed = after.trim_start();
    }
    if matches!(trimmed, "#" | "$" | "%") {
        return true;
    }
    if !trimmed.ends_with(['$', '#', '%'])
        || trimmed.find(['$', '#', '%']) != Some(trimmed.len().saturating_sub(1))
    {
        return false;
    }
    let prefix = &trimmed[..trimmed.len() - 1];
    if prefix.chars().any(|c| matches!(c, '|' | ';' | '&' | '`' | '<' | '>')) {
        return false;
    }
    if let Some((host, path)) = prefix.split_once(':') {
        if !host.is_empty()
            && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && (path.starts_with('/') || path.starts_with('~'))
            && path.len() <= 128
            && !path.chars().any(char::is_whitespace)
        {
            return true;
        }
    }
    let inner = prefix
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(prefix);
    let Some((user, tail)) = inner.split_once('@') else {
        return false;
    };
    if user.is_empty() || !user.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return false;
    }
    let host = tail.split([' ', ':']).next().unwrap_or("");
    !host.is_empty()
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn extract_echoed_command(line: &str, prompt: &str) -> Option<String> {
    let rest = if let Some(rest) = line.strip_prefix(prompt) {
        rest
    } else {
        let trimmed_prompt = prompt.trim_end();
        if trimmed_prompt.is_empty() || trimmed_prompt.len() == prompt.len() {
            return None;
        }
        let after = line.strip_prefix(trimmed_prompt)?;
        if !after.chars().next().is_some_and(char::is_whitespace) {
            return None;
        }
        after.trim_start()
    };
    let command = rest.trim_end();
    if command.trim().is_empty() || command.len() > 2048 {
        return None;
    }
    Some(command.to_owned())
}

pub struct Terminal {
    pub id: u64,
    pub title: String,
    pub custom_title: Option<String>,
    pub pinned: bool,
    pub parser: TerminalParser,
    pub log: crate::terminal_log::Log,
    queries: crate::terminal_queries::Queries,
    search: crate::terminal_search::Search,
    mouse: crate::terminal_mouse::Mouse,
    pub ime: crate::terminal_ime::Composition,
    pub compatibility: crate::terminal_compat::Compatibility,
    local_echo_len: usize,
    pub(crate) font_zoom: Option<f32>,
    revision: u64,
    has_visible_output: bool,
    unread_output: bool,
    input_revision: u64,
    input_pending: Option<[u8; 32]>,
    answerback: String,
    bell: Option<std::time::Instant>,
    io: Connection,
    codec: Codec,
    ssh_directory: Option<crate::terminal_directory::Directory>,
    ssh_authenticated: bool,
    paste: Option<PacedPaste>,
    port_profile: Option<crate::ports::Profile>,
    launcher_profile: Option<crate::launchers::Profile>,
    restorable_local: bool,
    reconnect_dismissed: bool,
    startup: Option<crate::macros::Startup>,
    pub status: String,
    status_phrase: Option<&'static str>,
    status_exit: Option<u32>,
    status_pipe: Option<String>,
    pub error: String,
    pub serial_lines: Option<(bool, bool)>,
    pub rts_managed: bool,
    pub ended: bool,
    io_finished: bool,
    exit_line: zeroize::Zeroizing<Vec<u8>>,
    exit_line_exact: bool,
    exit_after_cr: bool,
    history_prompt: Option<HistoryPrompt>,
    history_echo: Option<HistoryEcho>,
    secret_line_active: bool,
    exit_requested: bool,
    reboot_requested: Option<std::time::Instant>,
    pub reboot_reconnecting: bool,
    pub reboot_next_attempt: Option<std::time::Instant>,
    pub reboot_deadline: Option<std::time::Instant>,
    pub reboot_attempts: u32,
    pub awaiting_reboot_restore: bool,
    pub reconnected_attention: bool,
    ssh_shell_ended: bool,
    ssh_connect_log: Vec<String>,
    ssh_connect_failed: bool,
    ssh_connect_method_resolved: Option<crate::ssh_options::ConnectMethod>,
    ssh_openssh_fallback: Option<String>,
    pub(crate) ssh_last_raw_error: Option<String>,
    pub(crate) ssh_active_method: crate::ssh_options::ConnectMethod,
    pub(crate) ssh_fallback_tried_builtin: bool,
    pub(crate) ssh_fallback_tried_openssh: Vec<crate::ssh_options::ConnectMethod>,
    pub(crate) ssh_fallback_origin_profile: Option<crate::session::Session>,
    pub(crate) ssh_fallback_exhausted: bool,
    quiet_close: bool,
    pub selection: Option<crate::terminal_selection::HistorySelection>,
    size: (u16, u16),
    resize_cache: Option<((u16, u16), u64)>,
    search_scroll_request: Option<crate::terminal_search::Selection>,
}

struct PacedPaste {
    bytes: zeroize::Zeroizing<Vec<u8>>,
    offset: usize,
    interval: std::time::Duration,
    ready_at: std::time::Instant,
    bracketed: bool,
    interrupting: bool,
}

pub(crate) enum Reconnect {
    Local(TextEncoding),
    Ssh(crate::session::Session),
    Port(crate::ports::Profile),
    Launcher(crate::launchers::Profile),
}

impl Reconnect {
    pub(crate) fn ended_label(&self) -> &'static str {
        match self {
            Self::Local(_) => crate::i18n::text("msg.1802404c7e0209e3"),
            Self::Ssh(_) => crate::i18n::text("msg.f526b80f507fe7c2"),
            Self::Port(profile) => profile.ended_label(),
            Self::Launcher(profile) => profile.ended_label(),
        }
    }
    pub(crate) fn action_label(&self) -> &'static str {
        match self {
            Self::Local(_) | Self::Launcher(_) => crate::i18n::text("msg.e402fc0643e2c005"),
            _ => crate::i18n::text("msg.67c06a6c012f69b0"),
        }
    }
}

impl Terminal {
    pub fn status_display(&self) -> String {
        if let Some(code) = self.status_exit {
            return crate::tr_format!("msg.c859c71f774af9a0", code);
        }
        if let Some(path) = &self.status_pipe {
            return crate::tr_format!("msg.a73ccce25751480a", path);
        }
        self.status_phrase.map_or_else(
            || self.status.clone(),
            |key| crate::i18n::text(key).to_owned(),
        )
    }

    pub fn spawn(title: String, command: CommandBuilder) -> Result<Self> {
        Ok(Self::from_io(title, Connection::pty(command)?, None))
    }

    pub fn from_io(title: String, io: Connection, serial_lines: Option<(bool, bool)>) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            title,
            custom_title: None,
            pinned: false,
            parser: new_parser(30, 100, 10000),
            log: crate::terminal_log::Log::default(),
            queries: crate::terminal_queries::Queries::default(),
            search: crate::terminal_search::Search::default(),
            mouse: crate::terminal_mouse::Mouse::default(),
            revision: 0,
            has_visible_output: false,
            unread_output: false,
            input_revision: 0,
            input_pending: None,
            ime: crate::terminal_ime::Composition::default(),
            compatibility: crate::terminal_compat::Compatibility::default(),
            local_echo_len: 0,
            answerback: String::new(),
            bell: None,
            io,
            codec: Codec::new(TextEncoding::Utf8),
            ssh_directory: None,
            ssh_authenticated: false,
            paste: None,
            port_profile: None,
            launcher_profile: None,
            restorable_local: false,
            reconnect_dismissed: false,
            startup: None,
            status: crate::i18n::text("msg.7f0154fe5d66da77").into(),
            status_phrase: Some("msg.7f0154fe5d66da77"),
            status_exit: None,
            status_pipe: None,
            error: String::new(),
            serial_lines,
            rts_managed: false,
            ended: false,
            io_finished: false,
            exit_line: zeroize::Zeroizing::new(Vec::new()),
            exit_line_exact: true,
            exit_after_cr: false,
            exit_requested: false,
            font_zoom: None,
            reboot_requested: None,
            reboot_reconnecting: false,
            reboot_next_attempt: None,
            reboot_deadline: None,
            reboot_attempts: 0,
            awaiting_reboot_restore: false,
            reconnected_attention: false,
            ssh_shell_ended: false,
            ssh_connect_log: Vec::new(),
            ssh_connect_failed: false,
            ssh_connect_method_resolved: None,
            ssh_openssh_fallback: None,
            ssh_last_raw_error: None,
            ssh_active_method: crate::ssh_options::ConnectMethod::Auto,
            ssh_fallback_tried_builtin: false,
            ssh_fallback_tried_openssh: Vec::new(),
            ssh_fallback_origin_profile: None,
            ssh_fallback_exhausted: false,
            history_prompt: None,
            history_echo: None,
            secret_line_active: false,
            quiet_close: false,
            selection: None,
            size: (30, 100),
            resize_cache: None,
            search_scroll_request: None,
        }
    }

    pub fn ended_ssh(title: String, profile: crate::session::Session, error: String) -> Self {
        let (io, _input, _controls, _output) = Connection::channels(Kind::Pty);
        let mut tab = Self::from_io(title, io, None);
        tab.track_ssh_directory(profile);
        tab.ended = true;
        tab.io_finished = true;
        tab.ssh_connect_failed = !error.is_empty();
        tab.error = error;
        tab.status = crate::i18n::text("msg.f2fde0e2e526d4a3").into();
        tab.status_phrase = Some("msg.f2fde0e2e526d4a3");
        tab
    }

    pub fn track_ssh_directory(&mut self, profile: crate::session::Session) {
        self.startup = profile.startup_macro;
        if self.ssh_connect_log.is_empty() {
            self.ssh_connect_log.push(format!(
                "Connecting to {}@{}...",
                profile.user,
                crate::terminal_directory::format_host_port(&profile.host, profile.port)
            ));
        }
        self.ssh_directory = Some(crate::terminal_directory::Directory::new(profile));
    }

    pub fn set_ssh_session_nonce(&mut self, nonce: String) {
        if let Some(directory) = &mut self.ssh_directory {
            directory.set_session_nonce(nonce);
        }
    }

    pub fn record_host_metrics(&mut self, metrics: crate::terminal_io::HostMetrics) {
        if let Some(directory) = &mut self.ssh_directory {
            directory.record_host_metrics(metrics);
        }
    }

    pub fn ssh_options(&self) -> Option<&crate::ssh_options::Options> {
        self.ssh_directory
            .as_ref()
            .map(|directory| &directory.profile.options)
    }

    pub fn has_ssh_explorer(&self) -> bool {
        self.ssh_options()
            .is_some_and(|options| options.browser != crate::ssh_options::Browser::Disabled)
    }

    pub fn ssh_authenticated(&self) -> bool {
        self.ssh_authenticated && !self.ended
    }
    fn sanitize_bracketed_paste(text: &str) -> String {
    text.chars()
        .filter(|&ch| ch != '\x1b' && !matches!(ch, '\u{0080}'..='\u{009F}'))
        .collect()
}



    pub fn has_visible_output(&self) -> bool {
        self.has_visible_output
    }

    fn screen_has_visible_char(&self) -> bool {
        let screen = self.parser.screen();
        if screen.scrollback_len() > 0 {
            return true;
        }
        let (rows, cols) = screen.size();
        for y in 0..rows.get() {
            for x in 0..cols.get() {
                if let Some(cell) = screen.cell(y, x) {
                    if !cell.is_wide_continuation()
                        && cell.has_contents()
                        && cell.contents().chars().any(|c| !c.is_whitespace())
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn ssh_startup_ready(&self) -> bool {
        self.ssh_authenticated()
            && self.paste.is_none()
            && (self.ssh_directory().is_some() || self.ai_empty_prompt())
    }

    pub(crate) fn track_port_profile(&mut self, profile: crate::ports::Profile) {
        self.port_profile = Some(profile);
    }
    pub(crate) fn track_launcher_profile(&mut self, profile: crate::launchers::Profile) {
        self.launcher_profile = Some(profile);
    }

    pub fn startup_macro(&self) -> Option<crate::macros::Startup> {
        if self.ended {
            None
        } else {
            self.startup
        }
    }

    pub fn take_startup_macro(&mut self) -> Option<crate::macros::Startup> {
        self.startup.take()
    }

    pub fn mark_restorable_local(&mut self) {
        self.restorable_local = true;
    }

    pub fn configure_history(&mut self, lines: usize) {
        if self
            .parser
            .screen_mut()
            .set_scrollback_capacity(lines.min(50_000))
        {
            self.resize_cache = None;
            self.search_scroll_request = None;
            self.selection = None;
            self.revision = self.revision.wrapping_add(1);
            if self.input_pending.is_some() {
                self.input_pending = Some(self.ai_screen_fingerprint());
            }
        }
    }

    pub fn clear_history(&mut self) {
        self.parser.screen_mut().clear_scrollback();
        self.selection = None;
        self.search_scroll_request = None;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn set_answerback(&mut self, answerback: &str) {
        if self.answerback != answerback {
            self.answerback.clear();
            self.answerback.push_str(answerback);
        }
    }

    pub fn bell_age(&self) -> Option<std::time::Duration> {
        self.bell
            .map(|when| when.elapsed())
            .filter(|age| *age < std::time::Duration::from_secs(1))
    }

    pub fn take_audible_bell(&mut self) -> bool {
        std::mem::take(&mut self.parser.callbacks_mut().audible)
    }

    pub fn shell_directory(&self) -> Option<&crate::terminal_directory::Directory> {
        self.ssh_directory.as_ref()
    }

    pub fn set_command_history_depth(&mut self, depth: usize) {
        if let Some(directory) = &mut self.ssh_directory {
            directory.set_history_limit(depth);
        }
    }

    pub fn clear_command_history(&mut self) {
        if let Some(directory) = &mut self.ssh_directory {
            directory.clear_history();
        }
    }

    pub fn prompt_revision(&self) -> u64 {
        self.shell_directory()
            .map_or(0, |shell| shell.prompt_revision())
    }

    pub fn unread_output(&self) -> bool {
        self.unread_output
    }

    pub fn mark_output_read(&mut self) {
        self.unread_output = false;
    }

    pub fn tab_title(&self) -> std::borrow::Cow<'_, str> {
        let Some(directory) = &self.ssh_directory else {
            return self.title.as_str().into();
        };
        let preferred = directory.profile.fixed_title.trim();
        let title = if preferred.is_empty() {
            self.parser.callbacks().title.trim()
        } else {
            preferred
        };
        if title.is_empty() {
            return self.title.as_str().into();
        }
        let title: String = title
            .chars()
            .filter(|ch| !ch.is_control())
            .take(96)
            .collect();
        if title.is_empty() {
            self.title.as_str().into()
        } else {
            title.into()
        }
    }

    pub(crate) fn reconnect_profile(&self) -> Option<Reconnect> {
        if !self.ended || self.reconnect_dismissed {
            return None;
        }
        if let Some(directory) = &self.ssh_directory {
            if !directory.profile.offer_reconnect {
                return None;
            }
            let mut profile = directory.profile.clone();
            profile.encoding = self.encoding();
            Some(Reconnect::Ssh(profile))
        } else if let Some(profile) = &self.port_profile {
            profile
                .reconnect_copy(self.encoding(), self.serial_lines)
                .map(Reconnect::Port)
        } else if let Some(profile) = &self.launcher_profile {
            profile
                .reconnect_copy(self.encoding())
                .map(Reconnect::Launcher)
        } else {
            self.restorable_local
                .then(|| Reconnect::Local(self.encoding()))
        }
    }

    pub fn dismiss_reconnect(&mut self) {
        self.reconnect_dismissed = true;
    }

    pub fn workspace_tab(&self) -> Option<crate::workspace_tabs::Tab> {
        use crate::workspace_tabs::Tab;
        if let Some(directory) = &self.ssh_directory {
            let mut profile = directory.profile.clone();
            profile.encoding = self.encoding();
            Some(Tab::Ssh(profile))
        } else if let Some(profile) = &self.port_profile {
            Some(Tab::Port(
                profile.workspace_copy(self.encoding(), self.serial_lines),
            ))
        } else if let Some(profile) = &self.launcher_profile {
            Some(Tab::Launcher(profile.workspace_copy(self.encoding())))
        } else if self.restorable_local {
            Some(Tab::Local(self.encoding()))
        } else {
            None
        }
    }

    pub fn ssh_directory(&self) -> Option<(u64, &crate::session::Session, &str)> {
        if self.ended {
            return None;
        }
        let directory = self.ssh_directory.as_ref()?;
        Some((self.id, &directory.profile, directory.path()?))
    }

    pub(crate) fn ssh_profile_for_navigation(&self) -> Option<&crate::session::Session> {
        self.ssh_directory
            .as_ref()
            .map(|directory| &directory.profile)
    }

    pub(crate) fn ssh_host(&self) -> Option<&str> {
        self.ssh_directory
            .as_ref()
            .map(|directory| directory.profile.host.as_str())
    }

    fn track_exit_input(&mut self, bytes: &[u8]) {
        if self.ssh_directory.is_none() || self.ended {
            return;
        }
        let bytes = if let Some(text) = bytes
            .strip_prefix(b"\x1b[200~")
            .and_then(|text| text.strip_suffix(b"\x1b[201~"))
        {
            if text.contains(&b'\r') || text.contains(&b'\n') {
                self.clear_exit_line();
                self.exit_line_exact = false;
                return;
            }
            text
        } else {
            bytes
        };
        let mut history_allowed = self.ssh_authenticated() && self.history_echo.is_none();
        for &byte in bytes {
            let after_cr = self.exit_after_cr;
            self.exit_after_cr = byte == b'\r';
            if !matches!(byte, b'\r' | b'\n' | 0x03)
                && self.history_prompt.is_none()
                && history_allowed
                && !self.secret_line_active
            {
                self.history_prompt = self.ready_history_prompt();
            }
            match byte {
                b'\n' if after_cr => {}
                b'\r' | b'\n' => {
                    let line = self.exit_line.as_slice();
                    if !line.is_empty() || !self.exit_line_exact {
                        self.exit_requested = self.exit_line_exact && is_exit_command(line);
                        if self.exit_requested {
                            self.reboot_requested = None;
                        }
                    }
                    if self.exit_line_exact && is_reboot_command(line) {
                        self.reboot_requested = Some(std::time::Instant::now());
                    }
                    if let Some(prompt) = self.history_prompt.take() {
                        let expected = if self.exit_line_exact && !line.is_empty() {
                            std::str::from_utf8(line).ok().map(|command| {
                                let mut full = prompt.text.clone();
                                full.push_str(command);
                                full
                            })
                        } else {
                            None
                        };
                        let snapshot = logical_line_from(self.parser.screen(), prompt.row).and_then(
                            |(visible, start_row, end_row)| {
                                let (cursor_row, cursor_col) = self.parser.screen().cursor_position();
                                let moved = usize::from(cursor_row) != start_row
                                    || end_row > start_row
                                    || cursor_col > prompt.column;
                                moved
                                    .then(|| extract_echoed_command(&visible, &prompt.text))
                                    .flatten()
                                    .map(zeroize::Zeroizing::new)
                            },
                        );
                        if expected.is_some() || snapshot.is_some() || !self.exit_line_exact {
                            self.history_echo = Some(HistoryEcho {
                                prompt: prompt.text,
                                expected,
                                snapshot,
                                row: prompt.row,
                                column: prompt.column,
                                submitted: std::time::Instant::now(),
                            });
                            self.confirm_history_echo();
                        }
                    }
                    self.clear_exit_line();
                    history_allowed = false;
                }
                0x7f | 0x08 => {
                    if self.exit_line_exact {
                        if self.exit_line.last().is_some_and(|byte| !byte.is_ascii()) {
                            self.clear_exit_line_only();
                            self.exit_line_exact = false;
                        } else {
                            self.exit_line.pop();
                        }
                    }
                }
                0x03 => {
                    self.clear_exit_line();
                    self.exit_requested = false;
                    self.reboot_requested = None;
                }
                0x20..=0x7e | 0x80..=0xff => {
                    if self.exit_line_exact {
                        if self.exit_line.len() < 2048 {
                            self.exit_line.push(byte);
                        } else {
                            self.clear_exit_line_only();
                            self.exit_line_exact = false;
                        }
                    }
                }
                _ => {
                    self.clear_exit_line_only();
                    self.exit_line_exact = false;
                }
            }
        }
    }

    fn clear_exit_line_only(&mut self) {
        self.exit_line.iter_mut().for_each(|byte| *byte = 0);
        self.exit_line.clear();
    }

    fn clear_exit_line(&mut self) {
        self.clear_exit_line_only();
        self.exit_line_exact = true;
        self.history_prompt = None;
        self.secret_line_active = false;
    }

    pub(crate) fn exit_pending(&self) -> bool {
        self.exit_requested
            || self.reboot_requested.is_some_and(|started| started.elapsed().as_secs() < 180)
            || self.reboot_reconnecting
            || self.awaiting_reboot_restore
    }

    pub fn cancel_reboot_reconnect(&mut self) {
        self.reboot_reconnecting = false;
        self.reboot_next_attempt = None;
        self.reboot_deadline = None;
        self.reboot_attempts = 0;
        self.awaiting_reboot_restore = false;
        self.reboot_requested = None;
    }

    pub fn schedule_next_reboot_attempt(&mut self) -> bool {
        let now = std::time::Instant::now();
        let deadline = *self
            .reboot_deadline
            .get_or_insert_with(|| now + std::time::Duration::from_secs(240));
        if now >= deadline {
            self.cancel_reboot_reconnect();
            return false;
        }
        self.reboot_attempts = self.reboot_attempts.saturating_add(1);
        let delay_secs = match self.reboot_attempts {
            0 | 1 => 5,
            2 => 10,
            _ => 15,
        };
        self.reboot_reconnecting = true;
        self.reboot_next_attempt = Some(now + std::time::Duration::from_secs(delay_secs));
        true
    }

    fn update_quiet_close(&mut self) {
        if !self.ended {
            return;
        }
        if self.reboot_reconnecting {
            if self
                .reboot_deadline
                .is_some_and(|deadline| std::time::Instant::now() >= deadline)
            {
                self.cancel_reboot_reconnect();
            } else {
                self.quiet_close = false;
                return;
            }
        }
        let reboot_active = self
            .reboot_requested
            .is_some_and(|started| started.elapsed().as_secs() < 180)
            || self.awaiting_reboot_restore;
        if reboot_active && self.ssh_directory.is_some() {
            let now = std::time::Instant::now();
            if self.reboot_deadline.is_some_and(|deadline| now >= deadline) {
                self.cancel_reboot_reconnect();
            } else {
                self.quiet_close = false;
                self.exit_requested = false;
                self.reboot_requested = None;
                self.ssh_shell_ended = false;
                self.awaiting_reboot_restore = false;
                self.reboot_reconnecting = true;
                self.reboot_deadline
                    .get_or_insert_with(|| now + std::time::Duration::from_secs(240));
                let delay_secs = match self.reboot_attempts {
                    0 => 5,
                    1 => 10,
                    _ => 15,
                };
                self.reboot_next_attempt = Some(now + std::time::Duration::from_secs(delay_secs));
                return;
            }
        }
        if self.exit_pending() || self.ssh_shell_ended {
            self.quiet_close = true;
            self.exit_requested = false;
            self.reboot_requested = None;
            self.ssh_shell_ended = false;
        }
    }

    pub fn take_quiet_close(&mut self) -> bool {
        if self.pinned {
            self.quiet_close = false;
            return false;
        }
        std::mem::take(&mut self.quiet_close)
    }

    pub fn disconnect(&mut self) {
        let (disconnected, _, _, _) = crate::terminal_io::Connection::channels(self.io.kind);
        self.io = disconnected;
        self.ended = true;
        self.ssh_authenticated = false;
        self.reconnect_dismissed = false;
        self.quiet_close = false;
    }

    pub fn ssh_connect_log(&self) -> &[String] {
        &self.ssh_connect_log
    }

    pub fn ssh_connect_failed(&self) -> bool {
        self.ssh_connect_failed
    }

    pub fn take_resolved_connect_method(&mut self) -> Option<crate::ssh_options::ConnectMethod> {
        self.ssh_connect_method_resolved.take()
    }

    pub fn take_openssh_fallback(&mut self) -> Option<String> {
        self.ssh_openssh_fallback.take()
    }

    pub fn push_ssh_connect_log(&mut self, line: impl Into<String>) {
        let line = line.into();
        for part in line.lines() {
            let trimmed = part.trim_end();
            if !trimmed.is_empty() && self.ssh_connect_log.last().map(String::as_str) != Some(trimmed) {
                self.ssh_connect_log.push(trimmed.to_owned());
                if self.ssh_connect_log.len() > 200 {
                    self.ssh_connect_log.remove(0);
                }
            }
        }
    }

    pub fn carry_ssh_connect_log(&mut self, previous: &[String]) {
        let current = std::mem::take(&mut self.ssh_connect_log);
        for line in previous {
            self.push_ssh_connect_log(line.clone());
        }
        for line in current {
            self.push_ssh_connect_log(line);
        }
    }

    pub fn mark_ssh_connect_failed(&mut self, raw_error: String) {
        self.ssh_connect_failed = true;
        self.ssh_last_raw_error = Some(raw_error.clone());
        for part in raw_error.lines() {
            let trimmed = part.trim_end();
            if !trimmed.is_empty() {
                self.push_ssh_connect_log(format!("ERROR: {trimmed}"));
            }
        }
        self.error = crate::connection_errors::describe("SSH / SFTP", &raw_error);
    }

    pub fn update_ssh_profile_connect_method(&mut self, method: crate::ssh_options::ConnectMethod) {
        self.ssh_active_method = method;
        if let Some(directory) = &mut self.ssh_directory {
            directory.profile.options.connect_method = method;
        }
    }

    pub fn ssh_exit_code(&self) -> Option<u32> {
        self.status_exit
    }

    pub fn show_ssh_connect_screen(&self) -> bool {
        self.ssh_host().is_some()
            && !self.has_visible_output()
            && (!self.ended || self.ssh_connect_failed)
    }

    pub fn poll(&mut self) {
        self.log.poll();
        for _ in 0..64 {
            match self.io.events.try_recv() {
                Ok(Event::ConnectLog(line)) => {
                    self.push_ssh_connect_log(line);
                }
                Ok(Event::ConnectMethodResolved(method)) => {
                    self.ssh_connect_method_resolved = Some(method);
                    self.update_ssh_profile_connect_method(method);
                    self.push_ssh_connect_log(format!("Connected via: {}", method.log_name()));
                }
                Ok(Event::OpenSshFallback(last_error)) => {
                    self.ssh_openssh_fallback = Some(last_error);
                    self.push_ssh_connect_log("Built-in SSH routes failed; trying system OpenSSH...");
                }
                Ok(Event::SshInfo(info)) => {
                    if !self.has_visible_output() {
                        self.process_text(&info.render());
                    }
                    if !self.ssh_authenticated {
                        self.ssh_authenticated = true;
                        if let Some(directory) = &self.ssh_directory {
                            let options = &directory.profile.options;
                            self.compatibility.line_mode = options.line_input;
                            self.compatibility.echo = options.local_echo;
                            self.compatibility.newlines.cr_before_lf = options.cr_before_lf;
                            self.compatibility.newlines.lf_after_cr = options.lf_after_cr;
                            if !options.log_path.is_empty() {
                                self.log
                                    .start_profile_log(std::path::PathBuf::from(&options.log_path));
                            }
                        }
                    }
                }
                Ok(Event::HostMetrics(metrics)) => {
                    self.record_host_metrics(metrics);
                }
                Ok(Event::ShellNonce(nonce)) => {
                    self.set_ssh_session_nonce(nonce);
                }
                Ok(Event::Data(bytes)) => {
                    self.unread_output |= !bytes.is_empty();
                    if let Some(directory) = &mut self.ssh_directory {
                        directory.feed(&bytes);
                    }
                    match self.codec.decode(&bytes, false) {
                        Ok(text) => {
                            if self.ssh_directory.is_some() && output_indicates_reboot(&text) {
                                self.reboot_requested = Some(std::time::Instant::now());
                            }
                            self.process_text(&text);
                        }
                        Err(error) => self.error = error.to_string(),
                    }
                }
                Ok(Event::Status(status)) => {
                    self.status = status;
                    self.status_phrase = None;
                    self.status_exit = None;
                    self.status_pipe = None;
                }
                Ok(Event::StatusPhrase(key)) => {
                    self.status = crate::i18n::text(key).to_owned();
                    self.status_phrase = Some(key);
                    self.status_exit = None;
                    self.status_pipe = None;
                }
                Ok(Event::StatusExit(code)) => {
                    self.status = crate::tr_format!("msg.c859c71f774af9a0", code);
                    self.status_phrase = None;
                    self.status_exit = Some(code);
                    self.status_pipe = None;
                    if code == 0 && self.ssh_directory.as_ref().is_some_and(|directory|
                        directory.profile.remote_command.trim().is_empty() || directory.profile.keep_remote_shell
                    ) && self.ssh_authenticated {
                        self.ssh_shell_ended = true;
                        self.update_quiet_close();
                    }
                }
                Ok(Event::StatusNamedPipe(path)) => {
                    self.status = crate::tr_format!("msg.a73ccce25751480a", path);
                    self.status_phrase = None;
                    self.status_exit = None;
                    self.status_pipe = Some(path);
                }
                Ok(Event::Error(error)) => {
                    let protocol = if self.ssh_directory.is_some() {
                        if !self.ssh_authenticated {
                            self.ssh_last_raw_error = Some(error.clone());
                            self.ssh_connect_failed = true;
                            for part in error.lines() {
                                let trimmed = part.trim_end();
                                if !trimmed.is_empty() {
                                    self.push_ssh_connect_log(format!("ERROR: {trimmed}"));
                                }
                            }
                        }
                        "SSH / SFTP"
                    } else {
                        match self.io.kind {
                            Kind::Pty => "PTY",
                            Kind::Telnet => "Telnet",
                            Kind::Tcp => "TCP",
                            Kind::Serial => "Serial",
                            Kind::NamedPipe => "Named pipe",
                        }
                    };
                    self.error = crate::connection_errors::describe(protocol, &error);
                }
                Ok(Event::SshShellEnded) => {
                    self.ssh_shell_ended = true;
                    self.update_quiet_close();
                }
                Ok(Event::Closed) => {
                    self.ended = true;
                    self.paste = None;
                    self.update_quiet_close();
                    self.status = crate::i18n::text("msg.f2fde0e2e526d4a3").into();
                    self.status_phrase = Some("msg.f2fde0e2e526d4a3");
                    self.status_pipe = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if !self.io_finished {
                        self.io_finished = true;
                        self.finish_output();
                    }
                    break;
                }
            }
        }
    }

    fn ready_history_prompt(&self) -> Option<HistoryPrompt> {
        let screen = self.parser.screen();
        if self.ended
            || screen.alternate_screen()
            || screen.hide_cursor()
            || screen.scrollback() != 0
            || self.mouse_reporting()
        {
            return None;
        }
        let (cursor_row, cursor_col) = screen.cursor_position();
        let (rows, columns) = screen.size();
        if cursor_row >= rows.get() || cursor_col >= columns.get() {
            return None;
        }
        let mut start_row = usize::from(cursor_row);
        while start_row > 0 && screen.row_wrapped((start_row - 1) as u16) {
            start_row -= 1;
        }
        let mut end_row = usize::from(cursor_row);
        while screen.row_wrapped(end_row as u16) && end_row + 1 < usize::from(rows.get()) {
            end_row += 1;
        }
        for row in usize::from(cursor_row)..=end_row {
            let from_col = if row == usize::from(cursor_row) {
                cursor_col
            } else {
                0
            };
            for col in from_col..columns.get() {
                if let Some(cell) = screen.cell(row as u16, col) {
                    if !cell.is_wide_continuation() && !cell.contents().trim().is_empty() {
                        return None;
                    }
                }
            }
        }
        let mut before = zeroize::Zeroizing::new(String::new());
        for row in start_row..=usize::from(cursor_row) {
            let limit = if row == usize::from(cursor_row) {
                cursor_col
            } else {
                columns.get()
            };
            for col in 0..limit {
                let Some(cell) = screen.cell(row as u16, col) else {
                    return None;
                };
                if !cell.is_wide_continuation() {
                    if cell.has_contents() {
                        before.push_str(cell.contents());
                    } else {
                        before.push(' ');
                    }
                }
            }
        }
        is_history_shell_prompt(&before).then_some(HistoryPrompt {
            text: before,
            row: screen.history_position() + start_row,
            column: cursor_col,
        })
    }

    fn confirm_history_echo(&mut self) {
        let Some(echo) = &self.history_echo else {
            return;
        };
        let screen = self.parser.screen();
        if echo.submitted.elapsed().as_secs() >= 3 {
            self.history_echo = None;
            return;
        }
        if screen.scrollback() != 0 {
            return;
        }
        if screen.alternate_screen() || screen.history_position() > echo.row {
            if let Some(command) = echo.snapshot.as_ref() {
                let command = command.clone();
                if let Some(directory) = &mut self.ssh_directory {
                    directory.record_local_history(&command);
                }
            }
            self.history_echo = None;
            return;
        }
        let Some((line, start_row, end_row)) = logical_line_from(screen, echo.row) else {
            self.history_echo = None;
            return;
        };
        let (cursor_row, cursor_col) = screen.cursor_position();
        let cursor_left_line =
            usize::from(cursor_row) < start_row || usize::from(cursor_row) > end_row;
        if let Some(expected) = &echo.expected {
            if line.trim_end() == expected.trim_end()
                && (cursor_left_line || end_row > start_row || cursor_col > echo.column)
            {
                let command = expected[echo.prompt.len()..].to_owned();
                self.history_echo = None;
                if let Some(directory) = &mut self.ssh_directory {
                    directory.record_local_history(&command);
                }
                return;
            }
        }
        if cursor_left_line {
            let extracted = extract_echoed_command(&line, &echo.prompt);
            let snapshot = if extracted.is_none() && line.trim().is_empty() {
                echo.snapshot.as_ref().map(|cmd| cmd.to_string())
            } else {
                None
            };
            self.history_echo = None;
            if let Some(command) = extracted.or(snapshot) {
                if let Some(directory) = &mut self.ssh_directory {
                    directory.record_local_history(&command);
                }
            }
        }
    }

    pub(crate) fn process_text(&mut self, text: &str) {
        if !text.is_empty() {
            self.local_echo_len = 0;
            self.revision = self.revision.wrapping_add(1);
        }
        self.log.feed(text);
        let alternate = self.parser.screen().alternate_screen();
        let old_history = self.parser.screen().history_position();
        let (reply, history_cleared) = self.queries.feed(
            &mut self.parser,
            text.as_bytes(),
            self.size,
            self.answerback.as_bytes(),
            &self.compatibility,
        );
        if !text.is_empty() {
            if !self.has_visible_output && self.screen_has_visible_char() {
                self.has_visible_output = true;
            }
            self.confirm_history_echo();
        }
        if history_cleared
            || alternate != self.parser.screen().alternate_screen()
            || self.parser.screen().history_position() < old_history
        {
            self.selection = None;
        }
        if std::mem::take(&mut self.parser.callbacks_mut().bell) {
            self.bell = Some(std::time::Instant::now());
        }
        if !text.is_empty()
            && self.input_pending.is_some()
            && self.ai_empty_prompt()
            && self
                .input_pending
                .is_some_and(|before| before != self.ai_screen_fingerprint())
        {
            self.input_pending = None;
        }
        if !self.ended && !reply.is_empty() {
            if let Err(error) = self.io.write(&reply) {
                self.error = crate::tr_format!("msg.33fcd9f00622b172", error = error);
            }
        }
    }

    fn finish_output(&mut self) {
        self.ended = true;
        self.paste = None;
        self.update_quiet_close();
        match self.codec.decode(&[], true) {
            Ok(text) => self.process_text(&text),
            Err(error) => self.error = error.to_string(),
        }
        self.log.stop();
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if let Some(paste) = &mut self.paste {
            if bytes == b"\x03" {
                if paste.interrupting {
                    return Ok(());
                }
                let interrupt = if paste.bracketed && paste.offset != 0 {
                    b"\x1b[201~\x03".as_slice()
                } else {
                    b"\x03"
                };
                paste.bytes = self.codec.encode(interrupt)?;
                paste.offset = 0;
                paste.bracketed = false;
                paste.interrupting = true;
                paste.ready_at = std::time::Instant::now();
                self.input_revision = self.input_revision.wrapping_add(1);
                return Ok(());
            }
            anyhow::bail!(crate::i18n::text("msg.37f955cdda74bc71"));
        }
        self.input_revision = self.input_revision.wrapping_add(1);
        let encoded = self.codec.encode(bytes)?;
        self.io.write(&encoded)?;
        self.track_exit_input(bytes);
        self.parser.screen_mut().set_scrollback(0);
        self.selection = None;
        self.input_pending = Some(self.ai_screen_fingerprint());
        if self.compatibility.echo {
            let echo = crate::terminal_compat::echo_bytes_bounded(bytes, &mut self.local_echo_len);
            if !echo.is_empty() {
                self.parser.process(&echo);
                self.revision = self.revision.wrapping_add(1);
            }
        }
        Ok(())
    }

    pub fn write_secret(&mut self, secret: &str) -> Result<()> {
        if self.paste.is_some() {
            anyhow::bail!(crate::i18n::text("msg.37f955cdda74bc71"));
        }
        self.input_revision = self.input_revision.wrapping_add(1);
        let encoded = self.codec.encode(secret.as_bytes())?;
        self.io.write(&encoded)?;
        self.clear_exit_line_only();
        self.exit_line_exact = false;
        self.history_prompt = None;
        self.history_echo = None;
        self.secret_line_active = true;
        self.parser.screen_mut().set_scrollback(0);
        self.selection = None;
        self.input_pending = Some(self.ai_screen_fingerprint());
        Ok(())
    }

    pub fn encode_key(
        &self,
        key: eframe::egui::Key,
        modifiers: eframe::egui::Modifiers,
    ) -> Vec<u8> {
        if key == eframe::egui::Key::Backspace
            && !modifiers.alt
            && !modifiers.ctrl
            && !modifiers.mac_cmd
            && self
                .ssh_options()
                .is_some_and(|options| options.backspace_ctrl_h)
        {
            return vec![0x08];
        }
        crate::terminal_input::encode_key(key, modifiers, self.parser.screen().application_cursor())
            .unwrap_or_default()
    }

    pub fn paste(&mut self, text: &str) -> Result<Vec<u8>> {
        if self.paste.is_some() {
            anyhow::bail!(crate::i18n::text("msg.37f955cdda74bc71"));
        }
        let bracketed = self.parser.screen().bracketed_paste();
        let bytes = if bracketed {
            let sanitized = sanitize_bracketed_paste(text);
            format!("\x1b[200~{sanitized}\x1b[201~").into_bytes()
        } else {
            text.as_bytes().to_vec()
        };
        let delay = self
            .ssh_options()
            .map_or(0, |options| options.paste_delay_ms.min(1000));
        if delay == 0 || bytes.is_empty() {
            self.write(&bytes)?;
        } else {
            let encoded = self.codec.encode(&bytes)?;
            anyhow::ensure!(
                encoded.len() <= 1024 * 1024,
                crate::i18n::text("msg.7f96a8ced59eb3f6")
            );
            self.input_revision = self.input_revision.wrapping_add(1);
            self.parser.screen_mut().set_scrollback(0);
            self.selection = None;
            self.input_pending = Some(self.ai_screen_fingerprint());
            self.paste = Some(PacedPaste {
                bytes: encoded,
                offset: 0,
                interval: std::time::Duration::from_millis(u64::from(delay)),
                ready_at: std::time::Instant::now(),
                bracketed,
                interrupting: false,
            });
        }
        Ok(bytes)
    }

    pub fn poll_paste(&mut self, ctx: &eframe::egui::Context) {
        let Some(mut paste) = self.paste.take() else { return };
        let now = std::time::Instant::now();
        if paste.ready_at <= now {
            let mut end = (paste.offset + 256).min(paste.bytes.len());
            if paste.bracketed && paste.bytes.len() - end < b"\x1b[201~".len() {
                end = paste.bytes.len();
            }
            match self.io.try_write(&paste.bytes[paste.offset..end]) {
                Ok(true) => {
                    if !paste.bracketed {
                        self.track_exit_input(&paste.bytes[paste.offset..end]);
                    } else if !paste.bytes.contains(&b'\r') && !paste.bytes.contains(&b'\n') {
                        if self.history_prompt.is_none()
                            && self.ssh_authenticated()
                            && self.history_echo.is_none()
                        {
                            self.history_prompt = self.ready_history_prompt();
                        }
                        self.clear_exit_line_only();
                        self.exit_line_exact = false;
                    }
                    paste.offset = end;
                    if end == paste.bytes.len() {
                        return;
                    }
                    paste.ready_at = now + paste.interval;
                }
                Ok(false) => paste.ready_at = now + std::time::Duration::from_millis(20),
                Err(error) => {
                    self.error = error.to_string();
                    return;
                }
            }
        }
        ctx.request_repaint_after(paste.ready_at.saturating_duration_since(now));
        self.paste = Some(paste);
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub fn write_macro_step(&mut self, bytes: &[u8], has_next: bool) -> Result<Option<u64>> {
        let revision = self.prompt_revision();
        let expect_prompt = has_next
            && bytes
                .last()
                .is_some_and(|byte| matches!(byte, b'\r' | b'\n'))
            && (revision > 0 || (self.ssh_host().is_some() && self.ai_shell_ready()));
        self.write(bytes)?;
        Ok(expect_prompt.then_some(revision))
    }

    pub fn macro_prompt_ready(&self, revision: u64) -> bool {
        if revision == 0 {
            self.ai_shell_ready()
        } else {
            self.prompt_revision() != revision && !self.parser.screen().alternate_screen()
        }
    }

    pub(crate) fn input_revision(&self) -> u64 {
        self.input_revision
    }

    pub(crate) fn ai_shell_ready(&self) -> bool {
        self.paste.is_none() && self.input_pending.is_none() && self.ai_empty_prompt()
    }

    fn ai_screen_fingerprint(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let screen = self.parser.screen();
        let (row, column) = screen.cursor_position();
        let (rows, columns) = screen.size();
        let mut hash = Sha256::new();
        hash.update(row.to_le_bytes());
        hash.update(column.to_le_bytes());
        hash.update(rows.get().to_le_bytes());
        hash.update(columns.get().to_le_bytes());
        for y in 0..rows.get() {
            for x in 0..columns.get() {
                if let Some(cell) = screen.cell(y, x) {
                    hash.update(cell.contents().len().to_le_bytes());
                    hash.update(cell.contents().as_bytes());
                }
            }
        }
        hash.finalize().into()
    }

    fn ai_empty_prompt(&self) -> bool {
        self.ready_prompt().is_some()
    }

    fn ready_prompt(&self) -> Option<zeroize::Zeroizing<String>> {
        let screen = self.parser.screen();
        if self.ended
            || screen.alternate_screen()
            || screen.hide_cursor()
            || screen.scrollback() != 0
            || self.mouse_reporting()
        {
            return None;
        }
        let (row, column) = screen.cursor_position();
        let (rows, columns) = screen.size();
        if row >= rows.get()
            || column >= columns.get()
            || screen.row_wrapped(row)
            || row > 0 && screen.row_wrapped(row - 1)
        {
            return None;
        }
        let mut before = zeroize::Zeroizing::new(String::new());
        for index in 0..columns.get() {
            let Some(cell) = screen.cell(row, index) else {
                return None;
            };
            if index >= column {
                if cell.is_wide_continuation() || !cell.contents().trim().is_empty() {
                    return None;
                }
            } else if !cell.is_wide_continuation() {
                if cell.has_contents() {
                    before.push_str(cell.contents());
                } else {
                    before.push(' ');
                }
            }
        }
        crate::ai_security::is_ready_shell_prompt(&before).then_some(before)
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        if self.resize_cache == Some(((rows, cols), self.revision))
            && self.actual_size() == self.size
        {
            return Ok(());
        }
        let screen_rows = std::num::NonZeroU16::try_from(rows)?;
        let screen_cols = std::num::NonZeroU16::try_from(cols)?;
        if self.actual_size() == (rows, cols) && self.size == (rows, cols) {
            self.parser.set_size(screen_rows, screen_cols);
            self.resize_cache = Some(((rows, cols), self.revision));
            return Ok(());
        }
        let old_size = self.size;
        self.parser.set_size(screen_rows, screen_cols);
        let actual = self.actual_size();
        if actual != old_size {
            if !self.ended {
                if let Err(error) = self.io.control(Control::Resize(actual.0, actual.1)) {
                    if let (Ok(old_rows), Ok(old_cols)) = (
                        std::num::NonZeroU16::try_from(old_size.0),
                        std::num::NonZeroU16::try_from(old_size.1),
                    ) {
                        self.parser.set_size(old_rows, old_cols);
                    }
                    self.resize_cache = None;
                    return Err(error);
                }
            }
            self.size = actual;
            if self.input_pending.is_some() {
                self.input_pending = Some(self.ai_screen_fingerprint());
            }
            self.revision = self.revision.wrapping_add(1);
            self.selection = None;
            self.search_scroll_request = None;
        }
        self.resize_cache = Some(((rows, cols), self.revision));
        Ok(())
    }
    pub fn actual_size(&self) -> (u16, u16) {
        let (rows, cols) = self.parser.screen().size();
        (rows.get(), cols.get())
    }
    pub fn resize_status(&self) -> vt100::ResizeStatus {
        self.parser.screen().resize_status()
    }
    pub fn take_search_scroll_request(&mut self) -> Option<crate::terminal_search::Selection> {
        self.search_scroll_request.take()
    }

    pub fn show_search(&mut self, ui: &mut eframe::egui::Ui, focus: bool) {
        if focus {
            self.search.open();
        }
        let actual = self.actual_size();
        if let Some((first, last)) = self
            .search
            .show(ui, &mut self.parser, actual, self.revision)
        {
            let mut selection = crate::terminal_selection::HistorySelection::new(
                self.parser.screen(),
                (0, 0),
                (0, 0),
                false,
            );
            selection.anchor = first;
            selection.end = last;
            self.selection = Some(selection);
            self.search_scroll_request = selection
                .visible(self.parser.screen())
                .map(|visible| (visible.anchor, visible.end));
        }
    }

    pub fn mouse_reporting(&self) -> bool {
        !self.ended
            && self.parser.screen().scrollback() == 0
            && self.parser.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None
    }

    pub fn report_mouse(
        &mut self,
        ctx: &eframe::egui::Context,
        view: crate::terminal_mouse::View,
    ) -> Result<()> {
        if !self.mouse_reporting() {
            return self.release_mouse();
        }
        let screen = self.parser.screen();
        let bytes = self.mouse.collect(
            ctx,
            view,
            screen.mouse_protocol_mode(),
            screen.mouse_protocol_encoding(),
        );
        if !bytes.is_empty() {
            self.io.write(&bytes)?;
        }
        Ok(())
    }

    pub fn release_mouse(&mut self) -> Result<()> {
        let screen = self.parser.screen();
        let mut bytes = Vec::new();
        self.mouse.release_all(
            &mut bytes,
            screen.mouse_protocol_mode(),
            screen.mouse_protocol_encoding(),
        );
        if !self.ended && !bytes.is_empty() {
            self.io.write(&bytes)?;
        }
        Ok(())
    }

    pub fn selected_text(&mut self, bidi_enabled: bool) -> Option<String> {
        self.selection?.text(self.parser.screen_mut(), bidi_enabled)
    }

    pub fn scroll(&mut self, delta: i32) {
        let offset = self.parser.screen().scrollback();
        let next = if delta >= 0 {
            offset.saturating_add(delta as usize)
        } else {
            offset.saturating_sub(delta.unsigned_abs() as usize)
        };
        self.parser.screen_mut().set_scrollback(next);
    }

    pub fn history_scroll_key(
        &self,
        key: eframe::egui::Key,
        modifiers: eframe::egui::Modifiers,
    ) -> Option<i32> {
        use eframe::egui::Key;
        if !modifiers.shift
            || modifiers.ctrl
            || modifiers.alt
            || modifiers.mac_cmd
            || self.parser.screen().alternate_screen()
        {
            return None;
        }
        let page = i32::from(self.size.0.saturating_sub(1).max(1));
        match key {
            Key::ArrowUp => Some(1),
            Key::ArrowDown => Some(-1),
            Key::PageUp => Some(page),
            Key::PageDown => Some(-page),
            Key::Home => Some(i32::MAX),
            Key::End => Some(i32::MIN),
            _ => None,
        }
    }

    pub fn can_break(&self) -> bool {
        matches!(self.io.kind, Kind::Telnet | Kind::Serial)
    }
    pub fn encoding(&self) -> TextEncoding {
        self.codec.source
    }
    pub fn requires_utf8(&self) -> bool {
        self.launcher_profile
            .as_ref()
            .is_some_and(crate::launchers::Profile::requires_utf8)
    }
    pub fn set_encoding(&mut self, encoding: TextEncoding) -> Result<()> {
        if self.requires_utf8() && encoding != TextEncoding::Utf8 {
            anyhow::bail!(crate::i18n::text("msg.58dea28270115d1d"));
        }
        if encoding == self.codec.source {
            return Ok(());
        }
        let tail = self.codec.decode(&[], true)?;
        self.process_text(&tail);
        self.codec = Codec::new(encoding);
        Ok(())
    }
    pub fn send_break(&self) -> Result<()> {
        self.io.control(Control::Break)
    }
    pub fn set_lines(&mut self, dtr: bool, rts: bool) -> Result<()> {
        self.io.control(Control::Lines { dtr, rts })?;
        self.serial_lines = Some((dtr, rts));
        Ok(())
    }
}

pub fn local_command() -> CommandBuilder {
    #[cfg(windows)]
    let shell = "powershell.exe".to_owned();
    #[cfg(not(windows))]
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
    let mut command = CommandBuilder::new(shell);
    command.env("TERM", "xterm-256color");
    command
}

pub fn apply_local_home(command: &mut CommandBuilder, explicit_directory: bool) -> Result<()> {
    if let Some(home) = crate::storage::ShellHome::load()?.directory()? {
        command.env("HOME", &home);
        #[cfg(windows)]
        command.env("USERPROFILE", &home);
        if !explicit_directory {
            command.cwd(&home);
        }
    }
    Ok(())
}

fn sanitize_bracketed_paste(text: &str) -> String {
    text.chars()
        .filter(|&ch| ch != '\x1b' && !matches!(ch, '\u{0080}'..='\u{009F}'))
        .collect()
}


