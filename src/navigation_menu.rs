use crate::{i18n, ui_dialogs, ui_widgets};
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    Appearance,
    Language,
    Vault,
    Keys,
    KnownHosts,
    TrustedCerts,
    Agent,
    AgentControl,
    Proxy,
    Tunnels,
    PortForwards,
    Storage,
    Links,
    X11,
    Ai,
    AiAgentGuide,
    Snippets,
    OutputTriggers,
    HostTools,
    AsciicastPlayer,
    SummonHotkey,
    StreamerMode,
    Log,
    IncidentReport,
    DiagnosticBundle,
    Notices,
    CheckUpdates,
    RememberedDecisions,
    ResetClosePrompt,
}

impl Setting {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Appearance => "msg.c407960b916f3446",
            Self::Language => "msg.9089a73112cc819e",
            Self::Vault => "msg.860617d56d94edd8",
            Self::Keys => "msg.7e499891eab45dae",
            Self::KnownHosts => "msg.45c0ac83a98580ef",
            Self::TrustedCerts => "msg.ee2abb32ad93511d",
            Self::Agent => "msg.ec942199fad7c98b",
            Self::AgentControl => "msg.ed8c635a86333bcb",
            Self::Proxy => "msg.a68ee4167406a050",
            Self::Tunnels => "msg.234f173aaf851294",
            Self::PortForwards => "msg.427e975b33b4fa2d",
            Self::Storage => "msg.db9b2d0e7b1695b9",
            Self::Links => "msg.d991069b647d1402",
            Self::X11 => "msg.48a0421893e031cb",
            Self::Ai => "msg.7ca420dc40caac69",
            Self::AiAgentGuide => "msg.e7abf3667a1a6782",
            Self::Snippets => "msg.1f438e719794e7a8",
            Self::OutputTriggers => "msg.2e969c21c966bf28",
            Self::HostTools => "msg.773a69332e58c610",
            Self::AsciicastPlayer => "msg.25a2993b836f16a4",
            Self::SummonHotkey => "msg.fce323bebb78180d",
            Self::StreamerMode => "msg.940f64d84ef4c68b",
            Self::Log => "msg.7a388eee87a7e5ed",
            Self::IncidentReport => "msg.46711feede2d154f",
            Self::DiagnosticBundle => "msg.c605145f91a3c867",
            Self::Notices => "msg.ac5ce9b5b8447f44",
            Self::CheckUpdates => "msg.3ac5a5671b397025",
            Self::RememberedDecisions => "msg.e2bb46bef1718064",
            Self::ResetClosePrompt => "msg.5573d604a2fc3182",
        }
    }
}

pub(crate) const SETTINGS_GROUPS: &[(&str, &[Setting])] = &[
    (
        "msg.fc063eb6eb515902",
        &[Setting::Ai, Setting::AgentControl, Setting::AiAgentGuide],
    ),
    (
        "msg.1a1b799f46dc31e1",
        &[
            Setting::Vault,
            Setting::Keys,
            Setting::KnownHosts,
            Setting::TrustedCerts,
            Setting::Agent,
        ],
    ),
    (
        "msg.a7a67a7fcd122d42",
        &[
            Setting::Proxy,
            Setting::Tunnels,
            Setting::PortForwards,
            Setting::Links,
            Setting::X11,
        ],
    ),
    (
        "msg.7f8b6236283d584b",
        &[
            Setting::Snippets,
            Setting::OutputTriggers,
            Setting::HostTools,
            Setting::AsciicastPlayer,
            Setting::SummonHotkey,
            Setting::StreamerMode,
        ],
    ),
    (
        "msg.23ec94121f68b99e",
        &[
            Setting::Storage,
            Setting::Log,
            Setting::IncidentReport,
            Setting::DiagnosticBundle,
            Setting::Notices,
            Setting::ResetClosePrompt,
        ],
    ),
];

