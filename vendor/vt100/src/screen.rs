use crate::term::BufWrite as _;
use alloc::{
    collections::{BTreeMap, VecDeque},
    string::String,
    string::ToString as _,
    vec::Vec,
};
use unicode_width::UnicodeWidthChar as _;

const MAX_LINKS: usize = 4096;
const MAX_LINK_BYTES: usize = 1_048_576;
const MAX_LINK_URI_BYTES: usize = 8192;
const MAX_LINK_PARAM_ID_BYTES: usize = 256;

#[derive(Clone, Debug, Default)]
struct LinkEntry {
    param_id: String,
    uri: String,
}

#[derive(Clone, Debug)]
struct LinkTable {
    next_id: u32,
    entries: BTreeMap<u32, LinkEntry>,
    dedup: BTreeMap<(String, String), u32>,
    order: VecDeque<u32>,
    total_bytes: usize,
}

impl Default for LinkTable {
    fn default() -> Self {
        Self {
            next_id: 1,
            entries: BTreeMap::new(),
            dedup: BTreeMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
        }
    }
}

impl LinkTable {
    fn intern(&mut self, param_id: &str, uri: &str) -> Option<u32> {
        if uri.is_empty()
            || uri.len() > MAX_LINK_URI_BYTES
            || uri.chars().any(char::is_control)
        {
            return None;
        }
        let clean_param_id = if param_id.len() <= MAX_LINK_PARAM_ID_BYTES
            && !param_id.chars().any(char::is_control)
        {
            param_id
        } else {
            ""
        };
        let key = (String::from(clean_param_id), String::from(uri));
        if let Some(&existing) = self.dedup.get(&key) {
            if self.entries.contains_key(&existing) {
                return Some(existing);
            }
            self.dedup.remove(&key);
        }
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1)?;
        let entry_bytes = key.0.len().saturating_add(key.1.len());
        while !self.order.is_empty()
            && (self.entries.len() >= MAX_LINKS
                || self.total_bytes.saturating_add(entry_bytes) > MAX_LINK_BYTES)
        {
            if let Some(old_id) = self.order.pop_front() {
                if let Some(old) = self.entries.remove(&old_id) {
                    let old_bytes = old.param_id.len().saturating_add(old.uri.len());
                    self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
                    self.dedup.remove(&(old.param_id, old.uri));
                }
            }
        }
        self.entries.insert(
            id,
            LinkEntry {
                param_id: key.0.clone(),
                uri: key.1.clone(),
            },
        );
        self.dedup.insert(key, id);
        self.order.push_back(id);
        self.total_bytes = self.total_bytes.saturating_add(entry_bytes);
        Some(id)
    }

    fn get(&self, id: u32) -> Option<&str> {
        self.entries.get(&id).map(|entry| entry.uri.as_str())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum PromptPhase {
    #[default]
    None,
    Prompt,
    Command,
    Output,
    Done,
}

const MODE_APPLICATION_KEYPAD: u8 = 0b0000_0001;
const MODE_APPLICATION_CURSOR: u8 = 0b0000_0010;
const MODE_HIDE_CURSOR: u8 = 0b0000_0100;
const MODE_ALTERNATE_SCREEN: u8 = 0b0000_1000;
const MODE_BRACKETED_PASTE: u8 = 0b0001_0000;
const MODE_INSERT: u8 = 0b0010_0000;
const MODE_NO_AUTOWRAP: u8 = 0b0100_0000;
/// DEC private mode 2026: synchronized output (BSU/ESU).
pub const MODE_SYNC_OUTPUT: u8 = 0b1000_0000;
/// A resize may preserve the previous grid instead of losing content or cursor
/// state. Callers must use `actual` for transport and painting dimensions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResizeStatus {
    /// Last requested (rows, columns).
    pub requested: (u16, u16),
    /// Dimensions retained by both primary and alternate grids.
    pub actual: (u16, u16),
    /// True when a lossless representation at the request could not fit.
    pub refused: bool,
}

/// The xterm mouse handling mode currently in use.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Default)]
pub enum MouseProtocolMode {
    /// Mouse handling is disabled.
    #[default]
    None,

    /// Mouse button events should be reported on button press. Also known as
    /// X10 mouse mode.
    Press,

    /// Mouse button events should be reported on button press and release.
    /// Also known as VT200 mouse mode.
    PressRelease,

    // Highlight,
    /// Mouse button events should be reported on button press and release, as
    /// well as when the mouse moves between cells while a button is held
    /// down.
    ButtonMotion,

    /// Mouse button events should be reported on button press and release,
    /// and mouse motion events should be reported when the mouse moves
    /// between cells regardless of whether a button is held down or not.
    AnyMotion,
    // DecLocator,
}

/// The encoding to use for the enabled [`MouseProtocolMode`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Default)]
pub enum MouseProtocolEncoding {
    /// Default single-printable-byte encoding.
    #[default]
    Default,

    /// UTF-8-based encoding.
    Utf8,

    /// SGR-like encoding.
    Sgr,
    // Urxvt,
}

/// The cursor's visual style.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Default)]
pub enum CursorStyle {
    /// The cursor should match the terminal's default.
    #[default]
    Default,

    /// The cursor should be a blinking block.
    BlinkBlock,

    /// The cursor should be a steady block.
    SteadyBlock,

    /// The cursor should be a blinking underline.
    BlinkUnderline,

    /// The cursor should be a steady underline.
    SteadyUnderline,

    /// The cursor should be a blinking vertical bar.
    BlinkVerticalBar,

    /// The cursor should be a steady vertical bar.
    SteadyVerticalBar,
}

/// Terminal progress indicator state reported via `OSC 9;4;<st>;<pr>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProgressState {
    /// Progress indicator is hidden (`OSC 9;4;0`).
    #[default]
    Hidden,
    /// Normal progress bar with percentage clamped to `0..=100` (`OSC 9;4;1;<pr>`).
    Normal(u8),
    /// Error progress bar with percentage clamped to `0..=100` (`OSC 9;4;2;<pr>`).
    Error(u8),
    /// Indeterminate progress spinner/pulse (`OSC 9;4;3`).
    Indeterminate,
    /// Paused progress bar with percentage clamped to `0..=100` (`OSC 9;4;4;<pr>`).
    Paused(u8),
}

/// Represents the overall terminal state.
#[derive(Clone, Debug)]
pub struct Screen {
    grid: crate::grid::Grid,
    alternate_grid: crate::grid::Grid,

    attrs: crate::attrs::Attrs,
    saved_attrs: crate::attrs::Attrs,

    modes: u8,
    mouse_protocol_mode: MouseProtocolMode,
    mouse_protocol_encoding: MouseProtocolEncoding,
    cursor_style: CursorStyle,
    progress: ProgressState,

    last_char: Option<char>,
    no_autowrap_end: bool,

    links: LinkTable,
    active_link: Option<u32>,
    prompt_phase: PromptPhase,
    last_prompt_abs_row: Option<usize>,
}

impl Screen {
    pub(crate) fn new(size: crate::grid::Size, scrollback_capacity: usize) -> Self {
        let mut grid = crate::grid::Grid::new(
            size,
            crate::grid::Scrollback::Enabled {
                capacity: scrollback_capacity,
            },
        );
        grid.allocate_rows();
        Self {
            grid,
            alternate_grid: crate::grid::Grid::new(size, crate::grid::Scrollback::Disabled),

            attrs: crate::attrs::Attrs::default(),
            saved_attrs: crate::attrs::Attrs::default(),

            modes: 0,
            mouse_protocol_mode: MouseProtocolMode::default(),
            mouse_protocol_encoding: MouseProtocolEncoding::default(),
            cursor_style: CursorStyle::default(),
            progress: ProgressState::Hidden,

            last_char: None,
            no_autowrap_end: false,

            links: LinkTable::default(),
            active_link: None,
            prompt_phase: PromptPhase::None,
            last_prompt_abs_row: None,
        }
    }

    fn refresh_last_prompt_abs_row(&mut self) {
        if self.last_prompt_abs_row.is_none() {
            return;
        }
        let total = self.grid.all_rows_len();
        let scrollback_len = self.grid.scrollback_len();
        let min_stored = self.grid.history_position().saturating_sub(scrollback_len);
        self.last_prompt_abs_row = None;
        for idx in (0..total).rev() {
            if self
                .grid
                .row_by_stored_index(idx)
                .is_some_and(|row| row.prompt_mark().is_prompt_start())
            {
                self.last_prompt_abs_row = Some(min_stored.saturating_add(idx));
                break;
            }
        }
    }

    /// Incrementally compacts older scrollback rows into memory-efficient
    /// representations while keeping the most recent `keep_hot_recent`
    /// scrollback rows and any currently visible scrollback rows hot.
    ///
    /// Processes at most `max_rows_budget` non-empty hot scrollback rows per
    /// call and returns the number of rows compacted.
    pub fn compact_scrollback(&mut self, keep_hot_recent: usize, max_rows_budget: usize) -> usize {
        self.grid
            .compact_scrollback(keep_hot_recent, max_rows_budget)
    }

    /// Returns the current terminal progress indicator state reported via `OSC 9;4`.
    #[must_use]
    pub fn progress(&self) -> ProgressState {
        self.progress
    }

    /// Approximate heap memory in bytes currently allocated by this screen.
    #[must_use]
    pub fn allocated_bytes(&self) -> usize {
        let primary_rows = self.grid.all_rows_len();
        let mut total = primary_rows.saturating_mul(core::mem::size_of::<crate::row::Row>());
        for idx in 0..primary_rows {
            if let Some(row) = self.grid.row_by_stored_index(idx) {
                total = total.saturating_add(row.heap_allocated_bytes());
            }
        }
        for row in self.alternate_grid.drawing_rows() {
            total = total
                .saturating_add(core::mem::size_of::<crate::row::Row>())
                .saturating_add(row.heap_allocated_bytes());
        }
        total.saturating_add(self.links.total_bytes)
    }

    /// Resizes the screen **without calling** the [`on_scroll`] callback.
    ///
    /// This method behaves the same as [`Parser::set_size`] but does not call
    /// the [`on_scroll`] callback. If you want that, use [`Parser::set_size`].
    ///
    /// [`on_scroll`]: crate::Callbacks::on_scroll
    /// [`Parser::set_size`]: crate::Parser::set_size
    pub fn set_size(&mut self, rows: core::num::NonZeroU16, cols: core::num::NonZeroU16) {
        self.no_autowrap_end = false;
        self.grid.set_size(crate::grid::Size { rows, cols }, |_| {});
        self.alternate_grid.set_size(self.grid.size(), |_| {});
        self.refresh_last_prompt_abs_row();
    }

