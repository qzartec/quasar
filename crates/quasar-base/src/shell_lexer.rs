use regex::{NoExpand, Regex};
use std::net::Ipv6Addr;
use std::sync::OnceLock;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellToken {
    Word(String),
    Operator(ShellOp),
    Substitution,
    UnclosedQuote,
    HereDoc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellOp {
    Semi,
    And,
    Or,
    Pipe,
    PipeErr,
    Bg,
    RedirectOut,
    RedirectAppend,
    RedirectIn,
    FdDup,
    SubshellOpen,
    SubshellClose,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LexedCommand {
    pub segments: Vec<Vec<String>>,
    pub has_substitution: bool,
    pub has_heredoc: bool,
    pub has_unclosed_quote: bool,
    pub has_file_redirect: bool,
    pub hides_program: bool,
}

fn is_all_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn consume_dollar_paren(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    let mut depth = 1usize;
    let mut in_single = false;
    let mut in_double = false;
    while let Some(ch) = chars.next() {
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        match ch {
            '\\' => {
                let _ = chars.next();
            }
            '\'' => in_single = true,
            '"' => in_double = true,
            '(' => depth = depth.saturating_add(1),
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
}

fn consume_backtick(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let _ = chars.next();
        } else if ch == '`' {
            break;
        }
    }
}

fn consume_fd_dup_target(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    if chars.peek() == Some(&'-') {
        let _ = chars.next();
        return true;
    }
    let mut saw_digit = false;
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            saw_digit = true;
            let _ = chars.next();
        } else {
            break;
        }
    }
    saw_digit
}

