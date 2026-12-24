use eframe::egui::{self, epaint, Color32, Pos2, Rect, Vec2};
use std::{f32::consts::TAU, sync::OnceLock};

pub(crate) const BRAND_ORANGE: Color32 = Color32::from_rgb(255, 95, 0);
const SYMBOLS: &[char] = &[
    '0', '1', '+', '\u{d7}', '\u{25c7}', '\u{25b3}', ':', '\u{2237}', '\u{30a2}', '\u{30a4}',
    '\u{30ad}', '\u{30b7}', '\u{30ca}',
];

pub(crate) fn scene_random(index: usize) -> f32 {
    let x = (index as f64 * 127.1 + 311.7).sin() * 43758.5453;
    ((x - x.floor()) as f32).min(1. - f32::EPSILON)
}

struct Particle {
    glyph: char,
    font_size: f32,
    phase: f32,
    radius: f32,
    lateral: f32,
    speed: f32,
    color: [u8; 3],
    brightness: f32,
}

impl Particle {
    fn disk(i: usize) -> Self {
        let radius = 0.1 + 0.9 * scene_random(i + 12);
        Self {
            glyph: SYMBOLS[(scene_random(i + 681) * SYMBOLS.len() as f32) as usize],
            font_size: 4. + (7. * scene_random(i + 22).powf(1.7)).round(),
            phase: scene_random(i + 873) * TAU,
            radius,
            lateral: (scene_random(i + 425) - 0.5) * 13.,
            speed: 0.45 + (1. - radius) * 1.8,
            color: if i % 8 == 0 {
                [255, 214, 148]
            } else {
                [255, 111, 45]
            },
            brightness: (0.18 + scene_random(i + 63) * 0.64) * (1. - 0.56 * radius),
        }
    }