    /// Returns the current size of the terminal.
    ///
    /// The return value will be (rows, cols).
    #[must_use]
    pub fn size(&self) -> (core::num::NonZeroU16, core::num::NonZeroU16) {
        let size = self.grid().size();
        (size.rows, size.cols)
    }

    /// Compatibility alias: whether the last request was refused to preserve
    /// the actual grid. No destructive projection or backup is created.
    pub fn resize_reflow_fallback(&self) -> bool {
        self.grid.resize_reflow_fallback()
    }
    /// Requested and actual dimensions after lossless reflow or explicit refusal.
    pub fn resize_status(&self) -> ResizeStatus {
        let requested = self.grid.resize_request();
        let actual = self.grid.size();
        ResizeStatus {
            requested: (requested.rows(), requested.cols()),
            actual: (actual.rows(), actual.cols()),
            refused: self.grid.resize_reflow_fallback(),
        }
    }

    /// Returns the number of lines in the scrollback.
    #[must_use]
    pub fn scrollback_len(&self) -> usize {
        self.grid().scrollback_len()
    }

    /// Returns the maximum capacity of the scrollback.
    #[must_use]
    pub fn scrollback_capacity(&self) -> usize {
        self.grid().scrollback_capacity()
    }
    /// Sets primary history retention without resetting either grid, cursor,
    /// attributes, modes or the parser's partial input state. Reducing the
    /// bound evicts only the oldest retained history rows. Returns capacity change.
    pub fn set_scrollback_capacity(&mut self, capacity: usize) -> bool {
        self.grid.set_scrollback_capacity(capacity)
    }

    /// Scrolls to the given position in the scrollback.
    ///
    /// This position indicates the offset from the top of the screen, and
    /// should be `0` to put the normal screen in view.
    ///
    /// This affects the return values of methods called on the screen: for
    /// instance, `screen.cell(0, 0)` will return the top left corner of the
    /// screen after taking the scrollback offset into account.
    ///
    /// The value given will be clamped to the actual size of the scrollback.
    pub fn set_scrollback(&mut self, rows: usize) {
        self.grid_mut_raw().set_scrollback(rows);
    }

    /// Clears the scrollback history for the active screen and returns the
    /// scrollback position to the live viewport.
    ///
    /// This does not erase the visible screen contents, reset terminal
    /// modes, or call the `on_row` callback. To model a terminal action that
    /// clears both the visible display and scrollback history, process both
    /// `CSI 2 J` and `CSI 3 J`.
    pub fn clear_scrollback(&mut self) {
        self.grid_mut().erase_all_scrollback(|_| {});
        if !self.alternate_screen() {
            self.refresh_last_prompt_abs_row();
        }
    }

    /// Returns the current position in the scrollback.
    ///
    /// This position indicates the offset from the top of the screen, and is
    /// `0` when the normal screen is in view.
    #[must_use]
    pub fn scrollback(&self) -> usize {
        self.grid().scrollback()
    }

    /// Returns the text contents of the terminal.
    ///
    /// This will not include any formatting information, and will be in plain
    /// text format.
    #[must_use]
    pub fn contents(&self) -> String {
        let mut contents = String::new();
        self.write_contents(&mut contents);
        contents
    }

    fn write_contents(&self, contents: &mut String) {
        self.grid().write_contents(contents);
    }

