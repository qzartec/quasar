use anyhow::{Context, Result};
use eframe::egui::{self, Color32};
use regex::{Regex, RegexBuilder, RegexSet, RegexSetBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

pub const CONFIG_FILE: &str = "terminal-highlights.json";
pub const MAX_LINE_BYTES: usize = 4096;
pub const REGEX_SIZE_LIMIT: usize = 256 * 1024;
pub const MAX_CACHE_ENTRIES: usize = 256;

pub struct Span {
    pub start: u16,
    pub end: u16,
    pub color: Color32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start: u16,
    pub end: u16,
    pub fg: Color32,
    pub bg: Option<Color32>,
    pub bold: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PresetFlags {
    pub errors: bool,
    pub warnings: bool,
    pub success: bool,
    pub network: bool,
    pub urls_paths: bool,
    pub http_timestamps: bool,
    #[serde(default)]
    pub cisco_ios: bool,
}

impl Default for PresetFlags {
    fn default() -> Self {
        Self {
            errors: true,
            warnings: true,
            success: true,
            network: true,
            urls_paths: true,
            http_timestamps: true,
            cisco_ios: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomRule {
    pub id: String,
    pub name: String,
    pub pattern: String,
    pub fg_hex: String,
    pub bg_hex: Option<String>,
    pub bold: bool,
    pub case_insensitive: bool,
    pub enabled: bool,
}

impl Default for CustomRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            pattern: String::new(),
            fg_hex: "#CEA9FF".to_owned(),
            bg_hex: None,
            bold: false,
            case_insensitive: true,
            enabled: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HighlightConfig {
    pub enabled: bool,
    pub presets: PresetFlags,
    pub custom_rules: Vec<CustomRule>,
}

impl Default for HighlightConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            presets: PresetFlags::default(),
            custom_rules: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HighlightPreset {
    Default,
    CiscoIos,
}

impl HighlightPreset {
    pub const BUILTIN_PRESETS: &'static [Self] = &[Self::Default, Self::CiscoIos];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => crate::i18n::text("msg.fd0560ebbf83d2d5"),
            Self::CiscoIos => "Syslog / CLI",
        }
    }

    pub fn is_active(self, config: &HighlightConfig) -> bool {
        match self {
            Self::Default => config.presets == HighlightConfig::default().presets,
            Self::CiscoIos => config.presets == HighlightConfig::cisco_ios_preset().presets,
        }
    }

    pub fn apply(self, config: &mut HighlightConfig) {
        let preset = match self {
            Self::Default => HighlightConfig::default(),
            Self::CiscoIos => HighlightConfig::cisco_ios_preset(),
        };
        config.enabled = preset.enabled;
        config.presets = preset.presets;
    }
}

impl HighlightConfig {
    pub fn cisco_ios_preset() -> Self {
        Self {
            enabled: true,
            presets: PresetFlags {
                cisco_ios: true,
                ..PresetFlags::default()
            },
            custom_rules: Vec::new(),
        }
    }

    pub fn load() -> Self {
        crate::storage::load::<Self>(CONFIG_FILE).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        crate::storage::save(CONFIG_FILE, self)
    }

    pub fn revision(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.enabled.hash(&mut hasher);
        self.presets.errors.hash(&mut hasher);
        self.presets.warnings.hash(&mut hasher);
        self.presets.success.hash(&mut hasher);
        self.presets.network.hash(&mut hasher);
        self.presets.urls_paths.hash(&mut hasher);
        self.presets.http_timestamps.hash(&mut hasher);
        self.presets.cisco_ios.hash(&mut hasher);
        for rule in &self.custom_rules {
            rule.id.hash(&mut hasher);
            rule.name.hash(&mut hasher);
            rule.pattern.hash(&mut hasher);
            rule.fg_hex.hash(&mut hasher);
            rule.bg_hex.hash(&mut hasher);
            rule.bold.hash(&mut hasher);
            rule.case_insensitive.hash(&mut hasher);
            rule.enabled.hash(&mut hasher);
        }
        hasher.finish().max(1)
    }

    pub fn export_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self).with_context(|| {
            crate::i18n::text("msg.013b26832ebc0279").to_owned()
        })
    }

    pub fn import_json(json: &str) -> Result<Self> {
        let mut config: Self = serde_json::from_str(json).with_context(|| {
            crate::i18n::text("msg.5c758e6fa580a64a").to_owned()
        })?;
        for rule in &config.custom_rules {
            validate_pattern(&rule.pattern, rule.case_insensitive)?;
            if parse_hex_color(&rule.fg_hex).is_none() {
                anyhow::bail!(
                    "{}: {}",
                    crate::i18n::text("msg.c850c8d3f26f2e1e"),
                    rule.fg_hex
                );
            }
            if let Some(bg) = &rule.bg_hex {
                if !bg.trim().is_empty() && parse_hex_color(bg).is_none() {
                    anyhow::bail!(
                        "{}: {}",
                        crate::i18n::text("msg.fea465c3e76db81e"),
                        bg
                    );
                }
            }
        }
        let mut seen_ids = HashSet::with_capacity(config.custom_rules.len());
        for idx in 0..config.custom_rules.len() {
            let needs_id = {
                let id = config.custom_rules[idx].id.trim();
                id.is_empty() || !seen_ids.insert(id.to_owned())
            };
            if needs_id {
                let generated = next_rule_id(&config.custom_rules);
                seen_ids.insert(generated.clone());
                config.custom_rules[idx].id = generated;
            }
        }
        Ok(config)
    }
}

pub fn next_rule_id(existing: &[CustomRule]) -> String {
    static NEXT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let max_numeric = existing
        .iter()
        .filter_map(|rule| rule.id.strip_prefix("rule-")?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    loop {
        let seq = NEXT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let base = max_numeric.saturating_add(seq);
        let candidate = if nanos != 0 {
            format!("rule-{base}-{:08x}", (nanos as u32) ^ (seq as u32))
        } else {
            format!("rule-{base}")
        };
        if !existing.iter().any(|rule| rule.id == candidate) {
            return candidate;
        }
    }
}

pub fn validate_pattern(pattern: &str, case_insensitive: bool) -> Result<Regex> {
    if pattern.trim().is_empty() {
        anyhow::bail!(
            "{}",
            crate::i18n::text("msg.1c3d1a7f1e09e9fd")
        );
    }
    RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .with_context(|| {
            crate::i18n::text("msg.498588bd55dbd702").to_owned()
        })
}

pub fn parse_hex_color(hex: &str) -> Option<Color32> {
    let clean = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if clean.len() != 6 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&clean[0..2], 16).ok()?;
    let g = u8::from_str_radix(&clean[2..4], 16).ok()?;
    let b = u8::from_str_radix(&clean[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}



struct CompiledRule {
    regex: Regex,
    fg: Color32,
    bg: Option<Color32>,
    bold: bool,
    priority: u8,
}

pub struct CompiledHighlighter {
    revision: u64,
    enabled: bool,
    set: Option<RegexSet>,
    rules: Vec<CompiledRule>,
    cache: HashMap<(u64, u64), Vec<HighlightSpan>>,
    cache_hits: u64,
    cache_misses: u64,
    scratch_text: String,
    scratch_byte_to_col: Vec<u16>,
    scratch_default_mask: Vec<bool>,
}

impl Default for CompiledHighlighter {
    fn default() -> Self {
        Self::new(&HighlightConfig::default())
    }
}

impl CompiledHighlighter {
    pub fn new(config: &HighlightConfig) -> Self {
        let mut instance = Self {
            revision: 0,
            enabled: false,
            set: None,
            rules: Vec::new(),
            cache: HashMap::new(),
            cache_hits: 0,
            cache_misses: 0,
            scratch_text: String::new(),
            scratch_byte_to_col: Vec::new(),
            scratch_default_mask: Vec::new(),
        };
        instance.sync_config(config);
        instance
    }

    

    

    

    

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.scratch_text.clear();
        self.scratch_text.shrink_to_fit();
        self.scratch_byte_to_col.clear();
        self.scratch_byte_to_col.shrink_to_fit();
        self.scratch_default_mask.clear();
        self.scratch_default_mask.shrink_to_fit();
    }

    

    pub fn sync_config(&mut self, config: &HighlightConfig) {
        let rev = config.revision();
        if self.revision == rev {
            return;
        }
        self.revision = rev;
        self.enabled = config.enabled;
        self.cache.clear();
        self.rules.clear();
        self.set = None;

        if !config.enabled {
            return;
        }

        let mut patterns: Vec<String> = Vec::new();
        let mut compiled: Vec<CompiledRule> = Vec::new();

        for rule in &config.custom_rules {
            if !rule.enabled || rule.pattern.trim().is_empty() {
                continue;
            }
            let Some(fg) = parse_hex_color(&rule.fg_hex) else {
                continue;
            };
            let bg = rule
                .bg_hex
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .and_then(parse_hex_color);
            if let Ok(regex) = validate_pattern(&rule.pattern, rule.case_insensitive) {
                let set_pattern = if rule.case_insensitive {
                    format!("(?i:{})", rule.pattern)
                } else {
                    rule.pattern.clone()
                };
                patterns.push(set_pattern);
                compiled.push(CompiledRule {
                    regex,
                    fg,
                    bg,
                    bold: rule.bold,
                    priority: 0,
                });
            }
        }

        for (pattern, fg, bold) in builtin_presets(&config.presets) {
            if let Ok(regex) = RegexBuilder::new(pattern)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_SIZE_LIMIT)
                .build()
            {
                patterns.push(pattern.to_owned());
                compiled.push(CompiledRule {
                    regex,
                    fg,
                    bg: None,
                    bold,
                    priority: 1,
                });
            }
        }

        if patterns.is_empty() {
            return;
        }

        if let Ok(set) = RegexSetBuilder::new(&patterns)
            .size_limit(REGEX_SIZE_LIMIT * 4)
            .dfa_size_limit(REGEX_SIZE_LIMIT * 4)
            .build()
        {
            self.set = Some(set);
            self.rules = compiled;
        }
    }

    

    pub fn highlight_row(
        &mut self,
        screen: &vt100::Screen,
        row: u16,
        columns: u16,
    ) -> Vec<HighlightSpan> {
        if !self.enabled || self.set.is_none() || screen.alternate_screen() || columns == 0 {
            return Vec::new();
        }
        let cols_usize = usize::from(columns);
        self.scratch_text.clear();
        if self.scratch_text.capacity() < cols_usize {
            self.scratch_text.reserve(cols_usize - self.scratch_text.capacity());
        }
        self.scratch_byte_to_col.clear();
        if self.scratch_byte_to_col.capacity() < cols_usize {
            self.scratch_byte_to_col
                .reserve(cols_usize - self.scratch_byte_to_col.capacity());
        }
        self.scratch_default_mask.clear();
        if self.scratch_default_mask.capacity() < cols_usize {
            self.scratch_default_mask
                .reserve(cols_usize - self.scratch_default_mask.capacity());
        }

        for col in 0..columns {
            let Some(cell) = screen.cell(row, col) else {
                break;
            };
            let is_default = cell.fgcolor() == vt100::Color::Default
                && cell.bgcolor() == vt100::Color::Default
                && !cell.inverse();
            self.scratch_default_mask.push(is_default);
            if cell.is_wide_continuation() {
                continue;
            }
            let content = if cell.has_contents() {
                cell.contents()
            } else {
                " "
            };
            if self.scratch_text.len() + content.len() > MAX_LINE_BYTES {
                break;
            }
            let count = content.len();
            self.scratch_byte_to_col
                .resize(self.scratch_byte_to_col.len() + count, col);
            self.scratch_text.push_str(content);
        }

        let trimmed_len = self.scratch_text.trim_end_matches(' ').len();
        if trimmed_len == 0 {
            return Vec::new();
        }

        let key = {
            let slice = &self.scratch_text[..trimmed_len];
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            slice.hash(&mut hasher);
            self.scratch_default_mask.hash(&mut hasher);
            (hasher.finish(), self.revision)
        };

        if let Some(cached) = self.cache.get(&key) {
            self.cache_hits = self.cache_hits.saturating_add(1);
            return cached.clone();
        }
        self.cache_misses = self.cache_misses.saturating_add(1);

        let raw_spans = Self::compute_spans_with_rules(
            self.set.as_ref(),
            &self.rules,
            &self.scratch_text[..trimmed_len],
            Some(&self.scratch_byte_to_col),
        );
        if raw_spans.is_empty() {
            if self.cache.len() >= MAX_CACHE_ENTRIES {
                self.cache.clear();
            }
            self.cache.insert(key, Vec::new());
            return Vec::new();
        }
        let mut filtered = Vec::with_capacity(raw_spans.len());
        for span in raw_spans {
            let start = span.start.min(columns);
            let end = span.end.min(columns);
            let mut seg_start: Option<u16> = None;
            for col in start..end {
                let allowed = self
                    .scratch_default_mask
                    .get(usize::from(col))
                    .copied()
                    .unwrap_or(false);
                if allowed {
                    if seg_start.is_none() {
                        seg_start = Some(col);
                    }
                } else if let Some(s) = seg_start.take() {
                    filtered.push(HighlightSpan {
                        start: s,
                        end: col,
                        fg: span.fg,
                        bg: span.bg,
                        bold: span.bold,
                    });
                }
            }
            if let Some(s) = seg_start {
                filtered.push(HighlightSpan {
                    start: s,
                    end,
                    fg: span.fg,
                    bg: span.bg,
                    bold: span.bold,
                });
            }
        }

        if self.cache.len() >= MAX_CACHE_ENTRIES {
            self.cache.clear();
        }
        self.cache.insert(key, filtered.clone());
        filtered
    }

    fn compute_spans_with_rules(
        set: Option<&RegexSet>,
        rules: &[CompiledRule],
        text: &str,
        byte_to_col: Option<&[u16]>,
    ) -> Vec<HighlightSpan> {
        let Some(set) = set else {
            return Vec::new();
        };
        let matches = set.matches(text);
        if !matches.matched_any() {
            return Vec::new();
        }

        let char_cols: Vec<u16> = if byte_to_col.is_none() {
            let mut map = Vec::with_capacity(text.len());
            for (idx, ch) in text.chars().enumerate() {
                let col = u16::try_from(idx).unwrap_or(u16::MAX);
                for _ in 0..ch.len_utf8() {
                    map.push(col);
                }
            }
            map
        } else {
            Vec::new()
        };
        let col_map = byte_to_col.unwrap_or(&char_cols);

        let mut candidates: Vec<(u8, usize, HighlightSpan)> = Vec::new();
        for rule_idx in matches.iter() {
            let Some(rule) = rules.get(rule_idx) else {
                continue;
            };
            for m in rule.regex.find_iter(text) {
                if m.start() >= m.end() {
                    continue;
                }
                let Some(&start_col) = col_map.get(m.start()) else {
                    continue;
                };
                let Some(&last_col) = col_map.get(m.end().saturating_sub(1)) else {
                    continue;
                };
                let end_col = last_col.saturating_add(1);
                if start_col >= end_col {
                    continue;
                }
                candidates.push((
                    rule.priority,
                    rule_idx,
                    HighlightSpan {
                        start: start_col,
                        end: end_col,
                        fg: rule.fg,
                        bg: rule.bg,
                        bold: rule.bold,
                    },
                ));
            }
        }

        candidates.sort_by_key(|(priority, rule_idx, span)| (*priority, *rule_idx, span.start));

        let mut accepted: Vec<HighlightSpan> = Vec::new();
        for (_, _, span) in candidates {
            if !accepted
                .iter()
                .any(|existing| span.start < existing.end && span.end > existing.start)
            {
                accepted.push(span);
            }
        }
        accepted.sort_by_key(|span| span.start);
        accepted
    }
}

fn builtin_presets(flags: &PresetFlags) -> Vec<(&'static str, Color32, bool)> {
    let mut rules = Vec::new();
    if flags.cisco_ios {
        rules.push((
            r"%[A-Z][A-Z0-9_]*-[0-3]-[A-Z0-9_]+",
            Color32::from_rgb(255, 126, 144),
            true,
        ));
        rules.push((
            r"%[A-Z][A-Z0-9_]*-4-[A-Z0-9_]+",
            Color32::from_rgb(255, 208, 126),
            true,
        ));
        rules.push((
            r"%[A-Z][A-Z0-9_]*-[5-7]-[A-Z0-9_]+",
            Color32::from_rgb(130, 196, 255),
            false,
        ));
        rules.push((
            r"(?i)\badministratively\s+down\b",
            Color32::from_rgb(255, 126, 144),
            true,
        ));
        rules.push((
            r"(?i)\b(?:error|fail|failed|failure|err-disabled)\b",
            Color32::from_rgb(255, 126, 144),
            true,
        ));
        rules.push((
            r"(?i)\bdown\b",
            Color32::from_rgb(255, 168, 126),
            false,
        ));
        rules.push((
            r"(?i)\bup\b",
            Color32::from_rgb(139, 232, 182),
            false,
        ));
        rules.push((
            r"\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?:/(?:3[0-2]|[12]?\d))?\b",
            Color32::from_rgb(137, 208, 255),
            false,
        ));
    }
    if flags.errors {
        rules.push((
            r"(?i)\b(?:error|fatal|failed|failure|panic|critical|exception|dead|ошибка|сбой|критично)\b",
            Color32::from_rgb(255, 126, 144),
            true,
        ));
    }
    if flags.warnings {
        rules.push((
            r"(?i)\b(?:warn|warning|exited|deprecated|предупреждение)\b",
            Color32::from_rgb(255, 208, 126),
            false,
        ));
    }
    if flags.success {
        rules.push((
            r"(?i)\b(?:ok|success|passed|ready|успешно|готово)\b",
            Color32::from_rgb(139, 232, 182),
            false,
        ));
    }
    if flags.urls_paths {
        rules.push((
            r#"(?:https?|sftp|ssh|ftp)://[^\s<>'"]+"#,
            Color32::from_rgb(130, 196, 255),
            false,
        ));
        rules.push((
            r#"(?:^|[\s(=])(/(?:[A-Za-z0-9._-]+/)+[A-Za-z0-9._-]*|[A-Za-z]:\\(?:[^\s<>:"|?*\\]+\\)*[^\s<>:"|?*\\]+)"#,
            Color32::from_rgb(164, 214, 230),
            false,
        ));
    }
    if flags.network {
        rules.push((
            r"\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)\b",
            Color32::from_rgb(137, 208, 255),
            false,
        ));
        rules.push((
            r"\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b",
            Color32::from_rgb(137, 208, 255),
            false,
        ));
        rules.push((
            r"(?i)\b(?:[0-9a-f]{1,4}:){2,7}[0-9a-f]{0,4}\b|\b(?:[0-9a-f]{1,4}:)*::(?:[0-9a-f]{1,4}:)*[0-9a-f]{1,4}\b",
            Color32::from_rgb(137, 208, 255),
            false,
        ));
    }
    if flags.http_timestamps {
        rules.push((
            r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\b",
            Color32::from_rgb(168, 182, 196),
            false,
        ));
        rules.push((
            r"\bHTTP/\d(?:\.\d)?\s+[1-5]\d{2}\b",
            Color32::from_rgb(198, 174, 255),
            false,
        ));
    }
    rules
}





#[derive(Clone, Default)]
pub struct RulesEditorState {
    pub draft_name: String,
    pub draft_pattern: String,
    pub draft_fg_hex: String,
    pub draft_bg_hex: String,
    pub draft_bold: bool,
    pub draft_case_insensitive: bool,
    pub error: Option<String>,
    pub pending_delete: Option<(usize, String)>,
}

impl RulesEditorState {
    pub fn new() -> Self {
        Self {
            draft_fg_hex: "#CEA9FF".to_owned(),
            draft_case_insensitive: true,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RulesEditorLabels<'a> {
    pub enable: &'a str,
    pub preset_errors: &'a str,
    pub preset_warnings: &'a str,
    pub preset_success: &'a str,
    pub preset_network: &'a str,
    pub preset_urls_paths: &'a str,
    pub preset_http_timestamps: &'a str,
    pub rule_name: &'a str,
    pub rule_pattern: &'a str,
    pub rule_fg: &'a str,
    pub rule_bg: &'a str,
    pub rule_bold: &'a str,
    pub rule_case_insensitive: &'a str,
    pub add_rule: &'a str,
    pub delete_rule: &'a str,
}

fn measure_labels_width(ui: &egui::Ui, labels: &[&str]) -> f32 {
    let font_id = egui::TextStyle::Body.resolve(ui.style());
    ui.ctx().fonts_mut(|fonts| {
        labels
            .iter()
            .map(|label| {
                fonts
                    .layout_no_wrap((*label).to_owned(), font_id.clone(), egui::Color32::WHITE)
                    .size()
                    .x
            })
            .fold(0.0_f32, f32::max)
    })
}

fn draw_color_swatch(ui: &mut egui::Ui, hex: &str) {
    if let Some(color) = parse_hex_color(hex) {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(14.0_f32, 14.0_f32), egui::Sense::hover());
        ui.painter().rect_filled(rect, 3.0_f32, color);
    }
}

pub fn show_rules_editor(
    ui: &mut egui::Ui,
    config: &mut HighlightConfig,
    state: &mut RulesEditorState,
    labels: &RulesEditorLabels<'_>,
) -> bool {
    let mut changed = false;
    if ui.checkbox(&mut config.enabled, labels.enable).changed() {
        changed = true;
    }
    ui.add_enabled_ui(config.enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            for &preset in HighlightPreset::BUILTIN_PRESETS {
                if ui
                    .selectable_label(preset.is_active(config), preset.label())
                    .clicked()
                {
                    preset.apply(config);
                    changed = true;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .checkbox(&mut config.presets.errors, labels.preset_errors)
                .changed();
            changed |= ui
                .checkbox(&mut config.presets.warnings, labels.preset_warnings)
                .changed();
            changed |= ui
                .checkbox(&mut config.presets.success, labels.preset_success)
                .changed();
            changed |= ui
                .checkbox(&mut config.presets.network, labels.preset_network)
                .changed();
            changed |= ui
                .checkbox(&mut config.presets.urls_paths, labels.preset_urls_paths)
                .changed();
            changed |= ui
                .checkbox(
                    &mut config.presets.http_timestamps,
                    labels.preset_http_timestamps,
                )
                .changed();
            changed |= ui
                .checkbox(&mut config.presets.cisco_ios, "Syslog / CLI")
                .changed();
        });

        if let Some((pending_idx, pending_id)) = &state.pending_delete {
            let still_matches = config
                .custom_rules
                .get(*pending_idx)
                .is_some_and(|rule| rule.id == *pending_id);
            if !still_matches {
                state.pending_delete = None;
            }
        }

        ui.separator();
        let delete_label = if labels.delete_rule.is_empty() {
            crate::i18n::text("msg.be99b13612015a48")
        } else {
            labels.delete_rule
        };
        let confirm_delete_label = crate::i18n::text("msg.3dcf283647dce679");
        let cancel_delete_label = crate::i18n::text("msg.8fbe9b75cbdfbfa6");
        let mut remove_idx: Option<usize> = None;
        for (idx, rule) in config.custom_rules.iter_mut().enumerate() {
            let confirming = state
                .pending_delete
                .as_ref()
                .is_some_and(|(p_idx, p_id)| *p_idx == idx && *p_id == rule.id);
            ui.horizontal_wrapped(|ui| {
                changed |= ui.checkbox(&mut rule.enabled, "").changed();
                if let Some(color) = parse_hex_color(&rule.fg_hex) {
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(12.0_f32, 12.0_f32),
                        egui::Sense::hover(),
                    );
                    ui.painter().rect_filled(rect, 2.0_f32, color);
                }
                ui.label(&rule.name);
                ui.monospace(&rule.pattern);
                if confirming {
                    if ui.small_button(confirm_delete_label).clicked() {
                        remove_idx = Some(idx);
                        state.pending_delete = None;
                    }
                    if ui.small_button(cancel_delete_label).clicked() {
                        state.pending_delete = None;
                    }
                } else if ui.small_button(delete_label).clicked() {
                    state.pending_delete = Some((idx, rule.id.clone()));
                }
            });
        }
        if let Some(idx) = remove_idx {
            config.custom_rules.remove(idx);
            changed = true;
        }

        ui.separator();
        let full_caption_width =
            measure_labels_width(ui, &[labels.rule_name, labels.rule_pattern]);
        let color_caption_width =
            measure_labels_width(ui, &[labels.rule_fg, labels.rule_bg]);
        let shared_caption_width = full_caption_width.max(color_caption_width);

        crate::ui_widgets::connection_field_with_width(
            ui,
            labels.rule_name,
            shared_caption_width,
            |ui| {
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut state.draft_name)
                        .desired_width(f32::INFINITY),
                );
            },
        );
        crate::ui_widgets::connection_field_with_width(
            ui,
            labels.rule_pattern,
            shared_caption_width,
            |ui| {
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut state.draft_pattern)
                        .desired_width(f32::INFINITY),
                );
            },
        );
        crate::ui_widgets::connection_pair(
            ui,
            |ui| {
                crate::ui_widgets::connection_field_with_width(
                    ui,
                    labels.rule_fg,
                    color_caption_width,
                    |ui| {
                        ui.horizontal(|ui| {
                            draw_color_swatch(ui, &state.draft_fg_hex);
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut state.draft_fg_hex)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    },
                );
            },
            |ui| {
                crate::ui_widgets::connection_field_with_width(
                    ui,
                    labels.rule_bg,
                    color_caption_width,
                    |ui| {
                        ui.horizontal(|ui| {
                            draw_color_swatch(ui, &state.draft_bg_hex);
                            crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                ui.next_auto_id(),
                                egui::TextEdit::singleline(&mut state.draft_bg_hex)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    },
                );
            },
        );
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut state.draft_bold, labels.rule_bold);
            ui.checkbox(
                &mut state.draft_case_insensitive,
                labels.rule_case_insensitive,
            );
        });
        let add_label = if labels.add_rule.is_empty() {
            crate::i18n::text("msg.1e91e7ae3331b3fe")
        } else {
            labels.add_rule
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(crate::ui_widgets::primary_button(ui, add_label))
                .clicked()
            {
                match validate_pattern(&state.draft_pattern, state.draft_case_insensitive) {
                    Ok(_) => {
                        if parse_hex_color(&state.draft_fg_hex).is_none() {
                            state.error = Some(format!(
                                "{}: {}",
                                crate::i18n::text("msg.c850c8d3f26f2e1e"),
                                state.draft_fg_hex.trim()
                            ));
                        } else if !state.draft_bg_hex.trim().is_empty()
                            && parse_hex_color(&state.draft_bg_hex).is_none()
                        {
                            state.error = Some(format!(
                                "{}: {}",
                                crate::i18n::text("msg.fea465c3e76db81e"),
                                state.draft_bg_hex.trim()
                            ));
                        } else {
                            let id = next_rule_id(&config.custom_rules);
                            let name = if state.draft_name.trim().is_empty() {
                                state.draft_pattern.trim().to_owned()
                            } else {
                                state.draft_name.trim().to_owned()
                            };
                            let bg_hex = if state.draft_bg_hex.trim().is_empty() {
                                None
                            } else {
                                Some(state.draft_bg_hex.trim().to_owned())
                            };
                            config.custom_rules.push(CustomRule {
                                id,
                                name,
                                pattern: state.draft_pattern.trim().to_owned(),
                                fg_hex: state.draft_fg_hex.trim().to_owned(),
                                bg_hex,
                                bold: state.draft_bold,
                                case_insensitive: state.draft_case_insensitive,
                                enabled: true,
                            });
                            state.draft_name.clear();
                            state.draft_pattern.clear();
                            state.draft_bg_hex.clear();
                            state.error = None;
                            changed = true;
                        }
                    }
                    Err(err) => {
                        state.error = Some(format!("{err:#}"));
                    }
                }
            }
        });
        if let Some(error) = &state.error {
            ui.colored_label(Color32::from_rgb(255, 126, 144), error);
        }
    });
    changed
}



pub fn row_with_keywords(
    screen: &vt100::Screen,
    row: u16,
    columns: u16,
    all: bool,
    keywords: &HashSet<String>,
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
    keywords: &HashSet<String>,
) {
    if spans
        .iter()
        .any(|existing| start < existing.end && end > existing.start)
    {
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


