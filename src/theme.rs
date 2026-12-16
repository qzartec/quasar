#[path = "theme_colors.rs"]
mod colors;
use crate::storage;
pub use colors::{active_colors, rgb, ColorTheme};
use eframe::egui::{self, Color32, FontId, Pos2, RichText, Stroke};

pub(crate) fn style_scrollbars(style: &mut egui::Style) {
    style.spacing.scroll.foreground_color = false;
    style.visuals.extreme_bg_color = Color32::from_gray(18);
    style.visuals.widgets.inactive.bg_fill = Color32::from_gray(60);
    style.visuals.widgets.hovered.bg_fill = Color32::from_gray(70);
    style.visuals.widgets.active.bg_fill = Color32::from_gray(55);
}
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GraphicsMode {
    #[default]
    LowPower,
    Software,
    HighPerformance,
}

impl GraphicsMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::LowPower => crate::i18n::text("msg.4384cbffc9f7d746"),
            Self::Software => crate::i18n::text("msg.991ae7b49dc9c7bc"),
            Self::HighPerformance => crate::i18n::text("msg.a755fd437b1a05ca"),
        }
    }
}

pub fn keyboard_menu_hint() -> &'static str {
    crate::i18n::text("msg.edc22854cce96612")
}

pub fn quick_menus_disabled_hint() -> &'static str {
    crate::i18n::text("msg.5b5afed8ca8b7668")
}

pub fn load_startup_graphics_mode() -> GraphicsMode {
    storage::load::<Preferences>("appearance.json")
        .map(|preferences| preferences.graphics_mode)
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TerminalDoubleClickMode {
    #[default]
    SmartWordOrPasteBubble,
    PasteBubble,
}

impl TerminalDoubleClickMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::SmartWordOrPasteBubble => crate::i18n::text("msg.b1e850d0b8d05d7f"),
            Self::PasteBubble => crate::i18n::text("msg.b74ef48a204e7154"),
        }
    }
}

const DEFAULT_SSH_QUICK_MENU_HOLD_MS: u32 = 1000;
const MIN_SSH_QUICK_MENU_HOLD_MS: u32 = 0;
const MAX_SSH_QUICK_MENU_HOLD_MS: u32 = 1500;
const LEGACY_SSH_QUICK_MENU_HOLD_MS: u32 = 500;
const LEGACY_INSTANT_SSH_QUICK_MENU_HOLD_MS: u32 = 0;

fn default_ssh_quick_menu_hold_ms() -> u32 {
    DEFAULT_SSH_QUICK_MENU_HOLD_MS
}

fn default_true() -> bool {
    true
}

fn default_one_f32() -> f32 {
    1.0
}

fn default_global_log_mode() -> crate::terminal_log::LogMode {
    crate::terminal_log::LogMode::Never
}

fn default_log_template() -> String {
    crate::terminal_log::DEFAULT_TEMPLATE.to_owned()
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    reduced_motion: bool,
    minimalist_mode: bool,
    graphics_mode: GraphicsMode,
    glow: bool,
    terminal_font: f32,
    palette: usize,
    screensaver_minutes: u16,
    #[serde(default = "default_true")]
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
    #[serde(default = "default_true")]
    copy_on_select: bool,
    #[serde(default)]
    mouse_paste_mode: crate::paste_guard::MousePasteMode,
    #[serde(default = "default_true")]
    paste_guard_enabled: bool,
    #[serde(default)]
    paste_newline_policy: Option<crate::paste_guard::PasteNewlinePolicy>,
    #[serde(default = "default_true")]
    show_prompt_error_markers: bool,
    #[serde(default)]
    lock_input_on_log_failure: bool,
    #[serde(default = "default_global_log_mode")]
    session_log_mode: crate::terminal_log::LogMode,
    #[serde(default = "default_log_template")]
    session_log_template: String,
    #[serde(default)]
    session_log_format: crate::terminal_log::LogFormat,
    #[serde(default)]
    session_log_timestamps: crate::terminal_log::TimestampMode,
    #[serde(default)]
    session_log_rotate_mb: u32,
    #[serde(default)]
    session_log_existing_policy: crate::terminal_log::ExistingLogPolicy,
    #[serde(default)]
    pub completion_mode: crate::terminal_completion::CompletionMode,
    #[serde(default = "default_true")]
    pub smooth_cursor: bool,
    #[serde(default = "default_one_f32")]
    pub wcag_min_contrast: f32,
    #[serde(default = "default_one_f32")]
    pub line_height_scale: f32,
    #[serde(default = "default_true")]
    pub inline_graphics_enabled: bool,
    #[serde(default)]
    pub verify_sftp_checksum: bool,
    #[serde(default)]
    pub reachability_mode: crate::ssh_reachability::MonitorMode,
    #[serde(default = "default_true")]
    pub shell_proxy_export: bool,
    #[serde(default)]
    pub terminal_double_click_mode: TerminalDoubleClickMode,
    #[serde(default = "default_true")]
    pub ssh_quick_menus_enabled: bool,
    #[serde(default = "default_ssh_quick_menu_hold_ms")]
    pub ssh_quick_menu_hold_ms: u32,
    #[serde(default)]
    pub ssh_quick_menu_instant_migrated: bool,
    #[serde(default)]
    pub ssh_quick_menu_one_sec_migrated: bool,
    #[serde(default = "default_true")]
    pub ssh_monitoring_enabled: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            reduced_motion: false,
            minimalist_mode: false,
            graphics_mode: GraphicsMode::LowPower,
            glow: true,
            terminal_font: 15.0,
            palette: 0,
            screensaver_minutes: 0,
            terminal_highlight: true,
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
            copy_on_select: true,
            mouse_paste_mode: crate::paste_guard::MousePasteMode::ContextMenu,
            paste_guard_enabled: true,
            paste_newline_policy: Some(crate::paste_guard::PasteNewlinePolicy::AskOnAnyNewline),
            show_prompt_error_markers: true,
            lock_input_on_log_failure: false,
            session_log_mode: default_global_log_mode(),
            session_log_template: default_log_template(),
            session_log_format: crate::terminal_log::LogFormat::Plain,
            session_log_timestamps: crate::terminal_log::TimestampMode::Off,
            session_log_rotate_mb: 0,
            session_log_existing_policy: crate::terminal_log::ExistingLogPolicy::NewNumbered,
            completion_mode: crate::terminal_completion::CompletionMode::Hybrid,
            smooth_cursor: true,
            wcag_min_contrast: 1.0,
            line_height_scale: 1.0,
            inline_graphics_enabled: true,
            verify_sftp_checksum: false,
            reachability_mode: crate::ssh_reachability::MonitorMode::AutoIcmpThenTcp,
            shell_proxy_export: true,
            terminal_double_click_mode: TerminalDoubleClickMode::SmartWordOrPasteBubble,
            ssh_quick_menus_enabled: true,
            ssh_quick_menu_hold_ms: DEFAULT_SSH_QUICK_MENU_HOLD_MS,
            ssh_quick_menu_instant_migrated: true,
            ssh_quick_menu_one_sec_migrated: true,
            ssh_monitoring_enabled: true,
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
    env_registry: crate::env_labels::Registry,
    env_editor: crate::env_labels::EditorState,
    scroll_to_terminal_input: bool,
}

