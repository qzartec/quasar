use anyhow::{bail, Context, Result};
use eframe::egui;
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Ftp,
    S3,
    Rdp,
    Vnc,
    Ports,
    Launcher,
    Tunnel,
    Smb,
    Nfs,
}
impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ftp => "FTP / SFTP",
            Self::S3 => "AWS S3",
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Ports => crate::i18n::text("msg.5b11e2a61245bc7b"),
            Self::Launcher => crate::i18n::text("msg.1a3bd33b60e2ba7e"),
            Self::Tunnel => crate::i18n::text("msg.2ff7e733d3b7c878"),
            Self::Smb => "SMB",
            Self::Nfs => "NFS",
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    pub kind: Kind,
    pub index: usize,
    pub name: String,
    pub group: String,
    pub detail: String,
    pub(crate) address: String,
    pub(crate) ping_host: Option<String>,
    pub(crate) fingerprint: Vec<u8>,
}
pub fn entry<T: Serialize>(kind: Kind, index: usize, profile: &T, detail: String) -> Entry {
    let value = serde_json::to_value(profile).expect("serializable connection profile");
    let network_target = match kind {
        Kind::Ftp | Kind::Rdp | Kind::Vnc | Kind::Smb | Kind::Nfs => true,
        Kind::Ports => matches!(value["protocol"].as_str(), Some("Telnet" | "Tcp")),
        _ => false,
    };
    Entry {
        kind,
        index,
        name: value["name"].as_str().unwrap_or("").into(),
        group: value["group"].as_str().unwrap_or("").trim().into(),
        address: ["host", "address", "server", "endpoint", "target", "bucket"]
            .iter()
            .filter_map(|field| value[*field].as_str())
            .find(|address| !address.is_empty())
            .unwrap_or("")
            .to_owned(),
        detail,
        ping_host: network_target
            .then(|| value["host"].as_str().map(str::to_owned))
            .flatten(),
        fingerprint: Sha256::digest(serde_json::to_vec(profile).expect("serializable profile"))
            .to_vec(),
    }
}
pub(crate) fn duplicate_name<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> String {
    let names: std::collections::HashSet<_> = names.collect();
    (2..)
        .map(|number| format!("{name} ({number})"))
        .find(|candidate| !names.contains(candidate.as_str()))
        .expect("finite saved profile list")
}

pub(crate) fn duplicate_profiles<T: Serialize + DeserializeOwned + Clone>(
    profiles: &[T],
    source: &Entry,
) -> Result<(Vec<T>, Entry)> {
    let profile = checked(profiles, source)?;
    let values = profiles
        .iter()
        .map(serde_json::to_value)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let name = duplicate_name(
        &source.name,
        values.iter()
            .filter(|value| value["group"].as_str().unwrap_or("").trim() == source.group.as_str())
            .filter_map(|value| value["name"].as_str()),
    );
    let mut value = serde_json::to_value(profile)?;
    value["name"] = name.into();
    let profile: T = serde_json::from_value(value)?;
    let duplicate = entry(source.kind, profiles.len(), &profile, source.detail.clone());
    let mut updated = profiles.to_vec();
    updated.push(profile);
    Ok((updated, duplicate))
}

pub(crate) fn duplicate<T: Serialize + DeserializeOwned + Clone>(
    file: &str,
    profiles: &mut Vec<T>,
    source: &Entry,
) -> Result<Entry> {
    let (updated, duplicate) = duplicate_profiles(profiles, source)?;
    save(file, profiles, &updated)?;
    *profiles = updated;
    Ok(duplicate)
}

pub fn checked<T: Serialize + Clone>(profiles: &[T], entry: &Entry) -> Result<T> {
    let profile = profiles
        .get(entry.index)
        .context(crate::i18n::text("msg.66cfb8bcd738db9e"))?;
    if Sha256::digest(serde_json::to_vec(profile)?).as_slice() != entry.fingerprint {
        bail!(crate::i18n::text("msg.609787db9c6c518c"));
    }
    Ok(profile.clone())
}
pub fn save<T: Serialize + DeserializeOwned>(
    file: &str,
    expected: &[T],
    updated: &[T],
) -> Result<()> {
    save_with_lock(file, &format!("{file}.lock"), expected, updated)
}

