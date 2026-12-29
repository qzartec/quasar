use super::{Action, Macro, Manager, RemoteProtocol, Startup, Target};
use crate::ui_widgets::{icon_button, Icon};
use anyhow::{bail, Context, Result};
use eframe::egui;

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone)]
pub(super) struct InlineRename {
    pub(super) id: u64,
    pub(super) name: String,
    #[allow(dead_code)]
    pub(super) folder: String,
    pub(super) focus_pending: bool,
}

#[derive(Default)]
pub(super) struct State {
    focus_name: bool,
    editor: Option<Draft>,
    pub(super) rename: Option<InlineRename>,
    pub(super) remove: Option<u64>,
    run: Option<(Startup, u64, String, String)>,
    exit: bool,
    exit_generation: u64,
    error_key: Option<MacroErrorKey>,
    error_object: Option<(String, anyhow::Error)>,
}

struct MacroErrorKey {
    key: &'static str,
    original: String,
}
const SAVE_MACRO_FIRST: &str = "msg.f7cbe57ee5f53518";
impl MacroErrorKey {
    fn new(key: &'static str, original: String) -> Self {
        Self { key, original }
    }
}
impl State {
    pub(super) fn has_editor(&self) -> bool {
        self.editor.is_some()
    }
    pub(super) fn display_error(&self, error: &str) -> String {
        if let Some((original, source)) = &self.error_object {
            if original == error {
                return source.to_string();
            }
        }
        self.error_key
            .as_ref()
            .filter(|entry| entry.original == error)
            .map(|entry| crate::i18n::text(entry.key).to_owned())
            .unwrap_or_else(|| error.to_owned())
    }
    pub(super) fn record_error(&mut self, destination: &mut String, error: anyhow::Error) {
        let original = error.to_string();
        destination.clone_from(&original);
        self.error_key = None;
        self.error_object = Some((original, error));
    }
}

const STEP_UNDO_LIMIT: usize = 100;

struct Draft {
    id: u64,
    name: String,
    folder: String,
    actions: Vec<Action>,
    saved_actions: Vec<Action>,
    undo_stack: Vec<Vec<Action>>,
    redo_stack: Vec<Vec<Action>>,
    saved_name: String,
    saved_folder: String,
    hotkey: Option<u8>,
    saved_hotkey: Option<u8>,
    global: bool,
    remote_protocol: Option<RemoteProtocol>,
    snapshot: Option<Vec<u8>>,
    close: bool,
}

impl Draft {
    fn from_item(item: &Macro, snapshot: Option<Vec<u8>>) -> Self {
        let actions = table_actions(&item.actions);
        Self {
            id: item.id,
            name: item.name.clone(),
            folder: item.folder.clone(),
            saved_actions: actions.clone(),
            actions,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            saved_name: item.name.clone(),
            saved_folder: item.folder.clone(),
            hotkey: item.hotkey,
            saved_hotkey: item.hotkey,
            global: item.global,
            remote_protocol: item.remote_protocol,
            snapshot,
            close: false,
        }
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= STEP_UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.actions.clone());
        self.redo_stack.clear();
    }

    fn undo_steps(&mut self) -> bool {
        let Some(previous) = self.undo_stack.pop() else {
            return false;
        };
        if self.redo_stack.len() >= STEP_UNDO_LIMIT {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(std::mem::replace(&mut self.actions, previous));
        true
    }

    fn redo_steps(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        if self.undo_stack.len() >= STEP_UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(std::mem::replace(&mut self.actions, next));
        true
    }

    fn move_step_up(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.actions.len() {
            return false;
        }
        self.push_undo();
        self.actions.swap(index - 1, index);
        true
    }

    fn move_step_down(&mut self, index: usize) -> bool {
        if index + 1 >= self.actions.len() {
            return false;
        }
        self.push_undo();
        self.actions.swap(index, index + 1);
        true
    }

    fn modified(&self) -> bool {
        self.actions != self.saved_actions
            || self.name != self.saved_name
            || self.folder != self.saved_folder
            || self.hotkey != self.saved_hotkey
    }
}

fn folder(value: &str) -> String {
    value
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg_attr(not(test), allow(dead_code))]
fn command_actions(text: &str) -> Result<Vec<Action>> {
    if text.len() > 4 * 1024 * 1024 {
        bail!(super::MacroPhrase("msg.c7ad4c0d56607187"));
    }
    if text.contains('\0') {
        bail!(super::MacroPhrase("msg.ecafe85de7863931"));
    }
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut input = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r");
    if !input.ends_with('\r') {
        input.push('\r');
    }
    Ok(vec![Action::Input(input)])
}

