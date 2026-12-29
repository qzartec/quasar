use anyhow::{bail, ensure, Result};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Response, RichText, Sense, Stroke, Ui};
use serde::{Deserialize, Serialize};

pub const STORAGE_FILE: &str = "environments.json";
pub const MAX_CUSTOM_LABELS: usize = 32;
pub const MAX_LABEL_CHARS: usize = 24;

pub const PHRASE_NONE: &str = "msg.43e5ab70f691a6a6";
pub const PHRASE_ENVIRONMENT: &str = "msg.4a6b5ae0b0efe076";
pub const PHRASE_CUSTOM_LABELS_TITLE: &str = "msg.49547c0c3040fbc0";
pub const PHRASE_NAME_PLACEHOLDER: &str = "msg.a7476f088ce6dad4";
pub const PHRASE_PRODUCTION_LIKE: &str = "msg.c450e2d5b4943d48";
pub const PHRASE_COLOR: &str = "msg.92ab62ad6f3c1e6b";
pub const PHRASE_ADD: &str = "msg.71038c53bbc48d3b";
pub const PHRASE_DELETE: &str = "msg.be99b13612015a48";
pub const PHRASE_PROD_COLOR_LOCKED: &str = "msg.4ebce65e480d7770";
pub const PHRASE_LIMIT_HINT: &str = "msg.2a14fac43231ebce";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BuiltIn {
    #[default]
    None,
    Prod,
    Staging,
    Lab,
}

