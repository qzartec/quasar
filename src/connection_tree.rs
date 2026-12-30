use eframe::egui;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub key: String,
    pub name: String,
    pub entry: Entry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Ssh(usize),
    Other(usize),
}

impl Bookmark {
    pub fn new(entry: Entry, name: &str, identity: impl Serialize) -> Self {
        let data = serde_json::to_vec(&identity).expect("serializable bookmark identity");
        Self {
            key: format!("{:x}", Sha256::digest(data)),
            name: name.to_owned(),
            entry,
        }
    }
}

#[derive(Default)]
pub struct Selection {
    keys: std::collections::HashSet<String>,
    anchor: Option<String>,
    cursor: crate::ui_widgets::ListCursorState,
    focused_group: Option<String>,
    widget_ids: std::collections::HashSet<egui::Id>,
}

impl Selection {
    fn click(&mut self, key: &str, visible: &[String], modifiers: egui::Modifiers) {
        if modifiers.shift {
            let anchor = self
                .anchor
                .as_ref()
                .and_then(|anchor| visible.iter().position(|id| id == anchor));
            let current = visible.iter().position(|id| id == key);
            if let (Some(anchor), Some(current)) = (anchor, current) {
                if !(modifiers.command || modifiers.ctrl) {
                    self.keys.clear();
                }
                self.keys.extend(
                    visible[anchor.min(current)..=anchor.max(current)]
                        .iter()
                        .cloned(),
                );
                return;
            }
        }
        if modifiers.command || modifiers.ctrl {
            if !self.keys.remove(key) {
                self.keys.insert(key.to_owned());
            }
        } else {
            self.keys.clear();
            self.keys.insert(key.to_owned());
        }
        self.anchor = Some(key.to_owned());
    }
}

#[derive(Default)]
pub struct Actions {
    pub selected: Vec<Entry>,
    pub group: Option<String>,
    pub open_group_wave: Option<String>,
    pub run_on_hosts_group: Option<String>,
    pub add_to_group: Option<(String, egui::Rect)>,
    pub edit: Option<Entry>,
    pub duplicate: Option<Entry>,
    pub remove: Option<Entry>,
}

