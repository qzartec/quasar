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

pub(crate) const TOOL_TILE_SIZE: f32 = 108.0;
pub(crate) const TOOL_TILE_GAP: f32 = 8.0;
pub(crate) const TOOL_TILE_LABEL_FONT_SIZE: f32 = 12.0;
pub(crate) const TOOL_TASKBAR_SCROLL_UP_KEY: &str = "msg.77a40f6ba4e4327f";
pub(crate) const TOOL_TASKBAR_SCROLL_DOWN_KEY: &str = "msg.d7c51ca8263ec673";

const TOOL_CATEGORY_ORDER: &[&str] = &[
    "msg.ef3f5a55db58ad74", // Automation
    "msg.9088ca9c0de94ffd", // Files
    "msg.1744b96470b51bf3", // Net
    "msg.fe230e6f5b7db130", // Connections
    "msg.4e90074f740b0f43", // Tools (fallback)
];

fn tool_tile_category(id: &str) -> &'static str {
    match id {
        "command-palette" | "macros" | "run-on-hosts" | "session-log" => "msg.ef3f5a55db58ad74",
        "text-editor" | "editor" | "image-viewer" | "calculator" => "msg.9088ca9c0de94ffd",
        "wake-on-lan"
        | "local-servers"
        | "open-ports"
        | "port-scanner"
        | "scanner"
        | "network-topology"
        | "ping"
        | "traceroute"
        | "traceroute-map" => "msg.1744b96470b51bf3",
        "known-hosts" | "save-workspace-set" | "workspace-sets" => "msg.fe230e6f5b7db130",
        _ => "msg.4e90074f740b0f43",
    }
}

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
    let kb_id = egui::Id::unique("tools-tile-menu-kb-idx");
    if opened_this_frame {
        ctx.data_mut(|d| d.remove::<usize>(kb_id));
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        *open = false;
        ctx.data_mut(|d| d.remove::<usize>(kb_id));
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
    let mut groups: Vec<(&'static str, Vec<usize>)> = Vec::new();
    for &cat_key in TOOL_CATEGORY_ORDER {
        let indices: Vec<usize> = tiles
            .iter()
            .enumerate()
            .filter_map(|(i, tile)| (tool_tile_category(tile.id) == cat_key).then_some(i))
            .collect();
        if !indices.is_empty() {
            groups.push((cat_key, indices));
        }
    }
    let show_group_headers = groups.len() > 1;
    let mut visual_rows: Vec<Vec<usize>> = Vec::new();
    for (_, indices) in &groups {
        for chunk in indices.chunks(cols) {
            visual_rows.push(chunk.to_vec());
        }
    }
    let flat_order: Vec<usize> = visual_rows.iter().flatten().copied().collect();
    let mut kb_selected = ctx.data(|d| d.get_temp::<usize>(kb_id)).filter(|&idx| idx < tiles.len());
    let mut kb_moved = false;
    let mut kb_activated: Option<&'static str> = None;
    if !flat_order.is_empty() {
        let (left, right, up, down, home, end, confirm) = ctx.input_mut(|input| {
            let mut take = |key: egui::Key| {
                !input.modifiers.ctrl
                    && !input.modifiers.alt
                    && !input.modifiers.shift
                    && !input.modifiers.command
                    && input.consume_key(egui::Modifiers::NONE, key)
            };
            (
                take(egui::Key::ArrowLeft),
                take(egui::Key::ArrowRight),
                take(egui::Key::ArrowUp),
                take(egui::Key::ArrowDown),
                take(egui::Key::Home),
                take(egui::Key::End),
                take(egui::Key::Enter) || take(egui::Key::Space),
            )
        });
        if confirm {
            if let Some(idx) = kb_selected {
                if tiles[idx].enabled {
                    kb_activated = Some(tiles[idx].id);
                }
            }
        } else if left || right || up || down || home || end {
            let current_pos = kb_selected.and_then(|sel| {
                visual_rows.iter().enumerate().find_map(|(r, row)| {
                    row.iter()
                        .position(|&idx| idx == sel)
                        .map(|c| (r, c))
                })
            });
            let next_idx = if home {
                Some(flat_order[0])
            } else if end {
                flat_order.last().copied()
            } else if right {
                match kb_selected.and_then(|sel| flat_order.iter().position(|&x| x == sel)) {
                    Some(pos) => Some(flat_order[(pos + 1).min(flat_order.len() - 1)]),
                    None => Some(flat_order[0]),
                }
            } else if left {
                match kb_selected.and_then(|sel| flat_order.iter().position(|&x| x == sel)) {
                    Some(pos) => Some(flat_order[pos.saturating_sub(1)]),
                    None => flat_order.last().copied(),
                }
            } else if down {
                match current_pos {
                    Some((r, c)) => {
                        let next_r = (r + 1).min(visual_rows.len() - 1);
                        let row = &visual_rows[next_r];
                        Some(row[c.min(row.len() - 1)])
                    }
                    None => Some(flat_order[0]),
                }
            } else if up {
                match current_pos {
                    Some((r, c)) => {
                        let next_r = r.saturating_sub(1);
                        let row = &visual_rows[next_r];
                        Some(row[c.min(row.len() - 1)])
                    }
                    None => flat_order.last().copied(),
                }
            } else {
                kb_selected
            };
            if next_idx != kb_selected {
                kb_selected = next_idx;
                kb_moved = true;
            }
        }
    }
    if let Some(idx) = kb_selected {
        ctx.data_mut(|d| d.insert_temp(kb_id, idx));
    }
    if let Some(chosen_id) = kb_activated {
        *open = false;
        ctx.data_mut(|d| d.remove::<usize>(kb_id));
        return Some(chosen_id);
    }

    let grid_w = cols as f32 * TOOL_TILE_SIZE + (cols.saturating_sub(1)) as f32 * TOOL_TILE_GAP;
    let total_rows = visual_rows.len().max(1);
    let group_header_h = if show_group_headers {
        groups.len() as f32 * 30.0 + groups.len().saturating_sub(1) as f32 * 12.0
    } else {
        0.0
    };
    let grid_h = total_rows as f32 * TOOL_TILE_SIZE
        + (total_rows.saturating_sub(1)) as f32 * TOOL_TILE_GAP
        + group_header_h;
    let header_h = 46.0_f32;
    let max_popup_h = (screen.height() - margin * 2.0).max(160.0);
    let scroll_max_h = (max_popup_h - header_h - pad * 2.0 - 12.0).max(110.0);
    let needs_scroll = grid_h > scroll_max_h;
    let scroll_extra_w = if needs_scroll { 14.0_f32 } else { 0.0 };
    let content_w = grid_w + scroll_extra_w;
    let est_w = content_w + pad * 2.0;
    let est_h = (grid_h + header_h + pad * 2.0 + 12.0).min(max_popup_h);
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
        .constrain_to(screen.shrink(margin))
        .interactable(true)
        .show(ctx, |ui| {
            let accent = crate::theme::rgb(crate::theme::active_colors(ui.ctx()).cursor);
            let frame = egui::Frame::NONE
                .fill(ui.visuals().window_fill)
                .stroke(ui.visuals().window_stroke)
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
                            .color(ui.visuals().strong_text_color()),
                    );
                });
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(6.0);
                let mut draw_grid = |ui: &mut egui::Ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(TOOL_TILE_GAP, TOOL_TILE_GAP);
                    for (group_idx, &(cat_key, ref indices)) in groups.iter().enumerate() {
                        if show_group_headers {
                            if group_idx > 0 {
                                ui.add_space(4.0);
                            }
                            ui.label(
                                egui::RichText::new(i18n::text(cat_key))
                                    .small()
                                    .strong()
                                    .color(ui.visuals().weak_text_color()),
                            );
                        }
                        for row_indices in indices.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = TOOL_TILE_GAP;
                                for &tile_idx in row_indices {
                                    let tile = &tiles[tile_idx];
                                    let is_kb = kb_selected == Some(tile_idx);
                                    let resp = ui
                                        .push_id(("tools-tile", tile.id), |ui| {
                                            paint_tool_tile(ui, tile, accent, is_kb)
                                        })
                                        .inner;
                                    if is_kb && kb_moved {
                                        resp.scroll_to_me(Some(egui::Align::Center));
                                    }
                                    
                                    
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
        ctx.data_mut(|d| d.remove::<usize>(kb_id));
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
            ctx.data_mut(|d| d.remove::<usize>(kb_id));
        }
    }
    None
}