pub(crate) fn settings(ui: &mut egui::Ui, mut draw: impl FnMut(&mut egui::Ui, Setting)) {
    use Setting::*;
    let screen = ui.ctx().content_rect();
    let max_width = (screen.width() - 24.).max(200.);
    let top_labels = [
        (i18n::text(Language.key()), ""),
        (i18n::text(Appearance.key()), ""),
        (i18n::text(RememberedDecisions.key()), ""),
        (i18n::text(SETTINGS_GROUPS[0].0), ""),
        (i18n::text(SETTINGS_GROUPS[1].0), ""),
        (i18n::text(SETTINGS_GROUPS[2].0), ""),
        (i18n::text(SETTINGS_GROUPS[3].0), ""),
        (i18n::text(SETTINGS_GROUPS[4].0), ""),
        (i18n::text(CheckUpdates.key()), ""),
    ];
    let width = ui_widgets::measure_menu_width(ui, &top_labels, 56.0, 240.0, max_width);
    ui.set_width(width);
    let max_height = (screen.height() - 68.).max(64.);
    let content_h_id = ui.make_persistent_id("rail-settings-groups-content-h");
    let prev_content_h = ui.ctx().data(|d| d.get_temp::<f32>(content_h_id)).unwrap_or(0.0);
    if prev_content_h > 0.0 {
        ui.set_min_height((prev_content_h.ceil() + 1.0).min(max_height));
    }
    let scroll = egui::ScrollArea::vertical()
        .id_salt("rail-settings-groups")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
        .max_height(max_height)
        .auto_shrink([true, true])
        .show(ui, |ui| {
            ui.set_width(width);
            draw(ui, Language);
            ui.separator();
            draw(ui, Appearance);
            draw(ui, RememberedDecisions);
            ui.separator();
            for &(heading, items) in SETTINGS_GROUPS {
                let sub_labels: Vec<(&str, &str)> = items
                    .iter()
                    .map(|item| (i18n::text(item.key()), ""))
                    .collect();
                let sub_width =
                    ui_widgets::measure_menu_width(ui, &sub_labels, 52.0, 210.0, max_width);
                ui_widgets::upward_submenu_with_width(
                    ui,
                    heading,
                    i18n::text(heading),
                    sub_width,
                    |ui| {
                        for &item in items {
                            draw(ui, item);
                        }
                    },
                );
            }
            ui.separator();
            draw(ui, CheckUpdates);
            ui.add_space(1.0);
        });
    if (scroll.content_size.y - prev_content_h).abs() > 0.5 {
        ui.ctx().data_mut(|d| d.insert_temp(content_h_id, scroll.content_size.y));
        ui.ctx().request_repaint();
    }
}

pub(crate) fn window_item(
    ui: &mut egui::Ui,
    label: &str,
    open: bool,
    enabled: bool,
) -> egui::Response {
    window_item_with_shortcut(ui, label, open, enabled, None)
}

pub(crate) fn window_item_with_shortcut(
    ui: &mut egui::Ui,
    label: &str,
    open: bool,
    enabled: bool,
    shortcut: Option<&str>,
) -> egui::Response {
    let enabled = enabled && !ui_dialogs::modal_blocks_viewport(ui.ctx(), ui.ctx().viewport_id());
    ui_widgets::tree_menu_item_selected_with_shortcut(ui, label, enabled, open, shortcut)
}

#[allow(dead_code)]
pub(crate) fn menu_item_with_shortcut(
    ui: &mut egui::Ui,
    label: &str,
    enabled: bool,
    shortcut: Option<&str>,
) -> egui::Response {
    let enabled = enabled && !ui_dialogs::modal_blocks_viewport(ui.ctx(), ui.ctx().viewport_id());
    ui_widgets::tree_menu_item_with_shortcut(ui, label, enabled, shortcut)
}

pub(crate) fn language(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui_widgets::field_label(ui, i18n::text(Setting::Language.key()));
        i18n::selector(ui);
    });
}

