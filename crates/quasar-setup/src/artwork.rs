use std::f32::consts::TAU;

/// Matches `matrix_servers.rs` default tilt angle for the quasar.
const QUASAR_ANGLE: f32 = -0.28_f32;
const QUASAR_SCALE: f32 = 1.45_f32;

/// Compact 5x7 bitmap glyphs for the Matrix digital rain layer.
/// Each byte stores the 5 pixel bits in positions 4..=0 (MSB is left column).
const GLYPHS: [[u8; 7]; 32] = [
    // 0-9
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E], // 0
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E], // 1
    [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F], // 2
    [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E], // 3
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02], // 4
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E], // 5
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E], // 6
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // 7
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E], // 8
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C], // 9
    // A-F
    [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // A
    [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E], // B
    [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E], // C
    [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C], // D
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F], // E
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10], // F
    // Terminal / Matrix symbols
    [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00], // :
    [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x08], // ;
    [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02], // <
    [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08], // >
    [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00], // =
    [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00], // +
    [0x00, 0x15, 0x0E, 0x1F, 0x0E, 0x15, 0x00], // *
    [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10], // /
    [0x10, 0x10, 0x08, 0x04, 0x02, 0x01, 0x01], // \
    [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E], // [
    [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E], // ]
    [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A], // #
    [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04], // $
    [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D], // Q
    [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11], // X
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F], // Z
];

/// 5x7 bitmap glyphs matching `SYMBOLS` in `src/globe.rs`:
/// '0', '1', '+', '×', '◇', '△', ':', '∷', 'ア', 'イ', 'キ', 'シ', 'ナ'
const QUASAR_GLYPHS: [[u8; 7]; 13] = [
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E], // 0
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E], // 1
    [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00], // +
    [0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x00], // ×
    [0x04, 0x0A, 0x11, 0x11, 0x0A, 0x04, 0x00], // ◇
    [0x04, 0x04, 0x0A, 0x0A, 0x11, 0x1F, 0x00], // △
    [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00], // :
    [0x00, 0x0A, 0x00, 0x00, 0x00, 0x0A, 0x00], // ∷
    [0x1F, 0x01, 0x02, 0x04, 0x04, 0x08, 0x10], // ア
    [0x02, 0x04, 0x0C, 0x14, 0x04, 0x04, 0x04], // イ
    [0x04, 0x1F, 0x04, 0x1F, 0x04, 0x02, 0x02], // キ
    [0x18, 0x04, 0x18, 0x02, 0x04, 0x08, 0x10], // シ
    [0x04, 0x1F, 0x04, 0x04, 0x04, 0x08, 0x10], // ナ
];

#[inline]
fn scene_random(index: usize) -> f32 {
    let x = (index as f64 * 127.1 + 311.7).sin() * 43758.5453;
    ((x - x.floor()) as f32).min(1.0 - f32::EPSILON)
}

#[inline]
fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

