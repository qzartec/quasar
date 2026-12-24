use eframe::egui::{self, vec2, Color32, Rect, Stroke};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProfileIcon {
    #[default]
    Terminal,
    Server,
    Code,
    Database,
    Cloud,
    Shield,
}

impl ProfileIcon {
    pub const ALL: [Self; 6] = [
        Self::Terminal,
        Self::Server,
        Self::Code,
        Self::Database,
        Self::Cloud,
        Self::Shield,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Terminal => crate::i18n::text("msg.48a1ed3c72a13111"),
            Self::Server => crate::i18n::text("msg.5a03382f1926059f"),
            Self::Code => crate::i18n::text("msg.1b3a63b288a42d4f"),
            Self::Database => crate::i18n::text("msg.b3296bf68f6e407e"),
            Self::Cloud => crate::i18n::text("msg.02c76adb5ad9b905"),
            Self::Shield => crate::i18n::text("msg.792acb40e452f4c7"),
        }
    }

    pub fn show(self, ui: &mut egui::Ui, color: Color32) {
        let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::hover());
        let glow = ui.ctx().animate_bool(response.id, response.hovered());
        let fill = color.gamma_multiply(0.12 + glow * 0.12);
        let painter = ui.painter();
        painter.rect_filled(rect, 7.0, fill);
        let origin = rect.min;
        let point = |x, y| origin + vec2(x, y);
        let stroke = Stroke::new(1.4_f32, color);
        let line = |a, b| painter.line_segment([a, b], stroke);
        match self {
            Self::Terminal => {
                line(point(6.0, 8.0), point(10.0, 12.0));
                line(point(10.0, 12.0), point(6.0, 16.0));
                line(point(12.0, 16.0), point(18.0, 16.0));
            }
            Self::Server => {
                for y in [6.5, 12.5] {
                    painter.rect_stroke(
                        Rect::from_min_size(point(5.5, y), vec2(13.0, 5.0)),
                        1.5,
                        stroke, egui::StrokeKind::Inside,);
                    painter.circle_filled(point(8.0, y + 2.5), 0.8, color);
                    line(point(13.0, y + 2.5), point(16.0, y + 2.5));
                }
            }
            Self::Code => {
                line(point(8.5, 8.0), point(4.5, 12.0));
                line(point(4.5, 12.0), point(8.5, 16.0));
                line(point(15.5, 8.0), point(19.5, 12.0));
                line(point(19.5, 12.0), point(15.5, 16.0));
                line(point(14.0, 6.0), point(10.0, 18.0));
            }
            Self::Database => {
                for y in [7.0, 11.5, 16.0] {
                    let ring = (0..=16)
                        .map(|index| {
                            let angle = index as f32 * std::f32::consts::TAU / 16.0;
                            point(12.0 + 6.0 * angle.cos(), y + 2.7 * angle.sin())
                        })
                        .collect();
                    painter.add(egui::Shape::line(ring, stroke));
                }
                line(point(6.0, 7.0), point(6.0, 16.0));
                line(point(18.0, 7.0), point(18.0, 16.0));
            }
            Self::Cloud => {
                painter.add(egui::Shape::line(
                    [
                        (6.0, 17.0),
                        (4.0, 14.5),
                        (5.0, 12.0),
                        (8.0, 11.5),
                        (9.0, 8.5),
                        (12.0, 7.0),
                        (15.0, 8.5),
                        (16.0, 11.0),
                        (19.0, 12.0),
                        (20.0, 14.5),
                        (18.0, 17.0),
                        (6.0, 17.0),
                    ]
                    .into_iter()
                    .map(|(x, y)| origin + vec2(x, y))
                    .collect(),
                    stroke,
                ));
            }
            Self::Shield => {
                painter.add(egui::Shape::line(
                    [
                        (12.0, 5.0),
                        (18.0, 8.0),
                        (17.5, 14.0),
                        (15.5, 17.0),
                        (12.0, 19.0),
                        (8.5, 17.0),
                        (6.5, 14.0),
                        (6.0, 8.0),
                        (12.0, 5.0),
                    ]
                    .into_iter()
                    .map(|(x, y)| origin + vec2(x, y))
                    .collect(),
                    stroke,
                ));
                line(point(9.5, 12.0), point(11.0, 13.5));
                line(point(11.0, 13.5), point(14.5, 10.0));
            }
        }
        response.on_hover_text(self.label());
    }
}


