use crate::{rdp_transport::Frame, remote_surface::Surface};
use anyhow::Result;
use eframe::egui;
use ironrdp_client::rdp::{SystemCommand, WindowUpdate};
use ironrdp_pdu::window::{ShowState, WindowOrderBody, WindowingOrder};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const MAX_WINDOWS: usize = 64;
const MAX_WINDOW_PIXELS: usize = 8 * 1024 * 1024;
const MAX_TOTAL_PIXELS: usize = 16 * 1024 * 1024;
const AWAITING_NATIVE_TIMEOUT: Duration = Duration::from_millis(750);

pub(crate) struct RemoteWindow {
    pub title: String,
    pub origin: (i32, i32),
    pub size: (u16, u16),
    pub surface: Surface,
    pub shown: bool,
    presentation: Presentation,
    last_native_size: Option<(u16, u16)>,
    gfx: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PresentationMode {
    Normal,
    Minimized,
    Maximized,
}

#[derive(Default)]
struct Presentation {
    requested: Option<PresentationMode>,
    awaiting_native: Option<(PresentationMode, Instant)>,
    observed: Option<PresentationMode>,
}

impl RemoteWindow {
    pub fn sync_size(&mut self, ui: &egui::Ui, size: (u16, u16)) {
        if ui.ctx().embed_viewports() || size.0 == 0 || size.1 == 0 {
            return;
        }
        let previous = self.last_native_size.get_or_insert(size);
        if *previous == size
            || ui.input(|input| {
                let viewport = input.viewport();
                viewport.minimized == Some(true) || viewport.maximized == Some(true)
            })
        {
            return;
        }
        *previous = size;
        let density = ui.ctx().pixels_per_point();
        let requested = egui::vec2(f32::from(size.0), f32::from(size.1)) / density;
        let maximum = ui.input(|input| {
            let viewport = input.viewport();
            let max = viewport.outer_rect
                .and_then(|outer| crate::ui_dialogs::native_work_area(outer.center() * density))
                .map(|work| work.size() / density)
                .or(viewport.monitor_size)?;
            let frame = viewport.outer_rect.zip(viewport.inner_rect)
                .map_or(egui::vec2(16.0, 39.0), |(outer, inner)| {
                    (outer.size() - inner.size()).max(egui::Vec2::ZERO)
                });
            Some((max - frame).max(egui::Vec2::splat(1.0)))
        });
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::InnerSize(
            maximum.map_or(requested, |max| requested.min(max)),
        ));
    }

    pub fn sync_presentation(&mut self, ui: &egui::Ui) -> Option<SystemCommand> {
        let visible = ui.input(|input| {
            let info = input.viewport();
            match (info.minimized, info.maximized) {
                (Some(true), _) => Some(PresentationMode::Minimized),
                (_, Some(true)) => Some(PresentationMode::Maximized),
                (Some(false), Some(false)) => Some(PresentationMode::Normal),
                _ => None,
            }
        });
        if let Some(requested) = self.presentation.requested.take() {
            if visible != Some(requested) {
                match requested {
                    PresentationMode::Normal => {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                    }
                    PresentationMode::Minimized => ui
                        .ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                    PresentationMode::Maximized => {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                    }
                }
                self.presentation.awaiting_native = Some((requested, Instant::now()));
            } else {
                self.presentation.awaiting_native = None;
                self.presentation.observed = visible;
            }
            return None;
        }
        let visible = visible?;
        self.presentation.observe_at(visible, Instant::now())
    }
}

impl Presentation {
    

    fn observe_at(&mut self, visible: PresentationMode, now: Instant) -> Option<SystemCommand> {
        if let Some((expected, started)) = self.awaiting_native {
            if visible == expected {
                self.awaiting_native = None;
                self.observed = Some(visible);
                return None;
            }
            if now.saturating_duration_since(started) >= AWAITING_NATIVE_TIMEOUT {
                self.awaiting_native = None;
                self.observed = Some(visible);
            } else {
                return None;
            }
        }
        let previous = self.observed.replace(visible)?;
        (previous != visible).then_some(match visible {
            PresentationMode::Normal => SystemCommand::Restore,
            PresentationMode::Minimized => SystemCommand::Minimize,
            PresentationMode::Maximized => SystemCommand::Maximize,
        })
    }
}

#[derive(Default)]
pub(crate) struct Windows {
    pub entries: BTreeMap<u32, RemoteWindow>,
    frame: Option<Frame>,
    classic_dirty: bool,
}

impl Windows {
    pub fn apply_orders(&mut self, session: u64, orders: Vec<WindowingOrder>) {
        self.classic_dirty |= !orders.is_empty();
        for order in orders {
            let window = match order {
                WindowingOrder::Desktop(desktop) => {
                    if desktop.resets_windows() {
                        self.entries.clear();
                        self.frame = None;
                    }
                    continue;
                }
                WindowingOrder::Window(window) => window,
                _ => continue,
            };
            match window.body {
                WindowOrderBody::Deleted => {
                    self.entries.remove(&window.window_id);
                }
                WindowOrderBody::State(state) => {
                    if window.is_new
                        && (self.entries.contains_key(&window.window_id)
                            || self.entries.len() < MAX_WINDOWS)
                    {
                        self.entries.insert(
                            window.window_id,
                            RemoteWindow {
                                title: String::new(),
                                origin: (0, 0),
                                size: (0, 0),
                                shown: true,
                                presentation: Presentation::default(),
                                last_native_size: None,
                                gfx: false,
                                surface: Surface::new(format!(
                                    "rdp-rail-{session}-{}",
                                    window.window_id
                                )),
                            },
                        );
                    }
                    let Some(entry) = self.entries.get_mut(&window.window_id) else {
                        continue;
                    };
                    if let Some(title) = state.title {
                        entry.title = title
                            .chars()
                            .filter(|ch| !ch.is_control())
                            .take(240)
                            .collect();
                    }
                    if let Some(offset) = state.window_offset {
                        entry.origin = (offset.x, offset.y);
                    }
                    if let Some(size) = state.window_size {
                        entry.size = (
                            u16::try_from(size.width).unwrap_or(0),
                            u16::try_from(size.height).unwrap_or(0),
                        );
                    }
                    if let Some(show) = state.show_state {
                        entry.shown = show != ShowState::Hide;
                        entry.presentation.requested = match show {
                            ShowState::Hide => None,
                            ShowState::Show => Some(PresentationMode::Normal),
                            ShowState::Minimized => Some(PresentationMode::Minimized),
                            ShowState::Maximized => Some(PresentationMode::Maximized),
                        };
                    }
                }
                _ => {}
            }
        }
    }

