use eframe::egui::{self, Color32, Id, Response, Stroke, Ui};
use std::time::Duration;

#[derive(Clone, Copy)]
pub struct Style {
    pub accent: Color32,
    pub reduced: bool,
    pub glow: bool,
}

#[derive(Clone, Default)]
struct Reveal {
    revision: Option<u64>,
    since: f64,
}

pub fn reveal<R>(
    ui: &mut Ui,
    id: Id,
    revision: u64,
    style: Style,
    contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let now = ui.input(|input| input.time);
    let since = ui.ctx().data_mut(|data| {
        let state = data.get_temp_mut_or_default::<Reveal>(id);
        if state.revision != Some(revision) {
            state.revision = Some(revision);
            state.since = now;
        }
        state.since
    });
    let progress = if style.reduced {
        1.0
    } else {
        ((now - since) / 0.22).clamp(0.0, 1.0) as f32
    };
    if progress < 1.0 {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
    }
    ui.scope(|ui| {
        ui.set_opacity(0.35 + 0.65 * (1.0 - (1.0 - progress).powi(3)));
        contents(ui)
    })
    .inner
}

pub fn file_row(ui: &mut Ui, id: Id, selected: bool, label: String, style: Style) -> Response {
    ui.push_id(id, |ui| {
        let (row_rect, response) = ui.allocate_exact_size(
            egui::vec2(
                ui.available_width(),
                ui.spacing()
                    .interact_size
                    .y
                    .max(ui.text_style_height(&egui::TextStyle::Body) + 12.0),
            ),
            egui::Sense::click(),
        );
        if !ui.is_rect_visible(row_rect) {
            return response;
        }
        let hover = if style.reduced {
            if response.hovered() {
                1.0
            } else {
                0.0
            }
        } else {
            ui.ctx()
                .animate_bool(response.id.with("hover"), response.hovered())
        };
        let active = if style.reduced {
            if selected {
                1.0
            } else {
                0.0
            }
        } else {
            ui.ctx()
                .animate_bool(response.id.with("selection"), selected)
        };
        let rect = row_rect.shrink(1.0);
        let painter = ui.painter_at(row_rect.shrink(0.5));
        let text_color = ui
            .style()
            .interact_selectable(&response, selected)
            .text_color();
        painter.text(
            egui::pos2(row_rect.left() + 10.0, row_rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::TextStyle::Body.resolve(ui.style()),
            text_color,
        );
        if hover > 0.0 {
            painter.rect_stroke(
                rect,
                5.0,
                Stroke::new(1.0_f32, style.accent.gamma_multiply(hover * 0.5)),
            );
            if style.glow {
                painter.rect_stroke(
                    rect,
                    6.0,
                    Stroke::new(2.0_f32, style.accent.gamma_multiply(hover * 0.06)),
                );
            }
        }
        if active > 0.0 {
            let center = egui::pos2(rect.left() + 1.5, rect.center().y);
            let half = (rect.height() * 0.5 - 4.0).max(0.0) * active;
            painter.line_segment(
                [
                    center - egui::vec2(0.0, half),
                    center + egui::vec2(0.0, half),
                ],
                Stroke::new(2.5_f32, style.accent.gamma_multiply(active)),
            );
        }
        if response.has_focus() {
            painter.rect_stroke(rect, 5.0, Stroke::new(1.5_f32, style.accent));
        }
        response
    })
    .inner
}

pub fn section(ui: &mut Ui, title: &str, detail: &str, busy: bool, style: Style) {
    ui.horizontal_wrapped(|ui| {
        ui.heading(title);
        ui.label(egui::RichText::new(detail).small().color(if busy {
            style.accent
        } else {
            ui.visuals().weak_text_color()
        }));
    });
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 3.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, style.accent.gamma_multiply(0.1));
    if busy {
        let width = (rect.width() * 0.25).max(12.0).min(rect.width());
        let phase = if style.reduced {
            0.5
        } else {
            (ui.input(|input| input.time) * 0.65).fract() as f32
        };
        let left = rect.left() - width + (rect.width() + width) * phase;
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(left, rect.top()),
                egui::vec2(width, rect.height()),
            ),
            2.0,
            style.accent,
        );
        if !style.reduced {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
    }
}

pub fn progress(ui: &mut Ui, id: Id, fraction: f32, label: String, busy: bool, style: Style) {
    let target = fraction.clamp(0.0, 1.0);
    let duration = if style.reduced || !busy { 0.0 } else { 0.14 };
    let displayed = ui
        .ctx()
        .animate_value_with_time(id, target, duration)
        .min(target)
        .max(0.0);
    ui.add(
        egui::ProgressBar::new(displayed)
            .desired_width(ui.available_width().max(120.0))
            .fill(style.accent.gamma_multiply(0.55))
            .animate(busy && !style.reduced)
            .text(label),
    );
}