fn table_actions(actions: &[Action]) -> Vec<Action> {
    let mut rows = Vec::new();
    for action in actions {
        if let Action::Input(text) = action {
            let bytes = text.as_bytes();
            let mut start = 0;
            let mut index = 0;
            while index < bytes.len() {
                if bytes[index] == b'\r' || bytes[index] == b'\n' {
                    let mut end = index + 1;
                    if bytes[index] == b'\r' && bytes.get(end) == Some(&b'\n') {
                        end += 1;
                    }
                    rows.push(Action::Input(text[start..end].to_owned()));
                    start = end;
                    index = end;
                } else {
                    index += 1;
                }
            }
            if start < text.len() || text.is_empty() {
                rows.push(Action::Input(text[start..].to_owned()));
            }
        } else {
            rows.push(action.clone());
        }
    }
    rows
}

fn action_kind(action: &Action) -> usize {
    match action {
        Action::Input(_) => 0,
        Action::Wait(_) => 1,
        Action::Text(_) => 2,
        Action::Call(_) => 3,
        Action::Key { .. } => 4,
        Action::Pointer { .. } => 5,
        Action::ScreenPointer { .. } => 6,
    }
}

fn edit_action(
    ui: &mut egui::Ui,
    action: &mut Action,
    choices: &[(u64, String)],
    focus: bool,
    global: bool,
    remote_protocol: Option<RemoteProtocol>,
) {
    match action {
        Action::Input(text) => {
            let suffix = if text.ends_with("\r\n") {
                "\r\n"
            } else if text.ends_with('\r') {
                "\r"
            } else if text.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            let mut line = text[..text.len() - suffix.len()].to_owned();
            let response = crate::ui_widgets::pasteable_singleline(
                ui,
                egui::TextEdit::singleline(&mut line)
                    .font(egui::TextStyle::Monospace)
                    .char_limit(4 * 1024 * 1024),
            );
            if focus {
                response.request_focus();
                response.scroll_to_me(Some(egui::Align::Center));
            }
            if response.changed() {
                *text = format!("{line}{suffix}");
            }
        }
        Action::Wait(ms) => {
            let response = ui.add(
                egui::DragValue::new(ms)
                    .range(0..=86_400_000u64)
                    .clamp_existing_to_range(false),
            );
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.bee3e17ef4bc8244"));
            if focus {
                response.request_focus();
                response.scroll_to_me(Some(egui::Align::Center));
            }
        }
        Action::Text(text) => {
            crate::ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(text));
        }
        Action::Call(id) => {
            egui::ComboBox::from_id_salt("macro-row-call")
                .width(ui.available_width())
                .truncate()
                .selected_text(
                    choices
                        .iter()
                        .find(|(n, _)| n == id)
                        .map(|(_, name)| name.as_str())
                        .unwrap_or(crate::i18n::text("msg.36b068deb60cb36a")),
                )
                .show_ui(ui, |ui| {
                    for (n, name) in choices {
                        ui.selectable_value(id, *n, name);
                    }
                });
        }
        Action::Key { symbol, down } => {
            let key = if global {
                super::vk_label(*symbol)
            } else {
                match remote_protocol {
                    Some(RemoteProtocol::Rdp) => format!("0x{symbol:04X}"),
                    _ => super::key_label(*symbol),
                }
            };
            ui.label(key);
            if global {
                ui.add(egui::DragValue::new(symbol).range(1..=0xfe));
            } else {
                ui.add(egui::DragValue::new(symbol));
            }
            ui.checkbox(down, crate::i18n::text("msg.f6cf996ceabeb2e1"));
        }
        Action::Pointer { x, y, buttons } => {
            ui.add(egui::DragValue::new(x).prefix("X: "));
            ui.add(egui::DragValue::new(y).prefix("Y: "));
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.05108c610ef1c433"));
            ui.add(egui::DragValue::new(buttons));
        }
        Action::ScreenPointer { x, y, buttons } => {
            ui.add(egui::DragValue::new(x).prefix("X: "));
            ui.add(egui::DragValue::new(y).prefix("Y: "));
            crate::ui_widgets::field_label(ui, crate::i18n::text("msg.05108c610ef1c433"));
            ui.add(egui::DragValue::new(buttons));
        }
    }
}

