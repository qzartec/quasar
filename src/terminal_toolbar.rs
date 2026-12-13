use crate::{i18n, terminal::Terminal, text_codec::TextEncoding, ui_widgets};
use eframe::egui;

const MIN_SEARCH_WIDTH: f32 = 320.;
const COMMAND_COUNT: usize = 5;

pub(crate) fn show(
    ui: &mut egui::Ui,
    tab: &mut Terminal,
    error: &mut String,
    bell: Option<egui::Color32>,
    animate_history: bool,
    commands: impl FnOnce(&mut egui::Ui, &mut Terminal, &mut String),
) -> egui::Response {
    let height = ui_widgets::CONTROL;
    let gap = ui_widgets::GAP;
    let history = tab.shell_directory().is_some();
    let serial = tab.serial_lines.is_some();
    let icons = 3 + COMMAND_COUNT + 2 * usize::from(history) + usize::from(serial);
    let search_width = (ui.available_width() - icons as f32 * (height + gap)).max(MIN_SEARCH_WIDTH);
    egui::ScrollArea::horizontal()
        .id_salt(("terminal-toolbar", tab.id))
        .max_height(height)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let search = ui_widgets::icon_button(
                    ui,
                    ui_widgets::Icon::Search,
                    i18n::text("msg.cfeea64c587a38a4"),
                    false,
                    true,
                );
                search.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        i18n::text("msg.180f58ab975323f9"),
                    )
                });
                ui_widgets::reveal_focused(ui, &search);
                

                ui.allocate_ui_with_layout(
                    egui::vec2(search_width, height),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        let _ = bell;
                        tab.show_search(ui, search.clicked());
                    },
                );

                show_encoding(ui, tab, error);
                show_serial_lines(ui, tab, error);
                let clear_history = command_menu(
                    ui,
                    ui_widgets::Icon::Settings,
                    i18n::text("msg.79b5bfb4673a1ee6"),
                    |ui| tab.compatibility.menu(ui),
                );
                
                if clear_history.inner == Some(true) {
                    tab.clear_history();
                }
                commands(ui, tab, error);
                if history {
                    show_history(ui, tab, animate_history, error);
                }
                search
            })
            .inner
        })
        .inner
}

pub(crate) fn command_button(
    ui: &mut egui::Ui,
    icon: ui_widgets::Icon,
    label: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let response = ui_widgets::icon_button(ui, icon, label, selected, enabled);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    ui_widgets::reveal_focused(ui, &response);
    response.on_disabled_hover_text(label)
}

pub(crate) fn command_menu<R>(
    ui: &mut egui::Ui,
    icon: ui_widgets::Icon,
    label: &str,
    contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    let menu = ui_widgets::icon_menu(ui, icon, label, contents);
    menu.response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    ui_widgets::reveal_focused(ui, &menu.response);
    menu
}

fn show_encoding(ui: &mut egui::Ui, tab: &mut Terminal, error: &mut String) {
    let name = i18n::text("msg.e524088a49ca4df6");
    let current = tab.encoding();
    if tab.requires_utf8() {
        let tip = format!(
            "{name} - {}\n{}",
            i18n::text("msg.6469be05305f5595"),
            i18n::text("msg.58dea28270115d1d")
        );
        command_button(ui, ui_widgets::Icon::Encoding, &tip, false, false);
        return;
    }
    let tip = format!("{name} - {}", current.label());
    let mut selected = current;
    command_menu(ui, ui_widgets::Icon::Encoding, &tip, |ui| {
        for choice in TextEncoding::ALL {
            if ui
                .selectable_value(&mut selected, choice, choice.label())
                .clicked()
            {
                ui.close_menu();
            }
        }
    });
    if selected != current {
        if let Err(failure) = tab.set_encoding(selected) {
            *error = failure.to_string();
        }
    }
}



fn show_serial_lines(ui: &mut egui::Ui, tab: &mut Terminal, error: &mut String) {
    let Some((mut dtr, mut rts)) = tab.serial_lines else {
        return;
    };
    let changed = command_menu(ui, ui_widgets::Icon::Connections, "DTR / RTS", |ui| {
        let dtr_changed = ui
            .add_enabled(!tab.ended, egui::Checkbox::new(&mut dtr, "DTR"))
            .changed();
        let rts = ui.add_enabled(
            !tab.ended && !tab.rts_managed,
            egui::Checkbox::new(&mut rts, "RTS"),
        );
        if tab.rts_managed {
            rts.clone()
                .on_disabled_hover_text(i18n::text("msg.5384065c81a77e08"));
        }
        dtr_changed || rts.changed()
    });
    if changed.inner == Some(true) {
        if let Err(failure) = tab.set_lines(dtr, rts) {
            *error = failure.to_string();
        }
    }
}

