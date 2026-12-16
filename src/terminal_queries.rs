use std::time::{Duration, Instant};

pub const WORK_MAX: u32 = 16_384;
pub const OSC52_MAX_BYTES: usize = 128 * 1024;
pub const MAX_PENDING_INLINE_EVENTS: usize = 64;
const MAX_INLINE_CALLBACK_BYTES: usize =
    crate::terminal_inline_images::MAX_IMAGE_PAYLOAD_BYTES * 4 / 3 + 4096;
const MAX_CSI_PARAM: u32 = 9999;
const MAX_CSI_BUF: usize = 256;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum CsiState {
    #[default]
    Ground,
    Esc,
    Utf8C2,
    Csi,
}

pub struct CsiLimiter {
    budget: u32,
    last_refill: Instant,
    state: CsiState,
    prefix: [u8; 2],
    prefix_len: u8,
    buf: Vec<u8>,
}

impl Default for CsiLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl CsiLimiter {
    pub fn new() -> Self {
        Self {
            budget: WORK_MAX,
            last_refill: Instant::now(),
            state: CsiState::Ground,
            prefix: [0; 2],
            prefix_len: 0,
            buf: Vec::new(),
        }
    }

    fn consume_budget(&mut self, cost: u32) -> bool {
        if self.budget < cost {
            self.budget = 0;
            return false;
        }
        self.budget -= cost;
        true
    }

    fn finish_csi(&mut self, final_byte: u8, screen_rows: u16, screen_cols: u16, out: &mut Vec<u8>) {
        let buf = self.buf.as_slice();
        let private = buf.first().copied().filter(|b| (0x3C..=0x3F).contains(b));
        let rest = if private.is_some() { &buf[1..] } else { buf };
        let split = rest
            .iter()
            .position(|b| (0x20..=0x2F).contains(b))
            .unwrap_or(rest.len());
        let param_bytes = &rest[..split];
        let intermediates = rest[split..].to_vec();
        if !param_bytes.iter().all(|b| (0x30..=0x3B).contains(b))
            || !intermediates.iter().all(|b| (0x20..=0x2F).contains(b))
        {
            out.push(0x18);
            return;
        }

        let standard = private.is_none() && intermediates.is_empty();
        let rows_limit = u32::from(screen_rows.max(1)).min(MAX_CSI_PARAM);
        let cols_limit = u32::from(screen_cols.max(1)).min(MAX_CSI_PARAM);
        let screen_size_limit = u32::from(screen_rows.max(1))
            .saturating_mul(u32::from(screen_cols.max(1)))
            .min(MAX_CSI_PARAM);

        let mut clamped_params = Vec::with_capacity(param_bytes.len());
        let mut first_param: Option<u32> = None;
        let mut param_index = 0usize;
        let mut sub_index = 0usize;
        let mut i = 0usize;
        while i < param_bytes.len() {
            let b = param_bytes[i];
            if b.is_ascii_digit() {
                let mut val = 0u32;
                while i < param_bytes.len() && param_bytes[i].is_ascii_digit() {
                    val = val
                        .saturating_mul(10)
                        .saturating_add(u32::from(param_bytes[i] - b'0'));
                    i += 1;
                }
                let max_val = if standard && param_index == 0 && sub_index == 0 {
                    match final_byte {
                        b'L' | b'M' | b'S' | b'T' => rows_limit,
                        b'I' | b'Z' => cols_limit,
                        b'b' => screen_size_limit,
                        _ => MAX_CSI_PARAM,
                    }
                } else {
                    MAX_CSI_PARAM
                };
                let clamped = val.min(max_val);
                if param_index == 0 && sub_index == 0 {
                    first_param = Some(clamped);
                }
                push_u32_ascii(&mut clamped_params, clamped);
            } else {
                clamped_params.push(b);
                if b == b';' {
                    param_index += 1;
                    sub_index = 0;
                } else if b == b':' {
                    sub_index += 1;
                }
                i += 1;
            }
        }

        if standard {
            let cost = match final_byte {
                b'L' | b'M' | b'S' | b'T' => {
                    let count = first_param.unwrap_or(1).max(1).min(rows_limit);
                    count.saturating_mul(u32::from(screen_cols.max(1)))
                }
                b'b' => first_param.unwrap_or(1).max(1).min(screen_size_limit),
                _ => 0,
            };
            if cost > 0 && !self.consume_budget(cost) {
                out.push(0x18);
                return;
            }
        }

        out.extend_from_slice(&self.prefix[..usize::from(self.prefix_len)]);
        if let Some(p) = private {
            out.push(p);
        }
        out.extend_from_slice(&clamped_params);
        out.extend_from_slice(&intermediates);
        out.push(final_byte);
    }

