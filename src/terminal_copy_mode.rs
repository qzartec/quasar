use eframe::egui;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisualKind {
    #[default]
    None,
    Char,
    Line,
    Block,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyModeState {
    pub abs_row: usize,
    pub col: u16,
    pub visual: VisualKind,
    pub anchor: Option<(usize, u16)>,
    pub search_query: Option<String>,
    pub search_backward: bool,
    search_input: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyModeAction {
    Consumed,
    YankAndExit(String),
    Exit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Punct,
}

impl CopyModeState {
    pub fn is_toggle_shortcut(key: egui::Key, mods: egui::Modifiers) -> bool {
        (mods.ctrl || mods.command) && mods.shift && !mods.alt && key == egui::Key::X
    }

    pub fn enter(screen: &vt100::Screen) -> Self {
        let (rows, cols) = screen_dims(screen);
        let view_top = viewport_start(screen);
        let (cursor_row, cursor_col) = screen.cursor_position();
        let vis_row = cursor_row.min(rows.saturating_sub(1));
        let col = glyph_start(screen, vis_row, cursor_col.min(cols.saturating_sub(1)));
        Self {
            abs_row: view_top + usize::from(vis_row),
            col,
            visual: VisualKind::None,
            anchor: None,
            search_query: None,
            search_backward: false,
            search_input: false,
        }
    }

    pub fn is_search_input_active(&self) -> bool {
        self.search_input
    }

    pub fn freeze_scrollback_on_output(
        screen: &mut vt100::Screen,
        previous_history_position: usize,
    ) {
        let delta = screen
            .history_position()
            .saturating_sub(previous_history_position);
        if delta > 0 {
            screen.set_scrollback(screen.scrollback().saturating_add(delta));
        }
    }

    pub fn desired_scrollback(&self, screen: &vt100::Screen) -> usize {
        let (rows, _) = screen_dims(screen);
        let history = screen.history_position();
        let view_top = viewport_start(screen);
        let view_bottom = view_top + usize::from(rows.saturating_sub(1));
        if self.abs_row < view_top {
            history.saturating_sub(self.abs_row).min(screen.scrollback_len())
        } else if self.abs_row > view_bottom {
            let new_top = self
                .abs_row
                .saturating_sub(usize::from(rows.saturating_sub(1)));
            history.saturating_sub(new_top).min(screen.scrollback_len())
        } else {
            screen.scrollback()
        }
    }

    pub fn selection_bounds(&self) -> Option<((usize, u16), (usize, u16), VisualKind)> {
        if self.visual == VisualKind::None {
            return None;
        }
        let anchor = self.anchor.unwrap_or((self.abs_row, self.col));
        let cursor = (self.abs_row, self.col);
        match self.visual {
            VisualKind::None => None,
            VisualKind::Char => Some((anchor.min(cursor), anchor.max(cursor), VisualKind::Char)),
            VisualKind::Line => Some((
                (anchor.0.min(cursor.0), 0),
                (anchor.0.max(cursor.0), u16::MAX),
                VisualKind::Line,
            )),
            VisualKind::Block => Some((
                (anchor.0.min(cursor.0), anchor.1.min(cursor.1)),
                (anchor.0.max(cursor.0), anchor.1.max(cursor.1)),
                VisualKind::Block,
            )),
        }
    }

    pub fn selection_bounds_clamped(
        &self,
        cols: u16,
    ) -> Option<((usize, u16), (usize, u16), VisualKind)> {
        let (first, last, kind) = self.selection_bounds()?;
        let max_col = cols.saturating_sub(1);
        Some((
            (first.0, first.1.min(max_col)),
            (last.0, last.1.min(max_col)),
            kind,
        ))
    }

    pub(crate) fn to_history_selection(
        &self,
        screen: &vt100::Screen,
    ) -> Option<crate::terminal_selection::HistorySelection> {
        let (_, cols) = screen_dims(screen);
        let (first, last, kind) = self.selection_bounds_clamped(cols)?;
        let mut selection = crate::terminal_selection::HistorySelection::new(
            screen,
            (0, 0),
            (0, 0),
            kind == VisualKind::Block,
        );
        selection.anchor = first;
        selection.end = last;
        Some(selection)
    }

    pub fn handle_key(
        &mut self,
        screen: &vt100::Screen,
        key: egui::Key,
        text: Option<&str>,
        mods: egui::Modifiers,
    ) -> CopyModeAction {
        if self.search_input {
            return self.handle_search_input(screen, key, text);
        }

        if mods.ctrl || mods.command {
            return match key {
                egui::Key::U => {
                    self.move_half_page(screen, true);
                    CopyModeAction::Consumed
                }
                egui::Key::D => {
                    self.move_half_page(screen, false);
                    CopyModeAction::Consumed
                }
                egui::Key::V => {
                    self.toggle_visual(VisualKind::Block);
                    CopyModeAction::Consumed
                }
                _ => CopyModeAction::Consumed,
            };
        }

        match key {
            egui::Key::Escape => return CopyModeAction::Exit,
            egui::Key::Enter => return CopyModeAction::YankAndExit(self.yank_text(screen)),
            egui::Key::ArrowLeft => {
                self.step_left(screen);
                return CopyModeAction::Consumed;
            }
            egui::Key::ArrowRight => {
                self.step_right(screen);
                return CopyModeAction::Consumed;
            }
            egui::Key::ArrowUp => {
                self.move_vertical(screen, -1);
                return CopyModeAction::Consumed;
            }
            egui::Key::ArrowDown => {
                self.move_vertical(screen, 1);
                return CopyModeAction::Consumed;
            }
            egui::Key::Home => {
                self.col = 0;
                return CopyModeAction::Consumed;
            }
            egui::Key::End => {
                self.move_line_end(screen);
                return CopyModeAction::Consumed;
            }
            egui::Key::PageUp => {
                self.move_full_page(screen, true);
                return CopyModeAction::Consumed;
            }
            egui::Key::PageDown => {
                self.move_full_page(screen, false);
                return CopyModeAction::Consumed;
            }
            _ => {}
        }

        let ch = text
            .and_then(|value| value.chars().next())
            .or_else(|| key_to_command_char(key, mods.shift));

        match ch {
            Some('h') => self.step_left(screen),
            Some('l') => self.step_right(screen),
            Some('k') => self.move_vertical(screen, -1),
            Some('j') => self.move_vertical(screen, 1),
            Some('w') => self.move_word_forward(screen),
            Some('b') => self.move_word_backward(screen),
            Some('e') => self.move_word_end(screen),
            Some('0') => self.col = 0,
            Some('^') => self.move_first_non_blank(screen),
            Some('$') => self.move_line_end(screen),
            Some('g') => self.move_top(screen),
            Some('G') => self.move_bottom(screen),
            Some('[') => self.jump_prompt(screen, true),
            Some(']') => self.jump_prompt(screen, false),
            Some('v') => self.toggle_visual(VisualKind::Char),
            Some('V') => self.toggle_visual(VisualKind::Line),
            Some('y') => return CopyModeAction::YankAndExit(self.yank_text(screen)),
            Some('/') => {
                self.search_input = true;
                self.search_backward = false;
                self.search_query = Some(String::new());
            }
            Some('?') => {
                self.search_input = true;
                self.search_backward = true;
                self.search_query = Some(String::new());
            }
            Some('n') => {
                self.jump_search(screen, self.search_backward);
            }
            Some('N') => {
                self.jump_search(screen, !self.search_backward);
            }
            Some('u') => {
                self.jump_latest_token(screen);
            }
            Some('q') => return CopyModeAction::Exit,
            _ => {}
        }
        CopyModeAction::Consumed
    }

    fn handle_search_input(
        &mut self,
        screen: &vt100::Screen,
        key: egui::Key,
        text: Option<&str>,
    ) -> CopyModeAction {
        match key {
            egui::Key::Escape => {
                self.search_input = false;
                self.search_query = None;
            }
            egui::Key::Enter => {
                self.search_input = false;
                if self
                    .search_query
                    .as_deref()
                    .is_some_and(|query| !query.is_empty())
                {
                    self.jump_search(screen, self.search_backward);
                }
            }
            egui::Key::Backspace => {
                if let Some(query) = &mut self.search_query {
                    query.pop();
                }
            }
            _ => {
                if let Some(value) = text {
                    let query = self.search_query.get_or_insert_with(String::new);
                    for ch in value.chars() {
                        if !ch.is_control() && query.len() < 256 {
                            query.push(ch);
                        }
                    }
                }
            }
        }
        CopyModeAction::Consumed
    }

    fn toggle_visual(&mut self, kind: VisualKind) {
        if self.visual == kind {
            self.visual = VisualKind::None;
            self.anchor = None;
        } else {
            self.visual = kind;
            if self.anchor.is_none() {
                self.anchor = Some((self.abs_row, self.col));
            }
        }
    }

    fn snap_col(&mut self, screen: &vt100::Screen) {
        let (_, cols) = screen_dims(screen);
        self.col = self.col.min(cols.saturating_sub(1));
        self.col = abs_glyph_start(screen, self.abs_row, self.col);
    }

    fn step_left(&mut self, screen: &vt100::Screen) {
        if self.col == 0 {
            return;
        }
        let target = self.col.saturating_sub(1);
        self.col = abs_glyph_start(screen, self.abs_row, target);
    }

    fn step_right(&mut self, screen: &vt100::Screen) {
        let (_, cols) = screen_dims(screen);
        let max_col = cols.saturating_sub(1);
        if self.col >= max_col {
            return;
        }
        let current = abs_glyph_start(screen, self.abs_row, self.col);
        let width = if screen
            .visit_row_at_abs(self.abs_row, |cells, _| {
                cells
                    .get(usize::from(current))
                    .is_some_and(vt100::Cell::is_wide)
            })
            .unwrap_or(false)
        {
            2
        } else {
            1
        };
        let next = current.saturating_add(width);
        if next <= max_col {
            self.col = abs_glyph_start(screen, self.abs_row, next);
        } else {
            self.col = current;
        }
    }

    fn move_vertical(&mut self, screen: &vt100::Screen, delta: isize) {
        let (min_row, max_row) = abs_row_bounds(screen);
        let next = if delta < 0 {
            self.abs_row.saturating_sub(delta.unsigned_abs()).max(min_row)
        } else {
            self.abs_row.saturating_add(delta as usize).min(max_row)
        };
        self.abs_row = next;
        self.snap_col(screen);
    }

    fn move_half_page(&mut self, screen: &vt100::Screen, up: bool) {
        let (rows, _) = screen_dims(screen);
        let step = (rows / 2).max(1) as isize;
        self.move_vertical(screen, if up { -step } else { step });
    }

    fn move_full_page(&mut self, screen: &vt100::Screen, up: bool) {
        let (rows, _) = screen_dims(screen);
        let step = rows.max(1) as isize;
        self.move_vertical(screen, if up { -step } else { step });
    }

    fn move_top(&mut self, screen: &vt100::Screen) {
        let (min_row, _) = abs_row_bounds(screen);
        self.abs_row = min_row;
        self.col = 0;
    }

    fn move_bottom(&mut self, screen: &vt100::Screen) {
        let (_, max_row) = abs_row_bounds(screen);
        self.abs_row = max_row;
        self.col = 0;
    }

    fn move_first_non_blank(&mut self, screen: &vt100::Screen) {
        let (_, cols) = screen_dims(screen);
        let found = screen
            .visit_row_at_abs(self.abs_row, |cells, _| {
                let limit = cells.len().min(usize::from(cols));
                for (idx, cell) in cells.iter().take(limit).enumerate() {
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    if !cell.contents().trim().is_empty() {
                        return Some(idx as u16);
                    }
                }
                None
            })
            .flatten();
        self.col = found.unwrap_or(0);
    }

    fn move_line_end(&mut self, screen: &vt100::Screen) {
        let (_, cols) = screen_dims(screen);
        let found = screen
            .visit_row_at_abs(self.abs_row, |cells, _| {
                let limit = cells.len().min(usize::from(cols));
                for idx in (0..limit).rev() {
                    let cell = &cells[idx];
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    if !cell.contents().trim().is_empty() {
                        return Some(idx as u16);
                    }
                }
                None
            })
            .flatten();
        self.col = found.unwrap_or(0);
    }

    fn move_word_forward(&mut self, screen: &vt100::Screen) {
        let (rows, _) = screen_dims(screen);
        let view_top = viewport_start(screen);
        let Some(start_vis) = visible_row_for(screen, self.abs_row) else {
            return;
        };
        let cells = row_cells(screen, start_vis);
        if let Some(cur_idx) = cells.iter().position(|(c, _)| *c >= self.col) {
            let start_class = cells[cur_idx].1;
            let mut idx = cur_idx + 1;
            if start_class != CharClass::Space {
                while idx < cells.len() && cells[idx].1 == start_class {
                    idx += 1;
                }
            }
            while idx < cells.len() && cells[idx].1 == CharClass::Space {
                idx += 1;
            }
            if idx < cells.len() {
                self.col = cells[idx].0;
                return;
            }
        }
        for next_vis in (start_vis + 1)..rows {
            let next_cells = row_cells(screen, next_vis);
            if let Some((col, _)) = next_cells.into_iter().find(|(_, cls)| *cls != CharClass::Space)
            {
                self.abs_row = view_top + usize::from(next_vis);
                self.col = col;
                return;
            }
        }
    }

    fn move_word_backward(&mut self, screen: &vt100::Screen) {
        let view_top = viewport_start(screen);
        let Some(start_vis) = visible_row_for(screen, self.abs_row) else {
            return;
        };
        let cells = row_cells(screen, start_vis);
        let cur_idx = cells
            .iter()
            .rposition(|(c, _)| *c <= self.col)
            .unwrap_or(0);
        if cur_idx > 0 {
            let mut idx = cur_idx - 1;
            while idx > 0 && cells[idx].1 == CharClass::Space {
                idx -= 1;
            }
            if cells[idx].1 != CharClass::Space {
                let target_class = cells[idx].1;
                while idx > 0 && cells[idx - 1].1 == target_class {
                    idx -= 1;
                }
                self.col = cells[idx].0;
                return;
            }
        }
        for prev_vis in (0..start_vis).rev() {
            let prev_cells = row_cells(screen, prev_vis);
            if let Some(mut idx) = prev_cells.iter().rposition(|(_, cls)| *cls != CharClass::Space)
            {
                let target_class = prev_cells[idx].1;
                while idx > 0 && prev_cells[idx - 1].1 == target_class {
                    idx -= 1;
                }
                self.abs_row = view_top + usize::from(prev_vis);
                self.col = prev_cells[idx].0;
                return;
            }
        }
    }

    fn move_word_end(&mut self, screen: &vt100::Screen) {
        let (rows, _) = screen_dims(screen);
        let view_top = viewport_start(screen);
        let Some(start_vis) = visible_row_for(screen, self.abs_row) else {
            return;
        };
        let cells = row_cells(screen, start_vis);
        if let Some(cur_idx) = cells.iter().position(|(c, _)| *c >= self.col) {
            let mut idx = cur_idx + 1;
            while idx < cells.len() && cells[idx].1 == CharClass::Space {
                idx += 1;
            }
            if idx < cells.len() {
                let target_class = cells[idx].1;
                while idx + 1 < cells.len() && cells[idx + 1].1 == target_class {
                    idx += 1;
                }
                self.col = cells[idx].0;
                return;
            }
        }
        for next_vis in (start_vis + 1)..rows {
            let next_cells = row_cells(screen, next_vis);
            if let Some(mut idx) = next_cells.iter().position(|(_, cls)| *cls != CharClass::Space)
            {
                let target_class = next_cells[idx].1;
                while idx + 1 < next_cells.len() && next_cells[idx + 1].1 == target_class {
                    idx += 1;
                }
                self.abs_row = view_top + usize::from(next_vis);
                self.col = next_cells[idx].0;
                return;
            }
        }
    }

    fn jump_prompt(&mut self, screen: &vt100::Screen, backward: bool) {
        let (min_row, max_row) = abs_row_bounds(screen);
        if backward {
            let limit = self.abs_row.min(max_row.saturating_add(1));
            for abs_r in (min_row..limit).rev() {
                if screen.prompt_mark_at_abs(abs_r).is_prompt_start() {
                    self.abs_row = abs_r;
                    self.col = 0;
                    return;
                }
            }
        } else {
            let start = self.abs_row.saturating_add(1).max(min_row);
            for abs_r in start..=max_row {
                if screen.prompt_mark_at_abs(abs_r).is_prompt_start() {
                    self.abs_row = abs_r;
                    self.col = 0;
                    return;
                }
            }
        }
    }

    fn jump_search(&mut self, screen: &vt100::Screen, backward: bool) {
        let Some(query) = self.search_query.as_deref() else {
            return;
        };
        if query.is_empty() {
            return;
        }
        let needle = query.to_lowercase();
        let (min_row, max_row) = abs_row_bounds(screen);
        let mut hits: Vec<(usize, u16)> = Vec::new();
        for abs_row in min_row..=max_row {
            let (text, col_map) = abs_row_text_with_cols(screen, abs_row, false);
            for (byte_idx, _) in text.match_indices(&needle) {
                if let Some(&col) = col_map.get(byte_idx) {
                    hits.push((abs_row, col));
                }
            }
        }
        if hits.is_empty() {
            return;
        }
        let cursor = (self.abs_row, self.col);
        let chosen = if backward {
            hits.iter()
                .rev()
                .find(|&&pos| pos < cursor)
                .copied()
                .unwrap_or(*hits.last().unwrap())
        } else {
            hits.iter()
                .find(|&&pos| pos > cursor)
                .copied()
                .unwrap_or(hits[0])
        };
        self.abs_row = chosen.0;
        self.col = chosen.1;
    }

    fn jump_latest_token(&mut self, screen: &vt100::Screen) {
        let tokens = extract_visible_tokens(screen);
        if tokens.is_empty() {
            return;
        }
        let cursor = (self.abs_row, self.col);
        let chosen = tokens
            .iter()
            .rev()
            .find(|&&pos| pos < cursor)
            .copied()
            .unwrap_or(*tokens.last().unwrap());
        self.abs_row = chosen.0;
        self.col = chosen.1;
    }

    fn yank_text(&self, screen: &vt100::Screen) -> String {
        let (_, cols) = screen_dims(screen);
        let max_col = cols.saturating_sub(1);
        let (min_abs, max_abs) = abs_row_bounds(screen);
        match self.visual {
            VisualKind::None => {
                if self.abs_row < min_abs || self.abs_row > max_abs {
                    return String::new();
                }
                extract_abs_row_slice(screen, self.abs_row, 0, max_col)
            }
            VisualKind::Line => {
                let (first, last, _) = self.selection_bounds().unwrap();
                let start = first.0.max(min_abs);
                let end = last.0.min(max_abs);
                if start > end {
                    return String::new();
                }
                let mut out = String::new();
                for abs_r in start..=end {
                    if abs_r > start && !screen.row_wrapped_at_abs(abs_r - 1) {
                        out.push('\n');
                    }
                    out.push_str(&extract_abs_row_slice(screen, abs_r, 0, max_col));
                }
                out
            }
            VisualKind::Char => {
                let (first, last, _) = self.selection_bounds().unwrap();
                let start_abs = first.0.max(min_abs);
                let end_abs = last.0.min(max_abs);
                if start_abs > end_abs {
                    return String::new();
                }
                let mut out = String::new();
                for abs_r in start_abs..=end_abs {
                    let row_start = if abs_r == start_abs {
                        abs_glyph_start(screen, abs_r, first.1.min(max_col))
                    } else {
                        0
                    };
                    let row_end_excl = if abs_r == end_abs {
                        let mut end_col = last.1.min(max_col);
                        if screen
                            .visit_row_at_abs(abs_r, |cells, _| {
                                cells
                                    .get(usize::from(end_col))
                                    .is_some_and(vt100::Cell::is_wide)
                            })
                            .unwrap_or(false)
                        {
                            end_col = (end_col + 1).min(max_col);
                        }
                        (end_col + 1).min(cols)
                    } else {
                        cols
                    };
                    if let Some(piece) = screen.row_text_at_abs(abs_r, row_start, row_end_excl) {
                        out.push_str(&piece);
                    }
                    if abs_r < end_abs && !screen.row_wrapped_at_abs(abs_r) {
                        out.push('\n');
                    }
                }
                out
            }
            VisualKind::Block => {
                let (first, last, _) = self.selection_bounds().unwrap();
                let start_abs = first.0.max(min_abs);
                let end_abs = last.0.min(max_abs);
                if start_abs > end_abs {
                    return String::new();
                }
                let left_col = first.1.min(max_col);
                let right_col = last.1.min(max_col);
                let mut out = String::new();
                for abs_r in start_abs..=end_abs {
                    if abs_r > start_abs {
                        out.push('\n');
                    }
                    out.push_str(&extract_abs_row_slice(screen, abs_r, left_col, right_col));
                }
                out
            }
        }
    }
}

fn screen_dims(screen: &vt100::Screen) -> (u16, u16) {
    let (rows, cols) = screen.size();
    (rows.get(), cols.get())
}

fn viewport_start(screen: &vt100::Screen) -> usize {
    screen.history_position().saturating_sub(screen.scrollback())
}

fn abs_row_bounds(screen: &vt100::Screen) -> (usize, usize) {
    let (rows, _) = screen_dims(screen);
    let history = screen.history_position();
    let min_row = history.saturating_sub(screen.scrollback_len());
    let max_row = history + usize::from(rows.saturating_sub(1));
    (min_row, max_row)
}

fn visible_row_for(screen: &vt100::Screen, abs_row: usize) -> Option<u16> {
    let (rows, _) = screen_dims(screen);
    let view_top = viewport_start(screen);
    if abs_row < view_top {
        return None;
    }
    let offset = abs_row - view_top;
    if offset < usize::from(rows) {
        Some(offset as u16)
    } else {
        None
    }
}

pub fn glyph_start(screen: &vt100::Screen, row: u16, col: u16) -> u16 {
    if screen
        .cell(row, col)
        .is_some_and(vt100::Cell::is_wide_continuation)
    {
        col.saturating_sub(1)
    } else {
        col
    }
}

fn classify_cell(contents: &str) -> CharClass {
    let Some(first) = contents.chars().next() else {
        return CharClass::Space;
    };
    if first.is_whitespace() {
        CharClass::Space
    } else if first.is_alphanumeric() || first == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

fn row_cells(screen: &vt100::Screen, vis_row: u16) -> Vec<(u16, CharClass)> {
    let (_, cols) = screen_dims(screen);
    let mut out = Vec::with_capacity(usize::from(cols));
    for col in 0..cols {
        let Some(cell) = screen.cell(vis_row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        out.push((col, classify_cell(cell.contents())));
    }
    out
}

fn abs_glyph_start(screen: &vt100::Screen, abs_row: usize, col: u16) -> u16 {
    if screen
        .visit_row_at_abs(abs_row, |cells, _| {
            cells
                .get(usize::from(col))
                .is_some_and(vt100::Cell::is_wide_continuation)
        })
        .unwrap_or(false)
    {
        col.saturating_sub(1)
    } else {
        col
    }
}

fn extract_abs_row_slice(screen: &vt100::Screen, abs_row: usize, left: u16, right: u16) -> String {
    screen
        .visit_row_at_abs(abs_row, |cells, _| {
            let mut out = String::new();
            let mut prev = None;
            for col in left..=right {
                let start = if cells
                    .get(usize::from(col))
                    .is_some_and(vt100::Cell::is_wide_continuation)
                {
                    col.saturating_sub(1)
                } else {
                    col
                };
                if prev == Some(start) {
                    continue;
                }
                prev = Some(start);
                match cells.get(usize::from(start)) {
                    Some(cell) if cell.is_wide_continuation() => {}
                    Some(cell) if cell.has_contents() => out.push_str(cell.contents()),
                    _ => out.push(' '),
                }
            }
            out.trim_end().to_owned()
        })
        .unwrap_or_default()
}

fn abs_row_text_with_cols(
    screen: &vt100::Screen,
    abs_row: usize,
    exact_case: bool,
) -> (String, Vec<u16>) {
    let (_, cols) = screen_dims(screen);
    screen
        .visit_row_at_abs(abs_row, |cells, _| {
            let mut text = String::new();
            let mut col_map = Vec::new();
            let limit = cells.len().min(usize::from(cols));
            for col in 0..limit {
                let cell = &cells[col];
                if cell.is_wide_continuation() {
                    continue;
                }
                let raw = cell.contents();
                let piece = if raw.is_empty() {
                    " ".to_owned()
                } else if exact_case {
                    raw.to_owned()
                } else {
                    raw.to_lowercase()
                };
                col_map.extend(std::iter::repeat_n(col as u16, piece.len()));
                text.push_str(&piece);
            }
            (text, col_map)
        })
        .unwrap_or_default()
}

fn visible_row_text_with_cols(
    screen: &vt100::Screen,
    vis_row: u16,
    exact_case: bool,
) -> (String, Vec<u16>) {
    let (_, cols) = screen_dims(screen);
    let mut text = String::new();
    let mut col_map = Vec::new();
    for col in 0..cols {
        let Some(cell) = screen.cell(vis_row, col) else {
            break;
        };
        if cell.is_wide_continuation() {
            continue;
        }
        let raw = cell.contents();
        let piece = if raw.is_empty() {
            " ".to_owned()
        } else if exact_case {
            raw.to_owned()
        } else {
            raw.to_lowercase()
        };
        col_map.extend(std::iter::repeat_n(col, piece.len()));
        text.push_str(&piece);
    }
    (text, col_map)
}

fn token_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?:https?|ssh|sftp|ftp)://[^\s'"<>)\]]+|\b(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?::\d{1,5})?\b|(?:~/|[A-Za-z]:\\|/)[A-Za-z0-9._/\\:+-]+"#,
        )
        .unwrap()
    })
}

