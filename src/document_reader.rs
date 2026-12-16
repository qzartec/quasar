use crate::terminal_links::{self, LinkAction};
use eframe::egui;
use similar::{ChangeTag, TextDiff};
use std::collections::{BTreeSet, HashMap};

pub const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_JSON_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GfmAlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownInline {
    Text(String),
    Code(String),
    Link {
        label: String,
        url: String,
    },
    ImageChip {
        alt: String,
        url: String,
        #[allow(dead_code)]
        is_remote: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkdownBlock {
    Heading {
        level: u8,
        inlines: Vec<MarkdownInline>,
    },
    Paragraph(Vec<MarkdownInline>),
    BulletList(Vec<Vec<MarkdownInline>>),
    Alert {
        kind: GfmAlertKind,
        lines: Vec<Vec<MarkdownInline>>,
    },
    Blockquote(Vec<Vec<MarkdownInline>>),
    Table {
        headers: Vec<Vec<MarkdownInline>>,
        rows: Vec<Vec<Vec<MarkdownInline>>>,
    },
    CodeFence {
        lang: String,
        code: String,
    },
    HorizontalRule,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum MarkdownAction {
    LinkClicked {
        url: String,
        label: String,
        decision: LinkAction,
    },
    CopyCode(String),
    InsertCode(String),
}

pub fn is_remote_image_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("//")
        || lower.starts_with("ftp://")
        || lower.starts_with("data:")
}

pub fn evaluate_markdown_link(
    url: &str,
    visible_text: Option<&str>,
    is_local_session: bool,
    airgapped: bool,
) -> LinkAction {
    terminal_links::decide(url, visible_text, is_local_session, airgapped)
}

pub fn format_image_chip(alt: &str) -> String {
    let trimmed = alt.trim();
    if trimmed.is_empty() {
        crate::i18n::text("msg.307664fbe23e7bbb").to_owned()
    } else {
        crate::tr_format!("msg.74725da095c5b201", alt = trimmed)
    }
}

pub fn parse_markdown_inlines(input: &str) -> Vec<MarkdownInline> {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut text_start = 0;

    let flush_text = |out: &mut Vec<MarkdownInline>, s: &str| {
        if !s.is_empty() {
            out.push(MarkdownInline::Text(s.to_owned()));
        }
    };

    while i < bytes.len() {
        if bytes[i] == b'`' {
            if let Some(end_rel) = input[i + 1..].find('`') {
                flush_text(&mut out, &input[text_start..i]);
                let code = &input[i + 1..i + 1 + end_rel];
                out.push(MarkdownInline::Code(code.to_owned()));
                i = i + 1 + end_rel + 1;
                text_start = i;
                continue;
            }
        }
        if bytes[i] == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            if let Some((alt, url, next_i)) = parse_bracket_paren(input, i + 1) {
                flush_text(&mut out, &input[text_start..i]);
                let is_remote = is_remote_image_url(url);
                out.push(MarkdownInline::ImageChip {
                    alt: alt.to_owned(),
                    url: url.to_owned(),
                    is_remote,
                });
                i = next_i;
                text_start = i;
                continue;
            }
        }
        if bytes[i] == b'[' {
            if let Some((label, url, next_i)) = parse_bracket_paren(input, i) {
                flush_text(&mut out, &input[text_start..i]);
                out.push(MarkdownInline::Link {
                    label: label.to_owned(),
                    url: url.to_owned(),
                });
                i = next_i;
                text_start = i;
                continue;
            }
        }
        i += 1;
    }

    if text_start < bytes.len() {
        flush_text(&mut out, &input[text_start..]);
    }
    out
}

fn parse_bracket_paren(input: &str, open_bracket: usize) -> Option<(&str, &str, usize)> {
    let rest = &input[open_bracket + 1..];
    let close_bracket_rel = rest.find(']')?;
    let label = &rest[..close_bracket_rel];
    let after_bracket = open_bracket + 1 + close_bracket_rel + 1;
    if !input.as_bytes().get(after_bracket).is_some_and(|&b| b == b'(') {
        return None;
    }
    let paren_rest = &input[after_bracket + 1..];
    let close_paren_rel = paren_rest.find(')')?;
    let url = paren_rest[..close_paren_rel].trim();
    Some((label, url, after_bracket + 1 + close_paren_rel + 1))
}

fn fence_open(line: &str) -> Option<(u8, usize, String)> {
    let trimmed = line.trim_start();
    let first = *trimmed.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == first).count();
    if count < 3 {
        return None;
    }
    let lang = trimmed[count..].trim().to_owned();
    Some((first, count, lang))
}