    /// Returns the text contents of the terminal by row, restricted to the
    /// given subset of columns.
    ///
    /// This will not include any formatting information, and will be in plain
    /// text format.
    ///
    /// Newlines will not be included.
    pub fn rows(&self, start: u16, width: u16) -> impl Iterator<Item = String> + '_ {
        self.grid().visible_rows().map(move |row| {
            let mut contents = String::new();
            row.write_contents(&mut contents, start, width, false);
            contents
        })
    }

    /// Returns the text contents of the terminal logically between two cells.
    /// This will include the remainder of the starting row after `start_col`,
    /// followed by the entire contents of the rows between `start_row` and
    /// `end_row`, followed by the beginning of the `end_row` up until
    /// `end_col`. This is useful for things like determining the contents of
    /// a clipboard selection.
    #[must_use]
    pub fn contents_between(
        &self,
        start_row: u16,
        start_col: u16,
        end_row: u16,
        end_col: u16,
    ) -> String {
        let (_, cols) = self.size();
        let cols = cols.get();
        let start_col = start_col.min(cols);
        let end_col = end_col.min(cols);
        match start_row.cmp(&end_row) {
            core::cmp::Ordering::Less => {
                let mut contents = String::new();
                for (i, row) in self
                    .grid()
                    .visible_rows()
                    .enumerate()
                    .skip(usize::from(start_row))
                    .take(usize::from(end_row) - usize::from(start_row) + 1)
                {
                    if i == usize::from(start_row) {
                        row.write_contents(
                            &mut contents,
                            start_col,
                            cols.saturating_sub(start_col),
                            false,
                        );
                        if !row.wrapped() {
                            contents.push('\n');
                        }
                    } else if i == usize::from(end_row) {
                        row.write_contents(&mut contents, 0, end_col, false);
                    } else {
                        row.write_contents(&mut contents, 0, cols, false);
                        if !row.wrapped() {
                            contents.push('\n');
                        }
                    }
                }
                contents
            }
            core::cmp::Ordering::Equal => {
                if start_col < end_col {
                    self.rows(start_col, end_col.saturating_sub(start_col))
                        .nth(usize::from(start_row))
                        .unwrap_or_default()
                } else {
                    String::new()
                }
            }
            core::cmp::Ordering::Greater => String::new(),
        }
    }

    /// Return escape codes sufficient to reproduce the entire contents of the
    /// current terminal state. This is a convenience wrapper around
    /// [`contents_formatted`](Self::contents_formatted) and
    /// [`input_mode_formatted`](Self::input_mode_formatted).
    #[must_use]
    pub fn state_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_contents_formatted(&mut contents);
        self.write_input_mode_formatted(&mut contents);
        contents
    }

    /// Return escape codes sufficient to turn the terminal state of the
    /// screen `prev` into the current terminal state. This is a convenience
    /// wrapper around [`contents_diff`](Self::contents_diff) and
    /// [`input_mode_diff`](Self::input_mode_diff).
    #[must_use]
    pub fn state_diff(&self, prev: &Self) -> String {
        let mut contents = String::new();
        self.write_contents_diff(&mut contents, prev);
        self.write_input_mode_diff(&mut contents, prev);
        contents
    }

    /// Returns the formatted visible contents of the terminal.
    ///
    /// Formatting information will be included inline as terminal escape
    /// codes. The result will be suitable for feeding directly to a raw
    /// terminal parser, and will result in the same visual output.
    #[must_use]
    pub fn contents_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_contents_formatted(&mut contents);
        contents
    }

    fn write_contents_formatted(&self, contents: &mut String) {
        crate::term::HideCursor::new(self.hide_cursor()).write_buf(contents);
        let prev_attrs = self.grid().write_contents_formatted(contents);
        self.attrs.write_escape_code_diff(contents, &prev_attrs);
    }

    /// Returns the formatted visible contents of the terminal in a "basic"
    /// format.
    ///
    /// The contents will contain no escape sequences except SGR sequences,
    /// and no control characters except `'\n'`.
    ///
    /// A newline will be inserted after each row that does not wrap onto the
    /// next line, except the last. Trailing whitespace will not be trimmed
    /// from the string; a blank terminal *n* rows tall will result in a string
    /// with *n* - 1 newlines.
    ///
    /// Terminal attributes should be reset before and after displaying the
    /// returned string; it will not begin or end with a reset sequence.
    #[must_use]
    pub fn contents_formatted_basic(&self) -> String {
        let mut contents = String::new();
        // Writing to a `String` cannot fail.
        #[allow(clippy::missing_panics_doc)]
        self.write_contents_formatted_basic(
            &mut contents,
            crate::capture::BasicFormattedCaptureRange::Visible,
        )
        .unwrap();
        contents
    }

    /// Like [`Self::contents_formatted_basic`] but writes into the provided
    /// writer.
    ///
    /// For the `range` parameter, if you used the callback to write terminal
    /// data into this writer in a streaming fashion, pass
    /// [`BasicFormattedCaptureRange::Full`][full] with your existing
    /// [`BasicFormattedCaptureState`][state]. Otherwise, if you want the same
    /// result as [`Self::contents_formatted_basic`], pass
    /// [`BasicFormattedCaptureRange::Visible`][visible].
    ///
    /// [`on_scroll`]: crate::Callbacks::on_scroll
    /// [full]: crate::capture::BasicFormattedCaptureRange::Full
    /// [state]: crate::capture::BasicFormattedCaptureState
    /// [visible]: crate::capture::BasicFormattedCaptureRange::Visible
    ///
    /// # Errors
    ///
    /// If the writer returns an error, this method will forward that error.
    /// Otherwise, this method will not return any errors of its own.
    pub fn write_contents_formatted_basic(
        &self,
        writer: &mut impl alloc::fmt::Write,
        range: crate::capture::BasicFormattedCaptureRange<'_>,
    ) -> alloc::fmt::Result {
        self.grid().write_contents_formatted_basic(writer, range)
    }

    /// Returns the formatted visible contents of the terminal by row,
    /// restricted to the given subset of columns.
    ///
    /// Formatting information will be included inline as terminal escape
    /// codes. The result will be suitable for feeding directly to a raw
    /// terminal parser, and will result in the same visual output.
    ///
    /// You are responsible for positioning the cursor before printing each
    /// row, and the final cursor position after displaying each row is
    /// unspecified.
    // the unwraps in this method shouldn't be reachable
    #[allow(clippy::missing_panics_doc)]
    pub fn rows_formatted(&self, start: u16, width: u16) -> impl Iterator<Item = String> + '_ {
        let mut wrapping = false;
        self.grid().visible_rows().enumerate().map(move |(i, row)| {
            // number of rows in a grid is stored in a u16 (see Size), so
            // visible_rows can never return enough rows to overflow here
            let i = i.try_into().unwrap();
            let mut contents = String::new();
            row.write_contents_formatted(&mut contents, start, width, i, wrapping, None, None);
            if start == 0 && width == self.grid.size().cols() {
                wrapping = row.wrapped();
            }
            contents
        })
    }

    /// Returns a string containing escape sequences sufficient to turn the
    /// visible contents of the screen described by `prev` into the visible
    /// contents of the screen described by `self`.
    ///
    /// The result of rendering `prev.contents_formatted()` followed by
    /// `self.contents_diff(prev)` should be equivalent to the result of
    /// rendering `self.contents_formatted()`. This is primarily useful when
    /// you already have a terminal parser whose state is described by `prev`,
    /// since the diff will likely require less memory and cause less
    /// flickering than redrawing the entire screen contents.
    #[must_use]
    pub fn contents_diff(&self, prev: &Self) -> String {
        let mut contents = String::new();
        self.write_contents_diff(&mut contents, prev);
        contents
    }

    fn write_contents_diff(&self, contents: &mut String, prev: &Self) {
        if self.hide_cursor() != prev.hide_cursor() {
            crate::term::HideCursor::new(self.hide_cursor()).write_buf(contents);
        }
        let prev_attrs = self
            .grid()
            .write_contents_diff(contents, prev.grid(), prev.attrs);
        self.attrs.write_escape_code_diff(contents, &prev_attrs);
    }

    /// Returns a sequence of strings containing escape sequences sufficient to
    /// turn the visible contents of the subset of each row from `prev` (as
    /// described by `start` and `width`) into the visible contents of the
    /// corresponding row subset in `self`.
    ///
    /// You are responsible for positioning the cursor before printing each
    /// row, and the final cursor position after displaying each row is
    /// unspecified.
    // the unwraps in this method shouldn't be reachable
    #[allow(clippy::missing_panics_doc)]
    pub fn rows_diff<'a>(
        &'a self,
        prev: &'a Self,
        start: u16,
        width: u16,
    ) -> impl Iterator<Item = String> + 'a {
        self.grid()
            .visible_rows()
            .zip(prev.grid().visible_rows())
            .enumerate()
            .map(move |(i, (row, prev_row))| {
                // number of rows in a grid is stored in a u16 (see Size), so
                // visible_rows can never return enough rows to overflow here
                let i = i.try_into().unwrap();
                let mut contents = String::new();
                row.write_contents_diff(
                    &mut contents,
                    prev_row,
                    start,
                    width,
                    i,
                    false,
                    false,
                    crate::grid::Pos { row: i, col: start },
                    crate::attrs::Attrs::default(),
                );
                contents
            })
    }

    /// Returns terminal escape sequences sufficient to set the current
    /// terminal's input modes.
    ///
    /// Supported modes are:
    /// * application keypad
    /// * application cursor
    /// * bracketed paste
    /// * xterm mouse support
    #[must_use]
    pub fn input_mode_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_input_mode_formatted(&mut contents);
        contents
    }

    fn write_input_mode_formatted(&self, contents: &mut String) {
        crate::term::ApplicationKeypad::new(self.mode(MODE_APPLICATION_KEYPAD)).write_buf(contents);
        crate::term::ApplicationCursor::new(self.mode(MODE_APPLICATION_CURSOR)).write_buf(contents);
        crate::term::BracketedPaste::new(self.mode(MODE_BRACKETED_PASTE)).write_buf(contents);
        crate::term::MouseProtocolMode::new(self.mouse_protocol_mode, MouseProtocolMode::None)
            .write_buf(contents);
        crate::term::MouseProtocolEncoding::new(
            self.mouse_protocol_encoding,
            MouseProtocolEncoding::Default,
        )
        .write_buf(contents);
        crate::term::CursorStyle::new(self.cursor_style, CursorStyle::Default).write_buf(contents);
    }

    /// Returns terminal escape sequences sufficient to change the previous
    /// terminal's input modes to the input modes enabled in the current
    /// terminal.
    #[must_use]
    pub fn input_mode_diff(&self, prev: &Self) -> String {
        let mut contents = String::new();
        self.write_input_mode_diff(&mut contents, prev);
        contents
    }

    fn write_input_mode_diff(&self, contents: &mut String, prev: &Self) {
        if self.mode(MODE_APPLICATION_KEYPAD) != prev.mode(MODE_APPLICATION_KEYPAD) {
            crate::term::ApplicationKeypad::new(self.mode(MODE_APPLICATION_KEYPAD))
                .write_buf(contents);
        }
        if self.mode(MODE_APPLICATION_CURSOR) != prev.mode(MODE_APPLICATION_CURSOR) {
            crate::term::ApplicationCursor::new(self.mode(MODE_APPLICATION_CURSOR))
                .write_buf(contents);
        }
        if self.mode(MODE_BRACKETED_PASTE) != prev.mode(MODE_BRACKETED_PASTE) {
            crate::term::BracketedPaste::new(self.mode(MODE_BRACKETED_PASTE)).write_buf(contents);
        }
        crate::term::MouseProtocolMode::new(self.mouse_protocol_mode, prev.mouse_protocol_mode)
            .write_buf(contents);
        crate::term::MouseProtocolEncoding::new(
            self.mouse_protocol_encoding,
            prev.mouse_protocol_encoding,
        )
        .write_buf(contents);
        crate::term::CursorStyle::new(self.cursor_style, prev.cursor_style).write_buf(contents);
    }

    /// Returns terminal escape sequences sufficient to set the current
    /// terminal's drawing attributes.
    ///
    /// Supported drawing attributes are:
    /// * fgcolor
    /// * bgcolor
    /// * bold
    /// * dim
    /// * italic
    /// * underline
    /// * inverse
    ///
    /// This is not typically necessary, since
    /// [`contents_formatted`](Self::contents_formatted) will leave
    /// the current active drawing attributes in the correct state, but this
    /// can be useful in the case of drawing additional things on top of a
    /// terminal output, since you will need to restore the terminal state
    /// without the terminal contents necessarily being the same.
    #[must_use]
    pub fn attributes_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_attributes_formatted(&mut contents);
        contents
    }

    fn write_attributes_formatted(&self, contents: &mut String) {
        crate::term::ClearAttrs.write_buf(contents);
        self.attrs
            .write_escape_code_diff(contents, &crate::attrs::Attrs::default());
    }

    /// Returns the current cursor position of the terminal.
    ///
    /// The return value will be (row, col).
    #[must_use]
    pub fn cursor_position(&self) -> (u16, u16) {
        let pos = self.grid().pos();
        (pos.row, pos.col)
    }

    /// Returns terminal escape sequences sufficient to set the current
    /// cursor state of the terminal.
    ///
    /// This is not typically necessary, since
    /// [`contents_formatted`](Self::contents_formatted) will leave
    /// the cursor in the correct state, but this can be useful in the case of
    /// drawing additional things on top of a terminal output, since you will
    /// need to restore the terminal state without the terminal contents
    /// necessarily being the same.
    ///
    /// Note that the string returned by this function may alter the active
    /// drawing attributes, because it may require redrawing existing cells in
    /// order to position the cursor correctly (for instance, in the case
    /// where the cursor is past the end of a row). Therefore, you should
    /// ensure to reset the active drawing attributes if necessary after
    /// processing this data, for instance by using
    /// [`attributes_formatted`](Self::attributes_formatted).
    #[must_use]
    pub fn cursor_state_formatted(&self) -> String {
        let mut contents = String::new();
        self.write_cursor_state_formatted(&mut contents);
        contents
    }

    fn write_cursor_state_formatted(&self, contents: &mut String) {
        crate::term::HideCursor::new(self.hide_cursor()).write_buf(contents);
        self.grid()
            .write_cursor_position_formatted(contents, None, None);

        // we don't just call write_attributes_formatted here, because that
        // would still be confusing - consider the case where the user sets
        // their own unrelated drawing attributes (on a different parser
        // instance) and then calls cursor_state_formatted. just documenting
        // it and letting the user handle it on their own is more
        // straightforward.
    }

    /// Returns the [`Cell`](crate::Cell) object at the given location in the
    /// terminal, if it exists.
    #[must_use]
    pub fn cell(&self, row: u16, col: u16) -> Option<&crate::Cell> {
        self.grid().visible_cell(crate::grid::Pos { row, col })
    }

    /// Returns whether the text in row `row` should wrap to the next line.
    #[must_use]
    pub fn row_wrapped(&self, row: u16) -> bool {
        self.grid()
            .visible_row(row)
            .is_some_and(crate::row::Row::wrapped)
    }

    /// Returns whether the alternate screen is currently in use.
    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.mode(MODE_ALTERNATE_SCREEN)
    }

    /// Returns whether the terminal should be in application keypad mode.
    #[must_use]
    pub fn application_keypad(&self) -> bool {
        self.mode(MODE_APPLICATION_KEYPAD)
    }

    /// Returns whether the terminal should be in application cursor mode.
    #[must_use]
    pub fn application_cursor(&self) -> bool {
        self.mode(MODE_APPLICATION_CURSOR)
    }

    /// Clears application cursor mode (`DECCKM`).
    pub fn clear_application_cursor(&mut self) {
        self.clear_mode(MODE_APPLICATION_CURSOR);
    }

    /// Returns whether the terminal should be in hide cursor mode.
    #[must_use]
    pub fn hide_cursor(&self) -> bool {
        self.mode(MODE_HIDE_CURSOR)
    }

    /// Returns whether the terminal should be in bracketed paste mode.
    #[must_use]
    pub fn bracketed_paste(&self) -> bool {
        self.mode(MODE_BRACKETED_PASTE)
    }

    /// Returns whether synchronized output mode (DEC private mode 2026) is currently enabled.
    #[must_use]
    pub fn synchronized_output(&self) -> bool {
        self.mode(MODE_SYNC_OUTPUT)
    }

    /// Returns the currently active [`MouseProtocolMode`].
    #[must_use]
    pub fn mouse_protocol_mode(&self) -> MouseProtocolMode {
        self.mouse_protocol_mode
    }

    /// Returns the currently active [`MouseProtocolEncoding`].
    #[must_use]
    pub fn mouse_protocol_encoding(&self) -> MouseProtocolEncoding {
        self.mouse_protocol_encoding
    }

    /// Returns the currently active [`CursorStyle`].
    #[must_use]
    pub fn cursor_style(&self) -> CursorStyle {
        self.cursor_style
    }

    /// Returns the currently active foreground color.
    #[must_use]
    pub fn fgcolor(&self) -> crate::Color {
        self.attrs.fgcolor
    }

    /// Returns the currently active background color.
    #[must_use]
    pub fn bgcolor(&self) -> crate::Color {
        self.attrs.bgcolor
    }

    /// Returns whether newly drawn text should be rendered with the bold text
    /// attribute.
    #[must_use]
    pub fn bold(&self) -> bool {
        self.attrs.bold()
    }

    /// Returns whether newly drawn text should be rendered with the dim text
    /// attribute.
    #[must_use]
    pub fn dim(&self) -> bool {
        self.attrs.dim()
    }

    /// Returns whether newly drawn text should be rendered with the italic
    /// text attribute.
    #[must_use]
    pub fn italic(&self) -> bool {
        self.attrs.italic()
    }

    /// Returns whether newly drawn text should be rendered with the
    /// underlined text attribute.
    #[must_use]
    pub fn underline(&self) -> bool {
        self.attrs.underline()
    }

    /// Returns whether newly drawn text should be rendered with the inverse
    /// text attribute.
    #[must_use]
    pub fn inverse(&self) -> bool {
        self.attrs.inverse()
    }

    /// Row number of the first live row, including evicted scrollback.
    #[must_use]
    pub fn history_position(&self) -> usize {
        self.grid().history_position()
    }

    /// Returns the absolute row index of the cursor on the active grid.
    #[must_use]
    pub fn cursor_abs_row(&self) -> usize {
        self.grid().current_abs_row()
    }

    /// Returns whether origin mode (DECOM) is currently active on the current grid.
    #[must_use]
    pub fn origin_mode(&self) -> bool {
        self.grid().origin_mode()
    }

    /// Returns the 0-based top row of the active scrolling region on the current grid.
    #[must_use]
    pub fn scroll_top(&self) -> u16 {
        self.grid().scroll_top()
    }

    /// Returns the OSC 8 hyperlink URI at the given visible `(row, col)` cell,
    /// if a link is present and has not been evicted from the link table.
    #[must_use]
    pub fn link_at(&self, row: u16, col: u16) -> Option<&str> {
        let id = self.grid().visible_row(row)?.link_id_at(col)?;
        self.links.get(id)
    }

    /// Returns the OSC 8 hyperlink ID at the given visible `(row, col)` cell
    /// if that ID is still present in the link table.
    #[must_use]
    pub fn link_id_at(&self, row: u16, col: u16) -> Option<u32> {
        let id = self.grid().visible_row(row)?.link_id_at(col)?;
        self.links.get(id)?;
        Some(id)
    }

    /// Resolves an OSC 8 hyperlink ID to its URI if it has not been evicted.
    #[must_use]
    pub fn link_uri(&self, link_id: u32) -> Option<&str> {
        self.links.get(link_id)
    }

    /// Returns the OSC 8 hyperlink column spans on the given visible `row`.
    #[must_use]
    pub fn row_link_spans(&self, row: u16) -> &[crate::row::LinkSpan] {
        self.grid()
            .visible_row(row)
            .map_or(&[], crate::row::Row::link_spans)
    }

    /// Returns the OSC 133 semantic prompt marker for the given visible `row`.
    /// Always returns an empty marker when the alternate screen is active.
    #[must_use]
    pub fn prompt_mark(&self, row: u16) -> crate::row::PromptMark {
        if self.alternate_screen() {
            return crate::row::PromptMark::default();
        }
        self.grid()
            .visible_row(row)
            .map_or_else(crate::row::PromptMark::default, crate::row::Row::prompt_mark)
    }

    /// Scrolls the viewport backward to the previous `OSC 133;A` prompt above
    /// the current viewport top and returns its visible row index.
    pub fn jump_prev_prompt(&mut self) -> Option<u16> {
        if self.alternate_screen() {
            return None;
        }
        let scrollback_len = self.grid.scrollback_len();
        let current_offset = self.grid.scrollback();
        let view_top = scrollback_len.saturating_sub(current_offset);
        let mut target = None;
        for idx in (0..view_top).rev() {
            if self
                .grid
                .row_by_stored_index(idx)
                .is_some_and(|row| row.prompt_mark().is_prompt_start())
            {
                target = Some(idx);
                break;
            }
        }
        let target_idx = target?;
        let new_offset = scrollback_len.saturating_sub(target_idx);
        self.grid.set_scrollback(new_offset);
        let new_view_top = scrollback_len.saturating_sub(self.grid.scrollback());
        u16::try_from(target_idx.saturating_sub(new_view_top)).ok()
    }

    /// Scrolls the viewport forward to the next `OSC 133;A` prompt below the
    /// current viewport top and returns its visible row index.
    pub fn jump_next_prompt(&mut self) -> Option<u16> {
        if self.alternate_screen() {
            return None;
        }
        let scrollback_len = self.grid.scrollback_len();
        let current_offset = self.grid.scrollback();
        if current_offset == 0 {
            return None;
        }
        let view_top = scrollback_len.saturating_sub(current_offset);
        let total = self.grid.all_rows_len();
        let mut target = None;
        for idx in view_top.saturating_add(1)..total {
            if self
                .grid
                .row_by_stored_index(idx)
                .is_some_and(|row| row.prompt_mark().is_prompt_start())
            {
                target = Some(idx);
                break;
            }
        }
        let target_idx = target?;
        let new_offset = scrollback_len.saturating_sub(target_idx);
        if new_offset == current_offset {
            return None;
        }
        self.grid.set_scrollback(new_offset);
        let new_view_top = scrollback_len.saturating_sub(self.grid.scrollback());
        let visible_row = target_idx.saturating_sub(new_view_top);
        let max_row = usize::from(self.grid.size().rows().saturating_sub(1));
        u16::try_from(visible_row.min(max_row)).ok()
    }

    /// Returns the plain text output of the most recent command bounded by
    /// `OSC 133;C` and the following `OSC 133;A`, excluding prompt lines.
    #[must_use]
    pub fn last_command_output(&self) -> Option<String> {
        if self.alternate_screen() {
            return None;
        }
        let total = self.grid.all_rows_len();
        let mut out_start = None;
        for idx in (0..total).rev() {
            if self
                .grid
                .row_by_stored_index(idx)
                .is_some_and(|row| row.prompt_mark().is_output_start())
            {
                out_start = Some(idx);
                break;
            }
        }
        let mut start_idx = out_start?;
        let start_mark = self
            .grid
            .row_by_stored_index(start_idx)
            .map(crate::row::Row::prompt_mark)
            .unwrap_or_default();
        if start_mark.is_prompt_after_output() {
            return None;
        }
        if start_mark.is_prompt_start() {
            while start_idx < total
                && self
                    .grid
                    .row_by_stored_index(start_idx)
                    .is_some_and(crate::row::Row::wrapped)
            {
                start_idx += 1;
            }
            start_idx += 1;
        }
        let mut end_idx = total;
        for idx in start_idx..total {
            if self
                .grid
                .row_by_stored_index(idx)
                .is_some_and(|row| row.prompt_mark().is_prompt_start())
            {
                end_idx = idx;
                break;
            }
        }
        if end_idx == total
            && matches!(self.prompt_phase, PromptPhase::Prompt | PromptPhase::Command)
        {
            return None;
        }
        if start_idx >= end_idx {
            return None;
        }
        let cols = self.grid.size().cols();
        let mut contents = String::new();
        let mut wrapping = false;
        for idx in start_idx..end_idx {
            if let Some(row) = self.grid.row_by_stored_index(idx) {
                row.write_contents(&mut contents, 0, cols, wrapping);
                if !row.wrapped() {
                    contents.push('\n');
                }
                wrapping = row.wrapped();
            }
        }
        while contents.ends_with('\n') {
            contents.truncate(contents.len() - 1);
        }
        (!contents.is_empty()).then_some(contents)
    }

    /// Returns whether the stored row at `index` uses the compact `BandedAscii` tier.
    pub fn scrollback_row_is_banded_ascii(&self, index: usize) -> bool {
        self.grid()
            .row_by_stored_index(index)
            .is_some_and(|row| row.is_banded_ascii())
    }

    /// Returns whether the stored row at `index` uses the compact `Cold` tier.
    pub fn scrollback_row_is_cold(&self, index: usize) -> bool {
        self.grid()
            .row_by_stored_index(index)
            .is_some_and(|row| row.is_cold())
    }

    /// Returns the total number of stored rows (scrollback plus live screen)
    /// on the active grid.
    #[must_use]
    pub fn all_rows_len(&self) -> usize {
        self.grid().all_rows_len()
    }

    /// Returns the absolute row index of the oldest stored row on the active
    /// grid.
    #[must_use]
    pub fn oldest_abs_row(&self) -> usize {
        let grid = self.grid();
        grid.history_position().saturating_sub(grid.scrollback_len())
    }

    /// Returns the OSC 133 prompt mark for the stored row at `abs_row`, or an
    /// empty mark when the alternate screen is active or `abs_row` is outside
    /// retained storage. Never decompresses compacted scrollback rows.
    #[must_use]
    pub fn prompt_mark_at_abs(&self, abs_row: usize) -> crate::row::PromptMark {
        if self.alternate_screen() {
            return crate::row::PromptMark::default();
        }
        let grid = self.grid();
        let oldest = grid.history_position().saturating_sub(grid.scrollback_len());
        let Some(idx) = abs_row.checked_sub(oldest) else {
            return crate::row::PromptMark::default();
        };
        grid.row_by_stored_index(idx)
            .map_or_else(crate::row::PromptMark::default, crate::row::Row::prompt_mark)
    }

    /// Returns all non-empty OSC 133 prompt marks across retained scrollback
    /// and live rows as `(abs_row, PromptMark)` pairs without decompressing
    /// compacted scrollback rows.
    #[must_use]
    pub fn all_prompt_marks(&self) -> Vec<(usize, crate::row::PromptMark)> {
        if self.alternate_screen() {
            return Vec::new();
        }
        let grid = self.grid();
        let total = grid.all_rows_len();
        let oldest = grid.history_position().saturating_sub(grid.scrollback_len());
        let mut marks = Vec::new();
        for idx in 0..total {
            if let Some(row) = grid.row_by_stored_index(idx) {
                let mark = row.prompt_mark();
                if !mark.is_empty() {
                    marks.push((oldest.saturating_add(idx), mark));
                }
            }
        }
        marks
    }

    /// Returns whether the stored row at `abs_row` soft-wraps onto the next
    /// row. Never decompresses compacted scrollback rows.
    #[must_use]
    pub fn row_wrapped_at_abs(&self, abs_row: usize) -> bool {
        let grid = self.grid();
        let oldest = grid.history_position().saturating_sub(grid.scrollback_len());
        let Some(idx) = abs_row.checked_sub(oldest) else {
            return false;
        };
        grid.row_by_stored_index(idx)
            .is_some_and(crate::row::Row::wrapped)
    }

    /// Invokes `visitor` with a read-only view of the materialized cells and
    /// soft-wrap flag for the stored row at `abs_row`, without modifying or
    /// decompressing compacted scrollback storage.
    pub fn visit_row_at_abs<R>(
        &self,
        abs_row: usize,
        visitor: impl FnOnce(&[crate::Cell], bool) -> R,
    ) -> Option<R> {
        let grid = self.grid();
        let oldest = grid.history_position().saturating_sub(grid.scrollback_len());
        let idx = abs_row.checked_sub(oldest)?;
        let row = grid.row_by_stored_index(idx)?;
        let cells = row.materialize_cells();
        Some(visitor(cells.as_ref(), row.wrapped()))
    }

    /// Extracts plain text for a single stored row at `abs_row` across columns
    /// `[start_col, end_col_exclusive)` without decompressing compacted
    /// scrollback storage.
    #[must_use]
    pub fn row_text_at_abs(
        &self,
        abs_row: usize,
        start_col: u16,
        end_col_exclusive: u16,
    ) -> Option<String> {
        if start_col >= end_col_exclusive {
            return Some(String::new());
        }
        let grid = self.grid();
        let oldest = grid.history_position().saturating_sub(grid.scrollback_len());
        let idx = abs_row.checked_sub(oldest)?;
        let row = grid.row_by_stored_index(idx)?;
        let mut out = String::new();
        row.write_contents(&mut out, start_col, end_col_exclusive - start_col, false);
        Some(out)
    }

    pub(crate) fn grid(&self) -> &crate::grid::Grid {
        if self.mode(MODE_ALTERNATE_SCREEN) {
            &self.alternate_grid
        } else {
            &self.grid
        }
    }

    fn grid_mut_raw(&mut self) -> &mut crate::grid::Grid {
        if self.mode(MODE_ALTERNATE_SCREEN) {
            &mut self.alternate_grid
        } else {
            &mut self.grid
        }
    }

    fn grid_mut(&mut self) -> &mut crate::grid::Grid {
        self.no_autowrap_end = false;
        self.grid_mut_raw()
    }

    fn enter_alternate_grid(&mut self) {
        self.no_autowrap_end = false;
        self.active_link = None;
        self.grid_mut().set_scrollback(0);
        self.set_mode(MODE_ALTERNATE_SCREEN);
        self.alternate_grid.allocate_rows();
    }

    fn exit_alternate_grid(&mut self) {
        self.no_autowrap_end = false;
        self.active_link = None;
        self.clear_mode(MODE_ALTERNATE_SCREEN);
    }

    fn save_cursor(&mut self) {
        self.grid_mut_raw().save_cursor();
        self.saved_attrs = self.attrs;
    }

    fn restore_cursor(&mut self) {
        self.grid_mut().restore_cursor();
        self.attrs = self.saved_attrs;
    }

    fn set_mode(&mut self, mode: u8) {
        self.modes |= mode;
    }

    fn clear_mode(&mut self, mode: u8) {
        if mode & MODE_NO_AUTOWRAP != 0 {
            self.no_autowrap_end = false;
        }
        self.modes &= !mode;
    }

    fn mode(&self, mode: u8) -> bool {
        self.modes & mode != 0
    }

    fn set_mouse_mode(&mut self, mode: MouseProtocolMode) {
        self.mouse_protocol_mode = mode;
    }

    fn clear_mouse_mode(&mut self, mode: MouseProtocolMode) {
        if self.mouse_protocol_mode == mode {
            self.mouse_protocol_mode = MouseProtocolMode::default();
        }
    }

    fn set_mouse_encoding(&mut self, encoding: MouseProtocolEncoding) {
        self.mouse_protocol_encoding = encoding;
    }

    fn clear_mouse_encoding(&mut self, encoding: MouseProtocolEncoding) {
        if self.mouse_protocol_encoding == encoding {
            self.mouse_protocol_encoding = MouseProtocolEncoding::default();
        }
    }

    fn set_cursor_style(&mut self, style: CursorStyle) {
        self.cursor_style = style;
    }

    // determine the width of the character we're about to draw, and whether
    // it makes sense to even attempt to draw a character of that width.
    fn calculate_width(&self, c: char) -> Option<u16> {
        let pos = self.grid().pos();
        let size = self.grid().size();

        let width = c.width();
        if width.is_none() && (u32::from(c)) < 256 {
            // don't even try to draw control characters
            return None;
        }
        let width = u16::try_from(width.unwrap_or(1))
            // char::width() can only return 0, 1, 2, or 3
            .unwrap();
        // TODO: this is invalid for U+17D8 which has a width of 3 for some
        // reason, but adding triple width characters is going to be a
        // massive pain just for this one character
        let width = width.min(2);

        // if the character is wider than the screen, we can't draw it, so
        // just ignore it
        if width > size.cols() {
            return None;
        }

        // a continuation character without a base character before it is
        // meaningless
        if width == 0 && pos.col == 0 {
            return None;
        }

        Some(width)
    }

    // if this is the initial codepoint in a new cell, we need to determine
    // whether wrapping that character to the next row should set the row's
    // wrapping flag
    fn new_character_should_wrap(&self, width: u16) -> bool {
        let pos = self.grid().pos();
        let size = self.grid().size();
        // A wide glyph moved to the following row is a soft wrap even if the
        // spare final cell was empty. Search/reflow must not invent a hard break.
        if width > 1 && pos.col < size.cols() && pos.col + width > size.cols() {
            return true;
        }

        // it doesn't make any sense to wrap if the last column in a row
        // didn't already have contents. don't try to handle the case
        // where a character wraps because there was only one column left
        // in the previous row - literally everything handles this case
        // differently, and this is tmux behavior (and also the
        // simplest). i'm open to reconsidering this behavior, but only
        // with a really good reason (xterm handles this by introducing
        // the concept of triple width cells, which i really don't want
        // to do).
        let mut wrap = false;
        if pos.col + width > size.cols() {
            let last_cell = self
                .grid()
                .drawing_cell(crate::grid::Pos {
                    row: pos.row,
                    col: size.cols() - 1,
                })
                // pos.row is valid, since it comes directly from
                // self.grid().pos() which we assume to always have a
                // valid row value. size.cols - 1 is also always a valid
                // column.
                .unwrap();
            if last_cell.has_contents() || last_cell.is_wide_continuation() {
                wrap = true;
            }
        }

        wrap
    }

    // once we have drawn a character, clean up the wide character state of
    // nearby cells that may have been disrupted.
    fn text_cleanup(
        &mut self,
        base_pos: crate::grid::Pos,
        cell_was_wide: bool,
        cell_is_wide: bool,
    ) {
        let size = self.grid().size();
        let attrs = self.attrs;

        if base_pos.col > 0 {
            let mut cleared_prev = false;
            if let Some(prev_cell) = self.grid_mut_raw().drawing_cell_mut(crate::grid::Pos {
                row: base_pos.row,
                col: base_pos.col - 1,
            }) {
                if prev_cell.is_wide() {
                    prev_cell.clear(*prev_cell.attrs());
                    cleared_prev = true;
                }
            }
            if cleared_prev {
                if let Some(row) = self.grid_mut_raw().drawing_row_mut(base_pos.row) {
                    row.clear_link_range(base_pos.col - 1, base_pos.col);
                }
            }
        }

        if cell_was_wide && !cell_is_wide {
            if let Some(next_cell) = self.grid_mut_raw().drawing_cell_mut(crate::grid::Pos {
                row: base_pos.row,
                col: base_pos.col + 1,
            }) {
                next_cell.set(' ', attrs);
            }
            if let Some(row) = self.grid_mut_raw().drawing_row_mut(base_pos.row) {
                row.clear_link_range(base_pos.col + 1, base_pos.col.saturating_add(2));
            }
        }

        if !cell_was_wide && cell_is_wide {
            if let Some(next_cell) = self.grid_mut_raw().drawing_cell_mut(crate::grid::Pos {
                row: base_pos.row,
                col: base_pos.col + 1,
            }) {
                let next_cell_was_wide = next_cell.is_wide();
                next_cell.clear(crate::attrs::Attrs::default());
                next_cell.set_wide_continuation(true);
                if next_cell_was_wide {
                    let mut cleared_next_next = false;
                    if let Some(next_next_cell) =
                        self.grid_mut_raw().drawing_cell_mut(crate::grid::Pos {
                            row: base_pos.row,
                            col: base_pos.col + 2,
                        })
                    {
                        next_next_cell.clear(attrs);
                        cleared_next_next = true;
                        if base_pos.col + 2 == size.cols() - 1 {
                            if let Some(row) = self.grid_mut_raw().drawing_row_mut(base_pos.row) {
                                row.wrap(false);
                            }
                        }
                    }
                    if cleared_next_next {
                        if let Some(row) = self.grid_mut_raw().drawing_row_mut(base_pos.row) {
                            row.clear_link_range(base_pos.col + 2, base_pos.col.saturating_add(3));
                        }
                    }
                }
            }
        }
    }
}