impl BuiltIn {
    pub fn canonical_id(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Prod => "prod",
            Self::Staging => "staging",
            Self::Lab => "lab",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::None => crate::i18n::text(PHRASE_NONE),
            Self::Prod => "PROD",
            Self::Staging => "STG",
            Self::Lab => "LAB",
        }
    }

    pub fn is_prod(self) -> bool {
        matches!(self, Self::Prod)
    }

    pub fn color(self) -> ColorId {
        match self {
            Self::None => ColorId::Slate,
            Self::Prod => ColorId::Red,
            Self::Staging => ColorId::Amber,
            Self::Lab => ColorId::Teal,
        }
    }

    pub fn shape(self) -> BadgeShape {
        match self {
            Self::None => BadgeShape::None,
            Self::Prod => BadgeShape::Shield,
            Self::Staging => BadgeShape::Diamond,
            Self::Lab => BadgeShape::Circle,
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Prod => "!",
            Self::Staging => "◆",
            Self::Lab => "●",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BadgeShape {
    #[default]
    None,
    Shield,
    Diamond,
    Circle,
    Tag,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorId {
    Red,
    Amber,
    Teal,
    Blue,
    Purple,
    Cyan,
    Green,
    #[default]
    Slate,
}

impl ColorId {
    pub const NON_PROD_PALETTE: &'static [Self] = &[
        Self::Amber,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Cyan,
        Self::Green,
        Self::Slate,
    ];

    pub fn is_reserved_for_prod(self) -> bool {
        matches!(self, Self::Red)
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Red => [220, 56, 62],
            Self::Amber => [224, 158, 42],
            Self::Teal => [44, 178, 160],
            Self::Blue => [72, 146, 232],
            Self::Purple => [162, 114, 232],
            Self::Cyan => [56, 186, 214],
            Self::Green => [68, 182, 102],
            Self::Slate => [138, 152, 168],
        }
    }

    pub fn fg_color(self) -> Color32 {
        match self {
            Self::Red => Color32::from_rgb(255, 240, 240),
            Self::Amber => Color32::from_rgb(255, 236, 198),
            Self::Teal => Color32::from_rgb(212, 250, 244),
            Self::Blue => Color32::from_rgb(220, 238, 255),
            Self::Purple => Color32::from_rgb(238, 226, 255),
            Self::Cyan => Color32::from_rgb(216, 248, 255),
            Self::Green => Color32::from_rgb(216, 248, 224),
            Self::Slate => Color32::from_rgb(224, 230, 236),
        }
    }

    pub fn bg_color(self) -> Color32 {
        match self {
            Self::Red => Color32::from_rgb(138, 24, 30),
            Self::Amber => Color32::from_rgb(92, 62, 16),
            Self::Teal => Color32::from_rgb(18, 76, 70),
            Self::Blue => Color32::from_rgb(24, 58, 104),
            Self::Purple => Color32::from_rgb(68, 42, 104),
            Self::Cyan => Color32::from_rgb(18, 72, 88),
            Self::Green => Color32::from_rgb(24, 76, 42),
            Self::Slate => Color32::from_rgb(52, 60, 70),
        }
    }

    pub fn border_color(self) -> Color32 {
        let [r, g, b] = self.rgb();
        Color32::from_rgb(r, g, b)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Red => "Red (PROD)",
            Self::Amber => "Amber",
            Self::Teal => "Teal",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
            Self::Cyan => "Cyan",
            Self::Green => "Green",
            Self::Slate => "Slate",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomLabel {
    pub name: String,
    pub color: ColorId,
    pub production_like: bool,
}

impl Default for CustomLabel {
    fn default() -> Self {
        Self {
            name: String::new(),
            color: ColorId::Blue,
            production_like: false,
        }
    }
}

impl CustomLabel {
    pub fn effective_color(&self) -> ColorId {
        if self.production_like || is_reserved_prod_name(&self.name) {
            ColorId::Red
        } else if self.color.is_reserved_for_prod() {
            ColorId::Slate
        } else {
            self.color
        }
    }

    pub fn is_prod(&self) -> bool {
        self.production_like || is_reserved_prod_name(&self.name)
    }

    pub fn shape(&self) -> BadgeShape {
        if self.is_prod() {
            BadgeShape::Shield
        } else {
            BadgeShape::Tag
        }
    }

    pub fn glyph(&self) -> &'static str {
        if self.is_prod() {
            "!"
        } else {
            "▪"
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedEnvironment {
    pub id: String,
    pub display_label: String,
    pub built_in: Option<BuiltIn>,
    pub color: ColorId,
    pub shape: BadgeShape,
    pub glyph: &'static str,
    is_prod: bool,
}

impl ResolvedEnvironment {
    pub fn none() -> Self {
        Self::from_built_in(BuiltIn::None)
    }

    pub fn from_built_in(kind: BuiltIn) -> Self {
        Self {
            id: kind.canonical_id().to_owned(),
            display_label: kind.display_label().to_owned(),
            built_in: Some(kind),
            color: kind.color(),
            shape: kind.shape(),
            glyph: kind.glyph(),
            is_prod: kind.is_prod(),
        }
    }

    pub fn is_prod(&self) -> bool {
        self.is_prod
    }

    pub fn is_none(&self) -> bool {
        self.built_in == Some(BuiltIn::None)
    }

    #[allow(dead_code)]
    pub fn is_excluded_from_broadcast(&self) -> bool {
        self.is_prod
    }

    pub fn fg_color(&self) -> Color32 {
        self.color.fg_color()
    }

    pub fn bg_color(&self) -> Color32 {
        self.color.bg_color()
    }

    pub fn border_color(&self) -> Color32 {
        self.color.border_color()
    }

    #[allow(dead_code)]
    pub fn top_stripe_color(&self) -> Option<Color32> {
        self.is_prod.then_some(ColorId::Red.border_color())
    }
}

pub fn is_reserved_prod_name(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "prod" | "production" | "prd" | "live"
    )
}

pub fn is_reserved_builtin_name(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "" | "none" | "prod" | "production" | "prd" | "live" | "stg" | "staging" | "lab"
    )
}

pub fn is_prod_environment(raw: &str, registry: Option<&Registry>) -> bool {
    if is_reserved_prod_name(raw) {
        return true;
    }
    match registry {
        Some(reg) => reg.is_prod(raw),
        None => false,
    }
}

#[allow(dead_code)]
pub fn broadcast_excludes(raw: &str, registry: Option<&Registry>) -> bool {
    is_prod_environment(raw, registry)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Registry {
    pub custom: Vec<CustomLabel>,
}

impl Registry {
    pub fn load() -> Self {
        Self::load_checked().unwrap_or_default()
    }

    pub fn load_checked() -> Result<Self> {
        let mut registry: Self = crate::storage::load(STORAGE_FILE)?;
        registry.sanitize();
        Ok(registry)
    }

    pub fn save(&self) -> Result<()> {
        let mut clean = self.clone();
        clean.sanitize();
        crate::storage::save(STORAGE_FILE, &clean)
    }

    pub fn sanitize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(self.custom.len().min(MAX_CUSTOM_LABELS));
        for mut item in self.custom.drain(..) {
            let trimmed = item.name.trim().to_owned();
            if trimmed.is_empty()
                || trimmed.chars().count() > MAX_LABEL_CHARS
                || trimmed.chars().any(char::is_control)
                || is_reserved_builtin_name(&trimmed)
            {
                continue;
            }
            let key = trimmed.to_ascii_lowercase();
            if !seen.insert(key) {
                continue;
            }
            item.name = trimmed;
            item.color = item.effective_color();
            out.push(item);
            if out.len() >= MAX_CUSTOM_LABELS {
                break;
            }
        }
        self.custom = out;
    }

    pub fn upsert(&mut self, mut label: CustomLabel) -> Result<()> {
        let trimmed = label.name.trim().to_owned();
        ensure!(
            !trimmed.is_empty(),
            "{}",
            crate::i18n::text("msg.6d48466cd54703ac")
        );
        ensure!(
            trimmed.chars().count() <= MAX_LABEL_CHARS,
            "{}",
            crate::tr_format!("msg.b89787d15b7313f1", max = MAX_LABEL_CHARS)
        );
        ensure!(
            !trimmed.chars().any(char::is_control),
            "{}",
            crate::i18n::text("msg.3cbceccf9e1cadf0")
        );
        if is_reserved_prod_name(&trimmed) {
            bail!(
                "{}",
                crate::i18n::text("msg.d1fa9ae3e0ff28a2")
            );
        }
        if is_reserved_builtin_name(&trimmed) {
            bail!(
                "{}",
                crate::i18n::text("msg.70d66a88444483bc")
            );
        }
        if !label.production_like && label.color.is_reserved_for_prod() {
            bail!(
                "{}",
                crate::i18n::text("msg.1d32a8752b45417d")
            );
        }
        label.name = trimmed;
        label.color = label.effective_color();
        if let Some(existing) = self
            .custom
            .iter_mut()
            .find(|item| item.name.eq_ignore_ascii_case(&label.name))
        {
            *existing = label;
            return Ok(());
        }
        ensure!(
            self.custom.len() < MAX_CUSTOM_LABELS,
            "{}",
            crate::tr_format!("msg.4466fdae32bc178d", max = MAX_CUSTOM_LABELS)
        );
        self.custom.push(label);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let target = name.trim();
        let before = self.custom.len();
        self.custom
            .retain(|item| !item.name.eq_ignore_ascii_case(target));
        self.custom.len() != before
    }

    pub fn resolve(&self, raw: &str) -> ResolvedEnvironment {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
            return ResolvedEnvironment::from_built_in(BuiltIn::None);
        }
        if is_reserved_prod_name(trimmed) {
            return ResolvedEnvironment::from_built_in(BuiltIn::Prod);
        }
        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "stg" | "staging" => return ResolvedEnvironment::from_built_in(BuiltIn::Staging),
            "lab" => return ResolvedEnvironment::from_built_in(BuiltIn::Lab),
            _ => {}
        }
        if let Some(custom) = self
            .custom
            .iter()
            .find(|item| item.name.eq_ignore_ascii_case(trimmed))
        {
            let is_prod = custom.is_prod();
            return ResolvedEnvironment {
                id: custom.name.clone(),
                display_label: custom.name.clone(),
                built_in: None,
                color: custom.effective_color(),
                shape: custom.shape(),
                glyph: custom.glyph(),
                is_prod,
            };
        }
        let clean: String = trimmed
            .chars()
            .filter(|ch| !ch.is_control())
            .take(MAX_LABEL_CHARS)
            .collect();
        if clean.is_empty() {
            return ResolvedEnvironment::none();
        }
        ResolvedEnvironment {
            id: clean.clone(),
            display_label: clean,
            built_in: None,
            color: ColorId::Slate,
            shape: BadgeShape::Tag,
            glyph: "▪",
            is_prod: false,
        }
    }

    pub fn is_prod(&self, raw: &str) -> bool {
        self.resolve(raw).is_prod()
    }

    pub fn all_choices(&self) -> Vec<ResolvedEnvironment> {
        let mut choices = Vec::with_capacity(4 + self.custom.len());
        choices.push(ResolvedEnvironment::from_built_in(BuiltIn::None));
        choices.push(ResolvedEnvironment::from_built_in(BuiltIn::Prod));
        choices.push(ResolvedEnvironment::from_built_in(BuiltIn::Staging));
        choices.push(ResolvedEnvironment::from_built_in(BuiltIn::Lab));
        for custom in &self.custom {
            if is_reserved_builtin_name(&custom.name) {
                continue;
            }
            choices.push(ResolvedEnvironment {
                id: custom.name.clone(),
                display_label: custom.name.clone(),
                built_in: None,
                color: custom.effective_color(),
                shape: custom.shape(),
                glyph: custom.glyph(),
                is_prod: custom.is_prod(),
            });
        }
        choices
    }
}

pub fn paint_prod_top_stripe(painter: &egui::Painter, rect: Rect) {
    let stripe = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, (rect.min.y + 2.0).min(rect.max.y)));
    painter.rect_filled(stripe, CornerRadius::ZERO, ColorId::Red.border_color());
}

