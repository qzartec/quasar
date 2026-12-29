use eframe::egui;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc, Arc,
};


const REGEX_SIZE_LIMIT: usize = 2 * 1024 * 1024;
const MAX_MATCHES: usize = 4096;
const ASYNC_SCAN_ROW_THRESHOLD: usize = 512;
const MAX_LOGICAL_LINE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchHighlight {
    pub abs_row: usize,
    pub first_col: u16,
    pub last_col: u16,
    pub is_active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Match {
    row: usize,
    first: u16,
    last: u16,
    end_row: usize,
}

struct CapturedRow {
    text: String,
    positions: Vec<(usize, u16, u16)>,
    continues: bool,
}

struct SearchJob {
    generation: u64,
    revision: u64,
    size: (u16, u16),
    maximum: usize,
    base: usize,
    rows: Vec<CapturedRow>,
    query: String,
    exact: bool,
    regex_mode: bool,
    repaint_ctx: Option<egui::Context>,
}

struct SearchResult {
    generation: u64,
    revision: u64,
    size: (u16, u16),
    maximum: usize,
    base: usize,
    found: Vec<Match>,
    capped: bool,
    error: Option<String>,
}

struct SearchWorker {
    send: mpsc::Sender<SearchJob>,
    receive: mpsc::Receiver<SearchResult>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl SearchWorker {
    fn start(active_generation: Arc<AtomicU64>) -> std::io::Result<Self> {
        let (send, jobs) = mpsc::channel::<SearchJob>();
        let (results, receive) = mpsc::channel::<SearchResult>();
        let handle = std::thread::Builder::new()
            .name("terminal-search".into())
            .spawn(move || {
                while let Ok(mut job) = jobs.recv() {
                    while let Ok(newer) = jobs.try_recv() {
                        job = newer;
                    }
                    if active_generation.load(Ordering::Acquire) != job.generation {
                        continue;
                    }
                    let outcome = scan_captured_rows(&job, Some(&active_generation));
                    let Some((found, capped, error)) = outcome else {
                        continue;
                    };
                    if active_generation.load(Ordering::Acquire) != job.generation {
                        continue;
                    }
                    let repaint_ctx = job.repaint_ctx.take();
                    if results
                        .send(SearchResult {
                            generation: job.generation,
                            revision: job.revision,
                            size: job.size,
                            maximum: job.maximum,
                            base: job.base,
                            found,
                            capped,
                            error,
                        })
                        .is_err()
                    {
                        break;
                    }
                    if let Some(ctx) = repaint_ctx {
                        ctx.request_repaint();
                    }
                }
            })?;
        Ok(Self {
            send,
            receive,
            handle: Some(handle),
        })
    }
}

impl Drop for SearchWorker {
    fn drop(&mut self) {
        let (replacement, _) = mpsc::channel();
        drop(std::mem::replace(&mut self.send, replacement));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Default)]
pub struct Search {
    open: bool,
    focus: bool,
    refocus_terminal: bool,
    query: String,
    exact: bool,
    regex_mode: bool,
    regex_error: Option<String>,
    found: Vec<Match>,
    active: Option<usize>,
    snapshot: Option<(u64, (u16, u16), usize)>,
    base: usize,
    capped: bool,
    generation: u64,
    active_generation: Arc<AtomicU64>,
    pending_generation: Option<u64>,
    pending_step: Option<i32>,
    worker: Option<SearchWorker>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOutcome {
    pub range: Option<HistoryRange>,
    pub refocus_terminal: bool,
}

pub type Selection = ((u16, u16), (u16, u16));
pub type HistoryRange = ((usize, u16), (usize, u16));

#[allow(dead_code)]
pub fn compile_search_regex(pattern: &str, exact: bool) -> Result<regex::Regex, String> {
    if pattern.is_empty() {
        return Err(crate::i18n::text("msg.9c9984a3b9f4b67c").to_owned());
    }
    if pattern.len() > 512 {
        return Err(crate::tr_format!("msg.05680abc307992a5", error = "> 512"));
    }
    let compiled = regex::RegexBuilder::new(pattern)
        .case_insensitive(!exact)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|err| crate::tr_format!("msg.05680abc307992a5", error = err))?;
    const ZERO_WIDTH_PROBES: [&str; 5] = ["", "a", "a b", "1", "\n"];
    if compiled.is_match("")
        || ZERO_WIDTH_PROBES
            .iter()
            .any(|probe| compiled.find_iter(probe).any(|matched| matched.is_empty()))
    {
        return Err(crate::i18n::text("msg.9c9984a3b9f4b67c").to_owned());
    }
    Ok(compiled)
}

#[cfg_attr(not(test), allow(dead_code))]
impl Search {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
        self.refocus_terminal = false;
    }

    #[allow(dead_code)]
    pub fn is_open(&self) -> bool {
        self.open
    }

    #[allow(dead_code)]
    pub fn query(&self) -> &str {
        &self.query
    }

    #[allow(dead_code)]
    pub fn close(&mut self) {
        if self.open {
            self.open = false;
            self.focus = false;
            self.refocus_terminal = true;
            self.cancel_pending();
        }
    }

    #[allow(dead_code)]
    pub fn take_refocus_terminal(&mut self) -> bool {
        std::mem::take(&mut self.refocus_terminal)
    }

    #[allow(dead_code)]
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    #[allow(dead_code)]
    pub fn set_regex_mode(&mut self, enabled: bool) {
        if self.regex_mode != enabled {
            self.regex_mode = enabled;
            self.invalidate();
        }
    }

    #[allow(dead_code)]
    pub fn regex_mode(&self) -> bool {
        self.regex_mode
    }

    #[allow(dead_code)]
    pub fn regex_error(&self) -> Option<&str> {
        self.regex_error.as_deref()
    }

    #[allow(dead_code)]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[allow(dead_code)]
    pub fn is_scanning(&self) -> bool {
        self.pending_generation.is_some()
    }

    #[allow(dead_code)]
    pub fn cancel_pending(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.active_generation
            .store(self.generation, Ordering::Release);
        self.pending_generation = None;
        self.pending_step = None;
    }

    fn invalidate(&mut self) {
        self.cancel_pending();
        self.snapshot = None;
        self.active = None;
        self.found.clear();
        self.regex_error = None;
    }

    #[allow(dead_code)]
    pub fn visible_highlights(
        &self,
        start_abs_row: usize,
        end_abs_row: usize,
    ) -> Vec<SearchHighlight> {
        if self.found.is_empty() || start_abs_row > end_abs_row {
            return Vec::new();
        }
        let cols_max = self
            .snapshot
            .map_or(u16::MAX, |(_, (_, cols), _)| cols.saturating_sub(1));
        let mut out = Vec::new();
        for (index, hit) in self.found.iter().enumerate() {
            let hit_start = self.base + hit.row;
            let hit_end = self.base + hit.end_row;
            if hit_end < start_abs_row || hit_start > end_abs_row {
                continue;
            }
            let is_active = self.active == Some(index);
            let from_row = hit_start.max(start_abs_row);
            let to_row = hit_end.min(end_abs_row);
            for abs_row in from_row..=to_row {
                let first_col = if abs_row == hit_start { hit.first } else { 0 };
                let last_col = if abs_row == hit_end {
                    hit.last
                } else {
                    cols_max
                };
                out.push(SearchHighlight {
                    abs_row,
                    first_col,
                    last_col,
                    is_active,
                });
            }
        }
        out
    }

    #[allow(dead_code)]
    pub fn start_async_scan(
        &mut self,
        parser: &mut crate::terminal_queries::TerminalParser,
        size: (u16, u16),
        revision: u64,
    ) -> u64 {
        self.start_async_scan_with_ctx(parser, size, revision, None)
    }

    #[allow(dead_code)]
    pub fn start_async_scan_with_ctx(
        &mut self,
        parser: &mut crate::terminal_queries::TerminalParser,
        size: (u16, u16),
        revision: u64,
        repaint_ctx: Option<egui::Context>,
    ) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        self.active_generation.store(gen, Ordering::Release);
        self.regex_error = None;
        if self.query.trim().is_empty() {
            self.found.clear();
            self.active = None;
            self.snapshot = None;
            self.pending_generation = None;
            self.pending_step = None;
            return gen;
        }
        if self.regex_mode {
            if let Err(err) = compile_search_regex(&self.query, self.exact) {
                self.regex_error = Some(err);
                self.found.clear();
                self.active = None;
                self.snapshot = None;
                self.pending_generation = None;
                self.pending_step = None;
                return gen;
            }
        }
        let (rows, maximum, base) =
            capture_rows(parser.screen(), size, self.exact || self.regex_mode);
        let job = SearchJob {
            generation: gen,
            revision,
            size,
            maximum,
            base,
            rows,
            query: self.query.clone(),
            exact: self.exact,
            regex_mode: self.regex_mode,
            repaint_ctx,
        };
        if self.worker.is_none() {
            if let Ok(worker) = SearchWorker::start(Arc::clone(&self.active_generation)) {
                self.worker = Some(worker);
            }
        }
        if let Some(worker) = &self.worker {
            if worker.send.send(job).is_ok() {
                self.pending_generation = Some(gen);
                return gen;
            }
            self.worker = None;
        }
        let (rows, maximum, base) =
            capture_rows(parser.screen(), size, self.exact || self.regex_mode);
        let fallback_job = SearchJob {
            generation: gen,
            revision,
            size,
            maximum,
            base,
            rows,
            query: self.query.clone(),
            exact: self.exact,
            regex_mode: self.regex_mode,
            repaint_ctx: None,
        };
        if let Some((found, capped, error)) = scan_captured_rows(&fallback_job, None) {
            self.found = found;
            self.capped = capped;
            self.base = base;
            self.regex_error = error;
            self.snapshot = Some((revision, size, maximum));
            self.active = (!self.found.is_empty()).then_some(self.found.len() - 1);
        }
        self.pending_generation = None;
        gen
    }

    #[allow(dead_code)]
    pub fn poll_async_and_jump(
        &mut self,
        parser: &mut crate::terminal_queries::TerminalParser,
        size: (u16, u16),
    ) -> Option<HistoryRange> {
        if !self.poll_async_results() {
            return None;
        }
        let step = self.pending_step.take()?;
        self.jump_to_match(parser, size, step, true)
    }

    #[allow(dead_code)]
    pub fn poll_async_results(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let mut updated = false;
        let mut disconnected = false;
        loop {
            match worker.receive.try_recv() {
                Ok(result) => {
                    if result.generation != self.generation {
                        continue;
                    }
                    self.found = result.found;
                    self.capped = result.capped;
                    self.base = result.base;
                    self.regex_error = result.error;
                    self.snapshot = Some((result.revision, result.size, result.maximum));
                    self.active = (!self.found.is_empty()).then_some(self.found.len() - 1);
                    self.pending_generation = None;
                    updated = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            self.worker = None;
            self.pending_generation = None;
        }
        updated
    }

    pub fn show_with_outcome(
        &mut self,
        ui: &mut egui::Ui,
        parser: &mut crate::terminal_queries::TerminalParser,
        size: (u16, u16),
        revision: u64,
    ) -> SearchOutcome {
        if !self.open {
            return SearchOutcome {
                range: None,
                refocus_terminal: self.take_refocus_terminal(),
            };
        }
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::unique("terminal-search-rendered-open"), true);
        });
        let mut async_jump = self.poll_async_and_jump(parser, size);
        let mut action = None;
        let mut close_requested = false;
        let mut keep_focus = false;
        let input_id = ui.make_persistent_id("terminal-search-query-input");
        let input_had_focus = ui.memory(|memory| memory.has_focus(input_id));
        if input_had_focus {
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                close_requested = true;
            } else if ui
                .input_mut(|input| input.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter))
            {
                action = Some(-1);
                keep_focus = true;
            } else if ui
                .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            {
                action = Some(1);
                keep_focus = true;
            }
        }
        if !close_requested && action.is_none() {
            if ui.input_mut(|input| input.consume_key(egui::Modifiers::SHIFT, egui::Key::F3)) {
                action = Some(-1);
                keep_focus |= input_had_focus;
            } else if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F3))
            {
                action = Some(1);
                keep_focus |= input_had_focus;
            }
        }
        use crate::ui_widgets::{self, Icon, CONTROL};
        let avail = (ui.max_rect().right() - ui.cursor().left() - 1.0).max(24.0);
        let bar_width = ui
            .ctx()
            .data(|data| data.get_temp::<f32>(egui::Id::unique("terminal-search-target-width")))
            .map_or(avail, |target| target.min(avail));
        ui.allocate_ui_with_layout(
            egui::vec2(bar_width, CONTROL),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let close_tip = ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.a7a4033657e89fc9"),
                    "Esc",
                );
                let close_btn = crate::terminal_toolbar::command_button(
                    ui,
                    Icon::Close,
                    &close_tip,
                    false,
                    true,
                );
                if close_btn.clicked() {
                    close_requested = true;
                }
                let next_tip = ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.7a5ce21fed831208"),
                    "Enter / F3",
                );
                let next = crate::terminal_toolbar::command_button(
                    ui,
                    Icon::Down,
                    &next_tip,
                    false,
                    true,
                );
                
                if next.clicked() {
                    action = Some(1);
                }
                let previous_tip = ui_widgets::tooltip_with_shortcut(
                    crate::i18n::text("msg.bff46c40e8c2b430"),
                    "Shift+Enter / Shift+F3",
                );
                let previous = crate::terminal_toolbar::command_button(
                    ui,
                    Icon::Up,
                    &previous_tip,
                    false,
                    true,
                );
                
                if previous.clicked() {
                    action = Some(-1);
                }
                let find = ui.add(
                    egui::Button::new(crate::i18n::text("msg.be6156b8e4de367a"))
                        .min_size(egui::vec2(0., CONTROL)),
                );
                ui_widgets::reveal_focused(ui, &find);
                

                let mut regex_btn = ui.add(
                    egui::Button::new(".*")
                        .min_size(egui::vec2(0., CONTROL))
                        .selected(self.regex_mode),
                );
                if regex_btn.clicked() {
                    self.regex_mode = !self.regex_mode;
                    regex_btn.mark_changed();
                }
                regex_btn.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::CheckBox,
                        true,
                        self.regex_mode,
                        ".*",
                    )
                });
                ui_widgets::reveal_focused(ui, &regex_btn);
                

                let exact_label = crate::i18n::text("msg.b5dea22d7b8eb97e");
                let mut exact = ui.add(
                    egui::Button::new(exact_label)
                        .min_size(egui::vec2(0., CONTROL))
                        .selected(self.exact),
                );
                if exact.clicked() {
                    self.exact = !self.exact;
                    exact.mark_changed();
                }
                exact.widget_info(|| {
                    egui::WidgetInfo::selected(
                        egui::Role::CheckBox,
                        true,
                        self.exact,
                        exact_label,
                    )
                });
                ui_widgets::reveal_focused(ui, &exact);
                

                if let Some(err) = &self.regex_error {
                    ui.colored_label(ui.visuals().error_fg_color, err);
                } else if self.snapshot.is_some() {
                    if let Some(index) = self.active {
                        let extra = if self.capped { "+" } else { "" };
                        ui.small(format!("{} / {}{extra}", index + 1, self.found.len()));
                    } else {
                        ui.small(crate::i18n::text("msg.74ebc564da570583"));
                    }
                }

                let field_width = ui.available_width().max(24.);
                let input = ui_widgets::pasteable_singleline_with_id(
                    ui,
                    input_id,
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text(crate::i18n::text("msg.89387bac09472bec"))
                        .char_limit(256)
                        .desired_width(field_width)
                        .min_size(egui::vec2(0., CONTROL))
                        .align(egui::Align2::LEFT_CENTER),
                );
                crate::ui_widgets::reveal_focused(ui, &input);
                
                let requested_focus = self.focus && !close_requested;
                if requested_focus {
                    input.request_focus();
                    self.focus = false;
                }
                let edited = input.changed() || exact.changed() || regex_btn.changed();
                if edited {
                    self.invalidate();
                    async_jump = None;
                }
                if !keep_focus
                    && !close_requested
                    && input.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                {
                    let shift = ui.input(|input| input.modifiers.shift);
                    action = Some(if shift { -1 } else { 1 });
                    keep_focus = true;
                }
                if find.clicked() {
                    action = Some(1);
                }
                if keep_focus && !close_requested {
                    input.request_focus();
                }
                if !close_requested
                    && (input.has_focus() || input.lost_focus())
                    && ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    })
                {
                    close_requested = true;
                }
                if close_requested {
                    input.surrender_focus();
                } else if input.has_focus() || keep_focus || requested_focus {
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            input_id,
                            egui::EventFilter {
                                escape: true,
                                ..Default::default()
                            },
                        );
                    });
                }
            },
        );
        if close_requested {
            self.close();
            ui.ctx().data_mut(|data| {
                data.insert_temp(egui::Id::unique("terminal-search-closed-refocus"), true);
                data.insert_temp(egui::Id::unique("terminal-search-rendered-open"), false);
            });
            return SearchOutcome {
                range: None,
                refocus_terminal: self.take_refocus_terminal(),
            };
        }
        let range = if let Some(step) = action {
            let total_rows = parser.screen().scrollback_len() + usize::from(size.0);
            let cache_hit = matches!(
                self.snapshot,
                Some((known, known_size, _)) if known == revision && known_size == size
            );
            if !cache_hit && total_rows > ASYNC_SCAN_ROW_THRESHOLD {
                self.pending_step = Some(step);
                self.start_async_scan_with_ctx(
                    parser,
                    size,
                    revision,
                    Some(ui.ctx().clone()),
                );
                if !self.is_scanning() {
                    if let Some(pending) = self.pending_step.take() {
                        self.jump_to_match(parser, size, pending, true)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                self.pending_step = None;
                self.navigate(parser, size, revision, step)
            }
        } else {
            async_jump
        };
        SearchOutcome {
            range,
            refocus_terminal: false,
        }
    }

    fn jump_to_match(
        &mut self,
        parser: &mut crate::terminal_queries::TerminalParser,
        size: (u16, u16),
        step: i32,
        fresh_scan: bool,
    ) -> Option<HistoryRange> {
        if self.found.is_empty() {
            self.active = None;
            return None;
        }
        let maximum = self
            .snapshot
            .map_or_else(|| parser.screen().scrollback_len(), |(_, _, max)| max);
        let index = if fresh_scan {
            if step == 1 {
                0
            } else {
                self.found.len() - 1
            }
        } else {
            let previous = self.active.and_then(|idx| self.found.get(idx)).copied();
            match (step, previous) {
                (-1, Some(previous)) => self
                    .found
                    .partition_point(|hit| *hit < previous)
                    .checked_sub(1)
                    .unwrap_or(self.found.len() - 1),
                (1, Some(previous)) => {
                    let index = self.found.partition_point(|hit| *hit <= previous);
                    if index == self.found.len() {
                        0
                    } else {
                        index
                    }
                }
                _ => self.found.len() - 1,
            }
        };
        self.active = Some(index);
        let hit = self.found[index];
        let start = hit.row.saturating_sub(usize::from(size.0 / 2)).min(maximum);
        parser.screen_mut().set_scrollback(maximum - start);
        let base = parser.screen().history_position().saturating_sub(maximum);
        self.base = base;
        Some(((base + hit.row, hit.first), (base + hit.end_row, hit.last)))
    }

    fn navigate(
        &mut self,
        parser: &mut crate::terminal_queries::TerminalParser,
        size: (u16, u16),
        revision: u64,
        step: i32,
    ) -> Option<HistoryRange> {
        if self.query.trim().is_empty() {
            return None;
        }
        let cache_hit = matches!(
            self.snapshot,
            Some((known, known_size, _)) if known == revision && known_size == size
        );
        if !cache_hit {
            let (found, maximum, capped, error) =
                scan_with_mode(parser, size, &self.query, self.exact, self.regex_mode);
            self.regex_error = error;
            self.found = found;
            self.capped = capped;
            self.base = parser.screen().history_position().saturating_sub(maximum);
            self.snapshot = Some((revision, size, maximum));
        }
        self.jump_to_match(parser, size, step, !cache_hit && self.active.is_none())
    }
}