fn paint_tool_tile(
    ui: &mut egui::Ui,
    tile: &ToolTile,
    accent: egui::Color32,
    kb_selected: bool,
) -> egui::Response {
    let effective = tile.enabled && ui.is_enabled();
    let sense = if effective {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, mut response) = ui.allocate_exact_size(egui::Vec2::splat(TOOL_TILE_SIZE), sense);
    let inside = ui_widgets::clamp_response_to_rect(ui, rect, &mut response);
    let hovered = effective && response.hovered() && inside;
    let highlighted = hovered || (effective && kb_selected);
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let fill = if !effective {
            visuals.widgets.noninteractive.bg_fill
        } else if highlighted {
            visuals.widgets.hovered.bg_fill
        } else if tile.open {
            visuals.selection.bg_fill
        } else {
            visuals.widgets.inactive.bg_fill
        };
        let border = if !effective {
            visuals.widgets.noninteractive.bg_stroke.color
        } else if highlighted {
            accent
        } else if tile.open {
            visuals.selection.stroke.color
        } else {
            visuals.widgets.inactive.bg_stroke.color
        };
        ui.painter().rect(
            rect,
            4.0,
            fill,
            egui::Stroke::new(if highlighted || tile.open { 1.5 } else { 1.0 }, border),
            egui::StrokeKind::Inside,
        );
        if effective && (response.has_focus() || kb_selected) {
            ui_widgets::paint_button_focus_ring(ui, rect, 4.0);
        }
        if tile.open {
            ui.painter().circle_filled(
                egui::pos2(rect.right() - 8.0, rect.top() + 8.0),
                3.0,
                visuals.strong_text_color(),
            );
        }
        let icon_color = if !effective {
            visuals.weak_text_color().gamma_multiply(0.55)
        } else if highlighted || tile.open {
            visuals.strong_text_color()
        } else {
            visuals.text_color()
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
            visuals.weak_text_color().gamma_multiply(0.55)
        } else if highlighted {
            visuals.strong_text_color()
        } else {
            visuals.text_color()
        };
        let label_pad = 5.0_f32;
        let label_top = rect.top() + rect.height() * 0.52;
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
        job.wrap.overflow_character = Some('…');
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
    let arrow_h = 24.0_f32;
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