#[derive(Clone, Debug)]
enum VisibleRow {
    Group {
        key: String,
        parent_key: String,
        label: String,
        open: bool,
        has_body: bool,
    },
    Bookmark {
        key: String,
        name: String,
        entry: Entry,
        group_key: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FocusTarget {
    Group(String),
    Bookmark(String),
}

#[derive(Default)]
pub struct Group {
    name: String,
    key: String,
    children: Vec<Group>,
    child_index: std::collections::HashMap<String, usize>,
    bookmarks: Vec<Bookmark>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl Group {
    pub fn add(&mut self, group: &str, bookmark: Bookmark) {
        let mut node = self;
        let parts: Vec<_> = group
            .split('/')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        for part in if parts.is_empty() { vec![""] } else { parts } {
            let key = format!("{}/{}", node.key, part);
            let index = *node.child_index.entry(part.to_owned()).or_insert_with(|| {
                let index = node.children.len();
                node.children.push(Group {
                    name: part.to_owned(),
                    key,
                    ..Group::default()
                });
                index
            });
            node = &mut node.children[index];
        }
        node.bookmarks.push(bookmark);
    }

    pub fn arrange(&mut self, order: &Order, sort: Option<bool>) {
        self.arrange_subtree(
            &order
                .groups
                .iter()
                .enumerate()
                .map(|(index, key)| (key.as_str(), index))
                .collect(),
            &order
                .bookmarks
                .iter()
                .enumerate()
                .map(|(index, key)| (key.as_str(), index))
                .collect(),
            sort,
        );
    }

    fn arrange_subtree(
        &mut self,
        groups: &std::collections::HashMap<&str, usize>,
        bookmarks: &std::collections::HashMap<&str, usize>,
        sort: Option<bool>,
    ) {
        arrange(&mut self.children, groups, sort, |group| {
            (&group.key, &group.name)
        });
        arrange(&mut self.bookmarks, bookmarks, sort, |bookmark| {
            (&bookmark.key, &bookmark.name)
        });
        self.child_index.clear();
        for (index, child) in self.children.iter_mut().enumerate() {
            self.child_index.insert(child.name.clone(), index);
            child.arrange_subtree(groups, bookmarks, sort);
        }
    }

    pub fn order(&self) -> Order {
        fn collect(group: &Group, order: &mut Order) {
            order
                .groups
                .extend(group.children.iter().map(|child| child.key.clone()));
            order
                .bookmarks
                .extend(group.bookmarks.iter().map(|bookmark| bookmark.key.clone()));
            for child in &group.children {
                collect(child, order);
            }
        }
        let mut order = Order::default();
        collect(self, &mut order);
        order
    }

    fn visit(&self, callback: &mut impl FnMut(&Bookmark)) {
        for bookmark in &self.bookmarks {
            callback(bookmark);
        }
        for group in &self.children {
            group.visit(callback);
        }
    }

    pub fn selected_entries(&self, selection: &Selection) -> Vec<Entry> {
        let mut entries = Vec::new();
        self.visit(&mut |bookmark| {
            if selection.keys.contains(&bookmark.key) {
                entries.push(bookmark.entry);
            }
        });
        entries
    }

    pub fn entries_in(&self, group: &str) -> Vec<Entry> {
        let mut entries = Vec::new();
        if let Some(group) = self.find_group(group) {
            group.visit(&mut |bookmark| entries.push(bookmark.entry));
        }
        entries
    }

    fn find_group(&self, key: &str) -> Option<&Group> {
        if self.key == key {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find_group(key))
    }

    #[allow(dead_code)]
    pub fn key_set(&self) -> HashSet<String> {
        let mut keys = HashSet::new();
        self.all_keys(&mut keys);
        keys
    }

    pub fn selection_has_ssh(&self, selection: &Selection) -> bool {
        let mut found = false;
        self.visit(&mut |bookmark| {
            if matches!(bookmark.entry, Entry::Ssh(_)) && selection.keys.contains(&bookmark.key) {
                found = true;
            }
        });
        found
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show(
        &self,
        ui: &mut egui::Ui,
        searching: bool,
        single_click_connect: bool,
        moving: &mut Option<(Drag, Drag)>,
        selection: &mut Selection,
        card: impl FnMut(&mut egui::Ui, Entry, bool) -> egui::Response,
    ) -> Actions {
        self.show_with_existing(
            ui,
            searching,
            single_click_connect,
            moving,
            selection,
            None,
            card,
        )
    }

    #[allow(dead_code)]
    pub fn show_with_all_groups(
        &self,
        ui: &mut egui::Ui,
        searching: bool,
        single_click_connect: bool,
        moving: &mut Option<(Drag, Drag)>,
        selection: &mut Selection,
        all_groups: &Group,
        card: impl FnMut(&mut egui::Ui, Entry, bool) -> egui::Response,
    ) -> Actions {
        let existing = all_groups.key_set();
        self.show_with_existing_and_ssh(
            ui,
            searching,
            single_click_connect,
            moving,
            selection,
            Some(&existing),
            Some(all_groups.selection_has_ssh(selection)),
            card,
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show_with_existing(
        &self,
        ui: &mut egui::Ui,
        searching: bool,
        single_click_connect: bool,
        moving: &mut Option<(Drag, Drag)>,
        selection: &mut Selection,
        all_existing_keys: Option<&HashSet<String>>,
        card: impl FnMut(&mut egui::Ui, Entry, bool) -> egui::Response,
    ) -> Actions {
        self.show_with_existing_and_ssh(
            ui,
            searching,
            single_click_connect,
            moving,
            selection,
            all_existing_keys,
            None,
            card,
        )
    }

    fn show_with_existing_and_ssh(
        &self,
        ui: &mut egui::Ui,
        searching: bool,
        single_click_connect: bool,
        moving: &mut Option<(Drag, Drag)>,
        selection: &mut Selection,
        all_existing_keys: Option<&HashSet<String>>,
        all_selection_has_ssh: Option<bool>,
        mut card: impl FnMut(&mut egui::Ui, Entry, bool) -> egui::Response,
    ) -> Actions {
        if let Some(existing) = all_existing_keys {
            selection.keys.retain(|key| existing.contains(key));
        } else if !searching {
            let mut existing = HashSet::new();
            self.all_keys(&mut existing);
            selection.keys.retain(|key| existing.contains(key));
        }
        let tree_has_ssh = all_selection_has_ssh.unwrap_or_else(|| self.selection_has_ssh(selection));
        let mut rows = Vec::new();
        self.collect_visible_rows(ui, searching, &mut rows);
        let keys: Vec<String> = rows
            .iter()
            .filter_map(|row| match row {
                VisibleRow::Bookmark { key, .. } => Some(key.clone()),
                VisibleRow::Group { .. } => None,
            })
            .collect();
        if let Some(idx) = selection.cursor.index {
            if idx >= rows.len() {
                selection.cursor.index = if rows.is_empty() {
                    None
                } else {
                    Some(rows.len() - 1)
                };
            }
        }
        if selection.cursor.index.is_none() && !rows.is_empty() {
            selection.cursor.index = selection
                .focused_group
                .as_ref()
                .and_then(|group_key| {
                    rows.iter().position(|row| {
                        matches!(row, VisibleRow::Group { key, .. } if key == group_key)
                    })
                })
                .or_else(|| {
                    selection.anchor.as_ref().and_then(|anchor| {
                        rows.iter().position(|row| {
                            matches!(row, VisibleRow::Bookmark { key, .. } if key == anchor)
                        })
                    })
                })
                .or_else(|| {
                    rows.iter().position(|row| match row {
                        VisibleRow::Bookmark { key, .. } => selection.keys.contains(key),
                        VisibleRow::Group { .. } => false,
                    })
                });
        }
        let viewport = ui.ctx().viewport_id();
        let terminal_captured = ui.ctx().data(|data| {
            data.get_temp::<bool>(egui::Id::unique((
                "codebase-terminal-keyboard-capture",
                viewport,
            )))
            .unwrap_or(false)
        });
        let focused_id = ui.memory(|m| m.focused());
        let tree_focused = focused_id.is_some_and(|id| selection.widget_ids.contains(&id));
        let text_edit_focused =
            focused_id.is_some_and(|id| egui::TextEdit::load_state(ui.ctx(), id).is_some());
        let can_handle_keys = tree_focused
            && !text_edit_focused
            && !crate::ui_dialogs::modal_is_open(ui.ctx())
            && !terminal_captured;
        let mut actions = Actions::default();
        let mut focus_target: Option<FocusTarget> = None;
        if can_handle_keys && !rows.is_empty() {
            let shift_held = ui.input(|i| i.modifiers.shift);
            let plain_left =
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
            let plain_right =
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
            if plain_left {
                if let Some(cur) = selection.cursor.index {
                    match &rows[cur] {
                        VisibleRow::Group {
                            key,
                            parent_key,
                            open,
                            ..
                        } => {
                            if *open && !searching {
                                let id = egui::Id::unique(("saved-group", key));
                                let mut state =
                                    egui::collapsing_header::CollapsingState::load_with_default_open(
                                        ui.ctx(),
                                        id,
                                        true,
                                    );
                                state.set_open(false);
                                state.store(ui.ctx());
                                focus_target = Some(FocusTarget::Group(key.clone()));
                            } else if !parent_key.is_empty() {
                                if let Some(parent_idx) = rows.iter().position(|row| {
                                    matches!(row, VisibleRow::Group { key: k, .. } if k == parent_key)
                                }) {
                                    selection.cursor.index = Some(parent_idx);
                                    selection.focused_group = Some(parent_key.clone());
                                    focus_target = Some(FocusTarget::Group(parent_key.clone()));
                                }
                            }
                        }
                        VisibleRow::Bookmark { group_key, .. } => {
                            if let Some(parent_idx) = rows.iter().position(|row| {
                                matches!(row, VisibleRow::Group { key: k, .. } if k == group_key)
                            }) {
                                selection.cursor.index = Some(parent_idx);
                                selection.focused_group = Some(group_key.clone());
                                focus_target = Some(FocusTarget::Group(group_key.clone()));
                            }
                        }
                    }
                }
            } else if plain_right {
                if let Some(cur) = selection.cursor.index {
                    if let VisibleRow::Group {
                        key,
                        open,
                        has_body,
                        ..
                    } = &rows[cur]
                    {
                        if !*open && !searching {
                            let id = egui::Id::unique(("saved-group", key));
                            let mut state =
                                egui::collapsing_header::CollapsingState::load_with_default_open(
                                    ui.ctx(),
                                    id,
                                    true,
                                );
                            state.set_open(true);
                            state.store(ui.ctx());
                            focus_target = Some(FocusTarget::Group(key.clone()));
                        } else if *has_body && cur + 1 < rows.len() {
                            let next_idx = cur + 1;
                            selection.cursor.index = Some(next_idx);
                            focus_target = Some(self.apply_cursor_selection(
                                selection,
                                &rows[next_idx],
                                &keys,
                                false,
                            ));
                        }
                    }
                }
            } else {
                let page_size = ((ui.available_height() / 54.0).floor() as usize).clamp(1, 12);
                match selection
                    .cursor
                    .handle_keys(ui, rows.len(), page_size, |idx| match &rows[idx] {
                        VisibleRow::Group { label, .. } => label.clone(),
                        VisibleRow::Bookmark { name, .. } => name.clone(),
                    }) {
                    crate::ui_widgets::ListKeyAction::Moved(next_idx) => {
                        focus_target = Some(self.apply_cursor_selection(
                            selection,
                            &rows[next_idx],
                            &keys,
                            shift_held,
                        ));
                    }
                    crate::ui_widgets::ListKeyAction::Activate(idx) => match &rows[idx] {
                        VisibleRow::Group { key, open, .. } => {
                            if !searching {
                                let id = egui::Id::unique(("saved-group", key));
                                let mut state =
                                    egui::collapsing_header::CollapsingState::load_with_default_open(
                                        ui.ctx(),
                                        id,
                                        true,
                                    );
                                state.set_open(!*open);
                                state.store(ui.ctx());
                            }
                            focus_target = Some(FocusTarget::Group(key.clone()));
                        }
                        VisibleRow::Bookmark { key, entry, .. } => {
                            if selection.keys.contains(key) && selection.keys.len() > 1 {
                                actions.selected = self.selected_entries(selection);
                            } else {
                                actions.selected = vec![*entry];
                            }
                        }
                    },
                    crate::ui_widgets::ListKeyAction::None => {}
                }
            }
        }
        let keyboard_target_bookmark = can_handle_keys
            .then(|| {
                selection.cursor.index.and_then(|idx| match rows.get(idx) {
                    Some(VisibleRow::Bookmark { key, .. }) if selection.focused_group.is_none() => {
                        Some(key.clone())
                    }
                    _ => None,
                })
            })
            .flatten();
        selection.widget_ids.clear();
        self.show_children(
            ui,
            searching,
            single_click_connect,
            moving,
            selection,
            &rows,
            &keys,
            tree_has_ssh,
            focus_target.as_ref(),
            keyboard_target_bookmark.as_deref(),
            &mut actions,
            &mut card,
        );
        if can_handle_keys {
            if let Some(VisibleRow::Bookmark { entry, .. }) =
                selection.cursor.index.and_then(|idx| rows.get(idx))
            {
                if selection.focused_group.is_none() {
                    if ui
                        .ctx()
                        .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2))
                    {
                        actions.edit = Some(*entry);
                    } else if ui
                        .ctx()
                        .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D))
                    {
                        actions.duplicate = Some(*entry);
                    } else if ui
                        .ctx()
                        .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
                    {
                        actions.remove = Some(*entry);
                    }
                }
            }
        }
        actions
    }

    fn apply_cursor_selection(
        &self,
        selection: &mut Selection,
        row: &VisibleRow,
        keys: &[String],
        shift_held: bool,
    ) -> FocusTarget {
        match row {
            VisibleRow::Group { key, .. } => {
                selection.keys.clear();
                if let Some(group) = self.find_group(key) {
                    group.visit(&mut |bookmark| {
                        selection.keys.insert(bookmark.key.clone());
                    });
                }
                selection.anchor = None;
                selection.focused_group = Some(key.clone());
                FocusTarget::Group(key.clone())
            }
            VisibleRow::Bookmark { key, .. } => {
                let modifiers = if shift_held {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                };
                selection.click(key, keys, modifiers);
                selection.focused_group = None;
                FocusTarget::Bookmark(key.clone())
            }
        }
    }

    fn all_keys(&self, keys: &mut HashSet<String>) {
        self.visit(&mut |bookmark| {
            keys.insert(bookmark.key.clone());
        });
    }

    fn collect_visible_rows(&self, ui: &egui::Ui, searching: bool, rows: &mut Vec<VisibleRow>) {
        for group in &self.children {
            let label = if group.name.is_empty() {
                crate::i18n::text("msg.9ed5aecdd190af4c").to_owned()
            } else {
                group.name.clone()
            };
            let id = egui::Id::unique(("saved-group", &group.key));
            let open = searching
                || egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    id,
                    true,
                )
                .is_open();
            let has_body = !group.bookmarks.is_empty() || !group.children.is_empty();
            rows.push(VisibleRow::Group {
                key: group.key.clone(),
                parent_key: self.key.clone(),
                label,
                open,
                has_body,
            });
            if open {
                for bookmark in &group.bookmarks {
                    rows.push(VisibleRow::Bookmark {
                        key: bookmark.key.clone(),
                        name: bookmark.name.clone(),
                        entry: bookmark.entry,
                        group_key: group.key.clone(),
                    });
                }
                group.collect_visible_rows(ui, searching, rows);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn show_children(
        &self,
        ui: &mut egui::Ui,
        searching: bool,
        single_click_connect: bool,
        moving: &mut Option<(Drag, Drag)>,
        selection: &mut Selection,
        rows: &[VisibleRow],
        keys: &[String],
        tree_has_ssh: bool,
        focus_target: Option<&FocusTarget>,
        keyboard_target_bookmark: Option<&str>,
        actions: &mut Actions,
        card: &mut impl FnMut(&mut egui::Ui, Entry, bool) -> egui::Response,
    ) {
        for group in &self.children {
            let label = if group.name.is_empty() {
                crate::i18n::text("msg.9ed5aecdd190af4c")
            } else {
                &group.name
            };
            let id = egui::Id::unique(("saved-group", &group.key));
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                true,
            );
            let was_open = state.is_open();
            if searching {
                state.set_open(true);
            }
            state
                .show_header(ui, |ui| {
                    let response =
                        ui.add(egui::Label::new(label).sense(egui::Sense::click_and_drag()));
                    selection.widget_ids.insert(response.id);
                    if focus_target == Some(&FocusTarget::Group(group.key.clone())) {
                        response.request_focus();
                        response.scroll_to_me(None);
                    }
                    if selection.focused_group.as_deref() == Some(group.key.as_str())
                        && response.has_focus()
                    {
                        ui.painter().rect_stroke(
                            response.rect.expand(2.0),
                            3.0,
                            ui.visuals().selection.stroke, egui::StrokeKind::Inside,);
                    }
                    if !searching {
                        drag_row(
                            ui,
                            &response,
                            Drag::Group(self.key.clone(), group.key.clone()),
                            moving,
                        );
                    }
                    if response.clicked() || response.secondary_clicked() {
                        response.request_focus();
                        selection.keys.clear();
                        group.visit(&mut |bookmark| {
                            selection.keys.insert(bookmark.key.clone());
                        });
                        selection.anchor = None;
                        selection.focused_group = Some(group.key.clone());
                        selection.cursor.index = rows.iter().position(|row| {
                            matches!(row, VisibleRow::Group { key, .. } if key == &group.key)
                        });
                    }
                    if response.double_clicked() {
                        actions.open_group_wave = Some(group.key.clone());
                    }
                    ui.memory_mut(|memory| {
                        memory.set_focus_lock_filter(
                            response.id,
                            egui::EventFilter {
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                ..Default::default()
                            },
                        );
                    });
                    let add_id = ui.make_persistent_id(("saved-group-add", &group.key));
                    let add_label = crate::i18n::text("msg.19bb65cdf34ab271");
                    let (add_rect, _) = ui.allocate_exact_size(
                        egui::vec2(24.0, 24.0),
                        egui::Sense::hover(),
                    );
                    let add_resp = ui.interact(add_rect, add_id, egui::Sense::click());
                    add_resp.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, add_label)
                    });
                    if add_resp.hovered() || add_resp.has_focus() {
                        ui.painter().rect_filled(
                            add_rect,
                            4.0,
                            ui.visuals().widgets.hovered.weak_bg_fill,
                        );
                    }
                    let plus_color = if add_resp.hovered() || add_resp.has_focus() {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().text_color()
                    };
                    crate::ui_widgets::paint_icon(
                        ui,
                        add_rect.shrink(4.0),
                        crate::ui_widgets::Icon::Plus,
                        egui::Stroke::new(1.5_f32, plus_color),
                    );
                    if add_resp.has_focus() {
                        crate::ui_widgets::paint_button_focus_ring(ui, add_rect, 4.0);
                    }
                    let add_resp = add_resp.on_hover_text(add_label);
                    if add_resp.clicked() {
                        actions.add_to_group = Some((group.key.clone(), add_rect));
                    }
                    response.context_menu(|ui| {
                        crate::ui_widgets::configure_singleline_menu(ui);
                        if ui
                            .add(egui::Button::new(crate::i18n::text(
                                "msg.36b4c0b07f08c596",
                            )))
                            .clicked()
                        {
                            actions.open_group_wave = Some(group.key.clone());
                            ui.close();
                        }
                        if ui
                            .button(crate::i18n::text("msg.d10f4ca2ba19b4f2"))
                            .clicked()
                        {
                            actions.open_group_wave = Some(group.key.clone());
                            ui.close();
                        }
                        ui.separator();
                        let policy = crate::enterprise_policy::current();
                        if ui
                            .add_enabled(
                                policy.allow_ssh,
                                egui::Button::new(crate::i18n::text("msg.d5c89404dda1b3cc")),
                            )
                            .clicked()
                        {
                            actions.run_on_hosts_group = Some(group.key.clone());
                            ui.close();
                        }
                    });
                    response
                })
                .body(|ui| {
                    for bookmark in &group.bookmarks {
                        ui.push_id(
                            (
                                &bookmark.key,
                                match bookmark.entry {
                                    Entry::Ssh(i) | Entry::Other(i) => i,
                                },
                            ),
                            |ui| {
                                let is_selected = selection.keys.contains(&bookmark.key);
                                let is_keyboard_target =
                                    keyboard_target_bookmark == Some(bookmark.key.as_str());
                                ui.ctx().data_mut(|data| {
                                    data.insert_temp(
                                        egui::Id::unique("connection-tree-selection-has-ssh"),
                                        is_selected && tree_has_ssh,
                                    );
                                    data.insert_temp(
                                        egui::Id::unique("connection-tree-keyboard-target"),
                                        is_keyboard_target,
                                    );
                                });
                                let response = card(ui, bookmark.entry, is_selected);
                                ui.ctx().data_mut(|data| {
                                    data.remove_temp::<bool>(egui::Id::unique(
                                        "connection-tree-selection-has-ssh",
                                    ));
                                    data.remove_temp::<bool>(egui::Id::unique(
                                        "connection-tree-keyboard-target",
                                    ));
                                });
                                selection.widget_ids.insert(response.id);
                                if focus_target == Some(&FocusTarget::Bookmark(bookmark.key.clone()))
                                {
                                    response.request_focus();
                                    response.scroll_to_me(None);
                                }
                                let modifiers = ui.input(|input| input.modifiers);
                                let plain_modifiers =
                                    !(modifiers.command || modifiers.ctrl) && !modifiers.shift;
                                if response.clicked() {
                                    response.request_focus();
                                    selection.click(&bookmark.key, keys, modifiers);
                                    selection.focused_group = None;
                                    selection.cursor.index = rows.iter().position(|row| {
                                        matches!(row, VisibleRow::Bookmark { key, .. } if key == &bookmark.key)
                                    });
                                    if single_click_connect && plain_modifiers && !response.dragged() {
                                        actions.selected = vec![bookmark.entry];
                                    }
                                }
                                if response.secondary_clicked() {
                                    response.request_focus();
                                    selection.focused_group = None;
                                    selection.cursor.index = rows.iter().position(|row| {
                                        matches!(row, VisibleRow::Bookmark { key, .. } if key == &bookmark.key)
                                    });
                                    if !selection.keys.contains(&bookmark.key) {
                                        selection.click(&bookmark.key, keys, egui::Modifiers::NONE);
                                    }
                                }
                                ui.memory_mut(|memory| {
                                    memory.set_focus_lock_filter(
                                        response.id,
                                        egui::EventFilter {
                                            horizontal_arrows: true,
                                            vertical_arrows: true,
                                            ..Default::default()
                                        },
                                    );
                                });
                                if !single_click_connect
                                    && response.double_clicked()
                                    && plain_modifiers
                                {
                                    actions.selected = vec![bookmark.entry];
                                }
                                if !searching {
                                    drag_row(
                                        ui,
                                        &response,
                                        Drag::Bookmark(group.key.clone(), bookmark.key.clone()),
                                        moving,
                                    );
                                }
                            },
                        );
                    }
                    group.show_children(
                        ui,
                        searching,
                        single_click_connect,
                        moving,
                        selection,
                        rows,
                        keys,
                        tree_has_ssh,
                        focus_target,
                        keyboard_target_bookmark,
                        actions,
                        card,
                    );
                });
            if let Some(mut stored) = egui::collapsing_header::CollapsingState::load(ui.ctx(), id) {
                if searching {
                    stored.set_open(was_open);
                }
                stored.store(ui.ctx());
            }
        }
    }
}

