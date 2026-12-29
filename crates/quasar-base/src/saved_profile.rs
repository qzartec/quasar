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
    #[allow(dead_code)]
    Launcher,
    #[allow(dead_code)]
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
    pub environment: String,
    pub detail: String,
    pub address: String,
    pub protocol: String,
    pub cert_trust: bool,
    pub ping_host: Option<String>,
    pub fingerprint: Vec<u8>,
}

impl Entry {
    pub fn welcome_key(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update("welcome-profile".as_bytes());
        hasher.update(b":");
        hasher.update(serde_json::to_vec(&self.fingerprint).unwrap_or_default());
        format!("welcome-profile:{:x}", hasher.finalize())
    }

    pub fn allowed_by_policy(&self, policy: &crate::enterprise_policy::Policy) -> bool {
        match self.kind {
            Kind::Ftp => {
                if self.protocol.eq_ignore_ascii_case("sftp") {
                    policy.allow_sftp
                } else if self.protocol.is_empty() {
                    policy.allow_ftp || policy.allow_sftp
                } else {
                    policy.allow_ftp
                }
            }
            Kind::S3 => policy.allow_s3,
            Kind::Rdp => policy.allow_rdp,
            Kind::Vnc => policy.allow_vnc,
            Kind::Ports => match self.protocol.as_str() {
                "Telnet" | "Tcp" => policy.allow_telnet,
                "Serial" | "NamedPipe" => policy.allow_serial,
                _ => policy.allow_serial || policy.allow_telnet,
            },
            Kind::Smb => policy.allow_smb,
            Kind::Nfs => policy.allow_nfs,
            Kind::Launcher | Kind::Tunnel => true,
        }
    }
}
pub fn entry<T: Serialize>(kind: Kind, index: usize, profile: &T, detail: String) -> Entry {
    let value = serde_json::to_value(profile).expect("serializable connection profile");
    let protocol = value["protocol"].as_str().unwrap_or("").to_owned();
    let cert_trust = match kind {
        Kind::Rdp | Kind::Vnc => true,
        Kind::Ftp => {
            !protocol.eq_ignore_ascii_case("sftp")
                && !value["security"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("plain"))
        }
        _ => false,
    };
    let network_target = match kind {
        Kind::Ftp | Kind::Rdp | Kind::Vnc | Kind::Smb | Kind::Nfs => true,
        Kind::Ports => matches!(protocol.as_str(), "Telnet" | "Tcp"),
        _ => false,
    };
    Entry {
        kind,
        index,
        name: value["name"].as_str().unwrap_or("").into(),
        group: value["group"].as_str().unwrap_or("").trim().into(),
        environment: value["environment"].as_str().unwrap_or("").trim().into(),
        address: ["host", "address", "server", "endpoint", "target", "bucket"]
            .iter()
            .filter_map(|field| value[*field].as_str())
            .find(|address| !address.is_empty())
            .unwrap_or("")
            .to_owned(),
        protocol,
        cert_trust,
        detail,
        ping_host: network_target
            .then(|| value["host"].as_str().map(str::to_owned))
            .flatten(),
        fingerprint: Sha256::digest(serde_json::to_vec(profile).expect("serializable profile"))
            .to_vec(),
    }
}
pub fn duplicate_name<'a>(name: &str, names: impl Iterator<Item = &'a str>) -> String {
    let names: std::collections::HashSet<_> = names.collect();
    (2..)
        .map(|number| format!("{name} ({number})"))
        .find(|candidate| !names.contains(candidate.as_str()))
        .expect("finite saved profile list")
}

