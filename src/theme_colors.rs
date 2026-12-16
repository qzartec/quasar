use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};

#[derive(Default)]
pub(super) struct FileState {
    request: Option<(egui::ViewportId, Option<ColorTheme>)>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        Option<ColorTheme>,
    )>,
    worker: Option<(
        std::sync::mpsc::Receiver<Result<Option<ColorTheme>, String>>,
        crate::ui_dialogs::OwnerIdentity,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
    )>,
}

impl super::Appearance {
    pub(super) fn cancel_color_file(&mut self) {
        self.color_file.request = None;
        self.color_file.picker = None;
        if let Some((_, _, cancel)) = self.color_file.worker.take() {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    pub(super) fn poll_color_file(&mut self, ctx: &egui::Context) -> bool {
        use std::sync::atomic::Ordering;
        if !self.visible {
            self.cancel_color_file();
            return false;
        }
        if let Some((ticket, owner, export)) = &self.color_file.picker {
            if let Some(result) = ticket.try_take() {
                let owner = *owner;
                let export = export.clone();
                self.color_file.picker = None;
                if crate::ui_dialogs::owner_identity_live(ctx, owner) {
                    match result {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            let overwrite_confirmed = selection.overwrite_confirmed;
                            if let Some(path) = selection.paths.into_iter().next() {
                                let (send, receive) = std::sync::mpsc::channel();
                                let cancel =
                                    std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                                let worker_cancel = cancel.clone();
                                let repaint = ctx.clone();
                                let spawn = std::thread::Builder::new()
                                    .name("theme-file".into())
                                    .spawn(move || {
                                        let result = (|| -> Result<Option<ColorTheme>, String> {
                                            if worker_cancel.load(Ordering::Acquire) {
                                                return Ok(None);
                                            }
                                            if let Some(theme) = export {
                                                let bytes = serde_json::to_vec_pretty(&theme)
                                                    .map_err(|e| e.to_string())?;
                                                if worker_cancel.load(Ordering::Acquire) {
                                                    return Ok(None);
                                                }
                                                if overwrite_confirmed {
                                                    crate::export_file::write(&path, &bytes)
                                                        .map_err(|e| e.to_string())?;
                                                } else {
                                                    use std::io::Write;
                                                    let mut output =
                                                        tempfile::NamedTempFile::new_in(
                                                            path.parent().unwrap_or_else(|| {
                                                                std::path::Path::new(".")
                                                            }),
                                                        )
                                                        .map_err(|e| e.to_string())?;
                                                    output
                                                        .write_all(&bytes)
                                                        .map_err(|e| e.to_string())?;
                                                    output
                                                        .as_file()
                                                        .sync_all()
                                                        .map_err(|e| e.to_string())?;
                                                    if worker_cancel.load(Ordering::Acquire) {
                                                        return Ok(None);
                                                    }
                                                    output
                                                        .persist_noclobber(&path)
                                                        .map_err(|e| e.error.to_string())?;
                                                    crate::export_file::success();
                                                }
                                                Ok(None)
                                            } else {
                                                use std::io::Read;
                                                let mut bytes = Vec::new();
                                                std::fs::File::open(path)
                                                    .map_err(|e| e.to_string())?
                                                    .take(32769)
                                                    .read_to_end(&mut bytes)
                                                    .map_err(|e| e.to_string())?;
                                                if worker_cancel.load(Ordering::Acquire) {
                                                    return Ok(None);
                                                }
                                                ColorTheme::from_json(&bytes).map(Some)
                                            }
                                        })();
                                        let _ = send.send(result);
                                        repaint.request_repaint();
                                    });
                                match spawn {
                                    Ok(_) => {
                                        self.color_file.worker = Some((receive, owner, cancel))
                                    }
                                    Err(error) => self.error = error.to_string(),
                                }
                            }
                        }
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = crate::i18n::phrase(
                                "msg.c6b9df78c0d73c03",
                                &[("error", error.to_string())],
                            )
                        }
                        crate::file_picker_broker::Reply::Cancelled => {}
                    }
                }
            }
        }
        if let Some((receive, owner, _)) = &self.color_file.worker {
            let result = match receive.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err(crate::i18n::text("msg.ac6138440bedda41").into()))
                }
            };
            let live = crate::ui_dialogs::owner_identity_live(ctx, *owner);
            if let Some(result) = result {
                self.color_file.worker = None;
                if live {
                    match result {
                        Ok(Some(mut imported)) => {
                            imported.name = self.unique_theme_name(&imported.name);
                            self.preferences.color_theme = imported.name.clone();
                            self.preferences.custom_themes.push(imported);
                            self.error.clear();
                            return true;
                        }
                        Ok(None) => self.error.clear(),
                        Err(error) => self.error = error,
                    }
                }
            }
        }
        false
    }
    pub(super) fn start_color_picker(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        let Some((viewport, export)) = self.color_file.request.take() else {
            return;
        };
        if let (Some(owner), Some(broker)) =
            (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
        {
            broker.activate_owner(owner);
            let request = crate::file_picker::Request {
                id: egui::Id::new("appearance-theme-file-picker"),
                owner: viewport,
                title: Some(if export.is_some() {
                    "msg.9569161e48aca45f"
                } else {
                    "msg.c258806250a0639a"
                }),
                mode: if export.is_some() {
                    crate::file_picker::Mode::SaveFile
                } else {
                    crate::file_picker::Mode::OpenFile
                },
                directory: directories::BaseDirs::new()
                    .map(|dirs| dirs.home_dir().to_path_buf())
                    .unwrap_or_default(),
                suggested_name: if export.is_some() {
                    "theme.json".into()
                } else {
                    Default::default()
                },
                filters: vec![crate::file_picker::Filter {
                    label: "msg.58c9c4fbae98bada",
                    extensions: vec!["json".into()],
                }],
            };
            match broker.client().submit(request, owner) {
                Ok(ticket) => self.color_file.picker = Some((ticket, owner, export)),
                Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
            }
        } else {
            self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
        }
    }
}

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
    ctx.data_mut(|d| d.get_temp::<ColorTheme>(egui::Id::new("qzartec-colors")))
        .unwrap_or_default()
}
pub(super) fn publish(ctx: &egui::Context, colors: ColorTheme) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("qzartec-colors"), colors));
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
    fn unique_theme_name(&self, name: &str) -> String {
        let base: String = name.trim().chars().take(65).collect();
        let base = if base.is_empty() {
            crate::i18n::text("msg.30fb4210110bb17f").to_string()
        } else {
            base
        };
        let names: Vec<String> = presets()
            .into_iter()
            .chain(self.preferences.custom_themes.iter().cloned())
            .map(|t| t.name)
            .collect();
        if !names.contains(&base) {
            return base;
        }
        for suffix in 2.. {
            let candidate = format!("{base} ({suffix})");
            if !names.contains(&candidate) {
                return candidate;
            }
        }
        unreachable!()
    }
    pub(super) fn color_settings(&mut self, ui: &mut egui::Ui) -> bool {
        let heading = ui.heading(crate::i18n::text("msg.117a765f81dd9b09"));
        
        #[cfg(not(test))]
        let _ = heading;

        let builtins = presets();
        let mut changed = false;
        egui::ComboBox::from_id_salt("color-theme")
            .width(ui.available_width())
            .selected_text(if self.preferences.color_theme == "qzartec основная" {
                crate::i18n::text("msg.37da16bd4dff2593")
            } else {
                &self.preferences.color_theme
            })
            .show_ui(ui, |ui| {
                for t in builtins.iter().chain(self.preferences.custom_themes.iter()) {
                    changed |= ui
                        .selectable_value(
                            &mut self.preferences.color_theme,
                            t.name.clone(),
                            if t.name == "qzartec основная" {
                                crate::i18n::text("msg.37da16bd4dff2593")
                            } else {
                                t.name.as_str()
                            },
                        )
                        .changed();
                }
            });
        let mut theme = self.selected_colors();
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(crate::i18n::text("msg.c42ccf5a8119a757"))
                .clicked()
            {
                theme.name = self.unique_theme_name(&crate::tr_format!(
                    "msg.2cd100a751639cf2",
                    name = theme.name
                ));
                self.preferences.color_theme = theme.name.clone();
                self.preferences.custom_themes.push(theme.clone());
                changed = true;
            }
            let idle = self.color_file.picker.is_none()
                && self.color_file.worker.is_none()
                && self.color_file.request.is_none();
            if ui
                .add_enabled(
                    idle,
                    egui::Button::new(crate::i18n::text("msg.c258806250a0639a")),
                )
                .clicked()
            {
                self.color_file.request = Some((ui.ctx().viewport_id(), None));
            }
            if ui
                .add_enabled(
                    idle,
                    egui::Button::new(crate::i18n::text("msg.9569161e48aca45f")),
                )
                .clicked()
            {
                self.color_file.request = Some((ui.ctx().viewport_id(), Some(theme.clone())));
            }
        });
        theme = self.selected_colors();
        let custom = self
            .preferences
            .custom_themes
            .iter()
            .position(|t| t.name == self.preferences.color_theme);
        if let Some(index) = custom {
            let old_name = theme.name.clone();
            ui.horizontal(|ui| {
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.0918b4ba92684eaa"));
                crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    ui.next_auto_id(),
                    egui::TextEdit::singleline(&mut theme.name),
                );
            });
            if theme.name != old_name {
                let collision = builtins.iter().any(|t| t.name == theme.name)
                    || self
                        .preferences
                        .custom_themes
                        .iter()
                        .enumerate()
                        .any(|(i, t)| i != index && t.name == theme.name);
                if theme.validate().is_ok() && !collision {
                    self.preferences.color_theme = theme.name.clone();
                    changed = true;
                } else {
                    theme.name = old_name;
                }
            }
        } else {
            ui.label(crate::i18n::text("msg.9ba651385a0025f0"));
        }
        changed |= theme_workspace(ui, &mut theme, custom.is_some());
        if let Some(index) = custom {
            if changed {
                self.preferences.custom_themes[index] = theme;
            }
        }
        changed
    }
}

