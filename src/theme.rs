#[path = "theme_colors.rs"]
mod colors;
use crate::storage;
pub use colors::{active_colors, rgb, ColorTheme};
use eframe::egui::{self, Color32, FontId, Pos2, RichText, Stroke};

pub(crate) fn style_scrollbars(style: &mut egui::Style) {
    style.spacing.scroll.foreground_color = false;
    style.visuals.extreme_bg_color = Color32::from_gray(14);
    style.visuals.widgets.inactive.bg_fill = Color32::from_gray(98);
    style.visuals.widgets.hovered.bg_fill = Color32::from_gray(118);
    style.visuals.widgets.active.bg_fill = Color32::from_gray(106);
}

pub fn detect_os_reduced_motion() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;
        const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
        let mut enabled: i32 = 1;
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&mut enabled as *mut i32).cast(),
                0,
            )
        };
        ok != 0 && enabled == 0
    }
    #[cfg(target_os = "linux")]
    {
        std::env::var("GTK_ENABLE_ANIMATIONS").is_ok_and(|v| v.trim() == "0")
            || std::env::var("QUASAR_REDUCED_MOTION").is_ok_and(|v| v.trim() == "1")
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

pub fn detect_os_high_contrast() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::SystemParametersInfoW;
        const SPI_GETHIGHCONTRAST: u32 = 0x0042;
        const HCF_HIGHCONTRASTON: u32 = 0x0000_0001;
        #[repr(C)]
        struct HighContrastW {
            cb_size: u32,
            dw_flags: u32,
            lpsz_default_scheme: *mut u16,
        }
        let mut hc = HighContrastW {
            cb_size: std::mem::size_of::<HighContrastW>() as u32,
            dw_flags: 0,
            lpsz_default_scheme: std::ptr::null_mut(),
        };
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                hc.cb_size,
                (&mut hc as *mut HighContrastW).cast(),
                0,
            )
        };
        ok != 0 && (hc.dw_flags & HCF_HIGHCONTRASTON) != 0
    }
    #[cfg(target_os = "linux")]
    {
        std::env::var("GTK_THEME")
            .is_ok_and(|v| v.to_ascii_lowercase().contains("highcontrast"))
            || std::env::var("QUASAR_HIGH_CONTRAST").is_ok_and(|v| v.trim() == "1")
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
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
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn label(self) -> &'static str {
        match self {
            Self::LowPower => crate::i18n::text("msg.4384cbffc9f7d746"),
            Self::Software => crate::i18n::text("msg.991ae7b49dc9c7bc"),
            Self::HighPerformance => crate::i18n::text("msg.a755fd437b1a05ca"),
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn keyboard_menu_hint() -> &'static str {
    crate::i18n::text("msg.edc22854cce96612")
}

#[cfg_attr(not(test), allow(dead_code))]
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
    #[cfg_attr(not(test), allow(dead_code))]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetupStep {
    Language,
    Theme,
}

