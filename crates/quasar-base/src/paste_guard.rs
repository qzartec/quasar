use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum MousePasteMode {
    #[default]
    ContextMenu,
    MiddleClick,
    RightClick,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum PasteNewlinePolicy {
    #[default]
    AskOnAnyNewline,
    AskOnMultipleLines,
    SkipOrdinaryPrompt,
}

impl PasteNewlinePolicy {
    pub const ALL: [Self; 3] = [
        Self::AskOnAnyNewline,
        Self::AskOnMultipleLines,
        Self::SkipOrdinaryPrompt,
    ];

    pub fn from_legacy_flag(enabled: bool) -> Self {
        if enabled {
            Self::AskOnAnyNewline
        } else {
            Self::SkipOrdinaryPrompt
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AskOnAnyNewline => crate::i18n::text("msg.bf992583501e93c3"),
            Self::AskOnMultipleLines => crate::i18n::text("msg.6cac61b6c53cf325"),
            Self::SkipOrdinaryPrompt => crate::i18n::text("msg.2efcd436d7e2ebb2"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PasteTransform {
    AsIs,
    StripTrailingNewline,
    CollapseToSingleLine,
}

impl PasteTransform {
    pub const ALL: [Self; 3] = [
        Self::AsIs,
        Self::StripTrailingNewline,
        Self::CollapseToSingleLine,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::AsIs => crate::i18n::text("msg.8d476ba473b27ae1"),
            Self::StripTrailingNewline => crate::i18n::text("msg.54131af4916b2ea0"),
            Self::CollapseToSingleLine => crate::i18n::text("msg.2fb82b2e61cda48f"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PasteTransformPreview {
    pub transform: PasteTransform,
    pub payload: String,
    pub preview: String,
    pub analysis: PasteAnalysis,
}

pub const LARGE_PASTE_LINES: usize = 200;
pub const LARGE_PASTE_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DangerPattern {
    PipeToShell,
    RecursiveRootDelete,
    HereDoc,
    UnclosedQuote,
    LargePayload,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PasteAnalysis {
    pub lines: usize,
    pub breaks: usize,
    pub bytes: usize,
    pub hidden: usize,
    pub bidi_overrides: usize,
    pub zero_width: usize,
    pub control_chars: usize,
    pub trailing_break: bool,
    pub has_heredoc: bool,
    pub has_unclosed_quote: bool,
    pub is_large_paste: bool,
    pub dangerous: Vec<DangerPattern>,
}

impl PasteAnalysis {
    pub fn has_mandatory_warning(&self, prod: bool) -> bool {
        self.hidden > 0
            || self.has_heredoc
            || self.has_unclosed_quote
            || self.is_large_paste
            || !self.dangerous.is_empty()
            || (prod && self.breaks > 0)
    }

    pub fn needs_confirm_with_policy(&self, prod: bool, policy: PasteNewlinePolicy) -> bool {
        if self.has_mandatory_warning(prod) {
            return true;
        }
        match policy {
            PasteNewlinePolicy::AskOnAnyNewline => self.breaks > 0,
            PasteNewlinePolicy::AskOnMultipleLines => self.lines > 1,
            PasteNewlinePolicy::SkipOrdinaryPrompt => false,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn needs_confirm(&self, prod: bool, guard_enabled: bool) -> bool {
        self.needs_confirm_with_policy(prod, PasteNewlinePolicy::from_legacy_flag(guard_enabled))
    }

    pub fn is_dangerous(&self) -> bool {
        !self.dangerous.is_empty()
    }
}

#[derive(Clone, Debug)]
pub struct PendingPaste {
    pub text: String,
    pub analysis: PasteAnalysis,
    pub is_prod: bool,
    pub broadcast: bool,
}

pub fn is_bidi_override(ch: char) -> bool {
    matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

pub fn is_zero_width(ch: char) -> bool {
    matches!(ch, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}')
}

pub fn is_hidden_control(ch: char) -> bool {
    let code = ch as u32;
    if matches!(ch, '\t' | '\n' | '\r') {
        return false;
    }
    code <= 0x1F || code == 0x7F || (0x80..=0x9F).contains(&code)
}

pub fn is_hidden_char(ch: char) -> bool {
    is_hidden_control(ch) || is_zero_width(ch) || is_bidi_override(ch)
}

fn is_single_char_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

pub fn analyze(text: &str) -> PasteAnalysis {
    if text.is_empty() {
        return PasteAnalysis::default();
    }

    let mut analysis = PasteAnalysis::default();
    let mut chars = text.chars().peekable();
    let mut last_was_break = false;
    let mut normalized_for_danger = String::with_capacity(text.len());

    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            analysis.breaks += 1;
            last_was_break = true;
            normalized_for_danger.push('\n');
            continue;
        }

        let is_break = is_single_char_break(ch);
        if is_break {
            analysis.breaks += 1;
            last_was_break = true;
            normalized_for_danger.push('\n');
        } else {
            last_was_break = false;
        }

        if is_bidi_override(ch) {
            analysis.bidi_overrides += 1;
            analysis.hidden += 1;
        } else if is_zero_width(ch) {
            analysis.zero_width += 1;
            analysis.hidden += 1;
        } else if is_hidden_control(ch) {
            analysis.control_chars += 1;
            analysis.hidden += 1;
        } else if !is_break {
            normalized_for_danger.push(ch);
        }
    }

    analysis.bytes = text.len();
    analysis.trailing_break = last_was_break;
    analysis.lines = if last_was_break {
        analysis.breaks.max(1)
    } else {
        analysis.breaks + 1
    };

    if has_pipe_to_shell(&normalized_for_danger) {
        analysis.dangerous.push(DangerPattern::PipeToShell);
    }
    if has_recursive_root_delete(&normalized_for_danger) {
        analysis.dangerous.push(DangerPattern::RecursiveRootDelete);
    }
    let lexed = crate::shell_lexer::lex_posix_command(&normalized_for_danger);
    if lexed.has_heredoc {
        analysis.has_heredoc = true;
        analysis.dangerous.push(DangerPattern::HereDoc);
    }
    if lexed.has_unclosed_quote {
        analysis.has_unclosed_quote = true;
        analysis.dangerous.push(DangerPattern::UnclosedQuote);
    }
    if analysis.lines > LARGE_PASTE_LINES || analysis.bytes > LARGE_PASTE_BYTES {
        analysis.is_large_paste = true;
        analysis.dangerous.push(DangerPattern::LargePayload);
    }

    analysis
}

pub fn should_confirm_paste_with_policy(
    text: &str,
    prod: bool,
    policy: PasteNewlinePolicy,
) -> Option<PasteAnalysis> {
    let analysis = analyze(text);
    analysis
        .needs_confirm_with_policy(prod, policy)
        .then_some(analysis)
}

pub fn strip_trailing_newlines(text: &str) -> String {
    text.trim_end_matches(is_single_char_break).to_owned()
}

pub fn apply_transform(text: &str, transform: PasteTransform) -> String {
    match transform {
        PasteTransform::AsIs => text.to_owned(),
        PasteTransform::StripTrailingNewline => strip_trailing_newlines(text),
        PasteTransform::CollapseToSingleLine => strip_newlines_and_hidden(text),
    }
}

pub fn preview_transforms(text: &str) -> [PasteTransformPreview; 3] {
    PasteTransform::ALL.map(|transform| {
        let payload = apply_transform(text, transform);
        let preview = format_preview_with_trailing_break(&payload);
        let analysis = analyze(&payload);
        PasteTransformPreview {
            transform,
            payload,
            preview,
            analysis,
        }
    })
}

fn format_preview_with_trailing_break(text: &str) -> String {
    if text.ends_with("\r\n") {
        let head = &text[..text.len() - 2];
        format!("{}[CRLF]", format_hidden_preview(head))
    } else if text.ends_with('\n') {
        let head = &text[..text.len() - 1];
        format!("{}[LF]", format_hidden_preview(head))
    } else {
        format_hidden_preview(text)
    }
}

pub fn strip_newlines_and_hidden(text: &str) -> String {
    let mut segments: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            if !current.is_empty() {
                segments.push(std::mem::take(&mut current));
            }
            continue;
        }
        if is_single_char_break(ch) {
            if !current.is_empty() {
                segments.push(std::mem::take(&mut current));
            }
            continue;
        }
        if is_hidden_char(ch) {
            continue;
        }
        current.push(ch);
    }
    if !current.is_empty() {
        segments.push(current);
    }

    let mut result = String::with_capacity(text.len());
    for segment in segments {
        if segment.trim().is_empty() && result.is_empty() {
            continue;
        }
        if !result.is_empty() {
            let needs_space = !result.ends_with(char::is_whitespace)
                && !segment.starts_with(char::is_whitespace);
            if needs_space {
                result.push(' ');
            }
        }
        result.push_str(&segment);
    }
    result
}

pub fn format_hidden_preview(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                    out.push('\n');
                } else {
                    out.push_str("[CR]");
                }
            }
            '\n' | '\t' => out.push(ch),
            '\u{0000}' => out.push_str("[NUL]"),
            '\u{000B}' => out.push_str("[VT]"),
            '\u{000C}' => out.push_str("[FF]"),
            '\u{001B}' => out.push_str("[ESC]"),
            '\u{0085}' => out.push_str("[NEL]"),
            '\u{200B}' => out.push_str("[ZWSP]"),
            '\u{200C}' => out.push_str("[ZWNJ]"),
            '\u{200D}' => out.push_str("[ZWJ]"),
            '\u{2060}' => out.push_str("[WJ]"),
            '\u{FEFF}' => out.push_str("[BOM]"),
            '\u{2028}' => out.push_str("[U+2028]"),
            '\u{2029}' => out.push_str("[U+2029]"),
            c if is_bidi_override(c) || is_hidden_control(c) => {
                out.push_str(&format!("[U+{:04X}]", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn strip_quotes(token: &str) -> &str {
    let bytes = token.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &token[1..token.len() - 1]
    } else {
        token
    }
}

fn command_basename(token: &str) -> &str {
    let unquoted = strip_quotes(token).trim_start_matches('(');
    unquoted.rsplit('/').next().unwrap_or(unquoted)
}

fn split_logical_commands(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\n' | ';' => {
                if !current.trim().is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            '&' if chars.peek() == Some(&'&') => {
                let _ = chars.next();
                if !current.trim().is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            '|' if chars.peek() == Some(&'|') => {
                let _ = chars.next();
                if !current.trim().is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

fn first_command_name<'a>(tokens: &'a [&'a str]) -> Option<(&'a str, usize)> {
    let mut idx = 0;
    while idx < tokens.len() {
        let token = tokens[idx];
        if token.contains('=') && !token.starts_with('-') && !token.starts_with('/') {
            idx += 1;
            continue;
        }
        let base = command_basename(token).to_ascii_lowercase();
        match base.as_str() {
            "sudo" => {
                idx += 1;
                while idx < tokens.len() && tokens[idx].starts_with('-') {
                    let flag = tokens[idx];
                    idx += 1;
                    if matches!(flag, "-u" | "-g" | "-C" | "-h" | "-p" | "-r" | "-t")
                        && idx < tokens.len()
                    {
                        idx += 1;
                    }
                }
            }
            "env" | "command" | "nohup" | "nice" | "time" => {
                idx += 1;
                while idx < tokens.len() && tokens[idx].starts_with('-') {
                    idx += 1;
                }
            }
            _ => return Some((command_basename(token), idx + 1)),
        }
    }
    None
}

fn has_pipe_to_shell(text: &str) -> bool {
    for cmd in split_logical_commands(text) {
        let stages: Vec<&str> = cmd.split('|').collect();
        if stages.len() < 2 {
            continue;
        }
        let mut saw_downloader = false;
        for stage in stages {
            let tokens: Vec<&str> = stage.split_whitespace().collect();
            let Some((name, _)) = first_command_name(&tokens) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "curl" | "wget") {
                saw_downloader = true;
            } else if saw_downloader
                && matches!(lower.as_str(), "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh")
            {
                return true;
            }
        }
    }
    false
}

fn has_recursive_root_delete(text: &str) -> bool {
    for cmd in split_logical_commands(text) {
        for stage in cmd.split('|') {
            let tokens: Vec<&str> = stage.split_whitespace().collect();
            let Some((name, arg_start)) = first_command_name(&tokens) else {
                continue;
            };
            if !name.eq_ignore_ascii_case("rm") {
                continue;
            }
            let mut recursive = false;
            let mut force = false;
            let mut targets_root = false;
            let mut end_of_flags = false;
            for &raw in &tokens[arg_start..] {
                if !end_of_flags && raw == "--" {
                    end_of_flags = true;
                    continue;
                }
                if !end_of_flags && raw.starts_with("--") {
                    if raw == "--recursive" {
                        recursive = true;
                    } else if raw == "--force" {
                        force = true;
                    }
                    continue;
                }
                if !end_of_flags && raw.starts_with('-') && raw.len() > 1 {
                    for flag in raw[1..].chars() {
                        match flag {
                            'r' | 'R' => recursive = true,
                            'f' => force = true,
                            _ => {}
                        }
                    }
                    continue;
                }
                let cleaned = strip_quotes(raw);
                if cleaned == "/" || cleaned == "/*" {
                    targets_root = true;
                }
            }
            if recursive && force && targets_root {
                return true;
            }
        }
    }
    false
}