pub(crate) fn toggle_window(
    ui: &mut egui::Ui,
    label: &str,
    open: &mut bool,
    target: ui_dialogs::Window<'_>,
) -> egui::Response {
    toggle_window_with_shortcut(ui, label, open, target, None)
}

pub(crate) fn toggle_window_with_shortcut(
    ui: &mut egui::Ui,
    label: &str,
    open: &mut bool,
    target: ui_dialogs::Window<'_>,
    shortcut: Option<&str>,
) -> egui::Response {
    let response = window_item_with_shortcut(ui, label, *open, true, shortcut);
    if response.clicked() {
        if *open {
            if !target.request_modeless_close(ui.ctx()) {
                *open = false;
            }
        } else {
            *open = true;
            target.focus_existing(ui.ctx());
        }
        ui.close();
    }
    response
}

pub(crate) struct ToolTile {
    pub id: &'static str,
    pub icon: ui_widgets::Icon,
    pub label: &'static str,
    pub open: bool,
    pub enabled: bool,
    pub disabled_tip: Option<&'static str>,
    #[cfg_attr(not(all(test, windows)), allow(dead_code))]
    pub probe_action: Option<&'static str>,
}

pub(crate) struct ActiveToolEntry {
    pub id: &'static str,
    pub icon: ui_widgets::Icon,
    pub label: &'static str,
    pub active: bool,
}

pub(crate) const TOOL_TILE_SIZE: f32 = 92.0;
pub(crate) const TOOL_TILE_GAP: f32 = 8.0;
pub(crate) const TOOL_TILE_LABEL_FONT_SIZE: f32 = 12.0;
pub(crate) const TOOL_TASKBAR_SCROLL_UP_KEY: &str = "msg.77a40f6ba4e4327f";
pub(crate) const TOOL_TASKBAR_SCROLL_DOWN_KEY: &str = "msg.d7c51ca8263ec673";