    pub fn filter(&mut self, input: &[u8], screen_rows: u16, screen_cols: u16, out: &mut Vec<u8>) {
        let now = Instant::now();
        let elapsed_ms = now
            .saturating_duration_since(self.last_refill)
            .as_millis()
            .min(u128::from(WORK_MAX)) as u32;
        if elapsed_ms > 0 {
            self.budget = self.budget.saturating_add(elapsed_ms).min(WORK_MAX);
            self.last_refill = now;
        }
        out.reserve(input.len());

        for &byte in input {
            self.budget = self.budget.saturating_add(1).min(WORK_MAX);
            match self.state {
                CsiState::Ground => match byte {
                    0x1B => self.state = CsiState::Esc,
                    0xC2 => self.state = CsiState::Utf8C2,
                    _ => out.push(byte),
                },
                CsiState::Utf8C2 => match byte {
                    0x9B => {
                        self.state = CsiState::Csi;
                        self.prefix = [0xC2, 0x9B];
                        self.prefix_len = 2;
                        self.buf.clear();
                    }
                    0x1B => {
                        out.push(0xC2);
                        self.state = CsiState::Esc;
                    }
                    0xC2 => {
                        out.push(0xC2);
                    }
                    _ => {
                        out.push(0xC2);
                        out.push(byte);
                        self.state = CsiState::Ground;
                    }
                },
                CsiState::Esc => match byte {
                    b'[' => {
                        self.state = CsiState::Csi;
                        self.prefix = [0x1B, b'['];
                        self.prefix_len = 2;
                        self.buf.clear();
                    }
                    b'c' => {
                        self.state = CsiState::Ground;
                        let cost = u32::from(screen_rows.max(1))
                            .saturating_mul(u32::from(screen_cols.max(1)));
                        if self.consume_budget(cost) {
                            out.push(0x1B);
                            out.push(b'c');
                        } else {
                            out.push(0x18);
                        }
                    }
                    0x1B => {
                        out.push(0x1B);
                    }
                    0xC2 => {
                        out.push(0x1B);
                        self.state = CsiState::Utf8C2;
                    }
                    _ => {
                        out.push(0x1B);
                        out.push(byte);
                        self.state = CsiState::Ground;
                    }
                },
                CsiState::Csi => match byte {
                    0x20..=0x3F => {
                        if self.buf.len() < MAX_CSI_BUF {
                            self.buf.push(byte);
                        } else {
                            self.buf.clear();
                            self.state = CsiState::Ground;
                            out.push(0x18);
                        }
                    }
                    0x40..=0x7E => {
                        self.finish_csi(byte, screen_rows, screen_cols, out);
                        self.buf.clear();
                        self.state = CsiState::Ground;
                    }
                    0x18 | 0x1A => {
                        self.buf.clear();
                        self.state = CsiState::Ground;
                        out.push(byte);
                    }
                    0x1B => {
                        self.buf.clear();
                        self.state = CsiState::Esc;
                        out.push(0x18);
                    }
                    0x00..=0x17 | 0x19 | 0x1C..=0x1F => {
                        out.push(byte);
                    }
                    _ => {
                        self.buf.clear();
                        self.state = CsiState::Ground;
                        out.push(0x18);
                        out.push(byte);
                    }
                },
            }
        }
    }
}

fn push_u32_ascii(out: &mut Vec<u8>, mut value: u32) {
    if value == 0 {
        out.push(b'0');
        return;
    }
    let mut digits = [0u8; 10];
    let mut len = 0usize;
    while value > 0 {
        digits[len] = b'0' + (value % 10) as u8;
        value /= 10;
        len += 1;
    }
    while len > 0 {
        len -= 1;
        out.push(digits[len]);
    }
}

