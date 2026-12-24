use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Stroke};
use std::time::{Duration, Instant};

pub struct ScreenSaver {
    last_activity: Instant,
    started: Option<Instant>,
}

impl Default for ScreenSaver {
    fn default() -> Self {
        Self {
            last_activity: Instant::now(),
            started: None,
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl ScreenSaver {
    pub fn is_active(&self) -> bool {
        self.started.is_some()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn start(&mut self) {
        self.started = Some(Instant::now());
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        idle_minutes: u16,
        reduced: bool,
        accent: Color32,
    ) -> bool {
        let ctx = &ui.ctx().clone();
        let now = Instant::now();
        let (activity, focused, closing) = ctx.input(|input| {
            let activity = input.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Paste(_)
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::Touch { .. }
                )
            });
            (
                activity,
                input.raw.focused,
                input.viewport().close_requested(),
            )
        });
        if closing {
            self.started = None;
            self.last_activity = now;
            return false;
        }
        if activity || !focused {
            self.last_activity = now;
        }
        if let Some(started) = self.started {
            if activity && now.duration_since(started) >= Duration::from_millis(150) {
                self.started = None;
                ctx.request_repaint();
                return true;
            }
        } else if idle_minutes > 0 && focused {
            let idle = Duration::from_secs(u64::from(idle_minutes) * 60);
            let elapsed = now.duration_since(self.last_activity);
            if elapsed >= idle {
                self.started = Some(now);
            } else {
                ctx.request_repaint_after(idle - elapsed);
            }
        }
        let Some(started) = self.started else {
            return false;
        };
        let time = if reduced {
            0.0
        } else {
            now.duration_since(started).as_secs_f32()
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let (rect, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                draw(ui, rect, time, accent, reduced);
            });
        if !reduced {
            ctx.request_repaint_after(Duration::from_millis(20));
        }
        true
    }
}

fn draw(ui: &egui::Ui, rect: Rect, time: f32, accent: Color32, reduced: bool) {
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(6, 8, 7));
    let center = rect.center();
    let scale = (rect.width().min(rect.height()) / 650.0).clamp(0.35, 1.8);
    let reveal = if reduced {
        1.0
    } else {
        let x = (time / 0.8).clamp(0.0, 1.0);
        1.0 - (1.0 - x).powi(3)
    };
    for ring in (1..=14).rev() {
        let radius = (ring as f32 * 24.0 + 75.0) * scale;
        let opacity = (15 - ring) as f32 * 0.007;
        painter.circle_filled(center, radius, accent.gamma_multiply(opacity * reveal));
    }
    let columns = (rect.width() / 85.0).ceil().clamp(5.0, 23.0) as usize;
    let rows = (rect.height() / 75.0).ceil().clamp(5.0, 17.0) as usize;
    let at = |column: usize, row: usize| {
        let x = column as f32 / (columns - 1) as f32;
        let y = row as f32 / (rows - 1) as f32;
        let phase = time * 0.7 + x * 7.0 + y * 5.0;
        pos2(
            rect.left() + x * rect.width() + phase.sin() * 14.0 * scale,
            rect.top() + y * rect.height() + (phase * 0.8).cos() * 13.0 * scale,
        )
    };
    for row in 0..rows {
        for column in 0..columns {
            let point = at(column, row);
            let distance = point.distance(center) / rect.width().max(rect.height()).max(1.0);
            let opacity = (0.20 - distance * 0.22).clamp(0.035, 0.20) * reveal;
            let stroke = Stroke::new(0.8_f32, accent.gamma_multiply(opacity));
            if column + 1 < columns {
                painter.line_segment([point, at(column + 1, row)], stroke);
            }
            if row + 1 < rows {
                painter.line_segment([point, at(column, row + 1)], stroke);
            }
            if (column + 2 * row) % 5 == 0 {
                let pulse = 0.65 + 0.35 * (time * 1.3 + column as f32 * 0.71 + row as f32).sin();
                painter.circle_filled(
                    point,
                    2.1 * scale,
                    accent.gamma_multiply((opacity + 0.32) * pulse * reveal),
                );
            }
        }
    }
    let title_size = (64.0 * scale).clamp(32.0, 80.0);
    painter.text(
        center + vec2(0.0, -14.0 * scale),
        Align2::CENTER_CENTER,
        "QUASAR",
        FontId::proportional(title_size),
        crate::globe::BRAND_ORANGE.gamma_multiply(reveal),
    );
    let hint_color = Color32::from_rgb(150, 165, 150).gamma_multiply(reveal);
    let hint = painter.layout(
        crate::i18n::text("msg.f9b10e7ce8f48190").to_owned(),
        FontId::proportional(14.0),
        hint_color,
        (rect.width() - 24.0).max(1.0),
    );
    let origin = pos2(
        center.x - hint.size().x / 2.0,
        (rect.bottom() - 24.0 - hint.size().y).max(rect.top()),
    );
    painter
        .with_clip_rect(rect)
        .galley(origin, hint, hint_color);
}