fn is_fence_close(line: &str, marker: u8, min_len: usize) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < min_len {
        return false;
    }
    trimmed.bytes().all(|b| b == marker)
}

fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return false;
    }
    let cells = split_table_cells(trimmed);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let c = cell.trim();
            !c.is_empty()
                && c.bytes().all(|b| matches!(b, b'-' | b':'))
                && c.contains('-')
        })
}

fn split_table_cells(line: &str) -> Vec<&str> {
    let mut trimmed = line.trim();
    if let Some(stripped) = trimmed.strip_prefix('|') {
        trimmed = stripped;
    }
    if let Some(stripped) = trimmed.strip_suffix('|') {
        trimmed = stripped;
    }
    trimmed.split('|').map(str::trim).collect()
}

fn parse_alert_marker(line: &str) -> Option<GfmAlertKind> {
    match line.trim() {
        "[!NOTE]" => Some(GfmAlertKind::Note),
        "[!TIP]" => Some(GfmAlertKind::Tip),
        "[!IMPORTANT]" => Some(GfmAlertKind::Important),
        "[!WARNING]" => Some(GfmAlertKind::Warning),
        "[!CAUTION]" => Some(GfmAlertKind::Caution),
        _ => None,
    }
}

pub fn parse_markdown(input: &str) -> Vec<MarkdownBlock> {
    let lines: Vec<&str> = input.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        if let Some((marker, count, lang)) = fence_open(line) {
            i += 1;
            let mut body = Vec::new();
            while i < lines.len() && !is_fence_close(lines[i], marker, count) {
                body.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            blocks.push(MarkdownBlock::CodeFence {
                lang,
                code: body.join("\n"),
            });
            continue;
        }

        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            blocks.push(MarkdownBlock::HorizontalRule);
            i += 1;
            continue;
        }

        if trimmed.starts_with('#') {
            let level = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&level)
                && trimmed.as_bytes().get(level).is_some_and(|&b| b == b' ')
            {
                blocks.push(MarkdownBlock::Heading {
                    level: level as u8,
                    inlines: parse_markdown_inlines(trimmed[level + 1..].trim()),
                });
                i += 1;
                continue;
            }
        }

        if trimmed.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let headers = split_table_cells(trimmed)
                .into_iter()
                .map(parse_markdown_inlines)
                .collect();
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() {
                let row_line = lines[i].trim();
                if row_line.is_empty() || !row_line.contains('|') {
                    break;
                }
                rows.push(
                    split_table_cells(row_line)
                        .into_iter()
                        .map(parse_markdown_inlines)
                        .collect(),
                );
                i += 1;
            }
            blocks.push(MarkdownBlock::Table { headers, rows });
            continue;
        }

        if let Some(first_quote) = trimmed.strip_prefix('>') {
            let mut quoted_lines = vec![first_quote.trim_start()];
            i += 1;
            while i < lines.len() {
                if let Some(next_q) = lines[i].trim().strip_prefix('>') {
                    quoted_lines.push(next_q.trim_start());
                    i += 1;
                } else {
                    break;
                }
            }
            if let Some(kind) = parse_alert_marker(quoted_lines[0]) {
                let content = quoted_lines
                    .into_iter()
                    .skip(1)
                    .map(parse_markdown_inlines)
                    .collect();
                blocks.push(MarkdownBlock::Alert {
                    kind,
                    lines: content,
                });
            } else {
                let content = quoted_lines
                    .into_iter()
                    .map(parse_markdown_inlines)
                    .collect();
                blocks.push(MarkdownBlock::Blockquote(content));
            }
            continue;
        }

        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            let mut items = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                    items.push(parse_markdown_inlines(rest));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock::BulletList(items));
            continue;
        }

        let mut para = vec![trimmed];
        i += 1;
        while i < lines.len() {
            let next = lines[i].trim();
            if next.is_empty()
                || next.starts_with('#')
                || next.starts_with('>')
                || next.starts_with("- ")
                || next.starts_with("* ")
                || fence_open(lines[i]).is_some()
                || (next.contains('|')
                    && i + 1 < lines.len()
                    && is_table_separator(lines[i + 1]))
            {
                break;
            }
            para.push(next);
            i += 1;
        }
        blocks.push(MarkdownBlock::Paragraph(parse_markdown_inlines(
            &para.join(" "),
        )));
    }

    blocks
}

