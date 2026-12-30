use eframe::egui::{
    self,
    text::{CCursor, CCursorRange},
};
use std::ops::Range;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver},
    Arc,
};
type Highlight = (
    String,
    String,
    crate::theme::ColorTheme,
    egui::text::LayoutJob,
);
const MATCH_LIMIT: usize = 100_000;
const DEFAULT_FONT_SIZE: f32 = 14.0;
const MIN_FONT_SIZE: f32 = 8.0;
const MAX_FONT_SIZE: f32 = 40.0;

fn retarget_layout(
    job: &egui::text::LayoutJob,
    text: &str,
    foreground: egui::Color32,
    font_size: f32,
) -> egui::text::LayoutJob {
    if job.text == text {
        return job.clone();
    }
    let old = &job.text;
    let mut prefix = old
        .bytes()
        .zip(text.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !text.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let (mut old_end, mut new_end) = (old.len(), text.len());
    while old_end > prefix
        && new_end > prefix
        && old.as_bytes()[old_end - 1] == text.as_bytes()[new_end - 1]
    {
        old_end -= 1;
        new_end -= 1;
    }
    while !old.is_char_boundary(old_end) || !text.is_char_boundary(new_end) {
        old_end += 1;
        new_end += 1;
    }
    let mut result = job.clone();
    result.text = text.to_owned();
    result.sections.clear();
    for section in &job.sections {
        let end = section.byte_range.end.0.min(prefix);
        if section.byte_range.start.0 < end {
            let mut section = section.clone();
            section.byte_range.end = egui::text::ByteIndex(end);
            result.sections.push(section);
        }
    }
    if prefix < new_end {
        let probe = egui::text::ByteIndex(prefix.saturating_sub(1));
        let format = job
            .sections
            .iter()
            .find(|section| section.byte_range.contains(&probe))
            .or(job.sections.first())
            .map(|section| section.format.clone())
            .unwrap_or_else(|| egui::TextFormat {
                font_id: egui::FontId::monospace(font_size),
                color: foreground,
                ..Default::default()
            });
        result.sections.push(egui::text::LayoutSection {
            leading_space: 0.,
            wrap_indent: 0.,
            byte_range: egui::text::ByteIndex(prefix)..egui::text::ByteIndex(new_end),
            format,
        });
    }
    for section in &job.sections {
        let start = section.byte_range.start.0.max(old_end);
        if start < section.byte_range.end.0 {
            let mut section = section.clone();
            section.byte_range = egui::text::ByteIndex(start - old_end + new_end)
                ..egui::text::ByteIndex(section.byte_range.end.0 - old_end + new_end);
            result.sections.push(section);
        }
    }
    result
}

#[derive(Debug, Default)]
enum ToolStatus {
    #[default]
    Empty,
    Phrase(&'static str),
    Matches(usize),
    Replacements(usize),
    Format(crate::editor_format::FormatError),
    External(String),
}

impl ToolStatus {
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Matches(count) => crate::tr_format!("msg.f7fac1269082a21e", count),
            Self::Replacements(count) => crate::tr_format!("msg.9b5ca29482684e47", count = count),
            Self::Format(error) => error.display(),
            Self::External(value) => value.clone(),
        }
    }

    fn is_error(&self) -> bool {
        match self {
            Self::Format(_) | Self::External(_) => true,
            Self::Phrase(key) => !matches!(
                *key,
                "msg.c840af59d1e5084b" | "msg.0b997a1bf646be80"
            ),
            Self::Empty | Self::Matches(_) | Self::Replacements(_) => false,
        }
    }

    fn show_banner(&self) -> bool {
        matches!(self, Self::Format(_) | Self::External(_) | Self::Phrase(_))
    }
}

struct SearchCache {
    text_revision: u64,
    find: String,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    matches: Vec<Range<usize>>,
    regex_error: Option<String>,
}

#[derive(Default)]
pub struct TextTools {
    search_open: bool,
    focus_find: bool,
    search_offset: egui::Vec2,
    search_bubble_size: egui::Vec2,
    replace_done: usize,
    replace_total: usize,
    find: String,
    replacement: String,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    wrap: bool,
    line_numbers: bool,
    font_size: f32,
    language: Option<String>,
    goto: String,
    selection: Range<usize>,
    pending_selection: Option<Range<usize>>,
    undo: Vec<(String, Range<usize>)>,
    redo: Vec<(String, Range<usize>)>,
    last: Option<String>,
    text_revision: u64,
    search_cache: Option<SearchCache>,
    