fn sanitize_preferences(preferences: &mut Preferences) {
    if !preferences.terminal_font.is_finite() {
        preferences.terminal_font = 15.0;
    }
    preferences.terminal_font = preferences.terminal_font.clamp(12.0, 26.0);
    if !preferences.wcag_min_contrast.is_finite() {
        preferences.wcag_min_contrast = 1.0;
    }
    preferences.wcag_min_contrast = preferences.wcag_min_contrast.clamp(1.0, 7.0);
    if !preferences.line_height_scale.is_finite() {
        preferences.line_height_scale = 1.0;
    }
    preferences.line_height_scale = preferences.line_height_scale.clamp(1.0, 2.0);
    preferences.palette = preferences.palette.min(2);
    preferences.screensaver_minutes = preferences.screensaver_minutes.min(60);
    preferences.scrollback_lines = preferences.scrollback_lines.min(50_000);
    if preferences.session_log_mode == crate::terminal_log::LogMode::FollowGlobal {
        preferences.session_log_mode = crate::terminal_log::LogMode::Never;
    }
    preferences.session_log_rotate_mb = preferences.session_log_rotate_mb.min(10_000);
    if preferences.session_log_template.trim().is_empty() {
        preferences.session_log_template = default_log_template();
    }
    sanitize_answerback(&mut preferences.terminal_answerback);
    if !preferences.ssh_quick_menu_one_sec_migrated {
        if preferences.ssh_quick_menu_hold_ms == LEGACY_SSH_QUICK_MENU_HOLD_MS
            || preferences.ssh_quick_menu_hold_ms == LEGACY_INSTANT_SSH_QUICK_MENU_HOLD_MS
        {
            preferences.ssh_quick_menu_hold_ms = DEFAULT_SSH_QUICK_MENU_HOLD_MS;
        }
        preferences.ssh_quick_menu_instant_migrated = true;
        preferences.ssh_quick_menu_one_sec_migrated = true;
    }
    preferences.ssh_quick_menu_hold_ms = preferences
        .ssh_quick_menu_hold_ms
        .clamp(MIN_SSH_QUICK_MENU_HOLD_MS, MAX_SSH_QUICK_MENU_HOLD_MS);
    let mut names: std::collections::HashSet<String> =
        colors::presets().into_iter().map(|t| t.name).collect();
    preferences
        .custom_themes
        .retain(|t| t.validate().is_ok() && names.insert(t.name.clone()));
}

#[cfg_attr(not(test), allow(dead_code))]
impl Appearance {
    pub fn new(ctx: &egui::Context) -> Self {
        let (snapshot, loaded) = storage::JsonSnapshot::load::<Preferences>("appearance.json");
        let corrupt_on_disk = loaded.is_err();
        let (mut preferences, error) = match loaded {
            Ok(preferences) => (preferences, String::new()),
            Err(e) => (Preferences::default(), format!("{e:#}")),
        };
        sanitize_preferences(&mut preferences);
        let mut appearance = Self {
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
            env_registry: crate::env_labels::Registry::load(),
            env_editor: crate::env_labels::EditorState::new(),
            scroll_to_terminal_input: false,
        };
        appearance
            .matrix
            .set_reachability_mode(appearance.preferences.reachability_mode);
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
        self.env_registry = crate::env_labels::Registry::load();
        self.matrix
            .set_reachability_mode(self.preferences.reachability_mode);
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
        self.visible = false;
        if self.wizard_step.is_none() {
            self.wizard_initial_theme = Some(self.preferences.color_theme.clone());
            self.wizard_step = Some(SetupStep::Language);
        }
    }

    pub fn open_settings(&mut self) {
        self.close_setup();
        self.visible = true;
    }

    pub fn open_terminal_input_settings(&mut self) {
        self.open_settings();
        self.scroll_to_terminal_input = true;
    }