#[derive(Default)]
pub struct MarkdownView {
    source_hash: u64,
    blocks: Vec<MarkdownBlock>,
    highlight_cache: HashMap<(usize, u32), egui::text::LayoutJob>,
}

impl MarkdownView {
    pub fn set_source(&mut self, markdown: &str) {
        let hash = fnv1a_64(markdown.as_bytes());
        if self.source_hash != hash || (self.blocks.is_empty() && !markdown.trim().is_empty()) {
            self.source_hash = hash;
            self.blocks = parse_markdown(markdown);
            self.highlight_cache.clear();
        }
    }

    #[allow(dead_code)]
    pub fn blocks(&self) -> &[MarkdownBlock] {
        &self.blocks
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        is_local_session: bool,
        airgapped: bool,
    ) -> Option<MarkdownAction> {
        let mut action = None;
        let colors = crate::theme::active_colors(ui.ctx());
        let width_bucket = (ui.available_width().max(120.0) / 32.0).round() as u32;

        egui::ScrollArea::vertical()
            .id_salt("document-reader-markdown")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (block_idx, block) in self.blocks.iter().enumerate() {
                    match block {
                        MarkdownBlock::Heading { level, inlines } => {
                            let size = match level {
                                1 => 22.0,
                                2 => 19.0,
                                3 => 16.5,
                                _ => 14.5,
                            };
                            render_inlines(
                                ui,
                                inlines,
                                size,
                                true,
                                is_local_session,
                                airgapped,
                                &mut action,
                            );
                            ui.add_space(4.0);
                        }
                        MarkdownBlock::Paragraph(inlines) => {
                            render_inlines(
                                ui,
                                inlines,
                                13.5,
                                false,
                                is_local_session,
                                airgapped,
                                &mut action,
                            );
                            ui.add_space(4.0);
                        }
                        MarkdownBlock::BulletList(items) => {
                            for item in items {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label("•");
                                    render_inlines(
                                        ui,
                                        item,
                                        13.5,
                                        false,
                                        is_local_session,
                                        airgapped,
                                        &mut action,
                                    );
                                });
                            }
                            ui.add_space(4.0);
                        }
                        MarkdownBlock::Alert { kind, lines } => {
                            let (tag, border_color) = match kind {
                                GfmAlertKind::Note => ("NOTE", egui::Color32::from_rgb(80, 150, 240)),
                                GfmAlertKind::Tip => ("TIP", egui::Color32::from_rgb(70, 190, 110)),
                                GfmAlertKind::Important => {
                                    ("IMPORTANT", egui::Color32::from_rgb(165, 110, 235))
                                }
                                GfmAlertKind::Warning => {
                                    ("WARNING", egui::Color32::from_rgb(230, 180, 70))
                                }
                                GfmAlertKind::Caution => {
                                    ("CAUTION", egui::Color32::from_rgb(230, 90, 90))
                                }
                            };
                            egui::Frame::group(ui.style())
                                .stroke(egui::Stroke::new(1.5_f32, border_color))
                                .show(ui, |ui| {
                                    ui.colored_label(border_color, egui::RichText::new(tag).strong());
                                    for line in lines {
                                        render_inlines(
                                            ui,
                                            line,
                                            13.0,
                                            false,
                                            is_local_session,
                                            airgapped,
                                            &mut action,
                                        );
                                    }
                                });
                            ui.add_space(4.0);
                        }
                        MarkdownBlock::Blockquote(lines) => {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                for line in lines {
                                    render_inlines(
                                        ui,
                                        line,
                                        13.0,
                                        false,
                                        is_local_session,
                                        airgapped,
                                        &mut action,
                                    );
                                }
                            });
                            ui.add_space(4.0);
                        }
                        MarkdownBlock::Table { headers, rows } => {
                            egui::Grid::new(("md-table", block_idx))
                                .striped(true)
                                .show(ui, |ui| {
                                    for header in headers {
                                        render_inlines(
                                            ui,
                                            header,
                                            13.0,
                                            true,
                                            is_local_session,
                                            airgapped,
                                            &mut action,
                                        );
                                    }
                                    ui.end_row();
                                    for row in rows {
                                        for cell in row {
                                            render_inlines(
                                                ui,
                                                cell,
                                                13.0,
                                                false,
                                                is_local_session,
                                                airgapped,
                                                &mut action,
                                            );
                                        }
                                        ui.end_row();
                                    }
                                });
                            ui.add_space(6.0);
                        }
                        MarkdownBlock::CodeFence { lang, code } => {
                            let ext = if lang.is_empty() { "txt" } else { lang.as_str() };
                            let cache_key = (block_idx, width_bucket);
                            let job = self.highlight_cache.entry(cache_key).or_insert_with(|| {
                                crate::editor_syntax::layout_colors(
                                    &colors,
                                    code,
                                    ext,
                                    (width_bucket as f32 * 32.0).max(160.0),
                                )
                            });
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    if !lang.is_empty() {
                                        ui.small(lang);
                                    }
                                    if ui
                                        .small_button(crate::i18n::text(
                                            "msg.fbec5a421d3ee307",
                                        ))
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(code.clone());
                                        action = Some(MarkdownAction::CopyCode(code.clone()));
                                    }
                                    if ui
                                        .small_button(crate::i18n::text(
                                            "msg.7940483c4bc4517c",
                                        ))
                                        .clicked()
                                    {
                                        let safe = crate::paste_guard::strip_newlines_and_hidden(
                                            code.trim_end_matches(['\r', '\n']),
                                        );
                                        action = Some(MarkdownAction::InsertCode(safe));
                                    }
                                });
                                ui.label(job.clone());
                            });
                            ui.add_space(6.0);
                        }
                        MarkdownBlock::HorizontalRule => {
                            ui.separator();
                        }
                    }
                }
            });

        action
    }
}

