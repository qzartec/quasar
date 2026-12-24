use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyntaxColors {
    pub comment: [u8; 3],
    pub keyword: [u8; 3],
    pub string: [u8; 3],
    pub number: [u8; 3],
    pub function: [u8; 3],
    pub type_name: [u8; 3],
    pub operator: [u8; 3],
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorTheme {
    pub name: String,
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub selection: [u8; 3],
    pub cursor: [u8; 3],
    pub ansi: [[u8; 3]; 16],
    pub syntax: SyntaxColors,
}
pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}
pub fn active_colors(ctx: &egui::Context) -> ColorTheme {
    ctx.data_mut(|d| d.get_temp::<ColorTheme>(egui::Id::unique("qzartec-colors")))
        .unwrap_or_default()
}
pub(super) fn publish(ctx: &egui::Context, colors: ColorTheme) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("qzartec-colors"), colors));
}
impl Default for ColorTheme {
    fn default() -> Self {
        Self {
            name: "qzartec основная".into(),
            background: [8, 10, 9],
            foreground: [224, 234, 222],
            selection: [40, 72, 44],
            cursor: [198, 242, 78],
            ansi: [
                [14, 17, 15],
                [232, 92, 96],
                [142, 214, 96],
                [226, 196, 110],
                [110, 160, 235],
                [186, 140, 230],
                [110, 214, 178],
                [220, 228, 220],
                [104, 116, 106],
                [255, 120, 126],
                [198, 242, 78],
                [240, 220, 130],
                [140, 190, 255],
                [210, 165, 255],
                [150, 240, 200],
                [238, 245, 235],
            ],
            syntax: SyntaxColors {
                comment: [104, 136, 112],
                keyword: [186, 140, 230],
                string: [142, 214, 96],
                number: [226, 196, 110],
                function: [110, 160, 235],
                type_name: [110, 214, 178],
                operator: [224, 234, 222],
            },
        }
    }
}
fn hex(s: &str) -> [u8; 3] {
    [
        u8::from_str_radix(&s[0..2], 16).unwrap(),
        u8::from_str_radix(&s[2..4], 16).unwrap(),
        u8::from_str_radix(&s[4..6], 16).unwrap(),
    ]
}
pub fn presets() -> Vec<ColorTheme> {
    let mut matrix = ColorTheme {
        name: "Matrix".into(),
        background: hex("0d0208"),
        foreground: hex("00ff41"),
        cursor: hex("a8f0b0"),
        selection: hex("003b00"),
        ..ColorTheme::default()
    };
    matrix.ansi[2] = hex("008f11");
    matrix.ansi[10] = hex("00ff41");
    matrix.ansi[15] = matrix.cursor;
    let mut themes = vec![ColorTheme::default(), matrix];
    for (name, bg, fg, red, green, yellow, blue, magenta, cyan, comment) in [
        (
            "Dracula", "282a36", "f8f8f2", "ff5555", "50fa7b", "f1fa8c", "bd93f9", "ff79c6",
            "8be9fd", "6272a4",
        ),
        (
            "Nord", "2e3440", "d8dee9", "bf616a", "a3be8c", "ebcb8b", "81a1c1", "b48ead", "88c0d0",
            "616e88",
        ),
        (
            "Gruvbox Dark",
            "282828",
            "ebdbb2",
            "fb4934",
            "b8bb26",
            "fabd2f",
            "83a598",
            "d3869b",
            "8ec07c",
            "928374",
        ),
        (
            "Solarized Dark",
            "002b36",
            "839496",
            "dc322f",
            "859900",
            "b58900",
            "268bd2",
            "d33682",
            "2aa198",
            "586e75",
        ),
        (
            "Solarized Light",
            "fdf6e3",
            "657b83",
            "dc322f",
            "859900",
            "b58900",
            "268bd2",
            "d33682",
            "2aa198",
            "93a1a1",
        ),
        (
            "Monokai", "272822", "f8f8f2", "f92672", "a6e22e", "e6db74", "66d9ef", "ae81ff",
            "a1efe4", "75715e",
        ),
        (
            "One Dark", "282c34", "abb2bf", "e06c75", "98c379", "e5c07b", "61afef", "c678dd",
            "56b6c2", "7f848e",
        ),
        (
            "One Light",
            "fafafa",
            "383a42",
            "e45649",
            "50a14f",
            "986801",
            "4078f2",
            "a626a4",
            "0184bc",
            "818187",
        ),
        (
            "Tokyo Night",
            "1a1b26",
            "c0caf5",
            "f7768e",
            "9ece6a",
            "e0af68",
            "7aa2f7",
            "bb9af7",
            "7dcfff",
            "565f89",
        ),
        (
            "Catppuccin Mocha",
            "1e1e2e",
            "cdd6f4",
            "f38ba8",
            "a6e3a1",
            "f9e2af",
            "89b4fa",
            "cba6f7",
            "94e2d5",
            "6c7086",
        ),
        (
            "Catppuccin Latte",
            "eff1f5",
            "4c4f69",
            "d20f39",
            "40a02b",
            "df8e1d",
            "1e66f5",
            "8839ef",
            "179299",
            "8c8fa1",
        ),
        (
            "GitHub Dark",
            "0d1117",
            "c9d1d9",
            "ff7b72",
            "7ee787",
            "d29922",
            "79c0ff",
            "d2a8ff",
            "a5d6ff",
            "8b949e",
        ),
        (
            "GitHub Light",
            "ffffff",
            "24292f",
            "cf222e",
            "116329",
            "9a6700",
            "0969da",
            "8250df",
            "1b7c83",
            "6e7781",
        ),
        (
            "Material Ocean",
            "0f111a",
            "a6accd",
            "ff5370",
            "c3e88d",
            "ffcb6b",
            "82aaff",
            "c792ea",
            "89ddff",
            "676e95",
        ),
        (
            "Palenight",
            "292d3e",
            "a6accd",
            "f07178",
            "c3e88d",
            "ffcb6b",
            "82aaff",
            "c792ea",
            "89ddff",
            "676e95",
        ),
        (
            "Ayu Dark", "0b0e14", "bfbdb6", "f07178", "aad94c", "ffb454", "59c2ff", "d2a6ff",
            "95e6cb", "626a73",
        ),
        (
            "Everforest",
            "2d353b",
            "d3c6aa",
            "e67e80",
            "a7c080",
            "dbbc7f",
            "7fbbb3",
            "d699b6",
            "83c092",
            "859289",
        ),
        (
            "Rose Pine",
            "191724",
            "e0def4",
            "eb6f92",
            "9ccfd8",
            "f6c177",
            "31748f",
            "c4a7e7",
            "ebbcba",
            "6e6a86",
        ),
        (
            "Tomorrow Night",
            "1d1f21",
            "c5c8c6",
            "cc6666",
            "b5bd68",
            "f0c674",
            "81a2be",
            "b294bb",
            "8abeb7",
            "969896",
        ),
    ] {
        let (bg, fg, r, g, y, b, m, c, co) = (
            hex(bg),
            hex(fg),
            hex(red),
            hex(green),
            hex(yellow),
            hex(blue),
            hex(magenta),
            hex(cyan),
            hex(comment),
        );
        themes.push(ColorTheme {
            name: name.into(),
            background: bg,
            foreground: fg,
            selection: co,
            cursor: g,
            ansi: [bg, r, g, y, b, m, c, fg, co, r, g, y, b, m, c, fg],
            syntax: SyntaxColors {
                comment: co,
                keyword: m,
                string: g,
                number: y,
                function: b,
                type_name: c,
                operator: fg,
            },
        });
    }
    themes
}
impl ColorTheme {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > 80
            || self.name.chars().any(char::is_control)
        {
            return Err(crate::i18n::text("msg.b0b3e601c0eaa335").into());
        }
        Ok(())
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > 32 * 1024 {
            return Err(crate::i18n::text("msg.32830b6cf8cd67b7").into());
        }
        let t: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        t.validate()?;
        Ok(t)
    }
}

