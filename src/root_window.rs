#[cfg(any(windows, test))]
use eframe::egui::Pos2;
use eframe::egui::{self, Vec2};
use serde::{Deserialize, Serialize};

const FILE: &str = "main-window-state.json";
const LEGACY_MAXIMIZED: &str = "main-window-maximized.json";
const DEFAULT_SIZE: Vec2 = egui::vec2(1280., 820.);
const MIN_SIZE: Vec2 = egui::vec2(320., 180.);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    Normal,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    mode: Mode,
    normal_size: Option<[f32; 2]>,
    position_pixels: Option<[f32; 2]>,
}

impl State {
    pub(crate) fn load() -> Self {
        crate::storage::load::<Option<Self>>(FILE)
            .ok()
            .flatten()
            .unwrap_or_else(|| Self {
                mode: if crate::storage::load(LEGACY_MAXIMIZED).unwrap_or(false) {
                    Mode::Maximized
                } else {
                    Mode::Normal
                },
                ..Default::default()
            })
    }

    pub(crate) fn save(&self) -> anyhow::Result<()> {
        crate::storage::save(FILE, self)
    }

    fn size(self) -> Vec2 {
        self.normal_size
            .map(Vec2::from)
            .filter(|size| size.is_finite() && size.x > 0. && size.y > 0.)
            .unwrap_or(DEFAULT_SIZE)
            .max(MIN_SIZE)
    }

    pub(crate) fn viewport(self) -> egui::ViewportBuilder {
        let mode = if cfg!(target_os = "linux") && self.mode == Mode::Fullscreen && is_gnome() {
            Mode::Maximized
        } else {
            self.mode
        };
        egui::ViewportBuilder::default()
            .with_inner_size(self.size())
            .with_min_inner_size(MIN_SIZE)
            .with_maximized(mode == Mode::Maximized)
            .with_fullscreen(mode == Mode::Fullscreen)
    }

    pub(crate) fn startup_fit(self) -> StartupFit {
        let mode = if cfg!(target_os = "linux") && self.mode == Mode::Fullscreen && is_gnome() {
            Mode::Maximized
        } else {
            self.mode
        };
        StartupFit {
            normal_size: (cfg!(target_os = "linux") && mode == Mode::Normal)
                .then(|| self.size()),
            expect_maximized: mode == Mode::Maximized,
            expect_fullscreen: mode == Mode::Fullscreen,
            ..Default::default()
        }
    }

    pub(crate) fn observe(&mut self, viewport: &egui::ViewportInfo, drawable: Vec2, scale: f32) {
        if viewport.minimized == Some(true) {
            return;
        }
        self.mode = match (viewport.fullscreen, viewport.maximized) {
            (Some(true), _) => Mode::Fullscreen,
            (Some(false), Some(true)) => Mode::Maximized,
            (Some(false), Some(false)) => Mode::Normal,
            _ => return,
        };
        if self.mode != Mode::Normal {
            return;
        }
        let native_scale = viewport.native_pixels_per_point.unwrap_or(scale);
        let size =
            viewport.inner_rect.map_or(drawable, |rect| rect.size()) * (scale / native_scale);
        if size.is_finite() && size.x > 0. && size.y > 0. {
            self.normal_size = Some(size.into());
            self.position_pixels = viewport
                .outer_rect
                .map(|rect| rect.min * scale)
                .filter(|position| position.is_finite())
                .map(|position| [position.x, position.y])
                .or(self.position_pixels);
        }
    }