    status: ToolStatus,
    layout_cache: Option<Highlight>,
    parsing: Option<(
        String,
        String,
        crate::theme::ColorTheme,
        CancelOnDrop,
        Receiver<Highlight>,
    )>,
    formatting: Option<(
        String,
        Receiver<Result<String, crate::editor_format::FormatError>>,
    )>,
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl TextTools {
    fn open_search(&mut self) {
        if !self.search_open {
            self.search_offset = egui::Vec2::ZERO;
            self.replace_done = 0;
            self.replace_total = 0;
        }
        self.search_open = true;
    }

    fn close_search(&mut self) {
        self.search_open = false;
        self.search_offset = egui::Vec2::ZERO;
        self.replace_done = 0;
        self.replace_total = 0;
    }

    fn reset_replace_progress(&mut self) {
        self.replace_done = 0;
        self.replace_total = 0;
    }

    
    
    
    
    
    
    
    pub fn reset(&mut self) {
        if let Some((_, _, _, cancel, _)) = &self.parsing {
            cancel.0.store(true, Ordering::Relaxed);
        }
        let font_size = self.font_size;
        *self = Self::default();
        self.line_numbers = true;
        self.font_size = font_size;
    }
    pub(crate) fn effective_font_size(&self) -> f32 {
        if self.font_size > 0.0 && self.font_size.is_finite() {
            self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            crate::ssh_view_zoom::editor_zoom_or_average("default")
                .unwrap_or(DEFAULT_FONT_SIZE)
                .clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        }
    }
    fn remember(&mut self, before: &str, selection: Range<usize>) {
        if self.undo.last().is_none_or(|(s, _)| s != before) {
            self.undo.push((before.to_owned(), selection));
        }
        while self.undo.len() > 64
            || self.undo.iter().map(|(s, _)| s.len()).sum::<usize>() > 32 * 1024 * 1024
        {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    fn sync_text_revision(&mut self, text: &str) {
        if self.last.as_deref() != Some(text) {
            self.last = Some(text.to_owned());
            self.text_revision = self.text_revision.wrapping_add(1);
        }
    }
    fn change(&mut self, text: &mut String, value: String) -> bool {
        if value.len() > super::MAX_BYTES as usize {
            self.status = ToolStatus::Phrase("msg.0cc9a3f9b7485486");
            return false;
        }
        if *text != value {
            self.remember(text, self.selection.clone());
            *text = value;
            self.last = Some(text.clone());
            self.text_revision = self.text_revision.wrapping_add(1);
            self.selection.start = floor_char_boundary(text, self.selection.start);
            self.selection.end = floor_char_boundary(text, self.selection.end);
            self.pending_selection = Some(self.selection.clone());
        }
        true
    }
    fn history(&mut self, text: &mut String, redo: bool) -> bool {
        let current_selection = self.selection.clone();
        let restored = if redo {
            if let Some((previous, selection)) = self.redo.pop() {
                self.undo
                    .push((std::mem::replace(text, previous), current_selection));
                Some(selection)
            } else {
                None
            }
        } else if let Some((previous, selection)) = self.undo.pop() {
            self.redo
                .push((std::mem::replace(text, previous), current_selection));
            Some(selection)
        } else {
            None
        };
        if let Some(selection) = restored {
            self.last = Some(text.clone());
            self.text_revision = self.text_revision.wrapping_add(1);
            let start = floor_char_boundary(text, selection.start.min(text.len()));
            let end = floor_char_boundary(text, selection.end.min(text.len())).max(start);
            self.selection = start..end;
            self.pending_selection = Some(start..end);
            true
        } else {
            false
        }
    }
    fn prefill_find_from_selection(&mut self, text: &str) {
        if self.selection.is_empty()
            || self.selection.end > text.len()
            || !text.is_char_boundary(self.selection.start)
            || !text.is_char_boundary(self.selection.end)
        {
            return;
        }
        let slice = &text[self.selection.clone()];
        if !slice.contains('\n') && !slice.contains('\r') && slice.len() <= 256 {
            self.find = slice.to_owned();
            self.reset_replace_progress();
        }
    }
    fn expression(&self) -> Result<regex::Regex, regex::Error> {
        let pattern = if self.whole_word {
            format!(r"\b(?:{})\b", self.find)
        } else {
            self.find.clone()
        };
        regex::RegexBuilder::new(&pattern)
            .case_insensitive(!self.case_sensitive)
            .size_limit(2 * 1024 * 1024)
            .build()
    }
    fn ensure_search_cache(&mut self, text: &str) {
        self.sync_text_revision(text);
        let hit = self.search_cache.as_ref().is_some_and(|cache| {
            cache.text_revision == self.text_revision
                && cache.find == self.find
                && cache.case_sensitive == self.case_sensitive
                && cache.whole_word == self.whole_word
                && cache.regex == self.regex
        });
        if hit {
            return;
        }
        
        let (matches, regex_error) = if self.find.is_empty() {
            (Vec::new(), None)
        } else if self.regex {
            match self.expression() {
                Ok(re) => (
                    re.find_iter(text)
                        .take(MATCH_LIMIT)
                        .map(|m| m.range())
                        .collect(),
                    None,
                ),
                Err(error) => (Vec::new(), Some(error.to_string())),
            }
        } else {
            (
                find_ranges(text, &self.find, self.case_sensitive, self.whole_word),
                None,
            )
        };
        self.search_cache = Some(SearchCache {
            text_revision: self.text_revision,
            find: self.find.clone(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
            matches,
            regex_error,
        });
    }
    fn matches(&mut self, text: &str) -> &[Range<usize>] {
        self.ensure_search_cache(text);
        self.search_cache
            .as_ref()
            .map_or(&[], |cache| cache.matches.as_slice())
    }
    fn regex_error(&mut self, text: &str) -> Option<&str> {
        self.ensure_search_cache(text);
        self.search_cache
            .as_ref()
            .and_then(|cache| cache.regex_error.as_deref())
    }
    fn replace_matches(&self, text: &str, all: bool) -> Result<(String, usize), ToolStatus> {
        if self.find.is_empty() {
            return Ok((text.to_owned(), 0));
        }
        if self.regex {
            let re = self
                .expression()
                .map_err(|e| ToolStatus::External(e.to_string()))?;
            let matches = re
                .captures_iter(text)
                .take(MATCH_LIMIT)
                .map(|captures| (captures.get_match().range(), captures));
            self.build_replacement(
                text,
                all,
                matches,
                "msg.5debec272832408c",
                |captures, out| {
                    captures.expand(&self.replacement, out);
                },
            )
        } else {
            let matches = find_ranges(text, &self.find, self.case_sensitive, self.whole_word)
                .into_iter()
                .map(|range| (range, ()));
            self.build_replacement(text, all, matches, "msg.a2c46e6aeb5a874c", |(), out| {
                out.push_str(&self.replacement);
            })
        }
    }
    fn build_replacement<T>(
        &self,
        text: &str,
        all: bool,
        matches: impl Iterator<Item = (Range<usize>, T)>,
        limit_message: &'static str,
        mut append: impl FnMut(T, &mut String),
    ) -> Result<(String, usize), ToolStatus> {
        let mut result = String::with_capacity(text.len());
        let mut end = 0;
        let mut count = 0;
        for (range, matched) in matches {
            if !all && range != self.selection {
                continue;
            }
            count += 1;
            if count == MATCH_LIMIT {
                return Err(ToolStatus::Phrase(limit_message));
            }
            result.push_str(&text[end..range.start]);
            append(matched, &mut result);
            if result.len() > super::MAX_BYTES as usize {
                return Err(ToolStatus::Phrase("msg.0cc9a3f9b7485486"));
            }
            end = range.end;
            if !all {
                break;
            }
        }
        if result.len() + text.len() - end > super::MAX_BYTES as usize {
            return Err(ToolStatus::Phrase("msg.0cc9a3f9b7485486"));
        }
        result.push_str(&text[end..]);
        Ok((result, count))
    }
    fn directional_counts(&self, matches: &[Range<usize>]) -> (usize, usize) {
        if matches.is_empty() {
            return (0, 0);
        }
        if let Some(idx) = matches.iter().position(|r| *r == self.selection) {
            return (idx, matches.len() - 1 - idx);
        }
        let pos = self.selection.start;
        let above = matches.iter().filter(|r| r.end <= pos).count();
        let below = matches.iter().filter(|r| r.start >= pos).count();
        (above, below)
    }

    fn navigate(&mut self, text: &str, backwards: bool) {
        self.navigate_wrap(text, backwards, false);
    }

    fn navigate_wrap(&mut self, text: &str, backwards: bool, wrap: bool) {
        self.ensure_search_cache(text);
        let matches = self
            .search_cache
            .as_ref()
            .map_or(&[][..], |cache| cache.matches.as_slice());
        let found = if backwards {
            matches
                .iter()
                .rev()
                .find(|r| r.start < self.selection.start)
                .or_else(|| wrap.then(|| matches.last()).flatten())
                .cloned()
        } else {
            matches
                .iter()
                .find(|r| r.start >= self.selection.end && **r != self.selection)
                .or_else(|| wrap.then(|| matches.first()).flatten())
                .cloned()
        };
        let count = matches.len();
        if let Some(found) = found {
            self.pending_selection = Some(found.clone());
            self.selection = found;
        }
        self.status = ToolStatus::Matches(count);
    }
}

fn word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

pub fn find_ranges(text: &str, needle: &str, case: bool, whole: bool) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return vec![];
    }
    let valid_word = |range: &Range<usize>| {
        !whole
            || !(text[..range.start].chars().next_back().is_some_and(word)
                || text[range.end..].chars().next().is_some_and(word))
    };
    if case {
        return text
            .match_indices(needle)
            .map(|(start, matched)| start..start + matched.len())
            .filter(valid_word)
            .take(MATCH_LIMIT)
            .collect();
    }
    let mut folded = String::with_capacity(text.len());
    let mut boundaries = Vec::with_capacity(text.len() + 1);
    for (offset, ch) in text.char_indices() {
        folded.extend(ch.to_lowercase());
        boundaries.resize(folded.len(), offset);
    }
    boundaries.push(text.len());
    let needle: String = needle.chars().flat_map(char::to_lowercase).collect();
    folded
        .match_indices(&needle)
        .filter_map(|(start, value)| {
            let end = start + value.len();
            if start > 0 && boundaries[start] == boundaries[start - 1]
                || end < boundaries.len() - 1 && boundaries[end] == boundaries[end - 1]
            {
                return None;
            }
            Some(boundaries[start]..boundaries[end])
        })
        .filter(valid_word)
        .take(MATCH_LIMIT)
        .collect()
}

fn byte_at(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map(|(i, _)| i)
        .unwrap_or(text.len())
}
fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut end = index.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}
fn char_at(text: &str, index: usize) -> usize {
    text[..floor_char_boundary(text, index)].chars().count()
}
fn selected_lines(text: &str, selection: &Range<usize>) -> Range<usize> {
    let sel_start = floor_char_boundary(text, selection.start);
    let sel_end = floor_char_boundary(text, selection.end);
    let start = text[..sel_start].rfind('\n').map_or(0, |i| i + 1);
    let edge = if sel_end > sel_start && text[..sel_end].ends_with('\n') {
        sel_end - 1
    } else {
        sel_end
    };
    let end = text[edge..].find('\n').map_or(text.len(), |i| edge + i + 1);
    start..end
}

fn format_for_path(path: &str) -> Option<bool> {
    match std::path::Path::new(path)
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "json" => Some(false),
        "xml" | "svg" | "xhtml" | "xsl" | "xslt" => Some(true),
        _ => None,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn comment_prefix(path: &str) -> Option<&'static str> {
    let extension = std::path::Path::new(path)
        .extension()?
        .to_str()?
        .to_ascii_lowercase();
    match extension.as_str() {
        "rs" | "c" | "h" | "cpp" | "hpp" | "js" | "ts" | "tsx" | "jsx" | "java" | "cs" | "go"
        | "swift" | "kt" => Some("//"),
        "py" | "sh" | "bash" | "ps1" | "rb" | "pl" | "r" | "yaml" | "yml" | "toml" | "conf" => {
            Some("#")
        }
        "sql" | "lua" => Some("--"),
        "ini" => Some(";"),
        _ => None,
    }
}
#[cfg_attr(not(test), allow(dead_code))]
fn toggle_comments(text: &str, selection: &Range<usize>, prefix: &str) -> String {
    let range = selected_lines(text, selection);
    let remove = text[range.clone()]
        .lines()
        .filter(|line| !line.trim().is_empty())
        .all(|line| line.trim_start().starts_with(prefix));
    let replacement = text[range.clone()]
        .split_inclusive('\n')
        .map(|line| {
            let trimmed = line.trim_start();
            let indent = line.len() - trimmed.len();
            if line.trim().is_empty() {
                line.to_owned()
            } else if remove {
                if let Some(rest) = trimmed.strip_prefix(prefix) {
                    format!(
                        "{}{}",
                        &line[..indent],
                        rest.strip_prefix(' ').unwrap_or(rest)
                    )
                } else {
                    line.to_owned()
                }
            } else {
                format!("{}{prefix} {}", &line[..indent], trimmed)
            }
        })
        .collect::<String>();
    let mut result = text.to_owned();
    result.replace_range(range, &replacement);
    result
}
#[cfg_attr(not(test), allow(dead_code))]
fn reflow_paragraph(text: &str, selection: &Range<usize>) -> String {
    let range = if selection.is_empty() {
        let start = text[..selection.start]
            .rfind("\n\n")
            .map_or(0, |index| index + 2);
        let end = text[selection.end..]
            .find("\n\n")
            .map_or(text.len(), |index| selection.end + index);
        start..end
    } else {
        selected_lines(text, selection)
    };
    let mut formatted = String::new();
    let mut column = 0usize;
    for line in text[range.clone()].split_inclusive('\n') {
        if line.trim().is_empty() {
            if column > 0 {
                formatted.push('\n');
                column = 0;
            }
            formatted.push_str(line);
            continue;
        }
        for word in line.split_whitespace() {
            let width = word.chars().count();
            if column > 0 && column + 1 + width > 80 {
                formatted.push('\n');
                column = 0;
            }
            if column > 0 {
                formatted.push(' ');
                column += 1;
            }
            formatted.push_str(word);
            column += width;
        }
    }
    if text[range.clone()].ends_with('\n') && !formatted.ends_with('\n') {
        formatted.push('\n');
    }
    let mut result = text.to_owned();
    result.replace_range(range, &formatted);
    result
}

fn edit_action(text: &str, selection: &Range<usize>, action: u8) -> String {
    let range = selected_lines(text, selection);
    let mut result = text.to_owned();
    match action {
        0 => {
            let part = &text[range.clone()];
            result.insert_str(
                range.end,
                &if part.ends_with('\n') {
                    part.to_owned()
                } else {
                    format!("\n{part}")
                },
            );
        }
        1 => {
            result.replace_range(range, "");
        }
        2 | 3 => {
            let replacement = text[range.clone()]
                .split_inclusive('\n')
                .map(|line| {
                    if action == 2 {
                        format!("    {line}")
                    } else {
                        line.strip_prefix("    ")
                            .or_else(|| line.strip_prefix('\t'))
                            .unwrap_or(line)
                            .to_owned()
                    }
                })
                .collect::<String>();
            result.replace_range(range, &replacement);
        }
        4 | 5 => {
            let value = if action == 4 {
                text[selection.clone()].to_uppercase()
            } else {
                text[selection.clone()].to_lowercase()
            };
            result.replace_range(selection.clone(), &value);
        }
        _ => {
            result = text
                .split_inclusive('\n')
                .map(|line| {
                    format!(
                        "{}{}",
                        line.trim_end_matches([' ', '\t', '\n', '\r']),
                        if line.ends_with('\n') { "\n" } else { "" }
                    )
                })
                .collect();
        }
    }
    result
}

fn contrasting_text_color(fg: egui::Color32, bg: egui::Color32) -> egui::Color32 {
    let blend = |c: u8, base: u8, a: f32| -> f32 {
        (c as f32 * a + base as f32 * (1.0 - a)) / 255.0
    };
    let a = bg.a() as f32 / 255.0;
    let br = blend(bg.r(), 18, a);
    let bg_g = blend(bg.g(), 22, a);
    let bb = blend(bg.b(), 26, a);
    let lum = |r: f32, g: f32, b: f32| -> f32 {
        let lin = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    };
    let l_bg = lum(br, bg_g, bb);
    let l_fg = lum(fg.r() as f32 / 255.0, fg.g() as f32 / 255.0, fg.b() as f32 / 255.0);
    let ratio = (l_bg.max(l_fg) + 0.05) / (l_bg.min(l_fg) + 0.05);
    if ratio >= 3.8 {
        return fg;
    }
    let dark = egui::Color32::from_rgb(12, 14, 18);
    let light = egui::Color32::WHITE;
    let l_dark = lum(12.0 / 255.0, 14.0 / 255.0, 18.0 / 255.0);
    let l_light = 1.0_f32;
    let c_dark = (l_bg.max(l_dark) + 0.05) / (l_bg.min(l_dark) + 0.05);
    let c_light = (l_bg.max(l_light) + 0.05) / (l_bg.min(l_light) + 0.05);
    if c_dark >= c_light { dark } else { light }
}

fn ensure_selection_contrast(
    job: &mut egui::text::LayoutJob,
    selection: &Range<usize>,
    selection_bg: egui::Color32,
) {
    if selection.start >= selection.end
        || selection.end > job.text.len()
        || !job.text.is_char_boundary(selection.start)
        || !job.text.is_char_boundary(selection.end)
    {
        return;
    }
    let mut sections = Vec::with_capacity(job.sections.len() + 2);
    for section in &job.sections {
        let s_start = section.byte_range.start.0;
        let s_end = section.byte_range.end.0;
        if s_end <= selection.start || s_start >= selection.end {
            sections.push(section.clone());
            continue;
        }
        if s_start < selection.start {
            let mut before = section.clone();
            before.byte_range = egui::text::ByteIndex(s_start)..egui::text::ByteIndex(selection.start);
            sections.push(before);
        }
        let mut mid = section.clone();
        mid.byte_range = egui::text::ByteIndex(s_start.max(selection.start))
            ..egui::text::ByteIndex(s_end.min(selection.end));
        mid.format.color = contrasting_text_color(mid.format.color, selection_bg);
        sections.push(mid);
        if s_end > selection.end {
            let mut after = section.clone();
            after.byte_range = egui::text::ByteIndex(selection.end)..egui::text::ByteIndex(s_end);
            sections.push(after);
        }
    }
    job.sections = sections;
}

fn mark_matches(
    job: &mut egui::text::LayoutJob,
    matches: &[Range<usize>],
    color: egui::Color32,
    active: Option<&Range<usize>>,
    active_color: egui::Color32,
) {
    let mut sections = Vec::with_capacity(job.sections.len() + matches.len() * 2);
    let mut next = 0;
    for section in &job.sections {
        let mut start = section.byte_range.start.0;
        let sec_end = section.byte_range.end.0;
        while next < matches.len() && matches[next].end <= start {
            next += 1;
        }
        let mut index = next;
        while start < sec_end {
            while index < matches.len() && matches[index].end <= start {
                index += 1;
            }
            let found = matches.get(index);
            let highlighted = found.is_some_and(|range| range.start <= start && range.end > start);
            let end = found.map_or(sec_end, |range| {
                if highlighted {
                    range.end.min(sec_end)
                } else {
                    range.start.min(sec_end)
                }
            });
            if end <= start {
                break;
            }
            let mut part = section.clone();
            part.byte_range = egui::text::ByteIndex(start)..egui::text::ByteIndex(end);
            if highlighted {
                let is_active = active.is_some_and(|range| found == Some(range));
                let bg = if is_active { active_color } else { color };
                part.format.background = bg;
                part.format.color = contrasting_text_color(part.format.color, bg);
            }
            sections.push(part);
            start = end;
        }
    }
    job.sections = sections;
}

pub struct StatusBarInfo<'a> {
    pub text: &'a str,
    pub path: &'a str,
    pub utf8_bom: bool,
    pub crlf: bool,
    pub editable: bool,
    pub extra_status: Option<&'a str>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusBarAction {
    pub toggle_crlf: bool,
    pub toggle_bom: bool,
    pub focus_goto: bool,
    pub reset_zoom: bool,
}

