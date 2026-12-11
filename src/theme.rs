#[path = "theme_colors.rs"]
mod colors;
use crate::storage;
pub use colors::{active_colors, rgb, ColorTheme, SyntaxColors};
use eframe::egui::{self, Color32, FontId, Pos2, RichText, Stroke};

pub(crate) fn style_scrollbars(style: &mut egui::Style) {
    style.spacing.scroll.foreground_color = false;
    style.visuals.extreme_bg_color = Color32::from_gray(18);
    style.visuals.widgets.inactive.bg_fill = Color32::from_gray(60);
    style.visuals.widgets.hovered.bg_fill = Color32::from_gray(70);
    style.visuals.widgets.active.bg_fill = Color32::from_gray(55);
}
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    reduced_motion: bool,
    glow: bool,
    terminal_font: f32,
    palette: usize,
    screensaver_minutes: u16,
    terminal_highlight: bool,
    terminal_bidi: bool,
    scrollback_lines: usize,
    terminal_bell: bool,
    terminal_bell_sound: bool,
    terminal_answerback: String,
    color_theme: String,
    colors_configured: bool,
    custom_themes: Vec<ColorTheme>,
    welcome_matrix: bool,
    command_history_panel: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            reduced_motion: false,
            glow: true,
            terminal_font: 15.0,
            palette: 0,
            screensaver_minutes: 0,
            terminal_highlight: false,
            terminal_bidi: false,
            scrollback_lines: 10_000,
            terminal_bell: true,
            terminal_bell_sound: false,
            terminal_answerback: String::new(),
            color_theme: "qzartec основная".into(),
            colors_configured: false,
            custom_themes: Vec::new(),
            welcome_matrix: false,
            command_history_panel: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupStep {
    Language,
    Theme,
}

impl SetupStep {
    fn window(self) -> (&'static str, [f32; 2]) {
        match self {
            Self::Language => ("first-launch-language", [616., 330.]),
            Self::Theme => ("first-launch-theme", [700., 272.]),
        }
    }
}

const WELCOME_MOTION_FILE: &str = "welcome-motion-paused.json";

pub struct Appearance {
    pub visible: bool,
    wizard_step: Option<SetupStep>,
    wizard_initial_theme: Option<String>,
    welcome_paused: Option<bool>,
    preferences: Preferences,
    snapshot: storage::JsonSnapshot,
    corrupt_on_disk: bool,
    error: String,
    color_file: colors::FileState,
    matrix: crate::matrix_servers::Scene,
    pending_save: bool,
}

fn sanitize_preferences(preferences: &mut Preferences) {
    if !preferences.terminal_font.is_finite() {
        preferences.terminal_font = 15.0;
    }
    preferences.terminal_font = preferences.terminal_font.clamp(12.0, 26.0);
    preferences.palette = preferences.palette.min(2);
    preferences.screensaver_minutes = preferences.screensaver_minutes.min(60);
    preferences.scrollback_lines = preferences.scrollback_lines.min(50_000);
    sanitize_answerback(&mut preferences.terminal_answerback);
    let mut names: std::collections::HashSet<String> =
        colors::presets().into_iter().map(|t| t.name).collect();
    preferences
        .custom_themes
        .retain(|t| t.validate().is_ok() && names.insert(t.name.clone()));
}

impl Appearance {
    pub fn new(ctx: &egui::Context) -> Self {
        let (snapshot, loaded) = storage::JsonSnapshot::load::<Preferences>("appearance.json");
        let corrupt_on_disk = loaded.is_err();
        let (mut preferences, error) = match loaded {
            Ok(preferences) => (preferences, String::new()),
            Err(e) => (Preferences::default(), format!("{e:#}")),
        };
        sanitize_preferences(&mut preferences);
        let appearance = Self {
            visible: false,
            wizard_step: None,
            wizard_initial_theme: None,
            welcome_paused: storage::load(WELCOME_MOTION_FILE).unwrap_or_default(),
            preferences,
            snapshot,
            corrupt_on_disk,
            error,
            color_file: colors::FileState::default(),
            matrix: Default::default(),
            pending_save: false,
        };
        appearance.apply(ctx);
        appearance
    }