    #[cfg(windows)]
    pub(crate) fn restore_windows(self, builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
        use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;

        let position = self
            .position_pixels
            .map(Pos2::from)
            .filter(|position| position.is_finite());
        let size = self.size();
        let initial_probe = position.unwrap_or(Pos2::ZERO);
        let initial = crate::ui_dialogs::native_work_area_with_scale(initial_probe);
        let initial_scale = initial.map_or(1.0, |(_, scale)| scale);
        let probe = probe_center_pixels(position, size, initial_scale);
        let Some((work, scale)) = crate::ui_dialogs::native_work_area_with_scale(probe).or(initial)
        else {
            return builder;
        };
        let desired_origin = position.unwrap_or(work.center() - size * scale * 0.5);
        let (position, size) = fit(desired_origin, size, work, scale);
        let builder = builder.with_inner_size(size);
        let system_scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.;
        builder.with_position(position / system_scale)
    }
    #[cfg(target_os = "linux")]
    pub(crate) fn restore_linux_x11(
        self,
        builder: egui::ViewportBuilder,
    ) -> egui::ViewportBuilder {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_none() {
            return builder;
        }
        let position = self
            .position_pixels
            .map(egui::Pos2::from)
            .filter(|position| position.is_finite());
        let size = self.size();
        let scale = linux_x11_scale_factor();
        let probe = probe_center_pixels(position, size, scale);
        let Some(work) = crate::ui_dialogs::native_work_area(probe) else {
            return builder;
        };
        let desired_origin = position.unwrap_or(work.center() - size * scale * 0.5);
        let (position, size) = fit(desired_origin, size, work, scale);
        builder
            .with_inner_size(size)
            .with_position(position / scale)
    }
}

#[cfg(any(windows, target_os = "linux", test))]
fn probe_center_pixels(position: Option<egui::Pos2>, size: Vec2, scale: f32) -> egui::Pos2 {
    let scale = if scale.is_finite() && scale > 0. {
        scale
    } else {
        1.0
    };
    position.map_or(egui::Pos2::ZERO, |position| position + size * scale * 0.5)
}

#[cfg(target_os = "linux")]
fn linux_x11_scale_factor() -> f32 {
    if let Ok(raw) = std::env::var("GDK_SCALE") {
        if let Ok(v) = raw.trim().parse::<f32>() {
            if v.is_finite() && (0.75..=2.5).contains(&v) {
                return v;
            }
        }
    }
    if gtk::init().is_ok() {
        use gtk::gdk::prelude::*;
        if let Some(display) = gtk::gdk::Display::default() {
            if let Some(monitor) = display
                .primary_monitor()
                .or_else(|| display.monitor(0))
            {
                let factor = monitor.scale_factor() as f32;
                if factor.is_finite() && factor >= 1.0 {
                    return factor;
                }
            }
        }
    }
    1.0
}

#[cfg(any(windows, target_os = "linux", test))]
fn fit(position: egui::Pos2, size: Vec2, work: egui::Rect, scale: f32) -> (egui::Pos2, Vec2) {
    let saved = crate::ui_dialogs::SavedPlacement::new(position);
    let planned = crate::ui_dialogs::place_window(size * scale, Some(saved), work, Some(work));
    (planned.min, planned.size() / scale)
}

#[derive(Default)]
pub(crate) struct StartupFit {
    normal_size: Option<Vec2>,
    expect_maximized: bool,
    expect_fullscreen: bool,
    unmaximize_deadline: Option<f64>,
    maximize_deadline: Option<f64>,
    fullscreen_deadline: Option<f64>,
    done: bool,
}

impl StartupFit {
    pub(crate) fn settle(&mut self, ctx: &egui::Context) -> bool {
        if self.done || ctx.embed_viewports() {
            return true;
        }
        if self.expect_fullscreen {
            let (fullscreen, now) = ctx.input(|input| {
                let viewport = input.viewport();
                (viewport.fullscreen, input.time)
            });
            if fullscreen == Some(true) {
                self.expect_fullscreen = false;
                self.done = true;
                return true;
            }
            if let Some(deadline) = self.fullscreen_deadline {
                if now < deadline {
                    return false;
                }
                self.expect_fullscreen = false;
                self.done = true;
                return true;
            }
            self.fullscreen_deadline = Some(now + 1.);
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            return false;
        }
        if self.expect_maximized {
            let (maximized, fullscreen, now) = ctx.input(|input| {
                let viewport = input.viewport();
                (viewport.maximized, viewport.fullscreen, input.time)
            });
            if maximized == Some(true) || fullscreen == Some(true) {
                self.expect_maximized = false;
                self.done = true;
                return true;
            }
            if let Some(deadline) = self.maximize_deadline {
                if now < deadline {
                    return false;
                }
                self.expect_maximized = false;
                self.done = true;
                return true;
            }
            self.maximize_deadline = Some(now + 1.);
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            return false;
        }
        if self.normal_size.is_some() {
            let (maximized, fullscreen, monitor, now) = ctx.input(|input| {
                let viewport = input.viewport();
                (
                    viewport.maximized,
                    viewport.fullscreen,
                    viewport.monitor_size,
                    input.time,
                )
            });
            if maximized == Some(true) && fullscreen == Some(false) && monitor.is_some() {
                if let Some(deadline) = self.unmaximize_deadline {
                    if now < deadline {
                        return false;
                    }
                    self.normal_size = None;
                } else {
                    self.unmaximize_deadline = Some(now + 1.);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                    ctx.request_repaint_after(std::time::Duration::from_secs(1));
                    return false;
                }
            }
        }
        self.done = fit_startup_size(ctx, self.normal_size);
        true
    }
}