#[inline]
fn to_u8_weight(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[inline]
fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[derive(Clone, Copy)]
struct QuasarParticle {
    glyph_idx: usize,
    glyph_scale: usize,
    phase: f32,
    radius: f32,
    lateral: f32,
    speed: f32,
    color: [u8; 3],
    brightness: f32,
}

impl QuasarParticle {
    fn disk(i: usize, ui_scale: f32) -> Self {
        let radius = 0.1 + 0.9 * scene_random(i + 12);
        let glyph_idx =
            (scene_random(i + 681) * QUASAR_GLYPHS.len() as f32) as usize % QUASAR_GLYPHS.len();
        let font_size = 4.0 + (7.0 * scene_random(i + 22).powf(1.7)).round();
        Self {
            glyph_idx,
            glyph_scale: if font_size * ui_scale >= 8.5 { 2 } else { 1 },
            phase: scene_random(i + 873) * TAU,
            radius,
            lateral: (scene_random(i + 425) - 0.5) * 13.0 * ui_scale,
            speed: 0.45 + (1.0 - radius) * 1.8,
            color: if i % 8 == 0 {
                [255, 214, 148]
            } else {
                [255, 111, 45]
            },
            brightness: (0.18 + scene_random(i + 63) * 0.64) * (1.0 - 0.56 * radius),
        }
    }

    fn jet(i: usize, ui_scale: f32) -> Self {
        let glyph_idx =
            (scene_random(i + 914) * QUASAR_GLYPHS.len() as f32) as usize % QUASAR_GLYPHS.len();
        Self {
            glyph_idx,
            glyph_scale: if ui_scale >= 1.25 && i % 4 == 0 {
                2
            } else {
                1
            },
            phase: scene_random(i + 334),
            radius: if i % 2 == 0 { -1.28 } else { 1.28 },
            lateral: scene_random(i + 48) - 0.5,
            speed: 0.21 + scene_random(i + 13) * 0.16,
            color: if i % 5 == 0 {
                [255, 224, 169]
            } else {
                [255, 156, 78]
            },
            brightness: 0.72 + scene_random(i + 77) * 0.23,
        }
    }

    #[inline]
    fn orbit(&self, time: f32, disk_radius: f32) -> (f32, f32) {
        let (sin, cos) = (self.phase + time * self.speed).sin_cos();
        let r = self.radius * disk_radius;
        (cos * r, sin * r * 0.28 + self.lateral)
    }

    #[inline]
    fn stream(&self, time: f32, disk_radius: f32, ui_scale: f32) -> (f32, f32, f32) {
        let distance = (self.phase + time * self.speed).fract();
        (
            self.lateral * (2.0 + 18.0 * distance) * ui_scale,
            distance * disk_radius * self.radius,
            self.brightness * (1.0 - distance),
        )
    }
}

#[derive(Clone, Copy)]
struct MatrixStream {
    col_x: i32,
    speed: f32,
    phase: f32,
    tail_len: f32,
    intensity: f32,
    seed: u32,
    foreground: bool,
}

/// Stateful, zero-per-frame-allocation animator combining the main app's
/// orange-gold glyph quasar (`src/globe.rs`) with emerald Matrix digital rain.
pub struct HeroAnimator {
    width: usize,
    height: usize,
    ui_scale: f32,
    disk_radius: f32,
    backdrop: Vec<u8>,
    core_add: Vec<[u8; 3]>,
    rain_mask: Vec<u8>,
    pixels: Vec<u8>,
    disk_particles: Vec<QuasarParticle>,
    jet_particles: Vec<QuasarParticle>,
    streams: Vec<MatrixStream>,
    cell_h: usize,
    glyph_scale: usize,
}

impl HeroAnimator {
    pub fn new(width: usize, height: usize) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let fw = w as f32;
        let fh = h as f32;

        let cx = fw * 0.50;
        let cy = fh * 0.44;
        let unit = fw.min(fh);
        let ui_scale = (unit / 180.0).clamp(0.75, 1.75);
        let disk_radius = (unit * 0.34).min(175.0);

        let grid_step = (36.0 * ui_scale).round().max(18.0) as usize;
        let atmo_radius = (unit * 0.66).max(1.0);
        let glow_radius = (disk_radius * QUASAR_SCALE).max(1.0);
        let core_radius = (23.0 * QUASAR_SCALE * ui_scale).max(16.0);

        let mut backdrop = vec![0u8; w * h * 4];
        let mut core_add = Vec::with_capacity(w * h);
        let mut rain_mask = Vec::with_capacity(w * h);

        let c_outside = [7.0_f32, 16.0, 12.0];
        let c_mid = [20.0_f32, 32.0, 24.0];
        let c_inner = [64.0_f32, 32.0, 25.0];
        let (sin_inv, cos_inv) = (-QUASAR_ANGLE).sin_cos();
        let jet_axis_len = (disk_radius * QUASAR_SCALE * 1.18).max(1.0);

        for y in 0..h {
            let fy = y as f32 + 0.5;
            let v = fy / fh;

            // Attenuate Matrix rain softly behind top wordmark and bottom pill/footer.
            let top_fade = ((v - 0.03) / 0.14).clamp(0.18, 1.0);
            let bot_fade = ((0.96 - v) / 0.17).clamp(0.18, 1.0);
            let edge_mask = top_fade.min(bot_fade);

            for x in 0..w {
                let fx = x as f32 + 0.5;
                let dx = fx - cx;
                let dy = fy - cy;
                let dist = (dx * dx + dy * dy).sqrt();

                // 1. Atmosphere radial gradient from `globe::paint_atmosphere`.
                let t_atmo = (dist / atmo_radius).clamp(0.0, 1.0);
                let mut rgb = if t_atmo < 0.36 {
                    lerp_rgb(c_inner, c_mid, t_atmo / 0.36)
                } else {
                    lerp_rgb(c_mid, c_outside, (t_atmo - 0.36) / 0.64)
                };

                // 2. Subtle green grid matching `globe::paint_atmosphere`.
                if x % grid_step == 0 || y % grid_step == 0 {
                    let a = 18.0 / 255.0;
                    rgb[0] = rgb[0] * (1.0 - a) + 131.0 * a;
                    rgb[1] = rgb[1] * (1.0 - a) + 215.0 * a;
                    rgb[2] = rgb[2] * (1.0 - a) + 151.0 * a;
                }

                // 3. Quasar background glow matching `globe::paint_quasar(..., glow = true)`.
                let t_glow = (dist / glow_radius).clamp(0.0, 1.0);
                let (gr, gg, gb, ga) = if t_glow < 0.18 {
                    let f = t_glow / 0.18;
                    let c = lerp_rgb([255.0, 216.0, 164.0], [255.0, 118.0, 59.0], f);
                    let a = (197.0 + (96.0 - 197.0) * f) / 255.0;
                    (c[0], c[1], c[2], a)
                } else {
                    let f = (t_glow - 0.18) / 0.82;
                    let a = (96.0 / 255.0) * (1.0 - f);
                    (255.0, 118.0, 59.0, a)
                };
                if ga > 0.0 {
                    rgb[0] = rgb[0] * (1.0 - ga) + gr * ga;
                    rgb[1] = rgb[1] * (1.0 - ga) + gg * ga;
                    rgb[2] = rgb[2] * (1.0 - ga) + gb * ga;
                }

                let b_idx = (y * w + x) * 4;
                backdrop[b_idx] = rgb[2].clamp(0.0, 255.0) as u8;
                backdrop[b_idx + 1] = rgb[1].clamp(0.0, 255.0) as u8;
                backdrop[b_idx + 2] = rgb[0].clamp(0.0, 255.0) as u8;
                backdrop[b_idx + 3] = 255;

                // 4. Blazing additive core matching `globe::paint_quasar` final radial gradient.
                let t_core = (dist / core_radius).clamp(0.0, 1.0);
                let mut core_rgb = if t_core < 0.23 {
                    lerp_rgb([255.0, 255.0, 255.0], [255.0, 224.0, 169.0], t_core / 0.23)
                } else if t_core < 0.53 {
                    let f = (t_core - 0.23) / 0.30;
                    lerp_rgb(
                        [255.0, 224.0, 169.0],
                        [255.0 * 0.6, 119.0 * 0.6, 43.0 * 0.6],
                        f,
                    )
                } else {
                    let f = (t_core - 0.53) / 0.47;
                    lerp_rgb([255.0 * 0.6, 119.0 * 0.6, 43.0 * 0.6], [0.0, 0.0, 0.0], f)
                };

                // Continuous fiery-amber additive polar jet beams (outer cone + inner filament).
                let lx = dx * cos_inv - dy * sin_inv;
                let ly = dx * sin_inv + dy * cos_inv;
                let jet_len = ly.abs() / jet_axis_len;
                let outer_perp = lx.abs() / (unit * 0.026 + ly.abs() * 0.115).max(1.0);
                let inner_perp = lx.abs() / (unit * 0.011 + ly.abs() * 0.045).max(1.0);
                let outer_beam =
                    (-outer_perp * outer_perp * 2.0).exp() * (-jet_len * jet_len * 1.25).exp();
                let inner_beam =
                    (-inner_perp * inner_perp * 2.4).exp() * (-jet_len * jet_len * 1.65).exp();
                core_rgb[0] += outer_beam * (255.0 * 0.36) + inner_beam * (255.0 * 0.42);
                core_rgb[1] += outer_beam * (136.0 * 0.36) + inner_beam * (220.0 * 0.42);
                core_rgb[2] += outer_beam * (52.0 * 0.36) + inner_beam * (160.0 * 0.42);

                core_add.push([
                    core_rgb[0].clamp(0.0, 255.0) as u8,
                    core_rgb[1].clamp(0.0, 255.0) as u8,
                    core_rgb[2].clamp(0.0, 255.0) as u8,
                ]);

                // Attenuate Matrix rain near the center quasar glow so orange-gold reads crisply.
                let core_clear = ((dist / (unit * 0.28).max(1.0)) - 0.35).clamp(0.18, 1.0);
                rain_mask.push(to_u8_weight(edge_mask * core_clear));
            }
        }

        let disk_particles: Vec<QuasarParticle> = (0..420)
            .map(|i| QuasarParticle::disk(i, ui_scale))
            .collect();
        let jet_particles: Vec<QuasarParticle> =
            (0..320).map(|i| QuasarParticle::jet(i, ui_scale)).collect();

        // DPI-scaled Matrix rain columns (2 depth layers per column).
        let glyph_scale = if ui_scale >= 1.35 { 2 } else { 1 };
        let cell_w = 5 * glyph_scale + 4 * glyph_scale;
        let cell_h = 7 * glyph_scale + 3 * glyph_scale;
        let num_cols = (w / cell_w.max(1)).max(1);
        let mut streams = Vec::with_capacity(num_cols * 2);

        for c in 0..num_cols {
            let col_x = (c * cell_w + (w.saturating_sub(num_cols * cell_w)) / 2) as i32;
            for layer in 0..2u32 {
                let id = (c as u32) * 2 + layer;
                let h1 = hash_u32(id.wrapping_mul(0x27D4_EB2D) ^ 0x1656_67B1);
                let h2 = hash_u32(h1.wrapping_add(0x9E37_79B9));
                let fg = layer == 1;
                let speed = if fg {
                    52.0 + ((h1 & 0xFF) as f32 / 255.0) * 48.0
                } else {
                    24.0 + ((h1 & 0xFF) as f32 / 255.0) * 24.0
                } * ui_scale;
                let tail_len = if fg {
                    7.0 + (((h1 >> 8) & 0xFF) as f32 / 255.0) * 9.0
                } else {
                    5.0 + (((h1 >> 8) & 0xFF) as f32 / 255.0) * 6.0
                };
                let span = fh + tail_len * cell_h as f32 + (cell_h * 4) as f32;
                let phase = (((h2 & 0xFFFF) as f32) / 65535.0) * span;
                let intensity = if fg {
                    0.50 + (((h2 >> 16) & 0xFF) as f32 / 255.0) * 0.24
                } else {
                    0.18 + (((h2 >> 16) & 0xFF) as f32 / 255.0) * 0.12
                };
                streams.push(MatrixStream {
                    col_x,
                    speed,
                    phase,
                    tail_len,
                    intensity,
                    seed: h1 ^ h2.rotate_left(7),
                    foreground: fg,
                });
            }
        }

        let mut anim = Self {
            width: w,
            height: h,
            ui_scale,
            disk_radius,
            backdrop,
            core_add,
            rain_mask,
            pixels: vec![255u8; w * h * 4],
            disk_particles,
            jet_particles,
            streams,
            cell_h,
            glyph_scale,
        };
        anim.render_frame(0.0, 1.0);
        anim
    }

    #[allow(dead_code)]
    pub fn width(&self) -> usize {
        self.width
    }

    #[allow(dead_code)]
    pub fn height(&self) -> usize {
        self.height
    }

    #[allow(dead_code)]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Renders a single frame into the internal BGRA buffer with zero heap allocations.
    pub fn render_frame(&mut self, time_secs: f32, boost: f32) -> &[u8] {
        let w = self.width;
        let h = self.height;
        let t = time_secs.max(0.0);
        let energy = boost.clamp(0.5, 1.6);

        // 1. Copy precomputed atmosphere + grid + background quasar glow.
        self.pixels.copy_from_slice(&self.backdrop);

        // 2. Render emerald Matrix digital rain behind the quasar particles & core.
        let fh = h as f32;
        let ch = self.cell_h as f32;
        let gs = self.glyph_scale;
        let mut_step = (t * 6.0) as u32;

        for stream in &self.streams {
            let span = fh + stream.tail_len * ch + ch * 4.0;
            let head_y = (stream.phase + t * stream.speed) % span - ch * 2.0;
            let max_steps = stream.tail_len.ceil() as i32;

            for step in 0..=max_steps {
                let gy_f = head_y - (step as f32) * ch;
                let gy = gy_f.floor() as i32;
                if gy + (7 * gs) as i32 <= 0 || gy >= h as i32 {
                    continue;
                }

                let row_slot = ((gy_f + stream.phase).div_euclid(ch)) as u32;
                let glyph_idx = (hash_u32(
                    stream
                        .seed
                        .wrapping_add(row_slot.wrapping_mul(0x45D9_F3B1))
                        .wrapping_add(if step == 0 {
                            mut_step
                        } else {
                            (mut_step / 3).wrapping_add(row_slot & 3)
                        }),
                ) & 31) as usize;

                let is_head = step == 0;
                let tail_fade = if is_head {
                    1.0
                } else {
                    (1.0 - (step as f32) / stream.tail_len).max(0.0).powf(1.55)
                };
                if tail_fade < 0.03 {
                    continue;
                }

                let alpha_base = tail_fade * stream.intensity * energy;
                let (cr, cg, cb) = if is_head && stream.foreground {
                    (195.0 * alpha_base, 255.0 * alpha_base, 215.0 * alpha_base)
                } else if is_head {
                    (115.0 * alpha_base, 232.0 * alpha_base, 152.0 * alpha_base)
                } else {
                    (28.0 * alpha_base, 196.0 * alpha_base, 86.0 * alpha_base)
                };

                let bitmap = &GLYPHS[glyph_idx];
                for (row_idx, &bits) in bitmap.iter().enumerate() {
                    if bits == 0 {
                        continue;
                    }
                    for col_idx in 0..5usize {
                        if (bits & (1 << (4 - col_idx))) == 0 {
                            continue;
                        }
                        let base_x = stream.col_x + (col_idx * gs) as i32;
                        let base_y = gy + (row_idx * gs) as i32;
                        for dy in 0..gs as i32 {
                            let py = base_y + dy;
                            if py < 0 || py >= h as i32 {
                                continue;
                            }
                            for dx in 0..gs as i32 {
                                let px = base_x + dx;
                                if px < 0 || px >= w as i32 {
                                    continue;
                                }
                                let p_idx = py as usize * w + px as usize;
                                let mask = self.rain_mask[p_idx] as f32 / 255.0;
                                let b_idx = p_idx * 4;
                                self.pixels[b_idx] = (self.pixels[b_idx] as f32 + cb * mask)
                                    .min(255.0)
                                    as u8;
                                self.pixels[b_idx + 1] = (self.pixels[b_idx + 1] as f32
                                    + cg * mask)
                                    .min(255.0)
                                    as u8;
                                self.pixels[b_idx + 2] = (self.pixels[b_idx + 2] as f32
                                    + cr * mask)
                                    .min(255.0)
                                    as u8;
                            }
                        }
                    }
                }
            }
        }

        // 3. Render `globe.rs` orange-gold orbiting disk & polar jet glyph particles.
        let cx = w as f32 * 0.50;
        let cy = h as f32 * 0.44;
        let (sin_a, cos_a) = QUASAR_ANGLE.sin_cos();

        for p in &self.disk_particles {
            let (ox, oy) = p.orbit(t, self.disk_radius);
            let rx = ox * cos_a - oy * sin_a;
            let ry = ox * sin_a + oy * cos_a;
            let sx = cx + rx * QUASAR_SCALE;
            let sy = cy + ry * QUASAR_SCALE;
            Self::splat_quasar_glyph(
                &mut self.pixels,
                w,
                h,
                sx,
                sy,
                p.glyph_idx,
                p.glyph_scale,
                p.color,
                p.brightness * energy,
            );
        }

        for p in &self.jet_particles {
            let (ox, oy, fade) = p.stream(t, self.disk_radius, self.ui_scale);
            let rx = ox * cos_a - oy * sin_a;
            let ry = ox * sin_a + oy * cos_a;
            let sx = cx + rx * QUASAR_SCALE;
            let sy = cy + ry * QUASAR_SCALE;
            Self::splat_quasar_glyph(
                &mut self.pixels,
                w,
                h,
                sx,
                sy,
                p.glyph_idx,
                p.glyph_scale,
                p.color,
                fade * energy,
            );
        }

        // 4. Additive blazing white-gold core on top of particles (matches `globe.rs`).
        let core_pulse = (0.96 + 0.06 * (t * 2.4).sin()) * energy;
        for (i, &[cr, cg, cb]) in self.core_add.iter().enumerate() {
            if cr == 0 && cg == 0 && cb == 0 {
                continue;
            }
            let b_idx = i * 4;
            let r_add = (cr as f32 * core_pulse) as u8;
            let g_add = (cg as f32 * core_pulse) as u8;
            let b_add = (cb as f32 * core_pulse) as u8;
            self.pixels[b_idx] = self.pixels[b_idx].saturating_add(b_add);
            self.pixels[b_idx + 1] = self.pixels[b_idx + 1].saturating_add(g_add);
            self.pixels[b_idx + 2] = self.pixels[b_idx + 2].saturating_add(r_add);
        }

        &self.pixels
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn splat_quasar_glyph(
        buf: &mut [u8],
        w: usize,
        h: usize,
        cx: f32,
        cy: f32,
        glyph_idx: usize,
        scale: usize,
        color: [u8; 3],
        brightness: f32,
    ) {
        let b = brightness.clamp(0.0, 1.0);
        if b < 0.02 {
            return;
        }
        let ar = (f32::from(color[0]) * b).min(255.0) as u8;
        let ag = (f32::from(color[1]) * b).min(255.0) as u8;
        let ab = (f32::from(color[2]) * b).min(255.0) as u8;

        let half_w = (5 * scale) as f32 * 0.5;
        let half_h = (7 * scale) as f32 * 0.5;
        let ox = (cx - half_w).round() as i32;
        let oy = (cy - half_h).round() as i32;

        let bitmap = &QUASAR_GLYPHS[glyph_idx];
        for (row_idx, &bits) in bitmap.iter().enumerate() {
            if bits == 0 {
                continue;
            }
            for col_idx in 0..5usize {
                if (bits & (1 << (4 - col_idx))) == 0 {
                    continue;
                }
                let bx = ox + (col_idx * scale) as i32;
                let by = oy + (row_idx * scale) as i32;
                for dy in 0..scale as i32 {
                    let py = by + dy;
                    if py < 0 || py >= h as i32 {
                        continue;
                    }
                    for dx in 0..scale as i32 {
                        let px = bx + dx;
                        if px < 0 || px >= w as i32 {
                            continue;
                        }
                        let idx = (py as usize * w + px as usize) * 4;
                        buf[idx] = buf[idx].saturating_add(ab);
                        buf[idx + 1] = buf[idx + 1].saturating_add(ag);
                        buf[idx + 2] = buf[idx + 2].saturating_add(ar);
                    }
                }
            }
        }
    }
}

#[allow(dead_code)]
pub fn render_hero_bgra(width: usize, height: usize) -> Vec<u8> {
    let mut anim = HeroAnimator::new(width, height);
    anim.render_frame(0.0, 1.0).to_vec()
}