pub fn tokenize_posix(input: &str) -> Vec<ShellToken> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut current_was_quoted = false;
    let mut chars = input.chars().peekable();

    let flush_word =
        |tokens: &mut Vec<ShellToken>, current: &mut String, in_word: &mut bool, quoted: &mut bool| {
            if *in_word {
                tokens.push(ShellToken::Word(std::mem::take(current)));
                *in_word = false;
                *quoted = false;
            }
        };

    while let Some(ch) = chars.next() {
        match ch {
            ' ' | '\t' | '\r' => {
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
            }
            '\n' => {
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                tokens.push(ShellToken::Operator(ShellOp::Semi));
            }
            '#' if !in_word => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        tokens.push(ShellToken::Operator(ShellOp::Semi));
                        break;
                    }
                }
            }
            '\'' => {
                in_word = true;
                current_was_quoted = true;
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '\'' {
                        closed = true;
                        break;
                    }
                    current.push(c);
                }
                if !closed {
                    tokens.push(ShellToken::UnclosedQuote);
                }
            }
            '"' => {
                in_word = true;
                current_was_quoted = true;
                let mut closed = false;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => {
                            if let Some(next) = chars.next() {
                                if next != '\n' {
                                    current.push(next);
                                }
                            } else {
                                tokens.push(ShellToken::UnclosedQuote);
                                closed = true;
                                break;
                            }
                        }
                        '$' if chars.peek() == Some(&'(') => {
                            let _ = chars.next();
                            tokens.push(ShellToken::Substitution);
                            consume_dollar_paren(&mut chars);
                        }
                        '`' => {
                            tokens.push(ShellToken::Substitution);
                            consume_backtick(&mut chars);
                        }
                        other => current.push(other),
                    }
                }
                if !closed {
                    tokens.push(ShellToken::UnclosedQuote);
                }
            }
            '\\' => {
                if let Some(next) = chars.next() {
                    if next != '\n' {
                        in_word = true;
                        current.push(next);
                    }
                } else {
                    in_word = true;
                    current.push('\\');
                }
            }
            '$' if chars.peek() == Some(&'(') => {
                let _ = chars.next();
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                tokens.push(ShellToken::Substitution);
                consume_dollar_paren(&mut chars);
            }
            '`' => {
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                tokens.push(ShellToken::Substitution);
                consume_backtick(&mut chars);
            }
            ';' => {
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                tokens.push(ShellToken::Operator(ShellOp::Semi));
            }
            '(' => {
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                tokens.push(ShellToken::Operator(ShellOp::SubshellOpen));
            }
            ')' => {
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                tokens.push(ShellToken::Operator(ShellOp::SubshellClose));
            }
            '|' => {
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                if chars.peek() == Some(&'|') {
                    let _ = chars.next();
                    tokens.push(ShellToken::Operator(ShellOp::Or));
                } else if chars.peek() == Some(&'&') {
                    let _ = chars.next();
                    tokens.push(ShellToken::Operator(ShellOp::PipeErr));
                } else {
                    tokens.push(ShellToken::Operator(ShellOp::Pipe));
                }
            }
            '&' => {
                flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                if chars.peek() == Some(&'&') {
                    let _ = chars.next();
                    tokens.push(ShellToken::Operator(ShellOp::And));
                } else if chars.peek() == Some(&'>') {
                    let _ = chars.next();
                    if chars.peek() == Some(&'>') {
                        let _ = chars.next();
                        tokens.push(ShellToken::Operator(ShellOp::RedirectAppend));
                    } else {
                        tokens.push(ShellToken::Operator(ShellOp::RedirectOut));
                    }
                } else {
                    tokens.push(ShellToken::Operator(ShellOp::Bg));
                }
            }
            '>' => {
                if in_word && !current_was_quoted && is_all_ascii_digits(&current) {
                    current.clear();
                    in_word = false;
                    current_was_quoted = false;
                } else {
                    flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                }
                if chars.peek() == Some(&'>') {
                    let _ = chars.next();
                    tokens.push(ShellToken::Operator(ShellOp::RedirectAppend));
                } else if chars.peek() == Some(&'&') {
                    let _ = chars.next();
                    if consume_fd_dup_target(&mut chars) {
                        tokens.push(ShellToken::Operator(ShellOp::FdDup));
                    } else {
                        tokens.push(ShellToken::Operator(ShellOp::RedirectOut));
                    }
                } else {
                    if chars.peek() == Some(&'|') {
                        let _ = chars.next();
                    }
                    tokens.push(ShellToken::Operator(ShellOp::RedirectOut));
                }
            }
            '<' => {
                if in_word && !current_was_quoted && is_all_ascii_digits(&current) {
                    current.clear();
                    in_word = false;
                    current_was_quoted = false;
                } else {
                    flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
                }
                if chars.peek() == Some(&'<') {
                    let _ = chars.next();
                    if matches!(chars.peek(), Some(&'<') | Some(&'-')) {
                        let _ = chars.next();
                    }
                    tokens.push(ShellToken::HereDoc);
                } else if chars.peek() == Some(&'&') {
                    let _ = chars.next();
                    if consume_fd_dup_target(&mut chars) {
                        tokens.push(ShellToken::Operator(ShellOp::FdDup));
                    } else {
                        tokens.push(ShellToken::Operator(ShellOp::RedirectIn));
                    }
                } else {
                    if chars.peek() == Some(&'>') {
                        let _ = chars.next();
                    }
                    tokens.push(ShellToken::Operator(ShellOp::RedirectIn));
                }
            }
            other => {
                in_word = true;
                current.push(other);
            }
        }
    }
    flush_word(&mut tokens, &mut current, &mut in_word, &mut current_was_quoted);
    tokens
}