fn action_table(
    ui: &mut egui::Ui,
    draft: &mut Draft,
    choices: &[(u64, String)],
    height: f32,
) {
    let global = draft.global;
    let remote_protocol = draft.remote_protocol;
    let focus_id = ui.scope_id().with("macro-new-step-focus");
    let mut appended = false;
    let text_edit_focused = ui
        .ctx()
        .memory(|memory| memory.focused())
        .is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
    if !text_edit_focused {
        if ui.input_mut(|input| {
            input.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Z,
            )) || input.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::Y,
            ))
        }) {
            draft.redo_steps();
        } else if ui.input_mut(|input| {
            input.consume_shortcut(&egui::KeyboardShortcut::new(
                egui::Modifiers::COMMAND,
                egui::Key::Z,
            ))
        }) {
            draft.undo_steps();
        }
    }
    ui.horizontal(|ui| {
        let add = icon_button(
            ui,
            Icon::Plus,
            crate::i18n::text("msg.9d39bf25612f9fb2"),
            false,
            draft.actions.len() < 100_000,
        );
        
        if add.clicked() {
            draft.push_undo();
            draft.actions.push(Action::Input("\r".into()));
            appended = true;
        }
        let pause = icon_button(
            ui,
            Icon::Schedule,
            crate::i18n::text("msg.58a539072e1ddbc5"),
            false,
            draft.actions.len() < 100_000,
        );
        
        if pause.clicked() {
            draft.push_undo();
            draft.actions.push(Action::Wait(500));
            appended = true;
        }
        if icon_button(
            ui,
            Icon::Undo,
            crate::i18n::text("msg.0273b95e0ee75ca8"),
            false,
            !draft.undo_stack.is_empty(),
        )
        .clicked()
        {
            draft.undo_steps();
        }
        if icon_button(
            ui,
            Icon::Redo,
            crate::i18n::text("msg.3a8599bd655fb873"),
            false,
            !draft.redo_stack.is_empty(),
        )
        .clicked()
        {
            draft.redo_steps();
        }
    });
    if appended {
        ui.data_mut(|d| d.insert_temp(focus_id, draft.actions.len() - 1));
    }
    let mut focus_row = ui.data(|d| d.get_temp::<usize>(focus_id));
    let mut insert = None;
    let mut remove = None;
    let mut move_up = None;
    let mut move_down = None;
    let mut kind_change: Option<(usize, usize)> = None;
    let action_count = draft.actions.len();
    egui::ScrollArea::horizontal()
        .id_salt("macro-action-table")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let table_width = ui.available_width().max(320.);
            ui.set_min_width(table_width);
            ui.horizontal(|ui| {
                ui.add_sized([36., 24.], egui::Label::new("№"));
                ui.add_sized(
                    [145., 24.],
                    egui::Label::new(crate::i18n::text("msg.d4a6795c199fb461")),
                );
                ui.label(crate::i18n::text("msg.964f28c342ff5e58"));
            });
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt("macro-action-rows")
                .auto_shrink([false, false])
                .max_height((height - 30.).max(32.));
            if appended {
                scroll = scroll.vertical_scroll_offset(
                    action_count.saturating_sub(1) as f32
                        * (crate::ui_widgets::CONTROL + ui.spacing().item_spacing.y),
                );
            }
            scroll.show_rows(
                ui,
                crate::ui_widgets::CONTROL,
                action_count,
                |ui, range| {
                    for index in range {
                        ui.push_id(index, |ui| {
                            if matches!(draft.actions[index], Action::Wait(_)) {
                                let rect = egui::Rect::from_min_size(
                                    ui.next_widget_position(),
                                    egui::vec2(ui.available_width(), crate::ui_widgets::CONTROL),
                                );
                                ui.painter().rect_filled(
                                    rect,
                                    3.,
                                    egui::Color32::from_rgb(24, 43, 28),
                                );
                            }
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [36., crate::ui_widgets::CONTROL],
                                    egui::Label::new((index + 1).to_string()),
                                );
                                let original = action_kind(&draft.actions[index]);
                                let mut selected = original;
                                let kinds = [
                                    crate::i18n::text("msg.8b372c12c268cc55"),
                                    crate::i18n::text("msg.65530fd463eac0be"),
                                    crate::i18n::text("msg.3091aca226efa497"),
                                    crate::i18n::text("msg.186e0940553bf091"),
                                    crate::i18n::text("msg.3779bad16a9c7823"),
                                    crate::i18n::text("msg.770dec38b024c816"),
                                    crate::i18n::text("msg.c178cf2f162635c2"),
                                ];
                                egui::ComboBox::from_id_salt("macro-row-kind")
                                    .width(145.)
                                    .truncate()
                                    .selected_text(kinds[selected])
                                    .show_ui(ui, |ui| {
                                        for (kind, label) in kinds.iter().enumerate() {
                                            ui.add_enabled_ui(
                                                kind != 3 || !choices.is_empty(),
                                                |ui| {
                                                    ui.selectable_value(
                                                        &mut selected,
                                                        kind,
                                                        *label,
                                                    );
                                                },
                                            );
                                        }
                                    });
                                if selected != original {
                                    kind_change = Some((index, selected));
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if icon_button(
                                            ui,
                                            Icon::Delete,
                                            crate::i18n::text("msg.21e358333395701a"),
                                            false,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            remove = Some(index);
                                        }
                                        if icon_button(
                                            ui,
                                            Icon::Down,
                                            crate::i18n::text("msg.5601f24c1c195ff2"),
                                            false,
                                            index + 1 < action_count,
                                        )
                                        .clicked()
                                        {
                                            move_down = Some(index);
                                        }
                                        if icon_button(
                                            ui,
                                            Icon::Up,
                                            crate::i18n::text("msg.634322c0354b597a"),
                                            false,
                                            index > 0,
                                        )
                                        .clicked()
                                        {
                                            move_up = Some(index);
                                        }
                                        if icon_button(
                                            ui,
                                            Icon::Plus,
                                            crate::i18n::text("msg.327e6e38644bd1eb"),
                                            false,
                                            action_count < 100_000,
                                        )
                                        .clicked()
                                        {
                                            insert = Some(index);
                                        }
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(
                                                ui.available_width(),
                                                crate::ui_widgets::CONTROL,
                                            ),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                edit_action(
                                                    ui,
                                                    &mut draft.actions[index],
                                                    choices,
                                                    focus_row == Some(index),
                                                    global,
                                                    remote_protocol,
                                                )
                                            },
                                        );
                                        if focus_row == Some(index) {
                                            focus_row = None;
                                            ui.data_mut(|d| d.remove::<usize>(focus_id));
                                        }
                                    },
                                );
                            });
                        });
                    }
                },
            );
        });
    if let Some((index, selected)) = kind_change {
        draft.push_undo();
        draft.actions[index] = match selected {
            1 => Action::Wait(500),
            2 => Action::Text(String::new()),
            3 => Action::Call(choices[0].0),
            4 => Action::Key {
                symbol: if global { 0x0d } else { 0xff0d },
                down: true,
            },
            5 => Action::Pointer {
                x: 0,
                y: 0,
                buttons: 0,
            },
            6 => Action::ScreenPointer {
                x: 0,
                y: 0,
                buttons: 0,
            },
            _ => Action::Input("\r".into()),
        };
    } else if let Some(index) = remove {
        draft.push_undo();
        draft.actions.remove(index);
    } else if let Some(index) = move_up {
        draft.move_step_up(index);
    } else if let Some(index) = move_down {
        draft.move_step_down(index);
    } else if let Some(index) = insert {
        draft.push_undo();
        draft.actions.insert(index, Action::Input("\r".into()));
    }
}



