use std::time::{Duration, Instant};

pub struct Queries {
    parser: vte::Parser,
    state: State,
    window: Instant,
    replies: u8,
    previous_byte: Option<u8>,
    previous_cr_normalized: bool,
}

impl Default for Queries {
    fn default() -> Self {
        Self {
            parser: vte::Parser::new(),
            state: State::default(),
            window: Instant::now(),
            replies: 0,
            previous_byte: None,
            previous_cr_normalized: false,
        }
    }
}

#[derive(Clone, Copy)]
enum Query {
    Status,
    Cursor(bool),
    Primary,
    Secondary,
    TextSize,
    Enquiry,
    Newline(u8),
    RewriteModes,
    ClearHistory,
}

#[derive(Default)]
struct State {
    pending: Option<Query>,
    respond_enquiry: bool,
    respond: bool,
    normalize: bool,
    block_alternate: bool,
    replacement: Vec<u8>,
}

#[derive(Default)]
pub struct ScreenEvents {
    pub title: String,
    pub bell: bool,
    pub audible: bool,
}

impl vt100::Callbacks for ScreenEvents {
    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.bell = true;
        self.audible = true;
    }
    fn visual_bell(&mut self, _: &mut vt100::Screen) {
        self.bell = true;
    }
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }
}

pub type TerminalParser = vt100::Parser<ScreenEvents>;

impl vte::Perform for State {
    fn execute(&mut self, byte: u8) {
        if byte == 0x05 && self.respond && self.respond_enquiry {
            self.pending = Some(Query::Enquiry);
        } else if self.normalize && matches!(byte, b'\r' | b'\n') {
            self.pending = Some(Query::Newline(byte));
        }
    }
    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        let marker = intermediates.first().copied();
        if matches!(marker, None | Some(b'?'))
            && action == 'J'
            && params.iter().next().and_then(|part| part.first()) == Some(&3)
        {
            self.pending = Some(Query::ClearHistory);
            return;
        }
        if marker == Some(b'?') && matches!(action, 'h' | 'l') {
            let set = action == 'h';
            let block_alternate = set && self.block_alternate;
            let blocked =
                |param: &[u16]| block_alternate && matches!(param, [47] | [1047] | [1049]);
            if params
                .iter()
                .any(|param| blocked(param) || matches!(param, [66]))
            {
                self.replacement.clear();
                for param in params.iter().filter(|param| !blocked(param)) {
                    if matches!(param, [66]) {
                        self.replacement
                            .extend_from_slice(if set { b"\x1b=" } else { b"\x1b>" });
                        continue;
                    }
                    self.replacement.extend_from_slice(b"\x1b[?");
                    for (index, value) in param.iter().enumerate() {
                        if index > 0 {
                            self.replacement.push(b':');
                        }
                        self.replacement
                            .extend_from_slice(value.to_string().as_bytes());
                    }
                    self.replacement.push(action as u8);
                }
                self.pending = Some(Query::RewriteModes);
            }
            return;
        }
        if ignore {
            return;
        }
        if !self.respond {
            return;
        }
        let mut values = params.iter();
        let value = match values.next() {
            None => 0,
            Some(&[value]) => value,
            _ => return,
        };
        if values.next().is_some() {
            return;
        }
        self.pending = match (intermediates, action, value) {
            (b"", 'n', 5) => Some(Query::Status),
            (b"", 'n', 6) => Some(Query::Cursor(false)),
            (b"?", 'n', 6) => Some(Query::Cursor(true)),
            (b"", 'c', 0) => Some(Query::Primary),
            (b">", 'c', 0) => Some(Query::Secondary),
            (b"", 't', 18) => Some(Query::TextSize),
            _ => None,
        };
    }

    fn terminated(&self) -> bool {
        self.pending.is_some()
    }
}

impl Queries {
    pub fn feed(
        &mut self,
        screen: &mut TerminalParser,
        mut bytes: &[u8],
        size: (u16, u16),
        answerback: &[u8],
        compatibility: &crate::terminal_compat::Compatibility,
    ) -> (Vec<u8>, bool) {
        let newlines = compatibility.newlines;
        if self.window.elapsed() >= Duration::from_secs(1) {
            self.window = Instant::now();
            self.replies = 0;
        }
        self.state.respond_enquiry = !answerback.is_empty();
        self.state.normalize = newlines.cr_before_lf || newlines.lf_after_cr;
        self.state.block_alternate = compatibility.block_alternate;
        let mut output = Vec::new();
        let mut history_cleared = false;
        while !bytes.is_empty() {
            self.state.respond = self.replies < 64;
            let count = self.parser.advance_until_terminated(&mut self.state, bytes);
            if count == 0 {
                break;
            }
            let (head, tail) = bytes.split_at(count);
            bytes = tail;
            let previous = head
                .len()
                .checked_sub(2)
                .map(|index| head[index])
                .or(self.previous_byte);
            let replaced_cr = head.len() == 1 && self.previous_cr_normalized;
            self.previous_byte = head.last().copied();
            self.previous_cr_normalized = false;
            let query = self.state.pending.take();
            if matches!(query, Some(Query::RewriteModes | Query::ClearHistory)) {
                screen.process(&head[..head.len() - 1]);
                screen.process(b"\x18");
                if matches!(query, Some(Query::RewriteModes)) {
                    screen.process(&self.state.replacement);
                } else if compatibility.allow_history_clear {
                    screen.screen_mut().clear_scrollback();
                    history_cleared = true;
                }
                continue;
            }
            if let Some(Query::Newline(byte)) = query {
                screen.process(&head[..head.len() - 1]);
                match byte {
                    b'\r' if newlines.lf_after_cr => {
                        screen.process(b"\r\n");
                        self.previous_cr_normalized = true;
                    }
                    b'\n' if newlines.lf_after_cr && replaced_cr => {}
                    b'\n' if newlines.cr_before_lf && previous != Some(b'\r') => {
                        screen.process(b"\r\n")
                    }
                    byte => screen.process(&[byte]),
                }
                continue;
            }
            screen.process(head);
            let Some(query) = query else {
                continue;
            };
            self.replies += 1;
            match query {
                Query::Status => output.extend_from_slice(b"\x1b[0n"),
                Query::Primary => output.extend_from_slice(b"\x1b[?1;2c"),
                Query::Secondary => output.extend_from_slice(b"\x1b[>0;0;0c"),
                Query::TextSize => {
                    output.extend_from_slice(format!("\x1b[8;{};{}t", size.0, size.1).as_bytes())
                }
                Query::Enquiry => output.extend_from_slice(answerback),
                Query::Newline(_) | Query::RewriteModes | Query::ClearHistory => unreachable!(),
                Query::Cursor(private) => {
                    let (row, column) = screen.screen().cursor_position();
                    let row = if screen.screen().origin_mode() {
                        row.saturating_sub(screen.screen().scroll_top())
                    } else {
                        row
                    } + 1;
                    let column = column.min(size.1.saturating_sub(1)) + 1;
                    let marker = if private { "?" } else { "" };
                    output.extend_from_slice(format!("\x1b[{marker}{row};{column}R").as_bytes());
                }
            }
        }
        (output, history_cleared)
    }
}