    pub(crate) fn reload_welcome_layout(&self) {
        self.matrix.reload_layout();
    }

    pub(crate) fn reload_external(&mut self, ctx: &egui::Context) -> bool {
        if self.pending_save {
            return false;
        }
        let (snapshot, loaded) = storage::JsonSnapshot::load::<Preferences>("appearance.json");
        if let Ok(mut preferences) = loaded {
            sanitize_preferences(&mut preferences);
            self.preferences = preferences;
            self.snapshot = snapshot;
            self.corrupt_on_disk = false;
            self.error.clear();
        }
        if let Ok(paused) = storage::load::<Option<bool>>(WELCOME_MOTION_FILE) {
            self.welcome_paused = paused;
        }
        self.apply(ctx);
        true
    }

    pub fn open_if_colors_unconfigured(&mut self) {
        let defaults = Preferences::default();
        self.wizard_step = (storage::path("appearance.json").is_ok_and(|p| !p.exists())
            && !self.preferences.colors_configured
            && self.preferences.color_theme == defaults.color_theme
            && self.preferences.palette == defaults.palette
            && self.preferences.custom_themes.is_empty()).then_some(SetupStep::Language);
        if self.wizard_step.is_some() {
            self.wizard_initial_theme = Some(self.preferences.color_theme.clone());
        }
    }

    pub fn open_setup(&mut self) {
        if self.wizard_step.is_none() {
            self.wizard_initial_theme = Some(self.preferences.color_theme.clone());
            self.wizard_step = Some(SetupStep::Language);
        }
    }

    pub fn close_setup(&mut self) {
        if let Some(previous) = self.wizard_initial_theme.take() {
            self.preferences.color_theme = previous;
        }
        self.wizard_step = None;
    }

    pub fn setup_open(&self) -> bool {
        self.wizard_step.is_some()
    }

    pub fn accent(&self) -> Color32 {
        match self.preferences.palette {
            1 => Color32::from_rgb(139, 232, 182),
            2 => Color32::from_rgb(196, 222, 110),
            _ => Color32::from_rgb(198, 242, 78),
        }
    }

    pub fn font_size(&self) -> f32 {
        self.preferences.terminal_font
    }
    pub fn reduced_motion(&self) -> bool {
        self.preferences.reduced_motion
    }
    pub fn motion_style(&self) -> crate::motion::Style {
        crate::motion::Style {
            accent: self.accent(),
            reduced: self.reduced_motion(),
            glow: self.preferences.glow,
        }
    }
    pub fn screensaver_minutes(&self) -> u16 {
        self.preferences.screensaver_minutes
    }
    pub fn terminal_highlight(&self) -> bool {
        self.preferences.terminal_highlight
    }
    pub fn terminal_bidi(&self) -> bool {
        self.preferences.terminal_bidi
    }
    pub fn scrollback_lines(&self) -> usize {
        self.preferences.scrollback_lines
    }
    pub fn terminal_bell(&self) -> bool {
        self.preferences.terminal_bell
    }
    pub fn terminal_bell_sound(&self) -> bool {
        self.preferences.terminal_bell_sound
    }
    pub fn terminal_answerback(&self) -> &str {
        &self.preferences.terminal_answerback
    }
    pub fn command_history_panel(&self) -> bool {
        self.preferences.command_history_panel
    }
    pub fn set_command_history_panel(&mut self, enabled: bool) {
        self.preferences.command_history_panel = enabled;
        self.save_preferences();
    }
    fn save_preferences(&mut self) {
        let result = if self.corrupt_on_disk {
            self.snapshot
                .replace_with_backup("appearance.json", &self.preferences)
                .map(|_| {
                    self.corrupt_on_disk = false;
                })
        } else {
            self.snapshot.save("appearance.json", &self.preferences)
        };
        match result {
            Ok(()) => self.error.clear(),
            Err(e) => self.error = format!("{e:#}"),
        }
    }