fn render_inlines(
    ui: &mut egui::Ui,
    inlines: &[MarkdownInline],
    size: f32,
    strong: bool,
    is_local_session: bool,
    airgapped: bool,
    action: &mut Option<MarkdownAction>,
) {
    ui.horizontal_wrapped(|ui| {
        for item in inlines {
            match item {
                MarkdownInline::Text(text) => {
                    let mut rt = egui::RichText::new(text).size(size);
                    if strong {
                        rt = rt.strong();
                    }
                    ui.label(rt);
                }
                MarkdownInline::Code(code) => {
                    ui.label(egui::RichText::new(code).monospace().size(size - 0.5));
                }
                MarkdownInline::Link { label, url } => {
                    let link_label = if label.is_empty() { url } else { label };
                    let resp = ui.add(
                        egui::Label::new(
                            egui::RichText::new(link_label)
                                .size(size)
                                .underline()
                                .color(egui::Color32::from_rgb(105, 185, 255)),
                        )
                        .sense(egui::Sense::click()),
                    );
                    if resp.clicked() {
                        let decision = evaluate_markdown_link(
                            url,
                            Some(link_label),
                            is_local_session,
                            airgapped,
                        );
                        *action = Some(MarkdownAction::LinkClicked {
                            url: url.clone(),
                            label: link_label.to_owned(),
                            decision,
                        });
                    }
                }
                MarkdownInline::ImageChip { alt, url, .. } => {
                    let chip_text = format_image_chip(alt);
                    ui.small(chip_text).on_hover_text(url);
                }
            }
        }
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonLoadError {
    TooLarge {
        #[allow(dead_code)]
        bytes: usize,
        #[allow(dead_code)]
        max: usize,
    },
    TooDeep {
        #[allow(dead_code)]
        depth: usize,
        #[allow(dead_code)]
        max: usize,
    },
    InvalidSyntax(String),
}

impl std::fmt::Display for JsonLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { .. } => {
                write!(f, "{}", crate::i18n::text("msg.a4eda857f5f73481"))
            }
            Self::TooDeep { .. } => {
                write!(f, "{}", crate::i18n::text("msg.d3beab4d66b2a51c"))
            }
            Self::InvalidSyntax(msg) => {
                write!(
                    f,
                    "{}",
                    crate::tr_format!("msg.180bc3cc8a2d5077", error = msg)
                )
            }
        }
    }
}

impl std::error::Error for JsonLoadError {}