fn is_env_assignment(word: &str) -> bool {
    if word.starts_with('-') || word.contains('/') {
        return false;
    }
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn unwrap_segment_wrappers(segment: &[String]) -> Vec<String> {
    let mut idx = 0usize;
    while idx < segment.len() {
        let token = &segment[idx];
        if is_env_assignment(token) {
            idx += 1;
            continue;
        }
        let base = token
            .rsplit('/')
            .next()
            .unwrap_or(token)
            .trim_end_matches(".exe")
            .to_ascii_lowercase();
        let next_idx = match base.as_str() {
            "sudo" => {
                let mut j = idx + 1;
                while j < segment.len() {
                    let arg = segment[j].as_str();
                    if arg == "--" {
                        j += 1;
                        break;
                    }
                    if !arg.starts_with('-') {
                        break;
                    }
                    let takes_value = matches!(
                        arg,
                        "-u" | "-g"
                            | "-C"
                            | "-D"
                            | "-R"
                            | "-T"
                            | "-h"
                            | "-p"
                            | "-r"
                            | "-t"
                            | "-U"
                            | "--user"
                            | "--group"
                            | "--chdir"
                            | "--chroot"
                            | "--close-from"
                            | "--command-timeout"
                            | "--host"
                            | "--prompt"
                            | "--role"
                            | "--type"
                            | "--other-user"
                    );
                    j += if takes_value { 2 } else { 1 };
                }
                Some(j)
            }
            "env" => {
                let mut j = idx + 1;
                while j < segment.len() {
                    let arg = segment[j].as_str();
                    if arg == "--" {
                        j += 1;
                        break;
                    }
                    if is_env_assignment(arg) {
                        j += 1;
                        continue;
                    }
                    if !arg.starts_with('-') {
                        break;
                    }
                    let takes_value = matches!(
                        arg,
                        "-u" | "-C" | "-S" | "--unset" | "--chdir" | "--split-string"
                    );
                    j += if takes_value { 2 } else { 1 };
                }
                Some(j)
            }
            "timeout" => {
                let mut j = idx + 1;
                while j < segment.len() {
                    let arg = segment[j].as_str();
                    if arg == "--" {
                        j += 1;
                        break;
                    }
                    if !arg.starts_with('-') {
                        break;
                    }
                    let takes_value = matches!(arg, "-k" | "-s" | "--kill-after" | "--signal");
                    j += if takes_value { 2 } else { 1 };
                }
                if j < segment.len() {
                    j += 1;
                }
                Some(j)
            }
            "nohup" | "command" => {
                let mut j = idx + 1;
                while j < segment.len() {
                    let arg = segment[j].as_str();
                    if arg == "--" {
                        j += 1;
                        break;
                    }
                    if !arg.starts_with('-') {
                        break;
                    }
                    j += 1;
                }
                Some(j)
            }
            "xargs" => {
                let mut j = idx + 1;
                while j < segment.len() {
                    let arg = segment[j].as_str();
                    if arg == "--" {
                        j += 1;
                        break;
                    }
                    if !arg.starts_with('-') {
                        break;
                    }
                    let takes_value = matches!(
                        arg,
                        "-a" | "-d"
                            | "-E"
                            | "-I"
                            | "-L"
                            | "-n"
                            | "-P"
                            | "-s"
                            | "--arg-file"
                            | "--delimiter"
                            | "--eof"
                            | "--replace"
                            | "--max-lines"
                            | "--max-args"
                            | "--max-procs"
                            | "--max-chars"
                    );
                    j += if takes_value { 2 } else { 1 };
                }
                Some(j)
            }
            _ => None,
        };
        if let Some(j) = next_idx {
            if j < segment.len() {
                idx = j;
                continue;
            }
        }
        break;
    }
    if idx < segment.len() {
        segment[idx..].to_vec()
    } else {
        segment.to_vec()
    }
}

fn program_is_hidden(program: &str) -> bool {
    program.contains('*')
        || program.contains('?')
        || program.contains('[')
        || program.contains('$')
}

pub fn lex_posix_command(input: &str) -> LexedCommand {
    let tokens = tokenize_posix(input);
    let mut result = LexedCommand::default();
    let mut current_segment: Vec<String> = Vec::new();
    let mut skip_next_word = false;

    for token in tokens {
        match token {
            ShellToken::Word(word) => {
                if skip_next_word {
                    skip_next_word = false;
                } else {
                    current_segment.push(word);
                }
            }
            ShellToken::Substitution => {
                result.has_substitution = true;
                if current_segment.is_empty() {
                    result.hides_program = true;
                }
            }
            ShellToken::UnclosedQuote => {
                result.has_unclosed_quote = true;
            }
            ShellToken::HereDoc => {
                result.has_heredoc = true;
                skip_next_word = true;
            }
            ShellToken::Operator(op) => match op {
                ShellOp::RedirectOut | ShellOp::RedirectAppend | ShellOp::RedirectIn => {
                    result.has_file_redirect = true;
                    skip_next_word = true;
                }
                ShellOp::FdDup => {}
                ShellOp::Semi
                | ShellOp::And
                | ShellOp::Or
                | ShellOp::Pipe
                | ShellOp::PipeErr
                | ShellOp::Bg
                | ShellOp::SubshellOpen
                | ShellOp::SubshellClose => {
                    skip_next_word = false;
                    if !current_segment.is_empty() {
                        let unwrapped = unwrap_segment_wrappers(&current_segment);
                        if let Some(program) = unwrapped.first() {
                            if program_is_hidden(program) {
                                result.hides_program = true;
                            }
                        }
                        result.segments.push(unwrapped);
                        current_segment.clear();
                    }
                }
            },
        }
    }

    if !current_segment.is_empty() {
        let unwrapped = unwrap_segment_wrappers(&current_segment);
        if let Some(program) = unwrapped.first() {
            if program_is_hidden(program) {
                result.hides_program = true;
            }
        }
        result.segments.push(unwrapped);
    }

    result
}

#[allow(dead_code)]
fn mask_ipv6_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    let bytes = text.as_bytes();
    while index < bytes.len() {
        let start = index;
        if bytes[index] == b'[' {
            if let Some(rel_end) = text[index + 1..].find(']') {
                let inner = &text[index + 1..index + 1 + rel_end];
                let core = inner.split('%').next().unwrap_or(inner);
                if core.contains(':') && core.parse::<Ipv6Addr>().is_ok() {
                    out.push_str("[[REDACTED:ipv6]]");
                    index += rel_end + 2;
                    continue;
                }
            }
        }
        if bytes[index].is_ascii_hexdigit() || bytes[index] == b':' {
            let mut end = index;
            while end < bytes.len()
                && (bytes[end].is_ascii_hexdigit() || matches!(bytes[end], b':' | b'.' | b'%'))
            {
                end += 1;
            }
            let candidate = &text[start..end];
            let trimmed = candidate.trim_end_matches(['.', ':']);
            let core = trimmed.split('%').next().unwrap_or(trimmed);
            let colons = core.bytes().filter(|&b| b == b':').count();
            if colons >= 2 && core.parse::<Ipv6Addr>().is_ok() {
                let trailing = &candidate[trimmed.len()..];
                out.push_str("[REDACTED:ipv6]");
                out.push_str(trailing);
                index = end;
                continue;
            }
            out.push_str(candidate);
            index = end;
        } else {
            let ch = text[index..].chars().next().unwrap();
            out.push(ch);
            index += ch.len_utf8();
        }
    }
    out
}