    pub fn tab_indicator(&self, ui: &egui::Ui, response: &egui::Response, active: bool) {
        let progress = if self.reduced_motion() {
            if active {
                1.0
            } else {
                0.0
            }
        } else {
            ui.ctx()
                .animate_bool(response.id.with("active-indicator"), active)
        };
        if progress <= 0.0 {
            return;
        }
        let rect = response.rect;
        let half_width = (rect.width() * 0.5 - 4.0).max(0.0) * progress;
        let center = Pos2::new(rect.center().x, rect.bottom() - 1.5);
        ui.painter().line_segment(
            [
                center - egui::vec2(half_width, 0.0),
                center + egui::vec2(half_width, 0.0),
            ],
            Stroke::new(2.0_f32, self.accent().gamma_multiply(progress)),
        );
    }

    fn apply(&self, ctx: &egui::Context) {
        colors::publish(ctx, self.selected_colors());
        ctx.set_theme(egui::ThemePreference::Dark);
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
        let mut style = (*ctx.style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = Color32::BLACK;
        style.visuals.window_fill = Color32::BLACK;
        style_scrollbars(&mut style);
        style.visuals.faint_bg_color = Color32::from_rgb(17, 22, 19);
        style.visuals.code_bg_color = Color32::from_rgb(12, 16, 13);
        style.visuals.override_text_color = Some(Color32::from_rgb(226, 234, 224));
        style.visuals.hyperlink_color = self.accent();
        style.visuals.widgets.inactive.bg_stroke =
            Stroke::new(1.0_f32, crate::ui_widgets::BUTTON_BORDER);
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(20, 26, 22);
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(30, 38, 32);
        style.visuals.widgets.active.weak_bg_fill = Color32::from_rgb(42, 54, 44);
        style.visuals.widgets.noninteractive.bg_stroke =
            Stroke::new(1.0_f32, Color32::from_rgb(38, 46, 40));
        style.visuals.selection.bg_fill = self.accent().gamma_multiply(0.22);
        style.visuals.selection.stroke = Stroke::new(1.0_f32, self.accent());
        style.visuals.widgets.hovered.bg_stroke =
            Stroke::new(1.0_f32, Color32::from_rgb(48, 91, 56));
        style.visuals.widgets.active.bg_stroke =
            Stroke::new(1.0_f32, Color32::from_rgb(58, 105, 64));
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Heading, FontId::proportional(18.0));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, FontId::monospace(14.0));
        style.spacing.item_spacing = egui::vec2(crate::ui_widgets::GAP, crate::ui_widgets::GAP);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.interact_size = egui::vec2(40.0, crate::ui_widgets::CONTROL);
        style.spacing.window_margin = egui::Margin::same(12.0);
        style.visuals.widgets.inactive.expansion = 0.0;
        style.visuals.widgets.hovered.expansion = 0.0;
        style.visuals.widgets.active.expansion = 0.0;
        style.animation_time = if self.preferences.reduced_motion {
            0.0
        } else {
            0.18
        };
        ctx.set_style(style);
    }

    pub fn show_settings(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        fonts: &mut crate::terminal_fonts::Manager,
    ) {
        if let Some(step) = self.wizard_step {
            let mut open = true;
            let (id, size) = step.window();
            crate::ui_dialogs::Window::new("msg.c407960b916f3446")
                .id(egui::Id::new(id))
                .open(&mut open)
                .modal(true)
                .modal_min_width(size[0])
                .body_scroll(false)
                .default_size(size)
                .show(ctx, |ui| {
                    match step {
                        SetupStep::Language => {
                            if let Some(language) = self.setup_language_step(ui) {
                                crate::i18n::select(language);
                                self.wizard_step = Some(SetupStep::Theme);
                            }
                        }
                        SetupStep::Theme => {
                            if self.setup_theme_step(ui).clicked() {
                                self.preferences.colors_configured = true;
                                self.save_preferences();
                                if self.error.is_empty() {
                                    self.wizard_initial_theme = None;
                                    self.wizard_step = None;
                                }
                            }
                        }
                    }
                });
            if !open {
                if let Some(previous) = self.wizard_initial_theme.take() {
                    self.preferences.color_theme = previous;
                    self.apply(ctx);
                }
                self.wizard_step = None;
            }
            if self.wizard_step != Some(step) {
                ctx.request_repaint();
            }
            return;
        }
        let file_changed = self.poll_color_file(ctx);
        if !self.visible {
            self.cancel_color_file();
            return;
        }
        let mut open = true;
        let mut changed = file_changed;
        if file_changed {
            self.preferences.colors_configured = true;
        }
        let mut close = false;
        crate::ui_dialogs::Window::new("msg.c407960b916f3446")
            .open(&mut open)
            .default_size([960.0, 540.0])
            .show(ctx, |ui| {
                let column_count = if ui.available_width() >= 780.0 { 2 } else { 1 };
                crate::ui_widgets::resizable_columns(
                    ui,
                    "appearance-settings",
                    column_count,
                    |columns| {
                        let ui = &mut columns[0];
                        ui.heading(crate::i18n::text("msg.9f1a6c2dbf7a7be0"));
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.reduced_motion,
                                crate::i18n::text("msg.90d1dc08bc5b7140"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.glow,
                                crate::i18n::text("msg.8c82707b7599418b"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.terminal_highlight,
                                crate::i18n::text("msg.5efead21b239b22e"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.terminal_bidi,
                                crate::i18n::text("msg.87860836cb0f283e"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.terminal_bell,
                                crate::i18n::text("msg.db60d7de55f29af6"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.terminal_bell_sound,
                                crate::i18n::text("msg.ee8701bfa1e85e09"),
                            )
                            .changed();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(crate::i18n::text("msg.d40c02ab29558d56"));
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut self.preferences.scrollback_lines)
                                        .range(0..=50_000),
                                )
                                .changed();
                        });
                        if ui
                            .add(
                                egui::TextEdit::singleline(
                                    &mut self.preferences.terminal_answerback,
                                )
                                .hint_text(crate::i18n::text("msg.a915f0d70f72447d"))
                                .char_limit(64),
                            )
                            .on_hover_text(crate::i18n::text("msg.08f5defc0180dc5f"))
                            .changed()
                        {
                            sanitize_answerback(&mut self.preferences.terminal_answerback);
                            changed = true;
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label(crate::i18n::text("msg.b29d9cbe96343597"));
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut self.preferences.screensaver_minutes)
                                        .range(0..=60),
                                )
                                .on_hover_text(crate::i18n::text("msg.3e0cad407b0a95af"))
                                .changed();
                        });
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.9eade6e36d2b40c3"));
                            let width = ui.available_width();
                            let number_width = ui.spacing().interact_size.x + ui.spacing().item_spacing.x;
                            let show_value = width >= number_width + 64.;
                            ui.spacing_mut().slider_width = if show_value { width - number_width } else { width }.max(24.);
                            let response = ui.add(
                                egui::Slider::new(&mut self.preferences.terminal_font, 12.0..=26.0)
                                    .show_value(show_value),
                            );
                            changed |= response.on_hover_text(self.preferences.terminal_font.to_string()).changed();
                        });
                        ui.label(crate::i18n::text("msg.2c1fc844a6033a3d"));
                        ui.horizontal_wrapped(|ui| {
                            for (index, name) in [
                                crate::i18n::text("msg.9b575772933f13f1"),
                                crate::i18n::text("msg.b194fa317f174e4f"),
                                crate::i18n::text("msg.3fb83fa8d7a33208"),
                            ]
                            .iter()
                            .enumerate()
                            {
                                if ui.selectable_value(&mut self.preferences.palette, index, *name).clicked() {
                                    self.preferences.colors_configured = true;
                                    changed = true;
                                }
                            }
                        });
                        let colors = &mut columns[column_count - 1];
                        if column_count == 1 {
                            colors.separator();
                        }
                        if self.color_settings(colors) {
                            self.preferences.colors_configured = true;
                            changed = true;
                        }
                        colors.separator();
                        fonts.system_settings(colors);
                    },
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("user@server:~$ ")
                        .monospace()
                        .size(self.preferences.terminal_font)
                        .color(self.accent()),
                );
                crate::ui_widgets::error_notification(ui, &self.error);
                crate::ui_widgets::right_actions(ui, |ui| {
                    close = ui
                        .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                        .clicked();
                });
            });
        if close && !self.preferences.colors_configured {
            self.preferences.colors_configured = true;
            changed = true;
        }
        self.visible = open && !close;
        if self.visible {
            self.start_color_picker(ctx, broker);
        } else {
            self.cancel_color_file();
        }
        if changed {
            self.apply(ctx);
            self.pending_save = true;
        }
        if self.pending_save && (!self.visible || !ctx.input(|input| input.pointer.any_down())) {
            self.pending_save = false;
            self.save_preferences();
        }
    }

    fn welcome_motion_reduced(&self) -> bool {
        self.welcome_paused.unwrap_or(self.preferences.reduced_motion)
    }

    fn setup_language_step(&mut self, ui: &mut egui::Ui) -> Option<crate::i18n::Language> {
        let checkbox_height = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let height = (ui.available_height() - checkbox_height).max(1.0);
        let reduced = self.welcome_motion_reduced();
        let selection = ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| setup_language(ui, reduced),
        ).inner;
        let mut animated = !reduced;
        if ui.checkbox(&mut animated, crate::i18n::text("msg.62af90477d2627ca")).changed() {
            match storage::save(WELCOME_MOTION_FILE, &!animated) {
                Ok(()) => {
                    self.welcome_paused = Some(!animated);
                    self.error.clear();
                    ui.ctx().request_repaint();
                }
                Err(error) => self.error = error.to_string(),
            }
        }
        if !self.error.is_empty() {
            crate::ui_widgets::error_notification(ui, &self.error);
        }
        selection
    }

    fn setup_theme_step(&mut self, ui: &mut egui::Ui) -> egui::Response {
        crate::ui_widgets::error_notification(ui, &self.error);
        let footer_space = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let available = (ui.available_height() - footer_space).max(1.0);
        self.setup_theme(ui, available);
        crate::ui_widgets::right_actions(ui, |ui| {
            crate::ui_widgets::primary_action(ui, crate::i18n::text("msg.38aa0ac1ffe1a361"))
        }).inner
    }

    fn setup_theme(&mut self, ui: &mut egui::Ui, available: f32) {
        let count = if ui.available_width() >= 400. { 2 } else { 1 };
        crate::ui_widgets::resizable_columns_with_defaults(
            ui, "first-launch-theme-preview", count, &[0.30, 0.70], |columns| {
                let list_area = if count == 2
                    && available >= 175.
                    && columns[1].available_width() >= 260.
                {
                    let preview = &mut columns[1];
                    let top = preview.cursor().top();
                    preview.spacing_mut().item_spacing.y = 3.;
                    colors::theme_preview(preview, &self.selected_colors(), false);
                    (preview.min_rect().bottom() - top).min(available)
                } else {
                    available
                };
                let list = &mut columns[0];
                let top = list.cursor().top();
                list.label(RichText::new(crate::i18n::text("msg.cb48657c28c07c62")).strong());
                let list_height = (list_area - (list.cursor().top() - top)).max(1.);
                egui::ScrollArea::vertical()
                    .id_salt("first-launch-theme-list")
                    .max_height(list_height)
                    .auto_shrink([false, false])
                    .show(list, |ui| {
                        for theme in colors::presets() {
                            if ui.selectable_label(self.preferences.color_theme == theme.name, &theme.name).clicked() {
                                self.preferences.color_theme = theme.name;
                                self.apply(ui.ctx());
                            }
                        }
                    });
            });
    }

    pub fn welcome(
        &mut self,
        ui: &mut egui::Ui,
        servers: &[crate::matrix_servers::ServerTarget],
    ) -> Option<usize> {
        let reduced = self.welcome_motion_reduced();
        self.matrix.show(
            ui,
            reduced,
            self.preferences.glow,
            servers,
        )
    }
}

