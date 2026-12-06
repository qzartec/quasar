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
    spans
}

fn push(
    spans: &mut Vec<Span>,
    start: u16,
    end: u16,
    token: &str,
    all: bool,
    keywords: &std::collections::HashSet<String>,
) {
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