impl SetupStep {
    fn window(self) -> (&'static str, [f32; 2]) {
        match self {
            Self::Language => ("first-launch-language", [616., 354.]),
            Self::Theme => ("first-launch-theme", [720., 380.]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThemeStepAction {
    None,
    BackToLanguage,
    Finish,
}

#[derive(Clone, Copy, Debug)]
struct ThemeStepOutcome {
    action: ThemeStepAction,
    #[cfg_attr(not(test), allow(dead_code))]
    rect: egui::Rect,
}

const WELCOME_MOTION_FILE: &str = "welcome-motion-paused.json";

pub struct Appearance {
    wizard_step: Option<SetupStep>,
    wizard_initial_theme: Option<String>,
    welcome_paused: Option<bool>,
    preferences: Preferences,
    snapshot: storage::JsonSnapshot,
    corrupt_on_disk: bool,
    error: String,
    matrix: crate::matrix_servers::Scene,
    pending_save: bool,
    env_registry: crate::env_labels::Registry,
    os_reduced_motion: bool,
    os_high_contrast: bool,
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
        let has_saved_file = storage::path("appearance.json").is_ok_and(|p| p.exists());
        let (snapshot, loaded) = storage::JsonSnapshot::load::<Preferences>("appearance.json");
        let corrupt_on_disk = loaded.is_err();
        let (mut preferences, error) = match loaded {
            Ok(preferences) => (preferences, String::new()),
            Err(e) => (Preferences::default(), format!("{e:#}")),
        };
        let os_reduced_motion = if cfg!(test) {
            false
        } else {
            detect_os_reduced_motion()
        };
        let os_high_contrast = if cfg!(test) {
            false
        } else {
            detect_os_high_contrast()
        };
        if !has_saved_file {
            if os_reduced_motion {
                preferences.reduced_motion = true;
            }
            if os_high_contrast {
                preferences.wcag_min_contrast = preferences.wcag_min_contrast.max(4.5);
            }
        }
        sanitize_preferences(&mut preferences);
        let mut appearance = Self {
            wizard_step: None,
            wizard_initial_theme: None,
            welcome_paused: storage::load(WELCOME_MOTION_FILE).unwrap_or_default(),
            preferences,
            snapshot,
            corrupt_on_disk,
            error,
            matrix: Default::default(),
            pending_save: false,
            env_registry: crate::env_labels::Registry::load(),
            os_reduced_motion,
            os_high_contrast,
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
        if self.wizard_step.is_none() {
            self.wizard_initial_theme = Some(self.preferences.color_theme.clone());
            self.wizard_step = Some(SetupStep::Language);
        }
    }

    pub fn open_settings(&mut self) {
        self.open_setup();
    }

    pub fn setup_window_id(&self) -> Option<&'static str> {
        self.wizard_step.map(|step| step.window().0)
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
        self.preferences.reduced_motion
            || self.preferences.minimalist_mode
            || self.os_reduced_motion
    }
    pub fn high_contrast_chrome(&self) -> bool {
        self.preferences.wcag_min_contrast >= 4.5 || self.os_high_contrast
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
        let mut style = (*ctx.global_style()).clone();
        let high_contrast = self.high_contrast_chrome();
        style.visuals = egui::Visuals::dark();
        // 3-level dark surface elevation:
        // Level 0 (canvas/panels): pure black
        // Level 1 (dialogs/popups/windows): rgb(18, 22, 19)
        // Level 2 (alternating rows/raised cards): rgb(24, 30, 26)
        style.visuals.panel_fill = Color32::BLACK;
        style.visuals.window_fill = Color32::from_rgb(18, 22, 19);
        style_scrollbars(&mut style);
        style.visuals.faint_bg_color = Color32::from_rgb(24, 30, 26);
        style.visuals.error_fg_color = Color32::from_rgb(255, 128, 128);
        style.visuals.warn_fg_color = Color32::from_rgb(245, 178, 64);
        style.visuals.hyperlink_color = self.accent();
        style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(20, 26, 22);
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(30, 38, 32);
        style.visuals.widgets.active.weak_bg_fill = Color32::from_rgb(42, 54, 44);
        style.visuals.selection.bg_fill = self.accent().gamma_multiply(0.22);
        if high_contrast {
            style.visuals.override_text_color = Some(Color32::from_rgb(245, 250, 244));
            style.visuals.window_stroke =
                Stroke::new(1.5_f32, Color32::from_rgb(154, 178, 160));
            style.visuals.widgets.inactive.bg_stroke =
                Stroke::new(1.5_f32, Color32::from_rgb(132, 206, 144));
            style.visuals.widgets.noninteractive.bg_stroke =
                Stroke::new(1.5_f32, Color32::from_rgb(142, 164, 148));
            style.visuals.widgets.hovered.bg_stroke =
                Stroke::new(1.5_f32, Color32::from_rgb(168, 236, 178));
            style.visuals.widgets.active.bg_stroke =
                Stroke::new(2.0_f32, Color32::from_rgb(210, 255, 196));
            style.visuals.selection.stroke =
                Stroke::new(2.0_f32, Color32::from_rgb(230, 255, 130));
        } else {
            style.visuals.override_text_color = Some(Color32::from_rgb(226, 234, 224));
            style.visuals.window_stroke =
                Stroke::new(1.0_f32, Color32::from_rgb(86, 102, 90));
            style.visuals.widgets.inactive.bg_stroke =
                Stroke::new(1.0_f32, crate::ui_widgets::BUTTON_BORDER);
            style.visuals.widgets.noninteractive.bg_stroke =
                Stroke::new(1.0_f32, Color32::from_rgb(94, 110, 98));
            style.visuals.widgets.hovered.bg_stroke =
                Stroke::new(1.0_f32, Color32::from_rgb(88, 148, 98));
            style.visuals.widgets.active.bg_stroke =
                Stroke::new(1.0_f32, Color32::from_rgb(108, 174, 118));
            style.visuals.selection.stroke = Stroke::new(1.0_f32, self.accent());
        }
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
        style.spacing.window_margin = egui::Margin::same(12);
        style.spacing.menu_margin = egui::Margin {
            left: 6,
            right: 6,
            top: 6,
            bottom: 8,
        };
        style.visuals.widgets.inactive.expansion = 0.0;
        style.visuals.widgets.hovered.expansion = 0.0;
        style.visuals.widgets.active.expansion = 0.0;
        style.animation_time = if self.reduced_motion() { 0.0 } else { 0.18 };
        ctx.set_global_style(style);
    }

    pub fn show_settings(&mut self, ctx: &egui::Context) {
        let Some(step) = self.wizard_step else {
            return;
        };
        let mut open = true;
        let (id, size) = step.window();
        crate::ui_dialogs::Window::new("msg.c407960b916f3446")
            .id(egui::Id::unique(id))
            .open(&mut open)
            .modal(true)
            .modal_min_width(size[0])
            .body_scroll(false)
            .default_size(size)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let accent = ui.visuals().selection.stroke.color;
                    let muted = ui.visuals().weak_text_color();
                    let lang_active = step == SetupStep::Language;
                    let theme_active = step == SetupStep::Theme;
                    let lang_label = format!(
                        "{}1. {}",
                        if lang_active { "● " } else { "" },
                        crate::i18n::text("msg.5bd57038dbadd651")
                    );
                    let theme_label = format!(
                        "{}2. {}",
                        if theme_active { "● " } else { "" },
                        crate::i18n::text("msg.1731619efa3a66aa")
                    );
                    let mut lang_text = RichText::new(lang_label)
                        .color(if lang_active { accent } else { muted });
                    if lang_active {
                        lang_text = lang_text.strong();
                    }
                    ui.label(lang_text);
                    ui.label(RichText::new("›").color(muted));
                    let mut theme_text = RichText::new(theme_label)
                        .color(if theme_active { accent } else { muted });
                    if theme_active {
                        theme_text = theme_text.strong();
                    }
                    ui.label(theme_text);
                });
                ui.separator();
                match step {
                    SetupStep::Language => {
                        if let Some(language) = self.setup_language_step(ui) {
                            crate::i18n::select(language);
                            self.wizard_step = Some(SetupStep::Theme);
                        }
                    }
                    SetupStep::Theme => match self.setup_theme_step(ui).action {
                        ThemeStepAction::BackToLanguage => {
                            self.wizard_step = Some(SetupStep::Language);
                        }
                        ThemeStepAction::Finish => {
                            self.preferences.colors_configured = true;
                            self.save_preferences();
                            if self.error.is_empty() {
                                self.wizard_initial_theme = None;
                                self.wizard_step = None;
                            }
                        }
                        ThemeStepAction::None => {}
                    },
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

    fn setup_theme_step(&mut self, ui: &mut egui::Ui) -> ThemeStepOutcome {
        crate::ui_widgets::error_notification(ui, &self.error);
        let row_h = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let back_label = crate::i18n::text("msg.3fd2978ede4fed9c");
        let finish_label = crate::i18n::text("msg.38aa0ac1ffe1a361");
        let available = (ui.available_height() - row_h).max(1.0_f32);
        self.setup_theme(ui, available);
        let mut action = ThemeStepAction::None;
        let mut finish_rect = egui::Rect::NOTHING;
        crate::ui_widgets::dialog_actions(ui, |ui| {
            if ui.button(back_label).clicked() {
                action = ThemeStepAction::BackToLanguage;
            }
            let finish_resp = crate::ui_widgets::primary_action(ui, finish_label);
            finish_rect = finish_resp.rect;
            if finish_resp.clicked() {
                action = ThemeStepAction::Finish;
            }
        });
        ThemeStepOutcome {
            action,
            rect: finish_rect,
        }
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
                    let selected = self.selected_colors();
                    egui::ScrollArea::vertical()
                        .id_salt("first-launch-theme-preview-scroll")
                        .max_height(available)
                        .auto_shrink([false, true])
                        .show(preview, |preview| {
                            colors::theme_preview(preview, &selected, false);
                            preview.add_space(4.0);
                            let border = preview.visuals().widgets.noninteractive.bg_stroke;
                            let row_fill = preview.visuals().extreme_bg_color;
                            let sel_fill = preview.visuals().selection.bg_fill;
                            let text_col = preview.visuals().text_color();
                            let weak_col = preview.visuals().weak_text_color();
                            egui::Frame::NONE
                                .fill(row_fill)
                                .stroke(border)
                                .corner_radius(4.0)
                                .inner_margin(egui::Margin::symmetric(6, 4))
                                .show(preview, |ui| {
                                    egui::Grid::new("first-launch-sample-table")
                                        .num_columns(2)
                                        .spacing([12.0, 2.0])
                                        .show(ui, |ui| {
                                            ui.label(RichText::new("Host").small().strong().color(weak_col));
                                            ui.label(RichText::new("Status").small().strong().color(weak_col));
                                            ui.end_row();
                                            let (r, _) = ui.allocate_exact_size(
                                                egui::vec2(ui.available_width().min(120.0).max(60.0), 16.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().rect_filled(r, 2.0, sel_fill);
                                            ui.painter().text(
                                                r.left_center() + egui::vec2(4.0, 0.0),
                                                egui::Align2::LEFT_CENTER,
                                                "app-01.local",
                                                egui::TextStyle::Small.resolve(ui.style()),
                                                text_col,
                                            );
                                            ui.label(RichText::new("SSH · 22").small().color(text_col));
                                            ui.end_row();
                                        });
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.add_enabled(false, egui::Button::new(crate::i18n::text("msg.8fbe9b75cbdfbfa6")));
                                        let _ = crate::ui_widgets::primary_enabled(
                                            ui,
                                            crate::i18n::text("msg.38aa0ac1ffe1a361"),
                                            false,
                                        );
                                    });
                                });
                        });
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

#[derive(Clone)]
struct SwarmParticle {
    pos: egui::Pos2,
    vel: egui::Vec2,
    orbit_u: f32,
    orbit_speed: f32,
    orbit_offset: f32,
    cursor_radius: f32,
    phase: f32,
    glyph_seed: usize,
    font_size: f32,
}

#[derive(Clone)]
struct LanguageSwarmState {
    particles: Vec<SwarmParticle>,
    last_canvas: egui::Rect,
    clock: f32,
}

impl LanguageSwarmState {
    const COUNT: usize = 52;

    fn new(canvas: egui::Rect) -> Self {
        use std::f32::consts::TAU;
        let mut particles = Vec::with_capacity(Self::COUNT);
        let w = canvas.width().max(1.0);
        let h = canvas.height().max(1.0);
        for i in 0..Self::COUNT {
            // Deterministic low-discrepancy distribution across canvas (20-thread safe).
            let h1 = ((i * 73 + 19) % 997) as f32 / 997.0;
            let h2 = ((i * 151 + 47) % 991) as f32 / 991.0;
            let h3 = ((i * 227 + 83) % 983) as f32 / 983.0;
            let pos = egui::pos2(
                canvas.left() + 8.0 + h1 * (w - 16.0).max(1.0),
                canvas.top() + 8.0 + h2 * (h - 16.0).max(1.0),
            );
            particles.push(SwarmParticle {
                pos,
                vel: egui::Vec2::ZERO,
                orbit_u: i as f32 / Self::COUNT as f32,
                orbit_speed: 0.16 + h3 * 0.18,
                orbit_offset: 6.0 + h1 * 12.5,
                cursor_radius: 16.0 + h2 * 38.0,
                phase: h3 * TAU,
                glyph_seed: (i * 89 + 43) ^ (i * 23),
                font_size: 10.0 + h2 * 3.5,
            });
        }
        Self {
            particles,
            last_canvas: canvas,
            clock: 0.0,
        }
    }

    fn rescale_if_needed(&mut self, canvas: egui::Rect) {
        if (self.last_canvas.min - canvas.min).length_sq() < 0.25
            && (self.last_canvas.size() - canvas.size()).length_sq() < 0.25
        {
            return;
        }
        let old_w = self.last_canvas.width().max(1.0);
        let old_h = self.last_canvas.height().max(1.0);
        let new_w = canvas.width().max(1.0);
        let new_h = canvas.height().max(1.0);
        for p in &mut self.particles {
            let nx = ((p.pos.x - self.last_canvas.left()) / old_w).clamp(0.02, 0.98);
            let ny = ((p.pos.y - self.last_canvas.top()) / old_h).clamp(0.02, 0.98);
            p.pos = egui::pos2(canvas.left() + nx * new_w, canvas.top() + ny * new_h);
        }
        self.last_canvas = canvas;
    }

    fn step(
        &mut self,
        canvas: egui::Rect,
        pointer: Option<egui::Pos2>,
        hovered_card: Option<(egui::Rect, f32)>,
        dt: f32,
    ) {
        use std::f32::consts::TAU;
        if dt <= 0.0 {
            return;
        }
        self.clock += dt;

        let n = self.particles.len();
        let sep_radius = if hovered_card.is_some() { 13.0 } else { 18.0 };
        let sep_radius_sq = sep_radius * sep_radius;
        let mut sep_forces = vec![egui::Vec2::ZERO; n];
        for i in 0..n {
            for j in (i + 1)..n {
                let delta = self.particles[i].pos - self.particles[j].pos;
                let dist_sq = delta.length_sq();
                if dist_sq < sep_radius_sq {
                    let (dir, dist) = if dist_sq > 1e-4 {
                        let d = dist_sq.sqrt();
                        (delta / d, d)
                    } else {
                        let ang = self.particles[i].phase;
                        (egui::vec2(ang.cos(), ang.sin()), 0.1)
                    };
                    let strength = (1.0 - dist / sep_radius) * 260.0;
                    let f = dir * strength;
                    sep_forces[i] += f;
                    sep_forces[j] -= f;
                }
            }
        }

        let bounds = if canvas.width() > 12.0 && canvas.height() > 12.0 {
            canvas.shrink(5.0)
        } else {
            canvas
        };
        let active_pointer = pointer.filter(|pt| canvas.contains(*pt));

        for (i, p) in self.particles.iter_mut().enumerate() {
            let mut accel = sep_forces[i];
            let max_speed = if let Some((card_rect, card_rounding)) = hovered_card {
                p.orbit_u = (p.orbit_u + dt * p.orbit_speed).rem_euclid(1.0);
                let expanded = card_rect.expand(p.orbit_offset);
                let exp_rounding = card_rounding + p.orbit_offset * 0.65;
                let target = rounded_rect_perimeter_point(expanded, exp_rounding, p.orbit_u);
                accel += (target - p.pos) * 14.0;

                // Keep glyphs clinging outside the card so card text stays 100% readable.
                let exclusion = card_rect.expand(3.0);
                if exclusion.contains(p.pos) {
                    let out = p.pos - card_rect.center();
                    let dir = if out.length_sq() > 1e-4 {
                        out.normalized()
                    } else {
                        egui::vec2(p.phase.cos(), p.phase.sin())
                    };
                    accel += dir * 620.0;
                }
                accel -= p.vel * 5.2;
                420.0
            } else if let Some(cursor) = active_pointer {
                p.orbit_u = (p.orbit_u + dt * p.orbit_speed * 0.75).rem_euclid(1.0);
                let ang = p.orbit_u * TAU + p.phase;
                let rad = p.cursor_radius * (0.86 + 0.14 * (self.clock * 1.8 + p.phase).sin());
                let target = cursor + egui::vec2(ang.cos() * rad, ang.sin() * rad * 0.82);
                accel += (target - p.pos) * 7.5 - p.vel * 3.8;
                340.0
            } else {
                let rx = (canvas.width() * 0.42).max(12.0);
                let ry = (canvas.height() * 0.40).max(12.0);
                let tx = canvas.center().x
                    + rx * (self.clock * 0.28 + p.phase).cos()
                        * (0.55 + 0.45 * (p.phase * 2.1).sin());
                let ty = canvas.center().y
                    + ry * (self.clock * 0.36 + p.phase * 1.7).sin()
                        * (0.55 + 0.45 * (p.phase * 1.3).cos());
                let target = egui::pos2(tx, ty);
                accel += (target - p.pos) * 1.8 - p.vel * 2.4;
                140.0
            };

            p.vel += accel * dt;
            let speed = p.vel.length();
            if speed > max_speed {
                p.vel = p.vel * (max_speed / speed);
            }
            p.pos += p.vel * dt;

            if p.pos.x < bounds.left() {
                p.pos.x = bounds.left();
                p.vel.x = p.vel.x.abs() * 0.5;
            } else if p.pos.x > bounds.right() {
                p.pos.x = bounds.right();
                p.vel.x = -p.vel.x.abs() * 0.5;
            }
            if p.pos.y < bounds.top() {
                p.pos.y = bounds.top();
                p.vel.y = p.vel.y.abs() * 0.5;
            } else if p.pos.y > bounds.bottom() {
                p.pos.y = bounds.bottom();
                p.vel.y = -p.vel.y.abs() * 0.5;
            }
        }
    }
}

/// Returns a uniform arc-length point along the clockwise perimeter of a rounded rectangle
/// for normalized parameter `u` in `[0.0, 1.0)`.
fn rounded_rect_perimeter_point(rect: egui::Rect, rounding: f32, u: f32) -> egui::Pos2 {
    use std::f32::consts::{FRAC_PI_2, PI};
    let r = rounding
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5)
        .max(0.0);
    let w = (rect.width() - 2.0 * r).max(0.0);
    let h = (rect.height() - 2.0 * r).max(0.0);
    let arc = FRAC_PI_2 * r;
    let perim = 2.0 * w + 2.0 * h + 4.0 * arc;
    if perim <= 1e-3 {
        return rect.center();
    }
    let mut d = u.rem_euclid(1.0) * perim;
    if d <= w {
        return egui::pos2(rect.left() + r + d, rect.top());
    }
    d -= w;
    if d <= arc && r > 1e-4 {
        let a = -FRAC_PI_2 + (d / r);
        return egui::pos2(rect.right() - r + r * a.cos(), rect.top() + r + r * a.sin());
    }
    d -= arc;
    if d <= h {
        return egui::pos2(rect.right(), rect.top() + r + d);
    }
    d -= h;
    if d <= arc && r > 1e-4 {
        let a = d / r;
        return egui::pos2(
            rect.right() - r + r * a.cos(),
            rect.bottom() - r + r * a.sin(),
        );
    }
    d -= arc;
    if d <= w {
        return egui::pos2(rect.right() - r - d, rect.bottom());
    }
    d -= w;
    if d <= arc && r > 1e-4 {
        let a = FRAC_PI_2 + (d / r);
        return egui::pos2(
            rect.left() + r + r * a.cos(),
            rect.bottom() - r + r * a.sin(),
        );
    }
    d -= arc;
    if d <= h {
        return egui::pos2(rect.left(), rect.bottom() - r - d);
    }
    d -= h;
    if r > 1e-4 {
        let a = PI + (d / r).min(FRAC_PI_2);
        return egui::pos2(rect.left() + r + r * a.cos(), rect.top() + r + r * a.sin());
    }
    egui::pos2(rect.left(), rect.top())
}

fn distance_to_rect(rect: egui::Rect, p: egui::Pos2) -> f32 {
    let dx = (rect.left() - p.x).max(0.0).max(p.x - rect.right());
    let dy = (rect.top() - p.y).max(0.0).max(p.y - rect.bottom());
    (dx * dx + dy * dy).sqrt()
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let t = t.clamp(0.0, 1.0);
    (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8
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
    let id = ui.scope_id().with("language-orbit");
    let dt = ui.input(|input| input.stable_dt).clamp(0.0, 0.05);
    let pointer_pos = ui.input(|input| input.pointer.hover_pos());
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

    // Phase 1: interact with the 6 language cards first so the swarm knows the exact
    // hovered card's rounded-rect perimeter this frame with zero 1-frame lag.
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

    struct CardDraw {
        position: egui::Pos2,
        rest: egui::Vec2,
        size: egui::Vec2,
        scale: f32,
        bubble: Rect,
        rounding: f32,
        fill: Color32,
        edge: Color32,
        label: &'static str,
    }

    let mut hovered = None;
    let mut hovered_card: Option<(Rect, f32)> = None;
    let mut selection = None;
    let mut focused_index: Option<usize> = None;
    let mut cards_to_draw = Vec::with_capacity(count);
    for (index, language, depth, position) in chips {
        let chip_id = id.with(index);
        let rest = card * (0.94 + 0.16 * depth);
        let previous_scale = ui.data(|data| data.get_temp::<f32>(chip_id).unwrap_or(1.));
        let rect = Rect::from_center_size(position, rest * previous_scale);
        let label = language.native_name();
        let response = ui
            .interact(rect, chip_id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        if response.hovered() {
            hovered = Some(index);
        }
        if response.has_focus() {
            focused_index = Some(index);
        }
        if response.clicked()
            || (response.has_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space)))
        {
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
        if response.hovered() {
            hovered_card = Some((bubble, rounding));
        }
        cards_to_draw.push(CardDraw {
            position,
            rest,
            size,
            scale,
            bubble,
            rounding,
            fill,
            edge,
            label,
        });
    }
    if let Some(current_idx) = focused_index {
        let next = ui.input(|i| i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowDown));
        let prev = ui.input(|i| i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowUp));
        if next {
            ui.memory_mut(|m| m.request_focus(id.with((current_idx + 1) % count)));
        } else if prev {
            ui.memory_mut(|m| m.request_focus(id.with((current_idx + count - 1) % count)));
        }
    } else if ui.input(|i| {
        i.key_pressed(egui::Key::ArrowRight)
            || i.key_pressed(egui::Key::ArrowDown)
            || i.key_pressed(egui::Key::ArrowLeft)
            || i.key_pressed(egui::Key::ArrowUp)
    }) {
        let cur = Language::ALL
            .iter()
            .position(|&l| l == crate::i18n::language())
            .unwrap_or(0);
        ui.memory_mut(|m| m.request_focus(id.with(cur)));
    }

    // Phase 2: step and paint the interactive background glyph swarm behind the cards.
    if !minimalist {
        const GLYPHS: [&str; 26] = [
            "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "F", "Z",
            "ア", "カ", "キ", "サ", "シ", "テ", "ナ", "ハ", "マ", "ラ", "ヨ", "ヲ", "ン",
        ];
        let swarm_id = id.with("swarm");
        let mut swarm = ui.data(|data| {
            data.get_temp::<LanguageSwarmState>(swarm_id)
                .unwrap_or_else(|| LanguageSwarmState::new(canvas))
        });
        swarm.rescale_if_needed(canvas);
        if !reduced_motion {
            swarm.step(canvas, pointer_pos, hovered_card, dt);
        }
        let time = ui.input(|input| input.time);
        let tick = if reduced_motion { 0 } else { (time * 9.0) as usize };
        for p in &swarm.particles {
            let glyph = GLYPHS[(p.glyph_seed + tick / (2 + p.glyph_seed % 4)) % GLYPHS.len()];
            let base_r = 40 + (p.glyph_seed % 18) as u8;
            let base_g = 62 + (p.glyph_seed % 26) as u8;
            let base_b = 54 + (p.glyph_seed % 20) as u8;
            let color = if let Some((card_rect, _)) = hovered_card {
                let dist = distance_to_rect(card_rect, p.pos);
                let glow = (1.0 - dist / 48.0).clamp(0.0, 1.0);
                let pulse = 0.85 + 0.15 * (swarm.clock * 3.0 + p.phase).sin();
                let t = (glow * pulse).clamp(0.0, 1.0);
                Color32::from_rgb(
                    lerp_u8(base_r, 92, t),
                    lerp_u8(base_g, 224, t),
                    lerp_u8(base_b, 170, t),
                )
            } else if let Some(cursor) = pointer_pos.filter(|pt| canvas.contains(*pt)) {
                let dist = (p.pos - cursor).length();
                let glow = (1.0 - dist / 85.0).clamp(0.0, 1.0);
                Color32::from_rgb(
                    lerp_u8(base_r, 76, glow),
                    lerp_u8(base_g, 184, glow),
                    lerp_u8(base_b, 142, glow),
                )
            } else {
                Color32::from_rgb(base_r, base_g, base_b)
            };
            painter.text(
                p.pos,
                Align2::CENTER_CENTER,
                glyph,
                FontId::monospace(p.font_size),
                color,
            );
        }
        ui.data_mut(|data| data.insert_temp(swarm_id, swarm));
    }

    // Phase 3: paint the 6 language cards on top so labels stay crisp and unobstructed.
    for c in cards_to_draw {
        painter.rect_filled(c.bubble.translate(vec2(0., 3.)), c.rounding, Color32::BLACK);
        painter.rect(
            c.bubble,
            c.rounding,
            c.fill,
            Stroke::new(1.5_f32, c.edge),
            egui::StrokeKind::Inside,
        );
        let font = FontId::proportional((c.rest.y * 0.38).min(15.) * c.scale);
        let text = painter.layout_no_wrap(c.label.to_owned(), font.clone(), Color32::WHITE);
        let font = FontId::proportional(font.size * (c.size.x * 0.8 / text.size().x.max(1.)).min(1.));
        painter.text(c.position, Align2::CENTER_CENTER, c.label, font, Color32::WHITE);
    }

    ui.data_mut(|data| data.insert_temp(id, (angle, hovered)));
    if !reduced_motion && !minimalist {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
    selection
}

pub(crate) fn welcome_credits(ui: &mut egui::Ui, welcome: bool, reduced: bool) {
    let id = egui::Id::unique("welcome-credits-start");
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