pub(crate) fn save_with_lock<T: Serialize + DeserializeOwned>(
    file: &str,
    lock_file: &str,
    expected: &[T],
    updated: &[T],
) -> Result<()> {
    let lock_path = crate::storage::path(lock_file)?;
    std::fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::i18n::text("msg.5aae4ec17d590778"))?,
    )?;
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))
        .context(crate::i18n::text("msg.5e681c777f955499"))?;
    let current: Vec<T> = match crate::storage::read_profile_bytes(&crate::storage::path(file)?)? {
        Some(bytes) => {
            serde_json::from_slice(&bytes).context(crate::i18n::text("msg.3a231260b0b4234d"))?
        }
        None => Vec::new(),
    };
    if serde_json::to_value(&current)? != serde_json::to_value(expected)? {
        bail!(crate::i18n::text("msg.a042641ce000729d"));
    }
    crate::storage::save(file, &updated)
}
pub fn remove<T: Serialize + DeserializeOwned + Clone>(
    file: &str,
    profiles: &[T],
    entry: &Entry,
) -> Result<Vec<T>> {
    checked(profiles, entry)?;
    let mut updated = profiles.to_vec();
    updated.remove(entry.index);
    save(file, profiles, &updated)?;
    Ok(updated)
}
pub fn metadata(ui: &mut egui::Ui, group: &mut String, name: &mut String) {
    let width = [
        crate::i18n::text("msg.907efbd4ce48253b"),
        crate::i18n::text("msg.1da7e9372e2f45a2"),
    ]
    .iter()
    .map(|text| {
        ui.painter()
            .layout_no_wrap(
                (*text).into(),
                egui::TextStyle::Body.resolve(ui.style()),
                ui.visuals().text_color(),
            )
            .size()
            .x
    })
    .fold(0_f32, f32::max);
    for (index, (label, value)) in [
        (crate::i18n::text("msg.907efbd4ce48253b"), group),
        (crate::i18n::text("msg.1da7e9372e2f45a2"), name),
    ]
    .into_iter()
    .enumerate()
    {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(width, 24.),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(width);
                    crate::ui_widgets::field_label(ui, label);
                },
            );
            if index == 0 {
                group_selector(ui, value);
            } else {
                ui.add(
                    egui::TextEdit::singleline(value)
                        .hint_text(if index == 0 {
                            crate::i18n::text("msg.9ed5aecdd190af4c")
                        } else {
                            crate::i18n::text("msg.024b3a8953487c5b")
                        })
                        .desired_width(f32::INFINITY),
                );
            }
        });
    }
}

