use eframe::egui;
use std::collections::{BTreeSet, VecDeque};

const WINDOW_TITLE: &str = "msg.0c047ad553357460";
const MAX_VISIBLE_TOASTS_PER_FRAME: usize = 3;

fn redact_ftp_pass_line(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i + 5 <= bytes.len() {
        let boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if boundary
            && bytes[i..i + 4].eq_ignore_ascii_case(b"PASS")
            && bytes[i + 4] == b' '
        {
            let mut out = String::with_capacity(i + 15);
            out.push_str(&line[..i]);
            out.push_str("PASS [REDACTED]");
            return out;
        }
        i += 1;
    }
    line.to_owned()
}

fn scrub_message_text(text: &str) -> String {
    let mut scrubbed = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            scrubbed.push('\n');
        }
        scrubbed.push_str(&redact_ftp_pass_line(line));
    }
    crate::ai_security::redact_text(&scrubbed)
}

#[derive(Default)]
pub struct MessageLog {
    lines: VecDeque<(u64, String)>,
    next: u64,
    selected: BTreeSet<u64>,
    anchor: Option<u64>,
    visible: bool,
    pending: VecDeque<String>,
    toast_slot: u64,
}
impl MessageLog {
    
    pub fn push(&mut self, text: String) {
        let text = scrub_message_text(&text);
        if !text.trim().is_empty() {
            self.pending.push_back(text.clone());
            while self.pending.len() > 16 {
                self.pending.pop_front();
            }
        }
        for line in text.lines().filter(|s| !s.trim().is_empty()) {
            self.next += 1;
            self.lines.push_back((
                self.next,
                format!("[{}] {line}", chrono::Local::now().format("%H:%M:%S")),
            ));
        }
        while self.lines.len() > 2000 {
            if let Some((id, _)) = self.lines.pop_front() {
                self.selected.remove(&id);
            }
        }
    }
    pub fn notify(&mut self, ctx: &egui::Context) {
        let mut unique = VecDeque::with_capacity(MAX_VISIBLE_TOASTS_PER_FRAME);
        for message in self.pending.drain(..) {
            if unique.iter().any(|existing: &String| existing == &message) {
                continue;
            }
            if unique.len() == MAX_VISIBLE_TOASTS_PER_FRAME {
                unique.pop_front();
            }
            unique.push_back(message);
        }
        for message in unique {
            let slot = self.toast_slot % (MAX_VISIBLE_TOASTS_PER_FRAME as u64);
            self.toast_slot = self.toast_slot.wrapping_add(1);
            let source = egui::Id::unique(("message-log-event", slot));
            crate::ui_widgets::notify(ctx, source, "");
            crate::ui_widgets::notify(ctx, source, &message);
        }
    }
    fn select(&mut self, id: u64, modifiers: egui::Modifiers) {
        if modifiers.shift {
            let a = self.anchor.unwrap_or(id);
            if !modifiers.ctrl {
                self.selected.clear();
            }
            for (n, _) in &self.lines {
                if *n >= a.min(id) && *n <= a.max(id) {
                    self.selected.insert(*n);
                }
            }
        } else {
            if !modifiers.ctrl {
                self.selected.clear();
            }
            if !self.selected.insert(id) {
                self.selected.remove(&id);
            }
            self.anchor = Some(id);
        }
    }
    fn copied(&self) -> String {
        self.lines
            .iter()
            .filter(|(id, _)| self.selected.contains(id))
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn footer(&mut self, ui: &mut egui::Ui) -> egui::Response {
        let response = ui
            .button(crate::i18n::text("msg.97c459a6bb7c9174"))
            .on_hover_text(crate::i18n::text("msg.f5e3709cc39766a5"));
        if response.clicked() {
            self.visible = true;
            crate::ui_dialogs::Window::new(WINDOW_TITLE).focus_existing(ui.ctx());
        }
        if !self.lines.is_empty() {
            response.context_menu(|ui| {
                crate::ui_widgets::configure_singleline_menu(ui);
                for (_, line) in self.lines.iter().rev().take(3) {
                    if ui
                        .add(egui::Button::new(line.as_str()).truncate())
                        .on_hover_text(format!(
                            "{}\n{line}",
                            crate::i18n::text("msg.1399431d76a69e6f")
                        ))
                        .clicked()
                    {
                        ui.ctx().copy_text(line.clone());
                        ui.close();
                    }
                }
            });
        }
        response
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.visible {
            return;
        }
        let mut open = self.visible;
        crate::ui_dialogs::Window::new(WINDOW_TITLE)
            .open(&mut open)
            .default_size([860., 560.])
            .show(ctx, |ui| {
                ui.label(crate::i18n::text("msg.4511b6f643e71193"));
                let select_all_label = crate::i18n::text("msg.694df0097fdefe5a");
                let copy_label = crate::i18n::text("msg.9cc2d80a1588c61b");
                if ui.input_mut(|input| {
                    input.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::A,
                    ))
                }) {
                    self.selected = self.lines.iter().map(|(id, _)| *id).collect();
                }
                crate::ui_widgets::right_actions(ui, |ui| {
                    if crate::ui_widgets::icon_button(
                        ui,
                        crate::ui_widgets::Icon::Copy,
                        &crate::ui_widgets::tooltip_with_shortcut(copy_label, "Ctrl+C"),
                        false,
                        !self.selected.is_empty(),
                    )
                    .clicked()
                    {
                        crate::ui_widgets::copy_text_with_toast(ui.ctx(), self.copied());
                    }
                    if ui
                        .button(select_all_label)
                        .on_hover_text(crate::ui_widgets::tooltip_with_shortcut(
                            select_all_label,
                            "Ctrl+A",
                        ))
                        .clicked()
                    {
                        self.selected = self.lines.iter().map(|(id, _)| *id).collect();
                    }
                });
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut clicked = None;
                        for (id, line) in &self.lines {
                            let row = ui.selectable_label(self.selected.contains(id), line);
                            row.context_menu(|ui| {
                                crate::ui_widgets::configure_singleline_menu(ui);
                                if ui
                                    .button(crate::i18n::text("msg.ac848ea8ff2381e6"))
                                    .clicked()
                                {
                                    crate::ui_widgets::copy_text_with_toast(
                                        ui.ctx(),
                                        line.clone(),
                                    );
                                    ui.close();
                                }
                            });
                            if row.clicked() {
                                clicked = Some(*id);
                            }
                        }
                        if let Some(id) = clicked {
                            self.select(id, ui.input(|i| i.modifiers));
                        }
                    });
                let copy_pressed = !self.selected.is_empty()
                    && ui.input_mut(|input| {
                        let shortcut = input.consume_shortcut(&egui::KeyboardShortcut::new(
                            egui::Modifiers::COMMAND,
                            egui::Key::C,
                        ));
                        let before = input.events.len();
                        input
                            .events
                            .retain(|event| !matches!(event, egui::Event::Copy));
                        shortcut || input.events.len() != before
                    });
                if copy_pressed {
                    crate::ui_widgets::copy_text_with_toast(ui.ctx(), self.copied());
                }
            });
        self.visible = open;
    }
}

