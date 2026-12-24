use eframe::egui::{self, pos2, vec2, Color32, FontId, Rect, Stroke};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;




pub const TERMINAL_LEFT_PADDING: f32 = 6.0;
pub const TERMINAL_GUTTER_MARKER_WIDTH: f32 = 4.0;
const CURSOR_VISIBLE_SECONDS: f64 = 0.55;
const CURSOR_TYPING_SOLID: Duration = Duration::from_millis(450);
const CURSOR_IDLE_STOP_BLINK: Duration = Duration::from_secs(8);
const SMOOTH_CURSOR_SNAP_EPSILON: f32 = 0.5;
const WCAG_CACHE_LIMIT: usize = 4096;

#[allow(unused_imports)]
pub use crate::ui_widgets::{
    cursor_color_for_layout, is_english_keyboard_layout, CURSOR_ENGLISH_COLOR,
    CURSOR_NON_ENGLISH_COLOR,
};











#[derive(Clone, Copy, Debug)]
pub struct CursorPaintOptions {
    pub style: vt100::CursorStyle,
    pub ssh: bool,
    pub focused: bool,
    pub reduced_motion: bool,
    pub minimalist_mode: bool,
    pub smooth_cursor: bool,
    pub layout_english: bool,
    pub idle_for: Duration,
    pub time: f64,
    pub smooth_id: Option<egui::Id>,
}

fn cursor_blinks(
    style: vt100::CursorStyle,
    ssh: bool,
    focused: bool,
    reduced_motion: bool,
) -> bool {
    use vt100::CursorStyle::*;
    !reduced_motion
        && focused
        && (matches!(style, BlinkBlock | BlinkUnderline | BlinkVerticalBar)
            || (ssh && style == Default))
}

#[allow(dead_code)]
pub fn draw_cursor(
    painter: &egui::Painter,
    rect: Rect,
    style: vt100::CursorStyle,
    ssh: bool,
    focused: bool,
    reduced_motion: bool,
    time: f64,
) {
    draw_cursor_with_options(
        painter,
        rect,
        CursorPaintOptions {
            style,
            ssh,
            focused,
            reduced_motion,
            minimalist_mode: false,
            smooth_cursor: false,
            layout_english: true,
            idle_for: Duration::ZERO,
            time,
            smooth_id: None,
        },
    );
}

pub fn draw_cursor_with_options(
    painter: &egui::Painter,
    rect: Rect,
    options: CursorPaintOptions,
) {
    let accent = cursor_color_for_layout(options.layout_english);
    use vt100::CursorStyle::*;
    let idle_stopped = options.idle_for >= CURSOR_IDLE_STOP_BLINK;
    let use_smooth = options.smooth_cursor
        && !options.minimalist_mode
        && !options.reduced_motion
        && !idle_stopped;

    let mut draw_rect = rect;
    if use_smooth {
        let key = options
            .smooth_id
            .unwrap_or_else(|| egui::Id::unique("quasar_smooth_cursor"));
        let target = rect.min;
        let previous: Option<(egui::Pos2, f64)> =
            painter.ctx().data_mut(|data| data.get_temp(key));
        if let Some((prev_pos, prev_time)) = previous {
            let delta = target - prev_pos;
            let single_typing_step =
                delta.y.abs() < 0.5 && delta.x.abs() <= rect.width() * 1.5;
            if delta.length() < SMOOTH_CURSOR_SNAP_EPSILON || single_typing_step {
                painter
                    .ctx()
                    .data_mut(|data| data.insert_temp(key, (target, options.time)));
            } else {
                let dt = (options.time - prev_time).clamp(0.001, 0.1) as f32;
                let alpha = 1.0 - (-dt * 42.0_f32).exp();
                let next_pos = prev_pos + delta * alpha;
                if (target - next_pos).length() < SMOOTH_CURSOR_SNAP_EPSILON {
                    painter
                        .ctx()
                        .data_mut(|data| data.insert_temp(key, (target, options.time)));
                } else {
                    painter
                        .ctx()
                        .data_mut(|data| data.insert_temp(key, (next_pos, options.time)));
                    draw_rect = Rect::from_min_size(next_pos, rect.size());
                    painter
                        .ctx()
                        .request_repaint_after(Duration::from_millis(16));
                }
            }
        } else {
            painter
                .ctx()
                .data_mut(|data| data.insert_temp(key, (target, options.time)));
        }
    } else if let Some(key) = options.smooth_id {
        painter
            .ctx()
            .data_mut(|data| data.insert_temp(key, (rect.min, options.time)));
    }

    let rect = draw_rect.shrink(0.75_f32);

    if !idle_stopped
        && cursor_blinks(
            options.style,
            options.ssh,
            options.focused,
            options.reduced_motion,
        )
    {
        let remaining_until_idle = CURSOR_IDLE_STOP_BLINK.saturating_sub(options.idle_for);
        if options.idle_for < CURSOR_TYPING_SOLID {
            let delay = CURSOR_TYPING_SOLID
                .saturating_sub(options.idle_for)
                .min(remaining_until_idle);
            if !delay.is_zero() {
                painter.ctx().request_repaint_after(delay);
            }
        } else {
            let phase = options.time.rem_euclid(1.0);
            let visible = phase < CURSOR_VISIBLE_SECONDS;
            let next = if visible { CURSOR_VISIBLE_SECONDS } else { 1.0 };
            let delay =
                Duration::from_secs_f64((next - phase).max(0.0)).min(remaining_until_idle);
            if !delay.is_zero() {
                painter.ctx().request_repaint_after(delay);
            }
            if !visible {
                return;
            }
        }
    }
    if !options.focused {
        let width = if options.ssh { 1.5_f32 } else { 1.0_f32 };
        painter.rect_stroke(rect, 0.0_f32, Stroke::new(width, accent), egui::StrokeKind::Inside);
        return;
    }

    if options.ssh {
        match options.style {
            Default | BlinkBlock | SteadyBlock => {
                painter.rect_filled(rect, 0.0_f32, accent.gamma_multiply(0.76_f32));
                painter.rect_stroke(rect, 0.0_f32, Stroke::new(2.0_f32, accent), egui::StrokeKind::Inside);
            }
            BlinkUnderline | SteadyUnderline => {
                let h = 4.0_f32.min(rect.height());
                let underline = Rect::from_min_max(pos2(rect.left(), rect.bottom() - h), rect.max);
                painter.rect_filled(underline, 0.0_f32, accent);
            }
            BlinkVerticalBar | SteadyVerticalBar => {
                let w = 4.0_f32.min(rect.width());
                let bar = Rect::from_min_size(rect.min, vec2(w, rect.height()));
                painter.rect_filled(bar, 0.0_f32, accent);
            }
        }
        return;
    }

    if options.style == Default {
        painter.rect_stroke(rect, 0.0_f32, Stroke::new(1.0_f32, accent), egui::StrokeKind::Inside);
        return;
    }

    match options.style {
        BlinkUnderline | SteadyUnderline => {
            let underline = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0_f32), rect.max);
            painter.rect_filled(underline, 0.0_f32, accent);
        }
        BlinkVerticalBar | SteadyVerticalBar => {
            let bar = Rect::from_min_size(rect.min, vec2(2.0_f32, rect.height()));
            painter.rect_filled(bar, 0.0_f32, accent);
        }
        BlinkBlock | SteadyBlock => {
            painter.rect_filled(rect, 0.0_f32, accent.gamma_multiply(0.38_f32));
            painter.rect_stroke(rect, 0.0_f32, Stroke::new(1.0_f32, accent), egui::StrokeKind::Inside);
        }
        Default => {}
    }
}