fn arrange<T>(
    items: &mut [T],
    positions: &std::collections::HashMap<&str, usize>,
    sort: Option<bool>,
    keys: impl Fn(&T) -> (&str, &str),
) {
    items.sort_by_cached_key(|item| {
        let (key, name) = keys(item);
        (
            positions.get(key).copied().unwrap_or(usize::MAX),
            name.to_lowercase(),
        )
    });
    if let Some(descending) = sort {
        items.sort_by_cached_key(|item| keys(item).1.to_lowercase());
        if descending {
            items.reverse();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drag {
    Group(String, String),
    Bookmark(String, String),
}

fn drag_row(
    ui: &egui::Ui,
    response: &egui::Response,
    row: Drag,
    moving: &mut Option<(Drag, Drag)>,
) {
    response.dnd_set_drag_payload(row.clone());
    if let Some(source) = response.dnd_hover_payload::<Drag>() {
        if source.as_ref() != &row && source.siblings(&row) {
            ui.painter()
                .rect_stroke(response.rect, 3.0_f32, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
        }
    }
    if let Some(source) = response.dnd_release_payload::<Drag>() {
        if source.as_ref() != &row && source.siblings(&row) {
            *moving = Some((source.as_ref().clone(), row));
        }
    }
}

impl Drag {
    fn siblings(&self, target: &Self) -> bool {
        match (self, target) {
            (Self::Group(parent, _), Self::Group(other, _))
            | (Self::Bookmark(parent, _), Self::Bookmark(other, _)) => parent == other,
            _ => false,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Order {
    groups: Vec<String>,
    bookmarks: Vec<String>,
    pub next_descending: bool,
}

impl Order {
    pub fn move_item(&mut self, from: Drag, to: Drag) {
        if !from.siblings(&to) {
            return;
        }
        let (items, from, to) = match (from, to) {
            (Drag::Group(_, from), Drag::Group(_, to)) => (&mut self.groups, from, to),
            (Drag::Bookmark(_, from), Drag::Bookmark(_, to)) => (&mut self.bookmarks, from, to),
            _ => return,
        };
        if let Some((i, j)) = items
            .iter()
            .position(|key| *key == from)
            .zip(items.iter().position(|key| *key == to))
        {
            let key = items.remove(i);
            items.insert(j, key);
        }
    }
}


