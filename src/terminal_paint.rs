use eframe::egui::{self, pos2, vec2, Color32, FontId, Rect, Stroke};
use std::collections::HashMap;

pub const BACKGROUND: Color32 = Color32::from_rgb(8, 10, 9);


const CURSOR_VISIBLE_SECONDS: f64 = 0.55;

fn cursor_blinks(style: vt100::CursorStyle, ssh: bool, reduced_motion: bool) -> bool {
    use vt100::CursorStyle::*;
    (ssh || !reduced_motion)
        && (matches!(style, BlinkBlock | BlinkUnderline | BlinkVerticalBar)
            || (ssh && style == Default))
}

pub fn draw_cursor(
    painter: &egui::Painter,
    rect: Rect,
    style: vt100::CursorStyle,
    ssh: bool,
    focused: bool,
    reduced_motion: bool,
    time: f64,
) {
    let accent = crate::theme::rgb(crate::theme::active_colors(painter.ctx()).cursor);
    use vt100::CursorStyle::*;
    let rect = rect.shrink(0.75);

    if focused && cursor_blinks(style, ssh, reduced_motion) {
        let phase = time.rem_euclid(1.);
        let visible = phase < CURSOR_VISIBLE_SECONDS;
        let next = if visible { CURSOR_VISIBLE_SECONDS } else { 1. };
        painter
            .ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(next - phase));
        if !visible {
            return;
        }
    }
    if !focused {
        let width = if ssh { 1.5_f32 } else { 1.0_f32 };
        painter.rect_stroke(rect, 0.0, Stroke::new(width, accent));
        return;
    }

    if ssh {
        match style {
            Default | BlinkBlock | SteadyBlock => {
                painter.rect_filled(rect, 0.0, accent.gamma_multiply(0.76));
                painter.rect_stroke(rect, 0.0, Stroke::new(2.0_f32, accent));
            }
            BlinkUnderline | SteadyUnderline => {
                let h = 4.0_f32.min(rect.height());
                let underline = Rect::from_min_max(pos2(rect.left(), rect.bottom() - h), rect.max);
                painter.rect_filled(underline, 0.0, accent);
            }
            BlinkVerticalBar | SteadyVerticalBar => {
                let w = 4.0_f32.min(rect.width());
                let bar = Rect::from_min_size(rect.min, vec2(w, rect.height()));
                painter.rect_filled(bar, 0.0, accent);
            }
        }
        return;
    }

    if style == Default {
        painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, accent));
        return;
    }

    match style {
        BlinkUnderline | SteadyUnderline => {
            let underline = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.max);
            painter.rect_filled(underline, 0.0, accent);
        }
        BlinkVerticalBar | SteadyVerticalBar => {
            let bar = Rect::from_min_size(rect.min, vec2(2.0, rect.height()));
            painter.rect_filled(bar, 0.0, accent);
        }
        BlinkBlock | SteadyBlock => {
            painter.rect_filled(rect, 0.0, accent.gamma_multiply(0.38));
            painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, accent));
        }
        Default => {}
    }
}