fn capture_rows(
    screen: &vt100::Screen,
    (_rows, cols): (u16, u16),
    preserve_case: bool,
) -> (Vec<CapturedRow>, usize, usize) {
    let maximum = screen.scrollback_len();
    let base = screen.oldest_abs_row();
    let total = screen.all_rows_len();
    let mut captured = Vec::with_capacity(total);
    for absolute in 0..total {
        let row_data = screen
            .visit_row_at_abs(base + absolute, |cells, continues| {
                let limit = cells.len().min(usize::from(cols));
                let logical_cols = if continues {
                    (0..limit)
                        .rev()
                        .find(|&column| {
                            !cells[column].contents().is_empty()
                                || cells[column].is_wide_continuation()
                        })
                        .map_or(0, |column| (column + 1) as u16)
                } else {
                    cols
                };
                let mut text = String::new();
                let mut positions = Vec::new();
                for column in 0..logical_cols {
                    if let Some(cell) = cells.get(usize::from(column)) {
                        if cell.is_wide_continuation() {
                            continue;
                        }
                        let raw = cell.contents();
                        let value = if raw.is_empty() {
                            " ".into()
                        } else if preserve_case {
                            raw.to_owned()
                        } else {
                            raw.to_lowercase()
                        };
                        let right = (column + cell.is_wide() as u16).min(cols.saturating_sub(1));
                        positions.extend(std::iter::repeat_n((absolute, column, right), value.len()));
                        text.push_str(&value);
                    } else {
                        positions.push((absolute, column, column));
                        text.push(' ');
                    }
                }
                CapturedRow {
                    text,
                    positions,
                    continues,
                }
            })
            .unwrap_or_else(|| CapturedRow {
                text: String::new(),
                positions: Vec::new(),
                continues: false,
            });
        captured.push(row_data);
    }
    (captured, maximum, base)
}

