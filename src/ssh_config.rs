
use directories::BaseDirs;
use std::path::PathBuf;

#[derive(Default, Debug, PartialEq, Eq)]
pub struct HostConfig {
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_files: Vec<PathBuf>,
}

pub fn lookup(alias: &str) -> HostConfig {
    let mut config = HostConfig::default();
    let mut hostname = false;
    let mut user = false;
    let mut port = false;
    for path in files() {
        apply_file(
            &path,
            alias,
            &mut config,
            &mut hostname,
            &mut user,
            &mut port,
        );
    }
    config
}

fn files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(base) = BaseDirs::new() {
        files.push(base.home_dir().join(".ssh").join("config"));
    }
    #[cfg(unix)]
    files.push(PathBuf::from("/etc/ssh/ssh_config"));
    #[cfg(windows)]
    if let Some(program_data) = std::env::var_os("ProgramData") {
        files.push(PathBuf::from(program_data).join("ssh").join("ssh_config"));
    }
    files
}

fn apply_file(
    path: &PathBuf,
    alias: &str,
    config: &mut HostConfig,
    hostname: &mut bool,
    user: &mut bool,
    port: &mut bool,
) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut active = true;
    for line in text.lines() {
        let line = strip_comment(line).trim();
        if line.is_empty() {
            continue;
        }
        let (keyword, value) = match line
            .char_indices()
            .find(|&(_, character)| character.is_whitespace() || character == '=')
        {
            Some((index, character)) => (
                &line[..index],
                line[index + character.len_utf8()..]
                    .trim_start_matches(|c: char| c.is_whitespace() || c == '=')
                    .trim(),
            ),
            None => (line, ""),
        };
        match keyword.to_ascii_lowercase().as_str() {
            "host" => active = matches_patterns(value, alias),
            "match" => active = false,
            "hostname" if active && !*hostname => {
                if let Some(value) = first_value(value) {
                    config.hostname = Some(expand_hostname_tokens(&value, alias));
                    *hostname = true;
                }
            }
            "user" if active && !*user => {
                if let Some(value) = first_value(value) {
                    config.user = Some(value);
                    *user = true;
                }
            }
            "port" if active && !*port => {
                if let Some(value) = first_value(value).and_then(|value| value.parse::<u16>().ok())
                {
                    if value != 0 {
                        config.port = Some(value);
                        *port = true;
                    }
                }
            }
            "identityfile" if active => {
                if let Some(value) = first_value(value) {
                    let expanded = crate::ssh_session_info::expand_user_path(&expand_hostname_tokens(
                        &value, alias,
                    ));
                    if !config.identity_files.contains(&expanded) {
                        config.identity_files.push(expanded);
                    }
                }
            }
            _ => {}
        }
    }
}

fn expand_hostname_tokens(template: &str, alias: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('h') => out.push_str(alias),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (index, character) in line.char_indices() {
        match character {
            '"' | '\'' if quote == Some(character) => quote = None,
            '"' | '\'' if quote.is_none() => quote = Some(character),
            '#' if quote.is_none() => return &line[..index],
            _ => {}
        }
    }
    line
}

fn first_value(value: &str) -> Option<String> {
    let value = value.trim();
    let value = match value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some(inner) => inner,
        None => value,
    };
    let value = value.trim();
    (!value.is_empty() && !value.chars().any(char::is_control)).then(|| value.to_owned())
}

fn matches_patterns(patterns: &str, alias: &str) -> bool {
    let mut matched = false;
    for pattern in patterns.split_whitespace() {
        if let Some(negative) = pattern.strip_prefix('!') {
            if wildcard(negative, alias) {
                return false;
            }
        } else if wildcard(pattern, alias) {
            matched = true;
        }
    }
    matched
}

fn wildcard(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.to_ascii_lowercase().chars().collect();
    let text: Vec<char> = text.to_ascii_lowercase().chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}


