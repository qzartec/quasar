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
}

#[derive(Default)]
pub struct Group {
    name: String,
    key: String,
    children: Vec<Group>,
    child_index: std::collections::HashMap<String, usize>,
    bookmarks: Vec<Bookmark>,
}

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
        fn find<'a>(node: &'a Group, key: &str) -> Option<&'a Group> {
            if node.key == key {
                return Some(node);
            }
            node.children.iter().find_map(|child| find(child, key))
        }
        let mut entries = Vec::new();
        if let Some(group) = find(self, group) {
            group.visit(&mut |bookmark| entries.push(bookmark.entry));
        }
        entries
    }

    pub fn show(
        &self,
        ui: &mut egui::Ui,
        searching: bool,
        single_click_connect: bool,
        moving: &mut Option<(Drag, Drag)>,
        selection: &mut Selection,
        mut card: impl FnMut(&mut egui::Ui, Entry, bool) -> egui::Response,
    ) -> Actions {
        let mut existing = HashSet::new();
        self.all_keys(&mut existing);
        selection.keys.retain(|key| existing.contains(key));
        let mut keys = Vec::new();
        self.visible_keys(ui, searching, &mut keys);
        let mut actions = Actions::default();
        self.show_children(
            ui,
            searching,
            single_click_connect,
            moving,
            selection,
            &keys,
            &mut actions,
            &mut card,
        );
        actions
    }

    fn all_keys(&self, keys: &mut HashSet<String>) {
        self.visit(&mut |bookmark| {
            keys.insert(bookmark.key.clone());
        });
    }

    fn visible_keys(&self, ui: &mut egui::Ui, searching: bool, keys: &mut Vec<String>) {
        for group in &self.children {
            let id = egui::Id::new(("saved-group", &group.key));
            let open = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                true,
            )
            .is_open();
            if searching || open {
                keys.extend(group.bookmarks.iter().map(|bookmark| bookmark.key.clone()));
                group.visible_keys(ui, searching, keys);
            }
        }
    }

    fn show_children(
        &self,
        ui: &mut egui::Ui,
        searching: bool,
        single_click_connect: bool,
        moving: &mut Option<(Drag, Drag)>,
        selection: &mut Selection,
        keys: &[String],
        actions: &mut Actions,
        card: &mut impl FnMut(&mut egui::Ui, Entry, bool) -> egui::Response,
    ) {
        for group in &self.children {
            let label = if group.name.is_empty() {
                crate::i18n::text("msg.9ed5aecdd190af4c")
            } else {
                &group.name
            };
            let id = egui::Id::new(("saved-group", &group.key));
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
                    if !searching {
                        drag_row(
                            ui,
                            &response,
                            Drag::Group(self.key.clone(), group.key.clone()),
                            moving,
                        );
                    }
                    if response.clicked() || response.secondary_clicked() {
                        selection.keys.clear();
                        group.visit(&mut |bookmark| {
                            selection.keys.insert(bookmark.key.clone());
                        });
                        selection.anchor = None;
                    }
                    if response.double_clicked() {
                        actions.group = Some(group.key.clone());
                    }
                    response.context_menu(|ui| {
                        if ui
                            .add(
                                egui::Button::new(crate::i18n::text("msg.36b4c0b07f08c596"))
                                    .shortcut_text("Enter"),
                            )
                            .clicked()
                        {
                            actions.group = Some(group.key.clone());
                            ui.close_menu();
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
                                let response = card(
                                    ui,
                                    bookmark.entry,
                                    selection.keys.contains(&bookmark.key),
                                );
                                let modifiers = ui.input(|input| input.modifiers);
                                let plain_modifiers =
                                    !(modifiers.command || modifiers.ctrl) && !modifiers.shift;
                                if response.clicked() {
                                    selection.click(&bookmark.key, keys, modifiers);
                                    if single_click_connect && plain_modifiers && !response.dragged() {
                                        actions.selected = vec![bookmark.entry];
                                    }
                                }
                                if response.secondary_clicked()
                                    && !selection.keys.contains(&bookmark.key)
                                {
                                    selection.click(&bookmark.key, keys, egui::Modifiers::NONE);
                                }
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
                        keys,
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
                .rect_stroke(response.rect, 3., ui.visuals().selection.stroke);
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


