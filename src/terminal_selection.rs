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
            let selection = self.project(screen, view_start, start, end).unwrap();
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
        let (mut first, mut last) = self.bounds();
        if !self.rectangular {
            first.1 = glyph_start(screen, first.0, first.1);
            if screen
                .cell(last.0, last.1)
                .is_some_and(vt100::Cell::is_wide)
            {
                last.1 += 1;
            }
            return screen.contents_between(first.0, first.1, last.0, (last.1 + 1).min(columns));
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