pub fn check_json_limits(raw: &str) -> Result<usize, JsonLoadError> {
    if raw.len() > MAX_JSON_BYTES {
        return Err(JsonLoadError::TooLarge {
            bytes: raw.len(),
            max: MAX_JSON_BYTES,
        });
    }
    let mut depth = 0usize;
    let mut max_depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for b in raw.bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > max_depth {
                    max_depth = depth;
                }
                if depth > MAX_JSON_DEPTH {
                    return Err(JsonLoadError::TooDeep {
                        depth,
                        max: MAX_JSON_DEPTH,
                    });
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    Ok(max_depth)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonNode {
    pub id: usize,
    pub depth: usize,
    pub path: String,
    pub key: String,
    pub preview: String,
    pub is_container: bool,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

#[derive(Default)]
pub struct JsonTreeView {
    pub nodes: Vec<JsonNode>,
    pub expanded: BTreeSet<usize>,
    pub filter: String,
    pub selected: Option<usize>,
    #[allow(dead_code)]
    pub is_ndjson: bool,
    pub error: Option<JsonLoadError>,
    expanded_rev: u64,
    cached_filter: String,
    cached_expanded_rev: u64,
    cached_expanded_len: usize,
    cached_nodes_len: usize,
    cached_rows_valid: bool,
    cached_rows: Vec<usize>,
    
}

impl JsonTreeView {
    pub fn load(&mut self, raw: &str) -> Result<(), JsonLoadError> {
        self.nodes.clear();
        self.expanded.clear();
        self.selected = None;
        self.is_ndjson = false;
        self.error = None;
        self.expanded_rev = self.expanded_rev.wrapping_add(1);
        self.cached_rows_valid = false;
        self.cached_rows.clear();

        if let Err(err) = check_json_limits(raw) {
            self.error = Some(err.clone());
            return Err(err);
        }

        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(());
        }

        match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(value) => {
                build_json_nodes(&value, "$", "$", 0, None, &mut self.nodes);
                if !self.nodes.is_empty() {
                    self.expanded.insert(0);
                    self.expanded_rev = self.expanded_rev.wrapping_add(1);
                }
                Ok(())
            }
            Err(first_err) => {
                let mut line_values = Vec::new();
                for line in trimmed.lines() {
                    let l = line.trim();
                    if l.is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<serde_json::Value>(l) {
                        Ok(val) => line_values.push(val),
                        Err(_) => {
                            let err = JsonLoadError::InvalidSyntax(first_err.to_string());
                            self.error = Some(err.clone());
                            return Err(err);
                        }
                    }
                }
                if line_values.is_empty() {
                    let err = JsonLoadError::InvalidSyntax(first_err.to_string());
                    self.error = Some(err.clone());
                    return Err(err);
                }
                self.is_ndjson = true;
                for (idx, val) in line_values.iter().enumerate() {
                    let path = format!("$[{idx}]");
                    let key = format!("[{idx}]");
                    build_json_nodes(val, &path, &key, 0, None, &mut self.nodes);
                }
                Ok(())
            }
        }
    }

    pub fn toggle_expanded(&mut self, node_id: usize) {
        if !self.expanded.remove(&node_id) {
            self.expanded.insert(node_id);
        }
        self.expanded_rev = self.expanded_rev.wrapping_add(1);
    }

    #[allow(dead_code)]
    pub fn set_expanded(&mut self, node_id: usize, expanded: bool) {
        let changed = if expanded {
            self.expanded.insert(node_id)
        } else {
            self.expanded.remove(&node_id)
        };
        if changed {
            self.expanded_rev = self.expanded_rev.wrapping_add(1);
        }
    }

    fn compute_visible_rows(&self) -> Vec<usize> {
        let needle = self.filter.trim().to_ascii_lowercase();
        if !needle.is_empty() {
            return self
                .nodes
                .iter()
                .filter(|node| {
                    node.key.to_ascii_lowercase().contains(&needle)
                        || node.path.to_ascii_lowercase().contains(&needle)
                        || node.preview.to_ascii_lowercase().contains(&needle)
                })
                .map(|node| node.id)
                .collect();
        }

        let mut visible = Vec::new();
        let mut stack: Vec<usize> = self
            .nodes
            .iter()
            .filter(|n| n.parent.is_none())
            .map(|n| n.id)
            .rev()
            .collect();

        while let Some(id) = stack.pop() {
            visible.push(id);
            if self.expanded.contains(&id) {
                for &child in self.nodes[id].children.iter().rev() {
                    stack.push(child);
                }
            }
        }
        visible
    }

    fn refresh_visible_rows_cache(&mut self) {
        let cache_hit = self.cached_rows_valid
            && self.cached_expanded_rev == self.expanded_rev
            && self.cached_expanded_len == self.expanded.len()
            && self.cached_nodes_len == self.nodes.len()
            && self.cached_filter == self.filter;
        if cache_hit {
            return;
        }
        self.cached_rows = self.compute_visible_rows();
        self.cached_filter.clear();
        self.cached_filter.push_str(&self.filter);
        self.cached_expanded_rev = self.expanded_rev;
        self.cached_expanded_len = self.expanded.len();
        self.cached_nodes_len = self.nodes.len();
        self.cached_rows_valid = true;
        
    }

    #[allow(dead_code)]
    pub fn visible_rows(&self) -> Vec<usize> {
        self.compute_visible_rows()
    }

    #[allow(dead_code)]
    pub fn visible_rows_cached(&mut self) -> &[usize] {
        self.refresh_visible_rows_cache();
        &self.cached_rows
    }

    pub fn selected_jsonpath(&self) -> Option<&str> {
        self.selected
            .and_then(|id| self.nodes.get(id))
            .map(|node| node.path.as_str())
    }

    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let mut copied_path = None;

        ui.horizontal(|ui| {
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.eb394ebf2e51b529"));
            let selected_path = self.selected_jsonpath().map(str::to_owned);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(path) = selected_path {
                    if ui
                        .button(crate::i18n::text("msg.4974dd9e43d66c32"))
                        .clicked()
                    {
                        ui.ctx().copy_text(path.clone());
                        copied_path = Some(path);
                    }
                }
                let input_width = ui.available_width().max(80.0);
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut self.filter)
                        .desired_width(input_width)
                        .hint_text(crate::i18n::text("msg.1d0a03017753efce")),
                );
            });
        });

        if let Some(err) = &self.error {
            ui.colored_label(egui::Color32::LIGHT_RED, err.to_string());
            return copied_path;
        }

        self.refresh_visible_rows_cache();
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 6.0;
        let mut toggled_node: Option<usize> = None;
        let mut clicked_select: Option<usize> = None;
        let selected_id = self.selected;

        {
            let rows = &self.cached_rows;
            let nodes = &self.nodes;
            let expanded = &self.expanded;
            egui::ScrollArea::vertical()
                .id_salt("document-reader-json-tree")
                .auto_shrink([false, false])
                .show_rows(ui, row_height, rows.len(), |ui, range| {
                    for row_idx in range {
                        let node_id = rows[row_idx];
                        let node = &nodes[node_id];
                        let indent = (node.depth as f32) * 14.0;
                        let is_expanded = expanded.contains(&node_id);
                        let is_selected = selected_id == Some(node_id);
                        ui.horizontal(|ui| {
                            ui.add_space(indent);
                            if node.is_container {
                                let toggle = if is_expanded { "v" } else { ">" };
                                if ui.small_button(toggle).clicked() {
                                    toggled_node = Some(node_id);
                                }
                            } else {
                                ui.add_space(16.0);
                            }
                            let text = format!("{}: {}", node.key, node.preview);
                            if ui
                                .selectable_label(
                                    is_selected,
                                    egui::RichText::new(text).monospace(),
                                )
                                .clicked()
                            {
                                clicked_select = Some(node_id);
                            }
                        });
                    }
                });
        }

        if let Some(node_id) = toggled_node {
            self.toggle_expanded(node_id);
        }
        if let Some(node_id) = clicked_select {
            self.selected = Some(node_id);
        }

        copied_path
    }
}