fn extract_visible_tokens(screen: &vt100::Screen) -> Vec<(usize, u16)> {
    let (rows, _) = screen_dims(screen);
    let view_top = viewport_start(screen);
    let re = token_regex();
    let mut tokens: Vec<(usize, u16)> = Vec::new();
    for vis_row in 0..rows {
        let abs_row = view_top + usize::from(vis_row);
        for span in screen.row_link_spans(vis_row) {
            tokens.push((abs_row, glyph_start(screen, vis_row, span.start_col)));
        }
        let (text, col_map) = visible_row_text_with_cols(screen, vis_row, true);
        for matched in re.find_iter(&text) {
            if let Some(&col) = col_map.get(matched.start()) {
                tokens.push((abs_row, glyph_start(screen, vis_row, col)));
            }
        }
    }
    tokens.sort_unstable();
    tokens.dedup();
    tokens
}

fn key_to_command_char(key: egui::Key, shift: bool) -> Option<char> {
    match (key, shift) {
        (egui::Key::H, false) => Some('h'),
        (egui::Key::J, false) => Some('j'),
        (egui::Key::K, false) => Some('k'),
        (egui::Key::L, false) => Some('l'),
        (egui::Key::W, false) => Some('w'),
        (egui::Key::B, false) => Some('b'),
        (egui::Key::E, false) => Some('e'),
        (egui::Key::Num0, false) => Some('0'),
        (egui::Key::Num6, true) => Some('^'),
        (egui::Key::Num4, true) => Some('$'),
        (egui::Key::G, false) => Some('g'),
        (egui::Key::G, true) => Some('G'),
        (egui::Key::OpenBracket, false) => Some('['),
        (egui::Key::CloseBracket, false) => Some(']'),
        (egui::Key::V, false) => Some('v'),
        (egui::Key::V, true) => Some('V'),
        (egui::Key::Y, false) => Some('y'),
        (egui::Key::Slash, false) => Some('/'),
        (egui::Key::Slash, true) => Some('?'),
        (egui::Key::N, false) => Some('n'),
        (egui::Key::N, true) => Some('N'),
        (egui::Key::U, false) => Some('u'),
        (egui::Key::Q, false) => Some('q'),
        _ => None,
    }
}