pub(crate) fn group_selector(ui: &mut egui::Ui, group: &mut String) {
    let groups = ui
        .ctx()
        .data(|data| data.get_temp::<Vec<String>>(egui::Id::new("saved-connection-group-choices")))
        .unwrap_or_default();
    let base_id = ui.make_persistent_id("saved-connection-group-combo");
    let open_id = base_id.with("open");
    let idx_id = base_id.with("index");
    let nav_id = base_id.with("navigated");
    let field_id = base_id.with("field");

    let mut is_open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(open_id))
        .unwrap_or(false);
    let mut selected_idx = ui
        .ctx()
        .data(|d| d.get_temp::<usize>(idx_id))
        .unwrap_or(0);
    let mut keyboard_navigated = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(nav_id))
        .unwrap_or(false);

    let query = group.trim().to_lowercase();
    let filtered: Vec<String> = if query.is_empty() {
        groups.clone()
    } else {
        groups
            .iter()
            .filter(|g| g.to_lowercase().contains(&query))
            .cloned()
            .collect()
    };

    let list = if filtered.is_empty() {
        &groups
    } else {
        &filtered
    };
    let field_focused = ui.memory(|m| m.has_focus(field_id));
    if field_focused && is_open {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            is_open = false;
            keyboard_navigated = false;
        } else if ui.input(|i| i.key_pressed(egui::Key::Tab)) {
            is_open = false;
            keyboard_navigated = false;
        } else if !list.is_empty() {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
                if keyboard_navigated {
                    selected_idx = (selected_idx + 1) % list.len();
                } else {
                    selected_idx = 0;
                    keyboard_navigated = true;
                }
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                if keyboard_navigated {
                    selected_idx = if selected_idx == 0 {
                        list.len() - 1
                    } else {
                        selected_idx - 1
                    };
                } else {
                    selected_idx = list.len() - 1;
                    keyboard_navigated = true;
                }
            } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                if keyboard_navigated {
                    if let Some(choice) = list.get(selected_idx.min(list.len() - 1)) {
                        *group = choice.clone();
                    }
                }
                is_open = false;
                keyboard_navigated = false;
            }
        } else if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            is_open = false;
            keyboard_navigated = false;
        }
    } else if field_focused && !is_open && !groups.is_empty() {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            is_open = true;
            selected_idx = 0;
            keyboard_navigated = true;
        }
    }

    let chevron_w = 22.0_f32;
    let margin = egui::Margin {
        left: 4.0,
        right: chevron_w + 4.0,
        top: 2.0,
        bottom: 2.0,
    };
    let field = crate::ui_widgets::pasteable_singleline_with_id(
        ui,
        field_id,
        egui::TextEdit::singleline(group)
            .desired_width(ui.available_width().max(80.0))
            .margin(margin)
            .hint_text(crate::i18n::text("msg.9ed5aecdd190af4c"))
            .char_limit(80),
    )
    .on_hover_text(crate::i18n::text("msg.c03af62c56687253"));

    if field.changed() {
        let q = group.trim().to_lowercase();
        let has_match = !q.is_empty()
            && groups
                .iter()
                .any(|g| g.to_lowercase().contains(&q) && g.to_lowercase() != q);
        keyboard_navigated = false;
        if has_match {
            is_open = true;
            selected_idx = 0;
        } else {
            is_open = false;
        }
    }

    let field_rect = field.rect;
    let chevron_rect = egui::Rect::from_min_max(
        egui::pos2((field_rect.right() - chevron_w).max(field_rect.left()), field_rect.top()),
        field_rect.max,
    );
    let chevron_resp = ui
        .interact(
            chevron_rect,
            base_id.with("chevron"),
            egui::Sense {
                click: true,
                drag: false,
                focusable: false,
            },
        )
        .on_hover_text(crate::i18n::text("msg.907efbd4ce48253b"));
    let chevron_color = if chevron_resp.hovered() || is_open {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let cx = chevron_rect.center().x;
    let cy = chevron_rect.center().y;
    ui.painter().add(egui::Shape::line(
        vec![
            egui::pos2(cx - 4.0, cy - 2.0),
            egui::pos2(cx, cy + 2.5),
            egui::pos2(cx + 4.0, cy - 2.0),
        ],
        egui::Stroke::new(1.5, chevron_color),
    ));
    let mut toggled_this_frame = false;
    if chevron_resp.clicked() {
        is_open = !is_open;
        selected_idx = 0;
        keyboard_navigated = false;
        toggled_this_frame = true;
        if is_open {
            field.request_focus();
        }
    }

    

    if is_open {
        let popup_pos = egui::pos2(field_rect.left(), field_rect.bottom() + 2.0);
        let popup_w = field_rect.width().max(140.0);
        let area_resp = egui::Area::new(base_id.with("popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(popup_pos)
            .interactable(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(popup_w - 12.0);
                    ui.set_max_width(popup_w);
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, |ui| {
                            if query.is_empty()
                                && ui
                                    .selectable_value(
                                        group,
                                        String::new(),
                                        crate::i18n::text("msg.9ed5aecdd190af4c"),
                                    )
                                    .clicked()
                            {
                                is_open = false;
                            }
                            for (i, choice) in list.iter().enumerate() {
                                let highlighted = keyboard_navigated
                                    && i == selected_idx.min(list.len() - 1);
                                let response = ui.selectable_label(
                                    highlighted || group == choice,
                                    choice,
                                );
                                
                                if response.clicked() {
                                    *group = choice.clone();
                                    is_open = false;
                                }
                            }
                        });
                });
            });
        if !toggled_this_frame
            && ui.ctx().input(|i| {
                i.pointer.any_pressed()
                    && i.pointer.press_origin().is_some_and(|p| {
                        !area_resp.response.rect.contains(p) && !field_rect.contains(p)
                    })
            })
        {
            is_open = false;
        }
    }

    ui.ctx().data_mut(|d| {
        d.insert_temp(open_id, is_open);
        d.insert_temp(idx_id, selected_idx);
        d.insert_temp(nav_id, keyboard_navigated);
    });
}