pub(crate) fn show_tools_tile_menu(
    ctx: &egui::Context,
    open: &mut bool,
    opened_this_frame: bool,
    trigger_rect: egui::Rect,
    tiles: &[ToolTile],
) -> Option<&'static str> {
    if !*open {
        return None;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        *open = false;
        return None;
    }
    let screen = ctx.content_rect();
    let margin = 6.0_f32;
    let pad = 12.0_f32;
    let right_space = (screen.right() - trigger_rect.right() - margin * 2.0).max(200.0);
    let cols = if right_space >= 4.0 * TOOL_TILE_SIZE + 3.0 * TOOL_TILE_GAP + pad * 2.0 + 16.0 {
        4usize
    } else if right_space >= 3.0 * TOOL_TILE_SIZE + 2.0 * TOOL_TILE_GAP + pad * 2.0 + 16.0 {
        3usize
    } else {
        2usize
    };
    let grid_w = cols as f32 * TOOL_TILE_SIZE + (cols.saturating_sub(1)) as f32 * TOOL_TILE_GAP;
    let rows = tiles.len().div_ceil(cols).max(1);
    let grid_h = rows as f32 * TOOL_TILE_SIZE + (rows.saturating_sub(1)) as f32 * TOOL_TILE_GAP;
    let header_h = 28.0_f32;
    let max_popup_h = (screen.height() - margin * 2.0).max(160.0);
    let scroll_max_h = (max_popup_h - header_h - pad * 2.0 - 8.0).max(110.0);
    let needs_scroll = grid_h > scroll_max_h;
    let scroll_extra_w = if needs_scroll { 14.0_f32 } else { 0.0 };
    let content_w = grid_w + scroll_extra_w;
    let est_w = content_w + pad * 2.0;
    let est_h = (grid_h + header_h + pad * 2.0).min(max_popup_h);
    let min_x = (trigger_rect.right() + margin)
        .min((screen.right() - est_w - margin).max(screen.left() + margin));
    let min_y = trigger_rect
        .top()
        .min((screen.bottom() - est_h - margin).max(screen.top() + margin))
        .max(screen.top() + margin);

    
    let mut chosen: Option<&'static str> = None;
    let area_resp = egui::Area::new(egui::Id::unique("tools-tile-menu-popup"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(min_x, min_y))
        .interactable(true)
        .show(ctx, |ui| {
            let accent = crate::theme::rgb(crate::theme::active_colors(ui.ctx()).cursor);
            let frame = egui::Frame::NONE
                .fill(egui::Color32::from_rgb(20, 24, 28))
                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(52, 62, 72)))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(pad as i8))
                .shadow(egui::Shadow {
                    offset: [0, 6],
                    blur: 18,
                    spread: 2,
                    color: egui::Color32::from_rgba_unmultiplied(0, 0, 0, 140),
                });
            frame.show(ui, |ui| {
                ui.set_width(content_w);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(i18n::text("msg.4e90074f740b0f43"))
                            .strong()
                            .size(13.0)
                            .color(egui::Color32::from_rgb(232, 238, 244)),
                    );
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);
                let mut draw_grid = |ui: &mut egui::Ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(TOOL_TILE_GAP, TOOL_TILE_GAP);
                    for row_tiles in tiles.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = TOOL_TILE_GAP;
                            for tile in row_tiles {
                                let resp = ui
                                    .push_id(("tools-tile", tile.id), |ui| {
                                        paint_tool_tile(ui, tile, accent)
                                    })
                                    .inner;
                                
                                
                                if tile.enabled
                                    && resp.clicked()
                                    && (ui.rect_contains_pointer(resp.rect)
                                        || ui.input(|i| i.pointer.interact_pos().is_none()))
                                {
                                    chosen = Some(tile.id);
                                }
                            }
                        });
                    }
                };
                if needs_scroll {
                    egui::ScrollArea::vertical()
                        .id_salt("tools-tile-menu-scroll")
                        .max_height(scroll_max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| draw_grid(ui));
                } else {
                    draw_grid(ui);
                }
            });
        });

    if chosen.is_some() {
        *open = false;
        return chosen;
    }

    if !opened_this_frame {
        let clicked_outside = ctx.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer.interact_pos().is_some_and(|pos| {
                    !area_resp.response.rect.contains(pos) && !trigger_rect.contains(pos)
                })
        });
        if clicked_outside {
            *open = false;
        }
    }
    None
}