fn srgb_channel_linear(channel: u8) -> f32 {
    let s = f32::from(channel) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(color: Color32) -> f32 {
    0.2126 * srgb_channel_linear(color.r())
        + 0.7152 * srgb_channel_linear(color.g())
        + 0.0722 * srgb_channel_linear(color.b())
}

fn wcag_contrast_ratio(a: Color32, b: Color32) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (lighter, darker) = if la >= lb { (la, lb) } else { (lb, la) };
    (lighter + 0.05) / (darker + 0.05)
}

fn wcag_cache() -> &'static Mutex<HashMap<(Color32, Color32, u16), Color32>> {
    static CACHE: OnceLock<Mutex<HashMap<(Color32, Color32, u16), Color32>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn ensure_wcag_contrast(fg: Color32, bg: Color32, min_ratio: f32) -> Color32 {
    if !min_ratio.is_finite() || min_ratio <= 1.0 {
        return fg;
    }
    let target = min_ratio.min(21.0);
    let ratio_key = (target * 100.0).round() as u16;
    if let Ok(guard) = wcag_cache().lock() {
        if let Some(&cached) = guard.get(&(fg, bg, ratio_key)) {
            return cached;
        }
    }

    let adjusted = if wcag_contrast_ratio(fg, bg) >= target {
        fg
    } else {
        let white_ratio = wcag_contrast_ratio(Color32::WHITE, bg);
        let black_ratio = wcag_contrast_ratio(Color32::BLACK, bg);
        let endpoint = if white_ratio >= target
            && (black_ratio < target || relative_luminance(bg) < 0.1791)
        {
            Color32::WHITE
        } else if black_ratio >= target {
            Color32::BLACK
        } else if white_ratio >= black_ratio {
            Color32::WHITE
        } else {
            Color32::BLACK
        };

        let mix = |t: f32| -> Color32 {
            let r = (f32::from(fg.r()) + (f32::from(endpoint.r()) - f32::from(fg.r())) * t)
                .round()
                .clamp(0.0, 255.0) as u8;
            let g = (f32::from(fg.g()) + (f32::from(endpoint.g()) - f32::from(fg.g())) * t)
                .round()
                .clamp(0.0, 255.0) as u8;
            let b = (f32::from(fg.b()) + (f32::from(endpoint.b()) - f32::from(fg.b())) * t)
                .round()
                .clamp(0.0, 255.0) as u8;
            Color32::from_rgba_unmultiplied(r, g, b, fg.a())
        };

        let max_candidate = mix(1.0);
        if wcag_contrast_ratio(max_candidate, bg) < target {
            max_candidate
        } else {
            let mut lo = 0.0_f32;
            let mut hi = 1.0_f32;
            let mut best = max_candidate;
            for _ in 0..12 {
                let mid = (lo + hi) * 0.5;
                let candidate = mix(mid);
                if wcag_contrast_ratio(candidate, bg) >= target {
                    best = candidate;
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            best
        }
    };

    if let Ok(mut guard) = wcag_cache().lock() {
        if guard.len() >= WCAG_CACHE_LIMIT {
            guard.clear();
        }
        guard.insert((fg, bg, ratio_key), adjusted);
    }
    adjusted
}



#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct PaintExtras<'a> {
    pub hovered_link: Option<&'a crate::terminal_links::DetectedLink>,
    pub hovered_row: Option<u16>,
    pub show_prompt_error_markers: bool,
    pub highlight_prompt_row: Option<u16>,
    pub output_highlighting_enabled: Option<bool>,
    pub ghost_suffix: Option<&'a str>,
    pub idle_for: Duration,
    pub smooth_cursor: bool,
    pub wcag_min_contrast: f32,
    pub line_height_scale: f32,
    pub search_highlights: &'a [crate::terminal_search::SearchHighlight],
    pub copy_mode_cursor: Option<(usize, u16)>,
    pub folded_headers: &'a [(usize, String)],
    pub inline_images: Option<&'a crate::terminal_inline_images::InlineImageStore>,
}

impl Default for PaintExtras<'_> {
    fn default() -> Self {
        Self {
            hovered_link: None,
            hovered_row: None,
            show_prompt_error_markers: true,
            highlight_prompt_row: None,
            output_highlighting_enabled: None,
            ghost_suffix: None,
            idle_for: Duration::ZERO,
            smooth_cursor: false,
            wcag_min_contrast: 1.0,
            line_height_scale: 1.0,
            search_highlights: &[],
            copy_mode_cursor: None,
            folded_headers: &[],
            inline_images: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintHitResult {
    pub fold_targets: Vec<(Rect, usize)>,
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn hit_test_fold_target(hits: &PaintHitResult, pos: egui::Pos2) -> Option<usize> {
    hits.fold_targets
        .iter()
        .rev()
        .find_map(|(rect, abs_row)| rect.contains(pos).then_some(*abs_row))
}

pub fn inline_image_texture_key(id: u64) -> egui::Id {
    egui::Id::unique(("quasar_inline_image_tex", id))
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn remove_inline_image_textures(ctx: &egui::Context, ids: &[u64]) {
    if ids.is_empty() {
        return;
    }
    ctx.data_mut(|data| {
        for &id in ids {
            data.remove::<egui::TextureHandle>(inline_image_texture_key(id));
        }
    });
}



pub fn draw_with_extras(
    painter: &egui::Painter,
    screen: &vt100::Screen,
    rect: Rect,
    grid: (u16, u16),
    cell_size: egui::Vec2,
    font: &FontId,
    selection: Option<crate::terminal_selection::Selection>,
    highlight: bool,
    bidi: Option<&crate::terminal_bidi::Layout>,
    ssh_options: Option<&crate::ssh_options::Options>,
    row_highlighter: Option<
        &mut dyn FnMut(u16, u16) -> Vec<crate::terminal_highlight::HighlightSpan>,
    >,
    extras: PaintExtras<'_>,
) {
    let _ = draw_with_extras_and_folding(
        painter,
        screen,
        rect,
        grid,
        cell_size,
        font,
        selection,
        highlight,
        bidi,
        ssh_options,
        row_highlighter,
        extras,
        None,
    );
}

struct GlyphGalleyCache {
    ascii: [[Option<std::sync::Arc<egui::Galley>>; 94]; 2],
    other: HashMap<String, [Option<std::sync::Arc<egui::Galley>>; 2]>,
}

impl GlyphGalleyCache {
    fn new() -> Self {
        Self {
            ascii: [
                std::array::from_fn(|_| None),
                std::array::from_fn(|_| None),
            ],
            other: HashMap::new(),
        }
    }

    fn get_or_layout(
        &mut self,
        painter: &egui::Painter,
        font: &FontId,
        text: &str,
        italic: bool,
    ) -> std::sync::Arc<egui::Galley> {
        let style_idx = usize::from(italic);
        let bytes = text.as_bytes();
        if bytes.len() == 1 && (0x21..=0x7E).contains(&bytes[0]) {
            let slot = &mut self.ascii[style_idx][usize::from(bytes[0] - 0x21)];
            if let Some(galley) = slot {
                return galley.clone();
            }
            let galley = layout_glyph_placeholder(painter, font, text, italic);
            *slot = Some(galley.clone());
            return galley;
        }
        if let Some(entry) = self.other.get(text) {
            if let Some(galley) = &entry[style_idx] {
                return galley.clone();
            }
        }
        let galley = layout_glyph_placeholder(painter, font, text, italic);
        let entry = self
            .other
            .entry(text.to_owned())
            .or_insert_with(|| [None, None]);
        entry[style_idx] = Some(galley.clone());
        galley
    }
}

fn layout_glyph_placeholder(
    painter: &egui::Painter,
    font: &FontId,
    text: &str,
    italic: bool,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color: Color32::PLACEHOLDER,
            italics: italic,
            ..Default::default()
        },
    );
    painter.layout_job(job)
}

#[allow(clippy::too_many_arguments)]
fn paint_row_cells<'a, F>(
    cell_at: F,
    cols: u16,
    row: u16,
    visible: Rect,
    cell_size: egui::Vec2,
    pixels: f32,
    font: &FontId,
    palette: &crate::theme::ColorTheme,
    background_default: Color32,
    selection_color: Color32,
    selection: Option<crate::terminal_selection::Selection>,
    row_bidi: Option<&crate::terminal_bidi::Layout>,
    output_spans: &[crate::terminal_highlight::HighlightSpan],
    spans: &[crate::terminal_highlight::Span],
    wcag_min_contrast: f32,
    painter: &egui::Painter,
    text_painter: &egui::Painter,
    row_rect: &dyn Fn(u16, u16) -> Rect,
    galleys: &mut GlyphGalleyCache,
    fills: &mut egui::Mesh,
    decorations: &mut egui::Mesh,
    background_run: &mut (u16, Color32, bool),
) -> u16
where
    F: Fn(u16) -> Option<&'a vt100::Cell>,
{
    let is_selected = |r, c| selection.is_some_and(|sel| sel.contains(r, c));
    let mut col = 0u16;
    while col < cols {
        let logical = row_bidi.map_or(col, |layout| layout.logical(row, col));
        let Some(cell) = cell_at(logical) else {
            break;
        };
        let rectangular = selection.is_some_and(|selection| selection.rectangular);
        let selection_col = if rectangular { col } else { logical };
        let ligature = row_bidi.and_then(|layout| {
            let ligature = layout.ligature(row, logical)?;
            let next = layout.logical(row, col + 1);
            let next_cell = cell_at(next)?;
            let next_selection_col = if rectangular { col + 1 } else { next };
            let same_selection =
                is_selected(row, selection_col) == is_selected(row, next_selection_col);
            (same_selection
                && colors_with_theme(cell, palette) == colors_with_theme(next_cell, palette)
                && cell.bold() == next_cell.bold()
                && cell.italic() == next_cell.italic()
                && cell.underline() == next_cell.underline())
            .then_some(ligature)
        });
        let span = if (cell.is_wide() || ligature.is_some()) && col + 1 < cols {
            2
        } else {
            1
        };
        let (mut foreground, mut background) = colors_with_theme(cell, palette);
        let mut bold = cell.bold();
        if cell.fgcolor() == vt100::Color::Default
            && cell.bgcolor() == vt100::Color::Default
            && !cell.inverse()
        {
            let out_index = output_spans.partition_point(|span| span.end <= logical);
            if let Some(span) = output_spans
                .get(out_index)
                .filter(|span| span.start <= logical)
            {
                foreground = span.fg;
                if let Some(bg) = span.bg {
                    background = bg;
                }
                if span.bold {
                    bold = true;
                }
            } else {
                let index = spans.partition_point(|span| span.end <= logical);
                if let Some(span) = spans.get(index).filter(|span| span.start <= logical) {
                    foreground = span.color;
                }
            }
        }
        if wcag_min_contrast > 1.0 {
            foreground = ensure_wcag_contrast(foreground, background, wcag_min_contrast);
        }
        let selected = if ligature.is_some() {
            is_selected(row, selection_col)
        } else {
            (selection_col..selection_col + span).any(|index| is_selected(row, index))
        };
        let (start, previous, previous_selection) = *background_run;
        if (background, selected) != (previous, previous_selection) {
            paint_background(
                fills,
                row_rect(start, col),
                previous,
                previous_selection,
                background_default,
                selection_color,
            );
            *background_run = (col, background, selected);
        }
        let glyph_rect = row_rect(col, col + span);
        if !cell.is_wide_continuation() {
            let original = cell.contents();
            let text = ligature.unwrap_or_else(|| {
                row_bidi.map_or(original, |layout| layout.display(row, logical, original))
            });
            if !text.is_empty() || cell.underline() {
                if let Some(arms) = box_arms(text) {
                    paint_box_into_mesh(decorations, glyph_rect, arms, foreground, pixels);
                } else if !text.is_empty() && text != " " {
                    let galley = galleys.get_or_layout(text_painter, font, text, cell.italic());
                    let baseline =
                        glyph_rect.top() + (cell_size.y - galley.size().y).max(0.0) * 0.5;
                    let x = if ligature.is_some() {
                        (glyph_rect.right() - galley.size().x).max(glyph_rect.left())
                    } else {
                        glyph_rect.left()
                    };
                    let origin = pos2(x, baseline);
                    let bounds = galley.mesh_bounds.translate(origin.to_vec2());
                    let bold_extra = if bold { 0.45_f32 } else { 0.0_f32 };
                    let fits_cell = bounds.min.x >= glyph_rect.left() - 0.5
                        && bounds.max.x + bold_extra <= glyph_rect.right() + 0.5
                        && bounds.min.y >= glyph_rect.top() - 0.5
                        && bounds.max.y <= glyph_rect.bottom() + 0.5;
                    if fits_cell {
                        if bold {
                            text_painter.galley(
                                origin + vec2(0.45, 0.0),
                                galley.clone(),
                                foreground,
                            );
                        }
                        text_painter.galley(origin, galley, foreground);
                    } else {
                        let glyph_painter = painter.with_clip_rect(glyph_rect.intersect(visible));
                        if bold {
                            glyph_painter.galley(
                                origin + vec2(0.45, 0.0),
                                galley.clone(),
                                foreground,
                            );
                        }
                        glyph_painter.galley(origin, galley, foreground);
                    }
                }
                if cell.underline() {
                    let thickness = pixels.round().max(1.0) / pixels;
                    let underline_top =
                        ((glyph_rect.bottom() - 2.0_f32 - thickness * 0.5) * pixels).round()
                            / pixels;
                    decorations.add_colored_rect(
                        Rect::from_min_max(
                            pos2(glyph_rect.left(), underline_top),
                            pos2(glyph_rect.right(), underline_top + thickness),
                        ),
                        foreground,
                    );
                }
            }
        }
        col += span;
    }
    col
}

#[allow(clippy::too_many_arguments)]
pub fn draw_with_extras_and_folding(
    painter: &egui::Painter,
    screen: &vt100::Screen,
    rect: Rect,
    grid: (u16, u16),
    cell_size: egui::Vec2,
    font: &FontId,
    selection: Option<crate::terminal_selection::Selection>,
    highlight: bool,
    bidi: Option<&crate::terminal_bidi::Layout>,
    ssh_options: Option<&crate::ssh_options::Options>,
    mut row_highlighter: Option<
        &mut dyn FnMut(u16, u16) -> Vec<crate::terminal_highlight::HighlightSpan>,
    >,
    extras: PaintExtras<'_>,
    visible_abs_rows: Option<&[usize]>,
) -> PaintHitResult {
    use crate::ssh_options::Highlight;
    let mut hits = PaintHitResult::default();
    let mut palette = crate::theme::active_colors(painter.ctx());
    let mut highlight = highlight;
    let plain = ssh_options.is_some_and(|options| options.highlight == Highlight::Plain);
    let mut keywords = std::collections::HashSet::new();
    if let Some(options) = ssh_options {
        palette.foreground = options.foreground.unwrap_or(palette.foreground);
        palette.background = options.background.unwrap_or(palette.background);
        match options.highlight {
            Highlight::Inherit => {}
            Highlight::Plain => highlight = false,
            Highlight::Standard | Highlight::Custom => highlight = true,
        }
        if options.highlight == Highlight::Custom {
            keywords.extend(options.keywords.split(|ch: char| ch.is_whitespace() || ch == ',')
                .filter(|word| !word.is_empty())
                .take(128)
                .map(str::to_lowercase));
        }
    }
    let highlighting_disabled =
        !highlight || extras.output_highlighting_enabled == Some(false);
    let use_output_highlighter =
        row_highlighter.is_some() || extras.output_highlighting_enabled.is_some();
    let background_default = crate::theme::rgb(palette.background);
    let selection_color = crate::theme::rgb(palette.selection).gamma_multiply(0.65);
    let line_scale = if extras.line_height_scale.is_finite() && extras.line_height_scale > 0.0 {
        extras.line_height_scale.clamp(0.8, 2.5)
    } else {
        1.0
    };
    let cell_size = vec2(cell_size.x, cell_size.y * line_scale);
    let (rows, cols) = grid;
    painter.rect_filled(rect, 4.0_f32, background_default);
    let mut galleys = GlyphGalleyCache::new();
    let pixels = painter.ctx().pixels_per_point();
    let snap = |value: f32| (value * pixels).round() / pixels;
    let visible = painter.clip_rect().intersect(rect);
    let text_painter = painter.with_clip_rect(visible);
    let background_index = text_painter.add(egui::Shape::Noop);
    let mut fills = egui::Mesh::default();
    let mut decorations = egui::Mesh::default();
    let mut post_strokes: Vec<(Rect, f32, Stroke)> = Vec::new();
    let mut post_gutters: Vec<(Rect, Color32)> = Vec::new();
    let mut post_links: Vec<(u16, u16, u16, f32, bool, bool)> = Vec::new();
    let accent = crate::theme::rgb(palette.cursor);
    let muted_underline = crate::theme::rgb(palette.foreground).gamma_multiply(0.5);
    let view_top_abs = screen.history_position().saturating_sub(screen.scrollback());
    let projected_rows = visible_abs_rows.filter(|_| !screen.alternate_screen());
    let render_rows = projected_rows.map_or(rows, |list| list.len().min(usize::from(rows)) as u16);
    let abs_to_vis_row = |target_abs: usize| -> Option<usize> {
        if let Some(projected) = projected_rows {
            projected
                .iter()
                .take(usize::from(render_rows))
                .position(|&r| r == target_abs)
        } else {
            target_abs
                .checked_sub(view_top_abs)
                .filter(|&rel| rel < usize::from(rows))
        }
    };
    for row in 0..render_rows {
        let y = rect.top() + f32::from(row) * cell_size.y;
        if y + cell_size.y <= visible.top() || y >= visible.bottom() {
            continue;
        }
        let abs_row = projected_rows
            .map_or_else(|| view_top_abs.saturating_add(usize::from(row)), |list| list[usize::from(row)]);
        let screen_vis_row = abs_row
            .checked_sub(view_top_abs)
            .and_then(|rel| (rel < usize::from(rows)).then_some(rel as u16));
        let use_row_bidi = projected_rows.is_none() || screen_vis_row == Some(row);
        let row_bidi = if use_row_bidi { bidi } else { None };
        let output_spans = if !screen.alternate_screen() && !plain && !highlighting_disabled {
            screen_vis_row
                .and_then(|vp_row| {
                    row_highlighter
                        .as_mut()
                        .map(|highlighter| highlighter(vp_row, cols))
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let spans = if screen.alternate_screen() || plain || highlighting_disabled {
            Vec::new()
        } else if use_output_highlighter {
            if keywords.is_empty() {
                Vec::new()
            } else {
                screen_vis_row
                    .map(|vp_row| custom_keyword_spans(screen, vp_row, cols, &keywords))
                    .unwrap_or_default()
            }
        } else {
            screen_vis_row
                .map(|vp_row| {
                    crate::terminal_highlight::row_with_keywords(
                        screen, vp_row, cols, highlight, &keywords,
                    )
                })
                .unwrap_or_default()
        };
        let row_rect = |start: u16, end: u16| {
            Rect::from_min_max(
                pos2(snap(rect.left() + f32::from(start) * cell_size.x), snap(y)),
                pos2(
                    snap(rect.left() + f32::from(end) * cell_size.x),
                    snap(y + cell_size.y),
                ),
            )
        };
        let mut background_run = (0, background_default, false);
        let col = if projected_rows.is_some() {
            screen
                .visit_row_at_abs(abs_row, |cells, _| {
                    paint_row_cells(
                        |c| cells.get(usize::from(c)),
                        cols,
                        row,
                        visible,
                        cell_size,
                        pixels,
                        font,
                        &palette,
                        background_default,
                        selection_color,
                        selection,
                        row_bidi,
                        &output_spans,
                        &spans,
                        extras.wcag_min_contrast,
                        painter,
                        &text_painter,
                        &row_rect,
                        &mut galleys,
                        &mut fills,
                        &mut decorations,
                        &mut background_run,
                    )
                })
                .unwrap_or(0)
        } else {
            paint_row_cells(
                |c| screen.cell(row, c),
                cols,
                row,
                visible,
                cell_size,
                pixels,
                font,
                &palette,
                background_default,
                selection_color,
                selection,
                row_bidi,
                &output_spans,
                &spans,
                extras.wcag_min_contrast,
                painter,
                &text_painter,
                &row_rect,
                &mut galleys,
                &mut fills,
                &mut decorations,
                &mut background_run,
            )
        };
        let (start, background, selected) = background_run;
        paint_background(
            &mut fills,
            row_rect(start, col),
            background,
            selected,
            background_default,
            selection_color,
        );
        if !extras.search_highlights.is_empty() && cols > 0 {
            let max_col = cols.saturating_sub(1);
            for hit in extras.search_highlights {
                if hit.abs_row != abs_row {
                    continue;
                }
                let first = hit.first_col.min(max_col);
                let last = hit.last_col.min(max_col);
                if first > last {
                    continue;
                }
                let fill = if hit.is_active {
                    Color32::from_rgba_unmultiplied(245, 196, 66, 130)
                } else {
                    Color32::from_rgba_unmultiplied(245, 196, 66, 55)
                };
                if let Some(layout) = row_bidi {
                    for logical_col in first..=last {
                        let visual_col = layout.visual(row, logical_col);
                        let cell_rect = row_rect(visual_col, (visual_col + 1).min(cols));
                        fills.add_colored_rect(cell_rect, fill);
                    }
                } else {
                    let hit_rect = row_rect(first, (last + 1).min(cols));
                    fills.add_colored_rect(hit_rect, fill);
                    if hit.is_active {
                        post_strokes.push((
                            hit_rect,
                            1.0_f32,
                            Stroke::new(1.0_f32, Color32::from_rgb(245, 196, 66)),
                        ));
                    }
                }
            }
        }
        if extras.highlight_prompt_row == screen_vis_row {
            let prompt_rect = row_rect(0, cols);
            fills.add_colored_rect(prompt_rect, accent.gamma_multiply(0.16_f32));
            post_strokes.push((
                prompt_rect,
                2.0_f32,
                Stroke::new(1.0_f32, accent.gamma_multiply(0.45_f32)),
            ));
        }

        let underline_y = snap(y + cell_size.y - 1.5);
        if let Some(vp_row) = screen_vis_row {
            for span in screen.row_link_spans(vp_row) {
                if screen.link_uri(span.link_id).is_none() {
                    continue;
                }
                let hovered = extras
                    .hovered_link
                    .is_some_and(|h| h.is_osc8 && h.link_id == Some(span.link_id));
                post_links.push((
                    row,
                    span.start_col,
                    span.end_col.min(cols),
                    underline_y,
                    use_row_bidi,
                    hovered,
                ));
            }
        }
        if let Some(hovered) = extras.hovered_link {
            if !hovered.is_osc8 && extras.hovered_row == screen_vis_row {
                post_links.push((
                    row,
                    hovered.start_col,
                    hovered.end_col.min(cols),
                    underline_y,
                    use_row_bidi,
                    true,
                ));
            }
        }
        if extras.show_prompt_error_markers && !screen.alternate_screen() {
            let mark = if projected_rows.is_some() {
                screen.prompt_mark_at_abs(abs_row)
            } else {
                screen.prompt_mark(row)
            };
            let marker_color = match mark.exit_code {
                Some(code) if code != 0 => Some(Color32::from_rgb(232, 76, 76)),
                Some(0) => Some(Color32::from_rgb(66, 184, 114)),
                None if mark.is_prompt_start() || mark.is_command_start() => {
                    Some(accent.gamma_multiply(0.55))
                }
                _ => None,
            };
            if let Some(color) = marker_color {
                let bar_left = rect.left() - TERMINAL_LEFT_PADDING;
                let bar = Rect::from_min_max(
                    pos2(bar_left, snap(y + 1.0)),
                    pos2(
                        bar_left + TERMINAL_GUTTER_MARKER_WIDTH,
                        snap(y + cell_size.y - 1.0),
                    ),
                );
                if bar.is_positive() {
                    post_gutters.push((bar, color));
                }
            }
        }
    }
    if !fills.is_empty() {
        text_painter.set(background_index, egui::Shape::mesh(fills));
    }
    if !decorations.is_empty() {
        text_painter.add(egui::Shape::mesh(decorations));
    }
    for (stroke_rect, rounding, stroke) in post_strokes {
        painter.rect_stroke(stroke_rect, rounding, stroke, egui::StrokeKind::Inside);
    }
    for (row, start_col, end_col, underline_y, use_row_bidi, hovered) in post_links {
        paint_link_span_underline(
            painter,
            rect,
            row,
            start_col,
            end_col,
            cell_size.x,
            underline_y,
            if use_row_bidi { bidi } else { None },
            hovered,
            accent,
            muted_underline,
            snap,
        );
    }
    for (bar, color) in post_gutters {
        painter.rect_filled(bar, 1.0_f32, color);
    }
    if let Some(suffix) = extras.ghost_suffix {
        let inline_suffix = suffix.split(['\r', '\n']).next().unwrap_or("");
        if !inline_suffix.is_empty() && !screen.alternate_screen() && screen.scrollback() == 0 {
            let (cursor_row, cursor_col) = screen.cursor_position();
            let cursor_abs = screen
                .history_position()
                .saturating_add(usize::from(cursor_row));
            if let Some(vis_cursor_row) = abs_to_vis_row(cursor_abs) {
                if vis_cursor_row < usize::from(rows) && cursor_col < cols {
                    let visual_col = if projected_rows.is_none() {
                        bidi.map_or(cursor_col, |layout| layout.visual(cursor_row, cursor_col))
                    } else {
                        cursor_col
                    };
                    let start_x = snap(rect.left() + f32::from(visual_col) * cell_size.x);
                    let row_y = snap(rect.top() + (vis_cursor_row as f32) * cell_size.y);
                    let clip = Rect::from_min_max(
                        pos2(start_x, row_y),
                        pos2(rect.right(), snap(row_y + cell_size.y)),
                    )
                    .intersect(rect);
                    if clip.is_positive() {
                        let mut ghost_fg =
                            crate::theme::rgb(palette.foreground).gamma_multiply(0.45);
                        if extras.wcag_min_contrast > 1.0 {
                            ghost_fg = ensure_wcag_contrast(
                                ghost_fg,
                                background_default,
                                extras.wcag_min_contrast.min(3.0),
                            );
                        }
                        let galley = painter.layout_no_wrap(
                            inline_suffix.to_owned(),
                            font.clone(),
                            ghost_fg,
                        );
                        let baseline = row_y + (cell_size.y - galley.size().y).max(0.0) * 0.5;
                        painter
                            .with_clip_rect(clip)
                            .galley(pos2(start_x, baseline), galley, ghost_fg);
                    }
                }
            }
        }
    }
    if !extras.folded_headers.is_empty() && !screen.alternate_screen() {
        let accent = crate::theme::rgb(palette.cursor);
        let badge_font = FontId::monospace((font.size - 1.5).max(9.5));
        let badge_fg = crate::theme::rgb(palette.foreground).gamma_multiply(0.85);
        for (header_abs_row, label) in extras.folded_headers {
            if label.is_empty() {
                continue;
            }
            let Some(rel) = abs_to_vis_row(*header_abs_row) else {
                continue;
            };
            let row_y = snap(rect.top() + (rel as f32) * cell_size.y);
            if row_y + cell_size.y <= visible.top() || row_y >= visible.bottom() {
                continue;
            }
            let gutter_hit = Rect::from_min_max(
                pos2(rect.left() - TERMINAL_LEFT_PADDING, snap(row_y)),
                pos2(rect.left() + 2.0, snap(row_y + cell_size.y)),
            );
            if gutter_hit.is_positive() {
                hits.fold_targets.push((gutter_hit, *header_abs_row));
            }
            let is_folded_chip = label.contains('▶');
            let chip_fg = if is_folded_chip {
                badge_fg
            } else {
                badge_fg.gamma_multiply(0.75)
            };
            let galley = painter.layout_no_wrap(label.clone(), badge_font.clone(), chip_fg);
            let pad_x = 5.0_f32;
            let pill_w = (galley.size().x + pad_x * 2.0).min((rect.width() - 8.0).max(16.0));
            let pill_h = (cell_size.y - 2.0).max(10.0);
            let pill_rect = Rect::from_min_size(
                pos2(snap(rect.right() - pill_w - 4.0), snap(row_y + 1.0)),
                vec2(pill_w, pill_h),
            )
            .intersect(rect);
            if pill_rect.is_positive() {
                let fill = if is_folded_chip {
                    Color32::from_rgba_unmultiplied(24, 34, 28, 225)
                } else {
                    Color32::from_rgba_unmultiplied(20, 28, 24, 175)
                };
                let stroke_color = if is_folded_chip {
                    accent.gamma_multiply(0.55)
                } else {
                    accent.gamma_multiply(0.32)
                };
                painter.rect_filled(pill_rect, 3.0_f32, fill);
                painter.rect_stroke(pill_rect, 3.0_f32, Stroke::new(1.0_f32, stroke_color), egui::StrokeKind::Inside);
                let text_y = pill_rect.top() + (pill_rect.height() - galley.size().y).max(0.0) * 0.5;
                painter
                    .with_clip_rect(pill_rect.shrink2(vec2(2.0, 0.0)))
                    .galley(pos2(pill_rect.left() + pad_x, text_y), galley, chip_fg);
                hits.fold_targets.push((pill_rect, *header_abs_row));
            }
        }
    }
    if let Some((cm_abs_row, cm_col)) = extras.copy_mode_cursor {
        if let Some(rel) = abs_to_vis_row(cm_abs_row) {
            if cols > 0 && rel < usize::from(rows) {
                let vis_row = rel as u16;
                let clamped_col = cm_col.min(cols.saturating_sub(1));
                let visual_col = if projected_rows.is_none() {
                    bidi.map_or(clamped_col, |layout| layout.visual(vis_row, clamped_col))
                } else {
                    clamped_col
                };
                let cm_rect = Rect::from_min_size(
                    pos2(
                        snap(rect.left() + f32::from(visual_col) * cell_size.x),
                        snap(rect.top() + f32::from(vis_row) * cell_size.y),
                    ),
                    cell_size,
                )
                .shrink(0.5_f32);
                if cm_rect.is_positive() {
                    painter.rect_filled(
                        cm_rect,
                        0.0_f32,
                        Color32::from_rgba_unmultiplied(255, 196, 72, 110),
                    );
                    painter.rect_stroke(
                        cm_rect,
                        0.0_f32,
                        Stroke::new(1.5_f32, Color32::from_rgb(255, 196, 72)), egui::StrokeKind::Inside,);
                }
            }
        }
    }
    if let Some(store) = extras.inline_images {
        if store.is_enabled() && !store.is_empty() {
            let img_painter = painter.with_clip_rect(visible);
            let ctx = painter.ctx();
            for entry in store.visible_entries(screen.alternate_screen()) {
                let Some(rel) = abs_to_vis_row(entry.anchor_abs_row) else {
                    continue;
                };
                let anchor_x = snap(rect.left() + f32::from(entry.anchor_col.min(cols)) * cell_size.x);
                let anchor_y = snap(rect.top() + (rel as f32) * cell_size.y);
                let img_w = entry
                    .display_cols
                    .map(|c| f32::from(c) * cell_size.x)
                    .unwrap_or_else(|| (entry.width as f32 / pixels).max(1.0))
                    .min((rect.right() - anchor_x).max(1.0));
                let img_h = entry
                    .display_rows
                    .map(|r| f32::from(r) * cell_size.y)
                    .unwrap_or_else(|| (entry.height as f32 / pixels).max(1.0))
                    .min((rect.bottom() - anchor_y).max(1.0));
                let img_rect = Rect::from_min_size(pos2(anchor_x, anchor_y), vec2(img_w, img_h));
                if !img_rect.intersects(visible) {
                    continue;
                }
                let tex_key = inline_image_texture_key(entry.id);
                let tex: egui::TextureHandle = ctx
                    .data_mut(|data| data.get_temp::<egui::TextureHandle>(tex_key))
                    .unwrap_or_else(|| {
                        let image = egui::ColorImage::from_rgba_unmultiplied(
                            [entry.width as usize, entry.height as usize],
                            &entry.rgba,
                        );
                        let handle = ctx.load_texture(
                            format!("quasar-inline-img-{}", entry.id),
                            image,
                            egui::TextureOptions::LINEAR,
                        );
                        ctx.data_mut(|data| data.insert_temp(tex_key, handle.clone()));
                        handle
                    });
                img_painter.image(
                    tex.id(),
                    img_rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
    }
    hits
}

fn custom_keyword_spans(
    screen: &vt100::Screen,
    row: u16,
    columns: u16,
    keywords: &std::collections::HashSet<String>,
) -> Vec<crate::terminal_highlight::Span> {
    let mut spans = Vec::new();
    let mut word = String::new();
    let mut start = 0u16;
    let color = Color32::from_rgb(206, 169, 255);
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
            if keywords.contains(word.trim_matches('.')) {
                spans.push(crate::terminal_highlight::Span {
                    start,
                    end: column,
                    color,
                });
            }
            word.clear();
        }
    }
    if !word.is_empty() && keywords.contains(word.trim_matches('.')) {
        spans.push(crate::terminal_highlight::Span {
            start,
            end: columns,
            color,
        });
    }
    spans
}

fn paint_link_span_underline(
    painter: &egui::Painter,
    rect: Rect,
    row: u16,
    start_col: u16,
    end_col: u16,
    cell_width: f32,
    underline_y: f32,
    bidi: Option<&crate::terminal_bidi::Layout>,
    hovered: bool,
    accent: Color32,
    muted: Color32,
    snap: impl Fn(f32) -> f32,
) {
    if start_col >= end_col {
        return;
    }
    let stroke = if hovered {
        Stroke::new(1.5_f32, accent)
    } else {
        Stroke::new(1.0_f32, muted)
    };
    let draw_run = |x0: f32, x1: f32| {
        if hovered {
            painter.line_segment([pos2(x0, underline_y), pos2(x1, underline_y)], stroke);
        } else {
            let mut x = x0;
            while x < x1 {
                let seg_end = (x + 4.0).min(x1);
                painter.line_segment([pos2(x, underline_y), pos2(seg_end, underline_y)], stroke);
                x += 6.0;
            }
        }
    };
    if let Some(layout) = bidi {
        for logical_col in start_col..end_col {
            let visual_col = layout.visual(row, logical_col);
            let x0 = snap(rect.left() + f32::from(visual_col) * cell_width);
            let x1 = snap(rect.left() + f32::from(visual_col + 1) * cell_width);
            draw_run(x0, x1);
        }
    } else {
        let x0 = snap(rect.left() + f32::from(start_col) * cell_width);
        let x1 = snap(rect.left() + f32::from(end_col) * cell_width);
        draw_run(x0, x1);
    }
}

pub fn draw_link_preview(painter: &egui::Painter, rect: Rect, font: &FontId, uri: &str) {
    if !rect.is_positive() || uri.is_empty() {
        return;
    }
    let display = if uri.chars().count() > 96 {
        let truncated: String = uri.chars().take(95).collect();
        format!("{truncated}…")
    } else {
        uri.to_owned()
    };
    let preview_font = FontId::monospace((font.size - 1.5).max(10.0));
    let text_color = Color32::from_rgb(232, 240, 234);
    let galley = painter.layout_no_wrap(display, preview_font, text_color);
    let pad = vec2(8.0, 4.0);
    let max_width = (rect.width() - 12.0).max(24.0);
    let box_width = (galley.size().x + pad.x * 2.0).min(max_width);
    let box_height = galley.size().y + pad.y * 2.0;
    let badge_rect = Rect::from_min_size(
        pos2(rect.left() + 6.0, (rect.bottom() - box_height - 6.0).max(rect.top() + 2.0)),
        vec2(box_width, box_height),
    );
    painter.rect_filled(
        badge_rect,
        4.0_f32,
        Color32::from_rgba_unmultiplied(16, 20, 18, 240),
    );
    painter.rect_stroke(
        badge_rect,
        4.0_f32,
        Stroke::new(1.0_f32, Color32::from_rgb(64, 130, 88)), egui::StrokeKind::Inside,);
    let clipped = painter.with_clip_rect(badge_rect.shrink2(vec2(pad.x * 0.5, 0.0)));
    clipped.galley(badge_rect.min + pad, galley, text_color);
}

const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const UP: u8 = 4;
const DOWN: u8 = 8;

fn box_arms(text: &str) -> Option<u8> {
    Some(match text {
        "─" => LEFT | RIGHT,
        "│" => UP | DOWN,
        "┌" => RIGHT | DOWN,
        "┐" => LEFT | DOWN,
        "└" => RIGHT | UP,
        "┘" => LEFT | UP,
        "├" => RIGHT | UP | DOWN,
        "┤" => LEFT | UP | DOWN,
        "┬" => LEFT | RIGHT | DOWN,
        "┴" => LEFT | RIGHT | UP,
        "┼" => LEFT | RIGHT | UP | DOWN,
        _ => return None,
    })
}

fn paint_box_into_mesh(mesh: &mut egui::Mesh, rect: Rect, arms: u8, color: Color32, pixels: f32) {
    let thickness = pixels.round().max(1.) / pixels;
    let center = rect.center();
    let snap = |value: f32| (value * pixels).floor() / pixels;
    let x = snap(center.x - thickness * 0.5);
    let y = snap(center.y - thickness * 0.5);
    if arms & (LEFT | RIGHT) != 0 {
        let left = if arms & LEFT != 0 { rect.left() } else { x };
        let right = if arms & RIGHT != 0 {
            rect.right()
        } else {
            x + thickness
        };
        mesh.add_colored_rect(
            Rect::from_min_max(pos2(left, y), pos2(right, y + thickness)),
            color,
        );
    }
    if arms & UP != 0 {
        mesh.add_colored_rect(
            Rect::from_min_max(pos2(x, rect.top()), pos2(x + thickness, y + thickness)),
            color,
        );
    }
    if arms & DOWN != 0 {
        mesh.add_colored_rect(
            Rect::from_min_max(pos2(x, y), pos2(x + thickness, rect.bottom())),
            color,
        );
    }
}



fn paint_background(
    mesh: &mut egui::Mesh,
    rect: Rect,
    background: Color32,
    selected: bool,
    default: Color32,
    selection: Color32,
) {
    if rect.width() <= 0.0 {
        return;
    }
    if background != default {
        mesh.add_colored_rect(rect, background);
    }
    if selected {
        mesh.add_colored_rect(rect, selection);
    }
}

fn colors_with_theme(cell: &vt100::Cell, palette: &crate::theme::ColorTheme) -> (Color32, Color32) {
    let foreground = color_with_theme(
        cell.fgcolor(),
        crate::theme::rgb(palette.foreground),
        palette,
    );
    let background = color_with_theme(
        cell.bgcolor(),
        crate::theme::rgb(palette.background),
        palette,
    );
    if cell.inverse() {
        (background, foreground)
    } else {
        (foreground, background)
    }
}

fn color_with_theme(
    value: vt100::Color,
    default: Color32,
    palette: &crate::theme::ColorTheme,
) -> Color32 {
    match value {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(index) => {
            let rgb = if index < 16 {
                palette.ansi[index as usize]
            } else if index >= 232 {
                [8 + (index - 232) * 10; 3]
            } else {
                let n = index - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                [level(n / 36), level(n / 6 % 6), level(n % 6)]
            };
            Color32::from_rgb(rgb[0], rgb[1], rgb[2])
        }
    }
}





