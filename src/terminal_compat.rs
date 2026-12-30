use eframe::egui;

#[derive(Clone, Copy, Default)]
pub struct Newlines {
    pub cr_before_lf: bool,
    pub lf_after_cr: bool,
}

#[derive(Default)]
pub struct Compatibility {
    pub newlines: Newlines,
    pub echo: bool,
    pub line_mode: bool,
    pub block_alternate: bool,
    pub allow_history_clear: bool,
    line: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LineSubmission {
    Direct(Vec<u8>),
    GuardedPaste(String),
}

pub fn line_needs_paste_guard(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let analysis = crate::paste_guard::analyze(text);
    analysis.breaks > 0 || analysis.hidden > 0 || analysis.is_dangerous()
}

pub fn classify_line_submission(line: String) -> LineSubmission {
    if line_needs_paste_guard(&line) {
        LineSubmission::GuardedPaste(format!("{line}\r"))
    } else {
        let mut bytes = line.into_bytes();
        bytes.push(b'\r');
        LineSubmission::Direct(bytes)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompatibilityMenuOutcome {
    pub clear_history: bool,
    pub changed: bool,
}

impl Compatibility {
    #[allow(dead_code)]
    pub fn menu(&mut self, ui: &mut egui::Ui) -> bool {
        self.menu_detailed(ui).clear_history
    }

    pub fn menu_detailed(&mut self, ui: &mut egui::Ui) -> CompatibilityMenuOutcome {
        let mut outcome = CompatibilityMenuOutcome::default();
        outcome.changed |= ui
            .checkbox(
                &mut self.newlines.cr_before_lf,
                crate::i18n::text("msg.94a0d2480c0998fd"),
            )
            .changed();
        outcome.changed |= ui
            .checkbox(
                &mut self.newlines.lf_after_cr,
                crate::i18n::text("msg.ea09f0e04520b4e5"),
            )
            .changed();
        ui.separator();
        outcome.changed |= ui
            .checkbox(
                &mut self.block_alternate,
                crate::i18n::text("msg.2b2c2adfd05d8061"),
            )
            .changed();
        outcome.changed |= ui
            .checkbox(
                &mut self.allow_history_clear,
                crate::i18n::text("msg.40ed4e8b4b92b2b9"),
            )
            .changed();
        if ui
            .button(crate::i18n::text("msg.ec4584d28521bbc9"))
            .clicked()
        {
            outcome.clear_history = true;
        }
        ui.separator();
        outcome.changed |= ui
            .checkbox(&mut self.echo, crate::i18n::text("msg.e2b655e6578325ac"))
            .on_hover_text(crate::i18n::text("msg.2f1da92ab76eb31c"))
            .changed();
        if ui
            .checkbox(
                &mut self.line_mode,
                crate::i18n::text("msg.07a2825142b9e088"),
            )
            .changed()
        {
            outcome.changed = true;
            if !self.line_mode {
                self.line.clear();
            }
        }
        if outcome.clear_history {
            ui.close();
        }
        outcome
    }

    pub(crate) fn replace_input_line(&mut self, command: String) {
        self.line = command;
    }

    #[allow(dead_code)]
    pub fn line_editor_guarded(
        &mut self,
        ui: &mut egui::Ui,
        live: bool,
        id: egui::Id,
    ) -> Option<LineSubmission> {
        if !self.line_mode || !live {
            return None;
        }
        if ui.memory(|m| m.has_focus(id)) {
            let mut intercepted = None;
            ui.ctx().input_mut(|input| {
                if let Some(pos) = input.events.iter().position(|event| {
                    matches!(event, egui::Event::Paste(text) if line_needs_paste_guard(text))
                }) {
                    if let egui::Event::Paste(pasted) = input.events.remove(pos) {
                        intercepted = Some(pasted);
                    }
                }
            });
            if let Some(pasted) = intercepted {
                let prefix = std::mem::take(&mut self.line);
                let combined = if prefix.is_empty() {
                    pasted
                } else {
                    format!("{prefix}{pasted}")
                };
                return Some(LineSubmission::GuardedPaste(combined));
            }
        }
        let mut submitted = None;
        ui.horizontal(|ui| {
            let send_label = crate::i18n::text("msg.762872cd4921011a");
            let button_width = ui
                .painter()
                .layout_no_wrap(
                    send_label.into(),
                    egui::TextStyle::Button.resolve(ui.style()),
                    ui.visuals().text_color(),
                )
                .size()
                .x
                + ui.spacing().button_padding.x * 2.0_f32
                + ui.spacing().item_spacing.x;
            let field_width = (ui.available_width() - button_width).max(80.0_f32);
            let field = crate::ui_widgets::pasteable_singleline_with_id(
                ui,
                id,
                egui::TextEdit::singleline(&mut self.line)
                    .hint_text(crate::i18n::text("msg.a7ffc2f86dae450a"))
                    .desired_width(field_width)
                    .char_limit(4096),
            );
            let enter =
                field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui.button(send_label).clicked() || enter {
                submitted = Some(classify_line_submission(std::mem::take(&mut self.line)));
                field.request_focus();
            }
        });
        submitted
    }

    #[allow(dead_code)]
    pub fn line_editor(&mut self, ui: &mut egui::Ui, live: bool, id: egui::Id) -> Option<Vec<u8>> {
        match self.line_editor_guarded(ui, live, id)? {
            LineSubmission::Direct(bytes) => Some(bytes),
            LineSubmission::GuardedPaste(text) => {
                let single = crate::paste_guard::strip_newlines_and_hidden(&text);
                if single.is_empty() {
                    None
                } else {
                    let mut bytes = single.into_bytes();
                    bytes.push(b'\r');
                    Some(bytes)
                }
            }
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn echo_bytes(input: &[u8]) -> Vec<u8> {
    let mut editable_len = usize::MAX;
    echo_bytes_bounded(input, &mut editable_len)
}

fn is_zero_width_combining(ch: char) -> bool {
    let code = ch as u32;
    matches!(
        code,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
    )
}

pub fn echo_bytes_bounded(input: &[u8], editable_len: &mut usize) -> Vec<u8> {
    if input.contains(&0x1b) {
        return Vec::new();
    }
    let Ok(text) = std::str::from_utf8(input) else {
        return Vec::new();
    };
    let mut output = Vec::new();
    let mut previous_cr = false;
    for character in text.chars() {
        match character {
            '\r' => {
                *editable_len = 0;
                output.extend_from_slice(b"\r\n");
            }
            '\n' if !previous_cr => {
                *editable_len = 0;
                output.extend_from_slice(b"\r\n");
            }
            '\n' => {
                *editable_len = 0;
            }
            '\u{8}' | '\u{7f}' => {
                if *editable_len > 0 {
                    *editable_len = editable_len.saturating_sub(1);
                    output.extend_from_slice(b"\x08 \x08");
                }
            }
            '\x03' | '\x04' | '\x15' | '\x17' => {
                *editable_len = 0;
            }
            '\t' => {
                *editable_len = editable_len.saturating_add(1);
                output.push(b'\t');
            }
            ch if !ch.is_control() => {
                if !is_zero_width_combining(ch) {
                    *editable_len = editable_len.saturating_add(1);
                }
                let mut buffer = [0; 4];
                output.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
            }
            _ => {}
        }
        previous_cr = character == '\r';
    }
    output
}