fn format_json_child_path(parent: &str, key: &str) -> String {
    let simple = !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if simple {
        format!("{parent}.{key}")
    } else {
        let escaped = key.replace('\\', "\\\\").replace('\'', "\\'");
        format!("{parent}['{escaped}']")
    }
}

fn build_json_nodes(
    root: &serde_json::Value,
    root_path: &str,
    root_key: &str,
    base_depth: usize,
    base_parent: Option<usize>,
    out: &mut Vec<JsonNode>,
) {
    struct Frame<'a> {
        val: &'a serde_json::Value,
        path: String,
        key: String,
        depth: usize,
        parent: Option<usize>,
    }

    let mut stack = vec![Frame {
        val: root,
        path: root_path.to_owned(),
        key: root_key.to_owned(),
        depth: base_depth,
        parent: base_parent,
    }];

    while let Some(frame) = stack.pop() {
        let id = out.len();
        let (preview, is_container) = match frame.val {
            serde_json::Value::Object(map) => (
                format!(
                    "{{{}}}",
                    crate::tr_format!("msg.6c6c94a58efb1500", count = map.len())
                ),
                true,
            ),
            serde_json::Value::Array(arr) => (
                crate::tr_format!("msg.602c3d344cb14355", count = arr.len()),
                true,
            ),
            serde_json::Value::String(s) => (format!("\"{s}\""), false),
            serde_json::Value::Number(n) => (n.to_string(), false),
            serde_json::Value::Bool(b) => (b.to_string(), false),
            serde_json::Value::Null => ("null".to_owned(), false),
        };
        out.push(JsonNode {
            id,
            depth: frame.depth,
            path: frame.path.clone(),
            key: frame.key,
            preview,
            is_container,
            parent: frame.parent,
            children: Vec::new(),
        });
        if let Some(parent_id) = frame.parent {
            out[parent_id].children.push(id);
        }
        if frame.depth >= MAX_JSON_DEPTH {
            continue;
        }
        match frame.val {
            serde_json::Value::Object(map) => {
                let entries: Vec<(&String, &serde_json::Value)> = map.iter().collect();
                for (k, v) in entries.into_iter().rev() {
                    stack.push(Frame {
                        val: v,
                        path: format_json_child_path(&frame.path, k),
                        key: k.clone(),
                        depth: frame.depth + 1,
                        parent: Some(id),
                    });
                }
            }
            serde_json::Value::Array(arr) => {
                for (idx, v) in arr.iter().enumerate().rev() {
                    stack.push(Frame {
                        val: v,
                        path: format!("{}[{idx}]", frame.path),
                        key: format!("[{idx}]"),
                        depth: frame.depth + 1,
                        parent: Some(id),
                    });
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: ChangeTag,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Default)]
pub struct UnifiedDiffView {
    pub lines: Vec<DiffLine>,
    #[allow(dead_code)]
    pub redact_secrets: bool,
    cache_hash: Option<u64>,
}

fn diff_inputs_hash(before: &str, after: &str, redact_secrets: bool) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in before.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash ^= 0xff;
    hash = hash.wrapping_mul(0x0100_0000_01b3);
    for &b in after.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash ^= u64::from(redact_secrets);
    hash.wrapping_mul(0x0100_0000_01b3)
}

impl UnifiedDiffView {
    pub fn compute(before: &str, after: &str, redact_secrets: bool) -> Self {
        let before_clean;
        let after_clean;
        let (lhs, rhs) = if redact_secrets {
            before_clean = crate::ai_security::redact_text(before);
            after_clean = crate::ai_security::redact_text(after);
            (before_clean.as_str(), after_clean.as_str())
        } else {
            (before, after)
        };

        let diff = TextDiff::from_lines(lhs, rhs);
        let mut lines = Vec::new();
        for change in diff.iter_all_changes() {
            lines.push(DiffLine {
                tag: change.tag(),
                old_line: change.old_index().map(|i| i + 1),
                new_line: change.new_index().map(|i| i + 1),
                text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
            });
        }
        Self {
            lines,
            redact_secrets,
            cache_hash: Some(diff_inputs_hash(before, after, redact_secrets)),
        }
    }

    #[allow(dead_code)]
    pub fn update_if_changed(&mut self, before: &str, after: &str, redact_secrets: bool) -> bool {
        let hash = diff_inputs_hash(before, after, redact_secrets);
        if self.cache_hash == Some(hash) {
            return false;
        }
        *self = Self::compute(before, after, redact_secrets);
        true
    }

    #[allow(dead_code)]
    pub fn to_unified_string(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            let prefix = match line.tag {
                ChangeTag::Equal => ' ',
                ChangeTag::Delete => '-',
                ChangeTag::Insert => '+',
            };
            out.push(prefix);
            out.push_str(&line.text);
            out.push('\n');
        }
        out
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 4.0;
        egui::ScrollArea::vertical()
            .id_salt("document-reader-unified-diff")
            .auto_shrink([false, false])
            .show_rows(ui, row_height, self.lines.len(), |ui, range| {
                for idx in range {
                    let line = &self.lines[idx];
                    let (prefix, color) = match line.tag {
                        ChangeTag::Insert => ('+', egui::Color32::LIGHT_GREEN),
                        ChangeTag::Delete => ('-', egui::Color32::LIGHT_RED),
                        ChangeTag::Equal => (' ', ui.visuals().text_color()),
                    };
                    let old_no = line
                        .old_line
                        .map(|n| format!("{n:>5}"))
                        .unwrap_or_else(|| "     ".into());
                    let new_no = line
                        .new_line
                        .map(|n| format!("{n:>5}"))
                        .unwrap_or_else(|| "     ".into());
                    ui.colored_label(
                        color,
                        egui::RichText::new(format!("{old_no} {new_no} {prefix}{}", line.text))
                            .monospace(),
                    );
                }
            });
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct Osc133Block {
    pub command: String,
    pub output: String,
    pub exit_code: Option<i32>,
    pub started_at: Option<String>,
    pub cwd: Option<String>,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct IncidentReportBuilder {
    pub title: String,
    pub host: String,
    pub environment: String,
    pub summary: String,
    pub blocks: Vec<Osc133Block>,
    pub diff_before: Option<String>,
    pub diff_after: Option<String>,
}

#[allow(dead_code)]
pub fn adaptive_fence(body: &str) -> String {
    let mut max_run = 0usize;
    for line in body.lines() {
        let mut run = 0usize;
        for b in line.bytes() {
            if b == b'`' {
                run += 1;
                if run > max_run {
                    max_run = run;
                }
            } else {
                run = 0;
            }
        }
    }
    let len = if max_run >= 3 { max_run + 1 } else { 3 };
    "`".repeat(len)
}

#[allow(dead_code)]
impl IncidentReportBuilder {
    pub fn build_markdown(&self) -> String {
        let mut md = String::new();
        let title = if self.title.trim().is_empty() {
            "Incident Report"
        } else {
            self.title.trim()
        };
        md.push_str("# ");
        md.push_str(&crate::ai_security::redact_text(title));
        md.push_str("\n\n");

        if !self.host.trim().is_empty() || !self.environment.trim().is_empty() {
            md.push_str("- Host: `");
            md.push_str(self.host.trim());
            md.push_str("`\n- Environment: `");
            md.push_str(self.environment.trim());
            md.push_str("`\n\n");
        }

        if !self.summary.trim().is_empty() {
            md.push_str("## Summary\n\n");
            md.push_str(&crate::ai_security::redact_text(self.summary.trim()));
            md.push_str("\n\n");
        }

        if !self.blocks.is_empty() {
            md.push_str("## Terminal Transcript (OSC 133)\n\n");
            for (idx, block) in self.blocks.iter().enumerate() {
                md.push_str(&format!("### Step {}\n\n", idx + 1));
                if let Some(cwd) = &block.cwd {
                    md.push_str(&format!("- CWD: `{cwd}`\n"));
                }
                if let Some(code) = block.exit_code {
                    md.push_str(&format!("- Exit code: `{code}`\n"));
                }
                if let Some(ts) = &block.started_at {
                    md.push_str(&format!("- Started: `{ts}`\n"));
                }
                md.push('\n');

                let cmd_redacted = crate::ai_security::redact_text(&block.command);
                let cmd_fence = adaptive_fence(&cmd_redacted);
                md.push_str(&cmd_fence);
                md.push_str("sh\n");
                md.push_str(&cmd_redacted);
                if !cmd_redacted.ends_with('\n') {
                    md.push('\n');
                }
                md.push_str(&cmd_fence);
                md.push_str("\n\n");

                let out_redacted = crate::ai_security::redact_text(&block.output);
                let out_fence = adaptive_fence(&out_redacted);
                md.push_str(&out_fence);
                md.push_str("text\n");
                md.push_str(&out_redacted);
                if !out_redacted.ends_with('\n') {
                    md.push('\n');
                }
                md.push_str(&out_fence);
                md.push_str("\n\n");
            }
        }

        if let (Some(before), Some(after)) = (&self.diff_before, &self.diff_after) {
            let diff_view = UnifiedDiffView::compute(before, after, true);
            let diff_body = diff_view.to_unified_string();
            let diff_fence = adaptive_fence(&diff_body);
            md.push_str("## Configuration Diff\n\n");
            md.push_str(&diff_fence);
            md.push_str("diff\n");
            md.push_str(&diff_body);
            md.push_str(&diff_fence);
            md.push('\n');
        }

        md
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}


