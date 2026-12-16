use anyhow::{bail, Context, Result};
use eframe::egui;

#[derive(Default)]
pub struct Calculator {
    pub visible: bool,
    expression: String,
    result: String,
    error: String,
    history: Vec<(String, String)>,
    integer: String,
}

impl Calculator {
    fn calculate(&mut self) {
        self.error.clear();
        self.result.clear();
        match evaluate(&self.expression) {
            Ok(value) => {
                self.result = value.to_string();
                let item = (self.expression.trim().to_owned(), self.result.clone());
                if self.history.last() != Some(&item) {
                    if self.history.len() == 20 {
                        self.history.remove(0);
                    }
                    self.history.push(item);
                }
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        let mut visible = self.visible;
        crate::ui_dialogs::Window::new("msg.4dd4c346d55b7200")
            .open(&mut visible)
            .default_width(500.0)
            .show(ctx, |ui| {
                let expr_id = ui.make_persistent_id("calculator-expression-input");
                let expr_focused = ui.memory(|memory| memory.has_focus(expr_id));
                let mut equals_pressed = false;
                if expr_focused {
                    ui.input_mut(|input| {
                        let before = input.events.len();
                        input.events.retain(|event| match event {
                            egui::Event::Text(text) if text == "=" => false,
                            egui::Event::Key {
                                key: egui::Key::Equals,
                                pressed: true,
                                modifiers,
                                ..
                            } if modifiers.is_none() => false,
                            _ => true,
                        });
                        if input.events.len() != before {
                            equals_pressed = true;
                        }
                    });
                }
                let input = crate::ui_widgets::pasteable_singleline_with_id(
                    ui,
                    expr_id,
                    egui::TextEdit::singleline(&mut self.expression)
                        .hint_text("(2 + 3) ^ 2 / 4")
                        .char_limit(256)
                        .desired_width(f32::INFINITY),
                );
                crate::ui_dialogs::focus_first_field_if_new(ui, &input);
                if self.expression.ends_with('=') {
                    while self.expression.ends_with('=') {
                        self.expression.pop();
                    }
                    equals_pressed = true;
                }
                let enter = (input.lost_focus() || input.has_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let copy_shortcut = !self.result.is_empty()
                    && ui.input_mut(|input| {
                        input.consume_shortcut(&egui::KeyboardShortcut::new(
                            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                            egui::Key::C,
                        ))
                    });
                let eval_label = crate::i18n::text("msg.1e928ea9f8d64b81");
                let copy_label = crate::i18n::text("msg.abbad5af35f58a9d");
                crate::ui_widgets::right_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            !self.result.is_empty(),
                            egui::Button::new(copy_label),
                        )
                        .on_hover_text(crate::ui_widgets::tooltip_with_shortcut(
                            copy_label,
                            "Ctrl+Shift+C",
                        ))
                        .clicked()
                        || copy_shortcut
                    {
                        crate::ui_widgets::copy_text_with_toast(ctx, self.result.clone());
                    }
                    if crate::ui_widgets::primary_action(ui, eval_label)
                        .on_hover_text(crate::ui_widgets::tooltip_with_shortcut(
                            eval_label,
                            "Enter / =",
                        ))
                        .clicked()
                        || enter
                        || equals_pressed
                    {
                        self.calculate();
                    }
                });
                if !self.result.is_empty() {
                    crate::ui_widgets::copyable_monospace(ui, &self.result);
                }
                crate::ui_widgets::error_notification(ui, &self.error);
                ui.collapsing(crate::i18n::text("msg.13e92ec503097254"), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("calculator-history")
                        .max_height(160.0)
                        .show(ui, |ui| {
                            for (expression, value) in self.history.iter().rev() {
                                if ui
                                    .selectable_label(false, format!("{expression} = {value}"))
                                    .clicked()
                                {
                                    self.expression.clone_from(expression);
                                    self.result.clone_from(value);
                                    self.error.clear();
                                }
                            }
                        });
                });
                ui.separator();
                ui.strong(crate::i18n::text("msg.04e3e09321a688e2"));
                crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut self.integer)
                        .hint_text(crate::i18n::text("msg.ab4fa2a485cd20f4"))
                        .char_limit(132),
                );
                if !self.integer.trim().is_empty() {
                    match integer_values(&self.integer) {
                        Ok(values) => {
                            egui::Grid::new("calculator-bases")
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    for (label, value) in [
                                        crate::i18n::text("msg.e6bee2074f26fabe"),
                                        crate::i18n::text("msg.50746019bc8d0994"),
                                        crate::i18n::text("msg.388c0e8594fb2756"),
                                        crate::i18n::text("msg.d8477d452c8503ea"),
                                    ]
                                    .into_iter()
                                    .zip(values)
                                    {
                                        crate::ui_widgets::field_label(ui, label);
                                        crate::ui_widgets::copyable_table_cell(ui, &value, &value);
                                        if ui
                                            .small_button(crate::i18n::text("msg.f02956c16588a718"))
                                            .clicked()
                                        {
                                            crate::ui_widgets::copy_text_with_toast(ctx, value);
                                        }
                                        ui.end_row();
                                    }
                                });
                        }
                        Err(error) => {
                            crate::ui_widgets::error_notification(ui, error.to_string());
                        }
                    }
                }
            });
        self.visible = visible;
    }
}