fn palette_cells(
    ui: &mut egui::Ui,
    id: &str,
    entries: Vec<(&str, &mut [u8; 3])>,
    max_columns: usize,
    enabled: bool,
) -> bool {
    let columns = ((ui.available_width() / 84.).floor() as usize).clamp(1, max_columns);
    let gap = 6.;
    let width = ((ui.available_width() - gap * (columns.saturating_sub(1) as f32))
        / columns as f32)
        .max(36.);
    let mut changed = false;
    egui::Grid::new(id)
        .num_columns(columns)
        .spacing([gap, gap])
        .show(ui, |ui| {
            let count = entries.len();
            for (i, (label, value)) in entries.into_iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 52.),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            ui.set_width(width);
                            ui.spacing_mut().item_spacing.y = 3.;
                            ui.spacing_mut().interact_size = egui::vec2((width - 4.).max(24.), 28.);
                            ui.add_enabled_ui(enabled, |ui| {
                                changed |= ui
                                    .color_edit_button_srgb(value)
                                    .on_hover_text(format!(
                                        "{label} · #{:02X}{:02X}{:02X}",
                                        value[0], value[1], value[2]
                                    ))
                                    .changed();
                            });
                            ui.add(
                                egui::Label::new(egui::RichText::new(label).size(11.)).truncate(),
                            );
                        },
                    );
                });
                if (i + 1) % columns == 0 || i + 1 == count {
                    ui.end_row();
                }
            }
        });
    changed
}
pub(super) fn theme_palette(ui: &mut egui::Ui, theme: &mut ColorTheme, enabled: bool) -> bool {
    let mut changed = false;
    ui.label(egui::RichText::new(crate::i18n::text("msg.c062341615dcc59a")).strong());
    changed |= palette_cells(
        ui,
        "screen-palette",
        vec![
            (
                crate::i18n::text("msg.2084425180ca5b3b"),
                &mut theme.background,
            ),
            (
                crate::i18n::text("msg.3091aca226efa497"),
                &mut theme.foreground,
            ),
            (
                crate::i18n::text("msg.0e6188e48389cbfb"),
                &mut theme.selection,
            ),
            (crate::i18n::text("msg.1643f56d214ca676"), &mut theme.cursor),
        ],
        4,
        enabled,
    );
    ui.add_space(6.);
    ui.label(egui::RichText::new(crate::i18n::text("msg.61cd431d69285ef4")).strong());
    changed |= palette_cells(
        ui,
        "syntax-palette",
        vec![
            (
                crate::i18n::text("msg.98ccfe8ab614c9c2"),
                &mut theme.syntax.comment,
            ),
            (
                crate::i18n::text("msg.77921aaf573da27a"),
                &mut theme.syntax.keyword,
            ),
            (
                crate::i18n::text("msg.72d3703590fe2e1f"),
                &mut theme.syntax.string,
            ),
            (
                crate::i18n::text("msg.8e0475c8814678d3"),
                &mut theme.syntax.number,
            ),
            (
                crate::i18n::text("msg.01cd89a2084dd4e7"),
                &mut theme.syntax.function,
            ),
            (
                crate::i18n::text("msg.9fcbc23f890e3856"),
                &mut theme.syntax.type_name,
            ),
            (
                crate::i18n::text("msg.eead285044df09dd"),
                &mut theme.syntax.operator,
            ),
        ],
        4,
        enabled,
    );
    ui.add_space(6.);
    ui.label(egui::RichText::new(crate::i18n::text("msg.059ad6e76f6fdb9c")).strong());
    let labels: Vec<String> = (0..16).map(|i| format!("{i:02}")).collect();
    let entries = labels
        .iter()
        .zip(theme.ansi.iter_mut())
        .map(|(s, c)| (s.as_str(), c))
        .collect();
    changed |= palette_cells(
        ui,
        "ansi-palette",
        entries,
        if ui.available_width() >= 650. { 8 } else { 4 },
        enabled,
    );
    changed
}
pub(super) fn theme_preview(ui: &mut egui::Ui, theme: &ColorTheme, autosave: bool) {
    ui.label(egui::RichText::new(crate::i18n::text("msg.32060a34f5be5747")).strong());
    egui::Frame::none()
        .fill(rgb(theme.background))
        .inner_margin(if autosave { 14. } else { 8. })
        .rounding(6.)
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
fn theme_workspace(ui: &mut egui::Ui, theme: &mut ColorTheme, enabled: bool) -> bool {
    let mut changed = false;
    if ui.available_width() >= 760. {
        crate::ui_widgets::resizable_columns(ui, "theme-palette", 2, |columns| {
            changed |= theme_palette(&mut columns[0], theme, enabled);
            theme_preview(&mut columns[1], theme, true);
        });
    } else {
        changed |= theme_palette(ui, theme, enabled);
        ui.add_space(10.);
        theme_preview(ui, theme, true);
    }
    changed
}