pub fn collect(
    ftp: &crate::ftp_ui::Manager,
    s3: &crate::s3_browser::Browser,
    rdp: &crate::rdp::Manager,
    vnc: &crate::vnc::Manager,
    ports: &crate::ports::Manager,
) -> Vec<Entry> {
    let mut entries = ftp.saved_entries();
    entries.extend(s3.saved_entries());
    entries.extend(rdp.saved_entries());
    entries.extend(vnc.saved_entries());
    entries.extend(ports.saved_entries());
    entries
}



#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CardAction {
    Connect,
    Edit,
    Duplicate,
    Remove,
    Shortcut,
    Trace,
}

impl Entry {
    pub(crate) fn welcome_key(&self) -> String {
        credential_key("welcome-profile", &self.fingerprint)
    }

    pub(crate) fn card(&self, ui: &mut egui::Ui, selected: bool) -> Card {
        let mut card = card(ui, &self.name, &self.detail, self.kind.label(), selected);
        card.rdp = self.kind == Kind::Rdp;
        card
    }
}

pub(crate) struct Card {
    rdp: bool,
    pub(crate) response: egui::Response,
    edit: Option<egui::Response>,
    remove: Option<egui::Response>,
}

impl Card {
    pub(crate) fn action(&self, shortcut: Option<bool>) -> Option<CardAction> {
        let mut action = if self.edit.as_ref().is_some_and(egui::Response::clicked) {
            Some(CardAction::Edit)
        } else if self.remove.as_ref().is_some_and(egui::Response::clicked) {
            Some(CardAction::Remove)
        } else {
            None
        };
        self.response.context_menu(|ui| {
            let mut prev_group: Option<u8> = None;
            for (group, label, shortcut_text, item, enabled) in [
                (0, "msg.36b4c0b07f08c596", "Enter", CardAction::Connect, Some(true)),
                (0, "msg.b6dd7a886604c727", "", CardAction::Trace, self.rdp.then_some(true)),
                (1, "msg.4bc581e8d7c99bc8", "F2", CardAction::Edit, Some(true)),
                (1, "msg.405d7000d00d7ca6", "Ctrl+D", CardAction::Duplicate, Some(true)),
                (1, "msg.2cda808f9413e185", "", CardAction::Shortcut, shortcut),
                (2, "msg.2dc5cc03535b33b3", "Del", CardAction::Remove, Some(true)),
            ] {
                if let Some(enabled) = enabled {
                    if prev_group.is_some_and(|prev| prev != group) {
                        ui.separator();
                    }
                    prev_group = Some(group);
                    let mut button = egui::Button::new(crate::i18n::text(label));
                    if !shortcut_text.is_empty() {
                        button = button.shortcut_text(shortcut_text);
                    }
                    let response = ui.add_enabled(enabled, button);
                    
                    if response.clicked() {
                        action = Some(item);
                        ui.close_menu();
                    }
                }
            }
        });
        if action.is_none()
            && self.response.has_focus()
            && !crate::ui_dialogs::modal_is_open(&self.response.ctx)
        {
            if self
                .response
                .ctx
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            {
                action = Some(CardAction::Connect);
            } else if self
                .response
                .ctx
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2))
            {
                action = Some(CardAction::Edit);
            } else if self
                .response
                .ctx
                .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D))
            {
                action = Some(CardAction::Duplicate);
            } else if self
                .response
                .ctx
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
            {
                action = Some(CardAction::Remove);
            }
        }
        action
    }
}

