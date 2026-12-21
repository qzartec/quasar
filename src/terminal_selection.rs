type Cell = (u16, u16);

#[derive(Clone, Copy)]
pub(crate) struct HistorySelection {
    pub anchor: (usize, u16),
    pub end: (usize, u16),
    pub rectangular: bool,
    alternate: bool,
}

pub(crate) fn viewport_start(screen: &vt100::Screen) -> usize {
    screen.history_position().saturating_sub(screen.scrollback())
}

impl HistorySelection {
    pub fn new(screen: &vt100::Screen, anchor: Cell, end: Cell, rectangular: bool) -> Self {
        let start = viewport_start(screen);
        Self {
            anchor: (start + usize::from(anchor.0), anchor.1),
            end: (start + usize::from(end.0), end.1),
            rectangular,
            alternate: screen.alternate_screen(),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn word_at(screen: &vt100::Screen, history_row: usize, col: u16) -> Option<Self> {
        let cols = screen.size().1.get();
        let (first, last) = screen.visit_row_at_abs(history_row, |cells, _| {
            let limit = cells.len().min(usize::from(cols));
            let mut target = usize::from(col);
            if target >= limit {
                return None;
            }
            if cells[target].is_wide_continuation() {
                target = target.checked_sub(1)?;
            }
            if !cell_is_word(cells, target) {
                return None;
            }
            let mut start = target;
            while start > 0 {
                let prev = start - 1;
                if cells[prev].is_wide_continuation() {
                    if let Some(wide_base) = prev.checked_sub(1) {
                        if cell_is_word(cells, wide_base) {
                            start = wide_base;
                            continue;
                        }
                    }
                    break;
                }
                if cell_is_word(cells, prev) {
                    start = prev;
                } else {
                    break;
                }
            }
            let mut end = target;
            if cells[end].is_wide() && end + 1 < limit && cells[end + 1].is_wide_continuation() {
                end += 1;
            }
            while end + 1 < limit {
                let next = end + 1;
                if cells[next].is_wide_continuation() {
                    end = next;
                    continue;
                }
                if cell_is_word(cells, next) {
                    end = next;
                    if cells[end].is_wide()
                        && end + 1 < limit
                        && cells[end + 1].is_wide_continuation()
                    {
                        end += 1;
                    }
                } else {
                    break;
                }
            }
            Some((start as u16, end as u16))
        })??;
        Some(Self {
            anchor: (history_row, first),
            end: (history_row, last),
            rectangular: false,
            alternate: screen.alternate_screen(),
        })
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn line_at(screen: &vt100::Screen, history_row: usize) -> Option<Self> {
        let oldest = screen.oldest_abs_row();
        let total = screen.all_rows_len();
        let end_bound = oldest.checked_add(total)?;
        if history_row < oldest || history_row >= end_bound {
            return None;
        }
        let cols = screen.size().1.get();
        if cols == 0 {
            return None;
        }
        let mut start_row = history_row;
        while start_row > oldest && screen.row_wrapped_at_abs(start_row - 1) {
            start_row -= 1;
        }
        let mut end_row = history_row;
        while end_row + 1 < end_bound && screen.row_wrapped_at_abs(end_row) {
            end_row += 1;
        }
        let mut has_any_content = false;
        for abs_row in start_row..=end_row {
            if screen
                .visit_row_at_abs(abs_row, |cells, _| {
                    cells
                        .iter()
                        .take(usize::from(cols))
                        .any(vt100::Cell::has_contents)
                })
                .unwrap_or(false)
            {
                has_any_content = true;
                break;
            }
        }
        if !has_any_content {
            return None;
        }
        Some(Self {
            anchor: (start_row, 0),
            end: (end_row, cols - 1),
            rectangular: false,
            alternate: screen.alternate_screen(),
        })
    }

    pub fn visible(self, screen: &vt100::Screen) -> Option<Selection> {
        let start = viewport_start(screen);
        self.project(
            screen,
            start,
            start,
            start + usize::from(screen.size().0.get()) - 1,
        )
    }

    fn bounds(self) -> ((usize, u16), (usize, u16)) {
        let (a, b) = (self.anchor, self.end);
        if self.rectangular {
            ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
        } else {
            (a.min(b), a.max(b))
        }
    }

    fn project(
        self,
        screen: &vt100::Screen,
        view_start: usize,
        start: usize,
        end: usize,
    ) -> Option<Selection> {
        let (first, last) = self.bounds();
        if screen.alternate_screen() != self.alternate || last.0 < start || first.0 > end {
            return None;
        }
        Some(Selection {
            anchor: (
                (first.0.max(start) - view_start) as u16,
                if self.rectangular || first.0 >= start { first.1 } else { 0 },
            ),
            end: (
                (last.0.min(end) - view_start) as u16,
                if self.rectangular || last.0 <= end { last.1 } else { screen.size().1.get() - 1 },
            ),
            rectangular: self.rectangular,
        })
    }

    pub fn text(self, screen: &mut vt100::Screen, bidi_enabled: bool) -> Option<String> {
        let (first, last) = self.bounds();
        let live = screen.history_position();
        let (rows, cols) = screen.size();
        let rows = usize::from(rows.get());
        let cols = cols.get();
        let mut start = first.0.max(live.saturating_sub(screen.scrollback_len()));
        let last = last.0.min(live + rows - 1);
        if start > last || screen.alternate_screen() != self.alternate {
            return None;
        }

        let offset = screen.scrollback();
        let mut result = String::new();
        while start <= last {
            let view_start = start.min(live);
            let end = last.min(view_start + rows - 1);
            screen.set_scrollback(live - view_start);
            let Some(selection) = self.project(screen, view_start, start, end) else {
                break;
            };
            let bidi = (self.rectangular && bidi_enabled)
                .then(|| crate::terminal_bidi::Layout::new(screen, rows as u16, cols));
            result.push_str(&selection.text(screen, cols, bidi.as_ref()));
            if end < last && (self.rectangular || !screen.row_wrapped(selection.end.0)) {
                result.push('\n');
            }
            start = end + 1;
        }
        screen.set_scrollback(offset);
        Some(result)
    }
}

pub fn copy_on_select_text(
    selection: Option<HistorySelection>,
    screen: &mut vt100::Screen,
    bidi_enabled: bool,
    copy_on_select: bool,
) -> Option<String> {
    if !copy_on_select {
        return None;
    }
    selection?
        .text(screen, bidi_enabled)
        .filter(|text| !text.is_empty())
}

#[derive(Clone, Copy)]
pub struct Selection {
    pub anchor: Cell,
    pub end: Cell,
    pub rectangular: bool,
}

impl Selection {
    

    pub fn contains(self, row: u16, column: u16) -> bool {
        let (first, last) = self.bounds();
        if self.rectangular {
            (first.0..=last.0).contains(&row) && (first.1..=last.1).contains(&column)
        } else {
            (first..=last).contains(&(row, column))
        }
    }

    fn bounds(self) -> (Cell, Cell) {
        let (a, b) = (self.anchor, self.end);
        if self.rectangular {
            ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
        } else {
            (a.min(b), a.max(b))
        }
    }

    pub fn text(
        self,
        screen: &vt100::Screen,
        columns: u16,
        bidi: Option<&crate::terminal_bidi::Layout>,
    ) -> String {
        if columns == 0 {
            return String::new();
        }
        let max_col = columns - 1;
        let (mut first, mut last) = self.bounds();
        first.1 = first.1.min(max_col);
        last.1 = last.1.min(max_col);
        if !self.rectangular {
            first.1 = glyph_start(screen, first.0, first.1);
            if screen
                .cell(last.0, last.1)
                .is_some_and(vt100::Cell::is_wide)
            {
                last.1 = last.1.saturating_add(1).min(max_col);
            }
            return screen.contents_between(
                first.0,
                first.1,
                last.0,
                last.1.saturating_add(1).min(columns),
            );
        }
        let mut text = String::new();
        for row in first.0..=last.0 {
            if row != first.0 {
                text.push('\n');
            }
            let mut previous = None;
            for visual in first.1..=last.1 {
                let logical = bidi.map_or(visual, |layout| layout.logical(row, visual));
                let column = glyph_start(screen, row, logical);
                if previous == Some(column) {
                    continue;
                }
                previous = Some(column);
                match screen.cell(row, column) {
                    Some(cell) if cell.is_wide_continuation() => {}
                    Some(cell) if cell.has_contents() => text.push_str(cell.contents()),
                    _ => text.push(' '),
                }
            }
        }
        text
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '.' | '-' | ':' | '/' | '~' | '@')
}

fn cell_is_word(cells: &[vt100::Cell], col: usize) -> bool {
    let Some(cell) = cells.get(col) else {
        return false;
    };
    let base = if cell.is_wide_continuation() {
        col.checked_sub(1).and_then(|prev| cells.get(prev))
    } else {
        Some(cell)
    };
    let Some(cell) = base else {
        return false;
    };
    let contents = cell.contents();
    !contents.is_empty() && contents.chars().next().is_some_and(is_word_char)
}

fn glyph_start(screen: &vt100::Screen, row: u16, column: u16) -> u16 {
    if screen
        .cell(row, column)
        .is_some_and(vt100::Cell::is_wide_continuation)
    {
        column.saturating_sub(1)
    } else {
        column
    }
}


