use eframe::egui;


#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Match {
    row: usize,
    first: u16,
    last: u16,
    end_row: usize,
}

#[derive(Default)]
pub struct Search {
    open: bool,
    focus: bool,
    query: String,
    exact: bool,
    found: Vec<Match>,
    active: Option<usize>,
    snapshot: Option<(u64, (u16, u16), usize)>,
    capped: bool,
}

pub type Selection = ((u16, u16), (u16, u16));
pub type HistoryRange = ((usize, u16), (usize, u16));

impl Search {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.open = false;
            self.focus = false;
        } else {
            self.open();
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        parser: &mut crate::terminal_queries::TerminalParser,
        size: (u16, u16),
        revision: u64,
    ) -> Option<HistoryRange> {
        self.open = true;
        let mut action = None;
        use crate::ui_widgets::{self, Icon, CONTROL};
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let next = crate::terminal_toolbar::command_button(
                ui,
                Icon::Down,
                crate::i18n::text("msg.7a5ce21fed831208"),
                false,
                true,
            );
            
            if next.clicked() {
                action = Some(1);
            }
            let previous = crate::terminal_toolbar::command_button(
                ui,
                Icon::Up,
                crate::i18n::text("msg.bff46c40e8c2b430"),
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
                    egui::WidgetType::Checkbox,
                    true,
                    self.exact,
                    exact_label,
                )
            });
            ui_widgets::reveal_focused(ui, &exact);
            

            let field_width = ui.available_width().max(24.);
            let input = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(crate::i18n::text("msg.89387bac09472bec"))
                    .char_limit(256)
                    .desired_width(field_width)
                    .min_size(egui::vec2(0., CONTROL))
                    .vertical_align(egui::Align::Center),
            );
            crate::ui_widgets::reveal_focused(ui, &input);
            
            if self.focus {
                input.request_focus();
                self.focus = false;
            }
            let edited = input.changed() || exact.changed();
            if edited {
                self.snapshot = None;
                self.active = None;
                self.found.clear();
            }
            let enter = input.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if enter || find.clicked() {
                action = Some(0);
            }
            if input.has_focus()
                && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.query.clear();
                self.snapshot = None;
                self.active = None;
                self.found.clear();
                input.surrender_focus();
            }
            if self.snapshot.is_some() {
                if let Some(index) = self.active {
                    let extra = if self.capped { "+" } else { "" };
                    ui.small(format!("{} / {}{extra}", index + 1, self.found.len()));
                } else {
                    ui.small(crate::i18n::text("msg.74ebc564da570583"));
                }
            }
        });
        if self.open {
            action.and_then(|step| self.navigate(parser, size, revision, step))
        } else {
            None
        }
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
        let previous = self.active.and_then(|index| self.found.get(index)).copied();
        let maximum = match self.snapshot {
            Some((known, known_size, maximum)) if known == revision && known_size == size => {
                maximum
            }
            _ => {
                let (found, maximum, capped) = scan(parser, size, &self.query, self.exact);
                self.found = found;
                self.capped = capped;
                self.snapshot = Some((revision, size, maximum));
                maximum
            }
        };
        if self.found.is_empty() {
            self.active = None;
            return None;
        }
        let index = match (step, previous) {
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
        };
        self.active = Some(index);
        let hit = self.found[index];
        let start = hit.row.saturating_sub(usize::from(size.0 / 2)).min(maximum);
        parser.screen_mut().set_scrollback(maximum - start);
        let base = parser.screen().history_position().saturating_sub(maximum);
        Some(((base + hit.row, hit.first), (base + hit.end_row, hit.last)))
    }
}

fn scan(
    parser: &mut crate::terminal_queries::TerminalParser,
    (rows, cols): (u16, u16),
    query: &str,
    exact: bool,
) -> (Vec<Match>, usize, bool) {
    let needle = if exact {
        query.to_owned()
    } else {
        query.to_lowercase()
    };
    if needle.is_empty() {
        return (Vec::new(), parser.screen().scrollback(), false);
    }
    let original = parser.screen().scrollback();
    parser.screen_mut().set_scrollback(usize::MAX);
    let maximum = parser.screen().scrollback();
    let mut found = std::collections::VecDeque::new();
    let total = maximum + usize::from(rows);
    let mut capped = false;
    let mut text = String::new();
    let mut positions: Vec<(usize, u16, u16)> = Vec::new();
    let mut wrapped = false;
    for absolute in 0..total {
        let start = absolute.min(maximum);
        parser.screen_mut().set_scrollback(maximum - start);
        let screen = parser.screen();
        let row = (absolute - start) as u16;
        if !wrapped {
            text.clear();
            positions.clear();
        }
        let previous_len = text.len();
        let continues = screen.row_wrapped(row);
        let logical_cols = if continues {
            (0..cols)
                .rev()
                .find(|column| {
                    screen.cell(row, *column).is_some_and(|cell| {
                        !cell.contents().is_empty() || cell.is_wide_continuation()
                    })
                })
                .map_or(0, |column| column + 1)
        } else {
            cols
        };
        for column in 0..logical_cols {
            let Some(cell) = screen.cell(row, column) else {
                break;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let raw = cell.contents();
            let value = if raw.is_empty() {
                " ".into()
            } else if exact {
                raw.to_owned()
            } else {
                raw.to_lowercase()
            };
            let right = (column + cell.is_wide() as u16).min(cols.saturating_sub(1));
            positions.extend(std::iter::repeat_n((absolute, column, right), value.len()));
            text.push_str(&value);
        }
        for (index, matched) in text.match_indices(&needle) {
            if index + matched.len() <= previous_len {
                continue;
            }
            let first = positions[index];
            let last = positions[index + matched.len() - 1];
            if found.len() == 4096 {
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
        wrapped = continues;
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
    parser.screen_mut().set_scrollback(original);
    found.sort_unstable();
    found.dedup();
    (found, maximum, capped)
}


