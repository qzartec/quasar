use super::State;
#[cfg(windows)]
use super::{is_printable_char, key_from_key_code, key_from_winit_key, remote_clipboard_focused};
use egui::ViewportId;
#[cfg(windows)]
use winit::event::ElementState;

/// Physical keyboard input reserved for a focused RDP session.
#[derive(Clone)]
pub enum RdpKeyInput {
    Scan { code: u16, pressed: bool },
    Pause,
    SecureAttention,
    ToggleFullscreen,
    RevealToolbar,
    Shortcut(u16),
    Text(String),
}

#[derive(Clone, Default)]
pub struct RdpKeyboardBatch {
    pub session: u64,
    pub events: Vec<RdpKeyInput>,
    pub overflowed: bool,
}

pub fn set_rdp_keyboard_capture(ctx: &egui::Context, session: Option<u64>) {
    let id = egui::Id::new(("batat-rdp-capture", ctx.viewport_id()));
    ctx.data_mut(|data| data.insert_temp(id, session));
}

pub fn take_rdp_keyboard_batch(ctx: &egui::Context) -> Option<RdpKeyboardBatch> {
    let id = egui::Id::new(("batat-rdp-keys", ctx.viewport_id()));
    ctx.data_mut(|data| data.remove_temp(id))
}

pub(super) fn rdp_keyboard_capture(ctx: &egui::Context, viewport: ViewportId) -> Option<u64> {
    if !cfg!(windows) {
        return None;
    }
    let id = egui::Id::new(("batat-rdp-capture", viewport));
    ctx.data_mut(|data| data.get_temp::<Option<u64>>(id).flatten())
}

#[cfg(windows)]
fn rdp_scan_code(key: winit::keyboard::PhysicalKey) -> Option<u16> {
    use winit::platform::scancode::PhysicalKeyExtScancode;
    match key.to_scancode()? {
        code @ 1..=0xff => Some(code as u16),
        code @ 0xe001..=0xe0ff => Some(0x100 | (code as u16 & 0xff)),
        _ => None,
    }
}

impl State {
    pub(super) fn push_rdp_key(&mut self, session: u64, event: RdpKeyInput) {
        if self.rdp_keyboard.session != session {
            self.rdp_keyboard = RdpKeyboardBatch {
                session,
                ..Default::default()
            };
        }
        if self.rdp_keyboard.events.len() >= 64 {
            self.rdp_keyboard.events.clear();
            self.rdp_keyboard.overflowed = true;
        }
        if !self.rdp_keyboard.overflowed {
            self.rdp_keyboard.events.push(event);
        }
    }

    #[cfg(windows)]
    pub(super) fn on_rdp_keyboard_input(&mut self, session: u64, event: &winit::event::KeyEvent) {
        self.route_rdp_key(
            session,
            event.physical_key,
            &event.logical_key,
            event.state == ElementState::Pressed,
            event.repeat,
            event.text.as_deref(),
        );
    }