    fn jet(i: usize) -> Self {
        Self {
            glyph: SYMBOLS[(scene_random(i + 914) * SYMBOLS.len() as f32) as usize],
            font_size: 5. + (8. * scene_random(i + 41)).round(),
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

    fn orbit(&self, time: f32, radius: f32) -> Vec2 {
        let (sin, cos) = (self.phase + time * self.speed).sin_cos();
        let r = self.radius * radius;
        egui::vec2(cos * r, sin * r * 0.28 + self.lateral)
    }

    fn stream(&self, time: f32, radius: f32) -> (Vec2, f32) {
        let distance = (self.phase + time * self.speed).fract();
        (
            egui::vec2(
                self.lateral * (2. + 18. * distance),
                distance * radius * self.radius,
            ),
            self.brightness * (1. - distance),
        )
    }
}

pub(crate) fn paint_atmosphere(painter: &egui::Painter, rect: Rect) {
    let outside = Color32::from_rgb(7, 16, 12);
    painter.rect_filled(rect, 9., outside);
    radial_gradient(
        painter,
        rect.center(),
        Vec2::splat(rect.width().min(rect.height()) * 0.66),
        &[
            (0., Color32::from_rgb(64, 32, 25)),
            (0.36, Color32::from_rgb(20, 32, 24)),
            (1., outside),
        ],
    );
    let grid = egui::Stroke::new(1_f32, canvas_rgba([131, 215, 151], 18. / 255.));
    for x in (0..rect.width().ceil() as usize).step_by(36) {
        let x = rect.left() + x as f32;
        painter.vline(x, rect.y_range(), grid);
    }
    for y in (0..rect.height().ceil() as usize).step_by(36) {
        let y = rect.top() + y as f32;
        painter.hline(rect.x_range(), y, grid);
    }
    painter.rect_stroke(
        rect.shrink(0.5),
        9.,
        egui::Stroke::new(1_f32, Color32::from_rgb(40, 69, 54)), egui::StrokeKind::Inside,);
}

pub(crate) fn paint_quasar(
    painter: &egui::Painter,
    rect: Rect,
    time: f32,
    glow: bool,
    angle: f32,
    orbit: f32,
) {
    static DISK: OnceLock<Vec<Particle>> = OnceLock::new();
    static JET: OnceLock<Vec<Particle>> = OnceLock::new();
    let disk = DISK.get_or_init(|| (0..420).map(Particle::disk).collect());
    let jet = JET.get_or_init(|| (0..280).map(Particle::jet).collect());
    let center = rect.center();
    let scale = egui::vec2(1.5 * (1. - 0.22 * orbit.abs()), 1.5);
    let radius = (rect.width().min(rect.height()) * 0.27).min(175.);
    let rotate = egui::emath::Rot2::from_angle(angle);
    if glow {
        radial_gradient(
            painter,
            center,
            scale * radius,
            &[
                (0., canvas_rgba([255, 216, 164], 197. / 255.)),
                (0.18, canvas_rgba([255, 118, 59], 96. / 255.)),
                (1., Color32::TRANSPARENT),
            ],
        );
    }
    rotated_radial_gradient(
        painter,
        center,
        scale,
        rotate,
        egui::vec2(radius * 0.13, radius * 1.18),
        &[
            (0., additive(255, 165, 84, 0.34)),
            (0.35, additive(255, 118, 48, 0.16)),
            (1., Color32::TRANSPARENT),
        ],
    );
    rotated_radial_gradient(
        painter,
        center,
        scale,
        rotate,
        egui::vec2(radius * 0.045, radius * 0.92),
        &[
            (0., additive(255, 232, 184, 0.48)),
            (0.4, additive(255, 152, 72, 0.20)),
            (1., Color32::TRANSPARENT),
        ],
    );
    let draw = |particle: &Particle, offset: Vec2, brightness| {
        let [r, g, b] = particle.color;
        let color = additive(r, g, b, brightness);
        let galley = painter.layout_no_wrap(
            particle.glyph.to_string(),
            egui::FontId::monospace(particle.font_size * 1.5),
            color,
        );
        let half = galley.size() * 0.5;
        let position = center + scale * (rotate * offset) - rotate * half;
        painter.add(epaint::TextShape::new(position, galley, color).with_angle(angle));
    };
    for p in disk {
        draw(p, p.orbit(time, radius), p.brightness);
    }
    for p in jet {
        let (position, fade) = p.stream(time, radius);
        draw(p, position, fade);
    }
    radial_gradient(
        painter,
        center,
        scale * 23.,
        &[
            (0., additive(255, 255, 255, 1.)),
            (0.23, additive(255, 224, 169, 1.)),
            (0.53, additive(255, 119, 43, 0.6)),
            (1., Color32::TRANSPARENT),
        ],
    );
}

fn additive(r: u8, g: u8, b: u8, alpha: f32) -> Color32 {
    let [r, g, b, _] = canvas_rgba([r, g, b], alpha).to_array();
    Color32::from_rgba_premultiplied(r, g, b, 0)
}

pub(crate) fn canvas_rgba([r, g, b]: [u8; 3], opacity: f32) -> Color32 {
    let opacity = opacity.clamp(0., 1.);
    let channel = |value| (f32::from(value) * opacity).round() as u8;
    Color32::from_rgba_premultiplied(channel(r), channel(g), channel(b), channel(255))
}

fn radial_gradient(painter: &egui::Painter, center: Pos2, radius: Vec2, stops: &[(f32, Color32)]) {
    const SEGMENTS: u32 = 64;
    static UNIT: OnceLock<Vec<Vec2>> = OnceLock::new();
    let unit = UNIT.get_or_init(|| {
        (0..SEGMENTS)
            .map(|i| {
                let (sin, cos) = (TAU * i as f32 / SEGMENTS as f32).sin_cos();
                egui::vec2(cos, sin)
            })
            .collect()
    });
    let mut mesh = epaint::Mesh::default();
    mesh.colored_vertex(center, stops[0].1);
    for (ring, &(distance, color)) in stops.iter().skip(1).enumerate() {
        let outer = 1 + ring as u32 * SEGMENTS;
        for direction in unit {
            mesh.colored_vertex(center + *direction * radius * distance, color);
        }
        for i in 0..SEGMENTS {
            let a = outer + i;
            let b = outer + (i + 1) % SEGMENTS;
            if ring == 0 {
                mesh.add_triangle(0, a, b);
            } else {
                mesh.add_triangle(a - SEGMENTS, a, b);
                mesh.add_triangle(a - SEGMENTS, b, b - SEGMENTS);
            }
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn rotated_radial_gradient(
    painter: &egui::Painter,
    center: Pos2,
    scale: Vec2,
    rotate: egui::emath::Rot2,
    radius: Vec2,
    stops: &[(f32, Color32)],
) {
    const SEGMENTS: u32 = 64;
    static UNIT: OnceLock<Vec<Vec2>> = OnceLock::new();
    let unit = UNIT.get_or_init(|| {
        (0..SEGMENTS)
            .map(|i| {
                let (sin, cos) = (TAU * i as f32 / SEGMENTS as f32).sin_cos();
                egui::vec2(cos, sin)
            })
            .collect()
    });
    let mut mesh = epaint::Mesh::default();
    mesh.colored_vertex(center, stops[0].1);
    for (ring, &(distance, color)) in stops.iter().skip(1).enumerate() {
        let outer = 1 + ring as u32 * SEGMENTS;
        for direction in unit {
            let offset = rotate * (*direction * radius * distance);
            mesh.colored_vertex(center + scale * offset, color);
        }
        for i in 0..SEGMENTS {
            let a = outer + i;
            let b = outer + (i + 1) % SEGMENTS;
            if ring == 0 {
                mesh.add_triangle(0, a, b);
            } else {
                mesh.add_triangle(a - SEGMENTS, a, b);
                mesh.add_triangle(a - SEGMENTS, b, b - SEGMENTS);
            }
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}