#[allow(dead_code)]
pub fn mask_network_identifiers(text: &str, extra_hosts: &[&str]) -> String {
    static RDNS_RE: OnceLock<Regex> = OnceLock::new();
    static CLOUD_IP_RE: OnceLock<Regex> = OnceLock::new();
    static IPV4_RE: OnceLock<Regex> = OnceLock::new();
    static INTERNAL_DOMAIN_RE: OnceLock<Regex> = OnceLock::new();
    static BASTION_DOMAIN_RE: OnceLock<Regex> = OnceLock::new();

    let rdns_re = RDNS_RE.get_or_init(|| {
        Regex::new(r"(?i)\b[0-9a-f.]+?\.(?:in-addr|ip6)\.arpa\.?\b").expect("valid rdns regex")
    });
    let cloud_ip_re = CLOUD_IP_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\bip-(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?:-(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}(?:\.[a-z0-9-]+)*\b",
        )
        .expect("valid cloud ip regex")
    });
    let ipv4_re = IPV4_RE.get_or_init(|| {
        Regex::new(r"\b(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?:\.(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}\b")
            .expect("valid ipv4 regex")
    });
    let internal_domain_re = INTERNAL_DOMAIN_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:internal|local|corp|lan|intranet|private|bastion|home\.arpa)\b",
        )
        .expect("valid internal domain regex")
    });
    let bastion_domain_re = BASTION_DOMAIN_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:bastion|jump|jumpbox|gateway)[a-z0-9-]*(?:\.[a-z0-9-]+)+\b")
            .expect("valid bastion domain regex")
    });

    let mut result = text.to_owned();

    let mut hosts: Vec<&str> = extra_hosts
        .iter()
        .copied()
        .map(str::trim)
        .filter(|h| h.len() >= 3)
        .collect();
    hosts.sort_by(|a, b| b.len().cmp(&a.len()));
    hosts.dedup();
    for host in hosts {
        let escaped = regex::escape(host);
        if let Ok(re) = Regex::new(&format!(r"(?i){escaped}")) {
            result = re.replace_all(&result, NoExpand("[REDACTED:host]")).into_owned();
        }
    }

    result = rdns_re
        .replace_all(&result, NoExpand("[REDACTED:rdns]"))
        .into_owned();
    result = cloud_ip_re
        .replace_all(&result, NoExpand("[REDACTED:host]"))
        .into_owned();
    result = ipv4_re
        .replace_all(&result, NoExpand("[REDACTED:ipv4]"))
        .into_owned();
    result = mask_ipv6_tokens(&result);
    result = internal_domain_re
        .replace_all(&result, NoExpand("[REDACTED:host]"))
        .into_owned();
    result = bastion_domain_re
        .replace_all(&result, NoExpand("[REDACTED:host]"))
        .into_owned();

    result
}


