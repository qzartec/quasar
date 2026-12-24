use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use base64::Engine as _;
use eframe::egui;
use image::ImageEncoder as _;
use quasar_base::agent_protocol::{
    AgentErrorCode, ScreenshotResponse, SomMarker, WaitIdleResult, MAX_AGENT_BIN_RESP_BYTES,
};
use quasar_base::ui_automation::{UiNode, UiNodeSecurityClass, UiRect, UiRole, WindowSecurityClass};

pub const SCREENSHOT_MIME_PNG: &str = "image/png";
pub const REDACTION_COLOR_RGBA: [u8; 4] = [24, 16, 20, 255];
pub const SOM_BOX_COLOR_RGBA: [u8; 4] = [24, 210, 120, 255];
pub const SOM_BADGE_BG_RGBA: [u8; 4] = [14, 28, 22, 255];
pub const SOM_BADGE_FG_RGBA: [u8; 4] = [245, 255, 248, 255];
pub const SOM_BADGE_BORDER_RGBA: [u8; 4] = [24, 210, 120, 255];
pub const MAX_SOM_MARKERS: usize = 256;
pub const DEFAULT_SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_WAIT_IDLE_SETTLE_FRAMES: u32 = 3;
pub const DEFAULT_MAX_WAIT_IDLE_MS: u64 = 15_000;
const RESPONSE_JSON_HEADROOM_BYTES: usize = 128 * 1024;
const MIN_DOWNSCALE_SIDE: u32 = 64;
const DOWNSCALE_NUM: u64 = 3;
const DOWNSCALE_DEN: u64 = 4;

const GLYPH_0: [u8; 7] = [
    0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
];
const GLYPH_1: [u8; 7] = [
    0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
];
const GLYPH_2: [u8; 7] = [
    0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
];
const GLYPH_3: [u8; 7] = [
    0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
];
const GLYPH_4: [u8; 7] = [
    0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
];
const GLYPH_5: [u8; 7] = [
    0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
];
const GLYPH_6: [u8; 7] = [
    0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
];
const GLYPH_7: [u8; 7] = [
    0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
];
const GLYPH_8: [u8; 7] = [
    0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
];
const GLYPH_9: [u8; 7] = [
    0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
];
const GLYPH_LBRACKET: [u8; 7] = [
    0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110,
];
const GLYPH_RBRACKET: [u8; 7] = [
    0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110,
];

#[derive(Clone, Debug)]
struct PendingScreenshotRequest {
    request_id: String,
    window_security: WindowSecurityClass,
    annotate: bool,
    pixels_per_point: f32,
    secret_rects: Vec<egui::Rect>,
    nodes: Vec<UiNode>,
    requested_at: Instant,
}

#[derive(Clone, Debug)]
pub struct PreparedScreenshotJob {
    pub request_id: String,
    pub window_security: WindowSecurityClass,
    pub annotate: bool,
    pub pixels_per_point: f32,
    pub secret_rects: Vec<egui::Rect>,
    pub nodes: Vec<UiNode>,
}

pub struct ScreenshotCoordinator {
    pending: HashMap<egui::ViewportId, VecDeque<PendingScreenshotRequest>>,
    completed: std::sync::Arc<
        std::sync::Mutex<Vec<(egui::ViewportId, std::sync::Arc<egui::ColorImage>)>>,
    >,
    repaint_ctx: std::sync::Arc<std::sync::Mutex<Option<egui::Context>>>,
    timeout: Duration,
}

impl Default for ScreenshotCoordinator {
    fn default() -> Self {
        Self::new(DEFAULT_SCREENSHOT_TIMEOUT)
    }
}

impl ScreenshotCoordinator {
    pub fn new(timeout: Duration) -> Self {
        Self {
            pending: HashMap::new(),
            completed: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            repaint_ctx: std::sync::Arc::new(std::sync::Mutex::new(None)),
            timeout,
        }
    }

