use crate::term::BufWrite as _;
use alloc::{borrow::Cow, boxed::Box, string::String, vec::Vec};

/// A contiguous half-open column range `[start_col, end_col)` on a single row
/// referencing an OSC 8 hyperlink in the screen's link table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinkSpan {
    /// Inclusive starting column index.
    pub start_col: u16,
    /// Exclusive ending column index.
    pub end_col: u16,
    /// Monotonic identifier into the screen's link table.
    pub link_id: u32,
}

/// Shell integration (OSC 133) semantic prompt marker stored per row.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PromptMark {
    /// Bitflags indicating which OSC 133 markers occurred on this row.
    pub flags: u8,
    /// Optional command exit code reported by `OSC 133;D;<code>`.
    pub exit_code: Option<u8>,
}

impl PromptMark {
    /// Bitflag set by `OSC 133;A` (prompt start).
    pub const PROMPT_START: u8 = 1;
    /// Bitflag set by `OSC 133;B` (command input start).
    pub const COMMAND_START: u8 = 2;
    /// Bitflag set by `OSC 133;C` (command output start).
    pub const OUTPUT_START: u8 = 4;
    /// Bitflag set when `OSC 133;A` arrives on a row that already recorded `OSC 133;C`.
    pub const PROMPT_AFTER_OUTPUT: u8 = 8;

    /// Returns whether this row starts a shell prompt (`OSC 133;A`).
    #[must_use]
    pub const fn is_prompt_start(self) -> bool {
        self.flags & Self::PROMPT_START != 0
    }

    /// Returns whether this row starts command input (`OSC 133;B`).
    #[must_use]
    pub const fn is_command_start(self) -> bool {
        self.flags & Self::COMMAND_START != 0
    }

    /// Returns whether this row starts command output (`OSC 133;C`).
    #[must_use]
    pub const fn is_output_start(self) -> bool {
        self.flags & Self::OUTPUT_START != 0
    }

    /// Returns whether `OSC 133;A` closed `OSC 133;C` on the same row.
    #[must_use]
    pub const fn is_prompt_after_output(self) -> bool {
        self.flags & Self::PROMPT_AFTER_OUTPUT != 0
    }

    /// Returns whether neither flags nor an exit code are set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.flags == 0 && self.exit_code.is_none()
    }
}

fn push_merged_span(target: &mut Vec<LinkSpan>, span: LinkSpan) {
    if span.start_col >= span.end_col {
        return;
    }
    if let Some(last) = target.last_mut() {
        if last.end_col == span.start_col && last.link_id == span.link_id {
            last.end_col = span.end_col;
            return;
        }
    }
    target.push(span);
}