impl Manager {
    
    
    pub fn terminal_toolbar(&mut self, ui: &mut egui::Ui, target: Option<(u64, &str)>) {
        let idle = self.available_for_startup();
        let mut execute = None;
        let mut open_editor = false;
        crate::terminal_toolbar::command_menu(ui, crate::ui_widgets::Icon::Macros, crate::i18n::text("msg.29ae685bab4346fe"), |ui| {
            let eligible: Vec<(u64, String, Option<u8>)> = self
                .library
                .iter()
                .filter(|item| self.is_terminal_startup_eligible(item))
                .map(|item| (item.id, item.name.clone(), item.hotkey))
                .collect();
            let has_running = matches!(self.target(), Some(Target::Terminal(id)) if target.is_some_and(|(terminal, _)| terminal == id));
            if eligible.is_empty() && !has_running {
                ui.label(
                    egui::RichText::new(crate::i18n::text("msg.fd1ef7e024446c28"))
                        .color(ui.visuals().weak_text_color()),
                );
                if ui
                    .button(crate::i18n::text("msg.031ec2b747b56023"))
                    .clicked()
                {
                    open_editor = true;
                    ui.close();
                }
            } else if let Some((terminal, title)) = target.filter(|_| idle) {
                let row_height = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
                let desired_height =
                    (eligible.len().max(1) as f32 * row_height).clamp(row_height, 270.);
                egui::ScrollArea::vertical()
                    .id_salt("terminal-toolbar-macros")
                    .auto_shrink([false, true])
                    .min_scrolled_height(desired_height)
                    .max_height(270.)
                    .show(ui, |ui| {
                        for (id, name, hotkey) in eligible {
                            let mut button = egui::Button::new(&name);
                            if let Some(slot) = hotkey.filter(|k| (1..=12).contains(k)) {
                                button = button.shortcut_text(
                                    egui::RichText::new(super::hotkey_label(Some(slot)))
                                        .small()
                                        .monospace()
                                        .color(ui.visuals().weak_text_color()),
                                );
                            }
                            if ui.add(button).clicked() {
                                execute = Some((id, terminal, title.to_owned()));
                                ui.close();
                            }
                        }
                    });
            } else if !eligible.is_empty() {
                let row_height = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
                let desired_height =
                    (eligible.len().max(1) as f32 * row_height).clamp(row_height, 270.);
                egui::ScrollArea::vertical()
                    .id_salt("terminal-toolbar-macros")
                    .auto_shrink([false, true])
                    .min_scrolled_height(desired_height)
                    .max_height(270.)
                    .show(ui, |ui| {
                        for (_, name, hotkey) in &eligible {
                            let mut button = egui::Button::new(name);
                            if let Some(slot) = hotkey.filter(|k| (1..=12).contains(k)) {
                                button = button.shortcut_text(
                                    egui::RichText::new(super::hotkey_label(Some(slot)))
                                        .small()
                                        .monospace()
                                        .color(ui.visuals().weak_text_color()),
                                );
                            }
                            let _ = ui.add_enabled(false, button);
                        }
                    });
                ui.separator();
                if ui
                    .button(crate::i18n::text("msg.031ec2b747b56023"))
                    .clicked()
                {
                    open_editor = true;
                    ui.close();
                }
            }
            if has_running
                && ui
                    .button(crate::i18n::text("msg.77d8f33b1e06148f"))
                    .clicked()
            {
                self.cancel(crate::i18n::text("msg.77d8f33b1e06148f").into());
                ui.close();
            }
        });
        if open_editor {
            self.open_editor(ui.ctx());
        }
        if let Some((id, target, title)) = execute {
            if let Err(error) = self.request_run(id, Some((target, title))) {
                self.sidebar.record_error(&mut self.error, error);
            }
        }
    }