pub struct Queries {
    parser: vte::Parser,
    state: State,
    csi_limiter: CsiLimiter,
    filtered: Vec<u8>,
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
            csi_limiter: CsiLimiter::new(),
            filtered: Vec::new(),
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Osc1337Event {
    pub payload: Vec<u8>,
    pub cursor_abs_row: usize,
    pub col: u16,
    pub alt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SixelDcsEvent {
    pub params: Vec<u16>,
    pub data: Vec<u8>,
    pub cursor_abs_row: usize,
    pub col: u16,
    pub alt: bool,
}

#[derive(Clone, Debug)]
struct ActiveSixelDcs {
    params: Vec<u16>,
    data: Vec<u8>,
    cursor_abs_row: usize,
    col: u16,
    alt: bool,
    aborted: bool,
}

#[derive(Default)]
pub struct ScreenEvents {
    pub title: String,
    pub bell: bool,
    pub audible: bool,
    pub osc52_clipboard: Option<Vec<u8>>,
    pub osc1337_events: Vec<Osc1337Event>,
    pub sixel_events: Vec<SixelDcsEvent>,
    pub alt_screen_exited: bool,
    active_sixel: Option<ActiveSixelDcs>,
}

impl ScreenEvents {
    #[allow(dead_code)]
    pub fn take_osc1337_events(&mut self) -> Vec<Osc1337Event> {
        std::mem::take(&mut self.osc1337_events)
    }

    #[allow(dead_code)]
    pub fn take_sixel_events(&mut self) -> Vec<SixelDcsEvent> {
        std::mem::take(&mut self.sixel_events)
    }

    #[allow(dead_code)]
    pub fn take_alt_screen_exited(&mut self) -> bool {
        std::mem::take(&mut self.alt_screen_exited)
    }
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
    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, _ty: &[u8], data: &[u8]) {
        if data.len() <= OSC52_MAX_BYTES {
            self.osc52_clipboard = Some(data.to_vec());
        }
    }
    fn paste_from_clipboard(&mut self, _: &mut vt100::Screen, _ty: &[u8]) {}
    fn osc1337(&mut self, screen: &mut vt100::Screen, payload: &[u8]) {
        if self.osc1337_events.len() >= MAX_PENDING_INLINE_EVENTS
            || payload.len() > MAX_INLINE_CALLBACK_BYTES
        {
            return;
        }
        let (_, col) = screen.cursor_position();
        self.osc1337_events.push(Osc1337Event {
            payload: payload.to_vec(),
            cursor_abs_row: screen.cursor_abs_row(),
            col,
            alt: screen.alternate_screen(),
        });
    }
    fn dcs_hook(
        &mut self,
        screen: &mut vt100::Screen,
        params: &[u16],
        intermediates: &[u8],
        action: char,
    ) {
        if action == 'q' && intermediates.is_empty() {
            let (_, col) = screen.cursor_position();
            self.active_sixel = Some(ActiveSixelDcs {
                params: params.to_vec(),
                data: Vec::new(),
                cursor_abs_row: screen.cursor_abs_row(),
                col,
                alt: screen.alternate_screen(),
                aborted: false,
            });
        } else {
            self.active_sixel = None;
        }
    }
    fn dcs_put(&mut self, _: &mut vt100::Screen, byte: u8) {
        if let Some(sixel) = &mut self.active_sixel {
            if sixel.aborted {
                return;
            }
            if sixel.data.len() >= crate::terminal_inline_images::MAX_IMAGE_PAYLOAD_BYTES {
                sixel.aborted = true;
                sixel.data.clear();
            } else {
                sixel.data.push(byte);
            }
        }
    }
    fn dcs_unhook(&mut self, _: &mut vt100::Screen) {
        let Some(sixel) = self.active_sixel.take() else {
            return;
        };
        if !sixel.aborted
            && !sixel.data.is_empty()
            && self.sixel_events.len() < MAX_PENDING_INLINE_EVENTS
        {
            self.sixel_events.push(SixelDcsEvent {
                params: sixel.params,
                data: sixel.data,
                cursor_abs_row: sixel.cursor_abs_row,
                col: sixel.col,
                alt: sixel.alt,
            });
        }
    }
    fn exit_alternate_screen(&mut self, _: &mut vt100::Screen) {
        self.alt_screen_exited = true;
        if self.active_sixel.as_ref().is_some_and(|s| s.alt) {
            self.active_sixel = None;
        }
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
        bytes: &[u8],
        size: (u16, u16),
        answerback: &[u8],
        compatibility: &crate::terminal_compat::Compatibility,
    ) -> (Vec<u8>, bool) {
        let mut filtered = std::mem::take(&mut self.filtered);
        filtered.clear();
        self.csi_limiter.filter(bytes, size.0, size.1, &mut filtered);
        let mut bytes = filtered.as_slice();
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
            let watch_enq = self.state.respond && self.state.respond_enquiry;
            let watch_nl = self.state.normalize;
            let step = if watch_nl || watch_enq {
                match bytes.iter().position(|&b| {
                    (watch_nl && matches!(b, b'\r' | b'\n')) || (watch_enq && b == 0x05)
                }) {
                    Some(idx) => &bytes[..=idx],
                    None => bytes,
                }
            } else {
                bytes
            };
            let count = self.parser.advance_until_terminated(&mut self.state, step);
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
        self.filtered = filtered;
        (output, history_cleared)
    }
}