pub(crate) fn card(
    ui: &mut egui::Ui,
    name: &str,
    address: &str,
    details: &str,
    selected: bool,
) -> Card {
    use crate::ui_widgets::{paint_icon, Icon, CONTROL, GAP};

    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 54.), egui::Sense::hover());
    let id = ui.id().with("saved-connection-card");
    let response = ui.interact(rect, id, egui::Sense::click_and_drag());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, name)
    });
    let edit_id = id.with("edit");
    let remove_id = id.with("remove");
    let focus = ui.memory(|memory| memory.focused());
    let visuals = ui.style().interact(&response);
    let stroke = if selected {
        ui.visuals().selection.stroke
    } else {
        visuals.bg_stroke
    };
    ui.painter()
        .rect(rect.shrink(1.), 5., visuals.weak_bg_fill, stroke);

    let remove_rect = egui::Rect::from_min_size(
        egui::pos2(rect.right() - CONTROL - 4., rect.center().y - CONTROL / 2.),
        egui::vec2(CONTROL, CONTROL),
    );
    let edit_rect = remove_rect.translate(egui::vec2(-CONTROL - GAP, 0.));
    let show_actions = rect.contains_rect(edit_rect)
        && (selected
            || ui.rect_contains_pointer(rect)
            || [id, edit_id, remove_id]
                .into_iter()
                .any(|id| focus == Some(id)));
    let text_left = rect.left() + 8.;
    let text_right = if show_actions {
        edit_rect.left() - 3.
    } else {
        rect.right() - 8.
    };
    if text_right > text_left {
        let painter = ui.painter_at(egui::Rect::from_min_max(
            egui::pos2(text_left, rect.top()),
            egui::pos2(text_right, rect.bottom()),
        ));
        for (text, y, size, color) in [
            (name, 4., 13., visuals.text_color()),
            (address, 21., 11., ui.visuals().weak_text_color()),
            (details, 36., 11., ui.visuals().weak_text_color()),
        ] {
            let mut job = egui::text::LayoutJob::simple_singleline(
                text.to_owned(),
                egui::FontId::proportional(size),
                color,
            );
            job.wrap.max_width = text_right - text_left;
            job.wrap.max_rows = 1;
            painter.galley(
                egui::pos2(text_left, rect.top() + y),
                painter.layout_job(job),
                color,
            );
        }
    }
    let action = |ui: &egui::Ui, rect, id, icon, key| {
        let label = crate::i18n::text(key);
        let button = ui.interact(rect, id, egui::Sense::click());
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        paint_icon(
            ui,
            rect.shrink(5.),
            icon,
            ui.style().interact(&button).fg_stroke,
        );
        button.on_hover_text(label)
    };
    let (edit, remove) = if show_actions {
        (
            Some(action(
                ui,
                edit_rect,
                edit_id,
                Icon::Edit,
                "msg.4bc581e8d7c99bc8",
            )),
            Some(action(
                ui,
                remove_rect,
                remove_id,
                Icon::Delete,
                "msg.b2d6955c370e384a",
            )),
        )
    } else {
        (None, None)
    };
    
    Card {
        rdp: false,
        response: response.on_hover_text(format!("{name}\n{address}\n{details}")),
        edit,
        remove,
    }
}

#[macro_export]
macro_rules! saved_profile_manager {
    (@save_index $manager:ident, $profiles:ident, $selection:ident) => {
        $manager.$selection.min($profiles.len())
    };
    (@save_index $manager:ident, $profiles:ident) => {
        $profiles.iter().position(|profile| {
            profile.name == $manager.draft.name && profile.group == $manager.draft.group
        }).unwrap_or($profiles.len())
    };
    ($manager:ty, $profile:ty, $kind:expr, $file:literal, $detail:expr, $select:expr $(, $selection:ident)? $(,)?) => {
        impl $manager {
            pub fn saved_entries(&self) -> Vec<$crate::saved_connections::Entry> {
                self.profiles
                    .iter()
                    .enumerate()
                    .map(|(index, profile)| {
                        $crate::saved_connections::entry($kind, index, profile, ($detail)(profile))
                    })
                    .collect()
            }
            pub fn edit_saved(
                &mut self,
                entry: &$crate::saved_connections::Entry,
            ) -> anyhow::Result<()> {
                let profile: $profile = $crate::saved_connections::checked(&self.profiles, entry)?;
                ($select)(self, profile, entry.index);
                self.visible = true;
                Ok(())
            }
            pub fn remove_saved(
                &mut self,
                entry: &$crate::saved_connections::Entry,
            ) -> anyhow::Result<()> {
                self.profiles = $crate::saved_connections::remove($file, &self.profiles, entry)?;
                $(
                    self.$selection = match self.$selection.cmp(&entry.index) {
                        std::cmp::Ordering::Equal => self.profiles.len(),
                        std::cmp::Ordering::Greater => self.$selection - 1,
                        std::cmp::Ordering::Less => self.$selection,
                    };
                )?
                Ok(())
            }
            pub(crate) fn duplicate_saved(
                &mut self,
                entry: &$crate::saved_connections::Entry,
            ) -> anyhow::Result<$crate::saved_connections::Entry> {
                $(let creating = self.$selection >= self.profiles.len();)?
                let duplicate = $crate::saved_connections::duplicate($file, &mut self.profiles, entry)?;
                $(if creating { self.$selection = self.profiles.len(); })?
                Ok(duplicate)
            }
            fn save_named_profile(&mut self) -> anyhow::Result<()> {
                self.save_named_profile_with_previous().map(|_| ())
            }
            #[allow(dead_code)]
            fn save_named_profile_with_previous(&mut self) -> anyhow::Result<Option<$profile>> {
                anyhow::ensure!(
                    !self.draft.name.trim().is_empty(),
                    crate::i18n::text("msg.be6e502c9ef15a0d")
                );
                self.draft.validate()?;
                let mut profiles = self.profiles.clone();
                let index = $crate::saved_profile_manager!(@save_index self, profiles $(, $selection)?);
                let previous = if let Some(profile) = profiles.get_mut(index) {
                    let old = profile.clone();
                    *profile = self.draft.clone();
                    Some(old)
                } else {
                    profiles.push(self.draft.clone());
                    None
                };
                $crate::saved_connections::save($file, &self.profiles, &profiles)?;
                self.profiles = profiles;
                $(self.$selection = index;)?
                Ok(previous)
            }
            
        }
    };
}