pub(crate) fn is_gnome() -> bool {
    #[cfg(target_os = "linux")]
    {
        for key in ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"] {
            if let Ok(value) = std::env::var(key) {
                let lower = value.to_ascii_lowercase();
                if lower.contains("gnome") || lower.contains("ubuntu") {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg_attr(not(test), allow(dead_code))]
fn parse_dconf_number(raw: &str) -> Option<f32> {
    raw.trim()
        .trim_matches(|c: char| !c.is_ascii_digit() && c != '.')
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.)
}

#[cfg_attr(not(test), allow(dead_code))]
fn parse_gnome_dock_margins(
    dock_fixed: Option<&str>,
    intellihide: Option<&str>,
    dock_position: Option<&str>,
    icon_size: Option<&str>,
    panel_sizes: Option<&str>,
    panel_positions: Option<&str>,
) -> [f32; 4] {
    let mut margins: [f32; 4] = [0., 32., 0., 0.];
    let has_dock = dock_fixed.is_some()
        || intellihide.is_some()
        || dock_position.is_some()
        || icon_size.is_some();
    if has_dock
        && dock_fixed.map(str::trim) != Some("false")
        && intellihide.map(str::trim) != Some("true")
    {
        let icon = icon_size
            .and_then(parse_dconf_number)
            .unwrap_or(48.)
            .clamp(16., 128.);
        let reserve = icon + 24.;
        let pos = dock_position
            .map(|s| s.trim().trim_matches(&['\'', '"'][..]).to_ascii_uppercase())
            .unwrap_or_else(|| "BOTTOM".to_owned());
        match pos.as_str() {
            "LEFT" => margins[0] = margins[0].max(reserve),
            "RIGHT" => margins[2] = margins[2].max(reserve),
            "TOP" => margins[1] += reserve,
            _ => margins[3] = margins[3].max(reserve),
        }
    }
    if let Some(size) = panel_sizes.and_then(|raw| {
        raw.split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f32>().ok())
            .find(|v| *v >= 16.)
    }) {
        let size = size.clamp(20., 128.);
        let pos = panel_positions
            .map(|s| s.to_ascii_uppercase())
            .unwrap_or_else(|| "BOTTOM".to_owned());
        if pos.contains("TOP") {
            margins[1] = margins[1].max(size);
        } else if pos.contains("LEFT") {
            margins[0] = margins[0].max(size);
        } else if pos.contains("RIGHT") {
            margins[2] = margins[2].max(size);
        } else {
            margins[3] = margins[3].max(size);
        }
    }
    margins
}

#[cfg(any(target_os = "linux", test))]
fn parse_dconf_extensions_dump(dump: &str) -> [f32; 4] {
    let mut section = "";
    let mut dock_fixed = None;
    let mut intellihide = None;
    let mut dock_position = None;
    let mut icon_size = None;
    let mut panel_sizes = None;
    let mut panel_positions = None;
    for raw_line in dump.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = inner.trim();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match (section, key) {
            ("dash-to-dock", "dock-fixed") => dock_fixed = Some(value),
            ("dash-to-dock", "intellihide") => intellihide = Some(value),
            ("dash-to-dock", "dock-position") => dock_position = Some(value),
            ("dash-to-dock", "dash-max-icon-size") => icon_size = Some(value),
            ("dash-to-panel", "panel-sizes") => panel_sizes = Some(value),
            ("dash-to-panel", "panel-positions") => panel_positions = Some(value),
            _ => {}
        }
    }
    parse_gnome_dock_margins(
        dock_fixed,
        intellihide,
        dock_position,
        icon_size,
        panel_sizes,
        panel_positions,
    )
}

