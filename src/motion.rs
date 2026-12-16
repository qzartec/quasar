use eframe::egui::{self, Color32, Id, Ui};

#[derive(Clone, Copy)]
pub struct Style {
    pub accent: Color32,
    pub reduced: bool,
    pub glow: bool,
}

pub fn progress(ui: &mut Ui, id: Id, fraction: f32, label: String, busy: bool, style: Style) {
    let target = fraction.clamp(0.0, 1.0);
    let duration = if style.reduced || !busy { 0.0 } else { 0.14 };
    let displayed = ui
        .ctx()
        .animate_value_with_time(id, target, duration)
        .min(target)
        .max(0.0);
    let fill = if style.glow && !style.reduced {
        style.accent.gamma_multiply(0.62)
    } else {
        style.accent.gamma_multiply(0.55)
    };
    ui.add(
        egui::ProgressBar::new(displayed)
            .desired_width(ui.available_width().max(120.0))
            .fill(fill)
            .animate(busy && !style.reduced)
            .text(label),
    );
}