fn show_history(ui: &mut egui::Ui, tab: &mut Terminal, animate: bool, error: &mut String) {
    let Some(directory) = tab.shell_directory() else {
        return;
    };
    let count = directory.history().len().min(50);
    let has_history = count != 0;
    let popup = ui.make_persistent_id(("ssh-history-bubble", tab.id));
    let label = i18n::text("msg.7d049346ca7825c4");
    let bubble = ui_widgets::pulsing_icon_button(
        ui,
        ui_widgets::Icon::HistoryBubble,
        label,
        has_history,
        has_history,
        animate && has_history && !tab.ended && !ui.memory(|memory| memory.is_popup_open(popup)),
    )
    .on_disabled_hover_text(label);
    ui_widgets::reveal_focused(ui, &bubble);
    if bubble.clicked() {
        ui.memory_mut(|memory| memory.toggle_popup(popup));
    }
    let screen = ui.ctx().screen_rect();
    let width = (screen.width() * 0.36).clamp(80., 320.).min(screen.width());
    let frame_margin = 16.0;
    let row_gap = 1.0;
    let available_rows = (screen.height() - 12.0 - frame_margin).max(1.0);
    let rows = count.clamp(1, 15) as f32;
    let min_row =
        ui.fonts(|fonts| fonts.row_height(&egui::TextStyle::Monospace.resolve(ui.style()))) + 1.0;
    let row_height = (available_rows / rows - row_gap)
        .min(ui_widgets::CONTROL)
        .max(min_row);
    let rows_height = rows * row_height + (rows - 1.0) * row_gap;
    let list_height = rows_height.min(available_rows);
    let height = list_height + frame_margin;
    let needs_scroll = count > 15 || rows_height > available_rows;
    let top = bubble.rect.bottom().min(screen.bottom() - height - 6.0);
    let anchor = egui::pos2(screen.right() - width - 6., top.max(screen.top() + 6.0));
    let mut command = None;
    let mut close = false;
    let mut preview = None;
    let can_insert = tab.ssh_authenticated();
    if has_history && ui.memory(|memory| memory.is_popup_open(popup)) {
        let area = egui::Area::new(popup)
            .order(egui::Order::Foreground)
            .default_size(egui::vec2(width, height))
            .fixed_pos(anchor)
            .show(ui.ctx(), |ui| {
                ui.set_max_height(height);
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width((width - 16.).max(1.));
                    ui.spacing_mut().scroll.floating = false;
                    egui::ScrollArea::vertical()
                        .id_salt(("ssh-history-scroll", tab.id))
                        .auto_shrink([false, true])
                        .max_height(list_height)
                        .scroll_bar_visibility(if needs_scroll {
                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible
                        } else {
                            egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
                        })
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = row_gap;
                            ui.spacing_mut().interact_size.y = row_height;
                            ui.spacing_mut().button_padding.y = 0.0;
                            for entry in directory.history().iter().take(50) {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(ui.available_width(), row_height),
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui_widgets::sized_icon_button(
                                            ui,
                                            ui_widgets::Icon::Copy,
                                            i18n::text("msg.55312bdc05de0eb1"),
                                            false,
                                            true,
                                            row_height,
                                            0.0,
                                        )
                                        .clicked()
                                        {
                                            ui.ctx().copy_text(entry.clone());
                                        }
                                        let row = ui
                                            .with_layout(
                                                egui::Layout::left_to_right(egui::Align::Center)
                                                    .with_main_align(egui::Align::Min),
                                                |ui| {
                                                    ui.add(
                                                        egui::Button::new(
                                                            egui::RichText::new(entry).monospace(),
                                                        )
                                                        .min_size(egui::vec2(
                                                            ui.available_width().max(1.),
                                                            row_height,
                                                        ))
                                                        .sense(if can_insert {
                                                            egui::Sense::click()
                                                        } else {
                                                            egui::Sense::hover()
                                                        })
                                                        .truncate(),
                                                    )
                                                },
                                            )
                                            .inner;
                                        if row.hovered() {
                                            preview = Some((row.rect.top(), entry.as_str()));
                                        }
                                        if row.clicked() {
                                            command = Some(entry.clone());
                                            close = true;
                                        }
                                    },
                                );
                            }
                        });
                });
            });
        if let Some((y, entry)) = preview {
            let right = area.response.rect.left() - 6.;
            let available = right - screen.left();
            if available > 24. {
                egui::Area::new(popup.with("command-preview"))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .pivot(egui::Align2::RIGHT_TOP)
                    .fixed_pos(egui::pos2(right, y))
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_width((available - 16.).min(520.));
                            ui.add(egui::Label::new(egui::RichText::new(entry).monospace()).wrap());
                        });
                    });
            }
        }
        close |=
            !bubble.clicked() && bubble.clicked_elsewhere() && area.response.clicked_elsewhere();
        close |= ui.input(|input| input.key_pressed(egui::Key::Escape));
    }
    if close {
        ui.memory_mut(|memory| memory.close_popup());
    }
    if let Some(command) = command {
        let mut input_id = crate::App::terminal_input_id(tab);
        if tab.compatibility.line_mode {
            tab.compatibility.replace_input_line(command);
            input_id = input_id.with("line-editor");
        } else if let Err(failure) = tab.paste(&command) {
            *error = failure.to_string();
            return;
        }
        ui.memory_mut(|memory| memory.request_focus(input_id));
    }
}