pub fn duplicate_profiles<T: Serialize + DeserializeOwned + Clone>(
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

pub fn duplicate<T: Serialize + DeserializeOwned + Clone>(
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

pub fn save_with_lock<T: Serialize + DeserializeOwned>(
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
    let lock = crate::storage::open_lock_file(&lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))
        .context(crate::i18n::text("msg.5e681c777f955499"))?;
    let target_path = crate::storage::path(file)?;
    let current: Vec<T> = match crate::storage::read_profile_bytes(&target_path)? {
        Some(bytes) => {
            serde_json::from_slice(&bytes).context(crate::i18n::text("msg.3a231260b0b4234d"))?
        }
        None => Vec::new(),
    };
    if serde_json::to_value(&current)? != serde_json::to_value(expected)? {
        bail!(crate::i18n::text("msg.a042641ce000729d"));
    }
    let _ = crate::storage::save_valid_json_backup(&target_path);
    crate::storage::save(file, &updated)
}

pub fn restore_profiles_from_backup<T: DeserializeOwned>(
    file: &str,
) -> Result<crate::storage::RestoreFromBackupResult> {
    let lock_path = crate::storage::path(&format!("{file}.lock"))?;
    std::fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::i18n::text("msg.5aae4ec17d590778"))?,
    )?;
    let lock = crate::storage::open_lock_file(&lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))
        .context(crate::i18n::text("msg.5e681c777f955499"))?;
    let target_path = crate::storage::path(file)?;
    crate::storage::restore_json_from_backup::<Vec<T>>(&target_path)
}

pub fn quarantine_corrupt_profiles(file: &str) -> Result<Option<std::path::PathBuf>> {
    let lock_path = crate::storage::path(&format!("{file}.lock"))?;
    std::fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::i18n::text("msg.5aae4ec17d590778"))?,
    )?;
    let lock = crate::storage::open_lock_file(&lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))
        .context(crate::i18n::text("msg.5e681c777f955499"))?;
    let target_path = crate::storage::path(file)?;
    crate::storage::quarantine_corrupt_json(&target_path)
}

pub fn quarantine_corrupt_profiles_and_reset<T: Serialize>(
    file: &str,
) -> Result<Option<std::path::PathBuf>> {
    let lock_path = crate::storage::path(&format!("{file}.lock"))?;
    std::fs::create_dir_all(
        lock_path
            .parent()
            .context(crate::i18n::text("msg.5aae4ec17d590778"))?,
    )?;
    let lock = crate::storage::open_lock_file(&lock_path)?;
    crate::storage::lock_exclusive_with_timeout(&lock, std::time::Duration::from_secs(2))
        .context(crate::i18n::text("msg.5e681c777f955499"))?;
    let target_path = crate::storage::path(file)?;
    let empty: Vec<T> = Vec::new();
    crate::storage::quarantine_corrupt_json_and_reset(&target_path, &empty)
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
                crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(value)
                        .hint_text(crate::i18n::text("msg.024b3a8953487c5b"))
                        .desired_width(f32::INFINITY),
                );
            }
        });
    }
}