fn paint_tool_tile(ui: &mut egui::Ui, tile: &ToolTile, accent: egui::Color32) -> egui::Response {
    let effective = tile.enabled && ui.is_enabled();
    let sense = if effective {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, mut response) = ui.allocate_exact_size(egui::Vec2::splat(TOOL_TILE_SIZE), sense);
    let inside = ui_widgets::clamp_response_to_rect(ui, rect, &mut response);
    let hovered = effective && response.hovered() && inside;
    if ui.is_rect_visible(rect) {
        let fill = if !effective {
            egui::Color32::from_rgb(24, 28, 32)
        } else if hovered {
            egui::Color32::from_rgb(40, 50, 60)
        } else if tile.open {
            egui::Color32::from_rgb(34, 42, 50)
        } else {
            egui::Color32::from_rgb(28, 34, 40)
        };
        let border = if !effective {
            egui::Color32::from_rgb(40, 46, 54)
        } else if hovered {
            accent
        } else if tile.open {
            egui::Color32::from_rgb(92, 110, 126)
        } else {
            egui::Color32::from_rgb(48, 56, 66)
        };
        ui.painter().rect(
            rect,
            4.0,
            fill,
            egui::Stroke::new(if hovered || tile.open { 1.5 } else { 1.0 }, border),
            egui::StrokeKind::Inside,
        );
        if tile.open {
            ui.painter().circle_filled(
                egui::pos2(rect.right() - 8.0, rect.top() + 8.0),
                3.0,
                egui::Color32::WHITE,
            );
        }
        let icon_color = if !effective {
            egui::Color32::from_rgb(86, 92, 102)
        } else if hovered || tile.open {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_rgb(206, 214, 222)
        };
        let icon_center = egui::pos2(rect.center().x, rect.top() + rect.height() * 0.31);
        let icon_rect = egui::Rect::from_center_size(icon_center, egui::Vec2::splat(26.0));
        ui_widgets::paint_icon(
            ui,
            icon_rect,
            tile.icon,
            egui::Stroke::new(1.6, icon_color),
        );

        let text_color = if !effective {
            egui::Color32::from_rgb(94, 100, 110)
        } else if hovered {
            egui::Color32::WHITE
        } else {
            egui::Color32::from_rgb(204, 210, 218)
        };
        let label_pad = 4.0_f32;
        let label_top = rect.top() + rect.height() * 0.53;
        let label_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + label_pad, label_top),
            egui::pos2(rect.right() - label_pad, rect.bottom() - 4.0),
        );
        let mut job = egui::text::LayoutJob::simple(
            tile.label.to_owned(),
            egui::FontId::proportional(TOOL_TILE_LABEL_FONT_SIZE),
            text_color,
            label_rect.width(),
        );
        job.halign = egui::Align::Center;
        job.wrap.max_rows = 2;
        job.wrap.break_anywhere = false;
        let galley = ui.painter().layout_job(job);
        let text_y = label_rect.top()
            + ((label_rect.height() - galley.size().y).max(0.0) * 0.5);
        ui.painter_at(label_rect).galley(
            egui::pos2(label_rect.center().x, text_y),
            galley,
            text_color,
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, effective, tile.open, tile.label)
    });
    if !effective {
        if let Some(tip) = tile.disabled_tip {
            if inside {
                response = response.on_disabled_hover_text(tip);
            }
        }
    } else if inside {
        response = response.on_hover_text(tile.label);
    }
    response
}

