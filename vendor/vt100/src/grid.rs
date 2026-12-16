use crate::term::BufWrite as _;
use alloc::{string::String, vec::Vec};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grid {
    size: Size,
    pos: Pos,
    saved_pos: Pos,
    saved_cursor_valid: bool,
    rows: Vec<crate::row::Row>,
    scroll_top: u16,
    scroll_bottom: u16,
    origin_mode: bool,
    saved_origin_mode: bool,
    scrollback: Option<ScrollbackState>,
    resize_requested: Size,
    resize_refused: bool,
}
#[derive(Clone, Debug, Eq)]
struct ScrollbackState {
    rows: alloc::collections::VecDeque<crate::row::Row>,
    capacity: usize,
    offset: usize,
    /// The number of rows of scrollback there *would* be if the scrollback
    /// capacity were unlimited.
    unbounded_len: usize,
    compaction_cursor: usize,
}

impl PartialEq for ScrollbackState {
    fn eq(&self, other: &Self) -> bool {
        self.rows == other.rows
            && self.capacity == other.capacity
            && self.offset == other.offset
            && self.unbounded_len == other.unbounded_len
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Scrollback {
    Disabled,
    Enabled { capacity: usize },
}

impl Grid {
    pub fn new(size: Size, scrollback: Scrollback) -> Self {
        let scrollback = match scrollback {
            Scrollback::Disabled => None,
            Scrollback::Enabled { capacity } => Some(ScrollbackState {
                rows: alloc::collections::VecDeque::new(),
                capacity,
                offset: 0,
                unbounded_len: 0,
                compaction_cursor: 0,
            }),
        };
        Self {
            size,
            pos: Pos::default(),
            saved_pos: Pos::default(),
            saved_cursor_valid: false,
            rows: Vec::new(),
            scroll_top: 0,
            scroll_bottom: size.rows() - 1,
            origin_mode: false,
            saved_origin_mode: false,
            scrollback,
            resize_requested: size,
            resize_refused: false,
        }
    }

    pub fn allocate_rows(&mut self) {
        if self.rows.is_empty() {
            self.rows.resize_with(usize::from(self.size.rows()), || {
                crate::row::Row::new(self.size.cols())
            });
        }
    }

    pub fn clear(&mut self) {
        self.pos = Pos::default();
        self.saved_pos = Pos::default();
        self.saved_cursor_valid = false;
        for row in self.drawing_rows_mut() {
            row.reset();
        }
        self.scroll_top = 0;
        self.scroll_bottom = self.size.rows() - 1;
        self.origin_mode = false;
        self.saved_origin_mode = false;
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn set_size<F>(&mut self, size: Size, mut on_row: F)
    where
        F: FnMut(&crate::row::Row),
    {
        self.resize_requested = size;
        self.resize_refused = false;
        if size == self.size {
            return;
        }
        if self.scrollback.is_some() && !self.rows.is_empty() {
            if let Some(reflowed) = self.reflowed(size, &mut on_row) {
                *self = reflowed;
                return;
            }
            // Unsafe projection is refused, not applied: all current cells,
            // cursors, history and future writes remain on the actual old grid.
            self.resize_refused = true;
            return;
        }
        self.set_size_fixed(size, on_row);
    }
    pub fn resize_reflow_fallback(&self) -> bool {
        self.resize_refused
    }
    pub fn resize_request(&self) -> Size {
        self.resize_requested
    }
    fn reflowed<F>(&self, size: Size, on_row: &mut F) -> Option<Self>
    where
        F: FnMut(&crate::row::Row),
    {
        use alloc::collections::VecDeque;
        let history = self.scrollback.as_ref()?;
        let source: Vec<_> = history.rows.iter().chain(self.rows.iter()).collect();
        let cursor_row = history.rows.len() + usize::from(self.pos.row);
        let saved_row = history.rows.len() + usize::from(self.saved_pos.row);
        let anchor = history.rows.len().saturating_sub(history.offset);
        let last = source
            .iter()
            .enumerate()
            .rfind(|(index, row)| {
                *index == cursor_row
                    || *index == saved_row
                    || !row.prompt_mark().is_empty()
                    || !row.link_spans().is_empty()
                    || row
                        .materialize_cells()
                        .iter()
                        .any(|cell| *cell != crate::Cell::DEFAULT)
            })
            .map(|(index, _)| index)?;
        let bound = history.capacity.checked_add(usize::from(size.rows()))?;
        let mut packed = VecDeque::new();
        let mut emitted = 0usize;
        let mut mapped_cursor = None;
        let mut mapped_saved = None;
        let mut mapped_anchor = None;
        let mut source_ends = Vec::with_capacity(last + 1);
        let mut at = 0usize;
        while at <= last {
            let line_emit_start = emitted;
            let mut cells = Vec::new();
            let mut markers = Vec::new();
            let mut old_ends = Vec::new();
            let mut row_marks = Vec::new();
            let mut row_links = Vec::new();
            loop {
                let row = source[at];
                let row_cell_start = cells.len();
                let mark = row.prompt_mark();
                if !mark.is_empty() {
                    row_marks.push(mark);
                }
                for span in row.link_spans() {
                    row_links.push((
                        row_cell_start.saturating_add(usize::from(span.start_col)),
                        row_cell_start.saturating_add(usize::from(span.end_col)),
                        span.link_id,
                    ));
                }
                let row_cells = row.materialize_cells();
                let mut length = row_cells
                    .iter()
                    .enumerate()
                    .filter(|(_, cell)| **cell != crate::Cell::DEFAULT)
                    .map(|(column, _)| column + 1)
                    .last()
                    .unwrap_or(0);
                for (which, index, pos) in
                    [(0, cursor_row, self.pos), (1, saved_row, self.saved_pos)]
                {
                    if at == index {
                        length = length.max(usize::from(pos.col));
                        markers.push((
                            which,
                            cells.len() + usize::from(pos.col),
                            pos.col == self.size.cols(),
                        ));
                    }
                }
                if at == anchor {
                    markers.push((2, cells.len(), false));
                }
                cells.extend(row_cells.iter().take(length).cloned());
                cells.resize(
                    cells.len().max(old_ends.last().copied().unwrap_or(0)),
                    crate::Cell::DEFAULT,
                );
                // Cursor may be on virtual blank cells beyond the trimmed history row.
                let row_start = old_ends.last().copied().unwrap_or(0);
                if cells.len() < row_start + length {
                    cells.resize(row_start + length, crate::Cell::DEFAULT);
                }
                old_ends.push(cells.len());
                let continues = row.wrapped() && at < last;
                at += 1;
                if !continues {
                    break;
                }
            }
            let mut positions = Vec::with_capacity(cells.len() + 1);
            positions.resize(cells.len() + 1, (emitted, 0u16));
            let mut current = Vec::new();
            let mut offset = 0usize;
            while offset < cells.len() {
                let width = if cells[offset].is_wide() { 2 } else { 1 };
                if width > usize::from(size.cols()) {
                    return None;
                }
                if cells[offset].is_wide()
                    && (offset + 1 >= cells.len() || !cells[offset + 1].is_wide_continuation())
                {
                    return None;
                }
                if cells[offset].is_wide_continuation() {
                    return None;
                }
                if current.len() + width > usize::from(size.cols()) {
                    packed.push_back(crate::row::Row::reflow(core::mem::take(&mut current), true));
                    emitted = emitted.checked_add(1)?;
                    if packed.len() > bound {
                        packed.pop_front();
                    }
                }
                for part in 0..width {
                    positions[offset + part] = (emitted, (current.len() + part) as u16);
                }
                current.extend(cells[offset..offset + width].iter().cloned());
                offset += width;
                positions[offset] = (emitted, current.len() as u16);
            }
            for (which, offset, pending) in markers {
                let mut mapped = *positions.get(offset)?;
                if pending && offset > 0 && mapped.1 == 0 {
                    let previous = positions[offset - 1];
                    if previous.1 + 1 == size.cols() {
                        mapped = (previous.0, size.cols());
                    }
                }
                match which {
                    0 => mapped_cursor = Some(mapped),
                    1 => mapped_saved = Some(mapped),
                    _ => mapped_anchor = Some(mapped),
                }
            }
            for end in old_ends {
                source_ends.push(positions[end].0);
            }
            packed.push_back(crate::row::Row::reflow(current, false));
            emitted = emitted.checked_add(1)?;
            if packed.len() > bound {
                packed.pop_front();
            }
            let dropped_so_far = emitted.saturating_sub(packed.len());
            if !row_marks.is_empty() && line_emit_start >= dropped_so_far {
                if let Some(target_row) = packed.get_mut(line_emit_start - dropped_so_far) {
                    for mark in row_marks {
                        target_row.merge_prompt_mark(mark);
                    }
                }
            }
            for (span_start, span_end, link_id) in row_links {
                let limit = span_end.min(cells.len());
                let mut idx = span_start;
                while idx < limit {
                    let (target_emitted, start_col) = positions[idx];
                    let mut end_col = start_col.saturating_add(1);
                    idx += 1;
                    while idx < limit {
                        let (next_emitted, next_col) = positions[idx];
                        if next_emitted == target_emitted && next_col == end_col {
                            end_col = end_col.saturating_add(1);
                            idx += 1;
                        } else {
                            break;
                        }
                    }
                    if target_emitted >= dropped_so_far {
                        if let Some(target_row) = packed.get_mut(target_emitted - dropped_so_far) {
                            target_row.set_link_range(start_col, end_col, Some(link_id));
                        }
                    }
                }
            }
        }
        let cursor = mapped_cursor?;
        let saved = mapped_saved?;
        // Trailing nonblank content below the logical cursor must all remain visible.
        let viewport_start = emitted.saturating_sub(usize::from(size.rows()));
        if cursor.0 < viewport_start || (self.saved_cursor_valid && saved.0 < viewport_start) {
            return None;
        }
        let dropped = emitted.saturating_sub(packed.len());
        let history_len = packed.len().saturating_sub(usize::from(size.rows()));
        let mut result = self.clone();
        result.resize_requested = size;
        result.resize_refused = false;
        result.rows = packed.split_off(history_len).into_iter().collect();
        for row in &mut result.rows {
            row.pad_reflow(size.cols());
        }
        result.rows.resize_with(usize::from(size.rows()), || {
            crate::row::Row::new(size.cols())
        });
        let new_history = result.scrollback.as_mut()?;
        new_history.rows = packed;
        new_history.compaction_cursor = 0;
        new_history.unbounded_len = history
            .unbounded_len
            .saturating_sub(history.rows.len())
            .saturating_add(viewport_start);
        new_history.offset = if history.offset == 0 {
            0
        } else {
            viewport_start
                .saturating_sub(mapped_anchor?.0)
                .min(new_history.rows.len())
        };
        result.size = size;
        result.scroll_top = 0;
        result.scroll_bottom = size.rows() - 1;
        result.pos = Pos {
            row: (cursor.0 - viewport_start) as u16,
            col: cursor.1,
        };
        // A saved cursor evicted by the configured history bound is clamped to
        // the oldest visible position, matching the fixed-grid resize policy.
        result.saved_pos = Pos {
            row: saved
                .0
                .saturating_sub(viewport_start)
                .min(usize::from(size.rows() - 1)) as u16,
            col: saved.1.min(size.cols()),
        };
        for (index, end) in source_ends.into_iter().enumerate().take(history.rows.len()) {
            if end < dropped {
                on_row(source[index]);
            }
        }
        Some(result)
    }

    fn set_size_fixed<F>(&mut self, size: Size, on_row: F)
    where
        F: FnMut(&crate::row::Row),
    {
        // xterm always resets the scroll region and scrollback offset when the
        // screen is resized.
        self.scroll_top = 0;
        self.scroll_bottom = self.size.rows() - 1;
        if let Some(scrollback) = &mut self.scrollback {
            scrollback.offset = 0;
        }

        let new_row = || crate::row::Row::new(size.cols());
        let diff = self.size.rows().abs_diff(size.rows());
        // `rows` might be empty if this is the alternate screen and the rows
        // haven't been allocated (Self::allocate_rows) yet.
        let is_empty = self.rows.is_empty();
        let pos_diff = if is_empty {
            0
        } else if size.rows() < self.size.rows() {
            let num_excess_bottom = self.size.rows() - self.pos.row - 1;
            let num_pushed = diff.saturating_sub(num_excess_bottom);
            self.scroll_up(num_pushed, on_row);
            self.rows.truncate(size.rows().into());
            num_pushed
        } else if let Some(scrollback) = &mut self.scrollback {
            let num_pulled = u16::try_from(scrollback.unbounded_len)
                .unwrap_or(u16::MAX)
                .min(diff);
            // Number of rows actually pulled from scrollback.
            let num_pulled_scrollback = scrollback.rows.len().min(num_pulled.into());
            // Number of blank rows inserted at the top, because our scrollback
            // buffer isn't as large as the theoretical amount of scrollback
            // an unbounded terminal would have.
            let num_pulled_blank = usize::from(num_pulled) - num_pulled_scrollback;
            let pulled = core::iter::repeat_with(new_row)
                .take(num_pulled_blank)
                .chain(
                    scrollback
                        .rows
                        .drain(scrollback.rows.len() - num_pulled_scrollback..),
                );
            self.rows.splice(0..0, pulled);
            self.rows.resize_with(size.rows().into(), new_row);
            scrollback.unbounded_len -= usize::from(num_pulled);
            scrollback.compaction_cursor =
                scrollback.compaction_cursor.min(scrollback.rows.len());
            num_pulled
        } else {
            self.rows.resize_with(size.rows().into(), new_row);
            0
        };

        if let Some(row) = self.rows.last_mut() {
            // The last row is maintained to always be a valid row
            row.wrap(false);
        }
        for row in &mut self.rows {
            row.resize(size.cols(), crate::Cell::new());
        }

        // Maintain the cursor position relative to the bottom-left corner of
        // the screen.
        if size.rows() < self.size.rows() {
            self.pos.row = self.pos.row.saturating_sub(pos_diff);
            self.saved_pos.row = self
                .saved_pos
                .row
                .saturating_sub(pos_diff)
                .min(size.rows() - 1);
        } else {
            self.pos.row += pos_diff;
            self.saved_pos.row += pos_diff;
        }

        self.pos.col = self.pos.col.min(size.cols() - 1);
        self.saved_pos.col = self.saved_pos.col.min(size.cols() - 1);
        self.scroll_bottom = size.rows() - 1;
        self.size = size;

        if !is_empty {
            debug_assert_eq!(self.rows.len(), usize::from(self.size.rows()));
        }
        debug_assert!(self.pos.row < self.size.rows());
        debug_assert!(self.pos.col < self.size.cols());
        debug_assert!(self.saved_pos.row < self.size.rows());
        debug_assert!(self.saved_pos.col < self.size.cols());
    }

    pub fn pos(&self) -> Pos {
        self.pos
    }

    pub fn set_pos(&mut self, mut pos: Pos) {
        if self.origin_mode {
            pos.row = pos.row.saturating_add(self.scroll_top);
        }
        self.pos = pos;
        self.row_clamp_top(self.origin_mode);
        self.row_clamp_bottom(self.origin_mode);
        self.col_clamp();
    }

    pub fn save_cursor(&mut self) {
        self.saved_cursor_valid = true;
        self.saved_pos = self.pos;
        self.saved_origin_mode = self.origin_mode;
    }

    pub fn restore_cursor(&mut self) {
        self.pos = self.saved_pos;
        self.origin_mode = self.saved_origin_mode;
        self.saved_cursor_valid = false;
    }

    pub fn visible_rows(&self) -> impl Iterator<Item = &crate::row::Row> {
        self.scrollback
            .as_ref()
            .map(|s| s.rows.iter().skip(s.rows.len() - s.offset))
            .into_iter()
            .flatten()
            .chain(&self.rows)
            .take(self.rows.len())
    }

    pub fn drawing_rows(&self) -> impl Iterator<Item = &crate::row::Row> {
        self.rows.iter()
    }

    pub fn drawing_rows_mut(&mut self) -> impl Iterator<Item = &mut crate::row::Row> {
        self.rows.iter_mut()
    }

    pub fn visible_row(&self, row: u16) -> Option<&crate::row::Row> {
        self.visible_rows().nth(usize::from(row))
    }

    pub fn drawing_row(&self, row: u16) -> Option<&crate::row::Row> {
        self.drawing_rows().nth(usize::from(row))
    }

    pub fn drawing_row_mut(&mut self, row: u16) -> Option<&mut crate::row::Row> {
        self.drawing_rows_mut().nth(usize::from(row))
    }

    pub fn current_row_mut(&mut self) -> &mut crate::row::Row {
        self.drawing_row_mut(self.pos.row)
            // we assume self.pos.row is always valid
            .unwrap()
    }

    pub fn visible_cell(&self, pos: Pos) -> Option<&crate::Cell> {
        self.visible_row(pos.row).and_then(|r| r.get(pos.col))
    }

    pub fn drawing_cell(&self, pos: Pos) -> Option<&crate::Cell> {
        self.drawing_row(pos.row).and_then(|r| r.get(pos.col))
    }

    pub fn drawing_cell_mut(&mut self, pos: Pos) -> Option<&mut crate::Cell> {
        self.drawing_row_mut(pos.row)
            .and_then(|r| r.get_mut(pos.col))
    }

    pub fn scrollback_capacity(&self) -> usize {
        self.scrollback.as_ref().map_or(0, |s| s.capacity)
    }
    pub fn set_scrollback_capacity(&mut self, capacity: usize) -> bool {
        let Some(history) = &mut self.scrollback else {
            return false;
        };
        if history.capacity == capacity {
            return false;
        }
        history.capacity = capacity;
        let overflow = history.rows.len().saturating_sub(capacity);
        history.rows.drain(..overflow);
        history.compaction_cursor = history
            .compaction_cursor
            .saturating_sub(overflow)
            .min(history.rows.len());
        history.offset = history.offset.min(history.rows.len());
        true
    }

    pub fn history_position(&self) -> usize {
        self.scrollback.as_ref().map_or(0, |s| s.unbounded_len)
    }

    pub fn scrollback_len(&self) -> usize {
        self.scrollback.as_ref().map_or(0, |s| s.rows.len())
    }

    pub fn scrollback(&self) -> usize {
        self.scrollback.as_ref().map_or(0, |s| s.offset)
    }

    pub fn all_rows_len(&self) -> usize {
        self.scrollback_len().saturating_add(self.rows.len())
    }

    pub fn row_by_stored_index(&self, idx: usize) -> Option<&crate::row::Row> {
        if let Some(scrollback) = &self.scrollback {
            if idx < scrollback.rows.len() {
                return scrollback.rows.get(idx);
            }
            self.rows.get(idx - scrollback.rows.len())
        } else {
            self.rows.get(idx)
        }
    }

    pub fn row_by_abs_index_mut(&mut self, abs_row: usize) -> Option<&mut crate::row::Row> {
        let live_start = self.history_position();
        if abs_row >= live_start {
            return self.rows.get_mut(abs_row - live_start);
        }
        let scrollback = self.scrollback.as_mut()?;
        let min_stored = live_start.saturating_sub(scrollback.rows.len());
        if abs_row < min_stored {
            return None;
        }
        scrollback.rows.get_mut(abs_row - min_stored)
    }

    pub fn current_abs_row(&self) -> usize {
        self.history_position()
            .saturating_add(usize::from(self.pos.row))
    }

    /// Ensures every visible row of scrollback is at least the width of the
    /// screen.
    fn grow_visible_scrollback(scrollback: &mut ScrollbackState, size: Size) {
        let scrollback_len = scrollback.rows.len();
        let vis_start = scrollback_len - scrollback.offset;
        let mut reheated_first: Option<usize> = None;
        for (idx, row) in scrollback
            .rows
            .iter_mut()
            .enumerate()
            .skip(vis_start)
            .take(size.rows().into())
        {
            if !row.is_hot() && reheated_first.is_none() {
                reheated_first = Some(idx);
            }
            // Viewing trimmed history padding must not turn a soft wrap
            // into a hard line break.
            row.pad_reflow(size.cols());
        }
        if let Some(first) = reheated_first {
            scrollback.compaction_cursor = scrollback.compaction_cursor.min(first);
        }
    }

    pub fn compact_scrollback(&mut self, keep_hot_recent: usize, max_rows_budget: usize) -> usize {
        if max_rows_budget == 0 {
            return 0;
        }
        let Some(scrollback) = &mut self.scrollback else {
            return 0;
        };
        let len = scrollback.rows.len();
        let eligible_end = len.saturating_sub(keep_hot_recent);
        if eligible_end == 0 {
            return 0;
        }
        let vis_start = len.saturating_sub(scrollback.offset);
        let vis_end = vis_start
            .saturating_add(usize::from(self.size.rows()))
            .min(len);
        let start = scrollback.compaction_cursor.min(eligible_end);
        let mut next_cursor = start;
        let mut skipped_visible = false;
        let mut compacted = 0_usize;
        let mut budget_used = 0_usize;
        for idx in start..eligible_end {
            if scrollback.offset > 0 && idx >= vis_start && idx < vis_end {
                skipped_visible = true;
                continue;
            }
            let row = &mut scrollback.rows[idx];
            if !row.is_hot() || row.is_empty() {
                if !skipped_visible {
                    next_cursor = idx + 1;
                }
                continue;
            }
            budget_used += 1;
            if row.compact() {
                compacted += 1;
            }
            if !skipped_visible {
                next_cursor = idx + 1;
            }
            if budget_used >= max_rows_budget {
                break;
            }
        }
        scrollback.compaction_cursor = next_cursor;
        compacted
    }

    pub fn set_scrollback(&mut self, rows: usize) {
        let Some(scrollback) = &mut self.scrollback else {
            return;
        };
        scrollback.offset = rows.min(scrollback.rows.len());
        Self::grow_visible_scrollback(scrollback, self.size);
    }

    pub fn write_contents(&self, contents: &mut String) {
        let mut wrapping = false;
        for row in self.visible_rows() {
            row.write_contents(contents, 0, self.size.cols(), wrapping);
            if !row.wrapped() {
                contents.push('\n');
            }
            wrapping = row.wrapped();
        }

        while contents.ends_with('\n') {
            contents.truncate(contents.len() - 1);
        }
    }

    pub fn write_contents_formatted(&self, contents: &mut String) -> crate::attrs::Attrs {
        crate::term::ClearAttrs.write_buf(contents);
        crate::term::ClearScreen.write_buf(contents);

        let mut prev_attrs = crate::attrs::Attrs::default();
        let mut prev_pos = Pos::default();
        let mut wrapping = false;

        for (i, row) in self.visible_rows().enumerate() {
            // we limit the number of cols to a u16 (see Size), so
            // visible_rows() can never return more rows than will fit
            let i = i.try_into().unwrap();
            let (new_pos, new_attrs) = row.write_contents_formatted(
                contents,
                0,
                self.size.cols(),
                i,
                wrapping,
                Some(prev_pos),
                Some(prev_attrs),
            );
            prev_pos = new_pos;
            prev_attrs = new_attrs;
            wrapping = row.wrapped();
        }

        self.write_cursor_position_formatted(contents, Some(prev_pos), Some(prev_attrs));

        prev_attrs
    }

    pub fn write_contents_formatted_basic(
        &self,
        writer: &mut impl alloc::fmt::Write,
        range: crate::capture::BasicFormattedCaptureRange<'_>,
    ) -> alloc::fmt::Result {
        fn write<'a>(
            rows: impl Iterator<Item = &'a crate::row::Row>,
            writer: &mut impl alloc::fmt::Write,
            state: &mut crate::capture::BasicFormattedCaptureState,
        ) -> alloc::fmt::Result {
            rows.map(crate::capture::RowContents)
                .try_for_each(|row| row.write_formatted_basic(writer, state))
        }
        match range {
            crate::capture::BasicFormattedCaptureRange::Full(state) => {
                if let Some(scrollback) = &self.scrollback {
                    write(scrollback.rows.iter(), writer, state)?;
                }
                write(self.rows.iter(), writer, state)
            }
            crate::capture::BasicFormattedCaptureRange::Visible => write(
                self.visible_rows(),
                writer,
                &mut crate::capture::BasicFormattedCaptureState::new(),
            ),
        }
    }

    pub fn write_contents_diff(
        &self,
        contents: &mut String,
        prev: &Self,
        mut prev_attrs: crate::attrs::Attrs,
    ) -> crate::attrs::Attrs {
        let mut prev_pos = prev.pos;
        let mut wrapping = false;
        let mut prev_wrapping = false;
        for (i, (row, prev_row)) in self.visible_rows().zip(prev.visible_rows()).enumerate() {
            // we limit the number of cols to a u16 (see Size), so
            // visible_rows() can never return more rows than will fit
            let i = i.try_into().unwrap();
            let (new_pos, new_attrs) = row.write_contents_diff(
                contents,
                prev_row,
                0,
                self.size.cols(),
                i,
                wrapping,
                prev_wrapping,
                prev_pos,
                prev_attrs,
            );
            prev_pos = new_pos;
            prev_attrs = new_attrs;
            wrapping = row.wrapped();
            prev_wrapping = prev_row.wrapped();
        }

        self.write_cursor_position_formatted(contents, Some(prev_pos), Some(prev_attrs));

        prev_attrs
    }

    pub fn write_cursor_position_formatted(
        &self,
        contents: &mut String,
        prev_pos: Option<Pos>,
        prev_attrs: Option<crate::attrs::Attrs>,
    ) {
        let prev_attrs = prev_attrs.unwrap_or_default();
        // writing a character to the last column of a row doesn't wrap the
        // cursor immediately - it waits until the next character is actually
        // drawn. it is only possible for the cursor to have this kind of
        // position after drawing a character though, so if we end in this
        // position, we need to redraw the character at the end of the row.
        if prev_pos != Some(self.pos) && self.pos.col >= self.size.cols() {
            let mut pos = Pos {
                row: self.pos.row,
                col: self.size.cols() - 1,
            };
            if self
                .drawing_cell(pos)
                // we assume self.pos.row is always valid, and self.size.cols
                // - 1 is always a valid column
                .unwrap()
                .is_wide_continuation()
            {
                pos.col = self.size.cols() - 2;
            }
            let cell =
                // we assume self.pos.row is always valid, and self.size.cols
                // - 2 must be a valid column because self.size.cols - 1 is
                // always valid and we just checked that the cell at
                // self.size.cols - 1 is a wide continuation character, which
                // means that the first half of the wide character must be
                // before it
                self.drawing_cell(pos).unwrap();
            if cell.has_contents() {
                if let Some(prev_pos) = prev_pos {
                    crate::term::MoveFromTo::new(prev_pos, pos).write_buf(contents);
                } else {
                    crate::term::MoveTo::new(pos).write_buf(contents);
                }
                cell.attrs().write_escape_code_diff(contents, &prev_attrs);
                contents.push_str(cell.contents());
                prev_attrs.write_escape_code_diff(contents, cell.attrs());
            } else {
                // if the cell doesn't have contents, we can't have gotten
                // here by drawing a character in the last column. this means
                // that as far as i'm aware, we have to have reached here from
                // a newline when we were already after the end of an earlier
                // row. in the case where we are already after the end of an
                // earlier row, we can just write a few newlines, otherwise we
                // also need to do the same as above to get ourselves to after
                // the end of a row.
                let mut found = false;
                for i in (0..self.pos.row).rev() {
                    pos.row = i;
                    pos.col = self.size.cols() - 1;
                    if self
                        .drawing_cell(pos)
                        // i is always less than self.pos.row, which we assume
                        // to be always valid, so it must also be valid.
                        // self.size.cols - 1 is always a valid col.
                        .unwrap()
                        .is_wide_continuation()
                    {
                        pos.col = self.size.cols() - 2;
                    }
                    let cell = self
                        .drawing_cell(pos)
                        // i is always less than self.pos.row, which we assume
                        // to be always valid, so it must also be valid.
                        // self.size.cols - 2 is valid because self.size.cols
                        // - 1 is always valid, and col gets set to
                        // self.size.cols - 2 when the cell at self.size.cols
                        // - 1 is a wide continuation character, meaning that
                        // the first half of the wide character must be before
                        // it
                        .unwrap();
                    if cell.has_contents() {
                        if let Some(prev_pos) = prev_pos {
                            if prev_pos.row != i || prev_pos.col < self.size.cols() {
                                crate::term::MoveFromTo::new(prev_pos, pos).write_buf(contents);
                                cell.attrs().write_escape_code_diff(contents, &prev_attrs);
                                contents.push_str(cell.contents());
                                prev_attrs.write_escape_code_diff(contents, cell.attrs());
                            }
                        } else {
                            crate::term::MoveTo::new(pos).write_buf(contents);
                            cell.attrs().write_escape_code_diff(contents, &prev_attrs);
                            contents.push_str(cell.contents());
                            prev_attrs.write_escape_code_diff(contents, cell.attrs());
                        }
                        contents.push_str(&"\n".repeat(usize::from(self.pos.row - i)));
                        found = true;
                        break;
                    }
                }

                // this can happen if you get the cursor off the end of a row,
                // and then do something to clear the end of the current row
                // without moving the cursor (IL, DL, ED, EL, etc). we know
                // there can't be something in the last column because we
                // would have caught that above, so it should be safe to
                // overwrite it.
                if !found {
                    pos = Pos {
                        row: self.pos.row,
                        col: self.size.cols() - 1,
                    };
                    if let Some(prev_pos) = prev_pos {
                        crate::term::MoveFromTo::new(prev_pos, pos).write_buf(contents);
                    } else {
                        crate::term::MoveTo::new(pos).write_buf(contents);
                    }
                    contents.push(' ');
                    // we know that the cell has no contents, but it still may
                    // have drawing attributes (background color, etc)
                    let end_cell = self
                        .drawing_cell(pos)
                        // we assume self.pos.row is always valid, and
                        // self.size.cols - 1 is always a valid column
                        .unwrap();
                    end_cell
                        .attrs()
                        .write_escape_code_diff(contents, &prev_attrs);
                    crate::term::SaveCursor.write_buf(contents);
                    crate::term::Backspace.write_buf(contents);
                    crate::term::EraseChar::new(1).write_buf(contents);
                    crate::term::RestoreCursor.write_buf(contents);
                    prev_attrs.write_escape_code_diff(contents, end_cell.attrs());
                }
            }
        } else if let Some(prev_pos) = prev_pos {
            crate::term::MoveFromTo::new(prev_pos, self.pos).write_buf(contents);
        } else {
            crate::term::MoveTo::new(self.pos).write_buf(contents);
        }
    }

    pub fn erase_all(&mut self, attrs: crate::attrs::Attrs) {
        for row in self.drawing_rows_mut() {
            row.clear(attrs);
        }
    }

    pub fn erase_all_forward(&mut self, attrs: crate::attrs::Attrs) {
        let pos = self.pos;
        for row in self.drawing_rows_mut().skip(usize::from(pos.row) + 1) {
            row.clear(attrs);
        }

        self.erase_row_forward(attrs);
    }

    pub fn erase_all_backward(&mut self, attrs: crate::attrs::Attrs) {
        let pos = self.pos;
        for row in self.drawing_rows_mut().take(usize::from(pos.row)) {
            row.clear(attrs);
        }

        self.erase_row_backward(attrs);
    }

    pub fn erase_all_scrollback<F>(&mut self, mut on_row: F)
    where
        F: FnMut(&crate::row::Row),
    {
        if let Some(scrollback) = &mut self.scrollback {
            for row in scrollback.rows.drain(..) {
                on_row(&row);
            }
            scrollback.unbounded_len = 0;
            scrollback.offset = 0;
            scrollback.compaction_cursor = 0;
        }
    }

    pub fn erase_row(&mut self, attrs: crate::attrs::Attrs) {
        self.col_clamp();
        self.current_row_mut().clear(attrs);
    }

    pub fn erase_row_forward(&mut self, attrs: crate::attrs::Attrs) {
        self.col_clamp();
        let size = self.size;
        let start = self.pos.col;
        let row = self.current_row_mut();
        for col in start..size.cols() {
            row.erase(col, attrs);
        }
    }

    pub fn erase_row_backward(&mut self, attrs: crate::attrs::Attrs) {
        self.col_clamp();
        let pos = self.pos;
        let row = self.current_row_mut();
        for col in 0..=pos.col {
            row.erase(col, attrs);
        }
    }

    pub fn insert_cells(&mut self, count: u16) {
        self.col_clamp();
        let col = self.pos.col;
        let row = self.current_row_mut();
        row.insert(col, count);
    }

    pub fn delete_cells(&mut self, count: u16) {
        self.col_clamp();
        let size = self.size;
        let col = self.pos.col;
        let row = self.current_row_mut();
        row.remove(col..col.saturating_add(count).min(size.cols()));
    }

    pub fn erase_cells(&mut self, count: u16, attrs: crate::attrs::Attrs) {
        self.col_clamp();
        let size = self.size;
        let col = self.pos.col;
        let row = self.current_row_mut();
        for col in col..((col.saturating_add(count)).min(size.cols())) {
            row.erase(col, attrs);
        }
    }

    pub fn insert_lines(&mut self, count: u16) {
        if count == 0 {
            return;
        }
        if !(self.scroll_top..=self.scroll_bottom).contains(&self.pos.row) {
            return;
        }
        self.pos.col = 0;

        let between = &mut self.rows[usize::from(self.pos.row)..=usize::from(self.scroll_bottom)];
        let num_between = between.len();
        let num_removed = usize::from(count).min(num_between);
        between.rotate_right(num_removed);
        for row in &mut between[..num_removed] {
            row.reset();
        }
        // self.scroll_bottom is maintained to always be a valid row
        self.rows[usize::from(self.scroll_bottom)].wrap(false);
    }

    pub fn delete_lines(&mut self, count: u16) {
        if !(self.scroll_top..=self.scroll_bottom).contains(&self.pos.row) {
            return;
        }
        self.pos.col = 0;
        let between = &mut self.rows[usize::from(self.pos.row)..=usize::from(self.scroll_bottom)];
        let num_between = between.len();
        let num_removed = usize::from(count).min(num_between);
        for row in &mut between[..num_removed] {
            row.reset();
        }
        between.rotate_left(num_removed);
    }

    pub fn scroll_up<F>(&mut self, count: u16, mut on_row: F)
    where
        F: FnMut(&crate::row::Row),
    {
        // This can be true even when `self.scrollback` is `None`; it controls
        // whether we call the `on_row` callback.
        let scrollback_enabled = self.scroll_top == 0;
        let between =
            &mut self.rows[usize::from(self.scroll_top)..=usize::from(self.scroll_bottom)];
        let num_between = between.len();
        let count = usize::from(count).min(num_between);

        // Number of to-be-removed rows.
        let num_removed = count.min(num_between);
        let new_row = || crate::row::Row::new(self.size.cols());

        if let Some(scrollback) = self.scrollback.as_mut().filter(|_| scrollback_enabled) {
            scrollback.unbounded_len = scrollback.unbounded_len.saturating_add(num_removed);

            // Number of rows that will be pushed to the scrollback.
            let num_pushed = count.min(scrollback.capacity);

            // Scrollback length is capped at `scrollback.capacity`. These rows
            // will be lost, so just remove them now to avoid allocating.
            let scrollback_overflow =
                (scrollback.rows.len() + num_pushed).saturating_sub(scrollback.capacity);
            for row in scrollback.rows.drain(0..scrollback_overflow) {
                on_row(&row);
            }
            scrollback.compaction_cursor = scrollback
                .compaction_cursor
                .saturating_sub(scrollback_overflow);

            // Number of rows that will simply be reset rather than pushed to
            // the scrollback.
            let num_reset = num_removed - num_pushed;

            for row in &mut between[..num_reset] {
                on_row(row);
                row.reset();
            }

            scrollback
                .rows
                .extend(between[num_reset..num_removed].iter_mut().map(|row| {
                    row.trim_trailing_defaults();
                    core::mem::replace(row, new_row())
                }));

            if scrollback.offset > 0 {
                scrollback.offset = scrollback
                    .offset
                    .saturating_add(count)
                    .min(scrollback.rows.len());
            }
            Self::grow_visible_scrollback(scrollback, self.size);
        } else {
            for row in &mut between[..num_removed] {
                if scrollback_enabled {
                    on_row(row);
                }
                row.reset();
            }
        }

        // Finally, rotate the rows so the "removed" ones (which have now been
        // reset to empty) are at the bottom.
        between.rotate_left(num_removed);

        if self.saved_cursor_valid
            && self.saved_pos.row >= self.scroll_top
            && self.saved_pos.row <= self.scroll_bottom
            && usize::from(self.saved_pos.row - self.scroll_top) < num_removed
        {
            self.saved_cursor_valid = false;
        }
    }

    pub fn scroll_down(&mut self, count: u16) {
        if count == 0 {
            return;
        }

        let between =
            &mut self.rows[usize::from(self.scroll_top)..=usize::from(self.scroll_bottom)];
        let num_between = between.len();
        let num_removed = usize::from(count).min(num_between);
        between.rotate_right(num_removed);
        for row in &mut between[..num_removed] {
            row.reset();
        }
        // self.scroll_bottom is maintained to always be a valid row
        self.rows[usize::from(self.scroll_bottom)].wrap(false);
    }

    pub fn set_scroll_region(&mut self, top: u16, bottom: u16) {
        let bottom = bottom.min(self.size().rows() - 1);
        if top < bottom {
            self.scroll_top = top;
            self.scroll_bottom = bottom;
        } else {
            self.scroll_top = 0;
            self.scroll_bottom = self.size().rows() - 1;
        }
        self.pos.row = self.scroll_top;
        self.pos.col = 0;
    }

    fn in_scroll_region(&self) -> bool {
        self.pos.row >= self.scroll_top && self.pos.row <= self.scroll_bottom
    }

    pub fn set_origin_mode(&mut self, mode: bool) {
        self.origin_mode = mode;
        self.set_pos(Pos { row: 0, col: 0 });
    }

    pub fn origin_mode(&self) -> bool {
        self.origin_mode
    }

    pub fn scroll_top(&self) -> u16 {
        self.scroll_top
    }

    pub fn row_inc_clamp(&mut self, count: u16) {
        self.col_clamp();
        let in_scroll_region = self.in_scroll_region();
        self.pos.row = self.pos.row.saturating_add(count);
        self.row_clamp_bottom(in_scroll_region);
    }

    pub fn row_inc_scroll<F>(&mut self, count: u16, on_row: F) -> u16
    where
        F: FnMut(&crate::row::Row),
    {
        self.col_clamp();
        let in_scroll_region = self.in_scroll_region();
        self.pos.row = self.pos.row.saturating_add(count);
        let lines = self.row_clamp_bottom(in_scroll_region);
        if in_scroll_region {
            self.scroll_up(lines, on_row);
            lines
        } else {
            0
        }
    }

    pub fn row_dec_clamp(&mut self, count: u16) {
        self.col_clamp();
        let in_scroll_region = self.in_scroll_region();
        self.pos.row = self.pos.row.saturating_sub(count);
        self.row_clamp_top(in_scroll_region);
    }

    pub fn row_dec_scroll(&mut self, count: u16) {
        self.col_clamp();
        let in_scroll_region = self.in_scroll_region();
        // need to account for clamping by both row_clamp_top and by
        // saturating_sub
        let extra_lines = count.saturating_sub(self.pos.row);
        self.pos.row = self.pos.row.saturating_sub(count);
        let lines = self.row_clamp_top(in_scroll_region);
        self.scroll_down(lines + extra_lines);
    }

    pub fn row_set(&mut self, i: u16) {
        self.col_clamp();
        self.pos.row = i;
        self.row_clamp();
    }

    pub fn col_inc(&mut self, count: u16) {
        self.pos.col = self.pos.col.saturating_add(count);
    }

    pub fn col_inc_clamp(&mut self, count: u16) {
        self.col_clamp();
        self.pos.col = self.pos.col.saturating_add(count);
        self.col_clamp();
    }

    pub fn col_dec(&mut self, count: u16) {
        self.col_clamp();
        self.pos.col = self.pos.col.saturating_sub(count);
    }

    pub fn col_tab(&mut self) {
        self.col_clamp();
        self.pos.col -= self.pos.col % 8;
        self.pos.col = self.pos.col.saturating_add(8);
        self.col_clamp();
    }

    pub fn col_tab_count(&mut self, count: u16) {
        for _ in 0..count {
            self.col_tab();
        }
    }

    pub fn col_backtab(&mut self, count: u16) {
        self.col_clamp();
        for _ in 0..count {
            if self.pos.col == 0 {
                break;
            }
            let rem = self.pos.col % 8;
            if rem == 0 {
                self.pos.col = self.pos.col.saturating_sub(8);
            } else {
                self.pos.col -= rem;
            }
        }
    }

    pub fn col_clamp_for_width(&mut self, width: u16) {
        let max_col = self.size.cols().saturating_sub(width.max(1));
        if self.pos.col > max_col {
            self.pos.col = max_col;
        }
    }

    pub fn col_set(&mut self, i: u16) {
        self.pos.col = i;
        self.col_clamp();
    }

    pub fn col_wrap<F>(&mut self, width: u16, wrap: bool, on_row: F) -> u16
    where
        F: FnMut(&crate::row::Row),
    {
        if self.pos.col <= self.size.cols().saturating_sub(width) {
            // we haven't reached the end of the row yet
            return 0;
        }

        let mut prev_pos = self.pos;
        self.pos.col = 0;
        let scrolled = self.row_inc_scroll(1, on_row);
        if prev_pos.row == 0 && scrolled > 0 {
            // we're trying to scroll but we're already at the top of the
            // grid - this can happen when the grid height is set to 1. in
            // this case, we want to do the scrolling (via row_inc_scroll)
            // but don't want to set the wrap state (since it never makes
            // sense on a 1-height grid).
            return scrolled;
        }

        prev_pos.row = prev_pos.row.saturating_sub(scrolled);
        let new_pos = self.pos;
        if let Some(row) = self.drawing_row_mut(prev_pos.row) {
            row.wrap(wrap && prev_pos.row + 1 == new_pos.row);
        }
        scrolled
    }

    fn row_clamp_top(&mut self, limit_to_scroll_region: bool) -> u16 {
        if limit_to_scroll_region && self.pos.row < self.scroll_top {
            let rows = self.scroll_top - self.pos.row;
            self.pos.row = self.scroll_top;
            rows
        } else {
            0
        }
    }

    fn row_clamp_bottom(&mut self, limit_to_scroll_region: bool) -> u16 {
        let bottom = if limit_to_scroll_region {
            self.scroll_bottom
        } else {
            self.size.rows() - 1
        };
        if self.pos.row > bottom {
            let rows = self.pos.row - bottom;
            self.pos.row = bottom;
            rows
        } else {
            0
        }
    }

    fn row_clamp(&mut self) {
        if self.pos.row > self.size.rows() - 1 {
            self.pos.row = self.size.rows() - 1;
        }
    }

    fn col_clamp(&mut self) {
        if self.pos.col > self.size.cols() - 1 {
            self.pos.col = self.size.cols() - 1;
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Size {
    pub rows: core::num::NonZeroU16,
    pub cols: core::num::NonZeroU16,
}

impl Size {
    pub fn rows(self) -> u16 {
        self.rows.get()
    }

    pub fn cols(self) -> u16 {
        self.cols.get()
    }
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct Pos {
    pub row: u16,
    pub col: u16,
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::num::NonZeroU16;

    #[test]
    fn compact_scrollback_cursor_advances_past_uncompactable_short_rows() {
        let size = Size {
            rows: NonZeroU16::new(24).unwrap(),
            cols: NonZeroU16::new(80).unwrap(),
        };
        let mut grid = Grid::new(size, Scrollback::Enabled { capacity: 10_000 });
        grid.allocate_rows();
        let attrs = crate::attrs::Attrs::default();

        for idx in 0..8_000_usize {
            let mut row = crate::row::Row::new(80);
            if idx < 3_000 {
                row.get_mut(0).unwrap().set('}', attrs);
            } else {
                for col in 0..72_u16 {
                    row.get_mut(col).unwrap().set('A', attrs);
                }
            }
            row.trim_trailing_defaults();
            grid.scrollback.as_mut().unwrap().rows.push_back(row);
            grid.scrollback.as_mut().unwrap().unbounded_len += 1;
        }

        let mut total_compacted = 0_usize;
        for _ in 0..5 {
            total_compacted += grid.compact_scrollback(0, 2_500);
        }
        assert_eq!(total_compacted, 5_000);
        assert!(grid.row_by_stored_index(3_000).unwrap().is_banded_ascii());
        assert!(grid.row_by_stored_index(7_999).unwrap().is_banded_ascii());
        assert_eq!(grid.compact_scrollback(0, 2_500), 0);
    }
}