impl Drop for Appearance {
    fn drop(&mut self) {
        if self.pending_save {
            self.pending_save = false;
            self.save_preferences();
        }
    }
}

fn setup_language(ui: &mut egui::Ui, reduced_motion: bool) -> Option<crate::i18n::Language> {
    use crate::i18n::Language;
    use egui::{vec2, Align2, Color32, FontId, Rect, Sense, Stroke};
    use std::f32::consts::TAU;

    ui.heading(crate::i18n::text("msg.9089a73112cc819e"));
    let width = ui.available_width().max(1.);
    let height = ui.available_height().min(ui.clip_rect().bottom() - ui.cursor().top()).max(1.);
    let card = vec2((width * 0.19).min(116.), (height * 0.18).min(46.));
    let orbit = (vec2(width, height) * 0.5 - card * 1.12 - vec2(5., 5.)).max(egui::Vec2::ZERO);
    let (_, canvas) = ui.allocate_space(vec2(width, height));
    let id = ui.id().with("language-orbit");
    let dt = ui.input(|input| input.stable_dt).min(0.05);
    let (mut angle, previous_hover) = ui.data(|data| {
        data.get_temp::<(f32, Option<usize>)>(id)
            .unwrap_or_default()
    });
    if !reduced_motion && previous_hover.is_none() {
        angle = (angle + dt * TAU / 42.) % TAU;
    }
    let center = canvas.center();
    let painter = ui
        .painter()
        .with_clip_rect(canvas.intersect(ui.clip_rect()));
    painter.rect_filled(canvas, 0., Color32::BLACK);
    const GLYPHS: [&str; 26] = [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "F", "Z",
        "ア", "カ", "キ", "サ", "シ", "テ", "ナ", "ハ", "マ", "ラ", "ヨ", "ヲ", "ン",
    ];
    let time = ui.input(|input| input.time);
    let tick = if reduced_motion { 0 } else { (time * 14.) as usize };
    for row in 0..(height / 18.) as usize {
        for column in 0..(width / 16.) as usize {
            let seed = (row * 89 + column * 43) ^ (row * column * 23);
            let glyph = GLYPHS[(seed + tick / (1 + seed % 3) * (1 + seed % 5)) % GLYPHS.len()];
            painter.text(
                canvas.min + vec2(8. + 16. * column as f32, 9. + 18. * row as f32),
                Align2::CENTER_CENTER,
                glyph,
                FontId::monospace(11.),
                Color32::from_gray(34 + (seed % 22) as u8),
            );
        }
    }

    let count = Language::ALL.len();
    let mut chips: Vec<_> = Language::ALL
        .into_iter()
        .enumerate()
        .map(|(index, language)| {
            let (depth, x) = (angle + TAU * index as f32 / count as f32).sin_cos();
            let position = center + vec2(orbit.x * x, orbit.y * depth);
            (index, language, depth, position)
        })
        .collect();
    chips.sort_by(|a, b| {
        (Some(a.0) == previous_hover)
            .cmp(&(Some(b.0) == previous_hover))
            .then_with(|| a.2.total_cmp(&b.2))
    });
    let mut hovered = None;
    let mut selection = None;
    for (index, language, depth, position) in chips {
        let chip_id = id.with(index);
        let rest = card * (0.94 + 0.16 * depth);
        let previous_scale = ui.data(|data| data.get_temp::<f32>(chip_id).unwrap_or(1.));
        let rect = Rect::from_center_size(position, rest * previous_scale);
        let label = language.native_name();
        let response = ui
            .interact(rect, chip_id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        if response.hovered() {
            hovered = Some(index);
        }
        if response.clicked() {
            selection = Some(language);
        }
        let progress = if reduced_motion {
            if response.hovered() {
                1.
            } else {
                0.
            }
        } else {
            ui.ctx()
                .animate_bool_with_time(chip_id.with("zoom"), response.hovered(), 0.26)
        };
        let scale = 1. + progress;
        ui.data_mut(|data| data.insert_temp(chip_id, scale));
        let size = rest * scale;
        let active =
            response.hovered() || response.has_focus() || crate::i18n::language() == language;
        let edge = if active {
            Color32::from_rgb(111, 242, 183)
        } else {
            Color32::from_rgb(49, 134, 113)
        };
        let fill = if active {
            Color32::from_rgb(23, 72, 58)
        } else {
            Color32::from_rgb(13, 40, 38)
        };
        let bubble = Rect::from_center_size(position, size);
        let rounding = (size.y * 0.28).min(14.);
        painter.rect_filled(bubble.translate(vec2(0., 3.)), rounding, Color32::BLACK);
        painter.rect(bubble, rounding, fill, Stroke::new(1.5, edge));
        let font = FontId::proportional((rest.y * 0.38).min(15.) * scale);
        let text = painter.layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE);
        let font = FontId::proportional(font.size * (size.x * 0.8 / text.size().x.max(1.)).min(1.));
        painter.text(position, Align2::CENTER_CENTER, label, font, Color32::WHITE);
    }
    ui.data_mut(|data| data.insert_temp(id, (angle, hovered)));
    if !reduced_motion {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
    selection
}

pub(crate) fn welcome_credits(ui: &mut egui::Ui, welcome: bool, reduced: bool) {
    let id = egui::Id::new("welcome-credits-start");
    let initial = crate::i18n::text("msg.7a24980c0825c96c");
    if !welcome {
        ui.data_mut(|data| data.remove::<f64>(id));
        ui.small(initial);
        return;
    }
    let now = ui.input(|input| input.time);
    let elapsed = ui.data_mut(|data| {
        let started = data.get_temp::<f64>(id).unwrap_or(now);
        data.insert_temp(id, started);
        (now - started).max(0.)
    });
    const PERIOD: f64 = 5.;
    const FLIGHT: f64 = 0.38;
    let phase = elapsed % PERIOD;
    let second_credit = (elapsed / PERIOD) as u64 % 2 == 1;
    let font = egui::TextStyle::Small.resolve(ui.style());
    let color = ui.visuals().text_color();
    let width = ui.available_width().max(1.);
    let initial = ui
        .painter()
        .layout(initial.into(), font.clone(), color, width);
    let alternate = ui.painter().layout(
        crate::i18n::text("msg.144d69e606708a1e").into(),
        font,
        color,
        width,
    );
    let height = initial.size().y.max(alternate.size().y);
    let (slot, _) = ui.allocate_exact_size(
        egui::vec2(initial.size().x.max(alternate.size().x), height),
        egui::Sense::hover(),
    );
    let (offset, opacity) = if reduced {
        (0., 1.)
    } else if phase > PERIOD - FLIGHT {
        let progress = ((phase - (PERIOD - FLIGHT)) / FLIGHT) as f32;
        (-height * progress, 1. - progress)
    } else if elapsed >= PERIOD && phase < FLIGHT {
        let progress = (phase / FLIGHT) as f32;
        (height * (1. - progress), progress)
    } else {
        (0., 1.)
    };
    let galley = if second_credit { alternate } else { initial };
    let at = egui::pos2(
        slot.right() - galley.size().x,
        slot.center().y - galley.size().y * 0.5 + offset,
    );
    ui.painter_at(slot)
        .galley_with_override_text_color(at, galley, color.gamma_multiply(opacity));
    let delay = if !reduced && (offset != 0. || opacity < 1.) {
        1. / 60.
    } else {
        ((if reduced { PERIOD } else { PERIOD - FLIGHT }) - phase).max(0.001)
    };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(delay));
}

fn sanitize_answerback(value: &mut String) {
    value.retain(|ch| ch.is_ascii_graphic() || ch == ' ');
    value.truncate(value.len().min(64));
}