    pub fn last_error(&self) -> &str {
        &self.error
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
        self.preferences.reduced_motion || self.preferences.minimalist_mode
    }
    pub fn minimalist_mode(&self) -> bool {
        self.preferences.minimalist_mode
    }
    #[allow(dead_code)]
    pub fn graphics_mode(&self) -> GraphicsMode {
        self.preferences.graphics_mode
    }
    pub fn motion_style(&self) -> crate::motion::Style {
        crate::motion::Style {
            accent: self.accent(),
            reduced: self.reduced_motion(),
            glow: self.preferences.glow && !self.preferences.minimalist_mode,
        }
    }
    pub fn screensaver_minutes(&self) -> u16 {
        self.preferences.screensaver_minutes
    }
    pub fn terminal_highlight(&self) -> bool {
        self.preferences.terminal_highlight
    }
    pub fn set_terminal_highlight(&mut self, enabled: bool) {
        if self.preferences.terminal_highlight != enabled {
            self.preferences.terminal_highlight = enabled;
            self.save_preferences();
        }
    }
    pub fn completion_mode(&self) -> crate::terminal_completion::CompletionMode {
        self.preferences.completion_mode
    }
    pub fn set_completion_mode(&mut self, mode: crate::terminal_completion::CompletionMode) {
        if self.preferences.completion_mode != mode {
            self.preferences.completion_mode = mode;
            self.save_preferences();
        }
    }
    pub fn smooth_cursor(&self) -> bool {
        self.preferences.smooth_cursor && !self.reduced_motion()
    }
    pub fn set_smooth_cursor(&mut self, enabled: bool) {
        if self.preferences.smooth_cursor != enabled {
            self.preferences.smooth_cursor = enabled;
            self.save_preferences();
        }
    }
    pub fn wcag_min_contrast(&self) -> f32 {
        self.preferences.wcag_min_contrast
    }
    pub fn set_wcag_min_contrast(&mut self, min_contrast: f32) {
        let clamped = if min_contrast.is_finite() {
            min_contrast.clamp(1.0, 7.0)
        } else {
            1.0
        };
        if (self.preferences.wcag_min_contrast - clamped).abs() > f32::EPSILON {
            self.preferences.wcag_min_contrast = clamped;
            self.save_preferences();
        }
    }
    pub fn line_height_scale(&self) -> f32 {
        self.preferences.line_height_scale
    }
    pub fn set_line_height_scale(&mut self, scale: f32) {
        let clamped = if scale.is_finite() {
            scale.clamp(1.0, 2.0)
        } else {
            1.0
        };
        if (self.preferences.line_height_scale - clamped).abs() > f32::EPSILON {
            self.preferences.line_height_scale = clamped;
            self.save_preferences();
        }
    }
    pub fn inline_graphics_enabled(&self) -> bool {
        self.preferences.inline_graphics_enabled && !self.preferences.minimalist_mode
    }
    pub fn set_inline_graphics_enabled(&mut self, enabled: bool) {
        if self.preferences.inline_graphics_enabled != enabled {
            self.preferences.inline_graphics_enabled = enabled;
            self.save_preferences();
        }
    }
    pub fn verify_sftp_checksum(&self) -> bool {
        self.preferences.verify_sftp_checksum
    }
    pub fn set_verify_sftp_checksum(&mut self, enabled: bool) {
        if self.preferences.verify_sftp_checksum != enabled {
            self.preferences.verify_sftp_checksum = enabled;
            self.save_preferences();
        }
    }
    pub fn reachability_mode(&self) -> crate::ssh_reachability::MonitorMode {
        self.preferences.reachability_mode
    }
    pub fn set_reachability_mode(&mut self, mode: crate::ssh_reachability::MonitorMode) {
        if self.preferences.reachability_mode != mode {
            self.preferences.reachability_mode = mode;
            self.matrix.set_reachability_mode(mode);
            self.save_preferences();
        }
    }
    pub fn shell_proxy_export(&self) -> bool {
        self.preferences.shell_proxy_export
    }
    pub fn set_shell_proxy_export(&mut self, enabled: bool) {
        if self.preferences.shell_proxy_export != enabled {
            self.preferences.shell_proxy_export = enabled;
            self.save_preferences();
        }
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
    #[allow(dead_code)]
    pub fn command_history_panel(&self) -> bool {
        self.preferences.command_history_panel
    }
    pub fn copy_on_select(&self) -> bool {
        self.preferences.copy_on_select
    }
    pub fn try_set_copy_on_select(&mut self, enabled: bool) -> Result<(), String> {
        let prev = self.preferences.copy_on_select;
        self.preferences.copy_on_select = enabled;
        if let Err(err) = self.try_save_preferences() {
            self.preferences.copy_on_select = prev;
            return Err(err);
        }
        Ok(())
    }
    pub fn mouse_paste_mode(&self) -> crate::paste_guard::MousePasteMode {
        self.preferences.mouse_paste_mode
    }
    pub fn try_set_mouse_paste_mode(
        &mut self,
        mode: crate::paste_guard::MousePasteMode,
    ) -> Result<(), String> {
        let prev = self.preferences.mouse_paste_mode;
        self.preferences.mouse_paste_mode = mode;
        if let Err(err) = self.try_save_preferences() {
            self.preferences.mouse_paste_mode = prev;
            return Err(err);
        }
        Ok(())
    }
    pub fn terminal_double_click_mode(&self) -> TerminalDoubleClickMode {
        self.preferences.terminal_double_click_mode
    }
    pub fn set_terminal_double_click_mode(&mut self, mode: TerminalDoubleClickMode) {
        if self.preferences.terminal_double_click_mode != mode {
            self.preferences.terminal_double_click_mode = mode;
            self.save_preferences();
        }
    }
    pub fn ssh_quick_menus_enabled(&self) -> bool {
        self.preferences.ssh_quick_menus_enabled
    }
    pub fn set_ssh_quick_menus_enabled(&mut self, enabled: bool) {
        if self.preferences.ssh_quick_menus_enabled != enabled {
            self.preferences.ssh_quick_menus_enabled = enabled;
            self.save_preferences();
        }
    }
    pub fn try_set_ssh_quick_menus_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let prev = self.preferences.ssh_quick_menus_enabled;
        self.preferences.ssh_quick_menus_enabled = enabled;
        if let Err(err) = self.try_save_preferences() {
            self.preferences.ssh_quick_menus_enabled = prev;
            return Err(err);
        }
        Ok(())
    }
    pub fn ssh_monitoring_enabled(&self) -> bool {
        self.preferences.ssh_monitoring_enabled
    }
    pub fn try_set_ssh_monitoring_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let prev = self.preferences.ssh_monitoring_enabled;
        self.preferences.ssh_monitoring_enabled = enabled;
        if let Err(err) = self.try_save_preferences() {
            self.preferences.ssh_monitoring_enabled = prev;
            return Err(err);
        }
        Ok(())
    }
    pub fn ssh_quick_menu_hold_ms(&self) -> u32 {
        self.preferences.ssh_quick_menu_hold_ms
    }
    pub fn set_ssh_quick_menu_hold_ms(&mut self, ms: u32) {
        let clamped = ms.clamp(MIN_SSH_QUICK_MENU_HOLD_MS, MAX_SSH_QUICK_MENU_HOLD_MS);
        if self.preferences.ssh_quick_menu_hold_ms != clamped {
            self.preferences.ssh_quick_menu_hold_ms = clamped;
            self.save_preferences();
        }
    }
    pub fn paste_newline_policy(&self) -> crate::paste_guard::PasteNewlinePolicy {
        self.preferences.paste_newline_policy.unwrap_or_else(|| {
            crate::paste_guard::PasteNewlinePolicy::from_legacy_flag(
                self.preferences.paste_guard_enabled,
            )
        })
    }
    pub fn set_paste_newline_policy(
        &mut self,
        policy: crate::paste_guard::PasteNewlinePolicy,
    ) -> Result<(), String> {
        let prev_policy = self.preferences.paste_newline_policy;
        let prev_enabled = self.preferences.paste_guard_enabled;
        self.preferences.paste_newline_policy = Some(policy);
        self.preferences.paste_guard_enabled =
            policy != crate::paste_guard::PasteNewlinePolicy::SkipOrdinaryPrompt;
        if let Err(err) = self.try_save_preferences() {
            self.preferences.paste_newline_policy = prev_policy;
            self.preferences.paste_guard_enabled = prev_enabled;
            return Err(err);
        }
        Ok(())
    }
    pub fn paste_guard_enabled(&self) -> bool {
        self.paste_newline_policy() != crate::paste_guard::PasteNewlinePolicy::SkipOrdinaryPrompt
    }
    pub fn show_prompt_error_markers(&self) -> bool {
        self.preferences.show_prompt_error_markers
    }
    pub fn lock_input_on_log_failure(&self) -> bool {
        self.preferences.lock_input_on_log_failure
    }
    pub fn global_session_logging(&self) -> crate::terminal_log::SessionLogConfig {
        crate::terminal_log::SessionLogConfig {
            mode: self.preferences.session_log_mode,
            template: self.preferences.session_log_template.clone(),
            format: self.preferences.session_log_format,
            timestamps: self.preferences.session_log_timestamps,
            rotate_mb: self.preferences.session_log_rotate_mb,
            existing_policy: self.preferences.session_log_existing_policy,
            lock_input_on_log_failure: self.preferences.lock_input_on_log_failure,
        }
    }
    pub fn env_registry(&self) -> &crate::env_labels::Registry {
        &self.env_registry
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_command_history_panel(&mut self, enabled: bool) {
        self.preferences.command_history_panel = enabled;
        self.save_preferences();
    }
    fn try_save_preferences(&mut self) -> Result<(), String> {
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
            Ok(()) => {
                self.error.clear();
                Ok(())
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.error = msg.clone();
                Err(msg)
            }
        }
    }

    fn save_preferences(&mut self) {
        let _ = self.try_save_preferences();
    }

    #[allow(dead_code)]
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
    style.spacing.menu_margin = egui::Margin {
        left: 6.0,
        right: 6.0,
        top: 6.0,
        bottom: 8.0,
    };
        style.visuals.widgets.inactive.expansion = 0.0;
        style.visuals.widgets.hovered.expansion = 0.0;
        style.visuals.widgets.active.expansion = 0.0;
        style.animation_time =
            if self.preferences.reduced_motion || self.preferences.minimalist_mode {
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
        if !self.visible {
            if let Some(step) = self.wizard_step {
                let mut open = true;
                let mut open_all_settings = false;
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
                                let (finish, open_all) = self.setup_theme_step_actions(ui);
                                if open_all {
                                    self.preferences.colors_configured = true;
                                    self.save_preferences();
                                    if self.error.is_empty() {
                                        self.wizard_initial_theme = None;
                                        self.wizard_step = None;
                                        open_all_settings = true;
                                    }
                                } else if finish.clicked() {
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
                if open_all_settings {
                    self.visible = true;
                    ctx.request_repaint();
                } else {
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
            }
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
                                &mut self.preferences.minimalist_mode,
                                crate::i18n::text("msg.e0cb6e97d2426780"),
                            )
                            .changed();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(crate::i18n::text("msg.7d4b9f8ddd69a754"));
                            egui::ComboBox::from_id_salt("appearance-graphics-mode")
                                .selected_text(self.preferences.graphics_mode.label())
                                .show_ui(ui, |ui| {
                                    for mode in [
                                        GraphicsMode::LowPower,
                                        GraphicsMode::Software,
                                        GraphicsMode::HighPerformance,
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut self.preferences.graphics_mode,
                                                mode,
                                                mode.label(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        ui.small(crate::i18n::text("msg.b733017683d6e9f2"));
                        let minimalist = self.preferences.minimalist_mode;
                        let mut reduced_motion_val =
                            minimalist || self.preferences.reduced_motion;
                        let reduced_resp = ui.add_enabled(
                            !minimalist,
                            egui::Checkbox::new(
                                &mut reduced_motion_val,
                                crate::i18n::text("msg.90d1dc08bc5b7140"),
                            ),
                        );
                        if !minimalist && reduced_resp.changed() {
                            self.preferences.reduced_motion = reduced_motion_val;
                            changed = true;
                        }
                        let mut glow_val = !minimalist && self.preferences.glow;
                        let glow_resp = ui.add_enabled(
                            !minimalist,
                            egui::Checkbox::new(
                                &mut glow_val,
                                crate::i18n::text("msg.8c82707b7599418b"),
                            ),
                        );
                        if !minimalist && glow_resp.changed() {
                            self.preferences.glow = glow_val;
                            changed = true;
                        }
                        let smooth_allowed = !minimalist && !self.preferences.reduced_motion;
                        let mut smooth_val = smooth_allowed && self.preferences.smooth_cursor;
                        let smooth_resp = ui.add_enabled(
                            smooth_allowed,
                            egui::Checkbox::new(
                                &mut smooth_val,
                                crate::i18n::text("msg.10ec0dc513d1c9c7"),
                            ),
                        );
                        if smooth_allowed && smooth_resp.changed() {
                            self.preferences.smooth_cursor = smooth_val;
                            changed = true;
                        }
                        let mut inline_gfx_val =
                            !minimalist && self.preferences.inline_graphics_enabled;
                        let inline_gfx_resp = ui.add_enabled(
                            !minimalist,
                            egui::Checkbox::new(
                                &mut inline_gfx_val,
                                crate::i18n::text("msg.61c97438756248b3"),
                            ),
                        );
                        if !minimalist && inline_gfx_resp.changed() {
                            self.preferences.inline_graphics_enabled = inline_gfx_val;
                            changed = true;
                        }
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.terminal_highlight,
                                crate::i18n::text("msg.5efead21b239b22e"),
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.12d1105379f73e39"),
                            );
                            let mode_label =
                                |mode: crate::terminal_completion::CompletionMode| match mode {
                                    crate::terminal_completion::CompletionMode::Off => {
                                        crate::i18n::text("msg.20494f41aba31c1b")
                                    }
                                    crate::terminal_completion::CompletionMode::Inline => {
                                        crate::i18n::text("msg.c40618bc17c66373")
                                    }
                                    crate::terminal_completion::CompletionMode::List => {
                                        crate::i18n::text("msg.93fd1e0f9feb3098")
                                    }
                                    crate::terminal_completion::CompletionMode::Hybrid => {
                                        crate::i18n::text("msg.6bb1915cb11794c3")
                                    }
                                };
                            egui::ComboBox::from_id_salt("appearance-completion-mode")
                                .selected_text(mode_label(self.preferences.completion_mode))
                                .width(ui.available_width().max(110.0))
                                .show_ui(ui, |ui| {
                                    for mode in [
                                        crate::terminal_completion::CompletionMode::Off,
                                        crate::terminal_completion::CompletionMode::Inline,
                                        crate::terminal_completion::CompletionMode::List,
                                        crate::terminal_completion::CompletionMode::Hybrid,
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut self.preferences.completion_mode,
                                                mode,
                                                mode_label(mode),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.24608082e0b3fafa"),
                            );
                            let width = ui.available_width();
                            let number_width = ui.spacing().interact_size.x
                                + ui.spacing().item_spacing.x * 2.0
                                + ui.spacing().button_padding.x * 2.0
                                + 16.0;
                            let show_value = width >= number_width + 64.;
                            ui.spacing_mut().slider_width = if show_value {
                                width - number_width
                            } else {
                                width - ui.spacing().item_spacing.x
                            }
                            .max(24.);
                            let response = ui.add(
                                egui::Slider::new(&mut self.preferences.wcag_min_contrast, 1.0..=7.0)
                                    .step_by(0.1)
                                    .show_value(show_value),
                            );
                            changed |= response
                                .on_hover_text(format!("{:.1}", self.preferences.wcag_min_contrast))
                                .changed();
                        });
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.d6d54af5faa0cb9f"),
                            );
                            let width = ui.available_width();
                            let number_width = ui.spacing().interact_size.x
                                + ui.spacing().item_spacing.x * 2.0
                                + ui.spacing().button_padding.x * 2.0
                                + 16.0;
                            let show_value = width >= number_width + 64.;
                            ui.spacing_mut().slider_width = if show_value {
                                width - number_width
                            } else {
                                width - ui.spacing().item_spacing.x
                            }
                            .max(24.);
                            let response = ui.add(
                                egui::Slider::new(&mut self.preferences.line_height_scale, 1.0..=2.0)
                                    .step_by(0.05)
                                    .show_value(show_value),
                            );
                            changed |= response
                                .on_hover_text(format!("{:.2}", self.preferences.line_height_scale))
                                .changed();
                        });
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.verify_sftp_checksum,
                                crate::i18n::text("msg.520df2ef5c18c6a5"),
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.cdbd9bac0e3f51ce"),
                            );
                            let reach_label =
                                |mode: crate::ssh_reachability::MonitorMode| match mode {
                                    crate::ssh_reachability::MonitorMode::AutoIcmpThenTcp => {
                                        crate::i18n::text("msg.eaa246dbb814dd1f")
                                    }
                                    crate::ssh_reachability::MonitorMode::IcmpOnly => {
                                        crate::i18n::text("msg.3ebed7353c81b845")
                                    }
                                    crate::ssh_reachability::MonitorMode::TcpPort => {
                                        crate::i18n::text("msg.c2ba12a75f0f6475")
                                    }
                                };
                            egui::ComboBox::from_id_salt("appearance-reachability-mode")
                                .selected_text(reach_label(self.preferences.reachability_mode))
                                .width(ui.available_width().max(110.0))
                                .show_ui(ui, |ui| {
                                    for mode in [
                                        crate::ssh_reachability::MonitorMode::AutoIcmpThenTcp,
                                        crate::ssh_reachability::MonitorMode::IcmpOnly,
                                        crate::ssh_reachability::MonitorMode::TcpPort,
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut self.preferences.reachability_mode,
                                                mode,
                                                reach_label(mode),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.shell_proxy_export,
                                crate::i18n::text("msg.e97573e45a9cad99"),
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
                        let copy_select_resp = ui.checkbox(
                            &mut self.preferences.copy_on_select,
                            crate::i18n::text("msg.30d1c129a07c6ba4"),
                        );
                        if std::mem::take(&mut self.scroll_to_terminal_input) {
                            copy_select_resp.scroll_to_me(Some(egui::Align::Center));
                        }
                        changed |= copy_select_resp.changed();
                        let mut paste_policy = self.paste_newline_policy();
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.057fedd6092ea8f9"),
                            );
                            egui::ComboBox::from_id_salt("appearance-paste-newline-policy")
                                .selected_text(paste_policy.label())
                                .width(ui.available_width().max(110.0))
                                .show_ui(ui, |ui| {
                                    for policy in crate::paste_guard::PasteNewlinePolicy::ALL {
                                        if ui
                                            .selectable_value(
                                                &mut paste_policy,
                                                policy,
                                                policy.label(),
                                            )
                                            .changed()
                                        {
                                            self.preferences.paste_newline_policy = Some(policy);
                                            self.preferences.paste_guard_enabled = policy
                                                != crate::paste_guard::PasteNewlinePolicy::SkipOrdinaryPrompt;
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        ui.add(
                            egui::Label::new(
                                RichText::new(crate::i18n::text("msg.991641d47ea7b0b4")).small().weak(),
                            )
                            .wrap(),
                        );
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.7e54bf7252664b95"),
                            );
                            let mode_label = |mode: crate::paste_guard::MousePasteMode| match mode {
                                crate::paste_guard::MousePasteMode::ContextMenu => {
                                    crate::i18n::text("msg.b3c4048b6aedbe89")
                                }
                                crate::paste_guard::MousePasteMode::MiddleClick => {
                                    crate::i18n::text("msg.a94dbf96b5fd3bd9")
                                }
                                crate::paste_guard::MousePasteMode::RightClick => {
                                    crate::i18n::text("msg.51d283c943c94979")
                                }
                            };
                            egui::ComboBox::from_id_salt("appearance-mouse-paste-mode")
                                .selected_text(mode_label(self.preferences.mouse_paste_mode))
                                .width(ui.available_width().max(110.0))
                                .show_ui(ui, |ui| {
                                    for mode in [
                                        crate::paste_guard::MousePasteMode::ContextMenu,
                                        crate::paste_guard::MousePasteMode::MiddleClick,
                                        crate::paste_guard::MousePasteMode::RightClick,
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut self.preferences.mouse_paste_mode,
                                                mode,
                                                mode_label(mode),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        if self.preferences.mouse_paste_mode
                            != crate::paste_guard::MousePasteMode::ContextMenu
                        {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(keyboard_menu_hint()).small().weak(),
                                )
                                .wrap(),
                            );
                        }
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.a131ec8748fa5d37"),
                            );
                            egui::ComboBox::from_id_salt("appearance-terminal-double-click-mode")
                                .selected_text(self.preferences.terminal_double_click_mode.label())
                                .width(ui.available_width().max(24.0))
                                .show_ui(ui, |ui| {
                                    for mode in [
                                        TerminalDoubleClickMode::SmartWordOrPasteBubble,
                                        TerminalDoubleClickMode::PasteBubble,
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut self.preferences.terminal_double_click_mode,
                                                mode,
                                                mode.label(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.ssh_quick_menus_enabled,
                                crate::i18n::text("msg.4369edb6b5c6a95e"),
                            )
                            .changed();
                        if !self.preferences.ssh_quick_menus_enabled {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(quick_menus_disabled_hint()).small().weak(),
                                )
                                .wrap(),
                            );
                        }
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.ddb8ee43dbaf7fcc"),
                            );
                            let width = ui.available_width();
                            let number_width = ui.spacing().interact_size.x
                                + ui.spacing().item_spacing.x * 2.0
                                + ui.spacing().button_padding.x * 2.0
                                + 16.0;
                            let show_value = width >= number_width + 64.;
                            ui.spacing_mut().slider_width = if show_value {
                                width - number_width
                            } else {
                                width - ui.spacing().item_spacing.x
                            }
                            .max(24.);
                            let response = ui.add_enabled(
                                self.preferences.ssh_quick_menus_enabled,
                                egui::Slider::new(
                                    &mut self.preferences.ssh_quick_menu_hold_ms,
                                    MIN_SSH_QUICK_MENU_HOLD_MS..=MAX_SSH_QUICK_MENU_HOLD_MS,
                                )
                                .step_by(50.0)
                                .show_value(show_value),
                            );
                            changed |= response
                                .on_hover_text(format!("{} ms", self.preferences.ssh_quick_menu_hold_ms))
                                .changed();
                        });
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.show_prompt_error_markers,
                                crate::i18n::text("msg.d75e38a64bfe2580"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut self.preferences.lock_input_on_log_failure,
                                crate::i18n::text("msg.7c379934b56d07d7"),
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.e4749fa13b9c4803"),
                            );
                            let mode_text = match self.preferences.session_log_mode {
                                crate::terminal_log::LogMode::Always => {
                                    crate::i18n::text(crate::terminal_log::phrases::MODE_ALWAYS)
                                }
                                _ => crate::i18n::text(crate::terminal_log::phrases::MODE_NEVER),
                            };
                            egui::ComboBox::from_id_salt("appearance-global-session-log-mode")
                                .selected_text(mode_text)
                                .width(ui.available_width().max(110.0))
                                .show_ui(ui, |ui| {
                                    for (mode, key) in [
                                        (
                                            crate::terminal_log::LogMode::Never,
                                            crate::terminal_log::phrases::MODE_NEVER,
                                        ),
                                        (
                                            crate::terminal_log::LogMode::Always,
                                            crate::terminal_log::phrases::MODE_ALWAYS,
                                        ),
                                    ] {
                                        if ui
                                            .selectable_value(
                                                &mut self.preferences.session_log_mode,
                                                mode,
                                                crate::i18n::text(key),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                        if self.preferences.session_log_mode == crate::terminal_log::LogMode::Always
                        {
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.ddecf86b2073d4af"),
                                );
                                let fmt_text = match self.preferences.session_log_format {
                                    crate::terminal_log::LogFormat::Plain => crate::i18n::text(
                                        crate::terminal_log::phrases::FORMAT_PLAIN,
                                    ),
                                    crate::terminal_log::LogFormat::Raw => {
                                        crate::i18n::text(crate::terminal_log::phrases::FORMAT_RAW)
                                    }
                                };
                                egui::ComboBox::from_id_salt("appearance-global-log-format")
                                    .selected_text(fmt_text)
                                    .width(ui.available_width().max(110.0))
                                    .show_ui(ui, |ui| {
                                        for (fmt, key) in [
                                            (
                                                crate::terminal_log::LogFormat::Plain,
                                                crate::terminal_log::phrases::FORMAT_PLAIN,
                                            ),
                                            (
                                                crate::terminal_log::LogFormat::Raw,
                                                crate::terminal_log::phrases::FORMAT_RAW,
                                            ),
                                        ] {
                                            if ui
                                                .selectable_value(
                                                    &mut self.preferences.session_log_format,
                                                    fmt,
                                                    crate::i18n::text(key),
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                            });
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.8e40fd8371800b61"),
                                );
                                let ts_text = match self.preferences.session_log_timestamps {
                                    crate::terminal_log::TimestampMode::Off => crate::i18n::text(
                                        crate::terminal_log::phrases::TIMESTAMPS_OFF,
                                    ),
                                    crate::terminal_log::TimestampMode::Local => crate::i18n::text(
                                        crate::terminal_log::phrases::TIMESTAMPS_LOCAL,
                                    ),
                                    crate::terminal_log::TimestampMode::Utc => crate::i18n::text(
                                        crate::terminal_log::phrases::TIMESTAMPS_UTC,
                                    ),
                                };
                                egui::ComboBox::from_id_salt("appearance-global-log-timestamps")
                                    .selected_text(ts_text)
                                    .width(ui.available_width().max(110.0))
                                    .show_ui(ui, |ui| {
                                        for (ts, key) in [
                                            (
                                                crate::terminal_log::TimestampMode::Off,
                                                crate::terminal_log::phrases::TIMESTAMPS_OFF,
                                            ),
                                            (
                                                crate::terminal_log::TimestampMode::Local,
                                                crate::terminal_log::phrases::TIMESTAMPS_LOCAL,
                                            ),
                                            (
                                                crate::terminal_log::TimestampMode::Utc,
                                                crate::terminal_log::phrases::TIMESTAMPS_UTC,
                                            ),
                                        ] {
                                            if ui
                                                .selectable_value(
                                                    &mut self.preferences.session_log_timestamps,
                                                    ts,
                                                    crate::i18n::text(key),
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                            });
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.27c27bb87afa83ba"),
                                );
                                let pol_text = match self.preferences.session_log_existing_policy {
                                    crate::terminal_log::ExistingLogPolicy::NewNumbered => {
                                        crate::i18n::text(
                                            crate::terminal_log::phrases::POLICY_NEW_NUMBERED,
                                        )
                                    }
                                    crate::terminal_log::ExistingLogPolicy::SafeAppend => {
                                        crate::i18n::text(
                                            crate::terminal_log::phrases::POLICY_SAFE_APPEND,
                                        )
                                    }
                                };
                                egui::ComboBox::from_id_salt("appearance-global-log-policy")
                                    .selected_text(pol_text)
                                    .width(ui.available_width().max(110.0))
                                    .show_ui(ui, |ui| {
                                        for (pol, key) in [
                                            (
                                                crate::terminal_log::ExistingLogPolicy::NewNumbered,
                                                crate::terminal_log::phrases::POLICY_NEW_NUMBERED,
                                            ),
                                            (
                                                crate::terminal_log::ExistingLogPolicy::SafeAppend,
                                                crate::terminal_log::phrases::POLICY_SAFE_APPEND,
                                            ),
                                        ] {
                                            if ui
                                                .selectable_value(
                                                    &mut self.preferences.session_log_existing_policy,
                                                    pol,
                                                    crate::i18n::text(key),
                                                )
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                            });
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.2f95b86f3d8411af"),
                                );
                                changed |= ui
                                    .add(
                                        egui::DragValue::new(
                                            &mut self.preferences.session_log_rotate_mb,
                                        )
                                        .range(0..=10_000),
                                    )
                                    .changed();
                            });
                            ui.horizontal(|ui| {
                                crate::ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.9c6418517a413342"),
                                );
                                changed |= crate::ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(
                                        &mut self.preferences.session_log_template,
                                    ),
                                )
                                .changed();
                            });
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label(crate::i18n::text("msg.d40c02ab29558d56"));
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut self.preferences.scrollback_lines)
                                        .range(0..=50_000),
                                )
                                .changed();
                        });
                        ui.horizontal(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.f8b48299eee2cb79"),
                            );
                            if crate::ui_widgets::pasteable_singleline(
                                ui,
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
                        });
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
                        colors.separator();
                        if crate::env_labels::editor_ui(
                            colors,
                            &mut self.env_registry,
                            &mut self.env_editor,
                        ) {
                            if let Err(err) = self.env_registry.save() {
                                self.error = format!("{err:#}");
                            } else {
                                self.error.clear();
                            }
                        }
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
        self.preferences.minimalist_mode
            || self.welcome_paused.unwrap_or(self.preferences.reduced_motion)
    }

    fn setup_language_step(&mut self, ui: &mut egui::Ui) -> Option<crate::i18n::Language> {
        let checkbox_height = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let font = egui::TextStyle::Body.resolve(ui.style());
        let icon_extra = ui.spacing().icon_width + ui.spacing().icon_spacing;
        let anim_w = ui
            .painter()
            .layout_no_wrap(
                crate::i18n::text("msg.62af90477d2627ca").to_owned(),
                font.clone(),
                ui.visuals().text_color(),
            )
            .size()
            .x
            + icon_extra;
        let mini_w = ui
            .painter()
            .layout_no_wrap(
                crate::i18n::text("msg.e0cb6e97d2426780").to_owned(),
                font,
                ui.visuals().text_color(),
            )
            .size()
            .x
            + icon_extra;
        let rows = if anim_w + mini_w + ui.spacing().item_spacing.x + 8.0_f32 > ui.available_width()
        {
            2.0_f32
        } else {
            1.0_f32
        };
        let height = (ui.available_height() - checkbox_height * rows).max(1.0_f32);
        let reduced = self.welcome_motion_reduced();
        let minimalist = self.preferences.minimalist_mode;
        let selection = ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| setup_language(ui, reduced, minimalist),
        ).inner;
        ui.horizontal_wrapped(|ui| {
            let mut animated = if minimalist { false } else { !reduced };
            let anim_resp = ui.add_enabled(
                !minimalist,
                egui::Checkbox::new(&mut animated, crate::i18n::text("msg.62af90477d2627ca")),
            );
            if !minimalist && anim_resp.changed() {
                match storage::save(WELCOME_MOTION_FILE, &!animated) {
                    Ok(()) => {
                        self.welcome_paused = Some(!animated);
                        self.error.clear();
                        ui.ctx().request_repaint();
                    }
                    Err(error) => self.error = error.to_string(),
                }
            }
            if ui
                .checkbox(
                    &mut self.preferences.minimalist_mode,
                    crate::i18n::text("msg.e0cb6e97d2426780"),
                )
                .changed()
            {
                self.save_preferences();
                self.apply(ui.ctx());
            }
        });
        if !self.error.is_empty() {
            crate::ui_widgets::error_notification(ui, &self.error);
        }
        selection
    }

    

    fn setup_theme_step_actions(&mut self, ui: &mut egui::Ui) -> (egui::Response, bool) {
        crate::ui_widgets::error_notification(ui, &self.error);
        let row_h = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let font = egui::TextStyle::Button.resolve(ui.style());
        let pad_x = ui.spacing().button_padding.x * 2.0_f32;
        let finish_label = crate::i18n::text("msg.38aa0ac1ffe1a361");
        let all_settings_label = crate::i18n::text("msg.a1c75dea8a17a091");
        let finish_w = ui
            .painter()
            .layout_no_wrap(finish_label.to_owned(), font.clone(), ui.visuals().text_color())
            .size()
            .x
            + pad_x;
        let all_w = ui
            .painter()
            .layout_no_wrap(all_settings_label.to_owned(), font, ui.visuals().text_color())
            .size()
            .x
            + pad_x;
        let rows = if finish_w + all_w + ui.spacing().item_spacing.x + 8.0_f32 > ui.available_width()
        {
            2.0_f32
        } else {
            1.0_f32
        };
        let footer_space = row_h * rows;
        let available = (ui.available_height() - footer_space).max(1.0_f32);
        self.setup_theme(ui, available);
        let mut open_all = false;
        let finish = crate::ui_widgets::right_actions(ui, |ui| {
            let primary = crate::ui_widgets::primary_action(ui, finish_label);
            if ui.button(all_settings_label).clicked() {
                open_all = true;
            }
            primary
        })
        .inner;
        (finish, open_all)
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
        match self.welcome_with_actions(ui, servers) {
            Some(crate::matrix_servers::CardContextAction::Connect(index)) => Some(index),
            _ => None,
        }
    }

    pub fn welcome_with_actions(
        &mut self,
        ui: &mut egui::Ui,
        servers: &[crate::matrix_servers::ServerTarget],
    ) -> Option<crate::matrix_servers::CardContextAction> {
        if self.preferences.minimalist_mode {
            let rect = ui.available_rect_before_wrap();
            ui.allocate_rect(rect, egui::Sense::hover());
            ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);
            return None;
        }
        let reduced = self.welcome_motion_reduced();
        self.matrix
            .set_reachability_mode(self.preferences.reachability_mode);
        self.matrix.show_with_actions(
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

fn setup_language(
    ui: &mut egui::Ui,
    reduced_motion: bool,
    minimalist: bool,
) -> Option<crate::i18n::Language> {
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
    if !minimalist {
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
        painter.rect(bubble, rounding, fill, Stroke::new(1.5_f32, edge));
        let font = FontId::proportional((rest.y * 0.38).min(15.) * scale);
        let text = painter.layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE);
        let font = FontId::proportional(font.size * (size.x * 0.8 / text.size().x.max(1.)).min(1.));
        painter.text(position, Align2::CENTER_CENTER, label, font, Color32::WHITE);
    }
    ui.data_mut(|data| data.insert_temp(id, (angle, hovered)));
    if !reduced_motion && !minimalist {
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