fn paint_shape_marker(painter: &egui::Painter, center: Pos2, radius: f32, shape: BadgeShape, color: Color32) {
    match shape {
        BadgeShape::None => {}
        BadgeShape::Shield => {
            let points = vec![
                Pos2::new(center.x, center.y - radius),
                Pos2::new(center.x + radius * 0.9, center.y - radius * 0.35),
                Pos2::new(center.x + radius * 0.65, center.y + radius * 0.55),
                Pos2::new(center.x, center.y + radius),
                Pos2::new(center.x - radius * 0.65, center.y + radius * 0.55),
                Pos2::new(center.x - radius * 0.9, center.y - radius * 0.35),
            ];
            painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
        }
        BadgeShape::Diamond => {
            let points = vec![
                Pos2::new(center.x, center.y - radius),
                Pos2::new(center.x + radius, center.y),
                Pos2::new(center.x, center.y + radius),
                Pos2::new(center.x - radius, center.y),
            ];
            painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
        }
        BadgeShape::Circle => {
            painter.circle_filled(center, radius * 0.8, color);
        }
        BadgeShape::Tag => {
            let side = radius * 1.45;
            let square = Rect::from_center_size(center, egui::vec2(side, side));
            painter.rect_filled(square, CornerRadius::same(2), color);
        }
    }
}

