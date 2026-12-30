use crate::{i18n, terminal::Terminal, text_codec::TextEncoding, ui_widgets};
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ToolbarAction {
    OpenExplorer,
    OpenSnippets,
    ToggleCopyMode,
    TogglePortForwards,
    OpenHostTools,
    OpenDiskAuditor,
    ToggleAsciicast,
    ToggleStreamerMode,
    OpenHighlightEditor,
    SettingsChanged { highlight_changed: bool },
}

/// Returns `true` when the Troy Disk Auditor toolbar button should be enabled for `tab`.
#[must_use]
pub(crate) fn disk_auditor_enabled_for_terminal(tab: &Terminal) -> bool {
    if tab.ssh_profile_for_navigation().is_some() {
        let policy = crate::enterprise_policy::current();
        !tab.ended && tab.ssh_authenticated() && (policy.allow_ssh || policy.allow_sftp)
    } else {
        tab.is_local_session()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct ToolbarExtras {
    pub active_port_forwards: usize,
    pub streamer_mode: bool,
    pub host_tools_available: bool,
    pub show_collapsed_explorer: bool,
}

#[allow(dead_code)]
pub(crate) fn show_progress_indicator(ui: &mut egui::Ui, progress: vt100::ProgressState) {
    show_progress_indicator_with_motion(ui, progress, true);
}

pub(crate) fn show_progress_indicator_with_motion(
    ui: &mut egui::Ui,
    progress: vt100::ProgressState,
    animate: bool,
) {
    use vt100::ProgressState;
    if matches!(progress, ProgressState::Hidden) {
        return;
    }
    let width = 48.0_f32.min(ui.available_width().max(16.0_f32));
    let height = ui_widgets::CONTROL;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let bar_h = 6.0_f32;
    let bar_rect = egui::Rect::from_center_size(rect.center(), egui::vec2(width - 4.0_f32, bar_h));
    let painter = ui.painter();
    painter.rect_filled(bar_rect, 3.0_f32, egui::Color32::from_gray(42));
    match progress {
        ProgressState::Hidden => {}
        ProgressState::Normal(pct) => {
            let frac = f32::from(pct.min(100)) / 100.0_f32;
            let fill_rect = egui::Rect::from_min_size(
                bar_rect.min,
                egui::vec2(bar_rect.width() * frac, bar_rect.height()),
            );
            let accent = crate::theme::rgb(crate::theme::active_colors(ui.ctx()).cursor);
            painter.rect_filled(fill_rect, 3.0_f32, accent);
            response.on_hover_text(format!("{pct}%"));
        }
        ProgressState::Error(pct) => {
            let frac = f32::from(pct.min(100)).max(15.0_f32) / 100.0_f32;
            let fill_rect = egui::Rect::from_min_size(
                bar_rect.min,
                egui::vec2(bar_rect.width() * frac, bar_rect.height()),
            );
            painter.rect_filled(fill_rect, 3.0_f32, egui::Color32::from_rgb(220, 68, 68));
            response.on_hover_text(format!("{pct}%"));
        }
        ProgressState::Paused(pct) => {
            let frac = f32::from(pct.min(100)).max(15.0_f32) / 100.0_f32;
            let fill_rect = egui::Rect::from_min_size(
                bar_rect.min,
                egui::vec2(bar_rect.width() * frac, bar_rect.height()),
            );
            painter.rect_filled(fill_rect, 3.0_f32, egui::Color32::from_rgb(235, 178, 52));
            response.on_hover_text(format!("{pct}%"));
        }
        ProgressState::Indeterminate => {
            let seg_w = bar_rect.width() * 0.38_f32;
            let offset = if animate {
                let t = (ui.ctx().input(|i| i.time) * 1.4).fract() as f32;
                (bar_rect.width() - seg_w) * t
            } else {
                (bar_rect.width() - seg_w) * 0.5_f32
            };
            let fill_rect = egui::Rect::from_min_size(
                egui::pos2(bar_rect.left() + offset, bar_rect.top()),
                egui::vec2(seg_w, bar_rect.height()),
            );
            let accent = crate::theme::rgb(crate::theme::active_colors(ui.ctx()).cursor);
            painter.rect_filled(fill_rect, 3.0_f32, accent);
            if animate {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
    }
}

pub(crate) fn toolbar_group_separator(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(7.0_f32, ui_widgets::CONTROL),
        egui::Sense::hover(),
    );
    if ui.is_rect_visible(rect) {
        let x = rect.center().x;
        let color = ui.visuals().widgets.noninteractive.bg_stroke.color;
        ui.painter().line_segment(
            [
                egui::pos2(x, rect.top() + 6.0_f32),
                egui::pos2(x, rect.bottom() - 6.0_f32),
            ],
            egui::Stroke::new(1.0_f32, color),
        );
    }
}

#[allow(dead_code)]
pub(crate) fn show_extended_actions(
    ui: &mut egui::Ui,
    tab: &Terminal,
    extras: ToolbarExtras,
) -> Vec<ToolbarAction> {
    show_extended_actions_with_motion(ui, tab, extras, true)
}

pub(crate) fn show_extended_actions_with_motion(
    ui: &mut egui::Ui,
    tab: &Terminal,
    extras: ToolbarExtras,
    animate_progress: bool,
) -> Vec<ToolbarAction> {
    let mut actions = Vec::new();
    if command_button(
        ui,
        ui_widgets::Icon::Snippets,
        i18n::text("msg.1f438e719794e7a8"),
        false,
        true,
    )
    .clicked()
    {
        actions.push(ToolbarAction::OpenSnippets);
    }
    if extras.active_port_forwards > 0 || tab.shell_directory().is_some() {
        let forwards_btn = command_button(
            ui,
            ui_widgets::Icon::Tunnels,
            i18n::text("msg.234f173aaf851294"),
            extras.active_port_forwards > 0,
            true,
        );
        if extras.active_port_forwards > 0 {
            let badge_center = egui::pos2(
                forwards_btn.rect.right() - 7.0_f32,
                forwards_btn.rect.top() + 7.0_f32,
            );
            let badge_text = extras.active_port_forwards.min(99).to_string();
            ui.painter().circle_filled(
                badge_center,
                7.5_f32,
                crate::theme::rgb(crate::theme::active_colors(ui.ctx()).cursor),
            );
            ui.painter().text(
                badge_center,
                egui::Align2::CENTER_CENTER,
                badge_text,
                egui::FontId::proportional(10.5_f32),
                egui::Color32::from_rgb(10, 14, 12),
            );
        }
        if forwards_btn.clicked() {
            actions.push(ToolbarAction::TogglePortForwards);
        }
    }
    if extras.host_tools_available && !tab.ended {
        if command_button(
            ui,
            ui_widgets::Icon::OpenPorts,
            i18n::text("msg.773a69332e58c610"),
            false,
            true,
        )
        .clicked()
        {
            actions.push(ToolbarAction::OpenHostTools);
        }
    }
    if disk_auditor_enabled_for_terminal(tab) {
        if command_button(
            ui,
            ui_widgets::Icon::DiskAuditor,
            crate::troy_audit::strings::toolbar_tooltip(),
            false,
            true,
        )
        .clicked()
        {
            actions.push(ToolbarAction::OpenDiskAuditor);
        }
    }
    let recording = tab.is_asciicast_recording();
    if !tab.ended || recording {
        let rec_icon = if recording {
            ui_widgets::Icon::Stop
        } else {
            ui_widgets::Icon::Record
        };
        let rec_btn = command_button(
            ui,
            rec_icon,
            i18n::text("msg.75f4a500765ec819"),
            recording,
            true,
        );
        if recording {
            let dot = egui::pos2(
                rec_btn.rect.right() - 6.0_f32,
                rec_btn.rect.top() + 6.0_f32,
            );
            ui.painter()
                .circle_filled(dot, 3.5_f32, egui::Color32::from_rgb(230, 68, 68));
        }
        if rec_btn.clicked() {
            actions.push(ToolbarAction::ToggleAsciicast);
        }
    }
    if extras.streamer_mode {
        if command_button(
            ui,
            ui_widgets::Icon::Eye,
            i18n::text("msg.01fc8d00015e927e"),
            true,
            true,
        )
        .clicked()
        {
            actions.push(ToolbarAction::ToggleStreamerMode);
        }
    }
    show_progress_indicator_with_motion(ui, tab.progress(), animate_progress);
    actions
}

fn show_extended_actions_overflow_menu(
    ui: &mut egui::Ui,
    tab: &Terminal,
    extras: ToolbarExtras,
    animate_progress: bool,
) -> Vec<ToolbarAction> {
    let mut actions = Vec::new();
    let more_tip = i18n::text("msg.2071fb9905043171");
    let menu = ui.menu_button("⋯", |ui| {
        ui_widgets::configure_singleline_menu(ui);
        if ui.button(i18n::text("msg.1f438e719794e7a8")).clicked() {
            actions.push(ToolbarAction::OpenSnippets);
            ui.close();
        }
        if extras.active_port_forwards > 0 || tab.shell_directory().is_some() {
            let label = if extras.active_port_forwards > 0 {
                format!(
                    "{} ({})",
                    i18n::text("msg.234f173aaf851294"),
                    extras.active_port_forwards
                )
            } else {
                i18n::text("msg.234f173aaf851294").to_owned()
            };
            if ui.button(label).clicked() {
                actions.push(ToolbarAction::TogglePortForwards);
                ui.close();
            }
        }
        if extras.host_tools_available && !tab.ended
            && ui.button(i18n::text("msg.773a69332e58c610")).clicked()
        {
            actions.push(ToolbarAction::OpenHostTools);
            ui.close();
        }
        if disk_auditor_enabled_for_terminal(tab)
            && ui.button(crate::troy_audit::strings::toolbar_tooltip()).clicked()
        {
            actions.push(ToolbarAction::OpenDiskAuditor);
            ui.close();
        }
        let recording = tab.is_asciicast_recording();
        if (!tab.ended || recording)
            && ui.button(i18n::text("msg.75f4a500765ec819")).clicked()
        {
            actions.push(ToolbarAction::ToggleAsciicast);
            ui.close();
        }
        if extras.streamer_mode
            && ui.button(i18n::text("msg.01fc8d00015e927e")).clicked()
        {
            actions.push(ToolbarAction::ToggleStreamerMode);
            ui.close();
        }
    });
    menu.response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, more_tip));
    let _ = menu.response.on_hover_text(more_tip);
    show_progress_indicator_with_motion(ui, tab.progress(), animate_progress);
    actions
}

#[allow(dead_code)]
pub(crate) fn show_with_extras(
    ui: &mut egui::Ui,
    tab: &mut Terminal,
    error: &mut String,
    bell: Option<egui::Color32>,
    animate_history: bool,
    is_prod: bool,
    extras: ToolbarExtras,
    commands: impl FnOnce(&mut egui::Ui, &mut Terminal, &mut String),
) -> (egui::Response, Vec<ToolbarAction>) {
    show_with_extras_and_trailing(
        ui,
        tab,
        error,
        bell,
        animate_history,
        is_prod,
        extras,
        commands,
        |_, _, _| {},
    )
}

pub(crate) fn show_with_extras_and_trailing(
    ui: &mut egui::Ui,
    tab: &mut Terminal,
    error: &mut String,
    bell: Option<egui::Color32>,
    animate_history: bool,
    is_prod: bool,
    extras: ToolbarExtras,
    commands: impl FnOnce(&mut egui::Ui, &mut Terminal, &mut String),
    trailing: impl FnOnce(&mut egui::Ui, &mut Terminal, &mut String),
) -> (egui::Response, Vec<ToolbarAction>) {
    let mut actions = Vec::new();
    let mut open_explorer = false;
    let mut settings_actions = Vec::new();
    let tight_width = ui.available_width() < 340.0_f32;
    let response = show_inner(
        ui,
        tab,
        error,
        bell,
        animate_history,
        is_prod,
        &mut settings_actions,
        |ui, tab, error| {
            if extras.show_collapsed_explorer
                && command_button(
                    ui,
                    ui_widgets::Icon::Explorer,
                    i18n::text("msg.f5490274fdd0011d"),
                    true,
                    true,
                )
                .clicked()
            {
                open_explorer = true;
            }
            commands(ui, tab, error);
            toolbar_group_separator(ui);
            actions = if tight_width {
                show_extended_actions_overflow_menu(ui, tab, extras, animate_history)
            } else {
                show_extended_actions_with_motion(ui, tab, extras, animate_history)
            };
            toolbar_group_separator(ui);
            trailing(ui, tab, error);
        },
    );
    if open_explorer {
        actions.insert(0, ToolbarAction::OpenExplorer);
    }
    actions.extend(settings_actions);
    (response, actions)
}

#[allow(dead_code)]
pub(crate) fn show(
    ui: &mut egui::Ui,
    tab: &mut Terminal,
    error: &mut String,
    bell: Option<egui::Color32>,
    animate_history: bool,
    is_prod: bool,
    commands: impl FnOnce(&mut egui::Ui, &mut Terminal, &mut String),
) -> egui::Response {
    let mut settings_actions = Vec::new();
    show_inner(
        ui,
        tab,
        error,
        bell,
        animate_history,
        is_prod,
        &mut settings_actions,
        commands,
    )
}

fn show_inner(
    ui: &mut egui::Ui,
    tab: &mut Terminal,
    error: &mut String,
    bell: Option<egui::Color32>,
    animate_history: bool,
    is_prod: bool,
    settings_actions: &mut Vec<ToolbarAction>,
    commands: impl FnOnce(&mut egui::Ui, &mut Terminal, &mut String),
) -> egui::Response {
    let height = ui_widgets::CONTROL;
    let gap = ui_widgets::GAP;
    let history = tab.shell_directory().is_some();
    let search_open_key = egui::Id::unique(("terminal-toolbar-search-open", tab.id));
    let search_was_open = tab.is_search_open()
        || ui
            .ctx()
            .data(|data| data.get_temp::<bool>(search_open_key).unwrap_or(false));
    let _ = bell;
    let search = ui
        .horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
            ui.spacing_mut().interact_size.y = height;
            let search_tip = ui_widgets::tooltip_with_shortcut(
                i18n::text("msg.cfeea64c587a38a4"),
                "Ctrl+Shift+F",
            );
            let search = ui_widgets::icon_button(
                ui,
                ui_widgets::Icon::Search,
                &search_tip,
                search_was_open,
                true,
            );
            search.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    true,
                    i18n::text("msg.180f58ab975323f9"),
                )
            });
            ui_widgets::reveal_focused(ui, &search);
            

            show_serial_lines(ui, tab, error);
            let settings_menu = ui_widgets::command_menu_keep_open(
                ui,
                ui_widgets::Icon::Settings,
                i18n::text("msg.985b5e0f2ccf1ba0"),
                |ui| show_terminal_settings_menu(ui, tab, error),
            );
            
            if let Some(outcome) = settings_menu.inner {
                if outcome.clear_history {
                    tab.clear_history();
                }
                if outcome.open_highlight_editor {
                    settings_actions.push(ToolbarAction::OpenHighlightEditor);
                }
                if outcome.settings_changed || outcome.highlight_changed {
                    settings_actions.push(ToolbarAction::SettingsChanged {
                        highlight_changed: outcome.highlight_changed,
                    });
                }
            }
            toolbar_group_separator(ui);
            commands(ui, tab, error);
            if history {
                show_history(ui, tab, animate_history, is_prod);
            }
            search
        })
        .inner;

    if search.clicked() || tab.is_search_open() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
            ui.spacing_mut().interact_size.y = height;
            let inline_search_width =
                (ui.available_width() - 2.0_f32).max(40.0_f32);
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    egui::Id::unique("terminal-search-target-width"),
                    inline_search_width,
                );
                data.insert_temp(egui::Id::unique("terminal-search-rendered-open"), false);
                data.remove_temp::<bool>(egui::Id::unique("terminal-search-closed-refocus"));
            });
            tab.show_search(ui, search.clicked());
            let (rendered_open, refocus_terminal) = ui.ctx().data_mut(|data| {
                let open = data
                    .remove_temp::<bool>(egui::Id::unique("terminal-search-rendered-open"))
                    .unwrap_or(false);
                let refocus = data
                    .remove_temp::<bool>(egui::Id::unique("terminal-search-closed-refocus"))
                    .unwrap_or(false);
                data.remove_temp::<f32>(egui::Id::unique("terminal-search-target-width"));
                data.insert_temp(search_open_key, open);
                (open, refocus)
            });
            let _ = rendered_open;
            if refocus_terminal {
                let input_id = crate::App::terminal_input_id(tab);
                ui.memory_mut(|memory| memory.request_focus(input_id));
            }
        });
    } else {
        ui.ctx().data_mut(|data| {
            data.insert_temp(search_open_key, false);
        });
    }
    search
}