    pub fn add_terminal_command(&mut self) {
        if let Err(error) = self.create_macro_draft(vec![Action::Input("\r".into())]) {
            self.sidebar.record_error(&mut self.error, error);
        }
    }

    pub(super) fn create_macro_draft(&mut self, actions: Vec<Action>) -> Result<()> {
        if self.has_unsaved_macro() {
            bail!(super::MacroPhrase("msg.7ee5c2a112f39adc"));
        }
        let mut item = self.fresh("");
        item.actions = actions;
        self.sidebar.editor = Some(Draft::from_item(&item, None));
        self.sidebar.focus_name = true;
        Ok(())
    }

    pub(super) fn sidebar_commit(&mut self, library: Vec<Macro>) -> Result<()> {
        self.save_library(&library)?;
        self.library = library;
        if self.full_backup.is_some() {
            self.full_backup = Some(self.library.clone());
        }
        self.dirty = false;
        Ok(())
    }

    pub(super) fn has_modified_draft(&self, id: u64) -> bool {
        self.sidebar
            .editor
            .as_ref()
            .is_some_and(|draft| draft.snapshot.is_some() && draft.id == id && draft.modified())
    }

    pub(super) fn has_unsaved_macro(&self) -> bool {
        self.sidebar.editor.as_ref().is_some_and(Draft::modified)
    }

    pub(super) fn edit_commands(&mut self, id: u64) -> Result<()> {
        if self.sidebar.editor.as_ref().is_some_and(Draft::modified) {
            bail!(super::MacroPhrase("msg.966520109d50b87f"));
        }
        let item = self
            .library
            .iter()
            .find(|item| item.id == id)
            .context(super::MacroPhrase("msg.36b068deb60cb36a"))?;
        self.sidebar.editor = Some(Draft::from_item(item, Some(serde_json::to_vec(item)?)));
        Ok(())
    }

    fn save_commands(&mut self) -> Result<()> {
        let draft = self
            .sidebar
            .editor
            .as_ref()
            .context(super::MacroPhrase("msg.c3fe92d30c1c0459"))?;
        if draft.name.trim().is_empty() {
            bail!(super::MacroPhrase("msg.15bc5d6c5a57e8c9"));
        }
        let index = if let Some(snapshot) = &draft.snapshot {
            let index = self
                .library
                .iter()
                .position(|item| item.id == draft.id)
                .context(super::MacroPhrase("msg.8f28daaca28acc35"))?;
            if &serde_json::to_vec(&self.library[index])? != snapshot {
                bail!(super::MacroPhrase("msg.ac42cc9a8f9d7c91"));
            }
            Some(index)
        } else {
            None
        };
        let mut item = index.map_or_else(|| self.fresh(""), |index| self.library[index].clone());
        let mut updated = self.library.clone();
        item.name = draft.name.trim().into();
        item.folder = folder(&draft.folder);
        if draft.hotkey.is_some()
            && updated
                .iter()
                .any(|existing| existing.id != item.id && existing.hotkey == draft.hotkey)
        {
            bail!(super::MacroPhrase("msg.e07ab47c2941f976"));
        }
        item.hotkey = draft.hotkey;
        if index.is_none() || draft.actions != draft.saved_actions {
            if draft.actions.len() > 100_000 {
                bail!(super::MacroPhrase("msg.3e60ce02708bd588"));
            }
            if serde_json::to_vec(&draft.actions)?.len() > 4 * 1024 * 1024 {
                bail!(super::MacroPhrase("msg.7d9bc7a710b9ab98"));
            }
            if draft.actions.iter().any(|action| match action {
                Action::Input(text) | Action::Text(text) => text.contains('\0'),
                _ => false,
            }) {
                bail!(super::MacroPhrase("msg.ecafe85de7863931"));
            }
            item.actions = draft.actions.clone();
        }
        let id = item.id;
        let snapshot = serde_json::to_vec(&item)?;
        if let Some(index) = index {
            updated[index] = item;
        } else {
            updated.push(item);
        }
        self.sidebar_commit(updated)?;
        self.selected = Some(id);
        let draft = self.sidebar.editor.as_mut().unwrap();
        draft.id = id;
        draft.saved_actions.clone_from(&draft.actions);
        draft.saved_name.clone_from(&draft.name);
        draft.saved_folder.clone_from(&draft.folder);
        draft.saved_hotkey = draft.hotkey;
        draft.snapshot = Some(snapshot);
        Ok(())
    }