pub fn group_selector(ui: &mut egui::Ui, group: &mut String) {
    let groups = ui
        .ctx()
        .data(|data| data.get_temp::<Vec<String>>(egui::Id::unique("saved-connection-group-choices")))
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
    let was_open = is_open;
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
    if is_open && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        is_open = false;
        keyboard_navigated = false;
    } else if field_focused && is_open {
        if ui.input(|i| i.key_pressed(egui::Key::Tab)) {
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
        left: 4,
        right: (chevron_w + 4.0) as i8,
        top: 2,
        bottom: 2,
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
            egui::Sense::CLICK,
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
        egui::Stroke::new(1.5_f32, chevron_color),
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

    #[cfg(any(test, feature = "test-support"))]
    ui.ctx().data_mut(|data| {
        data.insert_temp(egui::Id::unique("qa-group-picker"), chevron_rect);
        data.insert_temp(egui::Id::unique("qa-group-field"), field_rect);
    });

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
                                #[cfg(any(test, feature = "test-support"))]
                                ui.ctx().data_mut(|data| {
                                    data.insert_temp(
                                        egui::Id::unique(("qa-group-choice", choice)),
                                        response.rect,
                                    )
                                });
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

    if is_open {
        crate::ui_dialogs::suppress_escape_close(ui.ctx());
    } else if was_open {
        let viewport = ui.ctx().viewport_id();
        ui.ctx().data_mut(|d| {
            d.insert_temp(egui::Id::unique(("suppress-escape-close", viewport)), false);
        });
    }

    ui.ctx().data_mut(|d| {
        d.insert_temp(open_id, is_open);
        d.insert_temp(idx_id, selected_idx);
        d.insert_temp(nav_id, keyboard_navigated);
    });
}

pub fn modifiers_match_exact(actual: egui::Modifiers, expected: egui::Modifiers) -> bool {
    let actual_cmd = actual.command || actual.ctrl || actual.mac_cmd;
    let expected_cmd = expected.command || expected.ctrl || expected.mac_cmd;
    actual_cmd == expected_cmd && actual.alt == expected.alt && actual.shift == expected.shift
}

pub fn consume_key_exact(
    input: &mut egui::InputState,
    expected: egui::Modifiers,
    key: egui::Key,
) -> bool {
    let mut matched = false;
    input.events.retain(|event| {
        if !matched {
            if let egui::Event::Key {
                key: ev_key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                if *ev_key == key && modifiers_match_exact(*modifiers, expected) {
                    matched = true;
                    return false;
                }
            }
        }
        true
    });
    matched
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
        #[allow(unexpected_cfgs)]
        #[cfg_attr(not(test), allow(dead_code))]
        impl $manager {
            #[allow(dead_code)]
            pub fn saved_entries(&self) -> Vec<$crate::saved_profile::Entry> {
                self.profiles
                    .iter()
                    .enumerate()
                    .map(|(index, profile)| {
                        $crate::saved_profile::entry($kind, index, profile, ($detail)(profile))
                    })
                    .collect()
            }
            #[allow(dead_code)]
            pub fn edit_saved(
                &mut self,
                entry: &$crate::saved_profile::Entry,
            ) -> anyhow::Result<()> {
                let profile: $profile = $crate::saved_profile::checked(&self.profiles, entry)?;
                ($select)(self, profile, entry.index);
                self.visible = true;
                Ok(())
            }
            #[allow(dead_code)]
            pub fn remove_saved(
                &mut self,
                entry: &$crate::saved_profile::Entry,
            ) -> anyhow::Result<()> {
                self.profiles = $crate::saved_profile::remove($file, &self.profiles, entry)?;
                $(
                    self.$selection = match self.$selection.cmp(&entry.index) {
                        std::cmp::Ordering::Equal => self.profiles.len(),
                        std::cmp::Ordering::Greater => self.$selection - 1,
                        std::cmp::Ordering::Less => self.$selection,
                    };
                )?
                Ok(())
            }
            #[allow(dead_code)]
            pub fn duplicate_saved(
                &mut self,
                entry: &$crate::saved_profile::Entry,
            ) -> anyhow::Result<$crate::saved_profile::Entry> {
                $(let creating = self.$selection >= self.profiles.len();)?
                let duplicate = $crate::saved_profile::duplicate($file, &mut self.profiles, entry)?;
                $(if creating { self.$selection = self.profiles.len(); })?
                Ok(duplicate)
            }
            #[cfg_attr(not(test), allow(dead_code))]
            fn save_named_profile(&mut self) -> anyhow::Result<()> {
                self.save_named_profile_with_previous().map(|_| ())
            }
            #[allow(dead_code)]
            fn save_named_profile_with_previous(&mut self) -> anyhow::Result<Option<$profile>> {
                anyhow::ensure!(
                    !self.draft.name.trim().is_empty(),
                    $crate::i18n::text("msg.be6e502c9ef15a0d")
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
                $crate::saved_profile::save($file, &self.profiles, &profiles)?;
                self.profiles = profiles;
                $(self.$selection = index;)?
                Ok(previous)
            }
            #[cfg(any(test, feature = "test-support"))]
            pub fn qa_save_connection(
                &mut self,
                values: serde_json::Value,
            ) -> anyhow::Result<()> {
                let mut profile = serde_json::to_value(<$profile>::default())?;
                for (key, value) in values.as_object().expect("fixture object") {
                    profile[key] = value.clone();
                }
                self.draft = serde_json::from_value(profile)?;
                $(self.$selection = self.profiles.len();)?
                self.save_named_profile()
            }
        }
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CertProtocol {
    Rdp,
    Vnc,
    Ftps,
}

impl CertProtocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rdp => "RDP",
            Self::Vnc => "VNC",
            Self::Ftps => "FTPS",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnifiedTrustedCert {
    pub protocol: CertProtocol,
    pub key: String,
    pub endpoint: String,
    pub route: Option<String>,
    pub fingerprint: String,
}

impl UnifiedTrustedCert {
    pub fn route_display(&self) -> String {
        let Some(raw) = self.route.as_deref().map(str::trim).filter(|r| !r.is_empty()) else {
            return crate::i18n::text("msg.a84cac774fc63e03").to_owned();
        };
        if let Some(gw) = raw.strip_prefix("gw:") {
            return crate::tr_format!("msg.aabb4644116c0442", gateway = gw);
        }
        if let Some(proxy) = raw.strip_prefix("proxy:") {
            return crate::tr_format!("msg.65c33eac927afc26", proxy = proxy);
        }
        if raw.eq_ignore_ascii_case("ssh") {
            return crate::i18n::text("msg.76538b3ab683511a").to_owned();
        }
        if let Some(rest) = raw.strip_prefix("ssh:") {
            let is_hex_digest = rest.len() == 64 && rest.bytes().all(|b| b.is_ascii_hexdigit());
            if rest.is_empty() || is_hex_digest {
                return crate::i18n::text("msg.76538b3ab683511a").to_owned();
            }
            return format!("{} ({rest})", crate::i18n::text("msg.76538b3ab683511a"));
        }
        raw.to_owned()
    }
}

enum CertUiError {
    None,
    Load(Vec<(CertProtocol, String)>),
    SpawnLoad(String),
    NotFound,
    Revoke(String),
}

impl CertUiError {
    fn display(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Load(items) => items
                .iter()
                .map(|(proto, detail)| {
                    format!(
                        "{}: {}",
                        proto.label(),
                        crate::tr_format!("msg.8582195d49a4cc64", error = detail.as_str())
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Self::SpawnLoad(detail) => {
                crate::tr_format!("msg.8582195d49a4cc64", error = detail.as_str())
            }
            Self::NotFound => crate::i18n::text("msg.425958aa0418e524").to_owned(),
            Self::Revoke(detail) => {
                crate::tr_format!("msg.e8039d2140155772", error = detail.as_str())
            }
        }
    }
}

impl Default for CertUiError {
    fn default() -> Self {
        Self::None
    }
}


#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedCertRecord {
    pub key: String,
    pub endpoint: String,
    pub route: Option<String>,
    pub fingerprint: String,
}

#[derive(Clone, Copy)]
pub struct CertBackend {
    pub list: fn() -> Result<Vec<TrustedCertRecord>>,
    pub revoke: fn(&str) -> Result<bool>,
}

static CERT_BACKENDS: std::sync::OnceLock<
    std::sync::RwLock<std::collections::BTreeMap<CertProtocol, CertBackend>>,
> = std::sync::OnceLock::new();

fn cert_backends() -> &'static std::sync::RwLock<std::collections::BTreeMap<CertProtocol, CertBackend>> {
    CERT_BACKENDS.get_or_init(|| std::sync::RwLock::new(std::collections::BTreeMap::new()))
}

pub fn register_cert_backend(protocol: CertProtocol, backend: CertBackend) {
    let mut map = cert_backends()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    map.insert(protocol, backend);
}

fn list_all_trusted_certs_raw() -> (Vec<UnifiedTrustedCert>, Vec<(CertProtocol, String)>) {
    let backends: Vec<(CertProtocol, CertBackend)> = {
        let map = cert_backends()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.iter().map(|(&k, &v)| (k, v)).collect()
    };
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    for (protocol, backend) in backends {
        match (backend.list)() {
            Ok(list) => {
                for cert in list {
                    entries.push(UnifiedTrustedCert {
                        protocol,
                        key: cert.key,
                        endpoint: cert.endpoint,
                        route: cert.route,
                        fingerprint: cert.fingerprint,
                    });
                }
            }
            Err(error) => errors.push((protocol, format!("{error:#}"))),
        }
    }
    entries.sort_by(|a, b| {
        a.protocol
            .cmp(&b.protocol)
            .then_with(|| a.endpoint.cmp(&b.endpoint))
            .then_with(|| a.route.cmp(&b.route))
            .then_with(|| a.key.cmp(&b.key))
    });
    (entries, errors)
}

#[cfg(any(test, feature = "test-support"))]
pub fn list_all_trusted_certs() -> (Vec<UnifiedTrustedCert>, Vec<String>) {
    let (entries, raw_errors) = list_all_trusted_certs_raw();
    let errors = raw_errors
        .into_iter()
        .map(|(proto, detail)| {
            format!(
                "{}: {}",
                proto.label(),
                crate::tr_format!("msg.8582195d49a4cc64", error = detail.as_str())
            )
        })
        .collect();
    (entries, errors)
}

pub fn revoke_trusted_cert(protocol: CertProtocol, exact_key: &str) -> Result<bool> {
    let backend = {
        let map = cert_backends()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&protocol).copied()
    };
    match backend {
        Some(backend) => (backend.revoke)(exact_key),
        None => Ok(false),
    }
}


enum CertBgEvent {
    Loaded {
        entries: Vec<UnifiedTrustedCert>,
        errors: Vec<(CertProtocol, String)>,
    },
    Revoked {
        revoke_result: std::result::Result<bool, String>,
        reloaded_entries: Vec<UnifiedTrustedCert>,
        reloaded_errors: Vec<(CertProtocol, String)>,
    },
}

#[derive(Default)]
pub struct CertTrustUi {
    entries: Vec<UnifiedTrustedCert>,
    loaded: bool,
    busy: bool,
    reload_pending: bool,
    error: CertUiError,
    notice: Option<&'static str>,
    confirm_revoke: Option<UnifiedTrustedCert>,
    bg_rx: Option<std::sync::mpsc::Receiver<CertBgEvent>>,
    modal_open: bool,
    modal_title: String,
    modal_protocol: Option<CertProtocol>,
    modal_endpoints: Vec<String>,
}

impl CertTrustUi {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn invalidate(&mut self) {
        self.loaded = false;
        if self.busy {
            self.reload_pending = true;
        }
    }

    pub fn entries_snapshot(&self) -> &[UnifiedTrustedCert] {
        &self.entries
    }

    pub fn is_modal_open(&self) -> bool {
        self.modal_open
    }

    pub fn close_modal(&mut self) {
        self.modal_open = false;
        self.confirm_revoke = None;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn qa_seed_confirm_revoke(
        &mut self,
        entries: Vec<UnifiedTrustedCert>,
        target: UnifiedTrustedCert,
    ) {
        self.entries = entries;
        self.loaded = true;
        self.confirm_revoke = Some(target);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn qa_confirm_revoke_is_none(&self) -> bool {
        self.confirm_revoke.is_none()
    }

    pub fn open_modal_all(&mut self) {
        self.modal_title.clear();
        self.modal_protocol = None;
        self.modal_endpoints.clear();
        self.modal_open = true;
        self.error = CertUiError::None;
        self.notice = None;
        self.confirm_revoke = None;
        self.invalidate();
    }

    pub fn open_modal_for_entry(
        &mut self,
        title: String,
        protocol: CertProtocol,
        endpoints: Vec<String>,
    ) {
        self.modal_title = title;
        self.modal_protocol = Some(protocol);
        self.modal_endpoints = endpoints;
        self.modal_open = true;
        self.error = CertUiError::None;
        self.notice = None;
        self.confirm_revoke = None;
        self.invalidate();
    }

    pub fn start_reload(&mut self, ctx: Option<egui::Context>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let (tx, rx) = std::sync::mpsc::channel();
        self.bg_rx = Some(rx);
        let spawn = std::thread::Builder::new()
            .name("cert-trust-load".to_owned())
            .spawn(move || {
                let (entries, errors) = list_all_trusted_certs_raw();
                let _ = tx.send(CertBgEvent::Loaded { entries, errors });
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
                crate::ui_widgets::wake_ui();
            });
        if let Err(error) = spawn {
            self.busy = false;
            self.bg_rx = None;
            self.error = CertUiError::SpawnLoad(error.to_string());
        }
    }

    pub fn start_revoke(
        &mut self,
        entry: UnifiedTrustedCert,
        ctx: Option<egui::Context>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = CertUiError::None;
        self.notice = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.bg_rx = Some(rx);
        let spawn = std::thread::Builder::new()
            .name("cert-trust-revoke".to_owned())
            .spawn(move || {
                let revoke_result = revoke_trusted_cert(entry.protocol, &entry.key)
                    .map_err(|error| format!("{error:#}"));
                let (reloaded_entries, reloaded_errors) = list_all_trusted_certs_raw();
                let _ = tx.send(CertBgEvent::Revoked {
                    revoke_result,
                    reloaded_entries,
                    reloaded_errors,
                });
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
                crate::ui_widgets::wake_ui();
            });
        if let Err(error) = spawn {
            self.busy = false;
            self.bg_rx = None;
            self.error = CertUiError::Revoke(error.to_string());
        }
    }

    pub fn poll(&mut self) {
        let Some(rx) = self.bg_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(CertBgEvent::Loaded { entries, errors }) => {
                self.bg_rx = None;
                self.busy = false;
                self.loaded = !std::mem::take(&mut self.reload_pending);
                self.entries = entries;
                self.error = if errors.is_empty() {
                    CertUiError::None
                } else {
                    CertUiError::Load(errors)
                };
            }
            Ok(CertBgEvent::Revoked {
                revoke_result,
                reloaded_entries,
                reloaded_errors,
            }) => {
                self.bg_rx = None;
                self.busy = false;
                self.loaded = !std::mem::take(&mut self.reload_pending);
                self.entries = reloaded_entries;
                match revoke_result {
                    Ok(true) => {
                        self.error = if reloaded_errors.is_empty() {
                            CertUiError::None
                        } else {
                            CertUiError::Load(reloaded_errors)
                        };
                        self.notice = Some("msg.b210356831b69fae");
                    }
                    Ok(false) => {
                        self.error = CertUiError::NotFound;
                    }
                    Err(error) => {
                        self.error = CertUiError::Revoke(error);
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.bg_rx = None;
                self.busy = false;
            }
        }
    }

    fn matches_filter(
        entry: &UnifiedTrustedCert,
        protocol_filter: Option<CertProtocol>,
        endpoint_filter: Option<&[String]>,
    ) -> bool {
        if let Some(proto) = protocol_filter {
            if entry.protocol != proto {
                return false;
            }
        }
        if let Some(endpoints) = endpoint_filter {
            if endpoints.is_empty() {
                return false;
            }
            let ep_lower = entry.endpoint.trim().to_ascii_lowercase();
            let key_lower = entry.key.trim().to_ascii_lowercase();
            return endpoints.iter().any(|candidate| {
                let norm = candidate.trim().to_ascii_lowercase();
                let norm_base = norm.split('#').next().unwrap_or(&norm);
                !norm_base.is_empty() && (ep_lower == norm_base || key_lower == norm)
            });
        }
        true
    }

    pub fn show_embedded(
        &mut self,
        ui: &mut egui::Ui,
        protocol_filter: Option<CertProtocol>,
        endpoint_filter: Option<&[String]>,
        id_salt: &str,
    ) {
        self.poll();
        if let Some(key) = self.notice.take() {
            crate::ui_widgets::success_message(ui.ctx(), crate::i18n::text(key).to_owned());
        }
        if !self.loaded && !self.busy {
            self.start_reload(Some(ui.ctx().clone()));
        }
        let mut request_reload = false;
        let mut request_revoke: Option<UnifiedTrustedCert> = None;
        ui.horizontal(|ui| {
            ui.strong(crate::i18n::text("msg.ee2abb32ad93511d"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::ui_widgets::icon_button(
                    ui,
                    crate::ui_widgets::Icon::Refresh,
                    crate::i18n::text("msg.bf174a22733e2209"),
                    false,
                    !self.busy,
                )
                .clicked()
                {
                    request_reload = true;
                }
            });
        });
        let error_text = self.error.display();
        crate::ui_widgets::error_notification(ui, &error_text);
        let matching: Vec<UnifiedTrustedCert> = self
            .entries
            .iter()
            .filter(|entry| Self::matches_filter(entry, protocol_filter, endpoint_filter))
            .cloned()
            .collect();
        if matching.is_empty() {
            let empty_key = if endpoint_filter.is_some() {
                "msg.a4c7955c6d0005fe"
            } else {
                "msg.b3b2b8f5205cdb03"
            };
            ui.weak(crate::i18n::text(empty_key));
        } else {
            egui::ScrollArea::vertical()
                .id_salt((id_salt, "cert-trust-list"))
                .max_height(220.0)
                .show(ui, |ui| {
                    for (idx, entry) in matching.iter().enumerate() {
                        ui.push_id((id_salt, idx, &entry.key), |ui| {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    ui.strong(format!(
                                        "{} · {}",
                                        entry.protocol.label(),
                                        entry.endpoint
                                    ));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add_enabled(
                                                    !self.busy,
                                                    egui::Button::new(crate::i18n::text(
                                                        "msg.02af349e88f9cb2e",
                                                    ))
                                                    .small(),
                                                )
                                                .clicked()
                                            {
                                                request_revoke = Some(entry.clone());
                                            }
                                        },
                                    );
                                });
                                ui.small(crate::tr_format!(
                                    "msg.c41f6eb4525d6247",
                                    route = entry.route_display()
                                ));
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(crate::tr_format!(
                                            "msg.fc40daa810805dfd",
                                            fingerprint = entry.fingerprint.as_str()
                                        ))
                                        .monospace()
                                        .small(),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            });
                        });
                        ui.add_space(4.0);
                    }
                });
        }
        if request_reload {
            self.start_reload(Some(ui.ctx().clone()));
        }
        if let Some(entry) = request_revoke {
            self.confirm_revoke = Some(entry);
        }
    }

    pub fn show_confirm_dialog(&mut self, ctx: &egui::Context, id_salt: &str) {
        let Some(target) = self.confirm_revoke.clone() else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut confirm = false;
        if ctx.input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::Escape)) {
            cancel = true;
        }
        crate::ui_dialogs::Window::new("msg.1144f5648574a684")
            .id(egui::Id::unique((id_salt, "cert-trust-revoke-confirm")))
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                if ui
                    .ctx()
                    .input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::Escape))
                {
                    cancel = true;
                }
                ui.add(
                    egui::Label::new(crate::tr_format!(
                        "msg.0d2d1661f8c5149a",
                        protocol = target.protocol.label(),
                        endpoint = target.endpoint.as_str(),
                        route = target.route_display(),
                        fingerprint = target.fingerprint.as_str()
                    ))
                    .wrap(),
                );
                ui.add_space(10.0);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked()
                    {
                        cancel = true;
                    }
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.02af349e88f9cb2e"),
                    )
                    .clicked()
                    {
                        confirm = true;
                    }
                });
            });
        if confirm && open && !cancel {
            self.confirm_revoke = None;
            self.start_revoke(target, Some(ctx.clone()));
        } else if cancel || !open {
            self.confirm_revoke = None;
        }
    }

    pub fn show_modal(&mut self, ctx: &egui::Context) {
        self.poll();
        if !self.modal_open {
            self.confirm_revoke = None;
            return;
        }
        let mut open = true;
        let mut close_clicked = false;
        let title = if self.modal_title.trim().is_empty() {
            crate::i18n::text("msg.ee2abb32ad93511d").to_owned()
        } else {
            format!(
                "{} · {}",
                crate::i18n::text("msg.ee2abb32ad93511d"),
                self.modal_title
            )
        };
        let protocol = self.modal_protocol;
        let endpoints = self.modal_endpoints.clone();
        let endpoint_filter = (!endpoints.is_empty()).then_some(endpoints.as_slice());
        crate::ui_dialogs::Window::new_display(title)
            .id(egui::Id::unique("saved-connection-cert-trust-modal"))
            .open(&mut open)
            .default_size([560.0, 360.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                self.show_embedded(ui, protocol, endpoint_filter, "card-cert-trust");
                ui.add_space(8.0);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.db9cc7b22ffdf323"))
                        .clicked()
                    {
                        close_clicked = true;
                    }
                });
            });
        self.show_confirm_dialog(ctx, "card-cert-trust");
        if close_clicked || !open {
            self.modal_open = false;
            self.confirm_revoke = None;
        }
    }
}

