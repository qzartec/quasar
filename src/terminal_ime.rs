use eframe::egui::{self, pos2, vec2, Color32, Event, FontId, ImeEvent, Rect, Stroke};

#[derive(Default)]
pub struct Composition {
    preedit: String,
    active: bool,
}

impl Composition {
    pub fn is_composing(&self) -> bool {
        self.active
    }

    pub fn clear(&mut self) {
        self.preedit.clear();
        self.active = false;
    }

    pub fn events(&mut self, ctx: &egui::Context, focused: bool) -> Vec<Event> {
        if !focused {
            self.clear();
            return Vec::new();
        }
        let mut terminal = Vec::new();
        let mut committed = false;
        for event in ctx.input(|input| input.events.clone()) {
            match event {
                Event::Ime(ImeEvent::Enabled) => self.active = true,
                Event::Ime(ImeEvent::Preedit(text)) => {
                    self.preedit = text
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(256)
                        .collect();
                    self.active = !self.preedit.is_empty();
                }
                Event::Ime(ImeEvent::Commit(text)) => {
                    self.clear();
                    committed = true;
                    if !text.is_empty() && text != "\r" && text != "\n" {
                        terminal.push(Event::Text(text));
                    }
                }
                Event::Ime(ImeEvent::Disabled) => self.clear(),
                Event::Key { .. } | Event::Text(_) if self.active => {}
                Event::Key {
                    key: egui::Key::Enter | egui::Key::Escape,
                    ..
                } if committed => {}
                event => terminal.push(event),
            }
        }
        terminal
    }

    pub fn paint(
        &self,
        painter: &egui::Painter,
        terminal: Rect,
        cursor: Rect,
        font: FontId,
        accent: Color32,
    ) {
        if self.preedit.is_empty() {
            return;
        }
        let cursor = pos2(
            cursor.left().clamp(terminal.left(), terminal.right()),
            cursor.top().clamp(terminal.top(), terminal.bottom()),
        );
        let galley =
            painter.layout_no_wrap(self.preedit.clone(), font, Color32::from_rgb(232, 242, 250));
        let size = galley.size() + vec2(12.0, 6.0);
        let start = pos2(
            cursor
                .x
                .min((terminal.right() - size.x).max(terminal.left())),
            cursor
                .y
                .min((terminal.bottom() - size.y).max(terminal.top())),
        );
        let rect = Rect::from_min_size(start, size);
        painter.rect_filled(rect, 3.0, Color32::from_rgb(27, 45, 65));
        painter.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.5_f32, accent),
        );
        painter.galley(
            start + vec2(6.0, 3.0),
            galley,
            Color32::from_rgb(232, 242, 250),
        );
    }
}


