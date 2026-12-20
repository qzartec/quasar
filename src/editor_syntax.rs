use eframe::egui;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

const MAX_PARSE_LINE_BYTES: usize = 16 * 1024;

struct ScopeMatchers {
    comment: Scope,
    string: Scope,
    constant_numeric: Scope,
    keyword: Scope,
    storage: Scope,
    constant_language: Scope,
    entity_name_function: Scope,
    support_function: Scope,
    entity_other_attribute_name: Scope,
    entity_name_type: Scope,
    support_type: Scope,
    entity_name_tag: Scope,
    punctuation: Scope,
}

fn scope_matchers() -> &'static ScopeMatchers {
    static MATCHERS: OnceLock<ScopeMatchers> = OnceLock::new();
    MATCHERS.get_or_init(|| ScopeMatchers {
        comment: Scope::new("comment").unwrap(),
        string: Scope::new("string").unwrap(),
        constant_numeric: Scope::new("constant.numeric").unwrap(),
        keyword: Scope::new("keyword").unwrap(),
        storage: Scope::new("storage").unwrap(),
        constant_language: Scope::new("constant.language").unwrap(),
        entity_name_function: Scope::new("entity.name.function").unwrap(),
        support_function: Scope::new("support.function").unwrap(),
        entity_other_attribute_name: Scope::new("entity.other.attribute-name").unwrap(),
        entity_name_type: Scope::new("entity.name.type").unwrap(),
        support_type: Scope::new("support.type").unwrap(),
        entity_name_tag: Scope::new("entity.name.tag").unwrap(),
        punctuation: Scope::new("punctuation").unwrap(),
    })
}