    #[cfg(windows)]
    fn route_rdp_key(
        &mut self,
        session: u64,
        physical: winit::keyboard::PhysicalKey,
        logical_key: &winit::keyboard::Key,
        pressed: bool,
        repeat: bool,
        text: Option<&str>,
    ) {
        use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
        if pressed && (self.rdp_composing || *logical_key == Key::Named(NamedKey::Process)) {
            return;
        }
        let modifiers = self.egui_input.modifiers;
        let logical = key_from_winit_key(logical_key).or_else(|| match physical {
            PhysicalKey::Code(code) => key_from_key_code(code),
            _ => None,
        });
        if physical == PhysicalKey::Code(KeyCode::AltRight) {
            self.rdp_right_alt = pressed;
        }
        let altgr = self.rdp_right_alt && modifiers.alt;
        let plain_command =
            modifiers.ctrl && !modifiers.alt && !modifiers.shift && !modifiers.mac_cmd;
        let paste = logical == Some(egui::Key::Paste)
            || (plain_command && logical == Some(egui::Key::V))
            || (modifiers.shift
                && !modifiers.ctrl
                && !modifiers.alt
                && logical == Some(egui::Key::Insert));
        let input =
            if paste && !altgr && !remote_clipboard_focused(&self.egui_ctx, self.viewport_id) {
                if !pressed || repeat {
                    return;
                }
                self.clipboard_text().map(RdpKeyInput::Text)
            } else if modifiers.ctrl
                && modifiers.alt
                && !modifiers.shift
                && !altgr
                && physical == PhysicalKey::Code(KeyCode::End)
            {
                (pressed && !repeat).then_some(RdpKeyInput::SecureAttention)
            } else if modifiers.ctrl
                && modifiers.alt
                && !modifiers.shift
                && !altgr
                && (physical == PhysicalKey::Code(KeyCode::Pause)
                    || matches!(logical_key, Key::Named(NamedKey::Pause | NamedKey::Cancel)))
            {
                (pressed && !repeat).then_some(RdpKeyInput::ToggleFullscreen)
            } else if modifiers.ctrl
                && modifiers.alt
                && !modifiers.shift
                && !altgr
                && (physical == PhysicalKey::Code(KeyCode::Home)
                    || *logical_key == Key::Named(NamedKey::Home))
            {
                (pressed && !repeat).then_some(RdpKeyInput::RevealToolbar)
            } else if physical == PhysicalKey::Code(KeyCode::Pause) {
                (pressed && !repeat).then_some(RdpKeyInput::Pause)
            } else if let Some(key) = logical
                .filter(|key| matches!(key, egui::Key::Copy | egui::Key::Cut | egui::Key::Paste))
            {
                (pressed && !repeat).then_some(RdpKeyInput::Shortcut(match key {
                    egui::Key::Copy => 0x2e,
                    egui::Key::Cut => 0x2d,
                    _ => 0x2f,
                }))
            } else if let Some(code) = rdp_scan_code(physical) {
                (!matches!(code, 0x15b | 0x15c) && !(code == 0x0f && modifiers.alt && !altgr))
                    .then_some(RdpKeyInput::Scan { code, pressed })
            } else if pressed {
                text.filter(|text| text.chars().all(is_printable_char))
                    .map(|text| RdpKeyInput::Text(text.to_owned()))
            } else {
                None
            };
        if let Some(input) = input {
            self.push_rdp_key(session, input);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::Arc;

    use egui::Modifiers;
    use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

    use super::*;
    use crate::{clipboard, set_remote_clipboard_capture};

    struct VaultOverlay;

    impl clipboard::ClipboardOverlay for VaultOverlay {
        fn paste(&self) -> Option<String> {
            Some("vault-fixture".to_owned())
        }

        fn revoke(&self) {}
    }

    #[test]
    fn rdp_paste_prefers_vault_overlay_for_both_shortcuts_without_cliprdr() {
        for (modifiers, code, key) in [
            (Modifiers::CTRL, KeyCode::KeyV, Key::Character("v".into())),
            (
                Modifiers::SHIFT,
                KeyCode::Insert,
                Key::Named(NamedKey::Insert),
            ),
        ] {
            let ctx = egui::Context::default();
            let mut state = State::new_with_clipboard(
                ctx.clone(),
                ViewportId::ROOT,
                clipboard::Clipboard::for_test("old-clipboard-fixture"),
                None,
                None,
                None,
            );
            state.egui_input.modifiers = modifiers;
            let physical = PhysicalKey::Code(code);
            set_remote_clipboard_capture(&ctx, false);
            state.route_rdp_key(7, physical, &key, true, false, None);
            clipboard::set_overlay(&ctx, Arc::new(VaultOverlay));
            state.route_rdp_key(7, physical, &key, true, false, None);
            state.route_rdp_key(7, physical, &key, true, true, None);
            state.route_rdp_key(7, physical, &key, false, false, None);
            assert!(matches!(
                state.rdp_keyboard.events.as_slice(),
                [RdpKeyInput::Text(old), RdpKeyInput::Text(vault)]
                    if old == "old-clipboard-fixture" && vault == "vault-fixture"
            ));
            assert_eq!(state.rdp_keyboard.session, 7);

            set_remote_clipboard_capture(&ctx, true);
            state.route_rdp_key(7, physical, &key, true, false, None);
            assert!(matches!(
                state.rdp_keyboard.events.last(),
                Some(RdpKeyInput::Scan { pressed: true, .. })
            ));
        }
    }

    #[test]
    fn rdp_ctrl_alt_break_and_home_emit_host_actions_without_breaking_plain_pause_or_home() {
        let ctx = egui::Context::default();
        let mut state = State::new_with_clipboard(
            ctx,
            ViewportId::ROOT,
            clipboard::Clipboard::for_test(""),
            None,
            None,
            None,
        );
        let ctrl_alt = Modifiers {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        state.egui_input.modifiers = ctrl_alt;
        state.route_rdp_key(
            9,
            PhysicalKey::Code(KeyCode::Pause),
            &Key::Named(NamedKey::Pause),
            true,
            false,
            None,
        );
        state.route_rdp_key(
            9,
            PhysicalKey::Code(KeyCode::Pause),
            &Key::Named(NamedKey::Cancel),
            true,
            true,
            None,
        );
        state.route_rdp_key(
            9,
            PhysicalKey::Code(KeyCode::Home),
            &Key::Named(NamedKey::Home),
            true,
            false,
            None,
        );
        state.egui_input.modifiers = Modifiers::NONE;
        state.route_rdp_key(
            9,
            PhysicalKey::Code(KeyCode::Pause),
            &Key::Named(NamedKey::Pause),
            true,
            false,
            None,
        );
        state.route_rdp_key(
            9,
            PhysicalKey::Code(KeyCode::Home),
            &Key::Named(NamedKey::Home),
            true,
            false,
            None,
        );
        assert!(matches!(
            state.rdp_keyboard.events.as_slice(),
            [
                RdpKeyInput::ToggleFullscreen,
                RdpKeyInput::RevealToolbar,
                RdpKeyInput::Pause,
                RdpKeyInput::Scan { pressed: true, .. },
            ]
        ));
    }
}