pub(crate) use crate::ui_widgets::{command_button, command_menu};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SettingsMenuOutcome {
    clear_history: bool,
    settings_changed: bool,
    highlight_changed: bool,
    open_highlight_editor: bool,
}

fn show_terminal_settings_menu(
    ui: &mut egui::Ui,
    tab: &mut Terminal,
    error: &mut String,
) -> SettingsMenuOutcome {
    let mut outcome = SettingsMenuOutcome::default();
    if !tab.requires_utf8() {
        let name = i18n::text("msg.e524088a49ca4df6");
        let current = tab.encoding();
        let mut selected = current;
        ui.menu_button(format!("{name}: {}", current.label()), |ui| {
            for choice in TextEncoding::ALL {
                if ui
                    .selectable_value(&mut selected, choice, choice.label())
                    .clicked()
                {
                    ui.close();
                }
            }
        });
        if selected != current {
            if let Err(failure) = tab.set_encoding(selected) {
                *error = failure.to_string();
            } else {
                outcome.settings_changed = true;
            }
        }
    }
    let mut hl_enabled = tab.highlight_enabled();
    if ui
        .checkbox(&mut hl_enabled, i18n::text("msg.1471ad0bd54983fe"))
        .on_hover_text(i18n::text("msg.9d2a5f313edb93f6"))
        .changed()
    {
        tab.set_highlight_enabled(hl_enabled);
        outcome.highlight_changed = true;
        outcome.settings_changed = true;
    }
    if ui.button(i18n::text("msg.8462cc50c43007c8")).clicked() {
        outcome.open_highlight_editor = true;
        ui.close();
    }
    ui.separator();
    let compat = tab.compatibility.menu_detailed(ui);
    outcome.clear_history = compat.clear_history;
    outcome.settings_changed |= compat.changed;
    outcome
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

fn show_history(ui: &mut egui::Ui, tab: &mut Terminal, animate: bool, is_prod: bool) {
    let Some(directory) = tab.shell_directory() else {
        return;
    };
    let count = directory.history().len().min(50);
    let has_history = count != 0;
    if !has_history {
        return;
    }
    let popup = ui.make_persistent_id(("ssh-history-bubble", tab.id));
    let history_open_id = popup.with("history-open");
    if egui::Popup::is_id_open(ui.ctx(), popup) {
        ui.ctx().data_mut(|data| {
            data.insert_temp(history_open_id, true);
        });
        egui::Popup::close_id(ui.ctx(), popup);
    }
    let was_history_open = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(history_open_id).unwrap_or(false));
    let label = i18n::text("msg.7d049346ca7825c4");
    let _ = animate;
    let bubble = ui_widgets::icon_button(
        ui,
        ui_widgets::Icon::HistoryBubble,
        label,
        was_history_open,
        has_history,
    )
    .on_disabled_hover_text(label);
    ui_widgets::reveal_focused(ui, &bubble);
    
    if bubble.clicked() {
        ui.ctx().data_mut(|data| {
            let open = data.get_temp::<bool>(history_open_id).unwrap_or(false);
            data.insert_temp(history_open_id, !open);
        });
    }
    let screen = ui.ctx().content_rect();
    let width = (screen.width() * 0.36_f32)
        .clamp(80.0_f32, 320.0_f32)
        .min(screen.width());
    let frame_margin = 16.0_f32;
    let row_gap = 1.0_f32;
    let available_rows = (screen.height() - 12.0_f32 - frame_margin).max(1.0_f32);
    let rows = count.clamp(1, 15) as f32;
    let min_row =
        ui.ctx().fonts_mut(|fonts| fonts.row_height(&egui::TextStyle::Monospace.resolve(ui.style())))
            + 1.0_f32;
    let row_height = (available_rows / rows - row_gap)
        .min(ui_widgets::CONTROL)
        .max(min_row);
    let rows_height = rows * row_height + (rows - 1.0_f32) * row_gap;
    let list_height = rows_height.min(available_rows);
    let height = list_height + frame_margin;
    let needs_scroll = count > 15 || rows_height > available_rows;
    let top = bubble.rect.bottom().min(screen.bottom() - height - 6.0_f32);
    let anchor = egui::pos2(
        screen.right() - width - 6.0_f32,
        top.max(screen.top() + 6.0_f32),
    );
    let mut command = None;
    let mut close = false;
    let mut preview = None;
    let can_insert = tab.ssh_authenticated();
    let is_history_open = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(history_open_id).unwrap_or(false));
    if has_history && is_history_open {
        let area = egui::Area::new(popup)
            .order(egui::Order::Foreground)
            .fade_in(false)
            .default_size(egui::vec2(width, height))
            .fixed_pos(anchor)
            .show(ui.ctx(), |ui| {
                ui.set_max_height(height);
                let mut popup_frame = egui::Frame::popup(ui.style());
                if is_prod {
                    popup_frame = popup_frame.stroke(egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgb(220, 68, 68),
                    ));
                }
                popup_frame.show(ui, |ui| {
                    ui.set_width((width - 16.0_f32).max(1.0_f32));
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
                            ui.spacing_mut().button_padding.y = 0.0_f32;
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
                                            0.0_f32,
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
                                                            ui.available_width().max(1.0_f32),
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
            let right = area.response.rect.left() - 6.0_f32;
            let available = right - screen.left();
            if available > 24.0_f32 {
                egui::Area::new(popup.with("command-preview"))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .pivot(egui::Align2::RIGHT_TOP)
                    .fixed_pos(egui::pos2(right, y))
                    .show(ui.ctx(), |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_width((available - 16.0_f32).min(520.0_f32));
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
        ui.ctx().data_mut(|data| {
            data.insert_temp(history_open_id, false);
        });
        egui::Popup::close_id(ui.ctx(), popup);
    }
    if let Some(command) = command {
        let mut input_id = crate::App::terminal_input_id(tab);
        if tab.compatibility.line_mode {
            tab.compatibility.replace_input_line(command);
            input_id = input_id.with("line-editor");
        } else {
            ui.ctx().data_mut(|data| {
                data.insert_temp(
                    egui::Id::unique(("terminal-toolbar-paste-request", tab.id)),
                    command,
                );
            });
        }
        ui.memory_mut(|memory| memory.request_focus(input_id));
    }
}

pub(crate) fn take_pending_paste(ctx: &egui::Context, tab_id: u64) -> Option<String> {
    ctx.data_mut(|data| {
        data.remove_temp::<String>(egui::Id::unique(("terminal-toolbar-paste-request", tab_id)))
    })
}


