pub fn draw(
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
) {
    use crate::ssh_options::Highlight;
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
    let background_default = crate::theme::rgb(palette.background);
    let selection_color = crate::theme::rgb(palette.selection).gamma_multiply(0.65);
    let (rows, cols) = grid;
    painter.rect_filled(rect, 4.0, background_default);
    let is_selected = |row, col| selection.is_some_and(|selection| selection.contains(row, col));
    let mut galleys = HashMap::new();
    let pixels = painter.ctx().pixels_per_point();
    let snap = |value: f32| (value * pixels).round() / pixels;
    let visible = painter.clip_rect().intersect(rect);
    for row in 0..rows {
        let y = rect.top() + f32::from(row) * cell_size.y;
        if y + cell_size.y <= visible.top() || y >= visible.bottom() {
            continue;
        }
        let spans = if !screen.alternate_screen() && !plain {
            crate::terminal_highlight::row_with_keywords(screen, row, cols, highlight, &keywords)
        } else {
            Vec::new()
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
        let background_index = painter.add(egui::Shape::Noop);
        let mut fills = egui::Mesh::default();
        let mut col = 0;
        while col < cols {
            let logical = bidi.map_or(col, |layout| layout.logical(row, col));
            let Some(cell) = screen.cell(row, logical) else {
                break;
            };
            let rectangular = selection.is_some_and(|selection| selection.rectangular);
            let selection_col = if rectangular { col } else { logical };
            let ligature = bidi.and_then(|layout| {
                let ligature = layout.ligature(row, logical)?;
                let next = layout.logical(row, col + 1);
                let next_cell = screen.cell(row, next)?;
                let next_selection_col = if rectangular { col + 1 } else { next };
                let same_selection =
                    is_selected(row, selection_col) == is_selected(row, next_selection_col);
                (same_selection
                    && colors_with_theme(cell, &palette) == colors_with_theme(next_cell, &palette)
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
            let (mut foreground, background) = colors_with_theme(cell, &palette);
            if cell.fgcolor() == vt100::Color::Default
                && cell.bgcolor() == vt100::Color::Default
                && !cell.inverse()
            {
                let index = spans.partition_point(|span| span.end <= logical);
                if let Some(span) = spans.get(index).filter(|span| span.start <= logical) {
                    foreground = span.color;
                }
            }
            let selected = if ligature.is_some() {
                is_selected(row, selection_col)
            } else {
                (selection_col..selection_col + span).any(|index| is_selected(row, index))
            };
            let (start, previous, previous_selection) = background_run;
            if (background, selected) != (previous, previous_selection) {
                paint_background(
                    &mut fills,
                    row_rect(start, col),
                    previous,
                    previous_selection,
                    background_default,
                    selection_color,
                );
                background_run = (col, background, selected);
            }
            let glyph_rect = row_rect(col, col + span);
            if !cell.is_wide_continuation() {
                let original = cell.contents();
                let text = ligature.unwrap_or_else(|| {
                    bidi.map_or(original, |layout| layout.display(row, logical, original))
                });
                if !text.is_empty() || cell.underline() {
                    let glyph_painter = painter.with_clip_rect(glyph_rect.intersect(rect));
                    if let Some(arms) = box_arms(text) {
                        paint_box(&glyph_painter, glyph_rect, arms, foreground, pixels);
                    } else if !text.is_empty() && text != " " {
                        let key = (text.to_owned(), foreground, cell.italic());
                        let galley = galleys
                            .entry(key.clone())
                            .or_insert_with(|| {
                                let mut job = egui::text::LayoutJob::default();
                                job.append(
                                    &key.0,
                                    0.0,
                                    egui::TextFormat {
                                        font_id: font.clone(),
                                        color: foreground,
                                        italics: cell.italic(),
                                        ..Default::default()
                                    },
                                );
                                painter.layout_job(job)
                            })
                            .clone();
                        let baseline =
                            glyph_rect.top() + (cell_size.y - galley.size().y).max(0.0) * 0.5;
                        let x = if ligature.is_some() {
                            (glyph_rect.right() - galley.size().x).max(glyph_rect.left())
                        } else {
                            glyph_rect.left()
                        };
                        let origin = pos2(x, baseline);
                        if cell.bold() {
                            glyph_painter.galley(
                                origin + vec2(0.45, 0.0),
                                galley.clone(),
                                foreground,
                            );
                        }
                        glyph_painter.galley(origin, galley, foreground);
                    }
                    if cell.underline() {
                        let underline = glyph_rect.bottom() - 2.0;
                        glyph_painter.line_segment(
                            [
                                pos2(glyph_rect.left(), underline),
                                pos2(glyph_rect.right(), underline),
                            ],
                            Stroke::new(1.0, foreground),
                        );
                    }
                }
            }
            col += span;
        }
        let (start, background, selected) = background_run;
        paint_background(
            &mut fills,
            row_rect(start, col),
            background,
            selected,
            background_default,
            selection_color,
        );
        if !fills.is_empty() {
            painter.set(background_index, egui::Shape::mesh(fills));
        }
    }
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

fn paint_box(painter: &egui::Painter, rect: Rect, arms: u8, color: Color32, pixels: f32) {
    let thickness = pixels.round().max(1.) / pixels;
    let center = rect.center();
    let snap = |value: f32| (value * pixels).floor() / pixels;
    let x = snap(center.x - thickness * 0.5);
    let y = snap(center.y - thickness * 0.5);
    let mut mesh = egui::Mesh::default();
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
    painter.add(egui::Shape::mesh(mesh));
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