pub const BADGE_FONT_SIZE: f32 = 12.0_f32;
pub const ACTION_CONTEXT_FONT_SIZE: f32 = 12.0_f32;

fn badge_display_text(env: &ResolvedEnvironment) -> String {
    if env.is_prod() {
        let lower = env.display_label.to_ascii_lowercase();
        if lower.contains("prod") {
            format!("! {}", env.display_label)
        } else {
            format!("! PROD · {}", env.display_label)
        }
    } else {
        env.display_label.clone()
    }
}

pub fn format_persistent_tab_title(
    display_title: &str,
    server_identity: Option<&str>,
) -> String {
    let title = display_title.trim();
    let Some(identity) = server_identity.map(str::trim).filter(|s| !s.is_empty()) else {
        return title.to_owned();
    };
    if title.is_empty() {
        return identity.to_owned();
    }
    if title.to_ascii_lowercase().contains(&identity.to_ascii_lowercase()) {
        title.to_owned()
    } else {
        format!("{title} ({identity})")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecipientConfirmationGuard {
    confirmed_recipients: Option<Vec<u64>>,
}

impl RecipientConfirmationGuard {
    fn canonicalize(recipients: &[u64]) -> Vec<u64> {
        let mut ids = recipients.to_vec();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn confirm(&mut self, recipients: &[u64]) {
        self.confirmed_recipients = Some(Self::canonicalize(recipients));
    }

    pub fn clear(&mut self) {
        self.confirmed_recipients = None;
    }

    pub fn is_confirmed(&self) -> bool {
        self.confirmed_recipients.is_some()
    }

    pub fn is_confirmed_for(&self, recipients: &[u64]) -> bool {
        let Some(confirmed) = &self.confirmed_recipients else {
            return false;
        };
        *confirmed == Self::canonicalize(recipients)
    }

    /// Returns `true` when an existing confirmation was invalidated because the
    /// recipient set changed.
    pub fn sync_recipients(&mut self, recipients: &[u64]) -> bool {
        if self.confirmed_recipients.is_none() {
            return false;
        }
        if self.is_confirmed_for(recipients) {
            return false;
        }
        self.confirmed_recipients = None;
        true
    }
}

pub fn draw_action_context(
    ui: &mut Ui,
    env: &ResolvedEnvironment,
    server_identity: Option<&str>,
    recipient_count: Option<usize>,
) {
    let server = server_identity.map(str::trim).filter(|s| !s.is_empty());
    if env.is_none() && server.is_none() && recipient_count.is_none() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0_f32;
        if !env.is_none() {
            let _ = draw_badge(ui, env);
        }
        if let Some(identity) = server {
            ui.label(
                RichText::new(identity)
                    .font(egui::FontId::monospace(ACTION_CONTEXT_FONT_SIZE))
                    .strong(),
            );
        }
        if let Some(count) = recipient_count {
            let text = crate::tr_format!("msg.0cc6ef2bb05aaec0", count = count);
            let fill = if env.is_prod() {
                ColorId::Red.bg_color()
            } else {
                Color32::from_rgb(38, 48, 58)
            };
            let stroke_color = if env.is_prod() {
                ColorId::Red.border_color()
            } else {
                Color32::from_rgb(108, 128, 148)
            };
            let fg = if env.is_prod() {
                ColorId::Red.fg_color()
            } else {
                Color32::from_rgb(232, 238, 244)
            };
            egui::Frame::NONE
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, stroke_color))
                .corner_radius(CornerRadius::same(3))
                .inner_margin(egui::Margin::symmetric(6, 1))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(text)
                            .font(egui::FontId::proportional(ACTION_CONTEXT_FONT_SIZE))
                            .strong()
                            .color(fg),
                    );
                });
        }
    });
}