#[cfg(target_os = "linux")]
fn read_dconf_extensions_dump(timeout: std::time::Duration) -> Option<String> {
    use std::io::Read;
    let mut child = std::process::Command::new("dconf")
        .args(["dump", "/org/gnome/shell/extensions/"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut stdout = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = out.read_to_string(&mut stdout);
                }
                return Some(stdout);
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_dock_margins() -> [f32; 4] {
    static MARGINS: std::sync::OnceLock<[f32; 4]> = std::sync::OnceLock::new();
    *MARGINS.get_or_init(|| {
        if std::env::var_os("WAYLAND_DISPLAY").is_none()
            && std::env::var_os("DISPLAY").is_some()
            && gtk::init().is_ok()
        {
            use gtk::gdk::prelude::*;
            if let Some(display) = gtk::gdk::Display::default() {
                if let Some(monitor) = display
                    .primary_monitor()
                    .or_else(|| display.monitor(0))
                {
                    let geom = monitor.geometry();
                    let work = monitor.workarea();
                    let left = (work.x() - geom.x()).max(0) as f32;
                    let top = (work.y() - geom.y()).max(0) as f32;
                    let right = ((geom.x() + geom.width()) - (work.x() + work.width())).max(0) as f32;
                    let bottom =
                        ((geom.y() + geom.height()) - (work.y() + work.height())).max(0) as f32;
                    if left > 0. || top > 0. || right > 0. || bottom > 0. {
                        return [left, top, right, bottom];
                    }
                }
            }
        }
        if is_gnome() {
            if let Some(dump) = read_dconf_extensions_dump(std::time::Duration::from_millis(300)) {
                return parse_dconf_extensions_dump(&dump);
            }
            return parse_gnome_dock_margins(None, None, None, None, None, None);
        }
        [16., 48., 16., 16.]
    })
}

#[cfg(not(target_os = "linux"))]
fn linux_dock_margins() -> [f32; 4] {
    [8., 32., 8., 32.]
}

fn fit_startup_size(ctx: &egui::Context, normal_size: Option<Vec2>) -> bool {
    let (normal, outer, monitor) = ctx.input(|input| {
        let viewport = input.viewport();
        (
            viewport.maximized == Some(false)
                && viewport.fullscreen == Some(false)
                && viewport.minimized != Some(true),
            viewport.outer_rect,
            viewport.monitor_size,
        )
    });
    if !normal {
        return false;
    }
    let size = ctx.content_rect().size();
    #[cfg(windows)]
    if let Some(outer) = outer {
        let scale = ctx.pixels_per_point();
        let Some(work) = crate::ui_dialogs::native_work_area(outer.center() * scale) else {
            return false;
        };
        let (position, fitted) = fit(outer.min * scale, size, work, scale);
        if (size - fitted).length() > 1. {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(fitted));
        }
        if position.distance(outer.min * scale) > 1. {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position / scale));
        }
        return true;
    }
    let _ = outer;
    let Some(monitor) = monitor else {
        return false;
    };
    let zoom = ctx.zoom_factor();
    let desired = normal_size.map_or(size, |normal| normal / zoom);
    let margins = linux_dock_margins();
    let reserved = egui::vec2(margins[0] + margins[2] + 8., margins[1] + margins[3] + 8.);
    let fitted = desired.min((monitor - reserved / zoom).max(MIN_SIZE));
    if (size - fitted).length() > 1. {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(fitted));
    }
    true
}