    fn request_run(&mut self, id: u64, target: Option<(u64, String)>) -> Result<()> {
        if self.playback.is_some() || self.recording.is_some() {
            bail!(super::MacroPhrase("msg.7251e8f13b24452e"));
        }
        if self.has_modified_draft(id) {
            bail!(super::MacroPhrase("msg.f7cbe57ee5f53518"));
        }
        let (target, title) = target.context(super::MacroPhrase("msg.aeba99edc5ea84cb"))?;
        let item = self
            .library
            .iter()
            .find(|item| item.id == id)
            .context(super::MacroPhrase("msg.36b068deb60cb36a"))?;
        if item.global {
            bail!(super::MacroPhrase("msg.ad46f5a3f027fb64"));
        }
        let (binding, actions) = self.startup_actions(id)?;
        super::check_target(super::Target::Terminal(target), &actions)?;
        if actions.is_empty() {
            bail!(super::MacroPhrase("msg.2edcb3c19d4985f1"));
        }
        self.sidebar.run = Some((binding, target, title, item.name.clone()));
        Ok(())
    }

    

    pub(super) fn sidebar_dialogs(&mut self, ctx: &egui::Context, terminal: Option<u64>) {
        let generation = crate::ui_dialogs::application_exit_generation(ctx);
        if self.sidebar.exit_generation != generation {
            self.sidebar.exit_generation = generation;
            self.sidebar.exit = false;
        }
        if ctx.input(|input| input.viewport().close_requested())
            && (self.pending_recording.is_some()
                || self.sidebar.editor.as_ref().is_some_and(Draft::modified))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.sidebar.exit = true;
        }
        if self.sidebar.exit && self.pending_recording.is_some() {
            let mut open = true;
            let mut save = false;
            let mut discard = false;
            let mut cancel = false;
            crate::ui_dialogs::Window::new("msg.0e6ee6fcecdc2680")
                .id(egui::Id::unique("recording-exit-save"))
                .modal(true)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.7502c13805dff3e7"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        save = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.727bd1986c9db3fd"),
                        )
                        .clicked();
                        discard = ui
                            .button(crate::i18n::text("msg.1811b4de6890b7ab"))
                            .clicked();
                    });
                });
            if cancel || !open {
                self.sidebar.exit = false;
                crate::ui_dialogs::cancel_application_close(ctx);
            } else if save {
                self.recording = self.pending_recording.take();
                self.finish_recording();
                if !self.error.is_empty() {
                    self.sidebar.exit = false;
                    crate::ui_dialogs::cancel_application_close(ctx);
                }
            } else if discard {
                self.pending_recording = None;
            }
            if self.sidebar.exit
                && self.pending_recording.is_none()
                && !self.sidebar.editor.as_ref().is_some_and(Draft::modified)
            {
                self.sidebar.exit = false;
                crate::ui_dialogs::request_application_close(ctx);
            }
            if self.pending_recording.is_some() {
                return;
            }
        }
        let mut save = false;
        let mut discard = false;
        let editing_id = self.sidebar.editor.as_ref()
            .filter(|draft| draft.snapshot.is_some())
            .map(|draft| draft.id);
        let editing_global = self.sidebar.editor.as_ref().map(|draft| draft.global);
        let choices: Vec<_> = self
            .library
            .iter()
            .filter(|item| {
                Some(item.id) != editing_id
                    && editing_global.is_none_or(|global| item.global == global)
            })
            .map(|item| (item.id, item.name.clone()))
            .collect();
        let assigned: Vec<_> = self
            .library
            .iter()
            .filter(|item| Some(item.id) != editing_id)
            .filter_map(|item| item.hotkey)
            .collect();
        let editor_error = self.sidebar.display_error(&self.error);
        let focus_name = &mut self.sidebar.focus_name;
        if let Some(draft) = &mut self.sidebar.editor {
            let mut open = true;
            let title = if draft.snapshot.is_none() && draft.name.is_empty() {
                crate::i18n::text("msg.3bb104e418c29822")
            } else {
                &draft.name
            };
            crate::ui_dialogs::Window::new_display(crate::tr_format!(
                "msg.192b9aac06e36142",
                title,
                if draft.modified() { " *" } else { "" }
            ))
            .id(egui::Id::unique("macro-command-editor"))
            .open(&mut open)
            .default_size([1000.0, 650.0])
            .body_scroll(false)
            .show(ctx, |ui| {
                let screen_focused = ui.input(|input| input.raw.focused);
                let body_height =
                    (ui.available_height() - crate::ui_widgets::CONTROL - 16.).max(40.);
                egui::ScrollArea::vertical()
                    .id_salt("macro-editor-body")
                    .auto_shrink([false, false])
                    .max_height(body_height)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(if draft.modified() {
                                crate::i18n::text("msg.b1364c3063013bef")
                            } else {
                                crate::i18n::text("msg.2fe8f2fd72439d26")
                            });
                        });
                        let name_label = crate::i18n::text("msg.bab0bde172bb008b");
                        let hotkey_label = crate::i18n::text("msg.383ac4908f3e272c");
                        let name_label_w = crate::ui_widgets::measure_caption_width(ui, &[name_label]);
                        let hotkey_label_w =
                            crate::ui_widgets::measure_caption_width(ui, &[hotkey_label]);
                        let spacing = ui.spacing().item_spacing.x;
                        let available = ui.available_width();
                        let combo_w = 170.0_f32.min((available - hotkey_label_w - spacing - 12.).max(90.));
                        let hotkey_group_w = hotkey_label_w + combo_w + spacing * 2. + 12.;
                        let remaining_for_name =
                            available - name_label_w - hotkey_group_w - spacing * 2.;
                        let mut render_name = |ui: &mut egui::Ui, width: f32| {
                            crate::ui_widgets::field_label(ui, name_label);
                            let name_id = ui.make_persistent_id(("macro-draft-name", draft.id));
                            let name = crate::ui_widgets::pasteable_singleline_with_id(
                                ui,
                                name_id,
                                egui::TextEdit::singleline(&mut draft.name).desired_width(width),
                            );
                            if screen_focused && *focus_name {
                                *focus_name = false;
                                name.request_focus();
                                let mut state = egui::TextEdit::load_state(ui.ctx(), name.id)
                                    .unwrap_or_default();
                                state.cursor.set_char_range(Some(
                                    egui::text::CCursorRange::two(
                                        egui::text::CCursor::new(0),
                                        egui::text::CCursor::new(draft.name.chars().count()),
                                    ),
                                ));
                                egui::TextEdit::store_state(ui.ctx(), name.id, state);
                            }
                        };
                        let mut render_hotkey = |ui: &mut egui::Ui, combo_w: f32| {
                            crate::ui_widgets::field_label(ui, hotkey_label);
                            egui::ComboBox::from_id_salt("macro-editor-hotkey")
                                .width(combo_w)
                                .truncate()
                                .selected_text(super::hotkey_label(draft.hotkey))
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut draft.hotkey,
                                        None,
                                        crate::i18n::text("msg.ae6bef78e3c5ad94"),
                                    );
                                    for key in 1..=12 {
                                        ui.add_enabled_ui(!assigned.contains(&key), |ui| {
                                            ui.selectable_value(
                                                &mut draft.hotkey,
                                                Some(key),
                                                super::hotkey_label(Some(key)),
                                            );
                                        });
                                    }
                                });
                        };
                        if remaining_for_name >= 140.0 {
                            ui.horizontal(|ui| {
                                render_name(ui, remaining_for_name);
                                render_hotkey(ui, combo_w);
                            });
                        } else {
                            ui.horizontal(|ui| {
                                render_name(ui, f32::INFINITY);
                            });
                            ui.horizontal_wrapped(|ui| {
                                render_hotkey(ui, combo_w);
                            });
                        }
                        ui.separator();
                        let table_height = (body_height - 110.0).max(64.0);
                        action_table(ui, draft, &choices, table_height);
                        if ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::S))
                            && !draft.name.trim().is_empty()
                        {
                            save = true;
                        }
                        crate::ui_widgets::error_notification(ui, &editor_error);
                    });
                crate::ui_widgets::bottom_actions(ui, |ui| {
                    let save_label = crate::i18n::text("msg.7b958971400fc05a");
                    save |= ui
                        .add_enabled(
                            draft.modified() && !draft.name.trim().is_empty(),
                            crate::ui_widgets::primary_button(ui, save_label),
                        )
                        .on_hover_text(crate::ui_widgets::tooltip_with_shortcut(
                            save_label, "Ctrl+S",
                        ))
                        .clicked();
                });
                save = crate::ui_widgets::confirm_save(
                    ui.ctx(),
                    ui.scope_id().with("macro-editor-save"),
                    save,
                );
            });
            if !open {
                if draft.modified() {
                    draft.close = true;
                } else {
                    discard = true;
                }
            }
            if draft.close || self.sidebar.exit {
                let mut dialog_open = true;
                crate::ui_dialogs::Window::new("msg.01860c0dd0ce24cd")
                    .open(&mut dialog_open)
                    .id(egui::Id::unique("macro-discard-dialog"))
                    .collapsible(false)
                    .modal(true)
                    .show(ctx, |ui| {
                        ui.label(crate::i18n::text("msg.d9d788daff5c4123"));
                        crate::ui_widgets::dialog_actions(ui, |ui| {
                            if ui
                                .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                                .clicked()
                            {
                                draft.close = false;
                                if self.sidebar.exit {
                                    crate::ui_dialogs::cancel_application_close(ctx);
                                }
                                self.sidebar.exit = false;
                            }

                            if ui
                                .add_enabled(
                                    !draft.name.trim().is_empty(),
                                    crate::ui_widgets::primary_button(
                                        ui,
                                        crate::i18n::text("msg.b4d30cae52894cf0"),
                                    ),
                                )
                                .clicked()
                            {
                                save = true;
                            }
                            if ui
                                .button(crate::i18n::text("msg.1811b4de6890b7ab"))
                                .clicked()
                            {
                                discard = true;
                            }
                        });
                    });
                if !dialog_open {
                    draft.close = false;
                    if self.sidebar.exit {
                        crate::ui_dialogs::cancel_application_close(ctx);
                    }
                    self.sidebar.exit = false;
                }
            }
        }
        if save {
            match self.save_commands() {
                Ok(()) => {
                    self.error.clear();
                    if self.sidebar.exit
                        || self
                            .sidebar
                            .editor
                            .as_ref()
                            .is_some_and(|draft| draft.close)
                    {
                        discard = true;
                    }
                }
                Err(error) => self.sidebar.record_error(&mut self.error, error),
            }
        }
        if discard {
            self.sidebar.editor = None;
            if self.sidebar.exit {
                self.sidebar.exit = false;
                crate::ui_dialogs::request_application_close(ctx);
            }
        }
        if let Some(id) = self.sidebar.remove {
            let name = self
                .library
                .iter()
                .find(|item| item.id == id)
                .map(|item| item.name.as_str())
                .unwrap_or_else(|| crate::i18n::text("msg.b97a3b1426600538"));
            let mut remove = false;
            let mut cancel = false;
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.86046e63ab8460a1")
                .open(&mut dialog_open)
                .collapsible(false)
                .modal(true)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.ad810d8fd2f1ea26", name = name));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();

                        remove = crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.be99b13612015a48"),
                        )
                        .clicked();
                    });
                });
            if !dialog_open {
                cancel = true;
            }
            if cancel {
                self.sidebar.remove = None;
            }
            if remove {
                let result = (|| -> Result<()> {
                    if self
                        .sidebar
                        .editor
                        .as_ref()
                        .is_some_and(|draft| draft.id == id && draft.modified())
                    {
                        bail!(super::MacroPhrase("msg.e474c3b526f7fd0a"));
                    }
                    if self.library.iter().any(|item| {
                        item.actions
                            .iter()
                            .any(|action| matches!(action, Action::Call(nested) if *nested == id))
                    }) {
                        bail!(super::MacroPhrase("msg.6ae1c3bcc94c4252"));
                    }
                    let updated = self
                        .library
                        .iter()
                        .filter(|item| item.id != id)
                        .cloned()
                        .collect();
                    self.sidebar_commit(updated)?;
                    if self.selected == Some(id) {
                        self.selected = None;
                    }
                    if self
                        .sidebar
                        .rename
                        .as_ref()
                        .is_some_and(|rename| rename.id == id)
                    {
                        self.sidebar.rename = None;
                    }
                    if self
                        .sidebar
                        .editor
                        .as_ref()
                        .is_some_and(|draft| draft.id == id)
                    {
                        self.sidebar.editor = None;
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    self.sidebar.record_error(&mut self.error, error);
                }
                self.sidebar.remove = None;
            }
        }
        if let Some((binding, target, title, name)) = self.sidebar.run.clone() {
            let mut run = false;
            let mut cancel = false;
            let mut dialog_open = true;
            crate::ui_dialogs::Window::new("msg.60797fce4fdf5824")
                .open(&mut dialog_open)
                .collapsible(false)
                .modal(true)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!(
                        "msg.727fa47192da4ed2",
                        name = name,
                        title = title
                    ));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();

                        run = ui
                            .add_enabled(
                                terminal == Some(target),
                                crate::ui_widgets::primary_button(
                                    ui,
                                    crate::i18n::text("msg.f363b98de730d47d"),
                                ),
                            )
                            .clicked();
                    });
                    if terminal != Some(target) {
                        ui.small(crate::i18n::text("msg.1c148add8a9eee77"));
                    }
                });
            if !dialog_open {
                cancel = true;
            }
            if run {
                if self
                    .sidebar
                    .editor
                    .as_ref()
                    .is_some_and(|draft| draft.id == binding.id && draft.modified())
                {
                    let key = SAVE_MACRO_FIRST;
                    self.error = crate::i18n::text(key).into();
                    self.sidebar.error_object = None;
                    self.sidebar.error_key = Some(MacroErrorKey::new(key, self.error.clone()));
                } else if let Err(error) = self.start_bound(binding, target) {
                    self.sidebar.record_error(&mut self.error, error);
                }
                self.sidebar.run = None;
            }
            if cancel {
                self.sidebar.run = None;
            }
        }
    }
}