pub(crate) fn show_active_tools_taskbar(
    ui: &mut egui::Ui,
    entries: &[ActiveToolEntry],
    scroll_offset: &mut usize,
) -> Option<&'static str> {
    if entries.is_empty() {
        *scroll_offset = 0;
        return None;
    }
    let top_y = ui.cursor().top();
    let bottom_y = ui.max_rect().bottom().min(ui.clip_rect().bottom());
    let avail_h = (bottom_y - top_y).max(0.0);
    let item_h = ui_widgets::CONTROL;
    let gap = 4.0_f32;
    let step = item_h + gap;
    let arrow_h = 18.0_f32;
    let total_tools_h = entries.len() as f32 * item_h
        + entries.len().saturating_sub(1) as f32 * gap;
    let overflow = entries.len() > 1 && total_tools_h > avail_h;
    // Exact height of ▲ + K tools + ▼ with `gap` between each element:
    // arrow_h + gap + K * item_h + (K - 1) * gap + gap + arrow_h = (2 * arrow_h + gap) + K * step.
    let arrows_reserved = 2.0 * arrow_h + gap;
    let visible_slots = if overflow {
        let slots = ((avail_h - arrows_reserved).max(0.0) / step).floor() as usize;
        slots.max(1).min(entries.len().saturating_sub(1))
    } else {
        entries.len()
    };
    let max_offset = entries.len().saturating_sub(visible_slots);
    let active_idx = entries.iter().position(|entry| entry.active);
    let active_id = active_idx.map(|idx| entries[idx].id);
    let prev_active_key = ui.make_persistent_id("rail-taskbar-prev-active-id");
    let prev_active = ui.ctx().data(|d| d.get_temp::<Option<&'static str>>(prev_active_key)).flatten();
    if overflow {
        *scroll_offset = (*scroll_offset).min(max_offset);
        if active_id != prev_active {
            if let Some(idx) = active_idx {
                if idx < *scroll_offset {
                    *scroll_offset = idx;
                } else if idx >= *scroll_offset + visible_slots {
                    *scroll_offset = idx.saturating_add(1).saturating_sub(visible_slots);
                }
                *scroll_offset = (*scroll_offset).min(max_offset);
            }
        }
    } else {
        *scroll_offset = 0;
    }
    ui.ctx().data_mut(|d| d.insert_temp(prev_active_key, active_id));

    let strip_rect = egui::Rect::from_min_size(
        ui.cursor().min,
        egui::vec2(ui_widgets::RAIL_CONTROL, avail_h),
    );
    if overflow && ui.rect_contains_pointer(strip_rect) {
        let delta_y = ui.input(|i| i.smooth_scroll_delta.y);
        if delta_y > 1.0 && *scroll_offset > 0 {
            *scroll_offset -= 1;
            ui.ctx().request_repaint();
        } else if delta_y < -1.0 && *scroll_offset < max_offset {
            *scroll_offset += 1;
            ui.ctx().request_repaint();
        }
    }

    let can_up = match active_idx {
        Some(idx) => idx > 0,
        None => *scroll_offset > 0,
    };
    let can_down = match active_idx {
        Some(idx) => idx + 1 < entries.len(),
        None => *scroll_offset < max_offset,
    };

    let mut clicked: Option<&'static str> = None;
    
    
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = gap;
        if overflow {
            let up_btn = ui
                .push_id("rail-taskbar-scroll-up", |ui| {
                    ui_widgets::rail_scroll_arrow_button(
                        ui,
                        true,
                        i18n::text(TOOL_TASKBAR_SCROLL_UP_KEY),
                        can_up,
                    )
                })
                .inner;
            
            if up_btn.clicked()
                && can_up
                && (ui.rect_contains_pointer(up_btn.rect)
                    || ui.input(|i| i.pointer.interact_pos().is_none()))
            {
                let target_idx = match active_idx {
                    Some(idx) => idx.saturating_sub(1),
                    None => scroll_offset.saturating_sub(1),
                };
                if target_idx < *scroll_offset {
                    *scroll_offset = target_idx;
                } else if target_idx >= *scroll_offset + visible_slots {
                    *scroll_offset = target_idx.saturating_add(1).saturating_sub(visible_slots);
                }
                *scroll_offset = (*scroll_offset).min(max_offset);
                clicked = Some(entries[target_idx].id);
                ui.ctx().request_repaint();
            }
        }

        let start = (*scroll_offset).min(max_offset);
        let end = (start + visible_slots).min(entries.len());
        for entry in &entries[start..end] {
            let btn = ui
                .push_id(("rail-taskbar-tool", entry.id), |ui| {
                    ui_widgets::rail_taskbar_icon_button(ui, entry.icon, entry.label, entry.active)
                })
                .inner;
            
            if btn.clicked()
                && (ui.rect_contains_pointer(btn.rect)
                    || ui.input(|i| i.pointer.interact_pos().is_none()))
            {
                clicked = Some(entry.id);
            }
        }

        if overflow {
            let down_btn = ui
                .push_id("rail-taskbar-scroll-down", |ui| {
                    ui_widgets::rail_scroll_arrow_button(
                        ui,
                        false,
                        i18n::text(TOOL_TASKBAR_SCROLL_DOWN_KEY),
                        can_down,
                    )
                })
                .inner;
            
            if down_btn.clicked()
                && can_down
                && (ui.rect_contains_pointer(down_btn.rect)
                    || ui.input(|i| i.pointer.interact_pos().is_none()))
            {
                let target_idx = match active_idx {
                    Some(idx) => (idx + 1).min(entries.len() - 1),
                    None => (*scroll_offset + 1).min(entries.len() - 1),
                };
                if target_idx < *scroll_offset {
                    *scroll_offset = target_idx;
                } else if target_idx >= *scroll_offset + visible_slots {
                    *scroll_offset = target_idx.saturating_add(1).saturating_sub(visible_slots);
                }
                *scroll_offset = (*scroll_offset).min(max_offset);
                clicked = Some(entries[target_idx].id);
                ui.ctx().request_repaint();
            }
        }
    });
    
    clicked
}




