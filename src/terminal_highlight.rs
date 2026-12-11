use eframe::egui::Color32;

pub struct Span {
    pub start: u16,
    pub end: u16,
    pub color: Color32,
}



pub fn row_with_keywords(
    screen: &vt100::Screen,
    row: u16,
    columns: u16,
    all: bool,
    keywords: &std::collections::HashSet<String>,
) -> Vec<Span> {
    let mut spans = Vec::new();
    if all {
        collect_ipv6_spans(screen, row, columns, &mut spans);
    }
    let mut word = String::new();
    let mut start = 0;
    for column in 0..columns {
        let Some(cell) = screen.cell(row, column) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = cell.contents();
        if !text.is_empty()
            && text
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.'))
        {
            if word.is_empty() {
                start = column;
            }
            word.extend(text.chars().flat_map(char::to_lowercase));
        } else if !word.is_empty() {
            push(&mut spans, start, column, &word, all, keywords);
            word.clear();
        }
    }
    if !word.is_empty() {
        push(&mut spans, start, columns, &word, all, keywords);
    }
    spans.sort_by_key(|span| span.start);
    spans
}

fn is_ipv6_char(ch: char) -> bool {
    ch.is_ascii_hexdigit() || matches!(ch, ':' | '[' | ']' | '.')
}

fn collect_ipv6_spans(screen: &vt100::Screen, row: u16, columns: u16, spans: &mut Vec<Span>) {
    let mut token = String::new();
    let mut cols: Vec<u16> = Vec::new();
    let flush = |token: &mut String, cols: &mut Vec<u16>, spans: &mut Vec<Span>| {
        if token.contains(':') && !cols.is_empty() {
            let trimmed_end = token.trim_end_matches([':', '.']);
            let mut candidate = trimmed_end;
            let mut left_skip = 0usize;
            if let Some(rest) = candidate.strip_prefix('[') {
                if let Some((inside, _after)) = rest.split_once(']') {
                    candidate = inside;
                    left_skip = 1;
                }
            } else {
                let before_trim = candidate.len();
                candidate = candidate.trim_start_matches('.');
                left_skip = before_trim - candidate.len();
            }
            if candidate.contains(':') && candidate.parse::<std::net::Ipv6Addr>().is_ok() {
                let char_len = candidate.chars().count();
                if let (Some(&s), Some(&e)) =
                    (cols.get(left_skip), cols.get(left_skip + char_len - 1))
                {
                    spans.push(Span {
                        start: s,
                        end: e + 1,
                        color: Color32::from_rgb(137, 208, 255),
                    });
                }
            }
        }
        token.clear();
        cols.clear();
    };
    for column in 0..columns {
        let Some(cell) = screen.cell(row, column) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let text = cell.contents();
        if text.len() == 1 && text.chars().all(is_ipv6_char) {
            token.push_str(text);
            cols.push(column);
        } else if !token.is_empty() {
            flush(&mut token, &mut cols, spans);
        }
    }
    if !token.is_empty() {
        flush(&mut token, &mut cols, spans);
    }
}

fn push(
    spans: &mut Vec<Span>,
    start: u16,
    end: u16,
    token: &str,
    all: bool,
    keywords: &std::collections::HashSet<String>,
) {
    if spans.iter().any(|existing| start < existing.end && end > existing.start) {
        return;
    }
    let word = token.trim_matches('.');
    if !all && !matches!(word, "exited" | "dead") {
        return;
    }
    let color = match word {
        "error" | "fatal" | "failed" | "failure" | "panic" | "critical" | "exception" | "dead"
        | "ошибка" | "сбой" | "критично" => Color32::from_rgb(255, 126, 144),
        "warn" | "exited" | "warning" | "deprecated" | "предупреждение" => {
            Color32::from_rgb(255, 208, 126)
        }
        "ok" | "success" | "passed" | "ready" | "успешно" | "готово" => {
            Color32::from_rgb(139, 232, 182)
        }
        _ if keywords.contains(word) => Color32::from_rgb(206, 169, 255),
        _ if word.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok() => {
            Color32::from_rgb(137, 208, 255)
        }
        _ => return,
    };
    spans.push(Span { start, end, color });
}


