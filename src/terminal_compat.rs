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

impl Compatibility {
    pub fn menu(&mut self, ui: &mut egui::Ui) -> bool {
        let mut clear_history = false;
        ui.checkbox(
            &mut self.newlines.cr_before_lf,
            crate::i18n::text("msg.94a0d2480c0998fd"),
        );
        ui.checkbox(
            &mut self.newlines.lf_after_cr,
            crate::i18n::text("msg.ea09f0e04520b4e5"),
        );
        ui.separator();
        ui.checkbox(
            &mut self.block_alternate,
            crate::i18n::text("msg.2b2c2adfd05d8061"),
        );
        ui.checkbox(
            &mut self.allow_history_clear,
            crate::i18n::text("msg.40ed4e8b4b92b2b9"),
        );
        if ui
            .button(crate::i18n::text("msg.ec4584d28521bbc9"))
            .clicked()
        {
            clear_history = true;
        }
        ui.separator();
        ui.checkbox(&mut self.echo, crate::i18n::text("msg.e2b655e6578325ac"))
            .on_hover_text(crate::i18n::text("msg.2f1da92ab76eb31c"));
        if ui
            .checkbox(
                &mut self.line_mode,
                crate::i18n::text("msg.07a2825142b9e088"),
            )
            .changed()
            && !self.line_mode
        {
            self.line.clear();
        }
        if clear_history {
            ui.close_menu();
        }
        clear_history
    }

    pub(crate) fn replace_input_line(&mut self, command: String) {
        self.line = command;
    }

    pub fn line_editor(&mut self, ui: &mut egui::Ui, live: bool, id: egui::Id) -> Option<Vec<u8>> {
        if !self.line_mode || !live {
            return None;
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
                + ui.spacing().button_padding.x * 2.0
                + ui.spacing().item_spacing.x;
            let field_width = (ui.available_width() - button_width).max(80.0);
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.line)
                    .id(id)
                    .hint_text(crate::i18n::text("msg.a7ffc2f86dae450a"))
                    .desired_width(field_width)
                    .char_limit(4096),
            );
            let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui.button(send_label).clicked() || enter {
                let mut bytes = std::mem::take(&mut self.line).into_bytes();
                bytes.push(b'\r');
                submitted = Some(bytes);
                field.request_focus();
            }
        });
        submitted
    }
}

pub fn echo_bytes(input: &[u8]) -> Vec<u8> {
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
            '\r' => output.extend_from_slice(b"\r\n"),
            '\n' if !previous_cr => output.extend_from_slice(b"\r\n"),
            '\u{8}' | '\u{7f}' => output.extend_from_slice(b"\x08 \x08"),
            '\t' => output.push(b'\t'),
            ch if !ch.is_control() => {
                let mut buffer = [0; 4];
                output.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
            }
            _ => {}
        }
        previous_cr = character == '\r';
    }
    output
}