fn scan_captured_rows(
    job: &SearchJob,
    cancel: Option<&AtomicU64>,
) -> Option<(Vec<Match>, bool, Option<String>)> {
    if job.regex_mode {
        let compiled = match compile_search_regex(&job.query, job.exact) {
            Ok(regex) => regex,
            Err(err) => return Some((Vec::new(), false, Some(err))),
        };
        let mut found = std::collections::VecDeque::new();
        let mut capped = false;
        let mut line_text = String::new();
        let mut line_positions: Vec<(usize, u16, u16)> = Vec::new();
        for (idx, row) in job.rows.iter().enumerate() {
            if idx % 64 == 0
                && cancel.is_some_and(|active| active.load(Ordering::Acquire) != job.generation)
            {
                return None;
            }
            if line_text.len() + row.text.len() <= MAX_LOGICAL_LINE_BYTES {
                line_text.push_str(&row.text);
                line_positions.extend_from_slice(&row.positions);
            }
            if !row.continues || idx + 1 == job.rows.len() {
                for matched in compiled.find_iter(&line_text) {
                    if matched.is_empty() {
                        continue;
                    }
                    let first = line_positions[matched.start()];
                    let last = line_positions[matched.end() - 1];
                    if found.len() == MAX_MATCHES {
                        found.pop_front();
                        capped = true;
                    }
                    found.push_back(Match {
                        row: first.0,
                        first: first.1,
                        last: last.2,
                        end_row: last.0,
                    });
                }
                line_text.clear();
                line_positions.clear();
            }
        }
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort_unstable();
        found.dedup();
        return Some((found, capped, None));
    }

    let needle = if job.exact {
        job.query.clone()
    } else {
        job.query.to_lowercase()
    };
    if needle.is_empty() {
        return Some((Vec::new(), false, None));
    }
    let mut found = std::collections::VecDeque::new();
    let mut capped = false;
    let mut text = String::new();
    let mut positions: Vec<(usize, u16, u16)> = Vec::new();
    let mut wrapped = false;
    for (idx, row) in job.rows.iter().enumerate() {
        if idx % 64 == 0
            && cancel.is_some_and(|active| active.load(Ordering::Acquire) != job.generation)
        {
            return None;
        }
        if !wrapped {
            text.clear();
            positions.clear();
        }
        let previous_len = text.len();
        text.push_str(&row.text);
        positions.extend_from_slice(&row.positions);
        for (index, matched) in text.match_indices(&needle) {
            if index + matched.len() <= previous_len {
                continue;
            }
            let first = positions[index];
            let last = positions[index + matched.len() - 1];
            if found.len() == MAX_MATCHES {
                found.pop_front();
                capped = true;
            }
            found.push_back(Match {
                row: first.0,
                first: first.1,
                last: last.2,
                end_row: last.0,
            });
        }
        wrapped = row.continues;
        let mut remove = text.len().saturating_sub(needle.len().saturating_sub(1));
        while remove < text.len() && !text.is_char_boundary(remove) {
            remove += 1;
        }
        if remove > 0 {
            text.drain(..remove);
            positions.drain(..remove);
        }
    }
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_unstable();
    found.dedup();
    Some((found, capped, None))
}

fn scan_with_mode(
    parser: &mut crate::terminal_queries::TerminalParser,
    size: (u16, u16),
    query: &str,
    exact: bool,
    regex_mode: bool,
) -> (Vec<Match>, usize, bool, Option<String>) {
    if query.is_empty() {
        return (Vec::new(), parser.screen().scrollback(), false, None);
    }
    let (rows, maximum, base) = capture_rows(parser.screen(), size, exact || regex_mode);
    let job = SearchJob {
        generation: 0,
        revision: 0,
        size,
        maximum,
        base,
        rows,
        query: query.to_owned(),
        exact,
        regex_mode,
        repaint_ctx: None,
    };
    let (found, capped, error) =
        scan_captured_rows(&job, None).unwrap_or_else(|| (Vec::new(), false, None));
    (found, maximum, capped, error)
}

#[allow(dead_code)]
fn scan(
    parser: &mut crate::terminal_queries::TerminalParser,
    size: (u16, u16),
    query: &str,
    exact: bool,
) -> (Vec<Match>, usize, bool) {
    let (found, maximum, capped, _) = scan_with_mode(parser, size, query, exact, false);
    (found, maximum, capped)
}