const COLD_CELL_WIDE_CONTINUATION: u8 = 0b1000_0000;
const COLD_CELL_LEN_MASK: u8 = 0b0001_1111;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AttrBand {
    len: u16,
    attrs: crate::attrs::Attrs,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BandedAsciiRow {
    text: Box<[u8]>,
    bands: Box<[AttrBand]>,
}

impl BandedAsciiRow {
    pub(crate) fn try_from_cells(cells: &[crate::Cell]) -> Option<Self> {
        let mut text = Vec::with_capacity(cells.len());
        let mut bands: Vec<AttrBand> = Vec::new();
        for cell in cells {
            if cell.is_wide() || cell.is_wide_continuation() {
                return None;
            }
            let byte = if !cell.has_contents() {
                0_u8
            } else {
                let bytes = cell.contents().as_bytes();
                if bytes.len() != 1 || bytes[0] == 0 || bytes[0] >= 0x80 {
                    return None;
                }
                bytes[0]
            };
            text.push(byte);
            let attrs = *cell.attrs();
            if let Some(last) = bands.last_mut() {
                if last.attrs == attrs && last.len < u16::MAX {
                    last.len += 1;
                    continue;
                }
            }
            bands.push(AttrBand { len: 1, attrs });
        }
        Some(Self {
            text: text.into_boxed_slice(),
            bands: bands.into_boxed_slice(),
        })
    }

    pub(crate) fn materialize(&self) -> Vec<crate::Cell> {
        let mut cells = Vec::with_capacity(self.text.len());
        let mut idx = 0_usize;
        for band in &self.bands {
            for _ in 0..band.len {
                let byte = self.text[idx];
                idx += 1;
                let mut cell = crate::Cell::new();
                if byte == 0 {
                    cell.clear(band.attrs);
                } else {
                    cell.set(char::from(byte), band.attrs);
                }
                cells.push(cell);
            }
        }
        cells
    }

    pub(crate) fn heap_allocated_bytes(&self) -> usize {
        core::mem::size_of::<Self>()
            .saturating_add(self.text.len())
            .saturating_add(
                self.bands
                    .len()
                    .saturating_mul(core::mem::size_of::<AttrBand>()),
            )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ColdRow {
    utf8: Box<[u8]>,
    cell_meta: Box<[u8]>,
    bands: Box<[AttrBand]>,
}

impl ColdRow {
    pub(crate) fn from_cells(cells: &[crate::Cell]) -> Self {
        let mut utf8 = Vec::new();
        let mut cell_meta = Vec::with_capacity(cells.len());
        let mut bands: Vec<AttrBand> = Vec::new();
        for cell in cells {
            let content_bytes = cell.contents().as_bytes();
            let len_u8 = u8::try_from(content_bytes.len()).unwrap_or(0) & COLD_CELL_LEN_MASK;
            let mut meta = len_u8;
            if cell.is_wide_continuation() {
                meta |= COLD_CELL_WIDE_CONTINUATION;
            }
            if len_u8 > 0 {
                utf8.extend_from_slice(&content_bytes[..usize::from(len_u8)]);
            }
            cell_meta.push(meta);
            let attrs = *cell.attrs();
            if let Some(last) = bands.last_mut() {
                if last.attrs == attrs && last.len < u16::MAX {
                    last.len += 1;
                    continue;
                }
            }
            bands.push(AttrBand { len: 1, attrs });
        }
        Self {
            utf8: utf8.into_boxed_slice(),
            cell_meta: cell_meta.into_boxed_slice(),
            bands: bands.into_boxed_slice(),
        }
    }

    pub(crate) fn materialize(&self) -> Vec<crate::Cell> {
        let mut cells = Vec::with_capacity(self.cell_meta.len());
        let mut byte_offset = 0_usize;
        let mut idx = 0_usize;
        for band in &self.bands {
            for _ in 0..band.len {
                let meta = self.cell_meta[idx];
                idx += 1;
                let len = usize::from(meta & COLD_CELL_LEN_MASK);
                let is_cont = (meta & COLD_CELL_WIDE_CONTINUATION) != 0;
                let mut cell = crate::Cell::new();
                if len == 0 {
                    cell.clear(band.attrs);
                } else {
                    let end = byte_offset + len;
                    let s = core::str::from_utf8(&self.utf8[byte_offset..end]).unwrap();
                    byte_offset = end;
                    cell.set_contents(s, band.attrs);
                }
                if is_cont {
                    cell.set_wide_continuation(true);
                }
                cells.push(cell);
            }
        }
        cells
    }

    pub(crate) fn heap_allocated_bytes(&self) -> usize {
        core::mem::size_of::<Self>()
            .saturating_add(self.utf8.len())
            .saturating_add(self.cell_meta.len())
            .saturating_add(
                self.bands
                    .len()
                    .saturating_mul(core::mem::size_of::<AttrBand>()),
            )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RowStorage {
    Hot(Vec<crate::Cell>),
    BandedAscii(Box<BandedAsciiRow>),
    Cold(Box<ColdRow>),
}

impl RowStorage {
    fn len(&self) -> usize {
        match self {
            Self::Hot(cells) => cells.len(),
            Self::BandedAscii(row) => row.text.len(),
            Self::Cold(row) => row.cell_meta.len(),
        }
    }

    fn heap_allocated_bytes(&self) -> usize {
        match self {
            Self::Hot(cells) => cells
                .capacity()
                .saturating_mul(core::mem::size_of::<crate::Cell>()),
            Self::BandedAscii(row) => row.heap_allocated_bytes(),
            Self::Cold(row) => row.heap_allocated_bytes(),
        }
    }
}

#[derive(Clone, Debug, Eq)]
pub struct Row {
    storage: RowStorage,
    wrapped: bool,
    links: Option<Box<Vec<LinkSpan>>>,
    prompt_mark: PromptMark,
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.wrapped == other.wrapped
            && self.links == other.links
            && self.prompt_mark == other.prompt_mark
            && self.materialize_cells().as_ref() == other.materialize_cells().as_ref()
    }
}

impl Row {
    pub(crate) fn reflow(cells: Vec<crate::Cell>, wrapped: bool) -> Self {
        Self {
            storage: RowStorage::Hot(cells),
            wrapped,
            links: None,
            prompt_mark: PromptMark::default(),
        }
    }

    pub(crate) fn pad_reflow(&mut self, cols: u16) {
        let cells = self.ensure_hot();
        if cells.len() < usize::from(cols) {
            cells.resize(usize::from(cols), crate::Cell::new());
        }
    }

    pub fn new(cols: u16) -> Self {
        Self {
            storage: RowStorage::Hot(vec![crate::Cell::new(); usize::from(cols)]),
            wrapped: false,
            links: None,
            prompt_mark: PromptMark::default(),
        }
    }

    pub(crate) fn is_hot(&self) -> bool {
        matches!(self.storage, RowStorage::Hot(_))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.storage.len() == 0
    }

    pub(crate) fn is_banded_ascii(&self) -> bool {
        matches!(self.storage, RowStorage::BandedAscii(_))
    }

    pub(crate) fn is_cold(&self) -> bool {
        matches!(self.storage, RowStorage::Cold(_))
    }

    pub(crate) fn ensure_hot(&mut self) -> &mut Vec<crate::Cell> {
        if !matches!(self.storage, RowStorage::Hot(_)) {
            let cells = match &self.storage {
                RowStorage::Hot(_) => unreachable!(),
                RowStorage::BandedAscii(row) => row.materialize(),
                RowStorage::Cold(row) => row.materialize(),
            };
            self.storage = RowStorage::Hot(cells);
        }
        match &mut self.storage {
            RowStorage::Hot(cells) => cells,
            RowStorage::BandedAscii(_) | RowStorage::Cold(_) => unreachable!(),
        }
    }

    pub(crate) fn materialize_cells(&self) -> Cow<'_, [crate::Cell]> {
        match &self.storage {
            RowStorage::Hot(cells) => Cow::Borrowed(cells.as_slice()),
            RowStorage::BandedAscii(row) => Cow::Owned(row.materialize()),
            RowStorage::Cold(row) => Cow::Owned(row.materialize()),
        }
    }

    pub(crate) fn compact(&mut self) -> bool {
        if !matches!(self.storage, RowStorage::Hot(_)) {
            return false;
        }
        self.trim_trailing_defaults();
        let RowStorage::Hot(cells) = &self.storage else {
            return false;
        };
        if cells.is_empty() {
            return false;
        }
        let hot_bytes = cells
            .capacity()
            .saturating_mul(core::mem::size_of::<crate::Cell>());
        if let Some(banded) = BandedAsciiRow::try_from_cells(cells) {
            let new_bytes = banded.heap_allocated_bytes();
            if new_bytes < hot_bytes && new_bytes.saturating_mul(4) <= hot_bytes.saturating_mul(3) {
                self.storage = RowStorage::BandedAscii(Box::new(banded));
                return true;
            }
            return false;
        }
        let cold = ColdRow::from_cells(cells);
        let new_bytes = cold.heap_allocated_bytes();
        if new_bytes < hot_bytes && new_bytes.saturating_mul(4) <= hot_bytes.saturating_mul(3) {
            self.storage = RowStorage::Cold(Box::new(cold));
            return true;
        }
        false
    }

    pub(crate) fn heap_allocated_bytes(&self) -> usize {
        let cell_bytes = self.storage.heap_allocated_bytes();
        let link_bytes = self.links.as_ref().map_or(0, |spans| {
            core::mem::size_of::<Vec<LinkSpan>>()
                .saturating_add(spans.capacity().saturating_mul(core::mem::size_of::<LinkSpan>()))
        });
        cell_bytes.saturating_add(link_bytes)
    }

    fn cols(&self) -> u16 {
        self.storage
            .len()
            .try_into()
            // we limit the number of cols to a u16 (see Size)
            .unwrap()
    }

    pub fn clear(&mut self, attrs: crate::attrs::Attrs) {
        for cell in self.ensure_hot() {
            cell.clear(attrs);
        }
        self.wrapped = false;
        self.links = None;
        self.prompt_mark = PromptMark::default();
    }

    pub fn reset(&mut self) {
        self.ensure_hot().fill(crate::Cell::new());
        self.wrapped = false;
        self.links = None;
        self.prompt_mark = PromptMark::default();
    }

    pub(crate) fn link_spans(&self) -> &[LinkSpan] {
        self.links.as_deref().map_or(&[], Vec::as_slice)
    }

    pub(crate) fn link_id_at(&self, col: u16) -> Option<u32> {
        let spans = self.links.as_deref()?;
        let idx = spans.partition_point(|span| span.end_col <= col);
        spans
            .get(idx)
            .filter(|span| span.start_col <= col && col < span.end_col)
            .map(|span| span.link_id)
    }

    pub(crate) fn set_link_range(&mut self, start_col: u16, end_col: u16, link_id: Option<u32>) {
        if start_col >= end_col {
            return;
        }
        if link_id.is_none() && self.links.is_none() {
            return;
        }
        let spans = self
            .links
            .get_or_insert_with(|| Box::new(Vec::new()));
        let mut updated = Vec::with_capacity(spans.len() + 1);
        let mut inserted = link_id.is_none();
        for span in spans.drain(..) {
            if span.end_col <= start_col {
                updated.push(span);
                continue;
            }
            if !inserted && span.start_col >= start_col {
                if let Some(id) = link_id {
                    push_merged_span(
                        &mut updated,
                        LinkSpan {
                            start_col,
                            end_col,
                            link_id: id,
                        },
                    );
                }
                inserted = true;
            }
            if span.start_col >= end_col {
                push_merged_span(&mut updated, span);
                continue;
            }
            if span.start_col < start_col {
                push_merged_span(
                    &mut updated,
                    LinkSpan {
                        start_col: span.start_col,
                        end_col: start_col,
                        link_id: span.link_id,
                    },
                );
                if !inserted {
                    if let Some(id) = link_id {
                        push_merged_span(
                            &mut updated,
                            LinkSpan {
                                start_col,
                                end_col,
                                link_id: id,
                            },
                        );
                    }
                    inserted = true;
                }
            }
            if span.end_col > end_col {
                push_merged_span(
                    &mut updated,
                    LinkSpan {
                        start_col: end_col,
                        end_col: span.end_col,
                        link_id: span.link_id,
                    },
                );
            }
        }
        if !inserted {
            if let Some(id) = link_id {
                push_merged_span(
                    &mut updated,
                    LinkSpan {
                        start_col,
                        end_col,
                        link_id: id,
                    },
                );
            }
        }
        if updated.is_empty() {
            self.links = None;
        } else {
            **spans = updated;
        }
    }

    pub(crate) fn clear_link_range(&mut self, start_col: u16, end_col: u16) {
        self.set_link_range(start_col, end_col, None);
    }

    pub(crate) const fn prompt_mark(&self) -> PromptMark {
        self.prompt_mark
    }

    pub(crate) fn prompt_mark_mut(&mut self) -> &mut PromptMark {
        &mut self.prompt_mark
    }

    pub(crate) fn merge_prompt_mark(&mut self, mark: PromptMark) {
        let prompt_after_output = mark.is_prompt_after_output()
            || (self.prompt_mark.is_output_start()
                && mark.is_prompt_start()
                && !mark.is_output_start());
        if mark.is_output_start() && !mark.is_prompt_after_output() {
            self.prompt_mark.flags &= !PromptMark::PROMPT_AFTER_OUTPUT;
        }
        self.prompt_mark.flags |= mark.flags;
        if prompt_after_output {
            self.prompt_mark.flags |= PromptMark::PROMPT_AFTER_OUTPUT;
        }
        if mark.exit_code.is_some() {
            self.prompt_mark.exit_code = mark.exit_code;
        }
    }

    pub fn get(&self, col: u16) -> Option<&crate::Cell> {
        match &self.storage {
            RowStorage::Hot(cells) => cells.get(usize::from(col)),
            RowStorage::BandedAscii(_) | RowStorage::Cold(_) => None,
        }
    }

    pub fn get_mut(&mut self, col: u16) -> Option<&mut crate::Cell> {
        self.ensure_hot().get_mut(usize::from(col))
    }

    /// Inserts empty cells without changing the size of the row.
    ///
    /// Cells at the end are dropped.
    pub fn insert(&mut self, i: u16, count: u16) {
        let cols = self.cols();
        if i >= cols {
            self.wrapped = false;
            return;
        }
        let cells_len = self.ensure_hot().len();
        let count = usize::from(count).min(cells_len - usize::from(i));
        if count == 0 {
            // Always "truncate", even when `count` is 0. However, because we
            // didn't actually insert any cells, we don't need to follow the
            // whole truncation procedure in `Self::set_truncated`; we can just
            // clear the `wrapped` flag.
            self.wrapped = false;
            return;
        }

        if self.ensure_hot()[usize::from(i)].is_wide_continuation() {
            self.clear_wide(i);
            let attrs = *self.ensure_hot()[usize::from(i)].attrs();
            self.ensure_hot()[usize::from(i)].clear(attrs);
            let clear_start = i.saturating_sub(1);
            self.clear_link_range(clear_start, i.saturating_add(1).min(cols));
        }

        let slice = &mut self.ensure_hot()[usize::from(i)..];
        slice.rotate_right(count);
        slice[..count].fill(crate::Cell::new());
        if let Some(spans) = &mut self.links {
            let shift = u16::try_from(count).unwrap_or(u16::MAX);
            let mut updated = Vec::with_capacity(spans.len() + 1);
            for span in spans.drain(..) {
                if span.end_col <= i {
                    push_merged_span(&mut updated, span);
                } else if span.start_col < i {
                    push_merged_span(
                        &mut updated,
                        LinkSpan {
                            start_col: span.start_col,
                            end_col: i,
                            link_id: span.link_id,
                        },
                    );
                    let shifted_start = i.saturating_add(shift);
                    let shifted_end = span.end_col.saturating_add(shift).min(cols);
                    if shifted_start < shifted_end {
                        push_merged_span(
                            &mut updated,
                            LinkSpan {
                                start_col: shifted_start,
                                end_col: shifted_end,
                                link_id: span.link_id,
                            },
                        );
                    }
                } else {
                    let shifted_start = span.start_col.saturating_add(shift);
                    let shifted_end = span.end_col.saturating_add(shift).min(cols);
                    if shifted_start < shifted_end {
                        push_merged_span(
                            &mut updated,
                            LinkSpan {
                                start_col: shifted_start,
                                end_col: shifted_end,
                                link_id: span.link_id,
                            },
                        );
                    }
                }
            }
            if updated.is_empty() {
                self.links = None;
            } else {
                **spans = updated;
            }
        }
        self.set_truncated();
    }

    /// Removes cells without changing the size of the row.
    ///
    /// Empty cells are added to the end.
    pub fn remove(&mut self, range: core::ops::Range<u16>) {
        self.wrapped = false;
        let cols = self.cols();
        let end = range.end.min(cols);
        if range.start >= end {
            return;
        }

        let split_left =
            range.start > 0 && self.ensure_hot()[usize::from(range.start)].is_wide_continuation();
        let last = end - 1;
        let split_right = end < cols && self.ensure_hot()[usize::from(last)].is_wide();

        self.clear_wide(range.start);
        if last != range.start {
            self.clear_wide(last);
        }
        if split_left {
            self.clear_link_range(range.start - 1, range.start);
        }
        if split_right {
            self.clear_link_range(end, end.saturating_add(1).min(cols));
        }

        let count = usize::from(end - range.start);
        let slice = &mut self.ensure_hot()[usize::from(range.start)..];
        slice[..count].fill(crate::Cell::new());
        slice.rotate_left(count);
        if let Some(spans) = &mut self.links {
            let shift = end - range.start;
            let mut updated = Vec::with_capacity(spans.len());
            for span in spans.drain(..) {
                if span.end_col <= range.start {
                    push_merged_span(&mut updated, span);
                } else if span.start_col >= end {
                    push_merged_span(
                        &mut updated,
                        LinkSpan {
                            start_col: span.start_col - shift,
                            end_col: span.end_col - shift,
                            link_id: span.link_id,
                        },
                    );
                } else {
                    if span.start_col < range.start {
                        push_merged_span(
                            &mut updated,
                            LinkSpan {
                                start_col: span.start_col,
                                end_col: range.start,
                                link_id: span.link_id,
                            },
                        );
                    }
                    if span.end_col > end {
                        push_merged_span(
                            &mut updated,
                            LinkSpan {
                                start_col: range.start,
                                end_col: span.end_col - shift,
                                link_id: span.link_id,
                            },
                        );
                    }
                }
            }
            if updated.is_empty() {
                self.links = None;
            } else {
                **spans = updated;
            }
        }
    }

    pub fn erase(&mut self, i: u16, attrs: crate::attrs::Attrs) {
        let wide = self.ensure_hot()[usize::from(i)].is_wide();
        let wide_continuation = self.ensure_hot()[usize::from(i)].is_wide_continuation();
        self.clear_wide(i);
        self.ensure_hot()[usize::from(i)].clear(attrs);
        let cols = self.cols();
        if wide {
            self.clear_link_range(i, i.saturating_add(2).min(cols));
        } else if wide_continuation && i > 0 {
            self.clear_link_range(i - 1, i.saturating_add(1).min(cols));
        } else {
            self.clear_link_range(i, i.saturating_add(1).min(cols));
        }
        // `wide` is captured pre-erase on purpose: a 2-wide char occupies the
        // logical last column at cols() - 2. saturating_sub guards the
        // degenerate case of an orphaned wide cell in a one-column row, where
        // cols() - 2 would underflow.
        if i == cols.saturating_sub(if wide { 2 } else { 1 }) {
            self.wrapped = false;
        }
    }

    pub fn truncate(&mut self, len: u16) {
        self.ensure_hot().truncate(usize::from(len));
        self.clear_link_range(len, u16::MAX);
        self.set_truncated();
    }

    fn set_truncated(&mut self) {
        self.wrapped = false;
        let cleared_last = if let Some(last_cell) = self.ensure_hot().last_mut() {
            if last_cell.is_wide() {
                last_cell.clear(*last_cell.attrs());
                true
            } else {
                false
            }
        } else {
            false
        };
        if cleared_last {
            let last_col = self.cols().saturating_sub(1);
            self.clear_link_range(last_col, u16::MAX);
        }
    }

    fn grow_unchecked(&mut self, len: u16, cell: crate::Cell) {
        let cells = self.ensure_hot();
        debug_assert!(cells.len() < usize::from(len));
        cells.resize(len.into(), cell);
        self.wrapped = false;
    }

    pub fn resize(&mut self, len: u16, cell: crate::Cell) {
        let current_len = self.ensure_hot().len();
        match usize::from(len).cmp(&current_len) {
            core::cmp::Ordering::Equal => {}
            core::cmp::Ordering::Less => {
                self.truncate(len);
            }
            core::cmp::Ordering::Greater => {
                self.grow_unchecked(len, cell);
            }
        }
    }

    /// Trims trailing default cells from the row.
    pub fn trim_trailing_defaults(&mut self) {
        let RowStorage::Hot(cells) = &mut self.storage else {
            return;
        };
        let excess = cells
            .iter()
            .rev()
            .take_while(|c| **c == crate::cell::Cell::DEFAULT)
            .count();
        cells.truncate(cells.len() - excess);
        cells.shrink_to_fit();
        let remaining = self.cols();
        self.clear_link_range(remaining, u16::MAX);
    }

    /// Trims trailing blank cells from the row.
    #[allow(dead_code)]
    pub fn trim(&mut self) {
        self.trim_trailing_defaults();
    }

    pub fn wrap(&mut self, wrap: bool) {
        self.wrapped = wrap;
    }

    pub fn wrapped(&self) -> bool {
        self.wrapped
    }

    pub fn clear_wide(&mut self, col: u16) {
        let col_idx = usize::from(col);
        let cells = self.ensure_hot();
        let cell = &cells[col_idx];
        let other = if cell.is_wide() {
            let next = col_idx + 1;
            if next >= cells.len() {
                // Wide char at the last column with no continuation
                // (e.g. a shrinking resize that split the pair).
                // Clear the cell in place instead of indexing past
                // the end.
                let attrs = *cells[col_idx].attrs();
                cells[col_idx].clear(attrs);
                return;
            }
            &mut cells[next]
        } else if cell.is_wide_continuation() {
            &mut cells[usize::from(col - 1)]
        } else {
            return;
        };
        other.clear(*other.attrs());
    }

    pub fn write_contents(&self, contents: &mut String, start: u16, width: u16, wrapping: bool) {
        let cells = self.materialize_cells();
        let mut prev_was_wide = false;

        let mut prev_col = start;
        for (col, cell) in cells
            .iter()
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            if cell.has_contents() {
                let gap = col.saturating_sub(prev_col);
                for _ in 0..gap {
                    contents.push(' ');
                }
                prev_col = prev_col.saturating_add(gap);

                contents.push_str(cell.contents());
                prev_col = prev_col.saturating_add(if cell.is_wide() { 2 } else { 1 });
            }
        }
        if prev_col == start && wrapping {
            contents.push('\n');
        }
    }

    pub fn write_contents_formatted(
        &self,
        contents: &mut String,
        start: u16,
        width: u16,
        row: u16,
        wrapping: bool,
        prev_pos: Option<crate::grid::Pos>,
        prev_attrs: Option<crate::attrs::Attrs>,
    ) -> (crate::grid::Pos, crate::attrs::Attrs) {
        let cells = self.materialize_cells();
        let mut prev_was_wide = false;

        let mut prev_pos = prev_pos.unwrap_or_else(|| {
            if wrapping {
                crate::grid::Pos {
                    row: row - 1,
                    col: self.cols(),
                }
            } else {
                crate::grid::Pos { row, col: start }
            }
        });
        let mut prev_attrs = prev_attrs.unwrap_or_default();

        let first_cell = &cells[usize::from(start)];
        if wrapping && first_cell == &crate::cell::Cell::DEFAULT {
            let default_attrs = crate::cell::Cell::DEFAULT.attrs();
            if prev_attrs != *default_attrs {
                default_attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *default_attrs;
            }
            contents.push(' ');
            crate::term::Backspace.write_buf(contents);
            crate::term::EraseChar::new(1).write_buf(contents);
            prev_pos = crate::grid::Pos { row, col: 0 };
        }

        let mut erase: Option<(u16, &crate::attrs::Attrs)> = None;
        for (col, cell) in cells
            .iter()
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            let pos = crate::grid::Pos { row, col };

            if let Some((prev_col, attrs)) = erase {
                if cell.has_contents() || cell.attrs() != attrs {
                    let new_pos = crate::grid::Pos { row, col: prev_col };
                    if wrapping && prev_pos.row + 1 == new_pos.row && prev_pos.col >= self.cols() {
                        if new_pos.col > 0 {
                            contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                        } else {
                            contents.push(' ');
                            crate::term::Backspace.write_buf(contents);
                        }
                    } else {
                        crate::term::MoveFromTo::new(prev_pos, new_pos).write_buf(contents);
                    }
                    prev_pos = new_pos;
                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }
                    crate::term::EraseChar::new(pos.col - prev_col).write_buf(contents);
                    erase = None;
                }
            }

            if *cell != crate::cell::Cell::DEFAULT {
                let attrs = cell.attrs();
                if cell.has_contents() {
                    if pos != prev_pos {
                        if !wrapping
                            || prev_pos.row + 1 != pos.row
                            || prev_pos.col < self.cols() - u16::from(cell.is_wide())
                            || pos.col != 0
                        {
                            crate::term::MoveFromTo::new(prev_pos, pos).write_buf(contents);
                        }
                        prev_pos = pos;
                    }

                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }

                    prev_pos.col += if cell.is_wide() { 2 } else { 1 };
                    let cell_contents = cell.contents();
                    contents.push_str(cell_contents);
                } else if erase.is_none() {
                    erase = Some((pos.col, attrs));
                }
            }
        }
        if let Some((prev_col, attrs)) = erase {
            let new_pos = crate::grid::Pos { row, col: prev_col };
            if wrapping && prev_pos.row + 1 == new_pos.row && prev_pos.col >= self.cols() {
                if new_pos.col > 0 {
                    contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                } else {
                    contents.push(' ');
                    crate::term::Backspace.write_buf(contents);
                }
            } else {
                crate::term::MoveFromTo::new(prev_pos, new_pos).write_buf(contents);
            }
            prev_pos = new_pos;
            if &prev_attrs != attrs {
                attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *attrs;
            }
            crate::term::ClearRowForward.write_buf(contents);
        }

        (prev_pos, prev_attrs)
    }

    pub fn write_contents_formatted_basic(
        &self,
        writer: &mut impl alloc::fmt::Write,
        current_attrs: &mut crate::attrs::Attrs,
    ) -> alloc::fmt::Result {
        let cells = self.materialize_cells();
        let mut prev_was_wide = false;
        let mut num_empty = 0;

        for cell in cells.iter() {
            if core::mem::take(&mut prev_was_wide) {
                continue;
            }
            prev_was_wide = cell.is_wide();

            if *cell == crate::cell::Cell::DEFAULT {
                num_empty += 1;
                continue;
            }

            for _ in 0..core::mem::take(&mut num_empty) {
                writer.write_char(' ')?;
            }

            let new_attrs = *cell.attrs();
            new_attrs.write_escape_code_diff_fmt(writer, current_attrs)?;
            *current_attrs = new_attrs;
            if cell.has_contents() {
                writer.write_str(cell.contents())?;
            } else {
                writer.write_char(' ')?;
            }
        }
        Ok(())
    }

    // while it's true that most of the logic in this is identical to
    // write_contents_formatted, i can't figure out how to break out the
    // common parts without making things noticeably slower.
    pub fn write_contents_diff(
        &self,
        contents: &mut String,
        prev: &Self,
        start: u16,
        width: u16,
        row: u16,
        wrapping: bool,
        prev_wrapping: bool,
        mut prev_pos: crate::grid::Pos,
        mut prev_attrs: crate::attrs::Attrs,
    ) -> (crate::grid::Pos, crate::attrs::Attrs) {
        let cells = self.materialize_cells();
        let prev_cells = prev.materialize_cells();
        let mut prev_was_wide = false;

        let first_cell = &cells[usize::from(start)];
        let prev_first_cell = &prev_cells[usize::from(start)];
        if wrapping
            && !prev_wrapping
            && first_cell == prev_first_cell
            && prev_pos.row + 1 == row
            && prev_pos.col >= self.cols() - u16::from(prev_first_cell.is_wide())
        {
            let first_cell_attrs = first_cell.attrs();
            if &prev_attrs != first_cell_attrs {
                first_cell_attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *first_cell_attrs;
            }
            let mut cell_contents = prev_first_cell.contents();
            let need_erase = if cell_contents.is_empty() {
                cell_contents = " ";
                true
            } else {
                false
            };
            contents.push_str(cell_contents);
            crate::term::Backspace.write_buf(contents);
            if prev_first_cell.is_wide() {
                crate::term::Backspace.write_buf(contents);
            }
            if need_erase {
                crate::term::EraseChar::new(1).write_buf(contents);
            }
            prev_pos = crate::grid::Pos { row, col: 0 };
        }

        let mut erase: Option<(u16, &crate::attrs::Attrs)> = None;
        for (col, (cell, prev_cell)) in cells
            .iter()
            .zip(prev_cells.iter())
            .enumerate()
            .skip(usize::from(start))
            .take(usize::from(width))
        {
            if prev_was_wide {
                prev_was_wide = false;
                continue;
            }
            prev_was_wide = cell.is_wide();

            // we limit the number of cols to a u16 (see Size)
            let col: u16 = col.try_into().unwrap();
            let pos = crate::grid::Pos { row, col };

            if let Some((prev_col, attrs)) = erase {
                if cell.has_contents() || cell.attrs() != attrs {
                    let new_pos = crate::grid::Pos { row, col: prev_col };
                    if wrapping && prev_pos.row + 1 == new_pos.row && prev_pos.col >= self.cols() {
                        if new_pos.col > 0 {
                            contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                        } else {
                            contents.push(' ');
                            crate::term::Backspace.write_buf(contents);
                        }
                    } else {
                        crate::term::MoveFromTo::new(prev_pos, new_pos).write_buf(contents);
                    }
                    prev_pos = new_pos;
                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }
                    crate::term::EraseChar::new(pos.col - prev_col).write_buf(contents);
                    erase = None;
                }
            }

            if cell != prev_cell {
                let attrs = cell.attrs();
                if cell.has_contents() {
                    if pos != prev_pos {
                        if !wrapping
                            || prev_pos.row + 1 != pos.row
                            || prev_pos.col < self.cols() - u16::from(cell.is_wide())
                            || pos.col != 0
                        {
                            crate::term::MoveFromTo::new(prev_pos, pos).write_buf(contents);
                        }
                        prev_pos = pos;
                    }

                    if &prev_attrs != attrs {
                        attrs.write_escape_code_diff(contents, &prev_attrs);
                        prev_attrs = *attrs;
                    }

                    prev_pos.col += if cell.is_wide() { 2 } else { 1 };
                    contents.push_str(cell.contents());
                } else if erase.is_none() {
                    erase = Some((pos.col, attrs));
                }
            }
        }
        if let Some((prev_col, attrs)) = erase {
            let new_pos = crate::grid::Pos { row, col: prev_col };
            if wrapping && prev_pos.row + 1 == new_pos.row && prev_pos.col >= self.cols() {
                if new_pos.col > 0 {
                    contents.push_str(&" ".repeat(usize::from(new_pos.col)));
                } else {
                    contents.push(' ');
                    crate::term::Backspace.write_buf(contents);
                }
            } else {
                crate::term::MoveFromTo::new(prev_pos, new_pos).write_buf(contents);
            }
            prev_pos = new_pos;
            if &prev_attrs != attrs {
                attrs.write_escape_code_diff(contents, &prev_attrs);
                prev_attrs = *attrs;
            }
            crate::term::ClearRowForward.write_buf(contents);
        }

        // if this row is going from wrapped to not wrapped, we need to erase
        // and redraw the last character to break wrapping. if this row is
        // wrapped, we need to redraw the last character without erasing it to
        // position the cursor after the end of the line correctly so that
        // drawing the next line can just start writing and be wrapped.
        if (!self.wrapped && prev.wrapped) || (!prev.wrapped && self.wrapped) {
            let end_pos = if cells[usize::from(self.cols() - 1)].is_wide_continuation() {
                crate::grid::Pos {
                    row,
                    col: self.cols() - 2,
                }
            } else {
                crate::grid::Pos {
                    row,
                    col: self.cols() - 1,
                }
            };
            crate::term::MoveFromTo::new(prev_pos, end_pos).write_buf(contents);
            prev_pos = end_pos;
            if !self.wrapped {
                crate::term::EraseChar::new(1).write_buf(contents);
            }
            let end_cell = &cells[usize::from(end_pos.col)];
            if end_cell.has_contents() {
                let attrs = end_cell.attrs();
                if &prev_attrs != attrs {
                    attrs.write_escape_code_diff(contents, &prev_attrs);
                    prev_attrs = *attrs;
                }
                contents.push_str(end_cell.contents());
                prev_pos.col += if end_cell.is_wide() { 2 } else { 1 };
            }
        }

        (prev_pos, prev_attrs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // An orphaned wide cell (wide flag set, no continuation) in a
    // one-column row must not make Row::erase underflow when it derives the
    // logical last column as cols() - 2. Covers the Copilot review note on
    // the clear_wide OOB fix: clear_wide itself was hardened, but its caller
    // erase computed cols() - 2 == 1 - 2 from the captured `wide` value.
    #[test]
    fn erase_wide_cell_in_one_column_row_does_not_underflow() {
        let attrs = crate::attrs::Attrs::default();
        let mut row = Row::new(1);
        // A 2-wide char in the only column: a wide cell with no room for a
        // continuation cell.
        row.get_mut(0).unwrap().set('中', attrs);
        assert!(row.get(0).unwrap().is_wide());

        row.erase(0, attrs);

        let cell = row.get(0).unwrap();
        assert!(!cell.is_wide(), "erased cell must no longer be wide");
        assert!(!cell.has_contents(), "erased cell must be empty");
    }

    #[test]
    fn insert_and_remove_splitting_wide_chars_clear_partner_cells_and_links() {
        let attrs = crate::attrs::Attrs::default();
        let mut row = Row::new(8);
        row.get_mut(1).unwrap().set('界', attrs);
        row.get_mut(2).unwrap().set_wide_continuation(true);
        row.get_mut(3).unwrap().set('世', attrs);
        row.get_mut(4).unwrap().set_wide_continuation(true);
        row.set_link_range(1, 5, Some(7));

        row.insert(2, 1);
        assert!(!row.get(1).unwrap().is_wide());
        assert!(!row.get(1).unwrap().has_contents());
        assert!(!row.get(2).unwrap().is_wide_continuation());
        assert!(!row.get(3).unwrap().is_wide_continuation());
        assert_eq!(row.link_id_at(1), None);
        assert_eq!(row.link_id_at(2), None);
        assert_eq!(row.link_id_at(3), None);
        assert_eq!(row.link_id_at(4), Some(7));
        assert_eq!(row.link_id_at(5), Some(7));

        row.remove(4..5);
        assert!(!row.get(4).unwrap().is_wide());
        assert!(!row.get(4).unwrap().is_wide_continuation());
        assert!(!row.get(4).unwrap().has_contents());
        assert_eq!(row.link_id_at(4), None);
        assert!(row.link_spans().is_empty());

        let mut row2 = Row::new(6);
        row2.get_mut(1).unwrap().set('界', attrs);
        row2.get_mut(2).unwrap().set_wide_continuation(true);
        row2.set_link_range(1, 3, Some(9));
        row2.remove(2..3);
        assert!(!row2.get(1).unwrap().is_wide());
        assert!(!row2.get(1).unwrap().has_contents());
        assert_eq!(row2.link_id_at(1), None);
        assert!(row2.link_spans().is_empty());
    }
}
