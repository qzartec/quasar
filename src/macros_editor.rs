use super::*;
use crate::ui_widgets::{icon_button, Icon};

const EDITOR_TITLE: &str = "msg.29ae685bab4346fe";

#[derive(Default)]
pub(super) struct State {
    library_search: String,
}




impl Manager {
    pub(crate) fn open_editor(&mut self, ctx: &egui::Context) {
        if self.visible {
            crate::ui_dialogs::Window::new(EDITOR_TITLE).focus_existing(ctx);
        }
        self.visible = true;
    }

    pub(super) fn full_editor(
        &mut self,
        ctx: &egui::Context,
        terminal: Option<u64>,
        remote: Option<Target>,
    ) {
        if !self.visible {
            return;
        }
        let mut open = true;
        crate::ui_dialogs::Window::new(EDITOR_TITLE)
            .open(&mut open)
            .default_size([850., 600.])
            .show(ctx, |ui| self.full_editor_content(ui, terminal, remote));
        if !open {
            self.visible = false;
            self.sidebar.rename = None;
        }
    }

    pub(super) fn full_editor_content(
        &mut self,
        ui: &mut egui::Ui,
        terminal: Option<u64>,
        remote: Option<Target>,
    ) {
        self.recording_controls(ui);
        let idle = self.recording.is_none();
        let mut create = false;
        let mut duplicate = false;
        let mut export_clipboard = false;
        let mut import_clipboard = false;
        let mut play = false;
        let can_play = self
            .selected
            .and_then(|id| self.target_for(id, terminal, remote))
            .is_some()
            && self.available_for_startup();
        ui.horizontal_wrapped(|ui| {
            create = icon_button(
                ui,
                Icon::Plus,
                crate::i18n::text("msg.434a7bffac33ebc4"),
                false,
                idle,
            )
            .clicked();
            duplicate = icon_button(
                ui,
                Icon::File,
                crate::i18n::text("msg.2c18874a7ee349b4"),
                false,
                idle && self.selected.is_some(),
            )
            .clicked();
            export_clipboard = icon_button(
                ui,
                Icon::Copy,
                crate::i18n::text("msg.4733591e85fec6a3"),
                false,
                idle && self.selected.is_some(),
            )
            .clicked();
            import_clipboard = icon_button(
                ui,
                Icon::Download,
                crate::i18n::text("msg.9cc0682cc5f2b498"),
                false,
                idle,
            )
            .clicked();
            play = icon_button(
                ui,
                Icon::Play,
                crate::i18n::text("msg.bdd37eb217462701"),
                false,
                can_play,
            )
            .clicked();
            if idle && icon_button(
                ui,
                Icon::Stop,
                crate::i18n::text("msg.77d8f33b1e06148f"),
                false,
                self.playback.is_some(),
            )
            .clicked()
            {
                self.clear_playback();
            }
            self.recording_start_controls(ui, terminal, remote);
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.editor.library_search)
                .hint_text(
                    egui::RichText::new(crate::i18n::text("msg.0ce027986c21f3ed"))
                        .color(ui.visuals().weak_text_color()),
                )
                .text_color(ui.visuals().strong_text_color())
                .desired_width(f32::INFINITY),
        );
        let needle = self.editor.library_search.trim().to_lowercase();
        let mut rename = None;
        let mut commit_rename = false;
        let mut cancel_rename = false;
        let mut edit = None;
        let mut remove = None;
        let mut run = None;
        let startup_available = self.available_for_startup();
        egui::ScrollArea::vertical()
            .id_salt("macro-library-rows")
            .auto_shrink([false, true])
            .max_height(ui.available_height().max(80.))
            .show(ui, |ui| {
                for item in &self.library {
                    if !item.name.to_lowercase().contains(&needle) {
                        continue;
                    }
                    ui.push_id(item.id, |ui| {
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if icon_button(
                                        ui,
                                        Icon::Delete,
                                        crate::i18n::text("msg.d32e1293798a71e8"),
                                        false,
                                        idle,
                                    )
                                    .clicked()
                                    {
                                        remove = Some(item.id);
                                    }
                                    if icon_button(
                                        ui,
                                        Icon::Edit,
                                        crate::i18n::text("msg.d8201eac85d7c53c"),
                                        false,
                                        idle,
                                    )
                                    .clicked()
                                    {
                                        edit = Some(item.id);
                                    }
                                    let rename_response = icon_button(
                                        ui,
                                        Icon::Rename,
                                        crate::i18n::text("msg.029ff2df35ad82a6"),
                                        false,
                                        idle,
                                    );
                                    
                                    if rename_response.clicked() {
                                        rename = Some(item.id);
                                    }
                                    if let Some(rename_state) = &mut self.sidebar.rename {
                                        if rename_state.id == item.id {
                                            let response = ui.add_sized(
                                                [ui.available_width(), crate::ui_widgets::CONTROL],
                                                egui::TextEdit::singleline(&mut rename_state.name)
                                                    .id_salt(("macro-inline-name", item.id)),
                                            );
                                            if rename_state.focus_pending {
                                                rename_state.focus_pending = false;
                                                response.request_focus();
                                                let mut state = egui::TextEdit::load_state(
                                                    ui.ctx(),
                                                    response.id,
                                                )
                                                .unwrap_or_default();
                                                state.cursor.set_char_range(Some(
                                                    egui::text::CCursorRange::one(
                                                        egui::text::CCursor::new(
                                                            rename_state.name.chars().count(),
                                                        ),
                                                    ),
                                                ));
                                                egui::TextEdit::store_state(
                                                    ui.ctx(),
                                                    response.id,
                                                    state,
                                                );
                                            }
                                            commit_rename |= (response.has_focus()
                                                || response.lost_focus())
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                            cancel_rename |= (response.has_focus()
                                                || response.lost_focus())
                                                && ui.input(|i| i.key_pressed(egui::Key::Escape));
                                            return;
                                        }
                                    }
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(
                                            ui.available_width(),
                                            crate::ui_widgets::CONTROL,
                                        ),
                                        egui::Sense::click(),
                                    );
                                    let visuals = ui.style().interact_selectable(
                                        &response,
                                        self.selected == Some(item.id),
                                    );
                                    if self.selected == Some(item.id) || response.hovered() {
                                        ui.painter().rect_filled(rect, 3., visuals.weak_bg_fill);
                                    }
                                    let galley = ui.painter().layout_no_wrap(
                                        item.name.clone(),
                                        egui::TextStyle::Button.resolve(ui.style()),
                                        visuals.fg_stroke.color,
                                    );
                                    ui.painter().with_clip_rect(rect).galley(
                                        egui::pos2(
                                            rect.left() + 4.,
                                            rect.center().y - galley.size().y * 0.5,
                                        ),
                                        galley,
                                        visuals.fg_stroke.color,
                                    );
                                    if response.hovered() {
                                        egui::show_tooltip_at(
                                            ui.ctx(),
                                            ui.layer_id(),
                                            response.id.with("activation-hotkey"),
                                            egui::pos2(rect.left() + 120., rect.bottom() + 6.),
                                            |ui| {
                                                ui.label(super::hotkey_label(item.hotkey));
                                            },
                                        );
                                    }
                                    
                                    if response.clicked() {
                                        self.selected = Some(item.id);
                                    }
                                    if response.double_clicked() && startup_available {
                                        run = Some(item.id);
                                    }
                                },
                            );
                        });
                    });
                }
            });
        if cancel_rename {
            self.sidebar.rename = None;
        }
        let result = (|| -> Result<()> {
            if commit_rename {
                if let Some(rename_state) = self.sidebar.rename.clone() {
                    anyhow::ensure!(
                        !rename_state.name.trim().is_empty(),
                        crate::i18n::text("msg.15bc5d6c5a57e8c9")
                    );
                    let mut updated = self.library.clone();
                    let item = updated
                        .iter_mut()
                        .find(|m| m.id == rename_state.id)
                        .context(super::MacroPhrase("msg.c87968d8e699507b"))?;
                    item.name = rename_state.name.trim().into();
                    self.sidebar_commit(updated)?;
                    self.sidebar.rename = None;
                }
            }
            if create {
                self.create_macro_draft(Vec::new())?;
            }
            if duplicate {
                if let Some(item) = self
                    .library
                    .iter()
                    .find(|item| Some(item.id) == self.selected)
                {
                    let mut item = item.clone();
                    item.id = self.next_id();
                    item.name = crate::tr_format!("msg.2cd100a751639cf2", name = item.name);
                    item.hotkey = None;
                    let id = item.id;
                    let mut updated = self.library.clone();
                    updated.push(item);
                    self.sidebar_commit(updated)?;
                    self.selected = Some(id);
                }
            }
            if export_clipboard {
                self.export_selected_to_clipboard(ui.ctx())?;
                crate::ui_widgets::success_notification(ui.ctx(), "msg.64a8144a9e8ec0e0");
            }
            if import_clipboard {
                let count = self.import_from_clipboard()?;
                if count == 1 {
                    crate::ui_widgets::success_notification(ui.ctx(), "msg.706b50281aadd169");
                } else {
                    crate::ui_widgets::success_message(
                        ui.ctx(),
                        crate::tr_format!("msg.df6f3a286fe70e28", count = count),
                    );
                }
            }
            if let Some(id) = rename {
                if self.has_modified_draft(id) {
                    bail!(super::MacroPhrase("msg.1c6e259dd7a9c260"));
                }
                if let Some(item) = self.library.iter().find(|item| item.id == id) {
                    self.sidebar.rename = Some(super::sidebar::InlineRename {
                        id,
                        name: item.name.clone(),
                        folder: item.folder.clone(),
                        focus_pending: true,
                    });
                }
            }
            if let Some(id) = edit {
                self.selected = Some(id);
                self.edit_commands(id)?;
            }
            if let Some(id) = remove {
                self.sidebar.remove = Some(id);
            }
            if play {
                run = self.selected;
            }
            if let Some(id) = run {
                if self.has_modified_draft(id) {
                    bail!(super::MacroPhrase("msg.f7cbe57ee5f53518"));
                }
                if let Some(target) = self.target_for(id, terminal, remote) {
                    self.start(id, Some(target))?;
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.sidebar.record_error(&mut self.error, error);
        }
        crate::ui_widgets::error_notification(ui, self.sidebar.display_error(&self.error));
    }
}