pub fn badge_size(ui: &Ui, env: &ResolvedEnvironment) -> egui::Vec2 {
    if env.is_none() {
        return egui::Vec2::ZERO;
    }
    let font = egui::FontId::proportional(BADGE_FONT_SIZE);
    let text = badge_display_text(env);
    let galley = ui.painter().layout_no_wrap(text, font, env.fg_color());
    let marker_space = 12.0_f32;
    let pad_x = 6.0_f32;
    let pad_y = 1.5_f32;
    egui::vec2(
        galley.size().x + marker_space + pad_x * 2.0_f32,
        (galley.size().y + pad_y * 2.0_f32).max(18.0_f32),
    )
}

pub fn draw_badge_at(
    ui: &mut Ui,
    slot: Rect,
    align_right: bool,
    env: &ResolvedEnvironment,
) -> Option<Rect> {
    if env.is_none() || slot.width() < 20.0_f32 || slot.height() < 12.0_f32 {
        return None;
    }
    let natural = badge_size(ui, env);
    let width = natural.x.min(slot.width());
    let height = natural.y.min(slot.height());
    let x = if align_right {
        slot.right() - width
    } else {
        slot.left()
    };
    let y = slot.center().y - height * 0.5_f32;
    let target = Rect::from_min_size(Pos2::new(x, y), egui::vec2(width, height));
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(target.min, egui::vec2(natural.x, height)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.set_clip_rect(target.expand(1.0_f32).intersect(ui.clip_rect()));
    let _ = draw_badge(&mut child, env)?;
    Some(target)
}

pub fn draw_badge(ui: &mut Ui, env: &ResolvedEnvironment) -> Option<Response> {
    if env.is_none() {
        return None;
    }
    let font = egui::FontId::proportional(BADGE_FONT_SIZE);
    let text = badge_display_text(env);
    let galley = ui.painter().layout_no_wrap(text, font, env.fg_color());
    let marker_space = 12.0_f32;
    let pad_x = 6.0_f32;
    let pad_y = 1.5_f32;
    let size = egui::vec2(
        galley.size().x + marker_space + pad_x * 2.0_f32,
        (galley.size().y + pad_y * 2.0_f32).max(18.0_f32),
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let rounding = match env.shape {
            BadgeShape::Shield => CornerRadius::same(2),
            BadgeShape::Diamond => CornerRadius::same(4),
            BadgeShape::Circle => CornerRadius::same((size.y * 0.5).round() as u8),
            BadgeShape::Tag | BadgeShape::None => CornerRadius::same(3),
        };
        let stroke_width = if env.is_prod() { 1.75_f32 } else { 1.15_f32 };
        ui.painter().rect(
            rect,
            rounding,
            env.bg_color(),
            Stroke::new(stroke_width, env.border_color()),
            egui::StrokeKind::Inside,
        );
        let center = Pos2::new(rect.min.x + pad_x + 4.5, rect.center().y);
        paint_shape_marker(ui.painter(), center, 4.0, env.shape, env.border_color());
        let text_pos = Pos2::new(
            rect.min.x + pad_x + marker_space,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(text_pos, galley, env.fg_color());
    }
    Some(response)
}

pub fn selector_field(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    current: &mut String,
    registry: &Registry,
) -> bool {
    let mut changed = false;
    crate::ui_widgets::connection_field(ui, crate::i18n::text(PHRASE_ENVIRONMENT), false, |ui| {
        changed = selector(ui, id_salt, current, registry);
    });
    changed
}

pub fn selector(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    current: &mut String,
    registry: &Registry,
) -> bool {
    let resolved = registry.resolve(current);
    let mut changed = false;
    let selected_text = if resolved.is_none() {
        crate::i18n::text(PHRASE_NONE).to_owned()
    } else {
        format!("{} {}", resolved.glyph, resolved.display_label)
    };
    egui::ComboBox::from_id_salt(egui::Id::unique(id_salt))
        .selected_text(selected_text)
        .width(ui.available_width().max(110.0))
        .show_ui(ui, |ui| {
            for choice in registry.all_choices() {
                let is_selected = choice.id.eq_ignore_ascii_case(resolved.id.as_str());
                let label = if choice.is_none() {
                    crate::i18n::text(PHRASE_NONE).to_owned()
                } else {
                    format!("{} {}", choice.glyph, choice.display_label)
                };
                let rich = if choice.is_prod() {
                    RichText::new(label).strong().color(ColorId::Red.border_color())
                } else {
                    RichText::new(label)
                };
                if ui.selectable_label(is_selected, rich).clicked() {
                    *current = choice.id;
                    changed = true;
                }
            }
        });
    changed
}

#[derive(Default)]
pub struct EditorState {
    pub name: String,
    pub color: ColorId,
    pub production_like: bool,
    pub error: String,
    pub pending_delete: Option<String>,
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            name: String::new(),
            color: ColorId::Blue,
            production_like: false,
            error: String::new(),
            pending_delete: None,
        }
    }
}

