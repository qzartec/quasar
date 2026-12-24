use eframe::egui::{self, Modifiers, PointerButton, Pos2, Rect};
use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Mode};

#[derive(Default)]
pub struct Mouse {
    pressed: [bool; 3],
    previous_cell: Option<(u16, u16)>,
    wheel: [f32; 2],
}

#[derive(Clone, Copy)]
pub struct View {
    pub rect: Rect,
    pub cell: egui::Vec2,
    pub rows: u16,
    pub cols: u16,
    pub hovered: bool,
}

impl View {
    pub fn cell_at(&self, pos: Pos2) -> Option<(u16, u16)> {
        if self.rows == 0 || self.cols == 0 || !self.rect.contains(pos) {
            return None;
        }
        let col = (((pos.x - self.rect.left()) / self.cell.x).max(0.0) as u16).min(self.cols - 1);
        let row = (((pos.y - self.rect.top()) / self.cell.y).max(0.0) as u16).min(self.rows - 1);
        Some((row, col))
    }

    fn location(&self, pos: Pos2) -> (u16, u16) {
        let x = ((pos.x - self.rect.left()) / self.cell.x).max(0.0) as u16;
        let y = ((pos.y - self.rect.top()) / self.cell.y).max(0.0) as u16;
        (x.min(self.cols - 1) + 1, y.min(self.rows - 1) + 1)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HoveredLink {
    pub row: u16,
    pub link: crate::terminal_links::DetectedLink,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseClipboardAction {
    OpenContextMenu,
    CopySelection,
    RequestPaste,
}

pub fn mouse_paste_action(
    mode: crate::paste_guard::MousePasteMode,
    button: PointerButton,
    has_selection: bool,
) -> Option<MouseClipboardAction> {
    use crate::paste_guard::MousePasteMode;
    match (mode, button) {
        (MousePasteMode::ContextMenu, PointerButton::Secondary) => {
            Some(MouseClipboardAction::OpenContextMenu)
        }
        (MousePasteMode::MiddleClick, PointerButton::Middle) => {
            Some(MouseClipboardAction::RequestPaste)
        }
        (MousePasteMode::MiddleClick, PointerButton::Secondary) => {
            Some(MouseClipboardAction::OpenContextMenu)
        }
        (MousePasteMode::RightClick, PointerButton::Secondary) => Some(if has_selection {
            MouseClipboardAction::CopySelection
        } else {
            MouseClipboardAction::RequestPaste
        }),
        _ => None,
    }
}

pub fn hover_link(
    ctx: &egui::Context,
    view: &View,
    screen: &vt100::Screen,
    bidi: Option<&crate::terminal_bidi::Layout>,
) -> Option<HoveredLink> {
    if !view.hovered {
        return None;
    }
    let (ctrl_only, pos) = ctx.input(|input| {
        let ctrl_only = input.modifiers.ctrl && !input.modifiers.alt && !input.modifiers.mac_cmd;
        (ctrl_only, input.pointer.hover_pos())
    });
    if !ctrl_only {
        return None;
    }
    let (row, visual_col) = view.cell_at(pos?)?;
    let logical_col = bidi.map_or(visual_col, |layout| layout.logical(row, visual_col));
    let link = crate::terminal_links::link_at_cell(screen, row, logical_col, view.cols)?;
    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    Some(HoveredLink { row, link })
}

pub fn ctrl_clicked_link(
    response: &egui::Response,
    view: &View,
    screen: &vt100::Screen,
    modifiers: Modifiers,
    bidi: Option<&crate::terminal_bidi::Layout>,
) -> Option<HoveredLink> {
    if !modifiers.ctrl
        || modifiers.alt
        || modifiers.mac_cmd
        || !response.clicked_by(PointerButton::Primary)
    {
        return None;
    }
    let pos = response.interact_pointer_pos()?;
    let (row, visual_col) = view.cell_at(pos)?;
    let logical_col = bidi.map_or(visual_col, |layout| layout.logical(row, visual_col));
    let link = crate::terminal_links::link_at_cell(screen, row, logical_col, view.cols)?;
    Some(HoveredLink { row, link })
}

impl Mouse {
    pub fn collect(
        &mut self,
        ctx: &egui::Context,
        view: View,
        mode: Mode,
        encoding: Encoding,
    ) -> Vec<u8> {
        if mode == Mode::None {
            *self = Self::default();
            return Vec::new();
        }
        let mut output = Vec::new();
        ctx.input(|input| {
            let mut pointer = input.pointer.hover_pos();
            for event in &input.events {
                match *event {
                    egui::Event::PointerMoved(position) => {
                        pointer = Some(position);
                        let held = self.pressed.iter().position(|&pressed| pressed);
                        let report = mode == Mode::AnyMotion
                            || (mode == Mode::ButtonMotion && held.is_some());
                        if view.hovered
                            && view.rect.contains(position)
                            && report
                            && !input.modifiers.shift
                        {
                            let point = view.location(position);
                            if self.previous_cell != Some(point) {
                                self.previous_cell = Some(point);
                                let button = held.unwrap_or(3) as u8;
                                encode(
                                    &mut output,
                                    encoding,
                                    button + 32,
                                    point,
                                    input.modifiers,
                                    false,
                                );
                            }
                        } else if held.is_none() {
                            self.previous_cell = None;
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers,
                    } => {
                        pointer = Some(pos);
                        if button == PointerButton::Secondary {
                            continue;
                        }
                        let Some(button) = button_code(button) else {
                            continue;
                        };
                        let point = view.location(pos);
                        if pressed && view.hovered && view.rect.contains(pos) && !modifiers.shift {
                            if encode(&mut output, encoding, button, point, modifiers, false) {
                                self.pressed[button as usize] = true;
                                self.previous_cell = Some(point);
                            }
                        } else if !pressed && self.pressed[button as usize] {
                            self.pressed[button as usize] = false;
                            if mode != Mode::Press
                                && !encode(&mut output, encoding, button, point, modifiers, true)
                            {
                                if let Some(last) = self.previous_cell {
                                    encode(&mut output, encoding, button, last, modifiers, true);
                                }
                            }
                        }
                    }
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers, ..
                    } if view.hovered && !modifiers.shift => {
                        let Some(position) =
                            pointer.filter(|&position| view.rect.contains(position))
                        else {
                            continue;
                        };
                        let point = view.location(position);
                        let multiplier = match unit {
                            egui::MouseWheelUnit::Point => 1.0 / 32.0,
                            egui::MouseWheelUnit::Line => 1.0,
                            egui::MouseWheelUnit::Page => 3.0,
                        };
                        for (axis, amount) in [delta.y, delta.x].into_iter().enumerate() {
                            if !amount.is_finite() {
                                continue;
                            }
                            self.wheel[axis] =
                                (self.wheel[axis] + amount * multiplier).clamp(-12.0, 12.0);
                            let steps = self.wheel[axis].trunc() as i32;
                            self.wheel[axis] -= steps as f32;
                            let button = 64 + axis as u8 * 2 + (steps < 0) as u8;
                            for _ in 0..steps.unsigned_abs() {
                                encode(&mut output, encoding, button, point, modifiers, false);
                            }
                        }
                    }
                    egui::Event::PointerGone => {
                        self.release_all(&mut output, mode, encoding);
                        pointer = None;
                        self.previous_cell = None;
                    }
                    _ => {}
                }
            }
        });
        output
    }

    pub fn release_all(&mut self, output: &mut Vec<u8>, mode: Mode, encoding: Encoding) {
        if mode != Mode::None && mode != Mode::Press {
            if let Some(point) = self.previous_cell {
                for (button, &pressed) in self.pressed.iter().enumerate() {
                    if pressed {
                        encode(output, encoding, button as u8, point, Modifiers::NONE, true);
                    }
                }
            }
        }
        self.pressed = [false; 3];
        self.wheel = [0.0; 2];
    }
}

fn button_code(button: PointerButton) -> Option<u8> {
    match button {
        PointerButton::Primary => Some(0),
        PointerButton::Middle => Some(1),
        PointerButton::Secondary => Some(2),
        _ => None,
    }
}

fn encode(
    output: &mut Vec<u8>,
    encoding: Encoding,
    button: u8,
    (x, y): (u16, u16),
    modifiers: Modifiers,
    release: bool,
) -> bool {
    let bits =
        ((modifiers.shift as u8) * 4) | ((modifiers.alt as u8) * 8) | ((modifiers.ctrl as u8) * 16);
    if encoding == Encoding::Sgr {
        let suffix = if release { 'm' } else { 'M' };
        output.extend_from_slice(format!("\x1b[<{};{x};{y}{suffix}", button | bits).as_bytes());
        return true;
    }
    let code = (if release { 3 } else { button }) | bits;
    match encoding {
        Encoding::Default if x <= 223 && y <= 223 => {
            output.extend_from_slice(&[27, b'[', b'M', 32 + code, 32 + x as u8, 32 + y as u8]);
        }
        Encoding::Utf8 if x <= 2015 && y <= 2015 => {
            output.extend_from_slice(&[27, b'[', b'M', 32 + code]);
            for position in [x, y] {
                let mut bytes = [0; 4];
                let value =
                    char::from_u32(32 + u32::from(position)).expect("valid UTF-8 mouse coordinate");
                output.extend_from_slice(value.encode_utf8(&mut bytes).as_bytes());
            }
        }
        _ => return false,
    }
    true
}