    pub fn update_frame(&mut self, frame: Frame) -> Result<()> {
        let area = usize::from(frame.width) * usize::from(frame.height);
        if area == 0 || area > 64 * 1024 * 1024 || frame.pixels.len() != area {
            return Err(crate::rdp_transport::RdpText("msg.248ac87a33766e93").into());
        }
        self.frame = Some(frame);
        self.classic_dirty = true;
        Ok(())
    }

    fn surface_fits(&self, id: u32, (width, height): (u16, u16)) -> bool {
        let area = width as usize * height as usize;
        if area == 0 || area > MAX_WINDOW_PIXELS {
            return false;
        }
        let rest = self
            .entries
            .iter()
            .filter(|(key, _)| **key != id)
            .map(|(_, entry)| entry.surface.width as usize * entry.surface.height as usize)
            .sum::<usize>();
        rest + area <= MAX_TOTAL_PIXELS
    }

    pub fn apply_graphics(
        &mut self,
        ctx: &egui::Context,
        updates: Vec<WindowUpdate>,
    ) -> Result<()> {
        for update in updates {
            let Ok(id) = u32::try_from(update.window_id) else {
                continue;
            };
            if !self.surface_fits(id, (update.width, update.height)) {
                continue;
            }
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            entry.surface.update_rgba_region(
                ctx,
                (update.width, update.height),
                crate::remote_surface::RgbaRegion {
                    left: update.region.left,
                    top: update.region.top,
                    right: update.region.right,
                    bottom: update.region.bottom,
                },
                &update.data,
            )?;
            entry.gfx = true;
        }
        Ok(())
    }

    pub fn update_classic_windows(
        &mut self,
        ctx: &egui::Context,
        desktop_origin: (i32, i32),
    ) -> Result<()> {
        if !std::mem::take(&mut self.classic_dirty) {
            return Ok(());
        }
        let Some(frame) = self.frame.as_ref() else {
            return Ok(());
        };
        let mut remaining = MAX_TOTAL_PIXELS.saturating_sub(
            self.entries
                .values()
                .map(|entry| entry.surface.width as usize * entry.surface.height as usize)
                .sum::<usize>(),
        );
        for entry in self
            .entries
            .values_mut()
            .filter(|entry| entry.shown && !entry.gfx)
        {
            let (width, height) = entry.size;
            let area = width as usize * height as usize;
            let old = entry.surface.width as usize * entry.surface.height as usize;
            if area == 0 || area > MAX_WINDOW_PIXELS || area > remaining + old {
                continue;
            }
            let pixels = crop(frame, framebuffer_origin(entry.origin, desktop_origin), entry.size);
            entry.surface.update(ctx, width, height, &pixels)?;
            remaining = remaining + old - area;
        }
        Ok(())
    }
}

pub(crate) fn framebuffer_origin(origin: (i32, i32), desktop: (i32, i32)) -> (i32, i32) {
    (origin.0.saturating_sub(desktop.0), origin.1.saturating_sub(desktop.1))
}

pub(crate) fn pointer_coordinates(
    position: egui::Pos2,
    rect: egui::Rect,
    origin: (i32, i32),
    size: (u16, u16),
) -> (u16, u16) {
    let coordinate = |position: f32, start: f32, span: f32, origin: i32, size: u16| {
        let local = if span.is_finite() && span > 0.0 {
            (((position - start) / span) * f32::from(size)) as u16
        } else {
            0
        };
        (i64::from(origin) + i64::from(local.min(size.saturating_sub(1))))
            .clamp(0, i64::from(u16::MAX)) as u16
    };
    (
        coordinate(position.x, rect.left(), rect.width(), origin.0, size.0),
        coordinate(position.y, rect.top(), rect.height(), origin.1, size.1),
    )
}

fn crop(frame: &Frame, (x, y): (i32, i32), (width, height): (u16, u16)) -> Vec<u32> {
    let w = width as usize;
    let mut pixels = vec![0; w * height as usize];
    let (x, y) = (i64::from(x), i64::from(y));
    let x0 = x.max(0);
    let x1 = (x + i64::from(width)).min(i64::from(frame.width));
    let y0 = y.max(0);
    let y1 = (y + i64::from(height)).min(i64::from(frame.height));
    if x0 >= x1 || y0 >= y1 {
        return pixels;
    }
    let copied = (x1 - x0) as usize;
    for row in y0..y1 {
        let src = row as usize * frame.width as usize + x0 as usize;
        let dst = (row - y) as usize * w + (x0 - x) as usize;
        pixels[dst..dst + copied].copy_from_slice(&frame.pixels[src..src + copied]);
    }
    pixels
}