fn scope_color(stack: &ScopeStack, colors: &crate::theme::ColorTheme) -> [u8; 3] {
    let m = scope_matchers();
    let has = |prefix: Scope| stack.scopes.iter().any(|&s| prefix.is_prefix_of(s));
    if has(m.comment) {
        colors.syntax.comment
    } else if has(m.string) {
        colors.syntax.string
    } else if has(m.constant_numeric) {
        colors.syntax.number
    } else if has(m.keyword) || has(m.storage) || has(m.constant_language) {
        colors.syntax.keyword
    } else if has(m.entity_name_function)
        || has(m.support_function)
        || has(m.entity_other_attribute_name)
    {
        colors.syntax.function
    } else if has(m.entity_name_type) || has(m.support_type) || has(m.entity_name_tag) {
        colors.syntax.type_name
    } else if has(m.punctuation) {
        colors.syntax.operator
    } else {
        colors.foreground
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub const FORMATS: &[(&str, &str)] = &[
    ("Plain text", "txt"),
    ("Rust", "rs"),
    ("Python", "py"),
    ("JavaScript", "js"),
    ("TypeScript", "ts"),
    ("Java", "java"),
    ("C", "c"),
    ("C++", "cpp"),
    ("C#", "cs"),
    ("Go", "go"),
    ("PHP", "php"),
    ("Ruby", "rb"),
    ("Shell", "sh"),
    ("PowerShell", "ps1"),
    ("SQL", "sql"),
    ("HTML", "html"),
    ("CSS", "css"),
    ("JSON", "json"),
    ("XML", "xml"),
    ("YAML", "yaml"),
    ("TOML", "toml"),
    ("Markdown", "md"),
    ("INI", "ini"),
    ("Lua", "lua"),
    ("Perl", "pl"),
    ("R", "r"),
    ("Swift", "swift"),
    ("Kotlin", "kt"),
    ("Dockerfile", "dockerfile"),
    ("Makefile", "makefile"),
    ("Batch", "bat"),
    ("TSX", "tsx"),
];

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

fn powershell(
    colors: &crate::theme::ColorTheme,
    text: &str,
    width: f32,
    cancel: &AtomicBool,
) -> Option<egui::text::LayoutJob> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let mut offset = 0;
    while offset < text.len() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let tail = &text[offset..];
        let first = tail.chars().next().unwrap();
        let mut end = offset + first.len_utf8();
        let mut color = colors.foreground;
        if tail.starts_with("<#") {
            end = tail.find("#>").map_or(text.len(), |i| offset + i + 2);
            color = colors.syntax.comment;
        } else if first == '#' {
            end = tail.find('\n').map_or(text.len(), |i| offset + i);
            color = colors.syntax.comment;
        } else if tail.starts_with("@\"\n")
            || tail.starts_with("@'\n")
            || tail.starts_with("@\"\r\n")
            || tail.starts_with("@'\r\n")
        {
            let quote = tail.as_bytes()[1] as char;
            let terminator = format!("\n{quote}@");
            end = tail[2..]
                .find(&terminator)
                .map_or(text.len(), |i| offset + 2 + i + terminator.len());
            color = colors.syntax.string;
        } else if first == '\'' || first == '"' {
            let mut iter = tail.char_indices().skip(1).peekable();
            end = text.len();
            while let Some((index, ch)) = iter.next() {
                if ch == '`' && first == '"' {
                    iter.next();
                    continue;
                }
                if ch == first {
                    if first == '\'' && iter.peek().is_some_and(|(_, next)| *next == '\'') {
                        iter.next();
                        continue;
                    }
                    end = offset + index + ch.len_utf8();
                    break;
                }
            }
            color = colors.syntax.string;
        } else if first == '$' {
            if tail.starts_with("${") {
                end = tail.find('}').map_or(text.len(), |i| offset + i + 1);
            } else {
                end = offset
                    + tail
                        .char_indices()
                        .skip(1)
                        .take_while(|(_, c)| {
                            c.is_alphanumeric() || matches!(c, '_' | ':' | '?' | '^')
                        })
                        .map(|(i, c)| i + c.len_utf8())
                        .last()
                        .unwrap_or(1);
            }
            color = colors.syntax.type_name;
        } else if first.is_ascii_digit() {
            end = offset
                + tail
                    .char_indices()
                    .take_while(|(_, c)| c.is_ascii_alphanumeric() || matches!(c, '.' | '_'))
                    .map(|(i, c)| i + c.len_utf8())
                    .last()
                    .unwrap();
            color = colors.syntax.number;
        } else if first.is_alphabetic() || first == '_' {
            let length = tail
                .char_indices()
                .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '_' | '-'))
                .map(|(i, c)| i + c.len_utf8())
                .last()
                .unwrap();
            end = offset + length;
            let token = tail[..length].to_ascii_lowercase();
            if [
                "begin",
                "break",
                "catch",
                "class",
                "continue",
                "data",
                "define",
                "do",
                "dynamicparam",
                "else",
                "elseif",
                "end",
                "enum",
                "exit",
                "filter",
                "finally",
                "for",
                "foreach",
                "from",
                "function",
                "hidden",
                "if",
                "in",
                "inlinescript",
                "parallel",
                "param",
                "process",
                "return",
                "sequence",
                "static",
                "switch",
                "throw",
                "trap",
                "try",
                "until",
                "using",
                "var",
                "while",
                "workflow",
            ]
            .contains(&token.as_str())
            {
                color = colors.syntax.keyword;
            } else if token.contains('-') {
                color = colors.syntax.function;
            }
        } else if "{}[]();|&=+-*/!<>.,:".contains(first) {
            color = colors.syntax.operator;
        }
        job.append(
            &text[offset..end],
            0.0,
            egui::TextFormat::simple(egui::FontId::monospace(14.0), crate::theme::rgb(color)),
        );
        offset = end;
    }
    Some(job)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn layout(
    ctx: &egui::Context,
    text: &str,
    extension: &str,
    width: f32,
) -> egui::text::LayoutJob {
    let colors = crate::theme::active_colors(ctx);
    layout_colors(&colors, text, extension, width)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn layout_colors(
    colors: &crate::theme::ColorTheme,
    text: &str,
    extension: &str,
    width: f32,
) -> egui::text::LayoutJob {
    let cancel = AtomicBool::new(false);
    layout_colors_cancellable(colors, text, extension, width, &cancel).unwrap_or_default()
}

pub fn layout_colors_cancellable(
    colors: &crate::theme::ColorTheme,
    text: &str,
    extension: &str,
    width: f32,
    cancel: &AtomicBool,
) -> Option<egui::text::LayoutJob> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    if matches!(extension, "ps1" | "psm1" | "psd1") {
        return powershell(colors, text, width, cancel);
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let set = syntaxes();
    let syntax = set
        .find_syntax_by_extension(extension)
        .or_else(|| set.find_syntax_by_token(extension))
        .unwrap_or_else(|| set.find_syntax_plain_text());
    let mut parser = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let font = egui::FontId::monospace(14.0);
    for line in text.split_inclusive('\n') {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if line.len() > MAX_PARSE_LINE_BYTES {
            job.append(
                line,
                0.0,
                egui::TextFormat::simple(font.clone(), crate::theme::rgb(colors.foreground)),
            );
            continue;
        }
        let Ok(ops) = parser.parse_line(line, set) else {
            job.append(
                line,
                0.0,
                egui::TextFormat::simple(font.clone(), crate::theme::rgb(colors.foreground)),
            );
            continue;
        };
        let mut offset = 0;
        for (position, operation) in ops.iter().chain(std::iter::once(&(
            line.len(),
            syntect::parsing::ScopeStackOp::Noop,
        ))) {
            if *position > offset {
                let color = scope_color(&stack, colors);
                job.append(
                    &line[offset..*position],
                    0.0,
                    egui::TextFormat::simple(font.clone(), crate::theme::rgb(color)),
                );
            }
            let _ = stack.apply(operation);
            offset = *position;
        }
    }
    Some(job)
}




