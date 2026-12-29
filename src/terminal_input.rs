use eframe::egui::{self, Key, Modifiers};

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Bytes(Vec<u8>),
    Key(Key, Modifiers),
    Keypad(String),
    Paste(String),
    Copy,
    RequestPaste,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn take_font_zoom(events: &mut Vec<egui::Event>) -> f32 {
    take_font_zoom_for(events, true, true)
}

pub(crate) fn take_font_zoom_for(events: &mut Vec<egui::Event>, keys: bool, wheel: bool) -> f32 {
    take_font_zoom_with_reset_for(events, keys, wheel).0
}

pub(crate) use crate::ui_widgets::take_font_zoom_with_reset_for;



#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptJump {
    Prev,
    Next,
}

pub fn prompt_jump_shortcut(key: Key, modifiers: Modifiers) -> Option<PromptJump> {
    if !(modifiers.ctrl || modifiers.command)
        || !modifiers.shift
        || modifiers.alt
        || modifiers.mac_cmd
    {
        return None;
    }
    match key {
        Key::PageUp => Some(PromptJump::Prev),
        Key::PageDown => Some(PromptJump::Next),
        _ => None,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn tab_cycle_shortcut(key: Key, modifiers: Modifiers) -> Option<isize> {
    if !(modifiers.ctrl || modifiers.command) || modifiers.alt || modifiers.mac_cmd {
        return None;
    }
    if modifiers.shift {
        match key {
            Key::Tab => Some(-1),
            _ => None,
        }
    } else {
        match key {
            Key::PageUp => Some(-1),
            Key::PageDown | Key::Tab => Some(1),
            _ => None,
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn take_prompt_jump(events: &mut Vec<egui::Event>) -> Option<PromptJump> {
    let mut found = None;
    events.retain(|event| {
        if found.is_none() {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                if let Some(jump) = prompt_jump_shortcut(*key, *modifiers) {
                    found = Some(jump);
                    return false;
                }
            }
        }
        true
    });
    found
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn take_tab_cycle(events: &mut Vec<egui::Event>) -> Option<isize> {
    let mut found = None;
    events.retain(|event| {
        if found.is_none() {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                if let Some(delta) = tab_cycle_shortcut(*key, *modifiers) {
                    found = Some(delta);
                    return false;
                }
            }
        }
        true
    });
    found
}

pub fn clipboard_shortcut(key: Key, modifiers: Modifiers, selected: bool) -> Option<Input> {
    if modifiers.alt || modifiers.mac_cmd {
        return None;
    }
    if modifiers.ctrl && modifiers.shift {
        return match key {
            Key::C if selected => Some(Input::Copy),
            Key::V => Some(Input::RequestPaste),
            _ => None,
        };
    }
    if modifiers.ctrl && !modifiers.shift {
        return match key {
            Key::C | Key::Insert if selected => Some(Input::Copy),
            Key::V => Some(Input::RequestPaste),
            _ => None,
        };
    }
    if !modifiers.ctrl && modifiers.shift && key == Key::Insert {
        return Some(Input::RequestPaste);
    }
    None
}

fn explicit_clipboard_key(key: Key, modifiers: Modifiers) -> Option<Input> {
    if modifiers.alt || modifiers.mac_cmd {
        return None;
    }
    if modifiers.ctrl && modifiers.shift {
        return match key {
            Key::C => Some(Input::Copy),
            Key::V => Some(Input::RequestPaste),
            _ => None,
        };
    }
    if modifiers.ctrl && !modifiers.shift && key == Key::Insert {
        return Some(Input::Copy);
    }
    if !modifiers.ctrl && modifiers.shift && key == Key::Insert {
        return Some(Input::RequestPaste);
    }
    None
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn is_copy_key_event(event: &egui::Event) -> bool {
    match event {
        egui::Event::Copy => true,
        egui::Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } if !modifiers.alt => {
            if (modifiers.ctrl || modifiers.command)
                && (*key == Key::C || *physical_key == Some(Key::C))
            {
                return true;
            }
            modifiers.ctrl
                && !modifiers.shift
                && !modifiers.mac_cmd
                && (*key == Key::Insert || *physical_key == Some(Key::Insert))
        }
        _ => false,
    }
}

pub fn is_non_latin_letter(ch: char) -> bool {
    ch.is_alphabetic() && !ch.is_ascii_alphabetic()
}

fn is_ascii_letter_key(key: Key) -> bool {
    let name = key.name();
    name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic()
}

pub fn resolve_ctrl_key(
    key: Key,
    physical_key: Option<Key>,
    modifiers: Modifiers,
    logical_text: Option<&str>,
) -> Key {
    resolve_ctrl_key_with_layout(key, physical_key, modifiers, logical_text, false)
}

pub fn resolve_ctrl_key_with_layout(
    key: Key,
    physical_key: Option<Key>,
    modifiers: Modifiers,
    logical_text: Option<&str>,
    non_latin_layout: bool,
) -> Key {
    if modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd {
        if let Some(phys) = physical_key {
            if logical_text.is_some_and(|text| text.chars().any(is_non_latin_letter)) {
                return phys;
            }
            if phys == Key::Slash && matches!(key, Key::Period | Key::Comma) {
                return Key::Slash;
            }
            if non_latin_layout
                && !is_ascii_letter_key(key)
                && matches!(
                    phys,
                    Key::Slash
                        | Key::OpenBracket
                        | Key::CloseBracket
                        | Key::Backslash
                        | Key::Minus
                )
            {
                return phys;
            }
        }
    }
    key
}

#[allow(dead_code)]
pub fn encode_key_with_logical(
    key: Key,
    physical_key: Option<Key>,
    logical_text: Option<&str>,
    m: Modifiers,
    application_cursor: bool,
) -> Option<Vec<u8>> {
    let resolved = resolve_ctrl_key(key, physical_key, m, logical_text);
    encode_key(resolved, m, application_cursor)
}

#[cfg(all(windows, not(test)))]
fn os_keyboard_layout_is_non_latin() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetKeyboardLayout(id_thread: u32) -> isize;
    }
    // SAFETY: `GetKeyboardLayout(0)` queries the calling thread's active input locale identifier without dereferencing pointers.
    let hkl = unsafe { GetKeyboardLayout(0) } as usize;
    let primary_lang = (hkl & 0x3FF) as u16;
    matches!(
        primary_lang,
        0x01 | 0x02
            | 0x04
            | 0x08
            | 0x0D
            | 0x11
            | 0x12
            | 0x19
            | 0x1E
            | 0x22
            | 0x23
            | 0x2B
            | 0x2F
            | 0x37
            | 0x39..=0x4E
            | 0x50
    )
}

#[cfg(any(not(windows), test))]
fn os_keyboard_layout_is_non_latin() -> bool {
    false
}


pub fn events_with_explicit_paste(
    events: &[egui::Event],
    current: Modifiers,
    explicit_paste: bool,
) -> Vec<Input> {
    events_with_explicit_paste_and_layout(
        events,
        current,
        explicit_paste,
        os_keyboard_layout_is_non_latin(),
    )
}

pub fn events_with_explicit_paste_and_layout(
    events: &[egui::Event],
    current: Modifiers,
    explicit_paste: bool,
    non_latin_layout: bool,
) -> Vec<Input> {
    let mut result = Vec::new();
    let mut index = 0;
    while index < events.len() {
        match &events[index] {
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } => {
                if matches!(
                    *key,
                    Key::ShiftLeft
                        | Key::ShiftRight
                        | Key::ControlLeft
                        | Key::ControlRight
                        | Key::AltLeft
                        | Key::AltRight
                        | Key::SuperLeft
                        | Key::SuperRight
                ) {
                    index += 1;
                    continue;
                }
                let mut end = index + 1;
                while end < events.len() && matches!(events[end], egui::Event::Text(_)) {
                    end += 1;
                }
                let has_text = end > index + 1;
                let logical_text = if has_text {
                    events[index + 1..end].iter().find_map(|event| match event {
                        egui::Event::Text(text) if !text.is_empty() => Some(text.as_str()),
                        _ => None,
                    })
                } else {
                    None
                };
                let effective_key = resolve_ctrl_key_with_layout(
                    *key,
                    *physical_key,
                    *modifiers,
                    logical_text,
                    non_latin_layout,
                );
                let altgr = modifiers.ctrl
                    && modifiers.alt
                    && !modifiers.mac_cmd
                    && !is_special(effective_key)
                    && has_text
                    && events[index + 1..end].iter().all(|event| {
                        matches!(event, egui::Event::Text(text) if !text.is_empty() && text.chars().all(|ch| !ch.is_control()))
                    });
                if altgr {
                    for event in &events[index + 1..end] {
                        if let egui::Event::Text(text) = event {
                            result.push(Input::Bytes(text.as_bytes().to_vec()));
                        }
                    }
                } else if let Some(action) = explicit_clipboard_key(effective_key, *modifiers) {
                    result.push(action);
                } else if modifiers.ctrl || is_special(effective_key) || modifiers.alt && !has_text
                {
                    result.push(Input::Key(effective_key, *modifiers));
                } else if has_text {
                    for event in &events[index + 1..end] {
                        if let egui::Event::Text(text) = event {
                            push_text(&mut result, text, *modifiers);
                        }
                    }
                }
                index = end;
                continue;
            }
            egui::Event::Text(text) => push_text(&mut result, text, current),
            egui::Event::Copy if current.ctrl && !current.shift => {
                result.push(Input::Key(Key::C, current))
            }
            egui::Event::Cut if current.ctrl => result.push(Input::Key(Key::X, current)),
            egui::Event::Paste(_) if current.ctrl && !current.shift && !explicit_paste => {
                result.push(Input::Key(Key::V, current))
            }
            egui::Event::Copy => result.push(Input::Copy),
            egui::Event::Paste(text) => result.push(Input::Paste(text.clone())),
            _ => {}
        }
        index += 1;
    }
    result
}
fn push_text(output: &mut Vec<Input>, text: &str, modifiers: Modifiers) {
    if text == "\0P" {
        output.push(Input::RequestPaste);
    } else if crate::terminal_keypad::Key::physical_event(text).is_some() {
        output.push(Input::Keypad(text.into()));
    } else {
        let mut bytes = Vec::new();
        if modifiers.alt && !modifiers.ctrl {
            bytes.push(27);
        }
        bytes.extend_from_slice(text.as_bytes());
        output.push(Input::Bytes(bytes));
    }
}
fn is_special(key: Key) -> bool {
    matches!(
        key,
        Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End
            | Key::Insert
            | Key::Delete
            | Key::PageUp
            | Key::PageDown
            | Key::Enter
            | Key::Tab
            | Key::Backspace
            | Key::Escape
    ) || key
        .name()
        .strip_prefix('F')
        .is_some_and(|s| s.parse::<u8>().is_ok())
}
pub fn encode_key(key: Key, m: Modifiers, application_cursor: bool) -> Option<Vec<u8>> {
    if key == Key::C && m.ctrl && m.shift && !m.alt && !m.mac_cmd {
        return None;
    }
    if prompt_jump_shortcut(key, m).is_some() {
        return None;
    }
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl);
    let cursor = match key {
        Key::ArrowUp => Some('A'),
        Key::ArrowDown => Some('B'),
        Key::ArrowRight => Some('C'),
        Key::ArrowLeft => Some('D'),
        Key::Home => Some('H'),
        Key::End => Some('F'),
        _ => None,
    };
    if let Some(code) = cursor {
        return Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{code}").into_bytes()
        } else {
            vec![27, if application_cursor { b'O' } else { b'[' }, code as u8]
        });
    }
    let ss3 = match key {
        Key::F1 => Some('P'),
        Key::F2 => Some('Q'),
        Key::F3 => Some('R'),
        Key::F4 => Some('S'),
        _ => None,
    };
    if let Some(code) = ss3 {
        return Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{code}").into_bytes()
        } else {
            format!("\x1bO{code}").into_bytes()
        });
    }
    let tilde = match key {
        Key::Insert => Some(2),
        Key::Delete => Some(3),
        Key::PageUp => Some(5),
        Key::PageDown => Some(6),
        Key::F5 => Some(15),
        Key::F6 => Some(17),
        Key::F7 => Some(18),
        Key::F8 => Some(19),
        Key::F9 => Some(20),
        Key::F10 => Some(21),
        Key::F11 => Some(23),
        Key::F12 => Some(24),
        Key::F13 => Some(25),
        Key::F14 => Some(26),
        Key::F15 => Some(28),
        Key::F16 => Some(29),
        Key::F17 => Some(31),
        Key::F18 => Some(32),
        Key::F19 => Some(33),
        Key::F20 => Some(34),
        _ => None,
    };
    if let Some(code) = tilde {
        return Some(if modifier > 1 {
            format!("\x1b[{code};{modifier}~").into_bytes()
        } else {
            format!("\x1b[{code}~").into_bytes()
        });
    }
    let plain = match key {
        Key::Enter if m.ctrl => {
            return Some(format!("\x1b[27;{modifier};13~").into_bytes())
        }
        Key::Enter => Some(13),
        Key::Escape => Some(27),
        Key::Backspace => Some(if m.ctrl { 8 } else { 127 }),
        Key::Tab if m.shift && !m.ctrl && !m.alt => return Some(b"\x1b[Z".to_vec()),
        Key::Tab if m.ctrl || m.alt => return Some(format!("\x1b[27;{modifier};9~").into_bytes()),
        Key::Tab => Some(9),
        _ => None,
    };
    if let Some(byte) = plain {
        return Some(if m.alt { vec![27, byte] } else { vec![byte] });
    }
    let ch = printable(key, m.shift)?;
    if m.ctrl {
        let code = match ch {
            'a'..='z' => Some(ch as u8 - b'a' + 1),
            'A'..='Z' => Some(ch as u8 - b'A' + 1),
            '@' | ' ' | '2' => Some(0),
            '[' | '{' | '3' => Some(27),
            '\\' | '|' | '4' => Some(28),
            ']' | '}' | '5' => Some(29),
            '^' | '~' | '6' => Some(30),
            '_' | '-' | '7' | '/' => Some(31),
            '?' | '8' => Some(127),
            _ => None,
        };
        return Some(if let Some(code) = code {
            if m.alt {
                vec![27, code]
            } else {
                vec![code]
            }
        } else {
            format!("\x1b[27;{modifier};{}~", ch as u32).into_bytes()
        });
    }
    if m.alt {
        let mut bytes = vec![27];
        bytes.extend_from_slice(ch.to_string().as_bytes());
        Some(bytes)
    } else {
        None
    }
}
fn printable(key: Key, shift: bool) -> Option<char> {
    let name = key.name();
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic() {
        let c = name.chars().next()?;
        return Some(if shift {
            c.to_ascii_uppercase()
        } else {
            c.to_ascii_lowercase()
        });
    }
    Some(match key {
        Key::Space => ' ',
        Key::Num0 => {
            if shift {
                ')'
            } else {
                '0'
            }
        }
        Key::Num1 => {
            if shift {
                '!'
            } else {
                '1'
            }
        }
        Key::Num2 => {
            if shift {
                '@'
            } else {
                '2'
            }
        }
        Key::Num3 => {
            if shift {
                '#'
            } else {
                '3'
            }
        }
        Key::Num4 => {
            if shift {
                '$'
            } else {
                '4'
            }
        }
        Key::Num5 => {
            if shift {
                '%'
            } else {
                '5'
            }
        }
        Key::Num6 => {
            if shift {
                '^'
            } else {
                '6'
            }
        }
        Key::Num7 => {
            if shift {
                '&'
            } else {
                '7'
            }
        }
        Key::Num8 => {
            if shift {
                '*'
            } else {
                '8'
            }
        }
        Key::Num9 => {
            if shift {
                '('
            } else {
                '9'
            }
        }
        Key::Colon => ':',
        Key::Comma => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        Key::Backslash => {
            if shift {
                '|'
            } else {
                '\\'
            }
        }
        Key::Slash => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        Key::Pipe => '|',
        Key::Questionmark => '?',
        Key::OpenBracket => {
            if shift {
                '{'
            } else {
                '['
            }
        }
        Key::CloseBracket => {
            if shift {
                '}'
            } else {
                ']'
            }
        }
        Key::Backtick => {
            if shift {
                '~'
            } else {
                '`'
            }
        }
        Key::Minus => {
            if shift {
                '_'
            } else {
                '-'
            }
        }
        Key::Period => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        Key::Plus => '+',
        Key::Equals => {
            if shift {
                '+'
            } else {
                '='
            }
        }
        Key::Semicolon => {
            if shift {
                ':'
            } else {
                ';'
            }
        }
        Key::Quote => {
            if shift {
                '"'
            } else {
                '\''
            }
        }
        _ => return None,
    })
}












