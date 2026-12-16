use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Stroke};
use std::time::Duration;

const WORD: &str = "CONNECTING....";
const MATRIX_GLYPHS: &[char] = &[
    'C', 'O', 'N', 'E', 'T', 'I', 'G', '0', '1', '7', '9', 'A', 'F', 'X', 'Z', '>', ':', '.',
    '+', '*', '#', '/', '\\', '|', '~', '=',
];

fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

fn hash_f32(seed: u32) -> f32 {
    (hash_u32(seed) & 0x00ff_ffff) as f32 / 16_777_216.0
}

fn orange_for_depth(depth_01: f32, heat: f32, alpha: f32) -> Color32 {
    let d = depth_01.clamp(0.0, 1.0);
    let h = heat.clamp(0.0, 1.0);
    let r = (150.0 + 105.0 * d + 20.0 * h).clamp(0.0, 255.0) as u8;
    let g = (48.0 + 108.0 * d + 88.0 * h).clamp(0.0, 255.0) as u8;
    let b = (6.0 + 26.0 * d + 115.0 * h * d).clamp(0.0, 255.0) as u8;
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

struct Particle {
    z: f32,
    pos: Pos2,
    size: f32,
    glyph: char,
    color: Color32,
}

pub fn paint(ui: &egui::Ui, rect: Rect, reduced_motion: bool) {
    if rect.width() < 40.0 || rect.height() < 40.0 {
        return;
    }
    let t = if reduced_motion {
        0.0_f32
    } else {
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        ui.input(|i| i.time as f32)
    };

    let painter = ui.painter_at(rect);
    let center = rect.center();

    let breathe = 0.5 + 0.5 * (t * 1.4).sin() * (0.72 + 0.28 * (t * 3.1 + 0.9).cos());
    let swarm_height = (100.0 + 100.0 * breathe).min(rect.height() * 0.92).max(60.0);
    let half_h = swarm_height * 0.5;
    let span_w = (rect.width() * 0.86).clamp(240.0, 860.0);
    let left_x = center.x - span_w * 0.5;

    for layer in 0..3 {
        let frac = 1.0 - layer as f32 * 0.28;
        let glow_rect = Rect::from_center_size(
            center,
            egui::vec2(span_w * (1.06 - layer as f32 * 0.06), swarm_height * frac),
        );
        let alpha = (10 + layer * 8) as u8;
        painter.rect_filled(
            glow_rect,
            swarm_height * 0.35,
            Color32::from_rgba_unmultiplied(235, 104, 16, alpha),
        );
    }

    for strand in 0..4 {
        let strand_f = strand as f32;
        let phase = strand_f * 1.57 + t * (1.1 + strand_f * 0.18);
        let mut pts = Vec::with_capacity(28);
        for step in 0..28 {
            let u = step as f32 / 27.0;
            let x = left_x + u * span_w;
            let wave = (u * 8.5 - t * 2.2 + phase).sin();
            let envelope = (u * std::f32::consts::PI).sin().powf(0.6);
            let y = center.y + wave * half_h * 0.68 * envelope;
            pts.push(Pos2::new(x, y));
        }
        painter.add(egui::Shape::line(
            pts,
            Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(255, 132, 28, 28 + (strand as u8) * 6),
            ),
        ));
    }

    let mut particles: Vec<Particle> = Vec::with_capacity(240);

    const STREAM_COUNT: u32 = 156;
    for i in 0..STREAM_COUNT {
        let seed = i.wrapping_mul(977).wrapping_add(13);
        let speed = 0.14 + hash_f32(seed) * 0.24;
        let u = (hash_f32(seed + 1) + t * speed) % 1.0;
        let lane = hash_f32(seed + 2) * std::f32::consts::TAU;
        let freq = 2.0 + hash_f32(seed + 3) * 3.5;
        let radius_factor = 0.25 + hash_f32(seed + 4) * 0.72;

        let angle = u * freq * std::f32::consts::TAU - t * (1.8 + hash_f32(seed + 5) * 1.4) + lane;
        let local_pulse = 0.78 + 0.22 * (u * 6.0 - t * 2.8 + lane).sin();
        let envelope = (u * std::f32::consts::PI).sin().powf(0.45);
        let y_3d = angle.sin() * half_h * radius_factor * local_pulse * envelope;
        let z = angle.cos();

        let perspective = 1.0 / (1.85 - 0.68 * z);
        let x = left_x + u * span_w;
        let y = center.y + y_3d * perspective;
        let depth_01 = (z + 1.0) * 0.5;

        let tick = (t * (5.0 + hash_f32(seed + 6) * 8.0) + i as f32) as usize;
        let glyph = MATRIX_GLYPHS[(tick + i as usize) % MATRIX_GLYPHS.len()];
        let edge_fade = (u * 7.0).min((1.0 - u) * 7.0).clamp(0.0, 1.0);
        let size = (9.0 + 9.0 * perspective).clamp(8.5, 20.0);
        let color = orange_for_depth(depth_01, depth_01 * 0.35, (0.22 + 0.58 * depth_01) * edge_fade);

        particles.push(Particle {
            z,
            pos: Pos2::new(x, y),
            size,
            glyph,
            color,
        });
    }

    let chars: Vec<char> = WORD.chars().collect();
    let count = chars.len().max(1);
    let word_span = span_w * 0.84;
    let word_left = center.x - word_span * 0.5;
    let step_x = word_span / (count as f32);
    let wave_pos = (t * 0.55) % 1.4 - 0.2;

    for (idx, &ch) in chars.iter().enumerate() {
        let u = (idx as f32 + 0.5) / count as f32;
        let base_x = word_left + (idx as f32 + 0.5) * step_x;
        let letter_phase = idx as f32 * 0.55;

        let z = (t * 2.1 - letter_phase).cos() * 0.65 + 0.35;
        let y_bob = (t * 2.6 - letter_phase).sin() * (half_h * 0.24);
        let perspective = 1.0 / (1.55 - 0.45 * z);
        let depth_01 = ((z + 1.0) * 0.5).clamp(0.0, 1.0);

        let dist_to_wave = (u - wave_pos).abs();
        let wave_glow = (1.0 - dist_to_wave * 4.2).clamp(0.0, 1.0);

        for orbit in 0..4 {
            let o_f = orbit as f32;
            let o_angle = t * (2.8 + o_f * 0.5) + letter_phase + o_f * 1.57;
            let ox = base_x + o_angle.cos() * (step_x * 0.36);
            let oy = center.y + y_bob + o_angle.sin() * (half_h * 0.42);
            let oz = (o_angle * 0.8).sin() * 0.9;
            let opersp = 1.0 / (1.8 - 0.65 * oz);
            let odepth = (oz + 1.0) * 0.5;
            let oglyph = MATRIX_GLYPHS
                [((t * 9.0) as usize + idx * 7 + orbit * 3) % MATRIX_GLYPHS.len()];
            particles.push(Particle {
                z: oz,
                pos: Pos2::new(ox, oy),
                size: (10.0 + 7.5 * opersp).clamp(9.0, 18.0),
                glyph: oglyph,
                color: orange_for_depth(odepth, wave_glow * 0.6, 0.36 + 0.45 * odepth),
            });
        }

        let letter_size = ((step_x * 0.72).clamp(20.0, 42.0) * perspective * (0.95 + 0.12 * wave_glow))
            .clamp(18.0, 48.0);
        particles.push(Particle {
            z: z + 0.35,
            pos: Pos2::new(base_x, center.y + y_bob),
            size: letter_size,
            glyph: ch,
            color: orange_for_depth(depth_01.max(0.65), 0.45 + 0.55 * wave_glow, 0.96),
        });
    }

    particles.sort_by(|a, b| a.z.total_cmp(&b.z));

    for p in particles {
        let mut buf = [0u8; 4];
        let text = p.glyph.encode_utf8(&mut buf);
        painter.text(
            p.pos,
            Align2::CENTER_CENTER,
            text,
            FontId::monospace(p.size),
            p.color,
        );
    }
}