pub fn cursor_line_col(text: &str, byte_offset: usize) -> (usize, usize) {
    let clamped = floor_char_boundary(text, byte_offset.min(text.len()));
    let prefix = &text[..clamped];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let line_start = prefix.rfind('\n').map_or(0, |idx| idx + 1);
    let col = prefix[line_start..].chars().count() + 1;
    (line, col)
}

fn syntax_label(path: &str, override_lang: Option<&str>) -> &'static str {
    let ext = override_lang.map(str::to_lowercase).unwrap_or_else(|| {
        let p = std::path::Path::new(path);
        p.extension()
            .and_then(|s| s.to_str())
            .map(str::to_lowercase)
            .unwrap_or_else(|| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_lowercase()
            })
    });
    match ext.as_str() {
        "rs" => "Rust",
        "json" | "jsonl" | "ndjson" => "JSON",
        "yml" | "yaml" => "YAML",
        "toml" => "TOML",
        "sh" | "bash" | "zsh" => "Shell",
        "ps1" | "psm1" => "PowerShell",
        "py" => "Python",
        "js" | "mjs" | "cjs" => "JavaScript",
        "ts" | "tsx" => "TypeScript",
        "xml" | "svg" => "XML",
        "html" | "htm" => "HTML",
        "css" => "CSS",
        "sql" => "SQL",
        "ini" | "cfg" | "conf" | "env" => "INI",
        "md" | "markdown" => "Markdown",
        "c" | "h" => "C",
        "cc" | "cpp" | "cxx" | "hpp" => "C++",
        "go" => "Go",
        "dockerfile" => "Dockerfile",
        "nginx" => "Nginx",
        _ => crate::i18n::text("msg.7e3d6dafc9da6a05"),
    }
}

pub fn render_status_bar(
    ui: &mut egui::Ui,
    id: egui::Id,
    tools: &mut TextTools,
    info: StatusBarInfo<'_>,
) -> StatusBarAction {
    let mut action = StatusBarAction::default();
    let start = floor_char_boundary(info.text, tools.selection.start.min(info.text.len()));
    let end = floor_char_boundary(info.text, tools.selection.end.min(info.text.len())).max(start);
    let (line, col) = cursor_line_col(info.text, end);
    let selected_chars = if end > start {
        info.text[start..end].chars().count()
    } else {
        0
    };
    let cursor_text = if selected_chars > 0 {
        crate::tr_format!(
            "msg.d3404faca1ae24f7",
            line = line,
            col = col,
            selected = selected_chars
        )
    } else {
        crate::tr_format!("msg.38c7d89601a88706", line = line, col = col)
    };
    let zoom_pct = ((tools.effective_font_size() / DEFAULT_FONT_SIZE) * 100.0).round() as i32;
    let syntax = syntax_label(info.path, tools.language.as_deref());
    let eol = if info.crlf { "CRLF" } else { "LF" };
    let encoding = if info.utf8_bom { "UTF-8 BOM" } else { "UTF-8" };
    egui::Frame::NONE
        .fill(ui.visuals().faint_bg_color)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.set_min_height(22.0);
            ui.horizontal(|ui| {
                if let Some(extra) = info.extra_status.filter(|s| !s.is_empty()) {
                    ui.add(egui::Label::new(egui::RichText::new(extra).small()).truncate());
                } else if !tools.status.is_error() {
                    let status_text = tools.status.display();
                    if !status_text.is_empty() {
                        ui.add(
                            egui::Label::new(egui::RichText::new(status_text).small()).truncate(),
                        );
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let zoom_tip = crate::ui_widgets::tooltip_with_shortcut(
                        crate::i18n::text("msg.b40f0749a6635a64"),
                        "Ctrl+0",
                    );
                    if ui
                        .add(egui::Button::new(egui::RichText::new(format!("{zoom_pct}%")).small()).frame(false))
                        .on_hover_text(zoom_tip)
                        .clicked()
                    {
                        let zoom_key = if info.path.trim().is_empty() {
                            "default"
                        } else {
                            info.path
                        };
                        tools.font_size = DEFAULT_FONT_SIZE;
                        crate::ssh_view_zoom::record_editor_zoom(zoom_key, tools.font_size);
                        action.reset_zoom = true;
                    }
                    ui.separator();
                    ui.label(egui::RichText::new(syntax).small());
                    ui.separator();
                    if ui
                        .add_enabled(
                            info.editable,
                            egui::Button::new(egui::RichText::new(encoding).small()).frame(false),
                        )
                        .clicked()
                    {
                        action.toggle_bom = true;
                    }
                    ui.separator();
                    if ui
                        .add_enabled(
                            info.editable,
                            egui::Button::new(egui::RichText::new(eol).small()).frame(false),
                        )
                        .clicked()
                    {
                        action.toggle_crlf = true;
                    }
                    ui.separator();
                    let goto_tip = crate::ui_widgets::tooltip_with_shortcut(
                        crate::i18n::text("msg.dcaec07e489fbb90"),
                        "Ctrl+G",
                    );
                    if ui
                        .add(egui::Button::new(egui::RichText::new(cursor_text).small()).frame(false))
                        .on_hover_text(goto_tip)
                        .clicked()
                    {
                        ui.memory_mut(|m| m.request_focus(id.with("goto")));
                        action.focus_goto = true;
                    }
                });
            });
        });
    action
}