pub fn editor_ui(ui: &mut Ui, registry: &mut Registry, state: &mut EditorState) -> bool {
    let mut changed = false;
    ui.strong(crate::i18n::text(PHRASE_CUSTOM_LABELS_TITLE));
    ui.small(crate::i18n::text(PHRASE_LIMIT_HINT));
    ui.add_space(4.0_f32);
    if !registry.custom.is_empty() {
        for item in &registry.custom {
            let resolved = registry.resolve(&item.name);
            ui.horizontal(|ui| {
                let _ = draw_badge(ui, &resolved);
                if item.is_prod() {
                    ui.small("PROD");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(crate::i18n::text(PHRASE_DELETE)).clicked() {
                        state.pending_delete = Some(item.name.clone());
                    }
                });
            });
        }
        ui.separator();
    }
    if let Some(target_name) = state.pending_delete.clone() {
        let mut open = true;
        let mut confirmed = false;
        let mut cancelled = false;
        crate::ui_dialogs::Window::new("msg.faca3f35e93d0959")
            .id(egui::Id::unique("env-label-delete-confirm"))
            .owner(ui.ctx().viewport_id())
            .open(&mut open)
            .modal(true)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.label(crate::tr_format!(
                    "msg.e6d18ea0d7316436",
                    name = &target_name
                ));
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancelled = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    confirmed = crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text(PHRASE_DELETE),
                    )
                    .clicked();
                });
                cancelled |= ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        if confirmed {
            state.pending_delete = None;
            if registry.remove(&target_name) {
                state.error.clear();
                changed = true;
            }
        } else if cancelled || !open {
            state.pending_delete = None;
        }
    }
    ui.horizontal(|ui| {
        crate::ui_widgets::field_label(ui, crate::i18n::text("msg.0918b4ba92684eaa"));
        let can_add = !state.name.trim().is_empty() && registry.custom.len() < MAX_CUSTOM_LABELS;
        let mut add_clicked = false;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            add_clicked = ui
                .add_enabled(can_add, egui::Button::new(crate::i18n::text(PHRASE_ADD)))
                .clicked();
            crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                ui.next_auto_id(),
                egui::TextEdit::singleline(&mut state.name)
                    .char_limit(MAX_LABEL_CHARS)
                    .hint_text(crate::i18n::text(PHRASE_NAME_PLACEHOLDER))
                    .desired_width(f32::INFINITY),
            );
        });
        if add_clicked {
            let color = if state.production_like {
                ColorId::Red
            } else if state.color.is_reserved_for_prod() {
                ColorId::Blue
            } else {
                state.color
            };
            match registry.upsert(CustomLabel {
                name: state.name.clone(),
                color,
                production_like: state.production_like,
            }) {
                Ok(()) => {
                    state.name.clear();
                    state.production_like = false;
                    state.color = ColorId::Blue;
                    state.error.clear();
                    changed = true;
                }
                Err(error) => {
                    state.error = error.to_string();
                }
            }
        }
    });
    ui.checkbox(&mut state.production_like, crate::i18n::text(PHRASE_PRODUCTION_LIKE));
    if state.production_like {
        state.color = ColorId::Red;
        ui.small(crate::i18n::text(PHRASE_PROD_COLOR_LOCKED));
    } else {
        if state.color.is_reserved_for_prod() {
            state.color = ColorId::Blue;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::i18n::text(PHRASE_COLOR));
            for &candidate in ColorId::NON_PROD_PALETTE {
                let selected = state.color == candidate;
                let swatch = egui::Button::new(
                    RichText::new(candidate.label())
                        .small()
                        .color(candidate.fg_color()),
                )
                .fill(candidate.bg_color())
                .stroke(Stroke::new(
                    if selected { 2.0_f32 } else { 1.0_f32 },
                    candidate.border_color(),
                ));
                if ui.add(swatch).clicked() {
                    state.color = candidate;
                }
            }
        });
    }
    if !state.error.is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, &state.error);
    }
    changed
}