fn integer_values(text: &str) -> Result<[String; 4]> {
    let text = text.trim();
    let (negative, value) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let (base, digits) = match value.as_bytes().get(..2) {
        Some([b'0', b'x' | b'X']) => (16, &value[2..]),
        Some([b'0', b'o' | b'O']) => (8, &value[2..]),
        Some([b'0', b'b' | b'B']) => (2, &value[2..]),
        _ => (10, value),
    };
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(base)) {
        bail!(crate::i18n::text("msg.3f445a56090b3346"));
    }
    let number =
        u128::from_str_radix(digits, base).context(crate::i18n::text("msg.497dad545d3c4c5d"))?;
    let sign = if negative && number != 0 { "-" } else { "" };
    Ok([
        format!("{sign}{number}"),
        format!("{sign}0x{number:X}"),
        format!("{sign}0o{number:o}"),
        format!("{sign}0b{number:b}"),
    ])
}

fn evaluate(text: &str) -> Result<f64> {
    let text = text
        .replace('×', "*")
        .replace('÷', "/")
        .replace('−', "-")
        .replace(',', ".");
    let mut parser = Parser {
        rest: text.trim().as_bytes(),
    };
    let value = parser.expression(0, 0)?;
    if parser.peek().is_some() {
        bail!(crate::i18n::text("msg.2ac8b0cc8a9f2465"));
    }
    Ok(if value == 0.0 { 0.0 } else { value })
}

struct Parser<'a> {
    rest: &'a [u8],
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self.rest.first().is_some_and(u8::is_ascii_whitespace) {
            self.rest = &self.rest[1..];
        }
        self.rest.first().copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() != Some(byte) {
            return false;
        }
        self.rest = &self.rest[1..];
        true
    }

    fn expression(&mut self, minimum: u8, depth: u8) -> Result<f64> {
        if depth > 64 {
            bail!(crate::i18n::text("msg.603812ae6f528c19"));
        }
        let mut left = match self.peek() {
            Some(b'+') => {
                self.rest = &self.rest[1..];
                self.expression(5, depth + 1)?
            }
            Some(b'-') => {
                self.rest = &self.rest[1..];
                -self.expression(5, depth + 1)?
            }
            Some(b'(') => self.group(depth)?,
            Some(b'a'..=b'z' | b'A'..=b'Z') => self.function(depth)?,
            _ => self.number()?,
        };
        loop {
            let (op, precedence, right_binding) = match self.peek() {
                Some(op @ (b'+' | b'-')) => (op, 1, 2),
                Some(op @ (b'*' | b'/' | b'%')) => (op, 3, 4),
                Some(b'^') => (b'^', 6, 6),
                _ => break,
            };
            if precedence < minimum {
                break;
            }
            self.rest = &self.rest[1..];
            let right = self.expression(right_binding, depth + 1)?;
            left = match op {
                b'+' => left + right,
                b'-' => left - right,
                b'*' => left * right,
                b'/' | b'%' if right == 0.0 => bail!(crate::i18n::text("msg.dafacf2102e6c41e")),
                b'/' => left / right,
                b'%' => left % right,
                b'^' => left.powf(right),
                _ => unreachable!(),
            };
            finite(left)?;
        }
        finite(left)
    }

    fn group(&mut self, depth: u8) -> Result<f64> {
        if !self.eat(b'(') {
            bail!(crate::i18n::text("msg.f0b264e1f5773a3c"));
        }
        let value = self.expression(0, depth + 1)?;
        if !self.eat(b')') {
            bail!(crate::i18n::text("msg.b6cc9f165dbede72"));
        }
        Ok(value)
    }

    fn function(&mut self, depth: u8) -> Result<f64> {
        let len = self
            .rest
            .iter()
            .take_while(|byte| byte.is_ascii_alphabetic())
            .count();
        let (name, rest) = self.rest.split_at(len);
        self.rest = rest;
        let name = std::str::from_utf8(name)?.to_ascii_lowercase();
        let value = match name.as_str() {
            "pi" => std::f64::consts::PI,
            "e" => std::f64::consts::E,
            "sqrt" => self.group(depth)?.sqrt(),
            "abs" => self.group(depth)?.abs(),
            "ln" => self.group(depth)?.ln(),
            "log" => self.group(depth)?.log10(),
            "sin" => self.group(depth)?.sin(),
            "cos" => self.group(depth)?.cos(),
            "tan" => self.group(depth)?.tan(),
            _ => bail!(crate::tr_format!("msg.0bc6f5001eb4ff96", name = name)),
        };
        finite(value)
    }

    fn number(&mut self) -> Result<f64> {
        let start = self.rest;
        let digits = |bytes: &[u8]| {
            bytes
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count()
        };
        let mut len = digits(start);
        if start.get(len) == Some(&b'.') {
            len += 1;
            len += digits(&start[len..]);
        }
        if len == 0 {
            bail!(crate::i18n::text("msg.3d49f745539a022c"));
        }
        if matches!(start.get(len), Some(b'e' | b'E')) {
            len += 1;
            if matches!(start.get(len), Some(b'+' | b'-')) {
                len += 1;
            }
            let count = digits(&start[len..]);
            if count == 0 {
                bail!(crate::i18n::text("msg.d7ed61df2b89f477"));
            }
            len += count;
        }
        self.rest = &start[len..];
        finite(
            std::str::from_utf8(&start[..len])?
                .parse()
                .context(crate::i18n::text("msg.88420520ff098065"))?,
        )
    }
}

fn finite(value: f64) -> Result<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        bail!(crate::i18n::text("msg.dd1adf71f92b3698"))
    }
}