fn apply_toggle_comments(text: &mut String, tools: &mut TextTools, prefix: &str) {
    let range = selected_lines(text, &tools.selection);
    let result = toggle_comments(text, &tools.selection, prefix);
    let delta = result.len() as isize - text.len() as isize;
    if tools.change(text, result) {
        let new_end = (range.end as isize + delta).max(range.start as isize) as usize;
        let start = floor_char_boundary(text, range.start);
        let end = floor_char_boundary(text, new_end).max(start);
        tools.selection = start..end;
        tools.pending_selection = Some(start..end);
    }
}



pub fn show_text_readonly(
    ui: &mut egui::Ui,
    text: &mut String,
    path: &str,
    id: egui::Id,
    interactive: bool,
    editable: bool,
    tools: &mut TextTools,
) -> egui::Response {
    show_text_mode(ui, text, path, id, interactive, editable, tools, |_| {})
}

pub(super) fn show_text_with_actions(
    ui: &mut egui::Ui,
    text: &mut String,
    path: &str,
    id: egui::Id,
    enabled: bool,
    tools: &mut TextTools,
    document_actions: impl FnMut(&mut egui::Ui),
) -> egui::Response {
    show_text_mode(ui, text, path, id, enabled, enabled, tools, document_actions)
}

fn show_text_mode(
    ui: &mut egui::Ui,
    text: &mut String,
    path: &str,
    id: egui::Id,
    interactive: bool,
    editable: bool,
    tools: &mut TextTools,
    mut document_actions: impl FnMut(&mut egui::Ui),
) -> egui::Response {
    let editable = interactive && editable;
    let initial_revision = tools.text_revision;
    let content_width = ui.available_width().min(ui.clip_rect().width()).max(40.0);
    let search_label_width = [
        crate::i18n::text("msg.d8e089117c701780"),
        crate::i18n::text("msg.0ec0213c15d24d1b"),
    ]
    .iter()
    .map(|label| {
        ui.painter()
            .layout_no_wrap(
                (*label).into(),
                egui::TextStyle::Body.resolve(ui.style()),
                ui.visuals().text_color(),
            )
            .size()
            .x
    })
    .fold(0_f32, f32::max);
    let text_width = |text: &str, style: egui::TextStyle| {
        ui.painter()
            .layout_no_wrap(
                text.to_owned(),
                style.resolve(ui.style()),
                ui.visuals().text_color(),
            )
            .size()
            .x
    };
    let button_width = |text: &str| {
        (text_width(text, egui::TextStyle::Button) + 2. * ui.spacing().button_padding.x)
            .max(ui.spacing().interact_size.y)
    };
    let checkbox_width = |text: &str| {
        (text_width(text, egui::TextStyle::Button)
            + ui.spacing().icon_width
            + ui.spacing().icon_spacing)
            .max(ui.spacing().interact_size.x)
    };
    let count_width = text_width(
        &crate::tr_format!("msg.1ca6ebdfd47d65b3", 100_000, suffix = "+"),
        egui::TextStyle::Body,
    );
    let find_tail = button_width("↑")
        + button_width("↓")
        + count_width
        + checkbox_width(crate::i18n::text("msg.cd72c01edcedd108"))
        + checkbox_width(crate::i18n::text("msg.ce78a90dcd951aeb"))
        + checkbox_width(crate::i18n::text("msg.446f6b10082e584c"))
        + crate::ui_widgets::CONTROL
        + 6. * ui.spacing().item_spacing.x;
    let replace_tail = [
        crate::i18n::text("msg.c20163fda1931290"),
        crate::i18n::text("msg.d3cf3aa773a3a05f"),
        crate::i18n::text("msg.e4cbb636ae699075"),
    ]
    .iter()
    .map(|label| button_width(label))
    .sum::<f32>()
        + 2. * ui.spacing().item_spacing.x;
    let field_gap = ui.spacing().item_spacing.x;
    let field_width = |row_width: f32, tail: f32| {
        let inline = row_width - search_label_width - 2. * field_gap - tail;
        let outer = if inline >= 120. {
            inline
        } else {
            row_width - search_label_width - field_gap
        };
        (outer - 8.).max(24.)
    };
    ui.set_max_width(content_width);
    if let Some((source, receiver)) = tools.formatting.as_ref().filter(|_| editable) {
        match receiver.try_recv() {
            Ok(result) => {
                let unchanged = source == text;
                tools.formatting = None;
                match result {
                    Ok(value) if unchanged => {
                        if tools.change(text, value) {
                            tools.selection = 0..0;
                            tools.pending_selection = Some(0..0);
                            tools.status = ToolStatus::Phrase("msg.24da9a489014c1f8");
                        }
                    }
                    Ok(_) => tools.status = ToolStatus::Phrase("msg.c840af59d1e5084b"),
                    Err(error) => tools.status = ToolStatus::Format(error),
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                tools.formatting = None;
                tools.status = ToolStatus::Phrase("msg.ca718c07801dde43");
            }
            Err(mpsc::TryRecvError::Empty) => ui
                .ctx()
                .request_repaint_after(std::time::Duration::from_millis(50)),
        }
    }
    tools.sync_text_revision(text);
    tools.selection.start = tools.selection.start.min(text.len());
    tools.selection.end = tools.selection.end.min(text.len());
    if !text.is_char_boundary(tools.selection.start) || !text.is_char_boundary(tools.selection.end)
    {
        tools.selection = 0..0;
    }
    let focused = ui.memory(|memory| memory.has_focus(id));
    if interactive {
        let find_or_goto_focused = ui.memory(|m| {
            m.has_focus(id.with("find"))
                || m.has_focus(id.with("replacement"))
                || m.has_focus(id.with("goto"))
        });
        let editor_rect = ui
            .ctx()
            .data(|data| data.get_temp::<egui::Rect>(id.with("editor-viewport")));
        let editor_hovered = editor_rect.is_some_and(|rect| {
            ui.input(|input| {
                input
                    .pointer
                    .hover_pos()
                    .or_else(|| input.pointer.latest_pos())
                    .is_some_and(|pos| rect.contains(pos))
            })
        });
        let (steps, reset_zoom) = ui.input_mut(|input| {
            let allow_keys = focused && !find_or_goto_focused;
            let mut reset = false;
            if allow_keys {
                input.events.retain(|event| {
                    if let egui::Event::Key {
                        key: egui::Key::Num0,
                        pressed: true,
                        modifiers,
                        ..
                    } = event
                    {
                        if modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd {
                            reset = true;
                            return false;
                        }
                    }
                    true
                });
            }
            let steps = crate::terminal_input::take_font_zoom_for(
                &mut input.events,
                allow_keys,
                editor_hovered,
            );
            (steps, reset)
        });
        let zoom_key = if path.trim().is_empty() { "default" } else { path };
        if tools.font_size <= 0.0 {
            if let Some(saved) = crate::ssh_view_zoom::editor_zoom_or_average(zoom_key) {
                tools.font_size = saved;
            }
        }
        if reset_zoom {
            tools.font_size =
                quasar_base::panel_zoom::reset_editor_zoom(zoom_key, DEFAULT_FONT_SIZE);
        }
        if steps != 0.0 {
            tools.font_size =
                (tools.effective_font_size() + steps).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
            crate::ssh_view_zoom::record_editor_zoom(zoom_key, tools.font_size);
        }
    }
    let font_size = tools.effective_font_size();
    let find_or_goto_focused = ui.memory(|m| {
        m.has_focus(id.with("find"))
            || m.has_focus(id.with("replacement"))
            || m.has_focus(id.with("goto"))
    });
    if interactive && (focused || find_or_goto_focused || tools.search_open) {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            tools.prefill_find_from_selection(text);
            tools.open_search();
            tools.focus_find = true;
            ui.memory_mut(|m| m.request_focus(id.with("find")));
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::H)) {
            tools.prefill_find_from_selection(text);
            tools.open_search();
            if editable {
                ui.memory_mut(|m| m.request_focus(id.with("replacement")));
            } else {
                tools.focus_find = true;
                ui.memory_mut(|m| m.request_focus(id.with("find")));
            }
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F3)) {
            tools.navigate_wrap(text, true, true);
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F3)) {
            tools.navigate_wrap(text, false, true);
        }
    }
    if tools.search_open && ui.memory(|m| m.has_focus(id.with("find"))) {
        let find_enter = ui.input_mut(|i| {
            let shift_held = i.modifiers.shift;
            let mut found = None;
            i.events.retain(|event| {
                if found.is_none() {
                    if let egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        modifiers,
                        ..
                    } = event
                    {
                        if !modifiers.ctrl && !modifiers.alt && !modifiers.command {
                            found = Some(modifiers.shift || shift_held);
                            return false;
                        }
                    }
                }
                true
            });
            found
        });
        if let Some(backwards) = find_enter {
            tools.navigate_wrap(text, backwards, true);
            ui.ctx().request_repaint();
        }
    }
    let find_or_goto_escaped = ui.memory(|m| {
        m.focused().is_none()
            && (m.had_focus_last_frame(id.with("find"))
                || m.had_focus_last_frame(id.with("replacement"))
                || m.had_focus_last_frame(id.with("goto")))
    });
    if (tools.search_open || find_or_goto_focused || find_or_goto_escaped)
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        tools.close_search();
        ui.ctx()
            .data_mut(|d| d.remove::<egui::Pos2>(id.with("find-paste-bubble")));
        ui.memory_mut(|m| m.request_focus(id));
    }
    let mut goto_focus_requested = false;
    if editable && focused {
        if ui.input_mut(|i| {
            i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Z,
            )
        }) {
            tools.history(text, true);
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            tools.history(text, false);
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)) {
            tools.history(text, true);
        }
    }
    if interactive && focused {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::G)) {
            ui.memory_mut(|m| m.request_focus(id.with("goto")));
            goto_focus_requested = true;
        }
    }
    let compact = ui.available_height() < 420.;
    let footer_reserve = ui
        .ctx()
        .data(|data| data.get_temp::<f32>(id.with("footer-reserve")))
        .unwrap_or(0.);
    let toolbar_height =
        (ui.available_height() - footer_reserve - 40. - ui.spacing().item_spacing.y * 2.)
            .clamp(32., 112.);
    let shortcut = |ui: &mut egui::Ui, modifiers, key| {
        interactive && focused && ui.input_mut(|input| input.consume_key(modifiers, key))
    };
    let edit_shortcut = |ui: &mut egui::Ui, modifiers, key| {
        editable && focused && ui.input_mut(|input| input.consume_key(modifiers, key))
    };
    let clipboard = |ui: &mut egui::Ui, cut: bool| {
        let allowed = if cut { editable } else { interactive };
        if !allowed || !focused {
            return false;
        }
        ui.input_mut(|input| {
            let mut found = false;
            input.events.retain(|event| {
                let take = if cut {
                    matches!(event, egui::Event::Cut)
                } else {
                    matches!(event, egui::Event::Copy)
                };
                found |= take;
                !take
            });
            let key = if cut { egui::Key::X } else { egui::Key::C };
            let pressed = input.consume_key(egui::Modifiers::CTRL, key);
            found || pressed
        })
    };
    let mut document_edge = None;
    let keep_find_focus = find_or_goto_focused;
    let comment_prefix_str = comment_prefix(path);
    let mut toolbar = |ui: &mut egui::Ui| {
        ui.add_enabled_ui(interactive, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(
                    ui.available_width()
                        .min(content_width)
                        .min(ui.clip_rect().width()),
                );
                use crate::ui_widgets::{icon_button, Icon};
                let before_doc = ui.cursor().left();
                document_actions(ui);
                if (ui.cursor().left() - before_doc).abs() > 1.0 {
                    ui.separator();
                }
                let undo = icon_button(
                    ui,
                    Icon::Undo,
                    crate::i18n::text("msg.0273b95e0ee75ca8"),
                    false,
                    editable && !tools.undo.is_empty(),
                );
                
                if undo.clicked() {
                    tools.history(text, false);
                }
                let response = icon_button(
                    ui,
                    Icon::Redo,
                    crate::i18n::text("msg.3a8599bd655fb873"),
                    false,
                    editable && !tools.redo.is_empty(),
                );
                
                if response.clicked() {
                    tools.history(text, true);
                }
                ui.separator();
                if icon_button(
                    ui,
                    Icon::Cut,
                    crate::i18n::text("msg.e351b5508bd37292"),
                    false,
                    editable && !text.is_empty(),
                )
                .clicked()
                    || clipboard(ui, true)
                {
                    let range = if tools.selection.is_empty() {
                        selected_lines(text, &tools.selection)
                    } else {
                        tools.selection.clone()
                    };
                    ui.ctx().copy_text(text[range.clone()].to_owned());
                    let mut value = text.clone();
                    value.replace_range(range.clone(), "");
                    let start = range.start;
                    tools.change(text, value);
                    tools.pending_selection = Some(start..start);
                }
                if icon_button(
                    ui,
                    Icon::Copy,
                    crate::i18n::text("msg.49585ce5481ce0aa"),
                    false,
                    !text.is_empty(),
                )
                .clicked()
                    || clipboard(ui, false)
                {
                    let range = if tools.selection.is_empty() {
                        selected_lines(text, &tools.selection)
                    } else {
                        tools.selection.clone()
                    };
                    ui.ctx().copy_text(text[range].to_owned());
                }
                if icon_button(
                    ui,
                    Icon::Paste,
                    crate::i18n::text("msg.aebd1a8bf3ae212c"),
                    false,
                    editable,
                )
                .clicked()
                {
                    ui.memory_mut(|m| m.request_focus(id));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                }
                if icon_button(
                    ui,
                    Icon::SelectAll,
                    crate::i18n::text("msg.e1494ed013edfaf8"),
                    false,
                    true,
                )
                .clicked()
                    || shortcut(ui, egui::Modifiers::COMMAND, egui::Key::A)
                {
                    tools.pending_selection = Some(0..text.len());
                }
                ui.separator();
                for (icon, tip, action) in [
                    (Icon::Copy, crate::i18n::text("msg.5037778e15c5defd"), 0),
                    (Icon::Delete, crate::i18n::text("msg.ba44c07fa29c9a6b"), 1),
                    (
                        Icon::ChevronRight,
                        crate::i18n::text("msg.08307ba784ec3d8c"),
                        2,
                    ),
                    (
                        Icon::ChevronLeft,
                        crate::i18n::text("msg.7528145484dea60f"),
                        3,
                    ),
                    (Icon::Close, crate::i18n::text("msg.c39afb7687813d36"), 6),
                ] {
                    let key = match action {
                        0 => (egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::D),
                        1 => (egui::Modifiers::ALT, egui::Key::Delete),
                        2 => (egui::Modifiers::NONE, egui::Key::Tab),
                        3 => (egui::Modifiers::SHIFT, egui::Key::Tab),
                        _ => (egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::T),
                    };
                    if icon_button(
                        ui,
                        icon,
                        tip,
                        false,
                        editable && (action < 4 || action == 6 || !tools.selection.is_empty()),
                    )
                    .clicked()
                        || edit_shortcut(ui, key.0, key.1)
                    {
                        let line_index = if action == 6 {
                            Some(
                                text[..floor_char_boundary(text, tools.selection.start)]
                                    .bytes()
                                    .filter(|&b| b == b'\n')
                                    .count(),
                            )
                        } else {
                            None
                        };
                        let range = selected_lines(text, &tools.selection);
                        let result = edit_action(text, &tools.selection, action);
                        tools.change(text, result);
                        let target = if let Some(line_index) = line_index {
                            text.split_inclusive('\n')
                                .take(line_index)
                                .map(str::len)
                                .sum::<usize>()
                                .min(text.len())
                        } else {
                            floor_char_boundary(text, range.start)
                        };
                        tools.selection = target..target;
                        tools.pending_selection = Some(target..target);
                    }
                }
                ui.separator();
                let comment_tip = crate::ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.58caf49efa3f485c"),
                    "Ctrl+/",
                );
                let comment_button = ui
                    .add_enabled(
                        editable && comment_prefix_str.is_some(),
                        egui::Button::new("//").min_size(egui::vec2(
                            crate::ui_widgets::CONTROL,
                            crate::ui_widgets::CONTROL,
                        )),
                    )
                    .on_hover_text(comment_tip);
                if let Some(prefix) = comment_prefix_str {
                    if (editable && comment_button.clicked())
                        || edit_shortcut(ui, egui::Modifiers::COMMAND, egui::Key::Slash)
                    {
                        apply_toggle_comments(text, tools, prefix);
                    }
                }
                let format = format_for_path(path);
                let format_button = icon_button(
                    ui,
                    Icon::Refresh,
                    crate::i18n::text("msg.daeae0a85b3d8d0c"),
                    false,
                    editable && format.is_some() && tools.formatting.is_none(),
                );
                
                if (editable && format_button.clicked())
                    || (format.is_some()
                        && tools.formatting.is_none()
                        && edit_shortcut(
                            ui,
                            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                            egui::Key::F,
                        ))
                {
                    let xml = format.unwrap();
                    let source = text.clone();
                    let copy = source.clone();
                    let (send, receive) = mpsc::channel();
                    match std::thread::Builder::new()
                        .name("editor-format".into())
                        .spawn(move || {
                            let result = if xml {
                                crate::editor_format::xml(&copy)
                            } else {
                                crate::editor_format::json(&copy)
                            };
                            let _ = send.send(result);
                        }) {
                        Ok(_) => {
                            tools.formatting = Some((source, receive));
                            tools.status = ToolStatus::Phrase("msg.0b997a1bf646be80");
                            ui.ctx().request_repaint();
                        }
                        Err(error) => tools.status = ToolStatus::External(error.to_string()),
                    }
                }
                ui.separator();
                let response = icon_button(
                    ui,
                    Icon::Search,
                    crate::i18n::text("msg.912a0b1aba20c896"),
                    tools.search_open,
                    true,
                );
                
                if response.clicked() {
                    if tools.search_open {
                        tools.close_search();
                        ui.ctx()
                            .data_mut(|d| d.remove::<egui::Pos2>(id.with("find-paste-bubble")));
                    } else {
                        tools.prefill_find_from_selection(text);
                        tools.open_search();
                        tools.focus_find = true;
                        ui.memory_mut(|m| m.request_focus(id.with("find")));
                    }
                }
                if icon_button(
                    ui,
                    Icon::Edit,
                    crate::i18n::text("msg.c9607522b113cedb"),
                    tools.search_open && tools.regex,
                    true,
                )
                .clicked()
                    || shortcut(
                        ui,
                        egui::Modifiers::CTRL | egui::Modifiers::ALT,
                        egui::Key::R,
                    )
                {
                    tools.prefill_find_from_selection(text);
                    tools.open_search();
                    tools.focus_find = true;
                    tools.regex = true;
                    ui.memory_mut(|m| m.request_focus(id.with("find")));
                }
                if icon_button(
                    ui,
                    Icon::DocumentStart,
                    crate::i18n::text("msg.d7c9d485c5c2e8c8"),
                    false,
                    true,
                )
                .clicked()
                    || shortcut(ui, egui::Modifiers::CTRL, egui::Key::Home)
                {
                    tools.pending_selection = Some(0..0);
                    document_edge = Some(egui::Align::TOP);
                }
                if icon_button(
                    ui,
                    Icon::DocumentEnd,
                    crate::i18n::text("msg.bf6fa13506fdace9"),
                    false,
                    true,
                )
                .clicked()
                    || shortcut(ui, egui::Modifiers::CTRL, egui::Key::End)
                {
                    tools.pending_selection = Some(text.len()..text.len());
                    document_edge = Some(egui::Align::BOTTOM);
                }
                let goto = crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    id.with("goto"),
                    egui::TextEdit::singleline(&mut tools.goto)
                        .hint_text(crate::i18n::text("msg.d06d15a8bb3233ac"))
                        .desired_width(55.0),
                );
                if icon_button(
                    ui,
                    Icon::Play,
                    crate::i18n::text("msg.dcaec07e489fbb90"),
                    false,
                    true,
                )
                .clicked()
                    || goto.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    match tools.goto.parse::<usize>() {
                        Ok(line) if line > 0 => {
                            let offset = text
                                .split_inclusive('\n')
                                .take(line - 1)
                                .map(str::len)
                                .sum::<usize>()
                                .min(text.len());
                            tools.pending_selection = Some(offset..offset);
                        }
                        _ => tools.status = ToolStatus::Phrase("msg.eedee63bbf12d839"),
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if icon_button(
                        ui,
                        Icon::Transfer,
                        crate::i18n::text("msg.5f61bedad3cbe9a2"),
                        tools.wrap,
                        true,
                    )
                    .clicked()
                        || shortcut(ui, egui::Modifiers::ALT, egui::Key::S)
                    {
                        tools.wrap = !tools.wrap;
                    }
                    if ui
                        .add_enabled(
                            !tools.wrap,
                            egui::Button::new(crate::i18n::text("msg.73bb069a0523a68c"))
                                .selected(tools.line_numbers),
                        )
                        .on_hover_text(crate::i18n::text("msg.7beca2e20fccf87e"))
                        .clicked()
                        || (!tools.wrap && shortcut(ui, egui::Modifiers::ALT, egui::Key::N))
                    {
                        tools.line_numbers = !tools.line_numbers;
                    }
                });
                if tools.wrap {
                    tools.line_numbers = false;
                }
            });
        });
        if let Some(focused) = ui.memory(|memory| memory.focused()) {
            if let Some(response) = ui.ctx().read_response(focused) {
                if response.layer_id == ui.layer_id() && ui.min_rect().contains_rect(response.rect)
                {
                    crate::ui_widgets::reveal_focused(ui, &response);
                }
            }
        }
    };
    if compact {
        let controls = ui
            .scope(|ui| {
                ui.spacing_mut().scroll.floating = false;
                egui::ScrollArea::vertical()
                    .id_salt(id.with("tools-scroll"))
                    .animated(false)
                    .auto_shrink([false, true])
                    .max_width(content_width)
                    .max_height(toolbar_height)
                    .min_scrolled_height(32.)
                    .show(ui, &mut toolbar)
            })
            .inner;
        
        #[cfg(not(test))]
        let _ = &controls;
    } else {
        toolbar(ui);
    }
    let scroll_to_selection = tools.pending_selection.is_some();
    let refocus_editor = if let Some(range) = tools.pending_selection.take() {
        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(char_at(text, range.start)),
            CCursor::new(char_at(text, range.end)),
        )));
        state.store(ui.ctx(), id);
        !keep_find_focus
    } else {
        false
    };
    let path_ext = std::path::Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or("txt"))
        .to_lowercase();
    let language = tools.language.clone().unwrap_or(path_ext);
    let colors = crate::theme::active_colors(ui.ctx());
    let wrap = tools.wrap;
    if let Some((in_source, in_syntax, in_palette, cancel, receiver)) = &tools.parsing {
        match receiver.try_recv() {
            Ok(result) => {
                tools.parsing = None;
                tools.layout_cache = Some(result);
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                tools.parsing = None;
            }
            Err(mpsc::TryRecvError::Empty) => {
                if in_source != text || in_syntax != &language || in_palette != &colors {
                    cancel.0.store(true, Ordering::Relaxed);
                    tools.parsing = None;
                } else {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(50));
                }
            }
        }
    }
    let current = tools
        .layout_cache
        .as_ref()
        .is_some_and(|(source, syntax, palette, _)| {
            source == text && syntax == &language && palette == &colors
        });
    if !current && tools.parsing.is_none() {
        let source = text.clone();
        let syntax = language.clone();
        let palette = colors.clone();
        let thread_source = source.clone();
        let thread_syntax = syntax.clone();
        let thread_palette = palette.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = Arc::clone(&cancel);
        let (send, receive) = mpsc::channel();
        if std::thread::Builder::new()
            .name("editor-syntax".into())
            .spawn(move || {
                if let Some(job) = crate::editor_syntax::layout_colors_cancellable(
                    &thread_palette,
                    &thread_source,
                    &thread_syntax,
                    f32::INFINITY,
                    &thread_cancel,
                ) {
                    let _ = send.send((thread_source, thread_syntax, thread_palette, job));
                }
            })
            .is_ok()
        {
            tools.parsing = Some((source, syntax, palette, CancelOnDrop(cancel), receive));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
    let mut cached = if let Some((_, syntax, palette, job)) = tools
        .layout_cache
        .as_ref()
        .filter(|(_, syntax, palette, _)| syntax == &language && palette == &colors)
    {
        let _ = (syntax, palette);
        retarget_layout(job, text, crate::theme::rgb(colors.foreground), font_size)
    } else {
        egui::text::LayoutJob::simple(
            text.clone(),
            egui::FontId::monospace(font_size),
            crate::theme::rgb(colors.foreground),
            f32::INFINITY,
        )
    };
    for section in &mut cached.sections {
        section.format.font_id.size = font_size;
    }
    if tools.search_open && !tools.find.is_empty() {
        tools.ensure_search_cache(text);
        let matches = tools
            .search_cache
            .as_ref()
            .map_or(&[][..], |cache| cache.matches.as_slice());
        let active = (!tools.selection.is_empty()).then_some(&tools.selection);
        mark_matches(
            &mut cached,
            matches,
            crate::theme::rgb(colors.selection).gamma_multiply(0.45),
            active,
            crate::theme::rgb(colors.selection),
        );
    }
    if tools.status.show_banner() {
        let status_text = tools.status.display();
        if !status_text.is_empty() {
            let is_error = tools.status.is_error();
            let mut dismiss = false;
            ui.horizontal(|ui| {
                let color = if is_error {
                    egui::Color32::LIGHT_RED
                } else {
                    egui::Color32::from_rgb(139, 232, 182)
                };
                ui.add(egui::Label::new(egui::RichText::new(&status_text).color(color)).wrap());
                if crate::ui_widgets::icon_button(
                    ui,
                    crate::ui_widgets::Icon::Close,
                    crate::i18n::text("msg.9c3cae5b8eebb90b"),
                    false,
                    true,
                )
                .clicked()
                {
                    dismiss = true;
                }
            });
            if dismiss {
                tools.status = ToolStatus::Empty;
            }
        }
    }
    let before = text.clone();
    let before_selection = tools.selection.clone();
    let mut context_toggle_comment = false;
    let editor_height =
        (ui.available_height() - footer_reserve - ui.spacing().item_spacing.y).max(32.);
    let editor_scroll = ui
        .scope(|ui| {
            ui.spacing_mut().scroll.floating = false;
            egui::ScrollArea::both()
                .animated(false)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .id_salt(id.with("scroll"))
                .auto_shrink([false; 2])
                .max_width(content_width)
                .max_height(editor_height)
                .min_scrolled_height(if compact { 32. } else { 64. })
                .show(ui, |ui| {
                    ui.scope(|ui| {
                        ui.visuals_mut().selection.bg_fill = crate::theme::rgb(colors.selection);
                        ui.visuals_mut().selection.stroke.color =
                            crate::theme::rgb(colors.foreground);
                        ui.visuals_mut().widgets.active.fg_stroke.color =
                            crate::theme::rgb(colors.cursor);
                        ui.visuals_mut().text_cursor.blink = false;
                        ui.visuals_mut().text_cursor.preview = false;
                        ui.visuals_mut().text_cursor.stroke.color =
                            crate::theme::rgb(colors.cursor);
                        let document_left = ui.cursor().left();
                        ui.horizontal_top(|ui| {
                            if tools.line_numbers {
                                let count = text.split('\n').count();
                                let digits = count.to_string().len();
                                let numbers = (1..=count)
                                    .map(|i| format!("{i:>digits$}"))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                egui::Frame::NONE
                                    .fill(ui.visuals().faint_bg_color)
                                    .inner_margin(egui::Margin::symmetric(6, 4))
                                    .show(ui, |ui| {
                                        ui.add(egui::Label::new(
                                            egui::RichText::new(numbers)
                                                .font(egui::FontId::monospace(font_size))
                                                .color(crate::theme::rgb(colors.syntax.comment)),
                                        ));
                                    });
                            }
                            let selection_for_contrast = tools.selection.clone();
                            let mut layouter =
                                |ui: &egui::Ui, value: &dyn egui::TextBuffer, width: f32| {
                                    let value = value.as_str();
                                let mut job = if value == before {
                                    let mut job = cached.clone();
                                    ensure_selection_contrast(
                                        &mut job,
                                        &selection_for_contrast,
                                        ui.visuals().selection.bg_fill,
                                    );
                                    job
                                } else {
                                    retarget_layout(
                                        &cached,
                                        value,
                                        crate::theme::rgb(colors.foreground),
                                        font_size,
                                    )
                                };
                                job.wrap.max_width = if wrap { width } else { f32::INFINITY };
                                ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
                            };
                            let output = ui
                                .add_enabled_ui(interactive, |ui| {
                                    if editable {
                                        egui::TextEdit::multiline(text)
                                            .id(id)
                                            .code_editor()
                                            .font(egui::FontId::monospace(font_size))
                                            .layouter(&mut layouter)
                                            .min_size(egui::vec2(0., (editor_height - 8.).max(16.)))
                                            .desired_rows(1)
                                            .desired_width(ui.available_width().max(40.0))
                                            .show(ui)
                                    } else {
                                        let mut readonly_text: &str = text.as_str();
                                        egui::TextEdit::multiline(&mut readonly_text)
                                            .id(id)
                                            .code_editor()
                                            .font(egui::FontId::monospace(font_size))
                                            .layouter(&mut layouter)
                                            .min_size(egui::vec2(0., (editor_height - 8.).max(16.)))
                                            .desired_rows(1)
                                            .desired_width(ui.available_width().max(40.0))
                                            .show(ui)
                                    }
                                })
                                .inner;
                            output.response.context_menu(|ui| {
                                crate::ui_widgets::configure_singleline_menu(ui);
                                for (key, shortcut, requires_edit, cmd) in [
                                    ("msg.1ea87aea0a4f1c25", "Ctrl+X", true, egui::ViewportCommand::RequestCut),
                                    ("msg.1ecddf40bfeb28ab", "Ctrl+C", false, egui::ViewportCommand::RequestCopy),
                                    ("msg.ec79f4d0c884351f", "Ctrl+V", true, egui::ViewportCommand::RequestPaste),
                                ] {
                                    if ui
                                        .add_enabled(
                                            if requires_edit { editable } else { interactive },
                                            egui::Button::new(crate::i18n::text(key))
                                                .shortcut_text(shortcut),
                                        )
                                        .clicked()
                                    {
                                        ui.close();
                                        output.response.request_focus();
                                        ui.ctx().send_viewport_cmd(cmd);
                                    }
                                }
                                ui.separator();
                                if ui
                                    .add_enabled(
                                        interactive,
                                        egui::Button::new(crate::i18n::text("msg.694df0097fdefe5a"))
                                            .shortcut_text("Ctrl+A"),
                                    )
                                    .clicked()
                                {
                                    ui.close();
                                    output.response.request_focus();
                                    if let Some(mut state) =
                                        egui::TextEdit::load_state(ui.ctx(), output.response.id)
                                    {
                                        state.cursor.set_char_range(Some(
                                            egui::text::CCursorRange::two(
                                                egui::text::CCursor::new(0),
                                                egui::text::CCursor::new(text.chars().count()),
                                            ),
                                        ));
                                        state.store(ui.ctx(), output.response.id);
                                    }
                                }
                                if comment_prefix_str.is_some() {
                                    ui.separator();
                                    if ui
                                        .add_enabled(
                                            editable,
                                            egui::Button::new(crate::i18n::text(
                                                "msg.58caf49efa3f485c",
                                            ))
                                            .shortcut_text("Ctrl+/"),
                                        )
                                        .clicked()
                                    {
                                        ui.close();
                                        output.response.request_focus();
                                        context_toggle_comment = true;
                                    }
                                }
                            });
                            if let Some(edge) = document_edge {
                                let y = if edge == egui::Align::TOP {
                                    output.response.rect.top()
                                } else {
                                    output.response.rect.bottom()
                                };
                                let target = egui::Rect::from_min_size(
                                    egui::pos2(document_left, y),
                                    egui::Vec2::ZERO,
                                );
                                ui.scroll_to_rect(target, Some(edge));
                            } else if scroll_to_selection {
                                if let Some(cursor) = output
                                    .cursor_range
                                    .or_else(|| output.state.cursor.char_range())
                                {
                                    let primary = output
                                        .galley
                                        .pos_from_cursor(cursor.primary)
                                        .translate(output.galley_pos.to_vec2());
                                    let secondary = output
                                        .galley
                                        .pos_from_cursor(cursor.secondary)
                                        .translate(output.galley_pos.to_vec2());
                                    let match_rect = primary.union(secondary);
                                    if !ui.clip_rect().contains_rect(match_rect) {
                                        ui.scroll_to_rect(
                                            match_rect.expand(4.),
                                            Some(egui::Align::Center),
                                        );
                                    } else {
                                        ui.scroll_to_rect(match_rect.expand(2.), None);
                                    }
                                }
                            }
                            output
                        })
                        .inner
                    })
                    .inner
                })
        })
        .inner;
    ui.ctx()
        .data_mut(|data| data.insert_temp(id.with("editor-viewport"), editor_scroll.inner_rect));
    if let Some(cursor) = editor_scroll.inner.cursor_range {
        let start = cursor.primary.index.0.min(cursor.secondary.index.0);
        let end = cursor.primary.index.0.max(cursor.secondary.index.0);
        tools.selection = byte_at(text, start)..byte_at(text, end);
    }
    if context_toggle_comment {
        if let Some(prefix) = comment_prefix_str {
            if editable {
                apply_toggle_comments(text, tools, prefix);
            }
        }
    }
    if tools.search_open {
        let viewport = editor_scroll.inner_rect;
        let max_bubble_w = (viewport.width() - 16.0).clamp(240.0, 620.0);
        let bubble_w = if tools.search_bubble_size.x > 40.0 {
            tools.search_bubble_size.x.min(max_bubble_w)
        } else {
            max_bubble_w.min(540.0)
        };
        let bubble_h = if tools.search_bubble_size.y > 20.0 {
            tools.search_bubble_size.y
        } else {
            88.0
        };
        let base_pos = egui::pos2(
            (viewport.right() - bubble_w - 8.0).max(viewport.left() + 4.0),
            viewport.top() + 8.0,
        );
        let screen = ui.ctx().content_rect();
        let min_x = screen.left() + 4.0;
        let max_x = (screen.right() - bubble_w - 4.0).max(min_x);
        let min_y = screen.top() + 4.0;
        let max_y = (screen.bottom() - bubble_h - 4.0).max(min_y);
        let pos = egui::pos2(
            (base_pos.x + tools.search_offset.x).clamp(min_x, max_x),
            (base_pos.y + tools.search_offset.y).clamp(min_y, max_y),
        );
        let mut bubble_mutated = false;
        let mut bubble_keep_find_focus = false;
        let mut bubble_close = false;
        let drag_id = id.with("find-replace-drag");
        let prev_rect_id = id.with("find-replace-rect");
        let prev_rect = ui.ctx().data(|d| d.get_temp::<egui::Rect>(prev_rect_id));
        egui::Area::new(id.with("find-replace-bubble"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .interactable(true)
            .show(ui.ctx(), |ui| {
                if let Some(bg_rect) = prev_rect {
                    let drag = ui.interact(bg_rect, drag_id, egui::Sense::click_and_drag());
                    if drag.double_clicked() {
                        tools.search_offset = egui::Vec2::ZERO;
                        ui.ctx().request_repaint();
                    } else if drag.dragged() {
                        tools.search_offset += drag.drag_delta();
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                        ui.ctx().request_repaint();
                    } else if drag.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                    }
                }
                let frame_resp = egui::Frame::popup(ui.style())
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(max_bubble_w - 20.0);
                        let row_width = (max_bubble_w - 20.0).max(200.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.set_max_width(row_width);
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            let find_width = field_width(row_width, find_tail).clamp(96.0, 260.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(search_label_width, ui.spacing().interact_size.y),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(search_label_width);
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.d8e089117c701780"),
                                    );
                                },
                            );
                            let find_input = ui
                                .add_enabled_ui(interactive, |ui| {
                                    crate::ui_widgets::pasteable_singleline_with_id(
                                        ui,
                                        id.with("find"),
                                        egui::TextEdit::singleline(&mut tools.find)
                                            .desired_width(find_width)
                                            .return_key(None),
                                    )
                                })
                                .inner;
                            if std::mem::take(&mut tools.focus_find) {
                                find_input.request_focus();
                            }
                            let find_paste_bubble_id = id.with("find-paste-bubble");
                            let mut opened_find_paste_this_frame = false;
                            if find_input.double_clicked_by(egui::PointerButton::Primary) {
                                let pos = ui
                                    .ctx()
                                    .pointer_latest_pos()
                                    .unwrap_or_else(|| find_input.rect.center());
                                ui.ctx().data_mut(|d| d.insert_temp(find_paste_bubble_id, pos));
                                opened_find_paste_this_frame = true;
                            }
                            if let Some(bubble_pos) =
                                ui.ctx().data(|d| d.get_temp::<egui::Pos2>(find_paste_bubble_id))
                            {
                                let paste_label = crate::i18n::text("msg.051272a3fc9579ce");
                                let screen = ui.ctx().content_rect();
                                let est = egui::vec2(170.0, 32.0);
                                let bpos =
                                    crate::ui_widgets::cursor_toast_position(bubble_pos, est, screen);
                                let mut dismiss =
                                    ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
                                let area_resp = egui::Area::new(id.with("find-paste-bubble-area"))
                                    .order(egui::Order::Tooltip)
                                    .fixed_pos(bpos)
                                    .show(ui.ctx(), |ui| {
                                        egui::Frame::popup(ui.style())
                                            .inner_margin(egui::Margin::same(6))
                                            .show(ui, |ui| {
                                                if ui.button(paste_label).clicked() {
                                                    find_input.request_focus();
                                                    ui.ctx().send_viewport_cmd(
                                                        egui::ViewportCommand::RequestPaste,
                                                    );
                                                    dismiss = true;
                                                }
                                            });
                                    });
                                if !opened_find_paste_this_frame
                                    && ui.ctx().input(|i| {
                                        i.pointer.any_pressed()
                                            && i.pointer.press_origin().is_some_and(|p| {
                                                !area_resp.response.rect.contains(p)
                                            })
                                    })
                                {
                                    dismiss = true;
                                }
                                if dismiss {
                                    ui.ctx()
                                        .data_mut(|d| d.remove::<egui::Pos2>(find_paste_bubble_id));
                                }
                            }
                            let paste_h = ui.spacing().interact_size.y;
                            if crate::ui_widgets::sized_icon_button(
                                ui,
                                crate::ui_widgets::Icon::Paste,
                                crate::i18n::text("msg.051272a3fc9579ce"),
                                false,
                                interactive,
                                paste_h,
                                0.0,
                            )
                            .clicked()
                            {
                                find_input.request_focus();
                                ui.ctx()
                                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                            }
                            if find_input.changed() {
                                tools.reset_replace_progress();
                                if !tools.find.is_empty() {
                                    tools.ensure_search_cache(text);
                                    let found = {
                                        let matches = tools
                                            .search_cache
                                            .as_ref()
                                            .map_or(&[][..], |cache| cache.matches.as_slice());
                                        if !matches.contains(&tools.selection) {
                                            matches
                                                .iter()
                                                .find(|r| r.start >= tools.selection.start)
                                                .or_else(|| matches.first())
                                                .cloned()
                                        } else {
                                            None
                                        }
                                    };
                                    if let Some(found) = found {
                                        tools.pending_selection = Some(found.clone());
                                        tools.selection = found;
                                        bubble_mutated = true;
                                    }
                                }
                                bubble_keep_find_focus = true;
                            }
                            
                            tools.ensure_search_cache(text);
                            let (above_count, below_count, total_matches) = {
                                let current_matches = tools
                                    .search_cache
                                    .as_ref()
                                    .map_or(&[][..], |cache| cache.matches.as_slice());
                                let (above, below) = tools.directional_counts(current_matches);
                                (above, below, current_matches.len())
                            };
                            let dir_label = |arrow: &str, n: usize| -> String {
                                if n == 0 {
                                    arrow.to_owned()
                                } else if n > 99 {
                                    format!("{arrow} 99+")
                                } else {
                                    format!("{arrow} {n}")
                                }
                            };
                            let can_wrap_nav = interactive && total_matches > 0;
                            let prev_text = dir_label("↑", above_count);
                            let find_prev = ui
                                .add_enabled(
                                    can_wrap_nav && (above_count > 0 || total_matches > 1),
                                    if above_count > 0 {
                                        crate::ui_widgets::primary_button(ui, &prev_text)
                                            .min_size(egui::vec2(36.0, paste_h))
                                    } else {
                                        egui::Button::new(prev_text)
                                            .min_size(egui::vec2(36.0, paste_h))
                                    },
                                )
                                .on_hover_text(crate::i18n::text("msg.0f8d28be6789178e"));
                            if find_prev.clicked() {
                                tools.navigate_wrap(text, true, true);
                                bubble_mutated = true;
                            }
                            let next_text = dir_label("↓", below_count);
                            let find_next = ui
                                .add_enabled(
                                    can_wrap_nav && (below_count > 0 || total_matches > 1),
                                    if below_count > 0 {
                                        crate::ui_widgets::primary_button(ui, &next_text)
                                            .min_size(egui::vec2(36.0, paste_h))
                                    } else {
                                        egui::Button::new(next_text)
                                            .min_size(egui::vec2(36.0, paste_h))
                                    },
                                )
                                .on_hover_text(crate::i18n::text("msg.74d0adde062f3ecf"));
                            
                            if find_next.clicked() {
                                tools.navigate_wrap(text, false, true);
                                bubble_mutated = true;
                            }
                            let _ = count_width;
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let close_search = crate::ui_widgets::icon_button(
                                        ui,
                                        crate::ui_widgets::Icon::Close,
                                        crate::i18n::text("msg.9c3cae5b8eebb90b"),
                                        false,
                                        true,
                                    );
                                    
                                    if close_search.clicked()
                                        || (interactive
                                            && ui.input_mut(|input| {
                                                input.consume_key(
                                                    egui::Modifiers::CTRL | egui::Modifiers::ALT,
                                                    egui::Key::F,
                                                )
                                            }))
                                    {
                                        bubble_close = true;
                                    }
                                },
                            );
                        });
                        ui.horizontal(|ui| {
                            if ui
                                .checkbox(
                                    &mut tools.case_sensitive,
                                    crate::i18n::text("msg.cd72c01edcedd108"),
                                )
                                .changed()
                            {
                                tools.reset_replace_progress();
                                bubble_mutated = true;
                            }
                            if ui
                                .checkbox(
                                    &mut tools.whole_word,
                                    crate::i18n::text("msg.ce78a90dcd951aeb"),
                                )
                                .changed()
                            {
                                tools.reset_replace_progress();
                                bubble_mutated = true;
                            }
                            let regex = ui
                                .checkbox(
                                    &mut tools.regex,
                                    crate::i18n::text("msg.446f6b10082e584c"),
                                )
                                .on_hover_text(crate::i18n::text("msg.c1320ab42a370499"));
                            if regex.changed() {
                                tools.reset_replace_progress();
                                bubble_mutated = true;
                            }
                            
                            let match_status = if tools.replace_total > 0 {
                                if tools.replace_done < tools.replace_total {
                                    crate::tr_format!(
                                        "msg.6b86e5720f6451cc",
                                        done = tools.replace_done,
                                        total = tools.replace_total
                                    )
                                } else {
                                    crate::tr_format!(
                                        "msg.6a441be043509be2",
                                        total = tools.replace_total
                                    )
                                }
                            } else {
                                let count = tools.matches(text).len();
                                crate::tr_format!(
                                    "msg.1ca6ebdfd47d65b3",
                                    count,
                                    suffix = if count == MATCH_LIMIT { "+" } else { "" }
                                )
                            };
                            if !match_status.is_empty() {
                                let status_color = if tools.replace_total > 0 {
                                    egui::Color32::from_rgb(122, 224, 152)
                                } else {
                                    ui.visuals().weak_text_color()
                                };
                                let status_w = ui
                                    .painter()
                                    .layout_no_wrap(
                                        match_status.clone(),
                                        egui::FontId::proportional(11.5),
                                        status_color,
                                    )
                                    .size()
                                    .x;
                                if ui.available_width() >= status_w + 8.0 {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new(&match_status)
                                                    .size(11.5)
                                                    .color(status_color),
                                            );
                                        },
                                    );
                                } else {
                                    ui.add_space(6.0);
                                    ui.label(
                                        egui::RichText::new(&match_status)
                                            .size(11.5)
                                            .color(status_color),
                                    );
                                }
                            }
                        });
                        if tools.regex && !tools.find.is_empty() {
                            if let Some(error) = tools.regex_error(text) {
                                crate::ui_widgets::error_notification(
                                    ui,
                                    crate::tr_format!("msg.b5f0a9af7256cab6", error = error),
                                );
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.set_max_width(row_width);
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            let replacement_width =
                                field_width(row_width, replace_tail).clamp(96.0, 260.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(search_label_width, ui.spacing().interact_size.y),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(search_label_width);
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.0ec0213c15d24d1b"),
                                    );
                                },
                            );
                            let replace_enter = editable
                                && !tools.find.is_empty()
                                && ui.memory(|m| m.has_focus(id.with("replacement")))
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                                });
                            let replacement_input = ui
                                .add_enabled_ui(editable, |ui| {
                                    crate::ui_widgets::pasteable_singleline_with_id(
                                        ui,
                                        id.with("replacement"),
                                        egui::TextEdit::singleline(&mut tools.replacement)
                                            .desired_width(replacement_width)
                                            .return_key(None),
                                    )
                                })
                                .inner;
                            
                            let has_query = !tools.find.is_empty();
                            let replace_clicked = ui
                                .add_enabled(
                                    editable && has_query,
                                    egui::Button::new(crate::i18n::text("msg.c20163fda1931290")),
                                )
                                .clicked();
                            if editable && has_query && (replace_clicked || replace_enter) {
                                let before_count = tools.matches(text).len();
                                if tools.replace_total == 0 && before_count > 0 {
                                    tools.replace_total = before_count;
                                    tools.replace_done = 0;
                                }
                                match tools.replace_matches(text, false) {
                                    Ok((value, count)) => {
                                        if count > 0 {
                                            let new_end = (tools.selection.end as isize
                                                + value.len() as isize
                                                - text.len() as isize)
                                                .max(tools.selection.start as isize)
                                                as usize;
                                            tools.change(text, value);
                                            let end = floor_char_boundary(text, new_end);
                                            tools.selection = end..end;
                                            tools.pending_selection = Some(end..end);
                                            tools.replace_done =
                                                tools.replace_done.saturating_add(count);
                                            if tools.replace_done > tools.replace_total {
                                                tools.replace_total = tools.replace_done;
                                            }
                                        }
                                        tools.navigate(text, false);
                                        bubble_mutated = true;
                                        if replace_enter {
                                            replacement_input.request_focus();
                                        }
                                    }
                                    Err(error) => tools.status = error,
                                }
                            }
                            let replace_all_key = editable
                                && ui.memory(|m| {
                                    m.has_focus(id.with("find"))
                                        || m.has_focus(id.with("replacement"))
                                })
                                && ui.input_mut(|i| {
                                    i.consume_key(
                                        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
                                        egui::Key::Enter,
                                    )
                                });
                            let replace_all = ui
                                .add_enabled(
                                    editable && has_query,
                                    egui::Button::new(crate::i18n::text("msg.d3cf3aa773a3a05f")),
                                )
                                .on_hover_text(crate::i18n::text("msg.16bd54238967b080"));
                            
                            
                            if editable && has_query && (replace_all.clicked() || replace_all_key) {
                                match tools.replace_matches(text, true) {
                                    Ok((value, count)) => {
                                        tools.change(text, value);
                                        tools.selection = 0..0;
                                        tools.pending_selection = Some(0..0);
                                        tools.replace_done =
                                            tools.replace_done.saturating_add(count);
                                        tools.replace_total = tools.replace_done;
                                        tools.status = ToolStatus::Replacements(count);
                                        bubble_mutated = true;
                                    }
                                    Err(error) => tools.status = error,
                                }
                            }
                        });
                    });
                let rect = frame_resp.response.rect;
                tools.search_bubble_size = rect.size();
                ui.ctx().data_mut(|d| d.insert_temp(prev_rect_id, rect));
            });
        if bubble_close {
            tools.close_search();
            ui.ctx()
                .data_mut(|d| d.remove::<egui::Pos2>(id.with("find-paste-bubble")));
            ui.ctx().request_repaint();
        }
        if bubble_keep_find_focus {
            ui.memory_mut(|m| m.request_focus(id.with("find")));
        }
        if bubble_mutated {
            ui.ctx().request_repaint();
        }
    }
    let find_or_goto_focused_after = ui.memory(|m| {
        m.has_focus(id.with("find"))
            || m.has_focus(id.with("replacement"))
            || m.has_focus(id.with("goto"))
    });
    let suppress_escape_id = egui::Id::unique(("suppress-escape-close", ui.ctx().viewport_id()));
    ui.ctx().data_mut(|d| {
        d.insert_temp(
            suppress_escape_id,
            tools.search_open || find_or_goto_focused_after || goto_focus_requested,
        )
    });
    let mut response = editor_scroll.inner.response.response;
    if refocus_editor {
        response.request_focus();
    }
    if response.changed() {
        tools.remember(&before, before_selection);
        tools.last = Some(text.clone());
        tools.text_revision = tools.text_revision.wrapping_add(1);
        tools.status = ToolStatus::Empty;
    } else if tools.text_revision != initial_revision {
        response.mark_changed();
    }
    response
}