    pub fn set_repaint_ctx(&self, ctx: &egui::Context) {
        if let Ok(mut guard) = self.repaint_ctx.lock() {
            *guard = Some(ctx.clone());
        }
    }

    pub fn drain_completed(&self) -> Vec<(egui::ViewportId, std::sync::Arc<egui::ColorImage>)> {
        match self.completed.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn request_screenshot(
        &mut self,
        request_id: String,
        viewport_id: egui::ViewportId,
        window_security: WindowSecurityClass,
        annotate: bool,
        pixels_per_point: f32,
        secret_rects: Vec<egui::Rect>,
        nodes: Vec<UiNode>,
    ) -> Result<egui::ViewportCommand, AgentErrorCode> {
        self.request_screenshot_at(
            request_id,
            viewport_id,
            window_security,
            annotate,
            pixels_per_point,
            secret_rects,
            nodes,
            Instant::now(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn request_screenshot_at(
        &mut self,
        request_id: String,
        viewport_id: egui::ViewportId,
        window_security: WindowSecurityClass,
        annotate: bool,
        pixels_per_point: f32,
        secret_rects: Vec<egui::Rect>,
        nodes: Vec<UiNode>,
        now: Instant,
    ) -> Result<egui::ViewportCommand, AgentErrorCode> {
        if is_blocked_window_security(window_security) {
            return Err(AgentErrorCode::SecretWindowBlocked);
        }
        if request_id.is_empty() || !pixels_per_point.is_finite() || pixels_per_point <= 0.0 {
            return Err(AgentErrorCode::InvalidRequest);
        }
        self.pending
            .entry(viewport_id)
            .or_default()
            .push_back(PendingScreenshotRequest {
                request_id,
                window_security,
                annotate,
                pixels_per_point,
                secret_rects,
                nodes,
                requested_at: now,
            });
        let completed = std::sync::Arc::clone(&self.completed);
        let repaint_ctx = std::sync::Arc::clone(&self.repaint_ctx);
        Ok(egui::ViewportCommand::Screenshot(
            egui::ScreenshotCallback::new(move |image| {
                match completed.lock() {
                    Ok(mut guard) => guard.push((viewport_id, image)),
                    Err(poisoned) => poisoned.into_inner().push((viewport_id, image)),
                }
                if let Ok(guard) = repaint_ctx.lock() {
                    if let Some(ctx) = guard.as_ref() {
                        ctx.request_repaint();
                    }
                }
            }),
        ))
    }

    #[allow(dead_code)]
    pub fn on_screenshot_event(
        &mut self,
        viewport_id: egui::ViewportId,
        image: &egui::ColorImage,
    ) -> Option<(String, Result<ScreenshotResponse, AgentErrorCode>)> {
        let req = self.pop_pending(viewport_id)?;
        let result = process_color_image(
            image,
            req.pixels_per_point,
            req.window_security,
            &req.secret_rects,
            &req.nodes,
            req.annotate,
        );
        Some((req.request_id, result))
    }

    pub fn take_pending_job(
        &mut self,
        viewport_id: egui::ViewportId,
        current_window_security: WindowSecurityClass,
        extra_secret_rects: &[egui::Rect],
    ) -> Option<Result<PreparedScreenshotJob, (String, AgentErrorCode)>> {
        let req = self.pop_pending(viewport_id)?;
        let effective_security = if is_blocked_window_security(current_window_security) {
            current_window_security
        } else {
            req.window_security
        };
        if is_blocked_window_security(effective_security) {
            return Some(Err((req.request_id, AgentErrorCode::SecretWindowBlocked)));
        }
        let mut combined_secrets = req.secret_rects;
        combined_secrets.extend_from_slice(extra_secret_rects);
        Some(Ok(PreparedScreenshotJob {
            request_id: req.request_id,
            window_security: effective_security,
            annotate: req.annotate,
            pixels_per_point: req.pixels_per_point,
            secret_rects: combined_secrets,
            nodes: req.nodes,
        }))
    }

    #[allow(dead_code)]
    pub fn on_screenshot_event_with_overrides(
        &mut self,
        viewport_id: egui::ViewportId,
        image: &egui::ColorImage,
        current_window_security: WindowSecurityClass,
        extra_secret_rects: &[egui::Rect],
    ) -> Option<(String, Result<ScreenshotResponse, AgentErrorCode>)> {
        let req = self.pop_pending(viewport_id)?;
        let effective_security = if is_blocked_window_security(current_window_security) {
            current_window_security
        } else {
            req.window_security
        };
        let mut combined_secrets = req.secret_rects;
        combined_secrets.extend_from_slice(extra_secret_rects);
        let result = process_color_image(
            image,
            req.pixels_per_point,
            effective_security,
            &combined_secrets,
            &req.nodes,
            req.annotate,
        );
        Some((req.request_id, result))
    }

    pub fn take_timed_out(&mut self, now: Instant) -> Vec<(String, AgentErrorCode)> {
        let mut expired = Vec::new();
        let timeout = self.timeout;
        self.pending.retain(|_, queue| {
            queue.retain(|req| {
                if now.saturating_duration_since(req.requested_at) >= timeout {
                    expired.push((req.request_id.clone(), AgentErrorCode::Timeout));
                    false
                } else {
                    true
                }
            });
            !queue.is_empty()
        });
        expired
    }

    pub fn cancel_request(&mut self, request_id: &str) -> bool {
        let mut removed = false;
        self.pending.retain(|_, queue| {
            let before = queue.len();
            queue.retain(|req| req.request_id != request_id);
            if queue.len() != before {
                removed = true;
            }
            !queue.is_empty()
        });
        removed
    }

    #[allow(dead_code)]
    pub fn cancel_viewport(&mut self, viewport_id: egui::ViewportId) -> Vec<String> {
        self.pending
            .remove(&viewport_id)
            .map(|queue| queue.into_iter().map(|req| req.request_id).collect())
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn pending_count(&self) -> usize {
        self.pending.values().map(VecDeque::len).sum()
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn pop_pending(&mut self, viewport_id: egui::ViewportId) -> Option<PendingScreenshotRequest> {
        let queue = self.pending.get_mut(&viewport_id)?;
        let req = queue.pop_front();
        if queue.is_empty() {
            self.pending.remove(&viewport_id);
        }
        req
    }
}

pub fn is_blocked_window_security(window_security: WindowSecurityClass) -> bool {
    matches!(
        window_security,
        WindowSecurityClass::SecretVault | WindowSecurityClass::AuthChallenge
    )
}

pub fn max_raw_png_bytes_for_limit(max_encoded_bytes: usize) -> usize {
    let available = max_encoded_bytes.saturating_sub(RESPONSE_JSON_HEADROOM_BYTES);
    (available / 4) * 3
}

pub fn is_som_candidate(node: &UiNode) -> bool {
    if matches!(
        node.security_class,
        UiNodeSecurityClass::MaskedSecret | UiNodeSecurityClass::ForbiddenVault
    ) {
        return false;
    }
    if node.automation_id.is_empty() {
        return false;
    }
    if !rect_is_valid_positive(&node.rect) {
        return false;
    }
    matches!(
        node.role,
        UiRole::Button
            | UiRole::IconButton
            | UiRole::MenuButton
            | UiRole::MenuItem
            | UiRole::Tab
            | UiRole::TabClose
            | UiRole::TabPin
            | UiRole::SplitSector
            | UiRole::Checkbox
            | UiRole::Radio
            | UiRole::ComboBox
            | UiRole::TextInput
            | UiRole::ListItem
            | UiRole::TreeItem
            | UiRole::ServerCard
            | UiRole::Terminal
    )
}

pub fn process_color_image(
    image: &egui::ColorImage,
    pixels_per_point: f32,
    window_security: WindowSecurityClass,
    secret_rects: &[egui::Rect],
    nodes: &[UiNode],
    annotate: bool,
) -> Result<ScreenshotResponse, AgentErrorCode> {
    if is_blocked_window_security(window_security) {
        return Err(AgentErrorCode::SecretWindowBlocked);
    }
    let [img_w, img_h] = image.resolution();
    let width = u32::try_from(img_w).map_err(|_| AgentErrorCode::InvalidRequest)?;
    let height = u32::try_from(img_h).map_err(|_| AgentErrorCode::InvalidRequest)?;
    let expected_pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or(AgentErrorCode::InvalidRequest)?;
    if image.pixels().len() != expected_pixels {
        return Err(AgentErrorCode::InvalidRequest);
    }
    let mut rgba = Vec::with_capacity(
        expected_pixels
            .checked_mul(4)
            .ok_or(AgentErrorCode::InvalidRequest)?,
    );
    for pixel in image.pixels() {
        rgba.extend_from_slice(&pixel.to_array());
    }
    process_screenshot_rgba(
        width,
        height,
        &rgba,
        pixels_per_point,
        window_security,
        secret_rects,
        nodes,
        annotate,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn process_screenshot_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    pixels_per_point: f32,
    window_security: WindowSecurityClass,
    secret_rects: &[egui::Rect],
    nodes: &[UiNode],
    annotate: bool,
) -> Result<ScreenshotResponse, AgentErrorCode> {
    if is_blocked_window_security(window_security) {
        return Err(AgentErrorCode::SecretWindowBlocked);
    }
    if width == 0 || height == 0 || !pixels_per_point.is_finite() || pixels_per_point <= 0.0 {
        return Err(AgentErrorCode::InvalidRequest);
    }
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(AgentErrorCode::InvalidRequest)?;
    if rgba.len() != expected_len {
        return Err(AgentErrorCode::InvalidRequest);
    }

    let mut all_secret_rects: Vec<egui::Rect> = Vec::with_capacity(secret_rects.len());
    for rect in secret_rects {
        if has_nan_coord(*rect) {
            return Err(AgentErrorCode::SecretWindowBlocked);
        }
        if rect.is_positive() {
            all_secret_rects.push(*rect);
        }
    }
    for node in nodes {
        if matches!(
            node.security_class,
            UiNodeSecurityClass::MaskedSecret | UiNodeSecurityClass::ForbiddenVault
        ) || matches!(node.role, UiRole::SecretInput)
        {
            let rect = egui::Rect::from_min_size(
                egui::pos2(node.rect.x, node.rect.y),
                egui::vec2(node.rect.width, node.rect.height),
            );
            if has_nan_coord(rect) {
                return Err(AgentErrorCode::SecretWindowBlocked);
            }
            if rect.is_positive() && !all_secret_rects.contains(&rect) {
                all_secret_rects.push(rect);
            }
        }
    }

    let mut buffer = rgba.to_vec();
    let redacted_secret_rects = redact_rects_in_rgba(
        &mut buffer,
        width,
        height,
        pixels_per_point,
        &all_secret_rects,
    );

    let markers = if annotate {
        let drawn = draw_som_overlays(&mut buffer, width, height, pixels_per_point, nodes);
        let _ = redact_rects_in_rgba(
            &mut buffer,
            width,
            height,
            pixels_per_point,
            &all_secret_rects,
        );
        drawn
    } else {
        Vec::new()
    };

    let max_png_bytes = max_raw_png_bytes_for_limit(MAX_AGENT_BIN_RESP_BYTES);
    let (out_width, out_height, png_bytes) =
        encode_png_with_limit(width, height, &buffer, max_png_bytes)?;
    let png_base64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    if png_base64.len() > MAX_AGENT_BIN_RESP_BYTES {
        return Err(AgentErrorCode::Internal);
    }

    Ok(ScreenshotResponse {
        width: out_width,
        height: out_height,
        mime: SCREENSHOT_MIME_PNG.to_owned(),
        png_base64,
        redacted_secret_rects,
        markers,
    })
}

pub fn encode_png_with_limit(
    width: u32,
    height: u32,
    rgba: &[u8],
    max_png_bytes: usize,
) -> Result<(u32, u32, Vec<u8>), AgentErrorCode> {
    if width == 0 || height == 0 || max_png_bytes == 0 {
        return Err(AgentErrorCode::InvalidRequest);
    }
    let png = encode_rgba_png(width, height, rgba)?;
    if png.len() <= max_png_bytes {
        return Ok((width, height, png));
    }

    let mut current = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or(AgentErrorCode::InvalidRequest)?;
    loop {
        let cur_w = current.width();
        let cur_h = current.height();
        if cur_w <= MIN_DOWNSCALE_SIDE && cur_h <= MIN_DOWNSCALE_SIDE {
            return Err(AgentErrorCode::Internal);
        }
        let next_w = ((u64::from(cur_w) * DOWNSCALE_NUM) / DOWNSCALE_DEN)
            .max(1)
            .min(u64::from(cur_w)) as u32;
        let next_h = ((u64::from(cur_h) * DOWNSCALE_NUM) / DOWNSCALE_DEN)
            .max(1)
            .min(u64::from(cur_h)) as u32;
        let target_w = if next_w == cur_w && cur_w > 1 {
            cur_w - 1
        } else {
            next_w
        };
        let target_h = if next_h == cur_h && cur_h > 1 {
            cur_h - 1
        } else {
            next_h
        };
        current = image::imageops::resize(
            &current,
            target_w,
            target_h,
            image::imageops::FilterType::Triangle,
        );
        let candidate = encode_rgba_png(current.width(), current.height(), current.as_raw())?;
        if candidate.len() <= max_png_bytes {
            return Ok((current.width(), current.height(), candidate));
        }
    }
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, AgentErrorCode> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|_| AgentErrorCode::Internal)?;
    Ok(out)
}

fn has_nan_coord(rect: egui::Rect) -> bool {
    rect.min.x.is_nan() || rect.min.y.is_nan() || rect.max.x.is_nan() || rect.max.y.is_nan()
}

fn rect_is_valid_positive(rect: &UiRect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width > 0.0
        && rect.height > 0.0
}

fn clamp_logical_rect_to_pixels(
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
    pixels_per_point: f32,
    img_width: u32,
    img_height: u32,
) -> Option<(u32, u32, u32, u32)> {
    let max_w = img_width as f32;
    let max_h = img_height as f32;
    let px0 = (min_x * pixels_per_point).floor().clamp(0.0, max_w) as u32;
    let py0 = (min_y * pixels_per_point).floor().clamp(0.0, max_h) as u32;
    let px1 = (max_x * pixels_per_point).ceil().clamp(0.0, max_w) as u32;
    let py1 = (max_y * pixels_per_point).ceil().clamp(0.0, max_h) as u32;
    if px1 <= px0 || py1 <= py0 {
        return None;
    }
    Some((px0, py0, px1, py1))
}

fn redact_rects_in_rgba(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    pixels_per_point: f32,
    secret_rects: &[egui::Rect],
) -> usize {
    let mut painted = 0usize;
    for rect in secret_rects {
        if let Some((x0, y0, x1, y1)) = clamp_logical_rect_to_pixels(
            rect.min.x,
            rect.min.y,
            rect.max.x,
            rect.max.y,
            pixels_per_point,
            width,
            height,
        ) {
            fill_rect(rgba, width, height, x0, y0, x1, y1, REDACTION_COLOR_RGBA);
            painted += 1;
        }
    }
    painted
}

fn draw_som_overlays(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    pixels_per_point: f32,
    nodes: &[UiNode],
) -> Vec<SomMarker> {
    let stroke = if pixels_per_point >= 1.5 { 2 } else { 1 };
    let mut markers = Vec::new();
    let mut next_mark = 1u32;

    for node in nodes {
        if markers.len() >= MAX_SOM_MARKERS {
            break;
        }
        if !is_som_candidate(node) {
            continue;
        }
        let Some((x0, y0, x1, y1)) = clamp_logical_rect_to_pixels(
            node.rect.x,
            node.rect.y,
            node.rect.x + node.rect.width,
            node.rect.y + node.rect.height,
            pixels_per_point,
            width,
            height,
        ) else {
            continue;
        };

        draw_rect_outline(rgba, width, height, x0, y0, x1, y1, stroke, SOM_BOX_COLOR_RGBA);
        draw_badge(rgba, width, height, x0, y0, next_mark);
        markers.push(SomMarker {
            mark: next_mark,
            automation_id: node.automation_id.clone(),
            role: node.role,
            label: node.label.clone(),
            rect: node.rect.clone(),
            enabled: node.enabled,
        });
        next_mark += 1;
    }

    markers
}

fn glyph_for_byte(b: u8) -> Option<[u8; 7]> {
    match b {
        b'0' => Some(GLYPH_0),
        b'1' => Some(GLYPH_1),
        b'2' => Some(GLYPH_2),
        b'3' => Some(GLYPH_3),
        b'4' => Some(GLYPH_4),
        b'5' => Some(GLYPH_5),
        b'6' => Some(GLYPH_6),
        b'7' => Some(GLYPH_7),
        b'8' => Some(GLYPH_8),
        b'9' => Some(GLYPH_9),
        b'[' => Some(GLYPH_LBRACKET),
        b']' => Some(GLYPH_RBRACKET),
        _ => None,
    }
}

fn draw_badge(rgba: &mut [u8], width: u32, height: u32, anchor_x: u32, anchor_y: u32, mark: u32) {
    let text = format!("[{mark}]");
    let bytes = text.as_bytes();
    let glyph_w = 5u32;
    let glyph_h = 7u32;
    let glyph_gap = 1u32;
    let pad_x = 2u32;
    let pad_y = 2u32;

    let text_w = (bytes.len() as u32)
        .saturating_mul(glyph_w)
        .saturating_add(bytes.len().saturating_sub(1) as u32 * glyph_gap);
    let badge_w = text_w.saturating_add(pad_x * 2);
    let badge_h = glyph_h.saturating_add(pad_y * 2);

    let bx0 = anchor_x.min(width.saturating_sub(badge_w));
    let by0 = anchor_y.min(height.saturating_sub(badge_h));
    let bx1 = bx0.saturating_add(badge_w).min(width);
    let by1 = by0.saturating_add(badge_h).min(height);

    fill_rect(rgba, width, height, bx0, by0, bx1, by1, SOM_BADGE_BG_RGBA);
    draw_rect_outline(rgba, width, height, bx0, by0, bx1, by1, 1, SOM_BADGE_BORDER_RGBA);

    let mut cursor_x = bx0.saturating_add(pad_x);
    let origin_y = by0.saturating_add(pad_y);
    for &b in bytes {
        if let Some(glyph) = glyph_for_byte(b) {
            for (row_idx, row_bits) in glyph.iter().enumerate() {
                for col_idx in 0..5u32 {
                    if (row_bits & (1u8 << (4 - col_idx))) != 0 {
                        put_pixel(
                            rgba,
                            width,
                            height,
                            cursor_x.saturating_add(col_idx),
                            origin_y.saturating_add(row_idx as u32),
                            SOM_BADGE_FG_RGBA,
                        );
                    }
                }
            }
        }
        cursor_x = cursor_x.saturating_add(glyph_w + glyph_gap);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rect(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    color: [u8; 4],
) {
    let clamped_x0 = x0.min(width);
    let clamped_y0 = y0.min(height);
    let clamped_x1 = x1.min(width);
    let clamped_y1 = y1.min(height);
    for y in clamped_y0..clamped_y1 {
        let row_start = (y as usize) * (width as usize) * 4;
        for x in clamped_x0..clamped_x1 {
            let idx = row_start + (x as usize) * 4;
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rect_outline(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    thickness: u32,
    color: [u8; 4],
) {
    if x1 <= x0 || y1 <= y0 || thickness == 0 {
        return;
    }
    let t = thickness.min(x1 - x0).min(y1 - y0);
    fill_rect(rgba, width, height, x0, y0, x1, y0 + t, color);
    fill_rect(rgba, width, height, x0, y1 - t, x1, y1, color);
    fill_rect(rgba, width, height, x0, y0, x0 + t, y1, color);
    fill_rect(rgba, width, height, x1 - t, y0, x1, y1, color);
}

fn put_pixel(rgba: &mut [u8], width: u32, height: u32, x: u32, y: u32, color: [u8; 4]) {
    if x >= width || y >= height {
        return;
    }
    let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
    rgba[idx..idx + 4].copy_from_slice(&color);
}

#[derive(Clone, Debug)]
pub struct IdleDetector {
    settle_frames: u32,
    last_signature: Option<u64>,
    stable_frames: u32,
    frames_observed: u32,
    pending_async_work: bool,
    agent_session_active: bool,
    saved_reduced_motion: Option<bool>,
    wait_started_at: Option<Instant>,
    wait_timeout: Duration,
}

impl Default for IdleDetector {
    fn default() -> Self {
        Self::new(DEFAULT_WAIT_IDLE_SETTLE_FRAMES)
    }
}

impl IdleDetector {
    pub fn new(settle_frames: u32) -> Self {
        Self {
            settle_frames: settle_frames.max(1),
            last_signature: None,
            stable_frames: 0,
            frames_observed: 0,
            pending_async_work: false,
            agent_session_active: false,
            saved_reduced_motion: None,
            wait_started_at: None,
            wait_timeout: Duration::from_millis(DEFAULT_MAX_WAIT_IDLE_MS),
        }
    }

    pub fn begin_agent_session(&mut self, current_reduced_motion: bool) -> bool {
        if !self.agent_session_active {
            self.saved_reduced_motion = Some(current_reduced_motion);
            self.agent_session_active = true;
        }
        true
    }

    pub fn end_agent_session(&mut self) -> Option<bool> {
        if !self.agent_session_active {
            return None;
        }
        self.agent_session_active = false;
        self.saved_reduced_motion.take()
    }

    #[allow(dead_code)]
    pub fn is_agent_session_active(&self) -> bool {
        self.agent_session_active
    }

    #[allow(dead_code)]
    pub fn effective_reduced_motion(&self, user_reduced_motion: bool) -> bool {
        if self.agent_session_active {
            true
        } else {
            user_reduced_motion
        }
    }

    #[allow(dead_code)]
    pub fn set_pending_async_work(&mut self, pending: bool) {
        self.pending_async_work = pending;
        if pending {
            self.stable_frames = 0;
        }
    }

    #[allow(dead_code)]
    pub fn has_pending_async_work(&self) -> bool {
        self.pending_async_work
    }

    pub fn record_frame(&mut self, signature: u64, pending_async_work: bool) {
        self.frames_observed = self.frames_observed.saturating_add(1);
        self.pending_async_work = pending_async_work;
        if pending_async_work {
            self.stable_frames = 0;
            self.last_signature = Some(signature);
            return;
        }
        if self.last_signature == Some(signature) {
            self.stable_frames = self.stable_frames.saturating_add(1);
        } else {
            self.last_signature = Some(signature);
            self.stable_frames = 1;
        }
    }

    pub fn is_idle(&self) -> bool {
        !self.pending_async_work && self.stable_frames >= self.settle_frames
    }

    pub fn begin_wait(&mut self, timeout_ms: u64) {
        self.begin_wait_at(timeout_ms, Instant::now());
    }

    pub fn begin_wait_at(&mut self, timeout_ms: u64, now: Instant) {
        self.frames_observed = 0;
        self.stable_frames = 0;
        self.wait_started_at = Some(now);
        self.wait_timeout = Duration::from_millis(timeout_ms.min(DEFAULT_MAX_WAIT_IDLE_MS));
    }

    pub fn poll_wait(&mut self) -> Option<WaitIdleResult> {
        self.poll_wait_at(Instant::now())
    }

    pub fn poll_wait_at(&mut self, now: Instant) -> Option<WaitIdleResult> {
        let started_at = self.wait_started_at?;
        let elapsed_ms = now
            .saturating_duration_since(started_at)
            .as_millis()
            .min(u128::from(u64::MAX)) as u64;
        if self.is_idle() {
            self.wait_started_at = None;
            return Some(WaitIdleResult {
                settled: true,
                frames_observed: self.frames_observed,
                elapsed_ms,
            });
        }
        if now.saturating_duration_since(started_at) >= self.wait_timeout {
            self.wait_started_at = None;
            return Some(WaitIdleResult {
                settled: false,
                frames_observed: self.frames_observed,
                elapsed_ms,
            });
        }
        None
    }

    pub fn wait_idle(&self, timeout_ms: u64) -> WaitIdleResult {
        self.wait_idle_at(timeout_ms, Instant::now())
    }

    pub fn wait_idle_at(&self, timeout_ms: u64, now: Instant) -> WaitIdleResult {
        let clamped = Duration::from_millis(timeout_ms.min(DEFAULT_MAX_WAIT_IDLE_MS));
        let elapsed = self
            .wait_started_at
            .map(|start| now.saturating_duration_since(start))
            .unwrap_or_default();
        let elapsed_ms = elapsed.as_millis().min(u128::from(u64::MAX)) as u64;
        let settled = self.is_idle() && elapsed <= clamped;
        WaitIdleResult {
            settled,
            frames_observed: self.frames_observed,
            elapsed_ms,
        }
    }

    pub fn compute_layout_signature(screen_rect: egui::Rect, nodes: &[UiNode]) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        fnv_write_u32(&mut hash, screen_rect.min.x.to_bits());
        fnv_write_u32(&mut hash, screen_rect.min.y.to_bits());
        fnv_write_u32(&mut hash, screen_rect.max.x.to_bits());
        fnv_write_u32(&mut hash, screen_rect.max.y.to_bits());
        fnv_write_u64(&mut hash, nodes.len() as u64);
        for node in nodes {
            fnv_write_bytes(&mut hash, node.automation_id.as_bytes());
            fnv_write_bytes(&mut hash, node.viewport_key.as_bytes());
            fnv_write_bytes(&mut hash, node.label.as_bytes());
            fnv_write_u8(&mut hash, node.enabled as u8);
            fnv_write_u8(&mut hash, node.selected as u8);
            fnv_write_u8(&mut hash, node.focused as u8);
            fnv_write_u32(&mut hash, node.rect.x.to_bits());
            fnv_write_u32(&mut hash, node.rect.y.to_bits());
            fnv_write_u32(&mut hash, node.rect.width.to_bits());
            fnv_write_u32(&mut hash, node.rect.height.to_bits());
        }
        hash
    }
}

fn fnv_write_u8(hash: &mut u64, byte: u8) {
    *hash ^= u64::from(byte);
    *hash = hash.wrapping_mul(0x100000001b3);
}

fn fnv_write_u32(hash: &mut u64, value: u32) {
    fnv_write_bytes(hash, &value.to_le_bytes());
}

fn fnv_write_u64(hash: &mut u64, value: u64) {
    fnv_write_bytes(hash, &value.to_le_bytes());
}

fn fnv_write_bytes(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        fnv_write_u8(hash, b);
    }
    fnv_write_u8(hash, 0xff);
}