pub struct WrappedScreen<CB: crate::Callbacks> {
    pub screen: Screen,
    pub callbacks: CB,
}

impl<CB: crate::Callbacks> WrappedScreen<CB> {
    /// Gets the `on_row` callback for methods like
    /// [`crate::grid::Grid::scroll_up`].
    fn on_row<'cb>(screen: &Screen, callbacks: &'cb mut CB) -> impl FnMut(&crate::row::Row) + 'cb {
        let is_alternate = screen.mode(MODE_ALTERNATE_SCREEN);
        move |row| {
            callbacks.on_scroll(crate::capture::RowContents(row), is_alternate);
        }
    }

    /// Resizes the screen, calling [`on_scroll`] for each row that is pushed
    /// off the top of the screen's scrollback.
    ///
    /// [`on_scroll`]: crate::Callbacks::on_scroll
    pub fn set_size_with_cb(&mut self, rows: core::num::NonZeroU16, cols: core::num::NonZeroU16) {
        self.screen.no_autowrap_end = false;
        let callbacks = &mut self.callbacks;
        self.screen
            .grid
            .set_size(crate::grid::Size { rows, cols }, |row| {
                callbacks.on_scroll(crate::capture::RowContents(row), false);
            });
        self.screen
            .alternate_grid
            .set_size(self.screen.grid.size(), |row| {
                callbacks.on_scroll(crate::capture::RowContents(row), true);
            });
        self.screen.refresh_last_prompt_abs_row();
    }

    pub(crate) fn osc9_progress(&mut self, args: &[&[u8]]) {
        let Some(state_raw) = args.first() else {
            return;
        };
        let Ok(state_str) = core::str::from_utf8(state_raw) else {
            return;
        };
        let parse_percent = || -> u8 {
            args.get(1)
                .and_then(|raw| core::str::from_utf8(raw).ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<u64>().ok())
                .map_or(0, |v| u8::try_from(v.min(100)).unwrap_or(100))
        };
        match state_str.trim() {
            "0" => self.screen.progress = ProgressState::Hidden,
            "1" => self.screen.progress = ProgressState::Normal(parse_percent()),
            "2" => self.screen.progress = ProgressState::Error(parse_percent()),
            "3" => self.screen.progress = ProgressState::Indeterminate,
            "4" => self.screen.progress = ProgressState::Paused(parse_percent()),
            _ => {}
        }
    }

    pub(crate) fn osc8(&mut self, params: &[u8], rest: &[&[u8]]) {
        let mut param_id = "";
        for part in params.split(|&b| b == b':') {
            if let Some(raw_id) = part.strip_prefix(b"id=") {
                if let Ok(parsed) = core::str::from_utf8(raw_id) {
                    param_id = parsed;
                }
                break;
            }
        }
        let mut joined_len = 0usize;
        for (idx, chunk) in rest.iter().enumerate() {
            if idx > 0 {
                joined_len = joined_len.saturating_add(1);
            }
            joined_len = joined_len.saturating_add(chunk.len());
        }
        if joined_len == 0 || joined_len > MAX_LINK_URI_BYTES {
            self.screen.active_link = None;
            return;
        }
        let mut uri_bytes = Vec::with_capacity(joined_len);
        for (idx, chunk) in rest.iter().enumerate() {
            if idx > 0 {
                uri_bytes.push(b';');
            }
            uri_bytes.extend_from_slice(chunk);
        }
        let Ok(uri) = core::str::from_utf8(&uri_bytes) else {
            self.screen.active_link = None;
            return;
        };
        self.screen.active_link = self.screen.links.intern(param_id, uri);
    }

    pub(crate) fn osc133(&mut self, kind: &[u8], args: &[&[u8]]) {
        if self.screen.alternate_screen() {
            return;
        }
        match kind {
            b"A" => {
                let abs_row = self.screen.grid.current_abs_row();
                let mark = self.screen.grid.current_row_mut().prompt_mark_mut();
                if mark.is_output_start() {
                    mark.flags |= crate::row::PromptMark::PROMPT_AFTER_OUTPUT;
                }
                mark.flags |= crate::row::PromptMark::PROMPT_START;
                self.screen.last_prompt_abs_row = Some(abs_row);
                self.screen.prompt_phase = PromptPhase::Prompt;
                self.screen.clear_mode(MODE_APPLICATION_CURSOR);
            }
            b"B" => {
                self.screen
                    .grid
                    .current_row_mut()
                    .prompt_mark_mut()
                    .flags |= crate::row::PromptMark::COMMAND_START;
                self.screen.prompt_phase = PromptPhase::Command;
            }
            b"C" => {
                let mark = self.screen.grid.current_row_mut().prompt_mark_mut();
                mark.flags &= !crate::row::PromptMark::PROMPT_AFTER_OUTPUT;
                mark.flags |= crate::row::PromptMark::OUTPUT_START;
                self.screen.prompt_phase = PromptPhase::Output;
            }
            b"D" => {
                let exit_code = args.first().and_then(|raw| {
                    let text = core::str::from_utf8(raw).ok()?.trim();
                    if text.is_empty() {
                        return None;
                    }
                    if let Ok(code) = text.parse::<u8>() {
                        return Some(code);
                    }
                    let parsed = text.parse::<i64>().ok()?;
                    if parsed == 0 {
                        Some(0)
                    } else {
                        Some(u8::try_from(parsed.unsigned_abs()).unwrap_or(1).max(1))
                    }
                });
                let allow_update = match self.screen.prompt_phase {
                    PromptPhase::None => false,
                    PromptPhase::Prompt
                    | PromptPhase::Command
                    | PromptPhase::Output
                    | PromptPhase::Done => true,
                };
                if allow_update {
                    if let Some(prompt_abs) = self.screen.last_prompt_abs_row {
                        if let Some(code) = exit_code {
                            if let Some(row) = self.screen.grid.row_by_abs_index_mut(prompt_abs) {
                                row.prompt_mark_mut().exit_code = Some(code);
                            }
                        }
                        self.screen.prompt_phase = PromptPhase::Done;
                    }
                }
            }
            _ => {}
        }
    }

    pub fn text(&mut self, c: char) {
        let screen = &mut self.screen;
        let pos = screen.grid().pos();
        let attrs = screen.attrs;

        let Some(width) = screen.calculate_width(c) else {
            return;
        };

        // base_pos will always be set to a valid cell, so
        // .drawing_cell(base_pos).unwrap() will always be valid
        let mut base_pos;
        let cell_was_wide;

        let no_autowrap = screen.mode(MODE_NO_AUTOWRAP);
        let cols = screen.grid().size().cols();

        if width > 0 {
            if no_autowrap {
                screen.grid_mut_raw().col_clamp_for_width(width);
            } else {
                let wrap = screen.new_character_should_wrap(width);
                let on_row = Self::on_row(screen, &mut self.callbacks);
                screen.grid_mut_raw().col_wrap(width, wrap, on_row);
            }
            // col_wrap always sets self.grid().pos() to a valid cell
            base_pos = screen.grid().pos();
            if screen.mode(MODE_INSERT) {
                screen.grid_mut_raw().insert_cells(width);
            }
            cell_was_wide = screen.grid().drawing_cell(base_pos).unwrap().is_wide();

            screen
                .grid_mut_raw()
                .drawing_cell_mut(base_pos)
                .unwrap()
                .set(c, attrs);
            let active_link = screen.active_link;
            if let Some(row) = screen.grid_mut_raw().drawing_row_mut(base_pos.row) {
                row.set_link_range(
                    base_pos.col,
                    base_pos.col.saturating_add(width).min(cols),
                    active_link,
                );
            }
            screen.last_char = Some(c);
            if no_autowrap {
                screen.grid_mut_raw().col_inc_clamp(width);
                screen.no_autowrap_end = base_pos.col.saturating_add(width) >= cols;
            } else {
                screen.grid_mut_raw().col_inc(width);
                screen.no_autowrap_end = false;
            }
        } else {
            let effective_col =
                if no_autowrap && screen.no_autowrap_end && pos.col == cols.saturating_sub(1) {
                    cols
                } else {
                    pos.col
                };
            if effective_col == 0 {
                return;
            }
            base_pos = crate::grid::Pos {
                row: pos.row,
                col: effective_col - 1,
            };
            let Some(is_cont) = screen
                .grid()
                .drawing_cell(base_pos)
                .map(crate::Cell::is_wide_continuation)
            else {
                return;
            };
            if is_cont {
                if effective_col < 2 {
                    return;
                }
                base_pos = crate::grid::Pos {
                    row: pos.row,
                    col: effective_col - 2,
                };
            }
            let Some(was_wide) = screen.grid().drawing_cell(base_pos).map(crate::Cell::is_wide)
            else {
                return;
            };
            cell_was_wide = was_wide;

            if cols < 2 && c == '\u{FE0F}' {
                return;
            }

            if let Some(cell) = screen.grid_mut_raw().drawing_cell_mut(base_pos) {
                cell.append(c);
            } else {
                return;
            }
            let cell_is_wide = screen
                .grid()
                .drawing_cell(base_pos)
                .is_some_and(crate::Cell::is_wide);
            if !cell_was_wide && cell_is_wide {
                if cols < 2 {
                    return;
                }
                let base_link = screen
                    .grid()
                    .drawing_row(base_pos.row)
                    .and_then(|row| row.link_id_at(base_pos.col));
                if effective_col >= cols {
                    let Some((contents, saved_attrs)) = screen
                        .grid()
                        .drawing_cell(base_pos)
                        .map(|cell| (cell.contents().to_string(), *cell.attrs()))
                    else {
                        return;
                    };
                    if let Some(cell) = screen.grid_mut_raw().drawing_cell_mut(base_pos) {
                        cell.clear(saved_attrs);
                    }
                    if let Some(row) = screen.grid_mut_raw().drawing_row_mut(base_pos.row) {
                        row.clear_link_range(base_pos.col, base_pos.col.saturating_add(1));
                    }
                    if no_autowrap {
                        let new_pos = crate::grid::Pos {
                            row: base_pos.row,
                            col: cols - 2,
                        };
                        if let Some(cell) = screen.grid_mut_raw().drawing_cell_mut(new_pos) {
                            cell.set_contents(&contents, saved_attrs);
                        }
                        if let Some(row) = screen.grid_mut_raw().drawing_row_mut(new_pos.row) {
                            row.set_link_range(new_pos.col, cols, base_link);
                        }
                        screen.grid_mut_raw().col_set(cols - 1);
                        screen.no_autowrap_end = true;
                        base_pos = new_pos;
                    } else {
                        let on_row = Self::on_row(screen, &mut self.callbacks);
                        screen.grid_mut_raw().col_wrap(1, true, on_row);
                        let new_pos = screen.grid().pos();
                        if let Some(cell) = screen.grid_mut_raw().drawing_cell_mut(new_pos) {
                            cell.set_contents(&contents, saved_attrs);
                        }
                        if let Some(row) = screen.grid_mut_raw().drawing_row_mut(new_pos.row) {
                            row.set_link_range(
                                new_pos.col,
                                new_pos.col.saturating_add(2).min(cols),
                                base_link,
                            );
                        }
                        screen.grid_mut_raw().col_inc(2);
                        base_pos = new_pos;
                    }
                } else {
                    if let Some(row) = screen.grid_mut_raw().drawing_row_mut(base_pos.row) {
                        row.set_link_range(
                            base_pos.col,
                            base_pos.col.saturating_add(2).min(cols),
                            base_link,
                        );
                    }
                    if no_autowrap {
                        screen.grid_mut_raw().col_inc_clamp(1);
                        screen.no_autowrap_end = base_pos.col.saturating_add(2) >= cols;
                    } else {
                        screen.grid_mut_raw().col_inc(1);
                    }
                }
            }
        }

        let cell_is_wide = screen
            .grid()
            .drawing_cell(base_pos)
            .is_some_and(crate::Cell::is_wide);

        screen.text_cleanup(base_pos, cell_was_wide, cell_is_wide);
    }

    // control codes

    pub fn bs(&mut self) {
        self.screen.grid_mut().col_dec(1);
    }

    pub fn tab(&mut self) {
        self.screen.grid_mut().col_tab();
    }

    pub fn lf(&mut self) {
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        self.screen.grid_mut().row_inc_scroll(1, on_row);
    }

    pub fn vt(&mut self) {
        self.lf();
    }

    pub fn ff(&mut self) {
        self.lf();
    }

    pub fn cr(&mut self) {
        self.screen.grid_mut().col_set(0);
    }

    pub fn ind(&mut self) {
        self.lf();
    }

    pub fn nel(&mut self) {
        self.cr();
        self.lf();
    }

    pub fn cht(&mut self, count: u16) {
        self.screen.grid_mut().col_tab_count(count);
    }

    pub fn cbt(&mut self, count: u16) {
        self.screen.grid_mut().col_backtab(count);
    }

    // escape codes

    // ESC 7
    pub fn decsc(&mut self) {
        self.screen.save_cursor();
    }

    // ESC 8
    pub fn decrc(&mut self) {
        self.screen.restore_cursor();
    }

    // ESC =
    pub fn deckpam(&mut self) {
        self.screen.set_mode(MODE_APPLICATION_KEYPAD);
    }

    // ESC >
    pub fn deckpnm(&mut self) {
        self.screen.clear_mode(MODE_APPLICATION_KEYPAD);
    }

    // ESC M
    pub fn ri(&mut self) {
        self.screen.grid_mut().row_dec_scroll(1);
    }

    // ESC c
    pub fn ris(&mut self) {
        let was_alt = self.screen.alternate_screen();
        self.screen = Screen::new(
            self.screen.grid.size(),
            self.screen.grid.scrollback_capacity(),
        );
        if was_alt {
            self.callbacks.exit_alternate_screen(&mut self.screen);
        }
    }

    // csi codes

    // CSI SP
    pub(crate) fn decscusr(&mut self, cursor_style: u16, mut unhandled: impl FnMut(&mut Self)) {
        match cursor_style {
            0 => self.screen.set_cursor_style(CursorStyle::Default),
            1 => self.screen.set_cursor_style(CursorStyle::BlinkBlock),
            2 => self.screen.set_cursor_style(CursorStyle::SteadyBlock),
            3 => self.screen.set_cursor_style(CursorStyle::BlinkUnderline),
            4 => self.screen.set_cursor_style(CursorStyle::SteadyUnderline),
            5 => self.screen.set_cursor_style(CursorStyle::BlinkVerticalBar),
            6 => self.screen.set_cursor_style(CursorStyle::SteadyVerticalBar),
            _ => unhandled(self),
        }
    }

    // CSI @
    pub fn ich(&mut self, count: u16) {
        self.screen.grid_mut().insert_cells(count);
    }

    // CSI A
    pub fn cuu(&mut self, offset: u16) {
        self.screen.grid_mut().row_dec_clamp(offset);
    }

    // CSI B
    pub fn cud(&mut self, offset: u16) {
        self.screen.grid_mut().row_inc_clamp(offset);
    }

    // CSI C
    pub fn cuf(&mut self, offset: u16) {
        self.screen.grid_mut().col_inc_clamp(offset);
    }

    // CSI D
    pub fn cub(&mut self, offset: u16) {
        self.screen.grid_mut().col_dec(offset);
    }

    // CSI E
    pub fn cnl(&mut self, offset: u16) {
        self.screen.grid_mut().col_set(0);
        self.screen.grid_mut().row_inc_clamp(offset);
    }

    // CSI F
    pub fn cpl(&mut self, offset: u16) {
        self.screen.grid_mut().col_set(0);
        self.screen.grid_mut().row_dec_clamp(offset);
    }

    // CSI G
    pub fn cha(&mut self, col: u16) {
        self.screen.grid_mut().col_set(col - 1);
    }

    // CSI `  (HPA - Horizontal Position Absolute, equivalent to CHA)
    pub(crate) fn hpa(&mut self, col: u16) {
        self.cha(col);
    }

    // CSI b (REP - Repeat last printed character)
    pub(crate) fn rep(&mut self, count: u16) {
        if let Some(c) = self.screen.last_char {
            let size = self.screen.grid().size();
            let limit = usize::from(size.rows())
                .saturating_mul(usize::from(size.cols()))
                .min(4096);
            for _ in 0..usize::from(count).min(limit) {
                self.text(c);
            }
        }
    }

    // CSI H
    pub fn cup(&mut self, (row, col): (u16, u16)) {
        self.screen.grid_mut().set_pos(crate::grid::Pos {
            row: row - 1,
            col: col - 1,
        });
    }

    // CSI J
    pub fn ed(&mut self, mode: u16, mut unhandled: impl FnMut(&mut Self)) {
        let attrs = self.screen.attrs;
        match mode {
            0 => self.screen.grid_mut().erase_all_forward(attrs),
            1 => self.screen.grid_mut().erase_all_backward(attrs),
            2 => self.screen.grid_mut().erase_all(attrs),
            3 => {
                let on_row = Self::on_row(&self.screen, &mut self.callbacks);
                self.screen.grid_mut().erase_all_scrollback(on_row);
                if !self.screen.alternate_screen() {
                    self.screen.refresh_last_prompt_abs_row();
                }
            }
            _ => unhandled(self),
        }
    }

    // CSI ? J
    pub fn decsed(&mut self, mode: u16, unhandled: impl FnMut(&mut Self)) {
        self.ed(mode, unhandled);
    }

    // CSI K
    pub fn el(&mut self, mode: u16, mut unhandled: impl FnMut(&mut Self)) {
        let attrs = self.screen.attrs;
        match mode {
            0 => self.screen.grid_mut().erase_row_forward(attrs),
            1 => self.screen.grid_mut().erase_row_backward(attrs),
            2 => self.screen.grid_mut().erase_row(attrs),
            _ => unhandled(self),
        }
    }

    // CSI ? K
    pub fn decsel(&mut self, mode: u16, unhandled: impl FnMut(&mut Self)) {
        self.el(mode, unhandled);
    }

    // CSI L
    pub fn il(&mut self, count: u16) {
        self.screen.grid_mut().insert_lines(count);
    }

    // CSI M
    pub fn dl(&mut self, count: u16) {
        self.screen.grid_mut().delete_lines(count);
    }

    // CSI P
    pub fn dch(&mut self, count: u16) {
        self.screen.grid_mut().delete_cells(count);
    }

    // CSI S
    pub fn su(&mut self, count: u16) {
        let on_row = Self::on_row(&self.screen, &mut self.callbacks);
        self.screen.grid_mut().scroll_up(count, on_row);
    }

    // CSI T
    pub fn sd(&mut self, count: u16) {
        self.screen.grid_mut().scroll_down(count);
    }

    // CSI X
    pub fn ech(&mut self, count: u16) {
        let attrs = self.screen.attrs;
        self.screen.grid_mut().erase_cells(count, attrs);
    }

    // CSI d
    pub fn vpa(&mut self, row: u16) {
        self.screen.grid_mut().row_set(row - 1);
    }

    // CSI h
    pub fn sm(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            match param {
                [4] => self.screen.set_mode(MODE_INSERT),
                _ => unhandled(self),
            }
        }
    }

    // CSI l
    pub fn rm(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            match param {
                [4] => self.screen.clear_mode(MODE_INSERT),
                _ => unhandled(self),
            }
        }
    }

    // CSI ? h
    pub fn decset(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            let screen = &mut self.screen;
            match param {
                [1] => screen.set_mode(MODE_APPLICATION_CURSOR),
                [6] => screen.grid_mut().set_origin_mode(true),
                [7] => screen.clear_mode(MODE_NO_AUTOWRAP),
                [9] => screen.set_mouse_mode(MouseProtocolMode::Press),
                [25] => screen.clear_mode(MODE_HIDE_CURSOR),
                [47] => screen.enter_alternate_grid(),
                [1000] => {
                    screen.set_mouse_mode(MouseProtocolMode::PressRelease);
                }
                [1002] => {
                    screen.set_mouse_mode(MouseProtocolMode::ButtonMotion);
                }
                [1003] => screen.set_mouse_mode(MouseProtocolMode::AnyMotion),
                [1005] => {
                    screen.set_mouse_encoding(MouseProtocolEncoding::Utf8);
                }
                [1006] => {
                    screen.set_mouse_encoding(MouseProtocolEncoding::Sgr);
                }
                [1047] => screen.enter_alternate_grid(),
                [1048] => self.decsc(),
                [1049] => {
                    self.decsc();
                    self.screen.alternate_grid.clear();
                    self.screen.enter_alternate_grid();
                }
                [2004] => screen.set_mode(MODE_BRACKETED_PASTE),
                [2026] => screen.set_mode(MODE_SYNC_OUTPUT),
                _ => unhandled(self),
            }
        }
    }

    // CSI ? l
    pub fn decrst(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        for param in params {
            let screen = &mut self.screen;
            match param {
                [1] => screen.clear_mode(MODE_APPLICATION_CURSOR),
                [6] => screen.grid_mut().set_origin_mode(false),
                [7] => screen.set_mode(MODE_NO_AUTOWRAP),
                [9] => screen.clear_mouse_mode(MouseProtocolMode::Press),
                [25] => screen.set_mode(MODE_HIDE_CURSOR),
                [47] => {
                    let was_alt = screen.alternate_screen();
                    screen.exit_alternate_grid();
                    if was_alt {
                        self.callbacks.exit_alternate_screen(screen);
                    }
                }
                [1000] => {
                    screen.clear_mouse_mode(MouseProtocolMode::PressRelease);
                }
                [1002] => {
                    screen.clear_mouse_mode(MouseProtocolMode::ButtonMotion);
                }
                [1003] => {
                    screen.clear_mouse_mode(MouseProtocolMode::AnyMotion);
                }
                [1005] => {
                    screen.clear_mouse_encoding(MouseProtocolEncoding::Utf8);
                }
                [1006] => {
                    screen.clear_mouse_encoding(MouseProtocolEncoding::Sgr);
                }
                [1047] => {
                    let was_alt = screen.alternate_screen();
                    screen.alternate_grid.clear();
                    screen.exit_alternate_grid();
                    if was_alt {
                        self.callbacks.exit_alternate_screen(screen);
                    }
                }
                [1048] => self.decrc(),
                [1049] => {
                    let was_alt = screen.alternate_screen();
                    screen.exit_alternate_grid();
                    if was_alt {
                        self.callbacks.exit_alternate_screen(screen);
                    }
                    self.decrc();
                }
                [2004] => screen.clear_mode(MODE_BRACKETED_PASTE),
                [2026] => screen.clear_mode(MODE_SYNC_OUTPUT),
                _ => unhandled(self),
            }
        }
    }

    // CSI m
    pub fn sgr(&mut self, params: &vte::Params, mut unhandled: impl FnMut(&mut Self)) {
        // XXX really i want to just be able to pass in a default Params
        // instance with a 0 in it, but vte doesn't allow creating new Params
        // instances
        if params.is_empty() {
            self.screen.attrs = crate::attrs::Attrs::default();
            return;
        }

        let mut iter = params.iter();

        macro_rules! next_param {
            () => {
                match iter.next() {
                    Some(n) => n,
                    _ => return,
                }
            };
        }

        macro_rules! to_u8 {
            ($n:expr) => {
                if let Some(n) = u16_to_u8($n) {
                    n
                } else {
                    return;
                }
            };
        }

        macro_rules! next_param_u8 {
            () => {
                if let &[n] = next_param!() {
                    to_u8!(n)
                } else {
                    return;
                }
            };
        }

        loop {
            let screen = &mut self.screen;
            match next_param!() {
                [0] => screen.attrs = crate::attrs::Attrs::default(),
                [1] => screen.attrs.set_bold(),
                [2] => screen.attrs.set_dim(),
                [3] => screen.attrs.set_italic(true),
                [4] => screen.attrs.set_underline(true),
                [7] => screen.attrs.set_inverse(true),
                [22] => screen.attrs.set_normal_intensity(),
                [23] => screen.attrs.set_italic(false),
                [24] => screen.attrs.set_underline(false),
                [27] => screen.attrs.set_inverse(false),
                [n] if (30..=37).contains(n) => {
                    screen.attrs.fgcolor = crate::Color::Idx(to_u8!(*n) - 30);
                }
                [38, 2, r, g, b] => {
                    screen.attrs.fgcolor = crate::Color::Rgb(to_u8!(*r), to_u8!(*g), to_u8!(*b));
                }
                [38, 5, i] => {
                    screen.attrs.fgcolor = crate::Color::Idx(to_u8!(*i));
                }
                [38] => match next_param!() {
                    [2] => {
                        let r = next_param_u8!();
                        let g = next_param_u8!();
                        let b = next_param_u8!();
                        screen.attrs.fgcolor = crate::Color::Rgb(r, g, b);
                    }
                    [5] => {
                        screen.attrs.fgcolor = crate::Color::Idx(next_param_u8!());
                    }
                    _ => {
                        unhandled(self);
                        return;
                    }
                },
                [39] => {
                    screen.attrs.fgcolor = crate::Color::Default;
                }
                [n] if (40..=47).contains(n) => {
                    screen.attrs.bgcolor = crate::Color::Idx(to_u8!(*n) - 40);
                }
                [48, 2, r, g, b] => {
                    screen.attrs.bgcolor = crate::Color::Rgb(to_u8!(*r), to_u8!(*g), to_u8!(*b));
                }
                [48, 5, i] => {
                    screen.attrs.bgcolor = crate::Color::Idx(to_u8!(*i));
                }
                [48] => match next_param!() {
                    [2] => {
                        let r = next_param_u8!();
                        let g = next_param_u8!();
                        let b = next_param_u8!();
                        screen.attrs.bgcolor = crate::Color::Rgb(r, g, b);
                    }
                    [5] => {
                        screen.attrs.bgcolor = crate::Color::Idx(next_param_u8!());
                    }
                    _ => {
                        unhandled(self);
                        return;
                    }
                },
                [49] => {
                    screen.attrs.bgcolor = crate::Color::Default;
                }
                [n] if (90..=97).contains(n) => {
                    screen.attrs.fgcolor = crate::Color::Idx(to_u8!(*n) - 82);
                }
                [n] if (100..=107).contains(n) => {
                    screen.attrs.bgcolor = crate::Color::Idx(to_u8!(*n) - 92);
                }
                _ => unhandled(self),
            }
        }
    }

    // CSI r
    pub fn decstbm(&mut self, (top, bottom): (u16, u16)) {
        self.screen
            .grid_mut()
            .set_scroll_region(top - 1, bottom - 1);
    }
}