impl super::Appearance {
    pub(super) fn selected_colors(&self) -> ColorTheme {
        presets()
            .into_iter()
            .chain(self.preferences.custom_themes.iter().cloned())
            .find(|t| t.name == self.preferences.color_theme)
            .unwrap_or_default()
    }
}
pub(super) fn theme_preview(ui: &mut egui::Ui, theme: &ColorTheme, autosave: bool) {
    ui.label(egui::RichText::new(crate::i18n::text("msg.32060a34f5be5747")).strong());
    egui::Frame::NONE
        .fill(rgb(theme.background))
        .inner_margin(if autosave { 14 } else { 8 })
        .corner_radius(6.)
        .show(ui, |ui| {
            ui.set_min_width((ui.available_width() - 2.).max(20.));
            ui.label(
                egui::RichText::new("SSH · user@server")
                    .small()
                    .color(rgb(theme.syntax.comment)),
            );
            if autosave {
                ui.add_space(10.);
            }
            ui.label(
                egui::RichText::new("user@server:~$ echo QUASAR")
                    .monospace()
                    .color(rgb(theme.foreground)),
            );
            ui.label(
                egui::RichText::new("QUASAR")
                    .monospace()
                    .color(rgb(theme.ansi[2])),
            );
            if autosave {
                ui.add_space(14.);
            }
            ui.label(
                egui::RichText::new("// example.rs")
                    .monospace()
                    .color(rgb(theme.syntax.comment)),
            );
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.;
                for (text, color) in [
                    ("fn ", theme.syntax.keyword),
                    ("example", theme.syntax.function),
                    ("() {", theme.syntax.operator),
                ] {
                    ui.label(egui::RichText::new(text).monospace().color(rgb(color)));
                }
            });
            if autosave {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    for (text, color) in [
                        ("    let ", theme.syntax.keyword),
                        ("count", theme.foreground),
                        (" = ", theme.syntax.operator),
                        ("42", theme.syntax.number),
                        (";", theme.syntax.operator),
                    ] {
                        ui.label(egui::RichText::new(text).monospace().color(rgb(color)));
                    }
                });
                ui.label(
                    egui::RichText::new("    \"hello world\"")
                        .monospace()
                        .color(rgb(theme.syntax.string)),
                );
                ui.label(
                    egui::RichText::new("}")
                        .monospace()
                        .color(rgb(theme.syntax.operator)),
                );
                if autosave {
                    ui.add_space(14.);
                }
            }
            ui.label(
                egui::RichText::new(crate::i18n::text("msg.f2f1562085270c4b"))
                    .monospace()
                    .color(rgb(theme.foreground))
                    .background_color(rgb(theme.selection)),
            );
            ui.label(
                egui::RichText::new(crate::i18n::text("msg.810054b83a58da53"))
                    .monospace()
                    .color(rgb(theme.cursor)),
            );
        });
    if autosave {
        ui.add_space(6.);
        ui.label(egui::RichText::new(crate::i18n::text("msg.6ce33e8e9a978792")).small());
    }
}