pub(crate) fn credential_key(protocol: &str, identity: impl Serialize) -> String {
    format!(
        "{protocol}:{:x}",
        Sha256::digest(serde_json::to_vec(&identity).expect("credential identity"))
    )
}
#[derive(Default)]
pub(crate) struct PasswordState {
    key: String,
    requested_key: String,
    requested: bool,
    pub(crate) load: bool,
    pub(crate) connect: bool,
    pub(crate) save: bool,
    connect_key: Option<String>,
    epoch: u64,
    waiting: bool,
}


impl PasswordState {
    pub(crate) fn arm_connect(&mut self) {
        self.connect = true;
        self.requested = false;
    }
    pub(crate) fn field(&mut self, ui: &mut egui::Ui, password: &mut String) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::ui_widgets::icon_button(
                ui,
                crate::ui_widgets::Icon::Vault,
                crate::i18n::text("msg.21ad6639e17daf9c"),
                false,
                true,
            )
            .clicked()
            {
                self.load = true;
            }
            crate::ui_widgets::secret_text_edit_enabled(
                ui,
                true,
                ui.make_persistent_id("saved-password-field"),
                None,
                password,
            );
        });
    }
    pub(crate) fn prepare(
        &mut self,
        vault: &mut crate::vault::Manager,
        visible: bool,
        key: String,
        label: String,
        password: &mut String,
    ) -> bool {
        use zeroize::Zeroize;
        if !visible {
            self.waiting = false;
            self.load = false;
            self.connect = false;
            self.save = false;
            self.connect_key = None;
            self.requested = false;
            self.requested_key.clear();
            return false;
        }
        if self.waiting && self.epoch != vault.cancellation_epoch() {
            self.waiting = false;
            self.connect = false;
            self.connect_key = None;
            self.requested = true;
            self.requested_key.clear();
        }
        if self.connect && self.connect_key.is_none() {
            self.connect_key = Some(key.clone());
        }
        if self.connect_key.as_ref().is_some_and(|bound| bound != &key) {
            self.connect = false;
            self.connect_key = None;
        }
        if self.key != key {
            if !self.key.is_empty() {
                password.zeroize();
            }
            self.key = key.clone();
            self.requested = false;
            self.waiting = false;
            self.requested_key.clear();
        }
        if self.load
            || (!self.requested
                && password.is_empty()
                && ((vault.is_unlocked() && vault.has_key(&key))
                    || (self.connect && !vault.is_unlocked() && vault.may_have_vault())))
        {
            if self.load {
                password.zeroize();
            }
            self.load = false;
            self.requested = true;
            self.epoch = vault.cancellation_epoch();
            self.requested_key = key.clone();
            self.waiting = vault.request_key(key.clone());
        }
        if self.waiting && vault.available() && !vault.has_key(&key) {
            self.waiting = false;
            self.requested_key.clear();
        }
        if self.save || self.connect && !self.waiting {
            self.save = false;
            if !password.is_empty() {
                vault.store_other_password(key, label, zeroize::Zeroizing::new(password.clone()));
            }
            if self.connect && !self.waiting {
                self.connect = false;
                self.connect_key = None;
                return true;
            }
        }
        false
    }
    pub(crate) fn prepare_without_store(
        &mut self,
        vault: &mut crate::vault::Manager,
        visible: bool,
        key: String,
        password: &mut zeroize::Zeroizing<String>,
    ) -> bool {
        self.prepare_without_store_with_fallback(vault, visible, key, None, password)
    }
    pub(crate) fn prepare_without_store_with_fallback(
        &mut self,
        vault: &mut crate::vault::Manager,
        visible: bool,
        key: String,
        fallback_key: Option<&str>,
        password: &mut zeroize::Zeroizing<String>,
    ) -> bool {
        use zeroize::Zeroize;
        let fallback_key = fallback_key.filter(|k| !k.is_empty() && *k != key);
        if !visible {
            self.waiting = false;
            self.load = false;
            self.save = false;
            self.connect = false;
            self.connect_key = None;
            self.requested = false;
            self.requested_key.clear();
            return false;
        }
        if self.waiting && vault.cancellation_epoch() != self.epoch {
            self.waiting = false;
            self.save = false;
            self.connect = false;
            self.connect_key = None;
            self.requested = true;
            self.requested_key.clear();
        }
        if self.connect && self.connect_key.is_none() {
            self.connect_key = Some(key.clone());
        }
        if self.connect_key.as_ref().is_some_and(|bound| bound != &key) {
            self.connect = false;
            self.connect_key = None;
        }
        if self.key != key {
            if !self.key.is_empty() {
                password.zeroize();
            }
            self.key = key.clone();
            self.requested = false;
            self.waiting = false;
            self.requested_key.clear();
        }
        let has_saved_key = vault.is_unlocked()
            && (vault.has_key(&key) || fallback_key.is_some_and(|k| vault.has_key(k)));
        if self.load
            || (!self.requested
                && password.is_empty()
                && (has_saved_key
                    || (self.connect && !vault.is_unlocked() && vault.may_have_vault())))
        {
            if self.load {
                password.zeroize();
            }
            self.load = false;
            self.requested = true;
            self.epoch = vault.cancellation_epoch();
            let target_key = if vault.is_unlocked() && !vault.has_key(&key) {
                fallback_key
                    .filter(|k| vault.has_key(k))
                    .map(str::to_owned)
                    .unwrap_or_else(|| key.clone())
            } else {
                key.clone()
            };
            self.requested_key = target_key.clone();
            self.waiting = vault.request_key(target_key);
        }
        if self.waiting && vault.available() {
            let active_key = if self.requested_key.is_empty() {
                key.as_str()
            } else {
                self.requested_key.as_str()
            };
            if !vault.has_key(active_key) {
                if let Some(fallback) =
                    fallback_key.filter(|k| *k != active_key && vault.has_key(k))
                {
                    self.epoch = vault.cancellation_epoch();
                    self.requested_key = fallback.to_owned();
                    self.waiting = vault.request_key(fallback.to_owned());
                } else {
                    self.waiting = false;
                    self.requested_key.clear();
                }
            }
        }
        if self.save || self.connect && !self.waiting {
            self.save = false;
            if self.connect && !self.waiting {
                self.connect = false;
                self.connect_key = None;
                return true;
            }
        }
        false
    }
    pub(crate) fn identity_changed(&self, key: &str) -> bool {
        !self.key.is_empty() && self.key != key
    }
    pub(crate) fn fill(
        &mut self,
        key: &str,
        credentials: &crate::vault::Credentials,
        password: &mut String,
    ) -> bool {
        let matches =
            self.key == key || (!self.requested_key.is_empty() && self.requested_key == key);
        if self.waiting && matches {
            let accepted = password.is_empty();
            if accepted {
                *password = credentials.password.clone();
            }
            self.waiting = false;
            self.requested_key.clear();
            return accepted;
        }
        false
    }
}