fn u16_to_u8(i: u16) -> Option<u8> {
    if i > u16::from(u8::MAX) {
        None
    } else {
        // safe because we just ensured that the value fits in a u8
        Some(i.try_into().unwrap())
    }
}

#[cfg(test)]
mod osc_tests {
    use super::*;
    use core::num::NonZeroU16;

    fn make_parser(rows: u16, cols: u16, scrollback: usize) -> crate::Parser {
        crate::Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            scrollback,
        )
    }

    #[test]
    fn osc8_preserves_semicolon_query_and_merges_and_trims_spans() {
        let mut parser = make_parser(4, 40, 10);
        parser.process(
            b"pre \x1b]8;;https://example.com/a?x=1;y=2\x07click\x1b]8;;\x07 post",
        );
        let screen = parser.screen();
        assert_eq!(screen.link_at(0, 3), None);
        assert_eq!(
            screen.link_at(0, 4),
            Some("https://example.com/a?x=1;y=2")
        );
        assert_eq!(
            screen.link_at(0, 8),
            Some("https://example.com/a?x=1;y=2")
        );
        assert_eq!(screen.link_at(0, 9), None);
        let spans = screen.row_link_spans(0);
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start_col, spans[0].end_col), (4, 9));
        assert!(screen.row_link_spans(1).is_empty());

        parser.process(b"\x1b[1;7H!");
        let spans_after = parser.screen().row_link_spans(0);
        assert_eq!(spans_after.len(), 2);
        assert_eq!((spans_after[0].start_col, spans_after[0].end_col), (4, 6));
        assert_eq!((spans_after[1].start_col, spans_after[1].end_col), (7, 9));
    }

    #[test]
    fn osc8_link_table_evicts_and_never_reuses_ids() {
        let mut table = LinkTable::default();
        let first_id = table.intern("", "https://example.com/0").unwrap();
        assert_eq!(first_id, 1);
        let dup_id = table.intern("", "https://example.com/0").unwrap();
        assert_eq!(dup_id, first_id);
        let diff_param = table.intern("id1", "https://example.com/0").unwrap();
        assert_eq!(diff_param, 2);

        for idx in 1..=MAX_LINKS {
            let uri = format!("https://example.com/{idx}");
            let _ = table.intern("", &uri).unwrap();
        }
        assert_eq!(table.get(first_id), None);
        let reinserted = table.intern("", "https://example.com/0").unwrap();
        assert!(reinserted > first_id);
        assert_eq!(table.get(reinserted), Some("https://example.com/0"));
    }

    #[test]
    fn osc133_prompt_marks_jumps_and_last_command_output() {
        let mut parser = make_parser(3, 40, 20);
        parser.process(
            b"\x1b]133;A\x07$ \x1b]133;B\x07cmd1\r\n\x1b]133;C\x07out1-a\r\nout1-b\r\n\
              \x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07cmd2\r\n\x1b]133;C\x07err-line1\r\nerr-line2\r\n\
              \x1b]133;D;127\x07\x1b]133;A\x07$ ",
        );
        assert_eq!(
            parser.screen().last_command_output().as_deref(),
            Some("err-line1\nerr-line2")
        );
        let jumped = parser.screen_mut().jump_prev_prompt();
        assert!(jumped.is_some());
        assert_eq!(parser.screen().prompt_mark(0).exit_code, Some(127));
        assert!(parser.screen().prompt_mark(0).is_prompt_start());
        let prev = parser.screen_mut().jump_prev_prompt();
        assert!(prev.is_some());
        assert_eq!(parser.screen().prompt_mark(0).exit_code, Some(0));
        let next = parser.screen_mut().jump_next_prompt();
        assert!(next.is_some());
        assert_eq!(parser.screen().prompt_mark(0).exit_code, Some(127));
    }

    #[test]
    fn osc133_is_ignored_on_alternate_screen() {
        let mut parser = make_parser(4, 40, 10);
        parser.process(b"\x1b[?1049h\x1b]133;A\x07alt\x1b]133;D;1\x07");
        assert!(parser.screen().alternate_screen());
        assert!(parser.screen().prompt_mark(0).is_empty());
        assert_eq!(parser.screen_mut().jump_prev_prompt(), None);
        assert_eq!(parser.screen().last_command_output(), None);
    }

    #[test]
    fn csi_3j_and_clear_scrollback_preserve_subsequent_osc133_exit_code() {
        let mut parser = make_parser(3, 40, 20);
        parser.process(b"line0\r\nline1\r\nline2\r\nline3\r\nline4\r\n");
        assert!(parser.screen().scrollback_len() > 0);
        parser.process(b"\x1b]133;A\x07$ \x1b]133;B\x07cmd\x1b]133;C\x07");
        parser.process(b"\x1b[3J");
        assert_eq!(parser.screen().scrollback_len(), 0);
        parser.process(b"\x1b]133;D;42\x07");
        let prompt_row = parser.screen().cursor_position().0;
        assert!(parser.screen().prompt_mark(prompt_row).is_prompt_start());
        assert_eq!(parser.screen().prompt_mark(prompt_row).exit_code, Some(42));

        parser.process(b"\r\na\r\nb\r\nc\r\nd\r\n\x1b]133;A\x07$ \x1b]133;B\x07cmd2\x1b]133;C\x07");
        assert!(parser.screen().scrollback_len() > 0);
        parser.screen_mut().clear_scrollback();
        parser.process(b"\x1b]133;D;7\x07");
        let prompt_row_2 = parser.screen().cursor_position().0;
        assert!(parser.screen().prompt_mark(prompt_row_2).is_prompt_start());
        assert_eq!(parser.screen().prompt_mark(prompt_row_2).exit_code, Some(7));
    }

    #[test]
    fn osc8_wide_char_truncation_clears_split_cell_link_span() {
        let mut parser = make_parser(2, 6, 0);
        parser.process("a\x1b]8;;https://example.com\x07界\x1b]8;;\x07b".as_bytes());
        assert_eq!(parser.screen().link_at(0, 1), Some("https://example.com"));
        assert_eq!(parser.screen().link_at(0, 2), Some("https://example.com"));
        parser.process(b"\x1b[1;1H\x1b[4@");
        assert_eq!(parser.screen().link_at(0, 5), None);
        assert!(parser.screen().row_link_spans(0).is_empty());
    }

    #[test]
    fn osc8_ich_and_dch_splitting_wide_char_clear_orphan_link_spans() {
        let mut parser = make_parser(2, 10, 0);
        parser.process("a\x1b]8;;https://example.com\x07界世\x1b]8;;\x07b".as_bytes());
        parser.process(b"\x1b[1;3H\x1b[1@");
        assert_eq!(parser.screen().link_at(0, 1), None);
        assert_eq!(parser.screen().link_at(0, 2), None);
        assert_eq!(parser.screen().link_at(0, 3), None);
        assert_eq!(parser.screen().link_at(0, 4), Some("https://example.com"));
        assert_eq!(parser.screen().link_at(0, 5), Some("https://example.com"));

        parser.process(b"\x1b[1;5H\x1b[1P");
        assert_eq!(parser.screen().link_at(0, 4), None);
        assert!(parser.screen().row_link_spans(0).is_empty());
    }

    #[test]
    fn osc133_zero_output_command_returns_none_without_leaking_multiline_prompt_or_input() {
        let mut parser = make_parser(6, 60, 20);
        parser.process(
            b"\x1b]133;A\x07user@host ~/dir\r\n$ \x1b]133;B\x07true\r\n\
              \x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07user@host ~/dir\r\n\
              $ \x1b]133;B\x07mysql -pSuperSecret",
        );
        assert_eq!(parser.screen().last_command_output(), None);
    }

    #[test]
    fn osc133_prompt_start_clears_stale_application_cursor_on_primary_screen_only() {
        let mut parser = make_parser(4, 40, 10);
        parser.process(b"\x1b[?1h");
        assert!(parser.screen().application_cursor());
        parser.process(b"\x1b[?1049h\x1b]133;A\x07");
        assert!(parser.screen().application_cursor());
        parser.process(b"\x1b[?1049l\x1b]133;A\x07$ ");
        assert!(!parser.screen().application_cursor());
    }

    #[test]
    fn contents_between_clamps_out_of_bounds_columns_without_panicking() {
        let mut parser = make_parser(3, 10, 0);
        parser.process(b"hello\r\nworld");
        assert_eq!(parser.screen().contents_between(0, 25, 1, 30), "\nworld");
        assert_eq!(parser.screen().contents_between(0, 25, 0, 30), "");
    }
}
