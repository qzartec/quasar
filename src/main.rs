#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
#[allow(unused_imports)]
pub(crate) use quasar_base::{
    ai_security, connection_error_log, connection_errors, dpapi, enterprise_policy, env_labels,
    export_file, file_picker, file_picker_broker, i18n, i18n_format, paste_guard, remote_surface,
    saved_profile_manager, shell_lexer, storage, tr_format, ui_dialogs, ui_fonts, ui_widgets,
    window_icon, LINUX_APP_ID,
};
#[allow(unused_imports)]
pub(crate) use quasar_ai::{
    ai_assistant, ai_auth, ai_auth_ui, ai_catalog_ui, ai_cloud_auth, ai_cloud_cli, ai_cloud_routes,
    ai_command_validation, ai_connection_ui, ai_connections, ai_copilot, ai_credentials,
    ai_failure, ai_gitlab, ai_integrations, ai_legacy_migration, ai_legacy_migration_ui,
    ai_operations_ui, ai_protocols, ai_provider, ai_registry, ai_runtime, ai_task_budget,
    ai_transport,
};
#[allow(unused_imports)]
pub(crate) use quasar_rdp::{
    rdp, rdp_clean_path, rdp_cloud, rdp_entra, rdp_entra_dialog, rdp_entra_worker, rdp_file,
    rdp_graphics_preset, rdp_location, rdp_rail, rdp_relative_input, rdp_session_failure,
    rdp_touch_input, rdp_trace, rdp_transport, rdp_usb, rdp_vmconnect,
};
#[cfg(windows)]
#[allow(unused_imports)]
pub(crate) use quasar_rdp::{
    rdp_camera, rdp_restricted_admin, rdp_shell_keys, rdp_smartcard, rdp_touch_win32,
};
#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
pub(crate) use quasar_tools::app_update;
pub(crate) use quasar_tools::{calculator, image_viewer, saved_snippets};







mod asciicast;
mod browser;
mod command_proxy;
mod comport_win;

mod connection_link;
mod connection_list_transfer;
mod connection_list_transfer_ui;
mod connection_tree;
mod connecting_swarm;
mod diagnostic_bundle;
mod document_reader;
mod editor_format;
mod editor_syntax;
mod file_ops;
mod files;
mod ftp;
mod ftp_server;
mod ftp_ui;
mod globe;
mod matrix_servers;
mod host_tools;
mod http_server;
mod input_inject;
mod input_record;
mod instance;
mod key_generator;
mod known_hosts_ui;
mod large_log_viewer;
mod launchers;
mod macros;
mod message_log;
mod motion;

mod navigation_menu;
mod command_palette;
mod network_diagnostics;
mod network_embedded;
mod network_map;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod network_native_view;
mod network_probe;
mod network_proxy;
mod network_scan;
mod network_shares;
mod network_watch;
mod network_xlsx;
mod nfs_fs;
mod nfs_links;
mod nfs_server;
mod openssh_sftp;
mod open_policy;
mod output_triggers;
mod piv_ssh;
mod ports;
mod ppk_decoder;
mod process_tree;
mod profile_icon;
mod protocol_registration;
mod root_window;
mod remembered_decisions;

mod remote_external_edit;
mod remote_monitor;
mod rfb;
pub(crate) use rfb::vnc_tls;
mod run_on_hosts;
mod run_on_hosts_ui;
mod runtime_ctl;
mod s3_browser;
mod saved_connections;
mod scheduler;
mod screensaver;
mod server_exposure;
mod server_text;
mod servers;
mod session;
mod session_catalog;
mod session_importers;
mod session_shortcut;
mod sftp;
mod sftp_shell_adapter;
mod sftp_tar_stream;
mod shared_sessions;
mod socket_view;
mod ssh_agent;
mod ssh_config;
mod ssh_connect;
mod ssh_dialog;
mod ssh_key_deploy;
mod ssh_options;
mod ssh_port_forward;
mod ssh_proxy;
mod ssh_reachability;
mod ssh_recent;
mod ssh_reconnect;
mod ssh_server;
mod ssh_session_info;
mod ssh_totp;
mod ssh_view_zoom;
mod startup;

mod storage_ui;
mod streamer_mode;
mod system_store;
mod telnet;
mod telnet_server;
mod terminal;
mod terminal_activity;
mod terminal_toolbar;
mod terminal_arabic_forms;
mod terminal_bell;
mod terminal_bidi;
mod terminal_block_fold;
mod terminal_compat;
mod terminal_completion;
mod terminal_copy_mode;
mod terminal_directory;
mod terminal_export;
mod terminal_fonts;
mod terminal_highlight;
mod terminal_ime;
mod terminal_inline_images;
mod terminal_input;
mod terminal_intake;
mod terminal_io;
mod terminal_keypad;
mod terminal_links;
mod terminal_log;
mod terminal_mouse;
mod terminal_paint;
mod terminal_queries;
mod terminal_search;
mod terminal_selection;
mod text_codec;
mod text_editor;
mod tftp_server;
mod theme;
mod tmux_session;
mod transfer_keepawake;
mod transfer_queue;
mod transfer_stage;
mod tray;
mod tunnel;




mod vault;
mod vnc;
mod vnc_server;
mod wake_on_lan;
mod winrm;

mod workspace_tabs;
mod x11;
#[cfg(any(target_os = "linux", windows))]
mod x11_nested;
mod zmodem;

use eframe::egui::{self, Color32, RichText};
use saved_connections::EntryExt as _;
use session::Session;
use terminal::Terminal;
use workspace_tabs::SplitLayout;

pub(crate) fn register_runtime_hooks() {
    static HOOKS: std::sync::Once = std::sync::Once::new();
    HOOKS.call_once(|| {
        storage::register_keyring_migration_hook(vault::migrate_keyring_for_directory);
        saved_connections::register_cert_backends();
        
    });
}

pub(crate) fn remote_sessions_menu(
    ui: &mut egui::Ui,
    rdp: &mut crate::rdp::Manager,
    vnc: &mut crate::vnc::Manager,
) {
    let confirm_key = egui::Id::new("remote-sessions-disconnect-all-confirm");
    let rdp_live = rdp.live_count();
    let vnc_live = vnc.live_count();
    if rdp_live + vnc_live == 0 {
        ui.ctx().data_mut(|data| data.remove::<bool>(confirm_key));
        return;
    }
    let menu = ui.menu_button(format!("RDP/VNC: {}", rdp_live + vnc_live), |ui| {
        ui_widgets::configure_singleline_menu(ui);
        if ui
            .add_enabled(
                rdp_live > 0,
                egui::Button::new(crate::tr_format!("msg.b80e347af8a9bdee", rdp_live = rdp_live)),
            )
            .clicked()
        {
            rdp.visible = true;
            crate::rdp::Manager::focus_window(ui.ctx());
            ui.close_menu();
        }
        let show_vnc = ui.add_enabled(
            vnc_live > 0,
            egui::Button::new(crate::tr_format!("msg.bd52722a6e1c21e7", vnc_live = vnc_live)),
        );
        
        if show_vnc.clicked() {
            vnc.visible = true;
            crate::vnc::Manager::focus_window(ui.ctx());
            ui.close_menu();
        }
        ui.separator();
        let disconnect = ui.button(crate::i18n::text("msg.ae32037791c45ec1"));
        
        if disconnect.clicked() {
            ui.ctx().data_mut(|data| data.insert_temp(confirm_key, true));
            ui.close_menu();
        }
    });
    
    menu.response
        .on_hover_text(crate::i18n::text("msg.7c35f67fc83bae8a"));

    if ui
        .ctx()
        .data(|data| data.get_temp::<bool>(confirm_key).unwrap_or(false))
    {
        let mut open = true;
        let mut accepted = false;
        let mut cancelled = false;
        crate::ui_dialogs::Window::new("msg.ae32037791c45ec1")
            .id(confirm_key)
            .open(&mut open)
            .modal(true)
            .resizable(false)
            .show(ui.ctx(), |ui| {
                ui.label(crate::i18n::text("msg.26581ee153cece3b"));
                ui_widgets::dialog_actions(ui, |ui| {
                    cancelled = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    accepted = ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.bb5bdd176cdf98df"),
                    )
                    .clicked();
                });
                cancelled |= ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        if accepted {
            rdp.disconnect_all();
            vnc.disconnect_all();
        }
        if accepted || cancelled || !open {
            ui.ctx().data_mut(|data| data.remove::<bool>(confirm_key));
        }
    }
}

fn ssh_cpu_sample_color(sample: u8, accent: egui::Color32) -> egui::Color32 {
    if sample >= 85 {
        egui::Color32::from_rgb(240, 96, 96)
    } else if sample >= 60 {
        egui::Color32::from_rgb(240, 196, 72)
    } else {
        accent
    }
}

fn format_ssh_cpu_time(timestamp: Option<i64>, fallback_index: usize) -> String {
    timestamp
        .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
        .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
        .unwrap_or_else(|| format!("#{}", fallback_index + 1))
}

fn show_ssh_cpu_indicator(
    ui: &mut egui::Ui,
    tab_id: u64,
    title_host: &str,
    cpu: &std::collections::VecDeque<u8>,
    cpu_times: &std::collections::VecDeque<i64>,
    accent: egui::Color32,
) {
    let cpu_label = if let Some(&percent) = cpu.back() {
        crate::tr_format!("msg.8e1ab67c0982a0e1", percent = percent)
    } else {
        crate::i18n::text("msg.a40ebaf6c5aca323").to_owned()
    };
    let popup = ui.make_persistent_id(("ssh-cpu-graph-popup", tab_id));
    let is_open = ui.memory(|memory| memory.is_popup_open(popup));
    let hint = format!("{cpu_label}\n{}", crate::i18n::text("msg.e9bbb60ab31dc195"));

    let label_hit = ui
        .add(egui::Label::new(egui::RichText::new(&cpu_label).small()).sense(egui::Sense::click()))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&hint);

    let (rect, hit) = ui.allocate_exact_size(egui::vec2(68., 18.), egui::Sense::click());
    let hovered = hit.hovered() || label_hit.hovered();
    let painter = ui.painter();
    painter.rect_filled(rect, 3., egui::Color32::from_rgb(10, 14, 11));
    painter.rect_stroke(
        rect.shrink(0.5),
        3.,
        egui::Stroke::new(
            1_f32,
            if hovered || is_open {
                accent
            } else {
                egui::Color32::from_rgb(38, 56, 42)
            },
        ),
    );
    let graph = rect.shrink2(egui::vec2(3., 2.));
    if cpu.is_empty() {
        let mid_y = graph.bottom() - 1.5;
        painter.line_segment(
            [egui::pos2(graph.left(), mid_y), egui::pos2(graph.right(), mid_y)],
            egui::Stroke::new(1_f32, egui::Color32::from_rgb(48, 72, 54)),
        );
    } else {
        let bar_step = 2.5_f32;
        for (index, sample) in cpu.iter().enumerate() {
            let x = graph.right() - (cpu.len() - index - 1) as f32 * bar_step - 1.;
            if x < graph.left() {
                continue;
            }
            let bar_h = (f32::from(*sample) / 100. * graph.height()).max(2.0);
            let y = (graph.bottom() - bar_h).max(graph.top());
            let color = ssh_cpu_sample_color(*sample, accent);
            painter.line_segment(
                [egui::pos2(x, graph.bottom()), egui::pos2(x, y)],
                egui::Stroke::new(2_f32, color),
            );
        }
    }
    let hit = hit
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(hint);

    let toggle_clicked = hit.clicked() || label_hit.clicked();
    if toggle_clicked {
        ui.memory_mut(|memory| memory.toggle_popup(popup));
    }
    if !ui.memory(|memory| memory.is_popup_open(popup)) {
        return;
    }

    let screen = ui.ctx().screen_rect();
    let width = (screen.width() * 0.48)
        .clamp(280., 520.)
        .min((screen.width() - 12.).max(160.));
    let height = (screen.height() * 0.36)
        .clamp(190., 280.)
        .min((screen.height() - 12.).max(140.));
    let anchor_x = (rect.center().x - width * 0.5).clamp(
        screen.left() + 6.,
        (screen.right() - width - 6.).max(screen.left() + 6.),
    );
    let anchor_y = (rect.top() - height - 6.).max(screen.top() + 6.);

    let mut close = false;
    let area = egui::Area::new(popup)
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(anchor_x, anchor_y))
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            ui.set_height(height);
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width((width - 16.).max(120.));
                ui.horizontal(|ui| {
                    ui.strong(crate::i18n::text("msg.ddf006ebf5633246"));
                    if !title_host.is_empty() {
                        ui.label(egui::RichText::new(title_host).weak().small());
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui_widgets::sized_icon_button(
                            ui,
                            ui_widgets::Icon::Close,
                            crate::i18n::text("msg.a7a4033657e89fc9"),
                            false,
                            true,
                            22.,
                            0.,
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    ui.small(&cpu_label);
                    if !cpu.is_empty() {
                        let min = cpu.iter().copied().min().unwrap_or(0);
                        let max = cpu.iter().copied().max().unwrap_or(0);
                        let sum: u32 = cpu.iter().map(|&v| u32::from(v)).sum();
                        let avg = ((sum + (cpu.len() as u32) / 2) / cpu.len() as u32) as u8;
                        ui.small("·");
                        ui.label(
                            egui::RichText::new(crate::tr_format!(
                                "msg.b0aeb86b2b02cbef",
                                min = min,
                                avg = avg,
                                max = max
                            ))
                            .weak()
                            .small(),
                        );
                    }
                });
                ui.add_space(4.);

                let canvas_size = ui.available_size().max(egui::vec2(100., 80.));
                let (canvas_rect, chart_hit) =
                    ui.allocate_exact_size(canvas_size, egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(canvas_rect, 6., egui::Color32::from_rgb(10, 14, 11));
                painter.rect_stroke(
                    canvas_rect.shrink(0.5),
                    6.,
                    egui::Stroke::new(1_f32, egui::Color32::from_rgb(44, 64, 48)),
                );

                let plot = egui::Rect::from_min_max(
                    egui::pos2(canvas_rect.left() + 40., canvas_rect.top() + 10.),
                    egui::pos2(canvas_rect.right() - 12., canvas_rect.bottom() - 20.),
                );
                if plot.width() <= 10. || plot.height() <= 10. {
                    return;
                }

                let grid_color = egui::Color32::from_rgb(28, 42, 32);
                let axis_color = egui::Color32::from_rgb(76, 102, 82);
                let label_color = egui::Color32::from_gray(175);

                for percent in [0u8, 25, 50, 75, 100] {
                    let y = plot.bottom() - (f32::from(percent) / 100.) * plot.height();
                    if percent > 0 {
                        painter.line_segment(
                            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
                            egui::Stroke::new(1_f32, grid_color),
                        );
                    }
                    painter.text(
                        egui::pos2(plot.left() - 6., y),
                        egui::Align2::RIGHT_CENTER,
                        format!("{percent}%"),
                        egui::FontId::monospace(10.),
                        label_color,
                    );
                }

                for (threshold, color) in [
                    (60., egui::Color32::from_rgb(240, 196, 72).gamma_multiply(0.22)),
                    (85., egui::Color32::from_rgb(240, 96, 96).gamma_multiply(0.24)),
                ] {
                    let y = plot.bottom() - (threshold / 100.) * plot.height();
                    painter.line_segment(
                        [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
                        egui::Stroke::new(1_f32, color),
                    );
                }

                painter.line_segment(
                    [plot.left_top(), plot.left_bottom()],
                    egui::Stroke::new(1_f32, axis_color),
                );
                painter.line_segment(
                    [plot.left_bottom(), plot.right_bottom()],
                    egui::Stroke::new(1_f32, axis_color),
                );

                if cpu.is_empty() {
                    painter.text(
                        plot.center(),
                        egui::Align2::CENTER_CENTER,
                        crate::i18n::text("msg.76848548e29c0ad0"),
                        egui::FontId::proportional(12.),
                        label_color,
                    );
                    return;
                }

                let len = cpu.len();
                let divisions = (len.saturating_sub(1)).clamp(1, 5);
                for d in 0..=divisions {
                    let frac = if divisions == 0 {
                        1.0
                    } else {
                        d as f32 / divisions as f32
                    };
                    let x = plot.left() + frac * plot.width();
                    if d > 0 && d < divisions {
                        painter.line_segment(
                            [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
                            egui::Stroke::new(1_f32, grid_color.gamma_multiply(0.8)),
                        );
                    }
                    let sample_index = if len <= 1 {
                        0
                    } else {
                        ((len - 1) as f32 * frac).round() as usize
                    };
                    let time_label =
                        format_ssh_cpu_time(cpu_times.get(sample_index).copied(), sample_index);
                    let (text_x, align) = if x > plot.right() - 24. {
                        (plot.right(), egui::Align2::RIGHT_TOP)
                    } else if x < plot.left() + 24. {
                        (plot.left(), egui::Align2::LEFT_TOP)
                    } else {
                        (x, egui::Align2::CENTER_TOP)
                    };
                    painter.text(
                        egui::pos2(text_x, plot.bottom() + 4.),
                        align,
                        time_label,
                        egui::FontId::monospace(9.5),
                        label_color,
                    );
                }

                let mut points = Vec::with_capacity(len);
                for (index, &sample) in cpu.iter().enumerate() {
                    let x = if len == 1 {
                        plot.right() - 8.
                    } else {
                        plot.left() + (index as f32 / (len - 1) as f32) * plot.width()
                    };
                    let y = (plot.bottom()
                        - (f32::from(sample.min(100)) / 100.) * plot.height())
                    .clamp(plot.top(), plot.bottom());
                    points.push((egui::pos2(x, y), sample, index));
                }

                let data_painter = painter.with_clip_rect(plot.expand(3.));
                let fill_step = if len > 1 {
                    (plot.width() / (len - 1) as f32).clamp(2., 10.)
                } else {
                    8.
                };
                for &(pos, sample, _) in &points {
                    let color = ssh_cpu_sample_color(sample, accent);
                    data_painter.line_segment(
                        [egui::pos2(pos.x, plot.bottom()), pos],
                        egui::Stroke::new(fill_step * 0.65, color.gamma_multiply(0.16)),
                    );
                }
                for pair in points.windows(2) {
                    let (p0, s0, _) = pair[0];
                    let (p1, s1, _) = pair[1];
                    let seg_color = ssh_cpu_sample_color(s0.max(s1), accent);
                    data_painter.line_segment(
                        [p0, p1],
                        egui::Stroke::new(4.5_f32, seg_color.gamma_multiply(0.20)),
                    );
                    data_painter.line_segment([p0, p1], egui::Stroke::new(2.0_f32, seg_color));
                }
                for &(pos, sample, _) in &points {
                    data_painter.circle_filled(pos, 2.5, ssh_cpu_sample_color(sample, accent));
                }

                if let Some(hover) = chart_hit.hover_pos() {
                    if plot.expand(6.).contains(hover) {
                        if let Some(&(pos, sample, index)) = points.iter().min_by(|a, b| {
                            (a.0.x - hover.x).abs().total_cmp(&(b.0.x - hover.x).abs())
                        }) {
                            let color = ssh_cpu_sample_color(sample, accent);
                            data_painter.line_segment(
                                [egui::pos2(pos.x, plot.top()), egui::pos2(pos.x, plot.bottom())],
                                egui::Stroke::new(1_f32, egui::Color32::from_gray(140)),
                            );
                            data_painter.circle_stroke(
                                pos,
                                4.5,
                                egui::Stroke::new(1.5_f32, egui::Color32::WHITE),
                            );
                            let badge = format!(
                                "{sample}% · {}",
                                format_ssh_cpu_time(cpu_times.get(index).copied(), index)
                            );
                            let font = egui::FontId::monospace(10.5);
                            let galley = painter.layout_no_wrap(badge, font, color);
                            let pad = egui::vec2(6., 3.);
                            let box_size = galley.size() + pad * 2.;
                            let bx = (pos.x + 8.).min(plot.right() - box_size.x - 2.).max(plot.left() + 2.);
                            let by = (pos.y - box_size.y - 6.)
                                .max(plot.top() + 2.)
                                .min(plot.bottom() - box_size.y - 2.);
                            let box_rect = egui::Rect::from_min_size(egui::pos2(bx, by), box_size);
                            painter.rect_filled(box_rect, 4., egui::Color32::from_rgb(18, 24, 20));
                            painter.rect_stroke(
                                box_rect,
                                4.,
                                egui::Stroke::new(1_f32, color.gamma_multiply(0.8)),
                            );
                            painter.galley(box_rect.min + pad, galley, color);
                        }
                    }
                }
            });
        });

    close |= !toggle_clicked && hit.clicked_elsewhere() && label_hit.clicked_elsewhere() && area.response.clicked_elsewhere();
    close |= ui.input(|input| input.key_pressed(egui::Key::Escape));
    if close {
        ui.memory_mut(|memory| memory.close_popup());
    }
}

fn ssh_uptime_label(seconds: u64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    const YEAR: u64 = 365 * DAY;
    match seconds {
        YEAR.. => crate::tr_format!("msg.f63fa567aaec7922", years = seconds / YEAR),
        DAY.. => crate::tr_format!("msg.cfcc0404ac219232", days = seconds / DAY),
        HOUR.. => crate::tr_format!("msg.6a6b0689e716febb", hours = seconds / HOUR),
        _ => crate::tr_format!("msg.1530cf04320e157f", minutes = seconds / MINUTE),
    }
}

pub(crate) struct SshStatusBarData<'a> {
    pub(crate) tab_id: u64,
    pub(crate) jump: &'a str,
    pub(crate) resolved_ip: Option<&'a str>,
    pub(crate) path: Option<&'a str>,
    pub(crate) title_host: &'a str,
    pub(crate) cpu: &'a std::collections::VecDeque<u8>,
    pub(crate) cpu_times: &'a std::collections::VecDeque<i64>,
    pub(crate) load: Option<f32>,
    pub(crate) memory: Option<u8>,
    pub(crate) disk: Option<u8>,
    pub(crate) uptime: Option<u64>,
    pub(crate) accent: egui::Color32,
    pub(crate) monitoring_enabled: bool,
}

pub(crate) fn show_ssh_status_bar_contents(
    ui: &mut egui::Ui,
    data: &SshStatusBarData<'_>,
) -> Option<bool> {
    let mut toggled = None;
    ui.spacing_mut().item_spacing.x = 5.0;
    ui.spacing_mut().icon_spacing = 4.0;
    ui.horizontal_wrapped(|ui| {
        let mut has_prev = false;
        let sep = |ui: &mut egui::Ui, has_prev: &mut bool| {
            if *has_prev {
                ui.small("·");
            }
            *has_prev = true;
        };
        if !data.jump.trim().is_empty() {
            sep(ui, &mut has_prev);
            let jump_trimmed = data.jump.trim();
            let jump_text = format!("via {jump_trimmed}");
            copyable_small(ui, &jump_text, jump_trimmed);
        }
        if let Some(ip) = data.resolved_ip {
            sep(ui, &mut has_prev);
            let label = crate::tr_format!("msg.a6c7c6d26199fdc3", ip = ip);
            copyable_small(ui, &label, ip);
        }
        if let Some(path) = data.path {
            sep(ui, &mut has_prev);
            copyable_small(ui, path, path);
        }
        sep(ui, &mut has_prev);
        let mut monitoring_checked = data.monitoring_enabled;
        let checkbox = ui
            .checkbox(
                &mut monitoring_checked,
                egui::RichText::new(crate::i18n::text("msg.863e17f201cf1c59")).small(),
            )
            .on_hover_text(crate::i18n::text("msg.8f3d7841ee39725a"));
        if checkbox.changed() {
            toggled = Some(monitoring_checked);
        }
        if data.monitoring_enabled {
            ui.small("·");
            show_ssh_cpu_indicator(
                ui,
                data.tab_id,
                data.title_host,
                data.cpu,
                data.cpu_times,
                data.accent,
            );
            if let Some(load) = data.load {
                ui.small("·");
                let load_str = format!("{load:.2}");
                let label = crate::tr_format!("msg.0a288c8ae9bc935e", load = load_str);
                copyable_small(ui, &label, &label);
            }
            if let Some(percent) = data.memory {
                ui.small("·");
                let text = crate::tr_format!("msg.ae0af2edf43051f4", percent = percent);
                copyable_small(ui, &text, &text);
            }
            if let Some(percent) = data.disk {
                ui.small("·");
                let text = crate::tr_format!("msg.d15f01bdd890e0e6", percent = percent);
                copyable_small(ui, &text, &text);
            }
            if let Some(seconds) = data.uptime {
                ui.small("·");
                let uptime = ssh_uptime_label(seconds);
                copyable_small(ui, &uptime, &uptime);
            }
        } else {
            let popup = ui.make_persistent_id(("ssh-cpu-graph-popup", data.tab_id));
            ui.memory_mut(|memory| {
                if memory.is_popup_open(popup) {
                    memory.close_popup();
                }
            });
        }
    });
    toggled
}



fn desktop_options(viewport: egui::ViewportBuilder) -> eframe::NativeOptions {
    desktop_options_with_graphics(viewport, theme::GraphicsMode::LowPower)
}

#[cfg(windows)]
fn block_on_wgpu_future<F: std::future::Future>(future: F) -> F::Output {
    struct Signal(std::sync::Mutex<bool>, std::sync::Condvar);
    impl std::task::Wake for Signal {
        fn wake(self: std::sync::Arc<Self>) {
            self.wake_by_ref();
        }
        fn wake_by_ref(self: &std::sync::Arc<Self>) {
            if let Ok(mut notified) = self.0.lock() {
                *notified = true;
                self.1.notify_all();
            }
        }
    }
    let signal = std::sync::Arc::new(Signal(
        std::sync::Mutex::new(false),
        std::sync::Condvar::new(),
    ));
    let waker = std::task::Waker::from(signal.clone());
    let mut cx = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        if let Ok(mut notified) = signal.0.lock() {
            while !*notified {
                notified = match signal.1.wait(notified) {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
            *notified = false;
        }
    }
}

#[cfg(windows)]
fn create_warp_wgpu_setup(
    wgpu_options: &eframe::egui_wgpu::WgpuConfiguration,
) -> Option<eframe::WgpuSetup> {
    let instance = std::sync::Arc::new(eframe::wgpu::Instance::new(
        eframe::wgpu::InstanceDescriptor {
            backends: eframe::wgpu::Backends::DX12,
            ..Default::default()
        },
    ));
    let adapter = block_on_wgpu_future(instance.request_adapter(
        &eframe::wgpu::RequestAdapterOptions {
            power_preference: eframe::wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        },
    ))?;
    if adapter.get_info().device_type != eframe::wgpu::DeviceType::Cpu {
        return None;
    }
    let descriptor = (*wgpu_options.device_descriptor)(&adapter);
    let (device, queue) = block_on_wgpu_future(adapter.request_device(&descriptor, None)).ok()?;
    Some(eframe::WgpuSetup::Existing {
        instance,
        adapter: std::sync::Arc::new(adapter),
        device: std::sync::Arc::new(device),
        queue: std::sync::Arc::new(queue),
    })
}

fn desktop_options_with_graphics(
    viewport: egui::ViewportBuilder,
    graphics_mode: theme::GraphicsMode,
) -> eframe::NativeOptions {
    #[cfg(windows)]
    {
        if std::env::var_os("BATAT_RENDERER").as_deref() == Some(std::ffi::OsStr::new("glow")) {
            return eframe::NativeOptions {
                viewport,
                renderer: eframe::Renderer::Glow,
                hardware_acceleration: if graphics_mode == theme::GraphicsMode::Software {
                    eframe::HardwareAcceleration::Off
                } else {
                    eframe::HardwareAcceleration::Preferred
                },
                ..Default::default()
            };
        }
        if graphics_mode == theme::GraphicsMode::Software {
            let wgpu_options = eframe::egui_wgpu::WgpuConfiguration {
                supported_backends: eframe::wgpu::Backends::DX12,
                power_preference: eframe::wgpu::PowerPreference::LowPower,
                desired_maximum_frame_latency: Some(1),
                ..Default::default()
            };
            if let Some(wgpu_setup) = create_warp_wgpu_setup(&wgpu_options) {
                return eframe::NativeOptions {
                    viewport,
                    renderer: eframe::Renderer::Wgpu,
                    hardware_acceleration: eframe::HardwareAcceleration::Off,
                    wgpu_options,
                    wgpu_setup,
                    ..Default::default()
                };
            }
            return eframe::NativeOptions {
                viewport,
                renderer: eframe::Renderer::Glow,
                hardware_acceleration: eframe::HardwareAcceleration::Off,
                ..Default::default()
            };
        }
        let power_preference = match graphics_mode {
            theme::GraphicsMode::HighPerformance => eframe::wgpu::PowerPreference::HighPerformance,
            theme::GraphicsMode::LowPower | theme::GraphicsMode::Software => {
                eframe::wgpu::PowerPreference::LowPower
            }
        };
        return eframe::NativeOptions {
            viewport,
            renderer: eframe::Renderer::Wgpu,
            wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
                supported_backends: eframe::wgpu::Backends::DX12,
                power_preference,
                desired_maximum_frame_latency: Some(1),
                ..Default::default()
            },
            wgpu_setup: eframe::WgpuSetup::CreateNew,
            ..Default::default()
        };
    }
    #[cfg(not(windows))]
    eframe::NativeOptions {
        viewport,
        hardware_acceleration: if graphics_mode == theme::GraphicsMode::Software {
            eframe::HardwareAcceleration::Off
        } else {
            eframe::HardwareAcceleration::Preferred
        },
        ..Default::default()
    }
}

fn format_ctl_list_tabs_text(tabs: &[runtime_ctl::CtlTabInfo]) -> String {
    let mut out = String::new();
    for tab in tabs {
        let marker = if tab.active { "*" } else { " " };
        out.push_str(&format!("{marker}\t{}\t{}\n", tab.id, tab.title));
    }
    out
}

fn execute_ctl_command(command: runtime_ctl::CtlCommand) -> i32 {
    use std::io::Write;
    let plain_list_tabs = matches!(command, runtime_ctl::CtlCommand::ListTabs { json: false });
    match runtime_ctl::send_ctl_request(command, std::time::Duration::from_secs(5)) {
        Ok(resp) => {
            if plain_list_tabs && resp.ok {
                if let Some(tabs) = &resp.tabs {
                    let _ = write!(std::io::stdout().lock(), "{}", format_ctl_list_tabs_text(tabs));
                }
            } else if let Ok(json) = serde_json::to_string_pretty(&resp) {
                let _ = writeln!(std::io::stdout().lock(), "{json}");
            }
            resp.exit_code
        }
        Err(err) => {
            let _ = writeln!(std::io::stderr().lock(), "QUASAR ctl: {err:#}");
            runtime_ctl::exit_code_for_error(&err)
        }
    }
}

fn main() -> eframe::Result<()> {
    register_runtime_hooks();
    let policy = enterprise_policy::init();
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    #[cfg(windows)]
    if first.as_deref() == Some(std::ffi::OsStr::new(vault::HARDWARE_HELPER_ARG)) {
        std::process::exit(vault::run_hardware_helper());
    }
    i18n::initialize_child(None);
    if first.as_deref() == Some(std::ffi::OsStr::new("--ssh-known-hosts")) {
        let result = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("Missing host-key projection"))
            .and_then(|path| ssh_session_info::print_known_hosts(std::path::Path::new(&path)));
        if result.is_err() {
            std::process::exit(1);
        }
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--webview")) {
        if !policy.allows_child_arg("--webview") {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr().lock(),
                "QUASAR: embedded browser is disabled by organization policy"
            );
            std::process::exit(1);
        }
        i18n::initialize_child(std::env::var("QZARTEC_UI_LANGUAGE").ok().as_deref());
        let result = browser::read_url().and_then(|url| browser::run(&url));
        if let Err(error) = result {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "QUASAR: {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if first.as_deref() == Some(std::ffi::OsStr::new(network_embedded::LINUX_HELPER_ARG)) {
        if !policy.allows_child_arg(network_embedded::LINUX_HELPER_ARG) {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr().lock(),
                "QUASAR: online maps helper is disabled by organization policy"
            );
            std::process::exit(1);
        }
        i18n::initialize_child(std::env::var("QZARTEC_UI_LANGUAGE").ok().as_deref());
        if let Err(error) = network_embedded::run_linux_helper() {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "QUASAR: {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if first.as_deref() == Some(std::ffi::OsStr::new(tray::LINUX_HELPER_ARG)) {
        i18n::initialize_child(std::env::var("QZARTEC_UI_LANGUAGE").ok().as_deref());
        if let Err(error) = tray::run_linux_helper() {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "QUASAR: {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    #[cfg(all(windows, not(test)))]
    if first.as_deref() == Some(std::ffi::OsStr::new("--vault-clipboard-qa")) {
        let report = args
            .next()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("vault-clipboard-qa.json"));
        if let Err(error) = vault::run_clipboard_probe(&report) {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "QUASAR: {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--network-proxy-stdio")) {
        if let Err(error) = network_proxy::run_from_args() {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "QUASAR: {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--ssh-proxy-stdio")) {
        let result = args
            .next()
            .and_then(|token| token.into_string().ok())
            .filter(|_| args.next().is_none())
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.8503d4ce618ae785")))
            .and_then(|token| ssh_proxy::run_stdio(&token));
        if let Err(error) = result {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "QUASAR: {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let startup = match startup::Startup::parse(std::env::args_os().skip(1)) {
        Ok(startup) => startup,
        Err(error) => {
            use std::io::Write;
            let _ = writeln!(std::io::stderr().lock(), "QUASAR: {error:#}");
            std::process::exit(2);
        }
    };
    let _temporary_data = match storage::initialize(startup.portable, startup.temporary) {
        Ok(temporary) => temporary,
        Err(error) => return storage_ui::recovery(error),
    };
    if let Some(ctl_command) = startup.ctl {
        std::process::exit(execute_ctl_command(ctl_command));
    }
    let language_error = i18n::initialize()
        .err()
        .map(|error| i18n::phrase("msg.ff670e0561c59be6", &[("error", format!("{error:#}"))]));
    let mailbox = match instance::connect(startup.action.as_ref(), startup.new_window) {
        Ok(instance::Launch::Forwarded) => return Ok(()),
        Ok(instance::Launch::Owner(mailbox)) => Some(mailbox),
        Ok(instance::Launch::Separate) | Err(_) => None,
    };
    let root_state = root_window::State::load();
    let graphics_mode = theme::load_startup_graphics_mode();
    let options = desktop_options_with_graphics(
        root_state.viewport()
            .with_app_id(LINUX_APP_ID)
            .with_decorations(false)
            .with_icon(window_icon()),
        graphics_mode,
    );
    #[cfg(windows)]
    let options = eframe::NativeOptions {
        window_builder: Some(Box::new(move |builder| root_state.restore_windows(builder))),
        ..options
    };
    #[cfg(target_os = "linux")]
    let options = eframe::NativeOptions {
        window_builder: Some(Box::new(move |builder| root_state.restore_linux_x11(builder))),
        ..options
    };
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    let update_on_exit = app_update::InstallOnExit::default();
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    let update_exit_ticket = update_on_exit.clone();
    let result = eframe::run_native(
        "QUASAR",
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc);
            app.root_window_state = root_state;
            app.root_window_fit = root_state.startup_fit();
            #[cfg(windows)]
            ui_dialogs::install_main_window_hit_test();
            #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
            {
                let is_downgrade = matches!(startup.action, Some(startup::Action::Downgrade));
                if policy.allow_auto_update && (!startup.temporary || is_downgrade) {
                    app.app_update.start(
                        &cc.egui_ctx,
                        startup.portable,
                        update_exit_ticket,
                        is_downgrade,
                    );
                }
            }
            if policy.load_error.is_some() {
                let notice = crate::i18n::text("msg.bca5bac5fd75d7fe").to_owned();
                app.message_log.push(notice.clone());
                if app.error.is_empty() {
                    app.error = notice;
                }
            }
            if let Some(error) = language_error {
                app.message_log.push(error.clone());
                if app.error.is_empty() {
                    app.error = error;
                }
            }
            app.instance_mailbox = mailbox;
            if let Some(mailbox) = app.instance_mailbox.as_mut() {
                if let Some(server) = app.ctl_server.as_ref() {
                    mailbox.set_ctl_directory(server.dir().to_path_buf());
                }
                mailbox.watch(cc.egui_ctx.clone());
            }
            app.storage_settings.portable_override = startup.portable;
            if let Some(action) = startup.action {
                app.run_startup_action(&cc.egui_ctx, action);
            }
            Ok(Box::new(app))
        }),
    );
    i18n::shutdown();
    let cleanup = browser::wait_for_cleanup(std::time::Duration::from_secs(20));
    #[cfg(windows)]
    if let Err(error) = &result {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR};
        let message: Vec<_> = error
            .to_string()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let title: Vec<_> = "QUASAR".encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                MB_ICONERROR,
            );
        }
    }
    #[cfg(target_os = "linux")]
    if let Err(error) = &result {
        let message = error.to_string();
        let shown = std::process::Command::new("zenity")
            .args(["--error", "--title=QUASAR", "--no-markup", "--text", &message])
            .status()
            .is_ok_and(|s| s.success());
        if !shown {
            let _ = std::process::Command::new("kdialog")
                .args(["--title", "QUASAR", "--error", &message])
                .status();
        }
    }
    result?;
    cleanup.map_err(|error| eframe::Error::AppCreation(error.into()))?;
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    update_on_exit.launch();
    Ok(())
}

struct TerminalInput {
    index: usize,
    focus_id: egui::Id,
    events: Vec<egui::Event>,
    selection: Option<String>,
    submitted_line: Option<terminal_compat::LineSubmission>,
}



#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
enum ClosePreference {
    Tray,
    Exit,
}

struct ProfileMoveOffer {
    previous: Session,
    destination: Session,
    password: zeroize::Zeroizing<String>,
    waiting: Option<std::sync::mpsc::Receiver<anyhow::Result<bool>>>,
}

struct SshPasswordCreateDialog {
    tab_id: u64,
    profile: Session,
    hint: String,
    password: zeroize::Zeroizing<String>,
    focus_hint: bool,
    focus_password: bool,
    editing_key: Option<String>,
    cursor_pos: Option<egui::Pos2>,
    overwrite_confirm: Option<String>,
}

struct SshPasswordDeleteDialog {
    key: String,
    hint: String,
}

struct PendingSshPasswordInsert {
    tab_id: u64,
    key: String,
    cursor_pos: Option<egui::Pos2>,
    pending_enter: bool,
    created_at: std::time::Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProdCloseTarget {
    Terminal(u64),
    Rdp(u64),
}

#[derive(Clone)]
enum ClosedWorkspaceTab {
    Terminal(workspace_tabs::Tab),
    Rdp(rdp_transport::Profile),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TriggerActionKind {
    Notify,
    HighlightTab,
    RunCommand,
}

struct OutputTriggerDraft {
    id: String,
    pattern: String,
    cooldown_ms: u64,
    action_kind: TriggerActionKind,
    notify_title: String,
    notify_message: String,
    highlight_rgb: [u8; 3],
    run_command: String,
    enabled: bool,
    editing_internal_id: Option<u64>,
    editing_rule_revision: Option<u64>,
    error: String,
}

impl Default for OutputTriggerDraft {
    fn default() -> Self {
        Self {
            id: String::new(),
            pattern: String::new(),
            cooldown_ms: 1000,
            action_kind: TriggerActionKind::Notify,
            notify_title: String::new(),
            notify_message: String::new(),
            highlight_rgb: [245, 166, 35],
            run_command: String::new(),
            enabled: true,
            editing_internal_id: None,
            editing_rule_revision: None,
            error: String::new(),
        }
    }
}

enum PendingTriggerEnable {
    ToggleExisting {
        internal_id: u64,
        display_id: String,
    },
    SaveDraft {
        spec: output_triggers::TriggerRuleSpec,
        editing_internal_id: Option<u64>,
        editing_rule_revision: Option<u64>,
    },
}

enum HostToolsRequestKind {
    DetectManager,
    Tab(host_tools::HostToolTab),
    ServiceLogs(String),
    Mutation,
}

struct PendingAutoReconnect {
    profile: Session,
    snapshot: ssh_reconnect::GraceSnapshot,
    saved_forwards: Vec<ssh_port_forward::PortForwardRule>,
    next_attempt_at: std::time::Instant,
}

struct PostReconnectRestore {
    snapshot: ssh_reconnect::GraceSnapshot,
    forwards: Vec<ssh_port_forward::PortForwardRule>,
}

enum AsciicastIoResult {
    Exported {
        path: std::path::PathBuf,
        cast_text: String,
        player: asciicast::AsciicastPlayer,
    },
    Loaded {
        cast_text: String,
        player: asciicast::AsciicastPlayer,
    },
    Saved {
        path: std::path::PathBuf,
    },
    Failed(String),
}

enum HighlightRulesIoResult {
    Exported,
    Imported(terminal_highlight::HighlightConfig),
    Failed(String),
}

fn ssh_tab_ready_for_write(tab: &Terminal) -> bool {
    !tab.ended
        && !tab.compatibility.line_mode
        && !tab.show_ssh_connect_screen()
        && (tab.ssh_active_method.is_openssh() || tab.ssh_authenticated())
}

struct App {
    file_picker_broker: Option<file_picker_broker::Broker>,
    ai: ai_assistant::Manager,
    tray: Option<tray::Tray>,
    instance_mailbox: Option<instance::Mailbox>,
    peer_sync: Option<instance::PeerSync>,
    connection_links: std::collections::VecDeque<Session>,
    proxy_pending_profiles: std::collections::VecDeque<(u64, Session)>,
    vault_pending_ssh: std::collections::VecDeque<(u64, Session)>,
    vault_pending_reconnect: std::collections::VecDeque<(u64, u64, Session)>,
    x11_pending_profiles: std::collections::VecDeque<Session>,
    restoration_vault_epoch: Option<u64>,
    ssh_auto_route_cache: std::collections::HashMap<String, ssh_options::ConnectMethod>,
    sessions: Vec<Session>,
    connection_order: connection_tree::Order,
    connection_selection: connection_tree::Selection,
    saved_list_transfer: connection_list_transfer_ui::Manager,
    saved_ssh_queue: std::collections::VecDeque<Session>,
    saved_launch_queue: std::collections::VecDeque<(saved_connections::Entry, bool, u64)>,
    catalog: session_catalog::Manager,
    shared: shared_sessions::Manager,
    shortcuts: session_shortcut::Manager,
    workspace_tabs: workspace_tabs::Manager,
    restoring_tabs: Option<workspace_tabs::Restoration>,
    ssh_view_zoom: ssh_view_zoom::Store,
    ssh_explorer_rect: Option<egui::Rect>,
    ssh_ai_panel_rect: Option<egui::Rect>,
    renaming_tab: Option<(u64, String, bool)>,
    tabs: Vec<Terminal>,
    closing_terminal_logs: Vec<terminal_log::Log>,
    selected: usize,
    pending_close: Option<u64>,
    pending_close_queue: std::collections::VecDeque<u64>,
    skip_tab_close_confirmation: bool,
    confirm_application_exit: bool,
    root_window_state: root_window::State,
    root_window_fit: root_window::StartupFit,
    hide_to_tray_pending: bool,
    remember_application_close: bool,
    close_preference: Option<ClosePreference>,
    close_preference_snapshot: storage::JsonSnapshot,
    winrm: winrm::Dialog,
    approved_exit_generation: Option<u64>,
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    app_update: app_update::Update,
    tabs_scroll: f32,
    sessions_visible: bool,
    ssh_explorer_visible: std::collections::HashMap<u64, bool>,
    split_tabs: Option<[u64; 2]>,
    split_layout: SplitLayout,
    detached_tabs: std::collections::HashSet<u64>,
    detached_rdp_tabs: std::collections::HashSet<u64>,
    highlight_config: terminal_highlight::HighlightConfig,
    highlight_editor_open: bool,
    highlight_editor_state: terminal_highlight::RulesEditorState,
    draft: Session,
    draft_error: String,
    draft_password: zeroize::Zeroizing<String>,
    draft_password_changed: bool,
    draft_certificate_file: Option<std::path::PathBuf>,
    draft_certificate_import: Option<std::sync::mpsc::Receiver<anyhow::Result<String>>>,
    connect_after_certificate_import: bool,
    draft_connection_test: Option<(
        String,
        u16,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        std::sync::mpsc::Receiver<std::result::Result<(), String>>,
    )>,
    draft_certificate_unlock: Option<u64>,
    profile_picker: Option<(
        file_picker_broker::Ticket,
        SshProfileFile,
        ui_dialogs::OwnerIdentity,
        Option<usize>,
    )>,
    ssh_preflights: Vec<(
        String,
        String,
        std::sync::mpsc::Receiver<anyhow::Result<Session>>,
    )>,
    pending_ssh_focus: Option<u64>,
    ssh_password_create: Option<SshPasswordCreateDialog>,
    ssh_password_delete: Option<SshPasswordDeleteDialog>,
    pending_ssh_password_insert: Option<PendingSshPasswordInsert>,
    ssh_reachability: ssh_reachability::Monitor,
    file_manager_opened: std::collections::HashSet<u64>,
    pending_saved_remove: Option<Session>,
    profile_move_offers: std::collections::VecDeque<ProfileMoveOffer>,
    pending_other_remove: Option<saved_connections::Entry>,
    editing_session: Option<usize>,
    dialog: bool,
    error: String,
    message_log: message_log::MessageLog,
    connection_error_log: connection_error_log::Journal,
    filter: String,
    connection_search: bool,
    broadcast: bool,
    macros: macros::Manager,
    recorder: Option<input_record::Recorder>,
    last_macro_target: Option<macros::Target>,
    macro_prompt: Option<(u64, u64, std::time::Instant)>,
    files: files::Manager,
    ftp: ftp_ui::Manager,
    network_shares: network_shares::Manager,
    s3: s3_browser::Browser,
    wake: wake_on_lan::Manager,
    sockets: socket_view::Manager,
    scanner: network_scan::Manager,
    diagnostics: network_diagnostics::Manager,
    command_palette: command_palette::Palette,
    calculator: calculator::Calculator,
    images: image_viewer::Viewer,
    editor: text_editor::Editor,
    key_generator: key_generator::Manager,
    ssh_agent: ssh_agent::Manager,
    ssh_agent_tab: Option<u64>,
    scheduler: scheduler::Manager,
    appearance: theme::Appearance,
    network_proxy: network_proxy::Manager,
    storage_settings: storage_ui::Settings,
    protocol_settings: protocol_registration::Settings,
    x11_settings: x11::Settings,
    terminal_fonts: terminal_fonts::Manager,
    terminal_bell: terminal_bell::Bell,
    screensaver: screensaver::ScreenSaver,
    vault: vault::Manager,
    vnc: vnc::Manager,
    rdp: rdp::Manager,
    active_rdp_tab: Option<u64>,
    ports: ports::Manager,
    ports_last_pending_reconnect: Option<u64>,
    servers: servers::Manager,
    browser_processes: launchers::Manager,
    pending_paste: Option<paste_guard::PendingPaste>,
    pending_paste_target: Option<u64>,
    pending_paste_viewport: Option<egui::ViewportId>,
    pending_link_confirm: Option<(
        u64,
        egui::ViewportId,
        terminal_links::DetectedLink,
        terminal_links::LinkAction,
    )>,
    pending_prod_close: Option<Vec<ProdCloseTarget>>,
    pending_broadcast_prod_confirm: bool,
    broadcast_include_prod: bool,
    closed_tabs: std::collections::VecDeque<ClosedWorkspaceTab>,
    wave_launcher: workspace_tabs::WaveLauncher,
    wave_sessions: std::collections::HashMap<u64, terminal::Reconnect>,
    workspace_sets_open: bool,
    workspace_sets_focus_name: bool,
    workspace_sets: Vec<workspace_tabs::WorkspaceSet>,
    workspace_sets_stamp: workspace_tabs::WorkspaceSetsStamp,
    workspace_sets_corrupt_error: Option<String>,
    workspace_sets_worker: workspace_tabs::WorkspaceSetsAsyncWorker,
    workspace_sets_include_layout: bool,
    workspace_set_name: String,
    workspace_sets_error: String,
    workspace_set_pending_delete: Option<String>,
    workspace_set_pending_save: Option<workspace_tabs::WorkspaceSet>,
    workspace_set_collision: Option<(workspace_tabs::WorkspaceSet, String, String)>,
    workspace_set_conflict: Option<(Option<workspace_tabs::WorkspaceSet>, Option<String>, String)>,
    run_on_hosts_vault_prompted_epoch: Option<u64>,
    deploy_vault_prompted_epoch: Option<u64>,
    run_on_hosts_reported_deny: Option<String>,
    deploy_reported_deny: Option<String>,
    run_on_hosts: run_on_hosts_ui::Manager,
    known_hosts: known_hosts_ui::Manager,
    terminal_export_picker: Option<(file_picker_broker::Ticket, u64, terminal_export::ExportKind)>,
    zmodem_picker: Option<(file_picker_broker::Ticket, u64, zmodem::ZmodemDirection)>,
    highlight_rules_picker: Option<(file_picker_broker::Ticket, ui_dialogs::OwnerIdentity, bool)>,
    ctl_server: Option<runtime_ctl::CtlServer>,
    snippets_controller: saved_snippets::SnippetStoreController,
    snippets_ui: saved_snippets::SnippetLibraryUi,
    snippets_visible: bool,
    host_tools_state: host_tools::HostToolsPanelState,
    host_tools_next_req_id: u64,
    host_tools_pending_req: Option<(u64, u64, u64, HostToolsRequestKind)>,
    monitoring_leases: remote_monitor::MonitoringLeases,
    monitoring_lease_tabs: std::collections::HashMap<u64, (String, u16, String)>,
    streamer_mode: streamer_mode::StreamerModeConfig,
    #[allow(dead_code)]
    network_watcher: Option<network_watch::NetworkWatcher>,
    network_watch_rx: Option<std::sync::mpsc::Receiver<()>>,
    network_change_count: u64,
    summon_hotkey: Option<tray::SummonHotkey>,
    process_is_elevated: bool,
    tunnels: tunnel::Manager,
    multi_split: Option<workspace_tabs::MultiSplit>,
    split_resize_throttle: workspace_tabs::SplitResizeThrottle,
    broadcast_groups: workspace_tabs::BroadcastGroups,
    diagnostic_export_status: Option<String>,
    diagnostic_export_pick_requested: bool,
    diagnostic_export_picker: Option<(file_picker_broker::Ticket, ui_dialogs::OwnerIdentity)>,
    diagnostic_export_rx: Option<std::sync::mpsc::Receiver<std::result::Result<std::path::PathBuf, String>>>,
    diagnostic_recent_messages: std::collections::VecDeque<String>,
    ppk_import_state: ssh_dialog::PpkImportState,
    port_forwards_state: ssh_port_forward::PortForwardsPanelState,
    asciicast_player_visible: bool,
    asciicast_player: Option<asciicast::AsciicastPlayer>,
    asciicast_player_parser: Option<vt100::Parser>,
    asciicast_player_last_time: Option<f64>,
    asciicast_export_status: Option<String>,
    asciicast_last_cast_text: Option<String>,
    asciicast_picker: Option<(file_picker_broker::Ticket, ui_dialogs::OwnerIdentity, bool)>,
    asciicast_io_rx: Option<std::sync::mpsc::Receiver<AsciicastIoResult>>,
    summon_hotkey_visible: bool,
    summon_hotkey_draft: tray::SummonHotkey,
    summon_hotkey_error: String,
    command_history: terminal_completion::CommandHistory,
    command_history_load_rx: Option<std::sync::mpsc::Receiver<terminal_completion::CommandHistory>>,
    wsl_distros: Vec<String>,
    wsl_distros_rx: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    evicted_inline_image_ids: Vec<u64>,
    output_triggers_manager: output_triggers::OutputTriggerManager,
    output_triggers_visible: bool,
    output_trigger_draft: OutputTriggerDraft,
    output_trigger_pending_delete: Option<(u64, String)>,
    output_trigger_pending_enable: Option<PendingTriggerEnable>,
    tab_trigger_highlights: std::collections::HashMap<u64, [u8; 3]>,
    pending_clipboard_intake: Option<(
        u64,
        egui::ViewportId,
        bool,
        bool,
        terminal_intake::PendingClipboardIntake,
    )>,
    pending_local_png_saves: Vec<(
        u64,
        bool,
        std::sync::mpsc::Receiver<anyhow::Result<std::path::PathBuf>>,
    )>,
    last_appearance_highlight: bool,
    auto_reconnect_pending: std::collections::HashMap<u64, PendingAutoReconnect>,
    post_reconnect_restore: std::collections::HashMap<u64, PostReconnectRestore>,
    auto_reconnect_seen_ended: std::collections::HashSet<u64>,
    terminal_export_rx: Option<std::sync::mpsc::Receiver<std::result::Result<std::path::PathBuf, String>>>,
    highlight_rules_io_rx: Option<std::sync::mpsc::Receiver<HighlightRulesIoResult>>,
    incident_report_rx: Option<std::sync::mpsc::Receiver<anyhow::Result<std::path::PathBuf>>>,
    editor_pending_markdown_preview: Option<std::time::Instant>,
    pending_network_share_label: Option<String>,
    bg_save_error_tx: std::sync::mpsc::Sender<String>,
    bg_save_error_rx: std::sync::mpsc::Receiver<String>,
    remembered_decisions: remembered_decisions::WindowState,
    decision_undo_banner: Option<remembered_decisions::DecisionUndoBanner>,
    cert_trust_ui: saved_connections::CertTrustUi,
    group_add_menu: Option<(String, egui::Rect)>,
    pending_paste_transform: paste_guard::PasteTransform,
}

#[derive(Clone, Copy)]
enum SshProfileFile {
    Key,
    Certificate,
    LogFolder,
}

#[derive(Clone, Copy)]
enum NavigationRailRegion {
    Navigation,
    SettingsMenu,
}

fn render_root_navigation_rail(
    ctx: &egui::Context,
    mut contents: impl FnMut(&mut egui::Ui, NavigationRailRegion),
) {
    egui::SidePanel::left("workspace-sidebar-tabs")
        .exact_width(52.0)
        .resizable(false)
        .show(ctx, |ui| {
            
            let footer = egui::TopBottomPanel::bottom("navigation-settings-footer")
                .frame(egui::Frame::none().inner_margin(egui::Margin {
                    left: 0.0,
                    right: 0.0,
                    top: 6.0,
                    bottom: 2.0,
                }))
                .exact_height(40.0)
                .show_inside(ui, |ui| {
                    let menu = ui_widgets::upward_icon_menu(
                        ui,
                        ui_widgets::Icon::Settings,
                        crate::i18n::text("msg.985b5e0f2ccf1ba0"),
                        |ui| contents(ui, NavigationRailRegion::SettingsMenu),
                    );
                    
                    #[cfg(not(test))]
                    let _ = &menu;
                });
            let body = egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| contents(ui, NavigationRailRegion::Navigation))
                });
            
            #[cfg(not(test))]
            let _ = (footer, body);
        });
}

#[cfg_attr(not(test), allow(dead_code))]
impl App {
    fn navigation(&mut self, ui: &mut egui::Ui) {
        let local_tip = ui_widgets::tooltip_with_shortcut(
            crate::i18n::text("msg.8927965126ebb27d"),
            "Ctrl+T",
        );
        if ui_widgets::icon_button(
            ui,
            ui_widgets::Icon::NewConnection,
            &local_tip,
            false,
            true,
        )
        .clicked()
        {
            self.open(None);
        }
        if !self.sessions_visible {
            self.add_connection_menu(ui);
        }
        ui.separator();
        if ui_widgets::icon_button(
            ui,
            ui_widgets::Icon::Connections,
            crate::i18n::text("msg.1c2864a6fbe0c097"),
            !self.sessions_visible,
            true,
        )
        .clicked()
        {
            self.sessions_visible = !self.sessions_visible;
            self.save_pinned_tabs();
        }
        let policy_for_nav = enterprise_policy::current();
        let explorer_policy_allowed = policy_for_nav.allow_sftp || policy_for_nav.allow_scp;
        if explorer_policy_allowed || !policy_for_nav.hide_disabled_ui {
            let explorer_available = self.ssh_explorer_available();
            let explorer_hidden = explorer_available && !self.ssh_explorer_open();
            let remind = explorer_hidden
                && !self.appearance.reduced_motion()
                && self
                    .attached_selected_terminal()
                    .is_some_and(Terminal::ssh_authenticated);
            if ui_widgets::pulsing_icon_button(
                ui,
                ui_widgets::Icon::Explorer,
                crate::i18n::text("msg.f5490274fdd0011d"),
                explorer_hidden,
                explorer_available,
                remind,
            )
            .clicked()
            {
                self.set_ssh_explorer_visible(!self.ssh_explorer_open());
            }
        }
        if ui_widgets::icon_button(
            ui,
            ui_widgets::Icon::DualPane,
            crate::i18n::text("msg.39f4cacf5bc9a21c"),
            self.files.visible,
            true,
        )
        .clicked()
        {
            self.open_file_manager(ui.ctx());
        }
        if ui_widgets::icon_button(
            ui,
            ui_widgets::Icon::Macros,
            crate::i18n::text("msg.29ae685bab4346fe"),
            self.macros.visible,
            true,
        )
        .clicked()
        {
            self.macros.open_editor(ui.ctx());
        }
        if ui_widgets::icon_button(
            ui,
            ui_widgets::Icon::Schedule,
            crate::i18n::text("msg.6e327a2e148c0053"),
            self.scheduler.visible,
            true,
        )
        .clicked()
        {
            open_window(
                ui.ctx(),
                &mut self.scheduler.visible,
                ui_dialogs::Window::new("msg.0fa1b7cf60e1047d"),
            );
        }
        let log_button = ui_widgets::icon_button(
            ui,
            ui_widgets::Icon::Log,
            crate::i18n::text("msg.7a388eee87a7e5ed"),
            self.connection_error_log.visible,
            true,
        );
        if self.connection_error_log.entry_count() > 0 {
            let dot = egui::pos2(log_button.rect.right() - 6.0, log_button.rect.top() + 6.0);
            ui.painter()
                .circle_filled(dot, 3.5, egui::Color32::from_rgb(245, 166, 35));
        }
        if log_button.clicked() {
            open_window(
                ui.ctx(),
                &mut self.connection_error_log.visible,
                ui_dialogs::Window::new("msg.7a388eee87a7e5ed"),
            );
        }
        ui.separator();
        let _tools_menu = ui_widgets::icon_menu(
            ui,
            ui_widgets::Icon::Tools,
            crate::i18n::text("msg.4e90074f740b0f43"),
            |ui| {
                ui.strong(crate::i18n::text("msg.4e90074f740b0f43"));
                if navigation_menu::window_item_with_shortcut(
                    ui,
                    crate::i18n::text(command_palette::TITLE),
                    self.command_palette.is_open(),
                    true,
                    Some("Ctrl+Shift+P"),
                )
                .clicked()
                {
                    self.command_palette.open(ui.ctx());
                    ui.close_menu();
                }
                ui.separator();
                let calculator_key = "msg.4dd4c346d55b7200";
                let _calculator_item = navigation_menu::toggle_window(
                    ui, crate::i18n::text(calculator_key), &mut self.calculator.visible,
                    ui_dialogs::Window::new(calculator_key),
                );
                
                let editor_item = navigation_menu::window_item(
                    ui, crate::i18n::text("msg.7ae4f502fdcd7830"), self.editor.visible, true,
                );
                
                if editor_item.clicked() {
                    if self.editor.visible {
                        self.editor.request_window_close();
                    } else {
                        let id = self.editor.window_id();
                        open_window(ui.ctx(), &mut self.editor.visible, ui_dialogs::Window::new("msg.7ae4f502fdcd7830").id(id));
                    }
                    ui.close_menu();
                }
                let images_item = navigation_menu::window_item(
                    ui, crate::i18n::text("msg.0a6258a5f30f27c8"), self.images.visible, true,
                );
                
                if images_item.clicked() {
                    if self.images.visible {
                        let target = ui_dialogs::Window::new("msg.0a6258a5f30f27c8");
                        if !target.request_modeless_close(ui.ctx()) {
                            self.images.visible = false;
                        }
                    } else {
                        self.images.choose_file(ui.ctx(), self.file_picker_broker.as_mut());
                    }
                    ui.close_menu();
                }
                ui.separator();
                let policy = enterprise_policy::current();
                let policy_menu_window =
                    |ui: &mut egui::Ui, label: &str, open: &mut bool, win: ui_dialogs::Window<'_>, allowed: bool| {
                        if !allowed {
                            if !policy.hide_disabled_ui {
                                ui_widgets::tree_menu_item(ui, label, false)
                                    .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
                            }
                            return;
                        }
                        menu_window(ui, label, open, win);
                    };
                let policy_menu_item =
                    |ui: &mut egui::Ui, key: &'static str, open: &mut bool, allowed: bool| {
                        if !allowed {
                            if !policy.hide_disabled_ui {
                                ui_widgets::tree_menu_item(ui, crate::i18n::text(key), false)
                                    .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
                            }
                            return;
                        }
                        menu_item(ui, key, open);
                    };
                policy_menu_window(
                    ui, crate::i18n::text("msg.7b7b66bbe4d80741"), &mut self.wake.visible,
                    ui_dialogs::Window::new("msg.08527d733696b982"),
                    policy.allow_wol,
                );
                policy_menu_window(
                    ui,
                    crate::i18n::text("msg.28af2c489a8b3957"),
                    &mut self.servers.visible,
                    ui_dialogs::Window::new("msg.28af2c489a8b3957"),
                    policy.allow_local_servers,
                );
                menu_item(
                    ui,
                    "msg.74160c38485f6064",
                    &mut self.sockets.visible,
                );
                policy_menu_item(
                    ui,
                    "msg.e50df7e7e82f7aed",
                    &mut self.scanner.visible,
                    policy.allow_network_scanner,
                );
                policy_menu_item(
                    ui,
                    "msg.ad8b443d19becb9a",
                    &mut self.diagnostics.visible,
                    policy.allow_network_scanner,
                );
                if policy.allow_ping {
                    self.diagnostics.ping_menu_item(ui);
                }
                if policy.allow_traceroute {
                    self.diagnostics.trace_menu_item(ui, false);
                    if policy.allow_online_maps {
                        self.diagnostics.trace_menu_item(ui, true);
                    }
                }
                ui.separator();
                if policy.allow_ssh || !policy.hide_disabled_ui {
                    let run_item = navigation_menu::window_item(
                        ui,
                        crate::i18n::text("msg.d5c89404dda1b3cc"),
                        self.run_on_hosts.visible,
                        policy.allow_ssh,
                    );
                    if !policy.allow_ssh {
                        run_item.on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
                    } else if run_item.clicked() {
                        if self.run_on_hosts.visible {
                            self.run_on_hosts.visible = false;
                        } else {
                            self.open_run_on_hosts_for_sessions(self.sessions.clone());
                        }
                        ui.close_menu();
                    }
                }
                if navigation_menu::window_item(
                    ui,
                    crate::i18n::text("msg.45c0ac83a98580ef"),
                    self.known_hosts.visible,
                    true,
                )
                .clicked()
                {
                    if self.known_hosts.visible {
                        self.known_hosts.visible = false;
                    } else {
                        self.known_hosts.open();
                    }
                    ui.close_menu();
                }
                ui.separator();
                if ui_widgets::tree_menu_item(
                    ui,
                    crate::i18n::text("msg.a2b3bf60f1d5e6c7"),
                    !self.tabs.is_empty(),
                )
                .on_disabled_hover_text(crate::i18n::text("msg.ba573cd783f25203"))
                .clicked()
                {
                    self.open_workspace_sets_window(ui.ctx(), true);
                    ui.close_menu();
                }
                if navigation_menu::window_item(
                    ui,
                    crate::i18n::text("msg.8c1fa0735628fc17"),
                    self.workspace_sets_open,
                    true,
                )
                .clicked()
                {
                    if self.workspace_sets_open {
                        self.workspace_sets_open = false;
                    } else {
                        self.open_workspace_sets_window(ui.ctx(), false);
                    }
                    ui.close_menu();
                }
            },
        );
        
    }

    fn add_connection_menu(&mut self, ui: &mut egui::Ui) {
        ui_widgets::icon_menu(
            ui,
            ui_widgets::Icon::Plus,
            crate::i18n::text("msg.19bb65cdf34ab271"),
            |ui| {
                if self.add_connection_menu_items(ui, None) {
                    ui.close_menu();
                }
            },
        );
    }

    fn add_connection_menu_items(&mut self, ui: &mut egui::Ui, group: Option<&str>) -> bool {
        let mut chosen = false;
        let prefill_group = group.filter(|g| !g.trim().is_empty());
        let policy = enterprise_policy::current();
        let show_proto = |ui: &mut egui::Ui, label: &str, allowed: bool| -> bool {
            if !allowed {
                if !policy.hide_disabled_ui {
                    ui_widgets::tree_menu_item(ui, label, false)
                        .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
                }
                return false;
            }
            ui_widgets::tree_menu_item(ui, label, true).clicked()
        };
        if show_proto(ui, crate::i18n::text("msg.01c4d3c21642b217"), policy.allow_ssh) {
            self.new_session();
            if let Some(g) = prefill_group {
                self.draft.group = g.to_owned();
            }
            chosen = true;
        }
        if show_proto(
            ui,
            crate::i18n::text("msg.723f1c9ddeaf4943"),
            policy.allow_ftp || policy.allow_sftp,
        ) {
            self.ftp.open_new_connection_form();
            if let Some(g) = prefill_group {
                self.ftp.set_draft_group(g);
            }
            ui_dialogs::Window::new("msg.a4303f9e40ad0869")
                .id(egui::Id::new("file-connection-editor"))
                .focus_existing(ui.ctx());
            chosen = true;
        }
        if policy.allow_smb {
            if ui_widgets::tree_menu_item(
                ui,
                crate::i18n::text("msg.f54ab2de595965ca"),
                self.network_shares.can_open(network_shares::Protocol::Smb),
            )
            .clicked()
            {
                self.network_shares.open(network_shares::Protocol::Smb);
                if let Some(g) = prefill_group {
                    self.network_shares.set_draft_group(g);
                }
                network_shares::Manager::focus_form(ui.ctx());
                chosen = true;
            }
        } else if !policy.hide_disabled_ui {
            ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.f54ab2de595965ca"), false)
                .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
        }
        if policy.allow_nfs {
            if self.network_shares.nfs_menu_button(ui).clicked() {
                self.network_shares.open(network_shares::Protocol::Nfs);
                if let Some(g) = prefill_group {
                    self.network_shares.set_draft_group(g);
                }
                network_shares::Manager::focus_form(ui.ctx());
                chosen = true;
            }
        } else if !policy.hide_disabled_ui {
            ui_widgets::tree_menu_item(ui, "NFS", false)
                .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
        }
        if show_proto(ui, crate::i18n::text("msg.84d31b11511895f8"), policy.allow_s3) {
            self.s3.open_new_connection_form(ui.ctx());
            if let Some(g) = prefill_group {
                self.s3.set_draft_group(g);
            }
            chosen = true;
        }
        if show_proto(ui, crate::i18n::text("msg.381e4b6890ae5f48"), policy.allow_rdp) {
            self.rdp.open_new_connection_form(ui.ctx());
            if let Some(g) = prefill_group {
                self.rdp.set_draft_group(g);
            }
            chosen = true;
        }
        if show_proto(ui, crate::i18n::text("msg.e41a2b6503b00fb4"), policy.allow_vnc) {
            self.vnc.show_connection_form();
            if let Some(g) = prefill_group {
                self.vnc.set_draft_group(g);
            }
            vnc::Manager::focus_window(ui.ctx());
            chosen = true;
        }
        if policy.allow_serial || policy.allow_telnet {
            if ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.30354bcbc9c870bc"), true)
                .clicked()
            {
                if let Some(g) = prefill_group {
                    self.ports.set_draft_group(g);
                }
                open_window(
                    ui.ctx(),
                    &mut self.ports.visible,
                    ui_dialogs::Window::new("msg.6f0720f9f58bc9f2"),
                );
                chosen = true;
            }
        } else if !policy.hide_disabled_ui {
            ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.30354bcbc9c870bc"), false)
                .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
        }
        if policy.allow_winrm {
            if ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.a84920d37bc8ffb1"), true)
                .clicked()
            {
                open_window(
                    ui.ctx(),
                    &mut self.winrm.open,
                    ui_dialogs::Window::new("msg.a84920d37bc8ffb1")
                        .id(egui::Id::new("winrm-connect")),
                );
                chosen = true;
            }
        } else if !policy.hide_disabled_ui {
            ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.a84920d37bc8ffb1"), false)
                .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
        }
        chosen
    }

    fn open_file_manager(&mut self, ctx: &egui::Context) {
        open_window(
            ctx,
            &mut self.files.visible,
            ui_dialogs::Window::new("msg.39f4cacf5bc9a21c")
                .id(egui::Id::new(files::MANAGER_WINDOW_ID)),
        );
    }

    fn rdp_tab_active(&self) -> bool {
        self.active_rdp_tab
            .is_some_and(|id| !self.detached_rdp_tabs.contains(&id))
            && self.rdp.has_clients()
    }

    fn ssh_explorer_available(&self) -> bool {
        let policy = enterprise_policy::current();
        (policy.allow_sftp || policy.allow_scp)
            && self
                .attached_selected_terminal()
                .is_some_and(Terminal::has_ssh_explorer)
    }

    fn set_ssh_explorer_visible(&mut self, visible: bool) {
        if let Some(id) = self.attached_selected_terminal().map(|tab| tab.id) {
            self.ssh_explorer_visible.insert(id, visible);
        }
    }

    fn ssh_explorer_open(&self) -> bool {
        self.attached_selected_terminal().is_some_and(|tab| {
            self.ssh_explorer_visible
                .get(&tab.id)
                .copied()
                .unwrap_or(false)
        }) && self.ssh_explorer_available()
    }

    fn show_sessions_panel(&mut self, ctx: &egui::Context) {
        let explorer_open = self.ssh_explorer_open();
        let total = ctx.available_rect().width();
        let max_width = if explorer_open {
            (total * 0.30).clamp(128.0, 320.0)
        } else {
            (total * 0.47).clamp(128.0, 440.0)
        };
        if self.sessions_visible {
            ui_widgets::restore_side_panel(ctx, "sessions");
            let panel = egui::SidePanel::left("sessions")
                .frame(
                    egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin {
                        left: 8.,
                        right: 5.,
                        top: 8.,
                        bottom: 8.,
                    }),
                )
                .default_width(244.0_f32.min(max_width))
                .width_range(max_width.min(188.0)..=max_width)
                .show(ctx, |ui| {
                    self.saved_connections_contents(ui);
                });
            ui_widgets::remember_side_panel(ctx, "sessions", panel.response.rect.width());
        }
        self.ssh_explorer_rect = None;
        self.ssh_ai_panel_rect = None;
        if explorer_open {
            let screen_width = ctx.screen_rect().width();
            let remaining = ctx.available_rect().width();
            let explorer_max = (screen_width * 0.5)
                .min((remaining - 120.0).max(168.0))
                .max(168.0);
            let default_width = 236.0_f32.min(explorer_max);
            let active_profile = self
                .attached_selected_terminal()
                .and_then(|tab| tab.ssh_profile_for_navigation())
                .cloned();
            if let Some(profile) = active_profile.as_ref() {
                let profile_key = ssh_view_zoom::profile_key(profile);
                let last_key_id = egui::Id::new("ssh-explorer-width-profile");
                let prev_key = ctx.data(|d| d.get_temp::<String>(last_key_id));
                let dragging = ctx.input(|input| input.pointer.is_decidedly_dragging());
                if !dragging && prev_key.as_deref() != Some(profile_key.as_str()) {
                    let target_width = self
                        .ssh_view_zoom
                        .get_explorer_width(profile)
                        .unwrap_or(default_width)
                        .clamp(explorer_max.min(168.0), explorer_max);
                    ui_widgets::set_side_panel_width(ctx, "ssh-explorer", target_width);
                    ctx.data_mut(|d| d.insert_temp(last_key_id, profile_key));
                }
            } else {
                ui_widgets::restore_side_panel(ctx, "ssh-explorer");
            }
            let explorer_panel = egui::SidePanel::left("ssh-explorer")
                .frame(
                    egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin {
                        left: 6.,
                        right: 5.,
                        top: 8.,
                        bottom: 8.,
                    }),
                )
                .default_width(default_width)
                .width_range(explorer_max.min(168.0)..=explorer_max)
                .show(ctx, |ui| {
                    self.ssh_explorer_contents(ui);
                });
            self.ssh_explorer_rect = Some(explorer_panel.response.rect);
            let width = explorer_panel.response.rect.width();
            if let Some(profile) = active_profile.as_ref() {
                if ctx.input(|input| input.pointer.is_decidedly_dragging()) {
                    self.ssh_view_zoom.set_explorer_width(profile, width);
                }
            } else {
                ui_widgets::remember_side_panel(ctx, "ssh-explorer", width);
            }
        }
    }

    fn ssh_explorer_contents(&mut self, ui: &mut egui::Ui) {
        let ended = self
            .attached_selected_terminal()
            .is_none_or(|tab| tab.ended);
        let authenticated = self
            .attached_selected_terminal()
            .is_some_and(|tab| tab.ssh_authenticated());
        let close = sidebar_panel_header(ui, "msg.f5490274fdd0011d", false);
        if ended {
            ui.label(crate::i18n::text("msg.09caf6618138041e"));
        } else if !authenticated {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(crate::i18n::text("msg.6c250b5a423f3a4a"));
            });
        } else {
            let size = self
                .attached_selected_terminal()
                .and_then(Terminal::ssh_profile_for_navigation)
                .and_then(|profile| {
                    self.ssh_view_zoom
                        .get_or_average(profile, ssh_view_zoom::View::Explorer)
                });
            ui.scope(|ui| {
                if let Some(size) = size {
                    ssh_view_zoom::apply_panel_zoom(ui, size);
                }
                self.files.explorer(ui);
            });
        }
        if close {
            self.set_ssh_explorer_visible(false);
        }
    }

    fn saved_connections_contents(&mut self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        if sidebar_panel_header(ui, "msg.1c2864a6fbe0c097", false) {
            self.sessions_visible = false;
            self.save_pinned_tabs();
        }
        let mut focus_search = false;
        let mut sort_requested = false;
        let other_profiles = self.other_saved_entries();
        ui.horizontal_wrapped(|ui| {
            self.add_connection_menu(ui);
            self.saved_list_transfer.toolbar(
                ui,
                &self.vault,
                !self.sessions.is_empty() || !other_profiles.is_empty(),
            );
            if ui_widgets::icon_button(
                ui,
                ui_widgets::Icon::Folder,
                crate::i18n::text("msg.622133ff481762cf"),
                false,
                true,
            )
            .clicked()
            {
                open_window(
                    ui.ctx(),
                    &mut self.shared.visible,
                    ui_dialogs::Window::new("msg.dd15c906b1a757ac"),
                );
            }
            let search_tip = ui_widgets::tooltip_with_shortcut(
                crate::i18n::text("msg.2539fd163c97d98b"),
                "Ctrl+F",
            );
            if ui_widgets::icon_button(
                ui,
                ui_widgets::Icon::Search,
                &search_tip,
                self.connection_search,
                true,
            )
            .clicked()
            {
                self.connection_search = !self.connection_search;
                focus_search = self.connection_search;
                if !self.connection_search {
                    self.filter.clear();
                }
            }
            sort_requested = ui_widgets::icon_button(
                ui,
                if self.connection_order.next_descending {
                    ui_widgets::Icon::SortZA
                } else {
                    ui_widgets::Icon::SortAZ
                },
                crate::i18n::text(if self.connection_order.next_descending {
                    "msg.a862b801be9806a1"
                } else {
                    "msg.798ead04ee4f4b77"
                }),
                false,
                self.filter.trim().is_empty(),
            )
            .clicked();
        });
        let filter_id = ui.make_persistent_id("saved-connections-filter");
        let filter_had_focus_id = filter_id.with("had-focus");
        if !self.terminal_keyboard_active(ui.ctx())
            && !self.rdp_keyboard_active(ui.ctx())
            && !self.command_palette.is_open()
            && !ui_dialogs::modal_is_open(ui.ctx())
            && ui.input_mut(|i| consume_key_exact(i, egui::Modifiers::COMMAND, egui::Key::F))
        {
            self.connection_search = true;
            focus_search = true;
        }
        let filter_had_focus = ui.data(|d| d.get_temp::<bool>(filter_had_focus_id).unwrap_or(false));
        let mut filter_escaped = false;
        if self.connection_search
            && (ui.memory(|m| m.has_focus(filter_id)) || filter_had_focus)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.filter.clear();
            ui.memory_mut(|m| m.surrender_focus(filter_id));
            filter_escaped = true;
        }
        if self.connection_search {
            let response = ui_widgets::pasteable_singleline_with_id(
                ui,
                filter_id,
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(crate::i18n::text("msg.c45566f7ef3b2834"))
                    .desired_width(ui.available_width()),
            );
            if focus_search {
                response.request_focus();
            }
            let now_focused = !filter_escaped && (focus_search || response.has_focus());
            ui.data_mut(|d| d.insert_temp(filter_had_focus_id, now_focused));
        } else if filter_had_focus {
            ui.data_mut(|d| d.insert_temp(filter_had_focus_id, false));
        }
        ui.separator();
        let mut launch = None;
        let mut remove = None;
        let mut edit = None;
        let mut duplicate = None;
        let mut shortcut = None;
        let filter = self.filter.trim().to_lowercase();
        let mut connect_selection = false;
        let mut other_edit = None;
        let mut other_remove = None;
        let mut other_disconnect = None;
        let mut deploy_key_for = None;
        let policy = enterprise_policy::current();
        use connection_tree::{Bookmark, Entry as BookmarkEntry, Group};
        let mut groups = Group::default();
        let mut all_groups = Group::default();
        if policy.allow_ssh || !policy.hide_disabled_ui {
            for (index, profile) in self.sessions.iter().enumerate() {
                let bookmark = Bookmark::new(
                    BookmarkEntry::Ssh(index),
                    &profile.name,
                    (
                        "ssh",
                        profile.group.trim(),
                        &profile.name,
                        &profile.user,
                        &profile.host,
                        profile.port,
                    ),
                );
                all_groups.add(&profile.group, bookmark.clone());
                if [&profile.name, &profile.host, &profile.group, &profile.user]
                    .iter()
                    .any(|value| value.to_lowercase().contains(&filter))
                {
                    groups.add(&profile.group, bookmark);
                }
            }
        }
        for (index, entry) in other_profiles.iter().enumerate() {
            if policy.hide_disabled_ui
                && !self.other_saved_entry_allowed_by_policy(entry.kind, entry.index, &policy)
            {
                continue;
            }
            let bookmark = Bookmark::new(
                BookmarkEntry::Other(index),
                &entry.name,
                (format!("{:?}", entry.kind), entry.group.trim(), &entry.name, &entry.fingerprint),
            );
            all_groups.add(&entry.group, bookmark.clone());
            if [entry.name.as_str(), &entry.group, &entry.detail, entry.kind.label()]
                .iter()
                .any(|value| value.to_lowercase().contains(&filter))
            {
                groups.add(&entry.group, bookmark);
            }
        }
        all_groups.arrange(
            &self.connection_order,
            sort_requested.then_some(self.connection_order.next_descending),
        );
        groups.arrange(
            &self.connection_order,
            sort_requested.then_some(self.connection_order.next_descending),
        );
        let mut moving = None;
        egui::ScrollArea::vertical()
            .id_salt("ssh-profile-groups")
            .show(ui, |ui| {
                use saved_connections::CardAction;
                let env_registry = self.appearance.env_registry().clone();
                let mut run_on_hosts_selection = false;
                let mut other_cert_trust: Option<saved_connections::Entry> = None;
                let mut trace_entry: Option<saved_connections::Entry> = None;
                let actions = groups.show_with_all_groups(
                    ui,
                    !filter.is_empty(),
                    false,
                    &mut moving,
                    &mut self.connection_selection,
                    &all_groups,
                    |ui, item, selected| match item {
                    BookmarkEntry::Ssh(index) => {
                        let profile = &self.sessions[index];
                        ui.horizontal(|ui| {
                            self.ssh_reachability.indicator_endpoint(ui, &profile.host, profile.port);
                            let mut detail = format!(
                                "SSH · {} · {}",
                                if profile.remote_command.trim().is_empty()
                                    || profile.remote_command_pty
                                    || profile.keep_remote_shell
                                {
                                    "PTY"
                                } else {
                                    crate::i18n::text("msg.9843b78d1e5956da")
                                },
                                profile.encoding.label()
                            );
                            if let Some(id) = profile.vault_certificate.as_deref() {
                                if !self.vault.is_unlocked()
                                    || self.vault.ssh_certificate(id).is_some()
                                {
                                    detail = format!(
                                        "{} · {detail}",
                                        crate::i18n::text("msg.8c822b190d4f90fd")
                                    );
                                }
                            }
                            let resolved_env = env_registry.resolve(&profile.environment);
                            let display_name = self.streamer_mode.mask_display(&profile.name);
                            let display_endpoint = self.streamer_mode.mask_display(&format!(
                                "{}@{}:{}",
                                profile.user, profile.host, profile.port
                            ));
                            let mut card = saved_connections::card_with_env(
                                ui,
                                &display_name,
                                &display_endpoint,
                                &detail,
                                selected,
                                (!resolved_env.is_none()).then_some(&resolved_env),
                            );
                            card.ssh = true;
                            match card.action(Some(!self.shortcuts.busy())) {
                                Some(CardAction::Connect) => connect_selection = true,
                                Some(CardAction::Edit) => edit = Some((index, profile.clone())),
                                Some(CardAction::Duplicate) => duplicate = Some(item),
                                Some(CardAction::Shortcut) => shortcut = Some(index),
                                Some(CardAction::Remove) => remove = Some(index),
                                Some(CardAction::RunOnHosts) => run_on_hosts_selection = true,
                                Some(CardAction::DeployPublicKey) => deploy_key_for = Some(index),
                                Some(
                                    CardAction::Trace
                                    | CardAction::Disconnect
                                    | CardAction::TrustedCerts,
                                ) => {}
                                None => {}
                            }
                            card.response
                        })
                        .inner
                    }
                    BookmarkEntry::Other(index) => {
                        let entry = &other_profiles[index];
                        let rdp_endpoint = (entry.kind == saved_connections::Kind::Rdp)
                            .then(|| self.rdp.saved_endpoint(entry.index))
                            .flatten();
                        let mut render_card = |ui: &mut egui::Ui| {
                            let mut card = if self.streamer_mode.enabled {
                                let mut masked = entry.clone();
                                masked.name = self.streamer_mode.mask_display(&masked.name);
                                masked.detail = self.streamer_mode.mask_display(&masked.detail);
                                masked.card_with_registry(ui, selected, Some(&env_registry))
                            } else {
                                entry.card_with_registry(ui, selected, Some(&env_registry))
                            };
                            if matches!(
                                entry.kind,
                                saved_connections::Kind::Smb | saved_connections::Kind::Nfs
                            ) {
                                card.disconnectable =
                                    self.network_shares.is_saved_connected(entry.index);
                            }
                            match card.action(None) {
                                Some(CardAction::Connect) => connect_selection = true,
                                Some(CardAction::Disconnect) => {
                                    other_disconnect = Some(entry.index)
                                }
                                Some(CardAction::Edit) => other_edit = Some(entry.clone()),
                                Some(CardAction::Duplicate) => duplicate = Some(item),
                                Some(CardAction::Remove) => other_remove = Some(entry.clone()),
                                Some(CardAction::RunOnHosts) => run_on_hosts_selection = true,
                                Some(CardAction::Trace) => trace_entry = Some(entry.clone()),
                                Some(CardAction::TrustedCerts) => {
                                    other_cert_trust = Some(entry.clone())
                                }
                                Some(CardAction::Shortcut | CardAction::DeployPublicKey) | None => {
                                }
                            }
                            card.response
                        };
                        if let Some((host, port)) = rdp_endpoint {
                            ui.horizontal(|ui| {
                                self.ssh_reachability.indicator_endpoint(ui, &host, port);
                                render_card(ui)
                            })
                            .inner
                        } else {
                            render_card(ui)
                        }
                    }
                });
                if let Some(entry) = other_cert_trust {
                    let target = match entry.kind {
                        saved_connections::Kind::Rdp => self.rdp.saved_entry_cert_targets(&entry),
                        saved_connections::Kind::Vnc => self.vnc.saved_entry_cert_targets(&entry),
                        saved_connections::Kind::Ftp => self.ftp.saved_entry_cert_targets(&entry),
                        _ => None,
                    };
                    if let Some((proto, title, endpoints)) = target {
                        self.cert_trust_ui
                            .open_modal_for_entry(title, proto, endpoints);
                    }
                }
                if let Some(entry) = trace_entry {
                    if self.other_saved_entry_allowed_by_policy(entry.kind, entry.index, &policy) {
                        self.saved_launch_queue.push_back((
                            entry,
                            true,
                            self.vault.cancellation_epoch(),
                        ));
                    } else {
                        self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                    }
                }
                if let Some((group_key, rect)) = actions.add_to_group {
                    if self
                        .group_add_menu
                        .as_ref()
                        .is_some_and(|(existing, _)| existing == &group_key)
                    {
                        self.group_add_menu = None;
                    } else {
                        self.group_add_menu = Some((group_key, rect));
                    }
                }
                if let Some((group_key, anchor_rect)) = self.group_add_menu.clone() {
                    let mut close_popup = ui
                        .ctx()
                        .input(|i| i.key_pressed(egui::Key::Escape));
                    let screen = ui.ctx().screen_rect();
                    let popup_resp = egui::Area::new(egui::Id::new("saved-group-add-popup"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(anchor_rect.left_bottom() + egui::vec2(0.0, 2.0))
                        .constrain_to(screen.shrink(4.0))
                        .show(ui.ctx(), |ui| {
                            egui::Frame::menu(ui.style()).show(ui, |ui| {
                                ui_widgets::configure_singleline_menu(ui);
                                if self.add_connection_menu_items(ui, Some(&group_key)) {
                                    close_popup = true;
                                }
                            });
                        });
                    if ui.ctx().input(|i| {
                        i.pointer.any_pressed()
                            && i.pointer.interact_pos().is_some_and(|pos| {
                                !popup_resp.response.rect.contains(pos)
                                    && !anchor_rect.contains(pos)
                            })
                    }) {
                        close_popup = true;
                    }
                    if close_popup {
                        self.group_add_menu = None;
                    }
                }
                if let Some(group) = actions.run_on_hosts_group {
                    let sessions: Vec<Session> = all_groups
                        .entries_in(&group)
                        .into_iter()
                        .filter_map(|item| match item {
                            BookmarkEntry::Ssh(idx) => self.sessions.get(idx).cloned(),
                            BookmarkEntry::Other(_) => None,
                        })
                        .collect();
                    self.open_run_on_hosts_for_sessions(sessions);
                } else if run_on_hosts_selection {
                    let sessions: Vec<Session> = all_groups
                        .selected_entries(&self.connection_selection)
                        .into_iter()
                        .filter_map(|item| match item {
                            BookmarkEntry::Ssh(idx) => self.sessions.get(idx).cloned(),
                            BookmarkEntry::Other(_) => None,
                        })
                        .collect();
                    self.open_run_on_hosts_for_sessions(sessions);
                }
                if let Some(group) = actions.open_group_wave {
                    let wave_entries = all_groups.entries_in(&group);
                    let mut wave_targets = Vec::new();
                    let mut skipped_prod_other = false;
                    let mut blocked_by_policy = false;
                    for item in wave_entries {
                        match item {
                            BookmarkEntry::Ssh(idx) => {
                                if !policy.allow_ssh {
                                    blocked_by_policy = true;
                                } else if let Some(profile) = self.sessions.get(idx).cloned() {
                                    wave_targets.push(terminal::Reconnect::Ssh(profile));
                                }
                            }
                            BookmarkEntry::Other(idx) => {
                                let entry = &other_profiles[idx];
                                if !self.other_saved_entry_allowed_by_policy(
                                    entry.kind,
                                    entry.index,
                                    &policy,
                                ) {
                                    blocked_by_policy = true;
                                    continue;
                                }
                                if entry.kind == saved_connections::Kind::Ports {
                                    if let Some(port_profile) =
                                        self.ports.profiles.get(entry.index).cloned()
                                    {
                                        wave_targets.push(terminal::Reconnect::Port(port_profile));
                                    }
                                } else if env_registry.is_prod(&entry.environment) {
                                    skipped_prod_other = true;
                                } else {
                                    self.saved_launch_queue.push_back((
                                        entry.clone(),
                                        false,
                                        self.vault.cancellation_epoch(),
                                    ));
                                }
                            }
                        }
                    }
                    self.start_wave_targets(wave_targets);
                    if blocked_by_policy {
                        self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                    } else if skipped_prod_other {
                        self.error = crate::i18n::text("msg.3d0a8693496626e0").into();
                    }
                }
                let launch_entries = if let Some(group) = actions.group {
                    all_groups.entries_in(&group)
                } else if connect_selection {
                    all_groups.selected_entries(&self.connection_selection)
                } else {
                    actions.selected
                };
                for item in launch_entries {
                    match item {
                        BookmarkEntry::Ssh(index) => {
                            if policy.allow_ssh {
                                self.saved_ssh_queue.push_back(self.sessions[index].clone());
                            } else {
                                self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                            }
                        }
                        BookmarkEntry::Other(index) => {
                            let entry = &other_profiles[index];
                            if self.other_saved_entry_allowed_by_policy(
                                entry.kind,
                                entry.index,
                                &policy,
                            ) {
                                self.saved_launch_queue.push_back((
                                    entry.clone(),
                                    false,
                                    self.vault.cancellation_epoch(),
                                ));
                            } else {
                                self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                            }
                        }
                    }
                }
                let shared = self.shared.grouped(&filter);
                let mut shared_connect = None;
                if !shared.is_empty() {
                    ui.separator();
                }
                for (label, profiles) in shared {
                    ui.push_id(("shared-group", label), |ui| {
                        let group = egui::CollapsingHeader::new(crate::tr_format!(
                            "msg.647d9c71c88c0f7f",
                            label = label
                        ))
                        .default_open(true)
                        .open((!filter.is_empty()).then_some(true))
                        .show(ui, |ui| {
                            for (index, profile) in profiles.into_iter().enumerate() {
                                ui.push_id(("shared-profile", label, index), |ui| {
                                    ui.horizontal(|ui| {
                                        let response = ui
                                            .add_sized(
                                                [ui.available_width(), ui_widgets::CONTROL],
                                                egui::Button::new(format!(
                                                    "{}  {}",
                                                    profile.name, profile.host
                                                ))
                                                .truncate(),
                                            )
                                            .on_hover_text(crate::tr_format!(
                                                "msg.890a9a33c62bc49f",
                                                profile.user,
                                                profile.host,
                                                profile.port
                                            ));
                                        if response.double_clicked()
                                            || (response.has_focus()
                                                && ui.input_mut(|i| {
                                                    i.consume_key(
                                                        egui::Modifiers::NONE,
                                                        egui::Key::Enter,
                                                    )
                                                }))
                                        {
                                            launch = Some(profile.clone());
                                        }
                                        response.context_menu(|ui| {
                                            crate::ui_widgets::configure_singleline_menu(ui);
                                            if ui
                                                .add(
                                                    egui::Button::new(crate::i18n::text(
                                                        "msg.36b4c0b07f08c596",
                                                    ))
                                                    .shortcut_text("Enter"),
                                                )
                                                .clicked()
                                            {
                                                launch = Some(profile.clone());
                                                ui.close_menu();
                                            }
                                        });
                                    });
                                });
                            }
                        });
                        group.header_response.context_menu(|ui| {
                            crate::ui_widgets::configure_singleline_menu(ui);
                            if ui
                                .add(
                                    egui::Button::new(crate::i18n::text("msg.36b4c0b07f08c596"))
                                        .shortcut_text("Enter"),
                                )
                                .clicked()
                            {
                                shared_connect = Some(label);
                                ui.close_menu();
                            }
                        });
                    });
                }
                if let Some(target) = shared_connect {
                    if policy.allow_ssh {
                        let mut wave = Vec::new();
                        for (label, profiles) in self.shared.grouped("") {
                            if label == target {
                                wave.extend(
                                    profiles
                                        .into_iter()
                                        .cloned()
                                        .map(terminal::Reconnect::Ssh),
                                );
                            }
                        }
                        self.start_wave_targets(wave);
                    } else {
                        self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                    }
                }
            });
        if sort_requested || moving.is_some() {
            let mut order = groups.order();
            order.next_descending = self.connection_order.next_descending ^ sort_requested;
            if let Some((from, to)) = moving {
                order.move_item(from, to);
            }
            match storage::save("saved-connection-order.json", &order) {
                Ok(()) => self.connection_order = order,
                Err(error) => self.error = error.to_string(),
            }
        }
        if let Some(index) = shortcut {
            if let Err(error) = self.create_shortcut(index) {
                self.error = crate::tr_format!("msg.acdb881d044a9b2f", error = error);
            }
        }
        if let Some(item) = duplicate {
            let result = match item {
                BookmarkEntry::Ssh(index) => self.duplicate_saved_ssh(index),
                BookmarkEntry::Other(index) => self.duplicate_other_saved(&other_profiles[index])
                    .map(|entry| self.saved_launch_queue.push_back((entry, false, self.vault.cancellation_epoch()))),
            };
            if let Err(error) = result {
                self.error = error.to_string();
            }
        }
        if let Some((index, _)) = edit {
            self.open_ssh_profile_editor(index);
        }
        if let Some(i) = remove {
            self.pending_saved_remove = self.sessions.get(i).cloned();
            self.pending_other_remove = None;
        }
        if let Some(share_index) = other_disconnect {
            self.network_shares.disconnect_saved(share_index);
        }
        if let Some(entry) = other_edit {
            if let Err(error) = self.open_saved_editor(&entry, ui.ctx()) {
                self.error = error.to_string();
            }
        }
        if let Some(entry) = other_remove {
            self.pending_other_remove = Some(entry);
            self.pending_saved_remove = None;
        }
        if let Some(index) = deploy_key_for {
            self.open_deploy_key_for_session_index(index);
        }
        if let Some(s) = launch {
            self.open(Some(s));
        }
    }

    fn settings_menu_contents(&mut self, ui: &mut egui::Ui) {
        use navigation_menu::Setting;
        navigation_menu::settings(ui, |ui, item| {
            let key = item.key();
            let label = crate::i18n::text(key);
            match item {
                Setting::Appearance => {
                    let shown = self.appearance.visible || self.appearance.setup_open();
                    if navigation_menu::window_item(ui, label, shown, true).clicked() {
                        if shown {
                            self.appearance.visible = false;
                            self.appearance.close_setup();
                        } else {
                            self.appearance.open_settings();
                            ui_dialogs::Window::new(key).focus_existing(ui.ctx());
                        }
                        ui.close_menu();
                    }
                }
                Setting::Language => navigation_menu::language(ui),
                Setting::Vault => {
                    let shown = self.vault.is_window_shown();
                    let unlocked = self.vault.is_unlocked();
                    if navigation_menu::window_item(ui, label, shown, unlocked || !shown).clicked() {
                        if shown {
                            self.vault.close_window();
                        } else {
                            let id = self.vault.window_id();
                            self.vault.open_settings();
                            ui_dialogs::Window::new(key).id(id).focus_existing(ui.ctx());
                        }
                        ui.close_menu();
                    }
                }
                Setting::Keys => menu_window(
                    ui, label, &mut self.key_generator.visible,
                    ui_dialogs::Window::new("msg.73517405b2d07909"),
                ),
                Setting::KnownHosts => {
                    if navigation_menu::window_item(ui, label, self.known_hosts.visible, true).clicked() {
                        if self.known_hosts.visible {
                            self.known_hosts.visible = false;
                        } else {
                            self.known_hosts.open();
                        }
                        ui.close_menu();
                    }
                }
                Setting::TrustedCerts => {
                    let open = self.cert_trust_ui.is_modal_open();
                    if navigation_menu::window_item(ui, label, open, true).clicked() {
                        if open {
                            self.cert_trust_ui.close_modal();
                        } else {
                            self.cert_trust_ui.open_modal_all();
                        }
                        ui.close_menu();
                    }
                }
                Setting::Agent => menu_item(ui, key, &mut self.ssh_agent.visible),
                Setting::Proxy => menu_item(ui, key, &mut self.network_proxy.open),
                Setting::Tunnels => menu_item(ui, key, &mut self.tunnels.visible),
                Setting::PortForwards => {
                    let open = self.port_forwards_state.visible;
                    if navigation_menu::window_item(ui, label, open, true).clicked() {
                        if open {
                            self.port_forwards_state.close();
                        } else {
                            self.open_port_forwards_for_active_target(ui.ctx());
                        }
                        ui.close_menu();
                    }
                }
                Setting::Storage => menu_item(ui, key, &mut self.storage_settings.visible),
                Setting::Links => menu_item(ui, key, &mut self.protocol_settings.visible),
                Setting::X11 => menu_item(ui, key, &mut self.x11_settings.visible),
                Setting::Ai => {
                    let policy = enterprise_policy::current();
                    if policy.allow_ai_assistant {
                        menu_window(
                            ui, label, &mut self.ai.settings_visible,
                            ui_dialogs::Window::new("msg.de885e7fab91760a").id(egui::Id::new("ai-settings")),
                        );
                    } else if !policy.hide_disabled_ui {
                        ui_widgets::tree_menu_item(ui, label, false)
                            .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
                    }
                }
                Setting::Snippets => {
                    if navigation_menu::window_item(ui, label, self.snippets_visible, true).clicked() {
                        if self.snippets_visible {
                            self.snippets_visible = false;
                            self.snippets_ui.set_unbound();
                        } else {
                            self.open_snippets_for_active_target(ui.ctx());
                        }
                        ui.close_menu();
                    }
                }
                Setting::OutputTriggers => menu_item(ui, key, &mut self.output_triggers_visible),
                Setting::HostTools => {
                    let host_tools_open = self.host_tools_state.is_open;
                    if navigation_menu::window_item(ui, label, host_tools_open, true).clicked() {
                        if host_tools_open {
                            self.host_tools_state.close();
                            self.host_tools_pending_req = None;
                        } else {
                            self.open_host_tools_for_active_target(ui.ctx());
                        }
                        ui.close_menu();
                    }
                }
                Setting::AsciicastPlayer => menu_item(ui, key, &mut self.asciicast_player_visible),
                Setting::SummonHotkey => {
                    if navigation_menu::window_item(ui, label, self.summon_hotkey_visible, true).clicked() {
                        self.summon_hotkey_visible = !self.summon_hotkey_visible;
                        ui.close_menu();
                    }
                }
                Setting::StreamerMode => {
                    if navigation_menu::window_item(ui, label, self.streamer_mode.enabled, true).clicked() {
                        self.streamer_mode.enabled = !self.streamer_mode.enabled;
                        ui.close_menu();
                    }
                }
                Setting::Log => menu_item(ui, key, &mut self.connection_error_log.visible),
                Setting::IncidentReport => {
                    if ui_widgets::tree_menu_item(ui, label, !self.tabs.is_empty()).clicked() {
                        self.build_and_open_incident_report(ui.ctx());
                        ui.close_menu();
                    }
                }
                Setting::DiagnosticBundle => {
                    if ui_widgets::tree_menu_item(ui, label, true).clicked() {
                        self.export_diagnostic_bundle();
                        ui.close_menu();
                    }
                }
                Setting::Notices => {
                    let notices = find_third_party_notices();
                    if let Some(path) = notices {
                        if ui_widgets::tree_menu_item(ui, label, true).clicked() {
                            if let Err(error) = open::that_detached(path) {
                                self.error = crate::tr_format!("msg.8f85e72ad2abf9a6", error = error);
                            }
                            ui.close_menu();
                        }
                    } else {
                        ui_widgets::tree_menu_item(ui, label, false);
                    }
                }
                Setting::CheckUpdates => {
                    let policy = enterprise_policy::current();
                    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                    {
                        if !policy.allow_auto_update {
                            if !policy.hide_disabled_ui {
                                ui_widgets::tree_menu_item(ui, label, false)
                                    .on_disabled_hover_text(crate::i18n::text("msg.7f4038cdff214ba3"));
                            }
                        } else {
                            let enabled =
                                !ui_dialogs::modal_blocks_viewport(ui.ctx(), ui.ctx().viewport_id());
                            if ui_widgets::tree_menu_item(ui, label, enabled).clicked() {
                                self.app_update.check_now(ui.ctx());
                                ui.close_menu();
                            }
                        }
                    }
                    #[cfg(not(all(any(windows, target_os = "linux"), target_arch = "x86_64")))]
                    ui_widgets::tree_menu_item(ui, label, false);
                    if policy.is_managed() {
                        ui.separator();
                        ui.strong(crate::i18n::text("msg.8493e1142d38cad1"));
                        if let Some(src) = &policy.source {
                            ui.small(format!("{}: {}", crate::i18n::text("msg.e6870d2c63a7e139"), src));
                        }
                        let restricted = policy.active_restriction_keys();
                        if !restricted.is_empty() {
                            ui.small(format!(
                                "{}: {}",
                                crate::i18n::text("msg.b68b8d383676b04b"),
                                restricted.join(", ")
                            ));
                        }
                        if policy.load_error.is_some() {
                            ui.colored_label(
                                egui::Color32::from_rgb(255, 126, 144),
                                crate::i18n::text("msg.bca5bac5fd75d7fe"),
                            );
                        }
                    }
                }
                Setting::RememberedDecisions => {
                    if navigation_menu::window_item(
                        ui,
                        label,
                        self.remembered_decisions.visible,
                        true,
                    )
                    .clicked()
                    {
                        if self.remembered_decisions.visible {
                            self.remembered_decisions.visible = false;
                        } else {
                            self.open_remembered_decisions(ui.ctx(), None);
                        }
                        ui.close_menu();
                    }
                }
                Setting::ResetClosePrompt => {
                    if ui_widgets::tree_menu_item(ui, label, self.close_preference.is_some()).clicked() {
                        match self.close_preference_snapshot.save("application-close.json", &None::<ClosePreference>) {
                            Ok(()) => self.close_preference = None,
                            Err(error) => self.error = error.to_string(),
                        }
                        ui.close_menu();
                    }
                }
            }
        });
    }

    fn run_startup_action(&mut self, ctx: &egui::Context, action: startup::Action) {
        use startup::Action;
        let policy = enterprise_policy::current();
        match action {
            Action::Focus => {}
            Action::Terminal => self.open(None),
            Action::SshProfile(id) => {
                if !policy.allow_ssh {
                    self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                    return;
                }
                let profile = self
                    .sessions
                    .iter()
                    .find(|profile| profile.shortcut_id.as_deref() == Some(id.as_str()))
                    .cloned();
                if let Some(profile) = profile {
                    if profile.x11 && self.x11_settings.starting() {
                        if self.x11_pending_profiles.len() < 16 {
                            self.x11_pending_profiles.push_back(profile);
                        } else {
                            self.error = crate::i18n::text("msg.036afbf00336b279").into();
                        }
                    } else {
                        self.open(Some(profile));
                    }
                } else {
                    self.error = crate::i18n::text("msg.024832a2d4538d1f").into();
                }
            }
            Action::ConnectionLink(link) => {
                if !policy.allows_uri_scheme(&link) {
                    self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                    return;
                }
                match connection_link::ssh_profile(&link) {
                    Ok(profile) if self.connection_links.len() < 16 => {
                        self.connection_links.push_back(profile)
                    }
                    Ok(_) => self.error = crate::i18n::text("msg.a249a85e2c1ac085").into(),
                    Err(error) => self.error = format!("{error:#}"),
                }
            }
            Action::Folder(path) => self.files.open_local_folder(path),
            Action::Settings => self.storage_settings.visible = true,
            Action::Setup => self.appearance.open_setup(),
            Action::Downgrade => {
                if !policy.allow_auto_update {
                    self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                    return;
                }
                #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                self.app_update.start_downgrade(ctx);
                #[cfg(not(all(any(windows, target_os = "linux"), target_arch = "x86_64")))]
                let _ = ctx;
            }
            Action::Image(path) => self.images.open_path(path),
            Action::LocalPorts => self.sockets.visible = true,
            Action::Calculator => self.calculator.visible = true,
            Action::Browser(target) => {
                if !policy.allow_embedded_browser {
                    self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                    return;
                }
                self.browser_processes.open_browser(&target);
                if let Some(error) = self.browser_processes.take_error() {
                    self.error = error;
                }
            }
        }
    }

    fn confirm_connection_link(&mut self, ctx: &egui::Context) {
        if !enterprise_policy::current().allow_ssh {
            if !self.connection_links.is_empty() {
                self.connection_links.clear();
                self.error = crate::i18n::text("msg.596ebff47c93b467").into();
            }
            return;
        }
        let Some(profile) = self.connection_links.front() else {
            return;
        };
        let mut open = true;
        let mut connect = false;
        let mut cancel = false;
        crate::ui_dialogs::Window::new("msg.43508308e31cca82")
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(true)
            .show(ctx, |ui| {
                egui::Grid::new("connection-link-fields").show(ui, |ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.5a03382f1926059f"));
                    ui.monospace(&profile.host);
                    ui.end_row();
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.90947197f86bfdea"));
                    ui.monospace(profile.port.to_string());
                    ui.end_row();
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.2a5c42af7c00743b"));
                    if profile.user.is_empty() {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.88995b190a5c9712"),
                        );
                    } else {
                        ui.monospace(&profile.user);
                    }
                    ui.end_row();
                });
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    connect = crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.36b4c0b07f08c596"),
                    )
                    .clicked();
                });
                if !cancel && !connect && ui_widgets::modal_enter_pressed(ui) {
                    connect = true;
                }
            });
        if connect {
            if let Some(profile) = self.connection_links.pop_front() {
                self.open(Some(profile));
            }
        } else if cancel || !open {
            self.connection_links.pop_front();
        }
    }

    fn restore_terminal_viewport_focus(
        &self,
        ctx: &egui::Context,
        owner_viewport: egui::ViewportId,
        target_id: Option<u64>,
    ) {
        ctx.send_viewport_cmd_to(owner_viewport, egui::ViewportCommand::Focus);
        if let Some(tab) = target_id.and_then(|id| self.tabs.iter().find(|t| t.id == id)) {
            let base = Self::terminal_input_id(tab);
            let input_id = if tab.compatibility.line_mode {
                base.with("line-editor")
            } else {
                base
            };
            ctx.memory_mut(|m| m.request_focus(input_id));
        }
    }

    fn show_paste_guard_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending_paste.clone() else {
            return;
        };
        let owner_viewport = self
            .pending_paste_viewport
            .unwrap_or(egui::ViewportId::ROOT);
        let mut open = true;
        let mut decision: Option<PasteGuardDecision> = None;
        let mut escape = false;
        let mut selected_transform = self.pending_paste_transform;
        ui_dialogs::Window::new("msg.fda4b6faa284edd2")
            .id(egui::Id::new("paste-guard-dialog"))
            .owner(owner_viewport)
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 380.0])
            .show(ctx, |ui| {
                if pending.is_prod {
                    ui.ctx().input_mut(|input| {
                        input.events.retain(|event| {
                            !matches!(
                                event,
                                egui::Event::Key {
                                    key: egui::Key::Enter,
                                    repeat: true,
                                    ..
                                }
                            )
                        });
                    });
                }
                escape |= ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
                decision =
                    render_paste_guard_modal_body_with_mode(ui, &pending, &mut selected_transform);
            });
        self.pending_paste_transform = selected_transform;
        if escape || ctx.input(|i| i.key_pressed(egui::Key::Escape)) || !open {
            decision = Some(PasteGuardDecision::Cancel);
        }
        if let Some(choice) = decision {
            self.pending_paste = None;
            self.pending_paste_viewport = None;
            self.pending_paste_transform = paste_guard::PasteTransform::AsIs;
            let target_id = self.pending_paste_target.take();
            self.restore_terminal_viewport_focus(ctx, owner_viewport, target_id);
            if choice == PasteGuardDecision::Cancel {
                return;
            }
            let Some(id) = target_id else {
                return;
            };
            let Some(idx) = self.tabs.iter().position(|t| t.id == id && !t.ended) else {
                return;
            };
            let is_detached = self.detached_tabs.contains(&id);
            if !is_detached && pending.broadcast {
                self.selected = idx;
            }
            let broadcast = pending.broadcast && !is_detached;
            let transform = match choice {
                PasteGuardDecision::PasteAsIs => paste_guard::PasteTransform::AsIs,
                PasteGuardDecision::PasteWithoutTrailingNewline => {
                    paste_guard::PasteTransform::StripTrailingNewline
                }
                PasteGuardDecision::PasteCollapsedSingleLine => {
                    paste_guard::PasteTransform::CollapseToSingleLine
                }
                PasteGuardDecision::Cancel => return,
            };
            let payload = paste_guard::apply_transform(&pending.text, transform);
            if !payload.is_empty() {
                self.execute_confirmed_paste_for(Some(id), &payload, broadcast);
            }
        }
    }

    pub(crate) fn open_remembered_decisions(
        &mut self,
        ctx: &egui::Context,
        topic: Option<remembered_decisions::DecisionTopic>,
    ) {
        self.remembered_decisions.open(topic);
        self.cert_trust_ui.invalidate();
        self.cert_trust_ui.start_reload(Some(ctx.clone()));
        remembered_decisions::WindowState::window().focus_existing(ctx);
    }

    fn build_decisions_snapshot(&self) -> remembered_decisions::DecisionsSnapshot {
        let policy = enterprise_policy::current();
        let app_close = match self.close_preference {
            None => remembered_decisions::AppCloseChoice::Ask,
            Some(ClosePreference::Tray) => remembered_decisions::AppCloseChoice::Tray,
            Some(ClosePreference::Exit) => remembered_decisions::AppCloseChoice::Exit,
        };
        let paste_policy = match self.appearance.paste_newline_policy() {
            paste_guard::PasteNewlinePolicy::AskOnAnyNewline => {
                remembered_decisions::PastePolicyChoice::AskOnAnyNewline
            }
            paste_guard::PasteNewlinePolicy::AskOnMultipleLines => {
                remembered_decisions::PastePolicyChoice::AskOnMultipleLines
            }
            paste_guard::PasteNewlinePolicy::SkipOrdinaryPrompt => {
                remembered_decisions::PastePolicyChoice::SkipOrdinaryPrompt
            }
        };
        let mouse_mode = self.appearance.mouse_paste_mode();
        let mouse_mode_label = match mouse_mode {
            paste_guard::MousePasteMode::ContextMenu => crate::i18n::text("msg.b3c4048b6aedbe89"),
            paste_guard::MousePasteMode::MiddleClick => crate::i18n::text("msg.a94dbf96b5fd3bd9"),
            paste_guard::MousePasteMode::RightClick => crate::i18n::text("msg.51d283c943c94979"),
        };
        let mouse_summary = if self.appearance.copy_on_select() {
            format!(
                "{mouse_mode_label} · {}",
                crate::i18n::text("msg.30d1c129a07c6ba4")
            )
        } else {
            mouse_mode_label.to_owned()
        };
        let mouse_modified = self.appearance.copy_on_select()
            || mouse_mode != paste_guard::MousePasteMode::ContextMenu
            || !self.appearance.ssh_quick_menus_enabled();

        let transfer_batches = self
            .files
            .active_conflict_batch_policies()
            .into_iter()
            .map(|b| {
                let kind = match b.action {
                    transfer_stage::ConflictAction::Skip => {
                        remembered_decisions::ConflictPolicyKind::Skip
                    }
                    transfer_stage::ConflictAction::Overwrite => {
                        remembered_decisions::ConflictPolicyKind::Overwrite
                    }
                    transfer_stage::ConflictAction::RenameNew => {
                        remembered_decisions::ConflictPolicyKind::Rename
                    }
                    transfer_stage::ConflictAction::OnlyIfNewer => {
                        remembered_decisions::ConflictPolicyKind::OverwriteIfNewer
                    }
                };
                remembered_decisions::TransferBatchItem {
                    batch_id: b.batch_id,
                    host_label: b.host_label,
                    kind,
                    is_prod: b.is_prod,
                }
            })
            .collect();

        let external_edits = self
            .files
            .unsynced_external_edits()
            .into_iter()
            .map(|e| {
                let (status_label, can_reopen_dialog) = match e.status {
                    files::ExternalEditUnsyncedStatus::Checking => {
                        (crate::i18n::text("msg.b6bdda06ec50fb8e").to_owned(), false)
                    }
                    files::ExternalEditUnsyncedStatus::AwaitingConfirmation
                    | files::ExternalEditUnsyncedStatus::Conflict
                    | files::ExternalEditUnsyncedStatus::MissingOnServer => {
                        (crate::i18n::text("msg.83f95066c36e2157").to_owned(), true)
                    }
                    files::ExternalEditUnsyncedStatus::Deferred => {
                        (crate::i18n::text("msg.5c47a3132778c79e").to_owned(), true)
                    }
                    files::ExternalEditUnsyncedStatus::Failed => {
                        (crate::i18n::text("msg.5189135a6110bd31").to_owned(), true)
                    }
                    files::ExternalEditUnsyncedStatus::Uploading
                    | files::ExternalEditUnsyncedStatus::Reloading => {
                        (crate::i18n::text("msg.b6bdda06ec50fb8e").to_owned(), false)
                    }
                };
                remembered_decisions::ExternalEditItem {
                    edit_id: e.edit_id,
                    remote_path: e.remote_path,
                    host_label: e.host_label,
                    status_label,
                    error_detail: e.error_detail,
                    endpoint_active: e.endpoint_active,
                    can_reopen_dialog,
                }
            })
            .collect();

        let ssh_targets_owned: Vec<(String, String)> = self
            .sessions
            .iter()
            .filter_map(|profile| {
                let identity = ai_assistant::Manager::ssh_permission_identity_parts(
                    &profile.user,
                    &profile.host,
                    profile.port,
                    profile,
                )?;
                let label = if profile.name.trim().is_empty() {
                    terminal_directory::format_host_port(&profile.host, profile.port)
                } else {
                    profile.name.clone()
                };
                Some((identity, self.streamer_mode.mask_display(&label)))
            })
            .collect();
        let ssh_target_refs: Vec<(&str, &str)> = ssh_targets_owned
            .iter()
            .map(|(id, label)| (id.as_str(), label.as_str()))
            .collect();
        let ai_permissions = self
            .ai
            .permission_entries_with_targets(&ssh_target_refs)
            .into_iter()
            .enumerate()
            .map(|(idx, entry)| {
                let target_part = entry.target_label.unwrap_or_else(|| {
                    crate::tr_format!("msg.52619e8624345318", index = idx + 1)
                });
                let label = match entry.provider_label {
                    Some(provider) if !provider.is_empty() => format!("{target_part} · {provider}"),
                    _ => target_part,
                };
                remembered_decisions::AiPermissionItem {
                    scope: entry.scope,
                    label,
                    send: entry.send,
                    terminal: entry.terminal,
                }
            })
            .collect();

        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        let (update_skipped_version, update_snoozed_until, update_error) = {
            let st = self.app_update.notification_status();
            (
                st.skipped_version,
                st.remind_active.then_some(st.remind_until_local).flatten(),
                st.preferences_error,
            )
        };
        #[cfg(not(all(any(windows, target_os = "linux"), target_arch = "x86_64")))]
        let (update_skipped_version, update_snoozed_until, update_error) = (None, None, None);

        let active_ssh_profile = self
            .attached_selected_terminal()
            .and_then(|tab| tab.ssh_profile_for_navigation());
        let active_connection_label = active_ssh_profile.map(|profile| {
            let name = if profile.name.trim().is_empty() {
                terminal_directory::format_host_port(&profile.host, profile.port)
            } else {
                profile.name.clone()
            };
            self.streamer_mode.mask_display(&name)
        });
        let active_connection_has_custom_zoom = active_ssh_profile
            .is_some_and(|profile| self.ssh_view_zoom.has_profile(profile));

        remembered_decisions::DecisionsSnapshot {
            app_close,
            tray_available: self.tray.is_some() && tray::supports_hide_to_tray(),
            skip_tab_close_confirmation: self.skip_tab_close_confirmation,
            paste_policy,
            mouse_summary,
            mouse_modified,
            ssh_quick_menus_enabled: self.appearance.ssh_quick_menus_enabled(),
            ssh_monitoring_enabled: self.appearance.ssh_monitoring_enabled(),
            transfer_batches,
            external_edits,
            ai_enabled: self.ai.is_enabled(),
            ai_policy_allowed: policy.allow_ai_assistant,
            ai_permissions,
            ai_permissions_error: self.ai.permissions_load_error().map(str::to_owned),
            trusted_cert_count: self.cert_trust_ui.entries_snapshot().len(),
            update_policy_allowed: policy.allow_auto_update,
            update_skipped_version,
            update_snoozed_until,
            update_error,
            active_connection_label,
            active_connection_has_custom_zoom,
            has_saved_window_layout: true,
        }
    }

    fn show_remembered_decisions_window(&mut self, ctx: &egui::Context) {
        if !self.remembered_decisions.visible {
            return;
        }
        let snapshot = self.build_decisions_snapshot();
        let actions = self
            .remembered_decisions
            .show(ctx, &snapshot, |ui| {
                self.cert_trust_ui
                    .show_embedded(ui, None, None, "decisions-certs");
            });
        self.cert_trust_ui
            .show_confirm_dialog(ctx, "decisions-certs");
        for action in actions {
            self.execute_decision_action(ctx, action);
        }
    }

    fn execute_decision_action(
        &mut self,
        ctx: &egui::Context,
        action: remembered_decisions::DecisionAction,
    ) {
        self.remembered_decisions.error_message = None;
        self.remembered_decisions.status_message = None;
        match action {
            remembered_decisions::DecisionAction::SetAppClose(choice) => {
                let next = match choice {
                    remembered_decisions::AppCloseChoice::Ask => None,
                    remembered_decisions::AppCloseChoice::Tray => Some(ClosePreference::Tray),
                    remembered_decisions::AppCloseChoice::Exit => Some(ClosePreference::Exit),
                };
                match self
                    .close_preference_snapshot
                    .save("application-close.json", &next)
                {
                    Ok(()) => {
                        self.close_preference = next;
                        if next.is_none() {
                            self.decision_undo_banner = None;
                        }
                    }
                    Err(err) => {
                        let msg = crate::tr_format!("msg.9f5f493870943b68", error = err);
                        self.remembered_decisions.error_message = Some(msg.clone());
                        self.error = msg;
                    }
                }
            }
            remembered_decisions::DecisionAction::SetSkipTabClose(skip) => {
                match storage::save("terminal-tab-close.json", &skip) {
                    Ok(()) => {
                        self.skip_tab_close_confirmation = skip;
                        if !skip {
                            self.decision_undo_banner = None;
                        }
                    }
                    Err(err) => {
                        let msg = crate::tr_format!("msg.9f5f493870943b68", error = err);
                        self.remembered_decisions.error_message = Some(msg.clone());
                        self.error = msg;
                    }
                }
            }
            remembered_decisions::DecisionAction::SetPastePolicy(mode) => {
                let policy = match mode {
                    remembered_decisions::PastePolicyChoice::AskOnAnyNewline => {
                        paste_guard::PasteNewlinePolicy::AskOnAnyNewline
                    }
                    remembered_decisions::PastePolicyChoice::AskOnMultipleLines => {
                        paste_guard::PasteNewlinePolicy::AskOnMultipleLines
                    }
                    remembered_decisions::PastePolicyChoice::SkipOrdinaryPrompt => {
                        paste_guard::PasteNewlinePolicy::SkipOrdinaryPrompt
                    }
                };
                if let Err(err) = self.appearance.set_paste_newline_policy(policy) {
                    let msg = crate::tr_format!("msg.9f5f493870943b68", error = err);
                    self.remembered_decisions.error_message = Some(msg.clone());
                    self.error = msg;
                }
            }
            remembered_decisions::DecisionAction::SetSshMonitoring(enabled) => {
                if let Err(err) = self.appearance.try_set_ssh_monitoring_enabled(enabled) {
                    let msg = crate::tr_format!("msg.9f5f493870943b68", error = err);
                    self.remembered_decisions.error_message = Some(msg.clone());
                    self.error = msg;
                } else {
                    sftp::workspace_set_monitoring_enabled(enabled);
                }
            }
            remembered_decisions::DecisionAction::OpenAppearanceTerminalSettings => {
                self.appearance.open_terminal_input_settings();
                ui_dialogs::Window::new(navigation_menu::Setting::Appearance.key())
                    .focus_existing(ctx);
            }
            remembered_decisions::DecisionAction::ResetTransferBatch(batch_id) => {
                let _ = self.files.reset_conflict_batch_policy(batch_id);
            }
            remembered_decisions::DecisionAction::ReopenExternalEditDialog(edit_id) => {
                if let Err(err) = self.files.reopen_external_edit_dialog(edit_id) {
                    let msg = format!("{err:#}");
                    self.remembered_decisions.error_message = Some(msg.clone());
                    self.error = msg;
                }
            }
            remembered_decisions::DecisionAction::RecheckExternalEdit(edit_id) => {
                if let Err(err) = self.files.recheck_external_edit(edit_id) {
                    let msg = format!("{err:#}");
                    self.remembered_decisions.error_message = Some(msg.clone());
                    self.error = msg;
                }
            }
            remembered_decisions::DecisionAction::SaveExternalEditCopy(edit_id) => {
                if let Err(err) = self.files.save_external_edit_local_copy(edit_id, None) {
                    let msg = format!("{err:#}");
                    self.remembered_decisions.error_message = Some(msg.clone());
                    self.error = msg;
                }
            }
            remembered_decisions::DecisionAction::DiscardExternalEdit(edit_id) => {
                let _ = self.files.discard_external_edit(edit_id);
            }
            remembered_decisions::DecisionAction::RevokeAiPermission { scope, kind } => {
                let ai_kind = match kind {
                    remembered_decisions::AiPermissionTargetKind::ContextSend => {
                        ai_assistant::AiPermissionKind::ContextSend
                    }
                    remembered_decisions::AiPermissionTargetKind::TerminalCommand => {
                        ai_assistant::AiPermissionKind::TerminalCommand
                    }
                    remembered_decisions::AiPermissionTargetKind::Both => {
                        ai_assistant::AiPermissionKind::Both
                    }
                };
                if let Err(err) = self.ai.reset_permission(&scope, ai_kind) {
                    let msg = format!("{err:#}");
                    self.remembered_decisions.error_message = Some(msg.clone());
                    self.error = msg;
                }
            }
            remembered_decisions::DecisionAction::OpenAiSettings => {
                if enterprise_policy::current().allow_ai_assistant {
                    open_window(
                        ctx,
                        &mut self.ai.settings_visible,
                        ui_dialogs::Window::new("msg.de885e7fab91760a")
                            .id(egui::Id::new("ai-settings")),
                    );
                }
            }
            remembered_decisions::DecisionAction::OpenKnownHosts => {
                self.known_hosts.open();
                ui_dialogs::Window::new("msg.45c0ac83a98580ef")
                    .id(egui::Id::new("known-hosts-manager"))
                    .focus_existing(ctx);
            }
            remembered_decisions::DecisionAction::ResetUpdateSuppression => {
                #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                if let Err(err) = self.app_update.clear_skip_and_snooze() {
                    let msg = format!("{err:#}");
                    self.remembered_decisions.error_message = Some(msg.clone());
                    self.error = msg;
                }
            }
            remembered_decisions::DecisionAction::CheckUpdatesNow => {
                #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                if enterprise_policy::current().allow_auto_update {
                    self.app_update.check_now(ctx);
                }
            }
            remembered_decisions::DecisionAction::OpenVaultSettings => {
                let id = self.vault.window_id();
                self.vault.open_settings();
                ui_dialogs::Window::new(navigation_menu::Setting::Vault.key())
                    .id(id)
                    .focus_existing(ctx);
            }
            remembered_decisions::DecisionAction::ResetActiveConnectionZoom => {
                let profile = self
                    .attached_selected_terminal()
                    .and_then(|tab| tab.ssh_profile_for_navigation().cloned());
                if let Some(profile) = profile {
                    self.ssh_view_zoom.reset_profile(&profile);
                    if let Some(tab) = self.tabs.get_mut(self.selected) {
                        tab.font_zoom = None;
                    }
                    self.remembered_decisions.status_message =
                        Some(crate::i18n::text("msg.662be1d66c73eb57").to_owned());
                }
            }
            remembered_decisions::DecisionAction::ResetWindowLayout => {
                let fresh = root_window::State::default();
                match fresh.save() {
                    Ok(()) => {
                        self.root_window_state = fresh;
                        ui_dialogs::reset_window_placement(remembered_decisions::WINDOW_ID_SALT);
                        self.remembered_decisions.status_message =
                            Some(crate::i18n::text("msg.e7e34c7fa4fda39f").to_owned());
                    }
                    Err(err) => {
                        let msg = crate::tr_format!("msg.9f5f493870943b68", error = err);
                        self.remembered_decisions.error_message = Some(msg.clone());
                        self.error = msg;
                    }
                }
            }
            remembered_decisions::DecisionAction::RestoreOrdinaryPrompts => {
                let mut errors = Vec::new();
                if self.close_preference.is_some() {
                    match self
                        .close_preference_snapshot
                        .save("application-close.json", &None::<ClosePreference>)
                    {
                        Ok(()) => self.close_preference = None,
                        Err(err) => errors.push(err.to_string()),
                    }
                }
                if self.skip_tab_close_confirmation {
                    match storage::save("terminal-tab-close.json", &false) {
                        Ok(()) => self.skip_tab_close_confirmation = false,
                        Err(err) => errors.push(err.to_string()),
                    }
                }
                if self.appearance.paste_newline_policy()
                    != paste_guard::PasteNewlinePolicy::AskOnAnyNewline
                {
                    if let Err(err) = self
                        .appearance
                        .set_paste_newline_policy(paste_guard::PasteNewlinePolicy::AskOnAnyNewline)
                    {
                        errors.push(err);
                    }
                }
                #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                if enterprise_policy::current().allow_auto_update
                    && self.app_update.has_suppressed_notification()
                {
                    if let Err(err) = self.app_update.clear_skip_and_snooze() {
                        errors.push(format!("{err:#}"));
                    }
                }
                self.decision_undo_banner = None;
                if !errors.is_empty() {
                    let msg = crate::tr_format!(
                        "msg.9f5f493870943b68",
                        error = errors.join("; ")
                    );
                    self.remembered_decisions.error_message = Some(msg.clone());
                    self.error = msg;
                }
            }
        }
    }

    fn show_link_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some((tab_id, owner_viewport, link, action)) = self.pending_link_confirm.clone() else {
            return;
        };
        let title_key = match &action {
            terminal_links::LinkAction::ConfirmExternal { .. } => "msg.36dacb1c07e570e7",
            terminal_links::LinkAction::OpenInQuasar { .. } => "msg.c91e5984997f6254",
            terminal_links::LinkAction::RevealLocalFileConfirm { .. } => "msg.d93113e6ad54db76",
            terminal_links::LinkAction::CopyOnlyRefused { .. } => "msg.7cf7cb344c1f2ed4",
            terminal_links::LinkAction::OpenExternal(_) => "msg.36dacb1c07e570e7",
        };
        let mut open = true;
        let mut proceed = false;
        let mut copy_only = false;
        let mut cancel = false;
        ui_dialogs::Window::new(title_key)
            .id(egui::Id::new("terminal-link-confirm-dialog"))
            .owner(owner_viewport)
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(true)
            .default_size([480.0, 220.0])
            .show(ctx, |ui| {
                match &action {
                    terminal_links::LinkAction::ConfirmExternal { uri, host, reason } => {
                        let reason_key = match reason {
                            terminal_links::ConfirmReason::SpoofedDomain => "msg.aa61126265e1d7bf",
                            terminal_links::ConfirmReason::LongAuthority
                            | terminal_links::ConfirmReason::SuspiciousAuthorityChars => {
                                "msg.929842661478e0a9"
                            }
                            terminal_links::ConfirmReason::PlainTextUrl => "msg.36dacb1c07e570e7",
                        };
                        ui.add(egui::Label::new(crate::i18n::text(reason_key)).wrap());
                        if !host.is_empty() {
                            ui.strong(host);
                        }
                        ui.add(egui::Label::new(egui::RichText::new(uri).monospace()).wrap());
                    }
                    terminal_links::LinkAction::OpenInQuasar { uri, .. } => {
                        ui.add(egui::Label::new(egui::RichText::new(uri).monospace()).wrap());
                    }
                    terminal_links::LinkAction::RevealLocalFileConfirm { path } => {
                        ui.add(egui::Label::new(egui::RichText::new(path).monospace()).wrap());
                    }
                    terminal_links::LinkAction::CopyOnlyRefused { uri, reason } => {
                        let reason_key = match reason {
                            terminal_links::RefusalReason::AirgappedPolicy
                            | terminal_links::RefusalReason::PolicyBlockedProtocol => {
                                "msg.b24f354abbfff272"
                            }
                            _ => "msg.7cf7cb344c1f2ed4",
                        };
                        ui.add(egui::Label::new(crate::i18n::text(reason_key)).wrap());
                        ui.add(egui::Label::new(egui::RichText::new(uri).monospace()).wrap());
                    }
                    terminal_links::LinkAction::OpenExternal(uri) => {
                        ui.add(egui::Label::new(egui::RichText::new(uri).monospace()).wrap());
                    }
                }
                ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    copy_only = ui
                        .button(crate::i18n::text("msg.e7738e2cb98ec6db"))
                        .clicked();
                    if !matches!(action, terminal_links::LinkAction::CopyOnlyRefused { .. }) {
                        proceed = ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.36b4c0b07f08c596"),
                        )
                        .clicked();
                    }
                });
                if !matches!(action, terminal_links::LinkAction::CopyOnlyRefused { .. })
                    && !cancel
                    && !copy_only
                    && !proceed
                    && ui_widgets::modal_enter_pressed(ui)
                {
                    proceed = true;
                }
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || !open || cancel {
            self.pending_link_confirm = None;
            self.restore_terminal_viewport_focus(ctx, owner_viewport, Some(tab_id));
            return;
        }
        if copy_only {
            ui_widgets::copy_text_with_toast(ctx, link.uri);
            self.pending_link_confirm = None;
            self.restore_terminal_viewport_focus(ctx, owner_viewport, Some(tab_id));
            return;
        }
        if proceed {
            self.pending_link_confirm = None;
            self.restore_terminal_viewport_focus(ctx, owner_viewport, Some(tab_id));
            match action {
                terminal_links::LinkAction::OpenExternal(uri)
                | terminal_links::LinkAction::ConfirmExternal { uri, .. } => {
                    if let Err(err) = open::that_detached(&uri) {
                        self.error = err.to_string();
                    }
                }
                terminal_links::LinkAction::OpenInQuasar { uri, .. } => {
                    match connection_link::QuickTarget::parse(&uri) {
                        Ok(target) => self.launch_quick_target(ctx, target),
                        Err(err) => self.error = format!("{err:#}"),
                    }
                }
                terminal_links::LinkAction::RevealLocalFileConfirm { path } => {
                    let target = std::path::Path::new(&path);
                    let folder = target.parent().unwrap_or(target);
                    if let Err(err) = open::that_detached(folder) {
                        self.error = err.to_string();
                    }
                }
                terminal_links::LinkAction::CopyOnlyRefused { .. } => {}
            }
        }
    }

    fn show_prod_close_dialog(&mut self, ctx: &egui::Context) {
        let Some(targets) = self.pending_prod_close.clone() else {
            return;
        };
        let rdp_entries = self.rdp.tab_entries();
        let headers: Vec<String> = targets
            .iter()
            .filter_map(|target| match target {
                ProdCloseTarget::Terminal(id) => {
                    self.tabs.iter().find(|t| t.id == *id).map(|tab| {
                        if let Some(profile) = tab.ssh_profile_for_navigation() {
                            format!("[PROD] {}@{}", profile.user, profile.host)
                        } else {
                            format!("[PROD] {}", tab.tab_title())
                        }
                    })
                }
                ProdCloseTarget::Rdp(rdp_id) => rdp_entries
                    .iter()
                    .find(|(id, _, _, _)| id == rdp_id)
                    .map(|(_, title, _, _)| format!("[PROD] {title}")),
            })
            .collect();
        if headers.is_empty() {
            self.pending_prod_close = None;
            return;
        }
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        let mut escape = false;
        ui_dialogs::Window::new("msg.2082eff66ecf9f69")
            .id(egui::Id::new("prod-close-confirmation"))
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.ctx().input_mut(|input| {
                    input.events.retain(|event| {
                        !matches!(
                            event,
                            egui::Event::Key {
                                key: egui::Key::Enter,
                                ..
                            }
                        )
                    });
                });
                escape |= ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
                egui::Frame::none()
                    .fill(Color32::from_rgb(86, 18, 18))
                    .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                    .rounding(4.0)
                    .show(ui, |ui| {
                        for header in &headers {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(header)
                                        .strong()
                                        .color(Color32::from_rgb(255, 220, 220)),
                                )
                                .wrap(),
                            );
                        }
                    });
                ui.add_space(6.0);
                ui.add(egui::Label::new(crate::i18n::text("msg.fdf1c3ccbd97bf63")).wrap());
                ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    confirm = ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.42e5d3ea2e63f365"),
                    )
                    .clicked();
                });
            });
        if escape || ctx.input(|i| i.key_pressed(egui::Key::Escape)) || !open || cancel {
            self.pending_prod_close = None;
        } else if confirm {
            self.pending_prod_close = None;
            for target in targets {
                match target {
                    ProdCloseTarget::Terminal(id) => self.close_terminal_tab(id),
                    ProdCloseTarget::Rdp(rdp_id) => self.close_rdp_tab_by_id(rdp_id),
                }
            }
        }
    }

    fn show_broadcast_prod_dialog(&mut self, ctx: &egui::Context) {
        if !self.pending_broadcast_prod_confirm {
            return;
        }
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        let mut escape = false;
        ui_dialogs::Window::new("msg.d05b6283b10f7119")
            .id(egui::Id::new("broadcast-prod-confirm"))
            .open(&mut open)
            .modal(true)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.ctx().input_mut(|input| {
                    input.events.retain(|event| {
                        !matches!(
                            event,
                            egui::Event::Key {
                                key: egui::Key::Enter,
                                ..
                            }
                        )
                    });
                });
                escape |= ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
                egui::Frame::none()
                    .fill(Color32::from_rgb(86, 18, 18))
                    .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                    .rounding(4.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::i18n::text("msg.d05b6283b10f7119"))
                                    .strong()
                                    .color(Color32::from_rgb(255, 220, 220)),
                            )
                            .wrap(),
                        );
                    });
                ui_widgets::dialog_actions(ui, |ui| {
                    cancel = ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked();
                    confirm = ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.42e5d3ea2e63f365"),
                    )
                    .clicked();
                });
            });
        if escape || ctx.input(|i| i.key_pressed(egui::Key::Escape)) || !open || cancel {
            self.pending_broadcast_prod_confirm = false;
        } else if confirm {
            self.pending_broadcast_prod_confirm = false;
            self.broadcast_include_prod = true;
        }
    }

    fn register_known_streamer_identities(&self) {
        streamer_mode::register_known_hosts(self.sessions.iter().map(|s| s.host.as_str()));
        streamer_mode::register_known_users(self.sessions.iter().map(|s| s.user.as_str()));
        let others = self.other_saved_entries();
        streamer_mode::register_known_hosts(others.iter().map(|e| e.address.as_str()));
    }

    fn record_diagnostic_message(&mut self, msg: String) {
        if !msg.trim().is_empty() {
            self.diagnostic_recent_messages.push_back(msg);
            while self.diagnostic_recent_messages.len() > 256 {
                self.diagnostic_recent_messages.pop_front();
            }
        }
    }

    fn focus_terminal_tab_by_id(&mut self, ctx: &egui::Context, tab_id: u64) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        if self.active_rdp_tab.take().is_some() {
            self.rdp.release_all_input();
        }
        let target_vp = if self.detached_tabs.contains(&tab_id) {
            ui_dialogs::Window::new_display("")
                .id(egui::Id::new(("detached-terminal-window", tab_id)))
                .viewport_id()
        } else {
            self.selected = idx;
            egui::ViewportId::ROOT
        };
        self.tabs[idx].mark_output_read();
        self.tabs[idx].mark_activity_seen();
        self.tabs[idx].reconnected_attention = false;
        self.tab_trigger_highlights.remove(&tab_id);
        ctx.send_viewport_cmd_to(target_vp, egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(target_vp, egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(target_vp, egui::ViewportCommand::Focus);
        true
    }

    fn poll_runtime_ctl(&mut self, ctx: &egui::Context) {
        let Some(server) = self.ctl_server.take() else {
            return;
        };
        let handled = if let Some(mailbox) = self.instance_mailbox.as_ref() {
            let pending = mailbox.ctl_pending_flag();
            server.poll_if_pending(&pending, runtime_ctl::DualClockStamp::now(), |command| {
                self.handle_ctl_command(ctx, command)
            })
        } else {
            server.poll_and_handle(runtime_ctl::DualClockStamp::now(), |command| {
                self.handle_ctl_command(ctx, command)
            })
        };
        self.ctl_server = Some(server);
        if handled > 0 {
            ctx.request_repaint();
        }
    }

    fn resolve_ctl_tab_index(&self, tab: &str) -> Option<usize> {
        let needle = tab.trim();
        if needle.is_empty() {
            return None;
        }
        if let Ok(id) = needle.parse::<u64>() {
            if let Some(idx) = self.tabs.iter().position(|t| t.id == id) {
                return Some(idx);
            }
        }
        self.tabs
            .iter()
            .position(|t| t.title.eq_ignore_ascii_case(needle))
    }

    fn handle_ctl_command(
        &mut self,
        ctx: &egui::Context,
        command: runtime_ctl::CtlCommand,
    ) -> runtime_ctl::CtlResponse {
        let policy = enterprise_policy::current();
        if !policy.local_cli_ctl {
            return runtime_ctl::CtlResponse::err(
                "",
                runtime_ctl::EXIT_CODE_POLICY_DISABLED,
                runtime_ctl::PolicyDisabledError.to_string(),
            );
        }
        match command {
            runtime_ctl::CtlCommand::ListTabs { .. } => {
                let mut resp = runtime_ctl::CtlResponse::ok("");
                resp.tabs = Some(
                    self.tabs
                        .iter()
                        .enumerate()
                        .map(|(idx, tab)| runtime_ctl::CtlTabInfo {
                            id: tab.id.to_string(),
                            title: self.streamer_mode.mask_display(&tab.title),
                            active: idx == self.selected && self.active_rdp_tab.is_none(),
                        })
                        .collect(),
                );
                resp
            }
            runtime_ctl::CtlCommand::NewTab { cwd, ssh } => {
                let spawned = if let Some(ssh_target) = ssh {
                    if !policy.allow_ssh {
                        return runtime_ctl::CtlResponse::err(
                            "",
                            runtime_ctl::EXIT_CODE_POLICY_DISABLED,
                            crate::i18n::text("msg.596ebff47c93b467"),
                        );
                    }
                    let needle = ssh_target.trim();
                    match self
                        .sessions
                        .iter()
                        .find(|s| {
                            s.name.eq_ignore_ascii_case(needle)
                                || s.host.eq_ignore_ascii_case(needle)
                        })
                        .cloned()
                    {
                        Some(profile) => self.ssh_terminal(profile),
                        None => Err(anyhow::anyhow!("SSH profile not found")),
                    }
                } else {
                    let mut cmd = terminal::local_command();
                    let dir_result = if let Some(dir) = cwd.as_deref().filter(|d| !d.trim().is_empty())
                    {
                        cmd.cwd(dir);
                        Ok(())
                    } else {
                        terminal::apply_local_home(&mut cmd, false)
                    };
                    dir_result.and_then(|()| {
                        let mut term = Terminal::spawn(
                            crate::i18n::text("msg.25e6167fd50c87a3").into(),
                            cmd,
                        )?;
                        term.mark_restorable_local();
                        Ok(term)
                    })
                };
                match spawned {
                    Ok(term) => {
                        let tab_id = term.id.to_string();
                        self.push_terminal(term);
                        let mut resp = runtime_ctl::CtlResponse::ok("");
                        resp.tab_id = Some(tab_id);
                        resp
                    }
                    Err(err) => runtime_ctl::CtlResponse::err("", 1, format!("{err:#}")),
                }
            }
            runtime_ctl::CtlCommand::Split {
                direction,
                cwd,
                tab,
            } => {
                let primary_idx = tab
                    .as_deref()
                    .and_then(|t| self.resolve_ctl_tab_index(t))
                    .unwrap_or(self.selected);
                let Some(primary_id) = self.tabs.get(primary_idx).map(|t| t.id) else {
                    return runtime_ctl::CtlResponse::err("", 1, "No active tab to split");
                };
                let mut cmd = terminal::local_command();
                let dir_result = if let Some(dir) = cwd.as_deref().filter(|d| !d.trim().is_empty())
                {
                    cmd.cwd(dir);
                    Ok(())
                } else {
                    terminal::apply_local_home(&mut cmd, false)
                };
                let secondary_id = match dir_result.and_then(|()| {
                    let mut term = Terminal::spawn(
                        crate::i18n::text("msg.25e6167fd50c87a3").into(),
                        cmd,
                    )?;
                    term.mark_restorable_local();
                    Ok(term)
                }) {
                    Ok(term) => {
                        let id = term.id;
                        self.push_terminal(term);
                        id
                    }
                    Err(err) => {
                        return runtime_ctl::CtlResponse::err("", 1, format!("{err:#}"));
                    }
                };
                let layout = match direction.trim().to_ascii_lowercase().as_str() {
                    "vertical" | "stacked" | "bottom" | "down" => SplitLayout::Stacked,
                    "grid" | "2x2" => SplitLayout::Grid2x2,
                    "1+2" => SplitLayout::OnePlusTwo,
                    "2+1" => SplitLayout::TwoPlusOne,
                    _ => SplitLayout::SideBySide,
                };
                if let Some(ms) = &mut self.multi_split {
                    if ms.add_pane_id(secondary_id) {
                        if ms.active_pane_count() == 3
                            && matches!(
                                ms.layout,
                                SplitLayout::Auto | SplitLayout::SideBySide | SplitLayout::Stacked
                            )
                        {
                            ms.layout = SplitLayout::OnePlusTwo;
                        } else if ms.active_pane_count() >= 4 {
                            ms.layout = SplitLayout::Grid2x2;
                        }
                        self.split_layout = ms.layout;
                    }
                } else {
                    let ms = workspace_tabs::MultiSplit::with_tab_ids(
                        vec![primary_id, secondary_id],
                        layout,
                    );
                    self.split_layout = layout;
                    self.multi_split = Some(ms);
                }
                self.split_tabs = Some([primary_id, secondary_id]);
                let mut resp = runtime_ctl::CtlResponse::ok("");
                resp.tab_id = Some(secondary_id.to_string());
                resp
            }
            runtime_ctl::CtlCommand::Focus { tab } => {
                let Some(idx) = self.resolve_ctl_tab_index(&tab) else {
                    return runtime_ctl::CtlResponse::err("", 1, "Target tab not found");
                };
                let tab_id = self.tabs[idx].id;
                let _ = self.focus_terminal_tab_by_id(ctx, tab_id);
                let mut resp = runtime_ctl::CtlResponse::ok("");
                resp.tab_id = Some(tab_id.to_string());
                resp
            }
            runtime_ctl::CtlCommand::Notify { message, tab } => {
                let clean_msg = terminal_activity::sanitize_tab_title(&message);
                let target_idx = tab
                    .as_deref()
                    .and_then(|t| self.resolve_ctl_tab_index(t))
                    .or_else(|| (!self.tabs.is_empty()).then_some(self.selected));
                self.message_log.push(clean_msg.clone());
                self.record_diagnostic_message(clean_msg.clone());
                if let (Some(tray), Some(idx)) = (&mut self.tray, target_idx) {
                    if let Some(t) = self.tabs.get(idx) {
                        let safe_title = terminal_activity::sanitize_tab_title(
                            &self.streamer_mode.mask_display(&t.title),
                        );
                        let _ = tray.notify_tab(t.id, &safe_title, &clean_msg, 0);
                    }
                }
                let mut resp = runtime_ctl::CtlResponse::ok("");
                resp.tab_id = target_idx.and_then(|i| self.tabs.get(i).map(|t| t.id.to_string()));
                resp.message = Some(clean_msg);
                resp
            }
            runtime_ctl::CtlCommand::Paste { tab, text } => {
                let plan = match runtime_ctl::prepare_ctl_paste(&tab, &text, &policy) {
                    Ok(plan) => plan,
                    Err(err) => {
                        return runtime_ctl::CtlResponse::err(
                            "",
                            runtime_ctl::exit_code_for_error(&err),
                            format!("{err:#}"),
                        );
                    }
                };
                let Some(idx) = self.resolve_ctl_tab_index(&plan.tab) else {
                    return runtime_ctl::CtlResponse::err("", 1, "Target tab not found");
                };
                let target_id = self.tabs[idx].id;
                let is_prod = self.tab_is_prod(&self.tabs[idx]);
                let owner_viewport = if self.detached_tabs.contains(&target_id) {
                    ui_dialogs::Window::new_display("")
                        .id(egui::Id::new(("detached-terminal-window", target_id)))
                        .viewport_id()
                } else {
                    egui::ViewportId::ROOT
                };
                self.pending_paste = Some(paste_guard::PendingPaste {
                    text: plan.sanitized_text,
                    analysis: plan.analysis,
                    is_prod,
                    broadcast: false,
                });
                self.pending_paste_target = Some(target_id);
                self.pending_paste_viewport = Some(owner_viewport);
                let mut resp = runtime_ctl::CtlResponse::ok("");
                resp.tab_id = Some(target_id.to_string());
                resp
            }
        }
    }

    fn poll_network_watch(&mut self, ctx: &egui::Context) {
        let mut changed = false;
        if let Some(rx) = &self.network_watch_rx {
            while rx.try_recv().is_ok() {
                self.network_change_count = self.network_change_count.saturating_add(1);
                changed = true;
            }
        }
        if changed {
            let now = std::time::Instant::now();
            for pending in self.auto_reconnect_pending.values_mut() {
                pending.next_attempt_at = now;
            }
            ctx.request_repaint();
        }
    }

    fn export_diagnostic_bundle(&mut self) {
        self.diagnostic_export_pick_requested = true;
    }

    fn poll_diagnostic_export(&mut self, ctx: &egui::Context) {
        if self.diagnostic_export_pick_requested {
            self.diagnostic_export_pick_requested = false;
            if let (Some(owner), Some(broker)) = (
                ui_dialogs::owner_identity(ctx, egui::ViewportId::ROOT),
                self.file_picker_broker.as_mut(),
            ) {
                broker.activate_owner(owner);
                let dir = directories::BaseDirs::new()
                    .map(|dirs| dirs.home_dir().to_path_buf())
                    .unwrap_or_default();
                let req = file_picker::Request {
                    id: egui::Id::new("diagnostic-zip-save-picker"),
                    owner: egui::ViewportId::ROOT,
                    title: Some("msg.c605145f91a3c867"),
                    mode: file_picker::Mode::SaveFile,
                    directory: dir,
                    suggested_name: std::ffi::OsString::from("quasar-diagnostic-bundle.zip"),
                    filters: vec![file_picker::Filter {
                        label: "ZIP".into(),
                        extensions: vec!["zip".into()],
                    }],
                };
                let opts = file_picker::Options {
                    exclusive_save: true,
                    ..Default::default()
                };
                match broker.client().submit_with_options(req, owner, opts) {
                    Ok(ticket) => {
                        self.diagnostic_export_picker = Some((ticket, owner));
                    }
                    Err(err) => {
                        self.error = format!("{err:?}");
                    }
                }
            }
        }
        if let Some((ticket, owner)) = &self.diagnostic_export_picker {
            if let Some(reply) = ticket.try_take() {
                let owner_live = ui_dialogs::owner_identity_live(ctx, *owner);
                self.diagnostic_export_picker = None;
                if owner_live {
                    match reply {
                        file_picker_broker::Reply::Selected(selection) => {
                            if let Some(target) = selection.paths.into_iter().next() {
                                let policy = enterprise_policy::current();
                                let app_info = format!(
                                    "version={}\nos={}\narch={}\ntabs={}\nnetwork_changes={}\n",
                                    env!("QUASAR_RELEASE_VERSION"),
                                    std::env::consts::OS,
                                    std::env::consts::ARCH,
                                    self.tabs.len(),
                                    self.network_change_count,
                                );
                                let policy_info = format!(
                                    "managed={}\npreset={:?}\nlocal_cli_ctl={}\nallow_winrm={}\n",
                                    policy.managed,
                                    policy.preset,
                                    policy.local_cli_ctl,
                                    policy.allow_winrm,
                                );
                                let input = diagnostic_bundle::DiagnosticBundleInput {
                                    app_info,
                                    policy_info,
                                    connection_error_log: self
                                        .connection_error_log
                                        .diagnostic_log_snapshot(),
                                    message_log: self
                                        .diagnostic_recent_messages
                                        .iter()
                                        .cloned()
                                        .collect(),
                                    update_protocol_log: None,
                                    update_protocol_log_path: storage::path("update-protocol.log")
                                        .ok(),
                                    extra_hosts: self
                                        .sessions
                                        .iter()
                                        .map(|s| s.host.clone())
                                        .filter(|h| !h.trim().is_empty())
                                        .collect(),
                                    readme: None,
                                };
                                let (tx, rx) = std::sync::mpsc::channel();
                                let ctx_wake = ctx.clone();
                                if let Err(err) = std::thread::Builder::new()
                                    .name("diagnostic-zip-export".into())
                                    .spawn(move || {
                                        let outcome = input
                                            .write_zip_exclusive(&target)
                                            .map(|_| target)
                                            .map_err(|e| format!("{e:#}"));
                                        let _ = tx.send(outcome);
                                        ctx_wake.request_repaint();
                                    })
                                {
                                    self.error = err.to_string();
                                } else {
                                    self.diagnostic_export_rx = Some(rx);
                                }
                            }
                        }
                        file_picker_broker::Reply::Failed(err) => {
                            self.error = err.to_string();
                        }
                        file_picker_broker::Reply::Cancelled => {}
                    }
                }
            }
        }
        if let Some(rx) = &self.diagnostic_export_rx {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    self.diagnostic_export_rx = None;
                    let msg = crate::tr_format!("msg.38205bd5ef38fdeb", path = path.display());
                    self.diagnostic_export_status = Some(msg.clone());
                    self.message_log.push(msg.clone());
                    self.record_diagnostic_message(msg.clone());
                    ui_widgets::success_message(ctx, msg);
                }
                Ok(Err(err)) => {
                    self.diagnostic_export_rx = None;
                    self.error = err;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.diagnostic_export_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    pub(crate) fn snippets_store_ref(&self) -> &saved_snippets::SnippetStore {
        &self.snippets_controller.store
    }

    fn build_snippet_target_info(&self, tab_id: u64) -> Option<saved_snippets::SnippetTargetInfo> {
        let tab = self.tabs.iter().find(|t| t.id == tab_id && !t.ended)?;
        let env_registry = self.appearance.env_registry();
        let is_prod = env_registry.is_prod(tab.environment());
        let host = tab
            .ssh_profile_for_navigation()
            .map(|p| terminal_directory::format_host_port(&p.host, p.port));
        Some(saved_snippets::SnippetTargetInfo {
            tab_id: tab.id,
            tab_label: self.streamer_mode.mask_display(&tab.tab_title()),
            host,
            environment: tab.environment().to_owned(),
            is_prod,
            detached: self.detached_tabs.contains(&tab.id),
        })
    }

    fn available_snippet_targets(&self) -> Vec<saved_snippets::SnippetTargetChoice> {
        let env_registry = self.appearance.env_registry();
        self.tabs
            .iter()
            .filter(|tab| !tab.ended)
            .map(|tab| {
                let host = tab
                    .ssh_profile_for_navigation()
                    .map(|p| terminal_directory::format_host_port(&p.host, p.port));
                saved_snippets::SnippetTargetChoice {
                    tab_id: tab.id,
                    label: self.streamer_mode.mask_display(&tab.tab_title()),
                    host,
                    environment: tab.environment().to_owned(),
                    is_prod: env_registry.is_prod(tab.environment()),
                    detached: self.detached_tabs.contains(&tab.id),
                }
            })
            .collect()
    }

    pub(crate) fn open_snippets_for_tab(&mut self, ctx: &egui::Context, tab_id: Option<u64>) {
        if let Some(info) = tab_id.and_then(|id| self.build_snippet_target_info(id)) {
            self.snippets_ui.bind_target(info);
        } else {
            self.snippets_ui.set_unbound();
        }
        self.snippets_ui.reset_confirmation();
        open_window(
            ctx,
            &mut self.snippets_visible,
            ui_dialogs::Window::new("msg.1f438e719794e7a8")
                .id(egui::Id::new("saved-snippets-window")),
        );
    }

    pub(crate) fn open_snippets_for_active_target(&mut self, ctx: &egui::Context) {
        let active_id = self
            .attached_selected_terminal()
            .filter(|t| !t.ended)
            .map(|t| t.id);
        self.open_snippets_for_tab(ctx, active_id);
    }

    fn build_host_tools_target(&self, tab_id: u64) -> Option<host_tools::HostToolsTarget> {
        let tab = self.tabs.iter().find(|t| t.id == tab_id && !t.ended)?;
        let eligible = tab.ssh_authenticated() || tab.shell_directory().is_some();
        if !eligible {
            return None;
        }
        let env_registry = self.appearance.env_registry();
        let host = tab
            .ssh_profile_for_navigation()
            .map(|p| terminal_directory::format_host_port(&p.host, p.port));
        Some(host_tools::HostToolsTarget {
            tab_id: tab.id,
            label: self.streamer_mode.mask_display(&tab.tab_title()),
            host,
            environment: tab.environment().to_owned(),
            is_prod: env_registry.is_prod(tab.environment()),
        })
    }

    fn available_host_tools_targets(&self) -> Vec<host_tools::HostToolsTarget> {
        self.tabs
            .iter()
            .filter_map(|t| self.build_host_tools_target(t.id))
            .collect()
    }

    pub(crate) fn open_host_tools_for_tab(&mut self, ctx: &egui::Context, tab_id: Option<u64>) {
        let target = tab_id.and_then(|id| self.build_host_tools_target(id));
        let sm = if target
            .as_ref()
            .is_some_and(|t| self.host_tools_state.bound_tab_id() == Some(t.tab_id))
        {
            self.host_tools_state.service_manager
        } else {
            self.host_tools_pending_req = None;
            host_tools::ServiceManagerKind::Systemd
        };
        let _ = self.host_tools_state.open_for_target(target, sm);
        ui_dialogs::Window::new("msg.773a69332e58c610")
            .id(egui::Id::new("host-tools-window"))
            .focus_existing(ctx);
    }

    pub(crate) fn open_host_tools_for_active_target(&mut self, ctx: &egui::Context) {
        let active_id = self.attached_selected_terminal().map(|t| t.id);
        self.open_host_tools_for_tab(ctx, active_id);
    }

    fn build_port_forwards_target(
        &self,
        tab_id: u64,
    ) -> Option<ssh_port_forward::PortForwardsTarget> {
        let tab = self
            .tabs
            .iter()
            .find(|t| t.id == tab_id && !t.ended && t.ssh_authenticated())?;
        let env_registry = self.appearance.env_registry();
        let host = tab
            .ssh_profile_for_navigation()
            .map(|p| terminal_directory::format_host_port(&p.host, p.port));
        Some(ssh_port_forward::PortForwardsTarget {
            tab_id: tab.id,
            label: self.streamer_mode.mask_display(&tab.tab_title()),
            host,
            environment: tab.environment().to_owned(),
            is_prod: env_registry.is_prod(tab.environment()),
        })
    }

    fn available_port_forwards_targets(&self) -> Vec<ssh_port_forward::PortForwardsTarget> {
        self.tabs
            .iter()
            .filter_map(|t| self.build_port_forwards_target(t.id))
            .collect()
    }

    pub(crate) fn open_port_forwards_for_tab(&mut self, ctx: &egui::Context, tab_id: Option<u64>) {
        let target = tab_id.and_then(|id| self.build_port_forwards_target(id));
        self.port_forwards_state.open_for_target(target);
        ui_dialogs::Window::new("msg.2ff7e733d3b7c878")
            .id(egui::Id::new("ssh-port-forwards-window"))
            .focus_existing(ctx);
    }

    pub(crate) fn open_port_forwards_for_active_target(&mut self, ctx: &egui::Context) {
        let active_id = self.attached_selected_terminal().map(|t| t.id);
        self.open_port_forwards_for_tab(ctx, active_id);
    }

    fn capture_snippet_context_for_bound_tab(
        &mut self,
        target_tab_id: Option<u64>,
    ) -> command_palette::ActiveSnippetContextData {
        let Some(tid) = target_tab_id else {
            return command_palette::ActiveSnippetContextData::default();
        };
        let Some(idx) = self.tabs.iter().position(|t| t.id == tid && !t.ended) else {
            return command_palette::ActiveSnippetContextData::default();
        };
        let env_registry = self.appearance.env_registry().clone();
        let bidi_pref = self.appearance.terminal_bidi();
        let tab = &mut self.tabs[idx];
        let is_prod = env_registry.is_prod(tab.environment());
        let (host, port) = tab
            .ssh_profile_for_navigation()
            .map(|prof| (Some(prof.host.clone()), Some(prof.port)))
            .unwrap_or((None, None));
        let cwd = tab
            .shell_directory()
            .and_then(|dir| dir.path().map(str::to_owned))
            .or_else(|| {
                tab.local_cwd()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .or_else(|| {
                terminal_directory::parse_osc_title_cwd(
                    &tab.parser.callbacks().title,
                    host.as_deref(),
                )
            });
        let alt_screen = tab.parser.screen().alternate_screen();
        let selection = tab.selected_text(bidi_pref && !alt_screen);
        let in_running_process_osc133c = !tab.ended
            && tab
                .parser
                .screen()
                .all_prompt_marks()
                .last()
                .is_some_and(|(_, mark)| {
                    mark.is_output_start()
                        && !mark.is_prompt_after_output()
                        && mark.exit_code.is_none()
                })
            && matches!(
                tab.activity(),
                terminal_activity::TabActivity::Running
                    | terminal_activity::TabActivity::NeedsInput
            );
        command_palette::ActiveSnippetContextData {
            host,
            port,
            cwd,
            selection,
            in_running_process_osc133c,
            is_prod,
            target_tab_index: Some(idx),
        }
    }

    fn sync_snippets_to_consumers(&mut self) {
        self.command_palette
            .set_snippets(self.snippets_controller.store.clone());
        self.run_on_hosts
            .set_snippet_store(self.snippets_controller.store.clone());
    }

    fn show_snippets_window(&mut self, ctx: &egui::Context) {
        if self.snippets_controller.poll(Some(ctx)) {
            self.sync_snippets_to_consumers();
        }
        self.snippets_ui.poll_background_save(ctx);
        if let Some(err) = self.snippets_ui.take_save_error() {
            self.error = err;
        }
        if !self.snippets_visible {
            return;
        }
        if let Some(bound_id) = self.snippets_ui.bound_tab_id() {
            if let Some(fresh_info) = self.build_snippet_target_info(bound_id) {
                self.snippets_ui.bind_target(fresh_info);
            } else {
                self.snippets_ui.on_target_closed(bound_id);
            }
        }
        let available_targets = self.available_snippet_targets();
        let bound_tab_id = self.snippets_ui.bound_tab_id();
        let ctx_data = self.capture_snippet_context_for_bound_tab(bound_tab_id);
        let snippet_ctx = ctx_data.as_snippet_context();
        let prev_rev = self.snippets_controller.revision;
        let mut open = true;
        let mut pending_action = None;
        ui_dialogs::Window::new("msg.1f438e719794e7a8")
            .id(egui::Id::new("saved-snippets-window"))
            .default_width(540.0)
            .open(&mut open)
            .show(ctx, |ui| {
                pending_action = self.snippets_ui.show_with_targets(
                    ui,
                    &mut self.snippets_controller,
                    &snippet_ctx,
                    &available_targets,
                    saved_snippets::SnippetUiMode::TerminalLibrary,
                );
            });
        self.snippets_visible = open;
        if !open {
            self.snippets_ui.set_unbound();
        }
        if self.snippets_controller.revision != prev_rev || self.snippets_ui.take_store_dirty() {
            self.sync_snippets_to_consumers();
        }
        if let Some(action) = pending_action {
            match action {
                saved_snippets::SnippetUiAction::SelectTarget(tab_id) => {
                    if let Some(info) = self.build_snippet_target_info(tab_id) {
                        self.snippets_ui.bind_target(info);
                    }
                }
                saved_snippets::SnippetUiAction::Insert(insertion) => {
                    let Some(target_idx) = ctx_data.target_tab_index else {
                        self.error = crate::i18n::text("msg.2c25291a9fd0d547").to_owned();
                        return;
                    };
                    let payload = if ctx_data.is_prod {
                        insertion.payload.trim_end_matches(['\r', '\n']).to_owned()
                    } else {
                        insertion.payload
                    };
                    self.request_terminal_paste_for(target_idx, payload, false);
                }
                saved_snippets::SnippetUiAction::ApplyCommand(cmd) => {
                    let Some(target_idx) = ctx_data.target_tab_index else {
                        self.error = crate::i18n::text("msg.2c25291a9fd0d547").to_owned();
                        return;
                    };
                    let payload = if ctx_data.is_prod {
                        cmd.trim_end_matches(['\r', '\n']).to_owned()
                    } else {
                        cmd
                    };
                    self.request_terminal_paste_for(target_idx, payload, false);
                }
                saved_snippets::SnippetUiAction::ApplyPlanTemplate { .. }
                | saved_snippets::SnippetUiAction::OpenLibrary => {}
            }
        }
    }

    fn new_asciicast_parser(header: &asciicast::AsciicastHeader) -> vt100::Parser {
        let rows = std::num::NonZeroU16::new(header.height.clamp(4, 200)).unwrap();
        let cols = std::num::NonZeroU16::new(header.width.clamp(20, 400)).unwrap();
        vt100::Parser::new(rows, cols, 2000)
    }

    fn finish_asciicast_recording(
        &mut self,
        ctx: &egui::Context,
        recorder: asciicast::AsciicastRecorder,
    ) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let filename = format!("quasar-recording-{ts}.cast");
        let target = storage::path(&filename)
            .unwrap_or_else(|_| std::env::temp_dir().join(&filename));
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx_wake = ctx.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("asciicast-export".into())
            .spawn(move || {
                let res = match recorder.export_to_file_and_return(&target, true) {
                    Ok(cast_text) => match asciicast::AsciicastPlayer::from_cast_v2(&cast_text) {
                        Ok(player) => AsciicastIoResult::Exported {
                            path: target,
                            cast_text,
                            player,
                        },
                        Err(err) => AsciicastIoResult::Failed(format!("{err:#}")),
                    },
                    Err(err) => AsciicastIoResult::Failed(format!("{err:#}")),
                };
                let _ = tx.send(res);
                ctx_wake.request_repaint();
            })
        {
            self.error = err.to_string();
        } else {
            self.asciicast_io_rx = Some(rx);
        }
    }

    fn poll_asciicast_io(&mut self, ctx: &egui::Context) {
        if let Some((ticket, owner, is_save)) = &self.asciicast_picker {
            if let Some(reply) = ticket.try_take() {
                let owner_live = ui_dialogs::owner_identity_live(ctx, *owner);
                let is_save = *is_save;
                self.asciicast_picker = None;
                if owner_live {
                    match reply {
                        file_picker_broker::Reply::Selected(selection) => {
                            if let Some(path) = selection.paths.into_iter().next() {
                                let (tx, rx) = std::sync::mpsc::channel();
                                let ctx_wake = ctx.clone();
                                if is_save {
                                    if let Some(cast_text) = self.asciicast_last_cast_text.clone() {
                                        if let Err(err) = std::thread::Builder::new()
                                            .name("asciicast-save".into())
                                            .spawn(move || {
                                                let outcome =
                                                    asciicast::export_cast_v2_to_file_from_string(
                                                        &path, &cast_text,
                                                    )
                                                    .map(|()| AsciicastIoResult::Saved { path })
                                                    .unwrap_or_else(|e| {
                                                        AsciicastIoResult::Failed(format!("{e:#}"))
                                                    });
                                                let _ = tx.send(outcome);
                                                ctx_wake.request_repaint();
                                            })
                                        {
                                            self.error = err.to_string();
                                        } else {
                                            self.asciicast_io_rx = Some(rx);
                                        }
                                    }
                                } else if let Err(err) = std::thread::Builder::new()
                                    .name("asciicast-load".into())
                                    .spawn(move || {
                                        let outcome = match std::fs::read_to_string(&path) {
                                            Ok(cast_text) => {
                                                match asciicast::AsciicastPlayer::from_cast_v2(
                                                    &cast_text,
                                                ) {
                                                    Ok(player) => AsciicastIoResult::Loaded {
                                                        cast_text,
                                                        player,
                                                    },
                                                    Err(e) => {
                                                        AsciicastIoResult::Failed(format!("{e:#}"))
                                                    }
                                                }
                                            }
                                            Err(e) => AsciicastIoResult::Failed(e.to_string()),
                                        };
                                        let _ = tx.send(outcome);
                                        ctx_wake.request_repaint();
                                    })
                                {
                                    self.error = err.to_string();
                                } else {
                                    self.asciicast_io_rx = Some(rx);
                                }
                            }
                        }
                        file_picker_broker::Reply::Failed(err) => {
                            self.error = err.to_string();
                        }
                        file_picker_broker::Reply::Cancelled => {}
                    }
                }
            }
        }
        if let Some(rx) = &self.asciicast_io_rx {
            match rx.try_recv() {
                Ok(AsciicastIoResult::Exported {
                    path,
                    cast_text,
                    player,
                }) => {
                    self.asciicast_io_rx = None;
                    let msg = crate::tr_format!("msg.ef9345e09ecc40d5", path = path.display());
                    self.asciicast_export_status = Some(msg.clone());
                    self.message_log.push(msg.clone());
                    self.record_diagnostic_message(msg.clone());
                    ui_widgets::success_message(ctx, msg);
                    self.asciicast_player_parser = Some(Self::new_asciicast_parser(player.header()));
                    self.asciicast_player = Some(player);
                    self.asciicast_last_cast_text = Some(cast_text);
                    self.asciicast_player_last_time = None;
                    self.asciicast_player_visible = true;
                }
                Ok(AsciicastIoResult::Loaded { cast_text, player }) => {
                    self.asciicast_io_rx = None;
                    self.asciicast_player_parser = Some(Self::new_asciicast_parser(player.header()));
                    self.asciicast_player = Some(player);
                    self.asciicast_last_cast_text = Some(cast_text);
                    self.asciicast_player_last_time = None;
                    self.asciicast_player_visible = true;
                }
                Ok(AsciicastIoResult::Saved { path }) => {
                    self.asciicast_io_rx = None;
                    let msg = crate::tr_format!("msg.ef9345e09ecc40d5", path = path.display());
                    self.asciicast_export_status = Some(msg.clone());
                    self.message_log.push(msg.clone());
                    self.record_diagnostic_message(msg.clone());
                    ui_widgets::success_message(ctx, msg);
                }
                Ok(AsciicastIoResult::Failed(err)) => {
                    self.asciicast_io_rx = None;
                    self.error = err;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.asciicast_io_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    fn show_port_forwards_window(&mut self, ctx: &egui::Context) {
        if !self.port_forwards_state.visible {
            return;
        }
        if let Some(bound_id) = self.port_forwards_state.bound_tab_id() {
            if let Some(fresh) = self.build_port_forwards_target(bound_id) {
                let _ = self.port_forwards_state.bind_target(fresh);
            } else {
                self.port_forwards_state.on_target_closed(bound_id);
            }
        }
        let available_targets = self.available_port_forwards_targets();
        let tab_idx = self
            .port_forwards_state
            .bound_tab_id()
            .and_then(|tid| self.tabs.iter().position(|t| t.id == tid && !t.ended && t.ssh_authenticated()));
        let (active_forwards, detected_ports, backend_error, profile_for_save) =
            if let Some(idx) = tab_idx {
                let active = self.tabs[idx].active_port_forwards();
                let detected = self.tabs[idx].detected_remote_ports();
                let err = self.tabs[idx].forward_last_error();
                let prof = self.tabs[idx].ssh_profile_for_navigation().cloned();
                self.port_forwards_state.cached_active_forwards = active.clone();
                self.port_forwards_state.cached_detected_ports = detected.clone();
                (active, detected, err, prof)
            } else {
                (Vec::new(), Vec::new(), None, None)
            };
        let mut open = true;
        let mut pending_cmds: Vec<ssh_port_forward::ForwardCommand> = Vec::new();
        let mut save_to_profile = false;
        let mut chosen_target: Option<ssh_port_forward::PortForwardsTarget> = None;
        let streamer = self.streamer_mode;
        ui_dialogs::Window::new("msg.2ff7e733d3b7c878")
            .id(egui::Id::new("ssh-port-forwards-window"))
            .default_width(580.0)
            .open(&mut open)
            .show(ctx, |ui| {
                if let Some(picked) = ssh_port_forward::PortForwardsPanelState::show_target_picker(
                    ui,
                    &self.port_forwards_state.binding,
                    &available_targets,
                ) {
                    chosen_target = Some(picked);
                }
                ui.separator();
                let has_target = tab_idx.is_some();
                ui.add_enabled_ui(has_target, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut self.port_forwards_state.draft.kind,
                            ssh_port_forward::ForwardKind::Local,
                            format!("-L {}", crate::i18n::text("msg.6bb303b8e5556f8d")),
                        );
                        ui.selectable_value(
                            &mut self.port_forwards_state.draft.kind,
                            ssh_port_forward::ForwardKind::Remote,
                            format!("-R {}", crate::i18n::text("msg.ad00771a8e13ebc7")),
                        );
                        ui.selectable_value(
                            &mut self.port_forwards_state.draft.kind,
                            ssh_port_forward::ForwardKind::DynamicMulti,
                            format!("-D {}", crate::i18n::text("msg.b9acfe6c20b5cf5f")),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui_widgets::field_label(ui, crate::i18n::text("msg.645ba66046ed439c"));
                        ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.port_forwards_state.draft.bind_addr),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui_widgets::field_label(ui, crate::i18n::text("msg.201a0d183c417d44"));
                        ui.add(
                            egui::DragValue::new(&mut self.port_forwards_state.draft.local_port)
                                .range(0..=65535),
                        );
                    });
                    if !matches!(
                        self.port_forwards_state.draft.kind,
                        ssh_port_forward::ForwardKind::DynamicMulti
                    ) {
                        ui.horizontal(|ui| {
                            ui_widgets::field_label(ui, crate::i18n::text("msg.e78099fadd716223"));
                            ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(
                                    &mut self.port_forwards_state.draft.remote_host,
                                ),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui_widgets::field_label(ui, crate::i18n::text("msg.bacf1985c055d7ea"));
                            ui.add(
                                egui::DragValue::new(&mut self.port_forwards_state.draft.remote_port)
                                    .range(1..=65535),
                            );
                        });
                    }
                    ui.checkbox(
                        &mut self.port_forwards_state.draft.auto_start,
                        crate::i18n::text("msg.83aa7d3290f970ad"),
                    );
                    let lan_bind =
                        ssh_port_forward::is_lan_bind_addr(&self.port_forwards_state.draft.bind_addr);
                    if lan_bind {
                        ui.colored_label(
                            egui::Color32::from_rgb(245, 166, 35),
                            crate::i18n::text("msg.8beee0b217fea698"),
                        );
                        ui.checkbox(
                            &mut self.port_forwards_state.draft.allow_lan_bind,
                            crate::i18n::text("msg.9db4cd7712f1add8"),
                        );
                    }
                    if !self.port_forwards_state.error.is_empty() {
                        ui.colored_label(
                            egui::Color32::from_rgb(230, 88, 88),
                            streamer.mask_display(&self.port_forwards_state.error),
                        );
                    }
                    if let Some(err) = backend_error.as_deref().filter(|e| !e.trim().is_empty()) {
                        ui.colored_label(
                            egui::Color32::from_rgb(230, 88, 88),
                            streamer.mask_display(err),
                        );
                    }
                    ui.separator();
                    for rule in &active_forwards {
                        ui.horizontal(|ui| {
                            let flag = match rule.kind {
                                ssh_port_forward::ForwardKind::Local => "-L",
                                ssh_port_forward::ForwardKind::Remote => "-R",
                                ssh_port_forward::ForwardKind::DynamicMulti => "-D",
                            };
                            let bind_disp = streamer.mask_display(&rule.bind_addr);
                            let summary = if matches!(
                                rule.kind,
                                ssh_port_forward::ForwardKind::DynamicMulti
                            ) {
                                format!("{flag} {bind_disp}:{}", rule.local_port)
                            } else {
                                let remote_disp = streamer.mask_display(&rule.remote_host);
                                format!(
                                    "{flag} {bind_disp}:{} -> {remote_disp}:{}",
                                    rule.local_port, rule.remote_port
                                )
                            };
                            ui.monospace(summary);
                            if ui
                                .small_button(crate::i18n::text("msg.be99b13612015a48"))
                                .clicked()
                            {
                                pending_cmds
                                    .push(ssh_port_forward::ForwardCommand::Remove(rule.id.clone()));
                            }
                        });
                    }
                    if !detected_ports.is_empty() {
                        ui.separator();
                        for detected in &detected_ports {
                            ui.horizontal(|ui| {
                                let bind_disp = streamer.mask_display(&detected.bind_addr);
                                ui.monospace(format!(
                                    "{bind_disp}:{} ({})",
                                    detected.port, detected.process
                                ));
                                if ui
                                    .small_button(crate::i18n::text("msg.71038c53bbc48d3b"))
                                    .clicked()
                                {
                                    let trimmed_bind = detected.bind_addr.trim();
                                    let remote_host = if trimmed_bind.is_empty()
                                        || trimmed_bind == "*"
                                        || trimmed_bind == "0.0.0.0"
                                    {
                                        "127.0.0.1".to_owned()
                                    } else if trimmed_bind == "::" || trimmed_bind == "[::]" {
                                        "::1".to_owned()
                                    } else {
                                        trimmed_bind.trim_matches(['[', ']']).to_owned()
                                    };
                                    let mut id = format!("auto-{}", detected.port);
                                    let mut suffix = 2u32;
                                    while active_forwards.iter().any(|r| r.id == id) {
                                        id = format!("auto-{}-{suffix}", detected.port);
                                        suffix = suffix.saturating_add(1);
                                    }
                                    let rule = ssh_port_forward::PortForwardRule {
                                        id,
                                        kind: ssh_port_forward::ForwardKind::Local,
                                        bind_addr: "127.0.0.1".to_owned(),
                                        local_port: detected.port,
                                        remote_host,
                                        remote_port: detected.port,
                                        dual_stack_loopback: true,
                                        auto_start: false,
                                        allow_lan_bind: false,
                                    };
                                    pending_cmds.push(ssh_port_forward::ForwardCommand::Add(rule));
                                }
                            });
                        }
                    }
                    ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.75168b402337248a"))
                            .clicked()
                        {
                            self.port_forwards_state.pending_scan = true;
                            pending_cmds.push(ssh_port_forward::ForwardCommand::ScanRemotePorts);
                        }
                        if ui
                            .add_enabled(
                                profile_for_save.is_some(),
                                egui::Button::new(crate::i18n::text("msg.8c1b1ee782b216df")),
                            )
                            .clicked()
                        {
                            save_to_profile = true;
                        }
                        if ui_widgets::primary_action(ui, crate::i18n::text("msg.71038c53bbc48d3b"))
                            .clicked()
                        {
                            let mut rule = self.port_forwards_state.draft.clone();
                            if rule.id.trim().is_empty() {
                                rule.id = format!(
                                    "fwd-{}-{}-{}",
                                    rule.bind_addr.trim(),
                                    rule.local_port,
                                    rule.remote_port
                                );
                            }
                            match ssh_port_forward::validate_rule(&rule) {
                                Ok(()) => {
                                    self.port_forwards_state.error.clear();
                                    pending_cmds.push(ssh_port_forward::ForwardCommand::Add(rule));
                                }
                                Err(err) => {
                                    self.port_forwards_state.error = err.to_string();
                                }
                            }
                        }
                    });
                });
            });
        if !open {
            self.port_forwards_state.close();
            return;
        }
        if let Some(target) = chosen_target {
            self.port_forwards_state.bind_target(target);
            return;
        }
        if let Some(idx) = tab_idx {
            if let Some(tab) = self.tabs.get(idx) {
                for cmd in pending_cmds {
                    if !tab.send_forward_command(cmd) {
                        self.port_forwards_state.error =
                            crate::i18n::text("msg.09b5e6454c4e577d").to_owned();
                    }
                }
            }
        }
        if save_to_profile {
            if let Some(profile) = profile_for_save {
                let target_key = vault::profile_key(&profile);
                if let Some(idx) = self
                    .sessions
                    .iter()
                    .position(|s| vault::profile_key(s) == target_key && s.name == profile.name)
                    .or_else(|| {
                        self.sessions
                            .iter()
                            .position(|s| vault::profile_key(s) == target_key)
                    })
                {
                    let mut updated = self.sessions.clone();
                    updated[idx].port_forwards = active_forwards;
                    if let Err(err) = session::save(&self.sessions, &updated) {
                        self.port_forwards_state.error = format!("{err:#}");
                    } else {
                        self.sessions = updated;
                        ui_widgets::success_notification(ctx, "msg.8c1b1ee782b216df");
                    }
                }
            }
        }
    }

    fn show_asciicast_player_window(&mut self, ctx: &egui::Context) {
        if !self.asciicast_player_visible {
            return;
        }
        let mut open = true;
        let now_time = ctx.input(|i| i.time);
        if let Some(player) = &mut self.asciicast_player {
            if self.asciicast_player_parser.is_none() {
                self.asciicast_player_parser = Some(Self::new_asciicast_parser(player.header()));
            }
            if player.state() == asciicast::PlaybackState::Playing {
                let dt = self
                    .asciicast_player_last_time
                    .map(|prev| (now_time - prev).clamp(0.0, 0.25))
                    .unwrap_or(0.0);
                self.asciicast_player_last_time = Some(now_time);
                let parser = self.asciicast_player_parser.as_mut().unwrap();
                for ev in player.advance(dt) {
                    if ev.kind == asciicast::AsciicastEventKind::Output {
                        parser.process(ev.data.as_bytes());
                    }
                }
                if player.state() == asciicast::PlaybackState::Playing {
                    ctx.request_repaint_after(std::time::Duration::from_millis(33));
                }
            } else {
                self.asciicast_player_last_time = None;
            }
        }
        let mut request_open_cast = false;
        let mut request_save_cast = false;
        let mut picker_vp = egui::ViewportId::ROOT;
        let picker_busy = self.asciicast_picker.is_some() || self.asciicast_io_rx.is_some();
        let can_save = self.asciicast_last_cast_text.is_some() && !picker_busy;
        let font = self.terminal_fonts.font(self.appearance.font_size());
        let highlight = self.appearance.terminal_highlight();
        let wcag_min_contrast = self.appearance.wcag_min_contrast();
        ui_dialogs::Window::new("msg.25a2993b836f16a4")
            .id(egui::Id::new("asciicast-player-window"))
            .default_size([720.0, 460.0])
            .open(&mut open)
            .show(ctx, |ui| {
                picker_vp = ui.ctx().viewport_id();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !picker_busy,
                            egui::Button::new(crate::i18n::text("msg.ff97f45cd0cc4ef6")),
                        )
                        .clicked()
                    {
                        request_open_cast = true;
                    }
                    if ui
                        .add_enabled(
                            can_save,
                            egui::Button::new(crate::i18n::text("msg.751cebe42c129d08")),
                        )
                        .clicked()
                    {
                        request_save_cast = true;
                    }
                });
                if let Some(status) = &self.asciicast_export_status {
                    ui.small(status);
                }
                if let Some(player) = &mut self.asciicast_player {
                    ui.horizontal_wrapped(|ui| {
                        let playing = player.state() == asciicast::PlaybackState::Playing;
                        let toggle_label = if playing {
                            crate::i18n::text("msg.65530fd463eac0be")
                        } else {
                            crate::i18n::text("msg.bdd37eb217462701")
                        };
                        if ui_widgets::primary_action(ui, toggle_label).clicked() {
                            if playing {
                                player.pause();
                            } else {
                                self.asciicast_player_last_time = Some(now_time);
                                if player.play_or_restart() {
                                    self.asciicast_player_parser =
                                        Some(Self::new_asciicast_parser(player.header()));
                                }
                            }
                        }
                        for speed in [0.5_f64, 1.0, 2.0, 4.0] {
                            let active = (player.speed() - speed).abs() < 0.01;
                            if ui
                                .selectable_label(active, format!("{speed}x"))
                                .clicked()
                            {
                                player.set_speed(speed);
                            }
                        }
                        ui.small(crate::tr_format!(
                            "msg.7f7c2eceef7627f4",
                            current = format!("{:.1}", player.current_time()),
                            total = format!("{:.1}", player.duration())
                        ));
                    });
                    let duration = player.duration().max(0.01);
                    let mut pos = player.current_time();
                    if ui
                        .add(egui::Slider::new(&mut pos, 0.0..=duration).show_value(false))
                        .changed()
                    {
                        let mut parser = Self::new_asciicast_parser(player.header());
                        for ev in player.seek(pos) {
                            if ev.kind == asciicast::AsciicastEventKind::Output {
                                parser.process(ev.data.as_bytes());
                            }
                        }
                        self.asciicast_player_parser = Some(parser);
                    }
                    ui.separator();
                    if let Some(parser) = &self.asciicast_player_parser {
                        let screen = parser.screen();
                        let (rows, cols) = screen.size();
                        let cell_w = ui.fonts(|f| f.glyph_width(&font, 'M')).max(4.0);
                        let cell_h = (ui.fonts(|f| f.row_height(&font)).ceil() + 2.0).max(8.0);
                        let desired = egui::vec2(
                            f32::from(cols.get()) * cell_w + terminal_paint::TERMINAL_LEFT_PADDING + 4.0,
                            f32::from(rows.get()) * cell_h + 4.0,
                        );
                        egui::ScrollArea::both()
                            .id_salt("asciicast-player-scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let (_, area) = ui.allocate_space(desired);
                                let mut rect = area.shrink(2.0);
                                rect.min.x = area.left() + terminal_paint::TERMINAL_LEFT_PADDING;
                                let paint_clip = egui::Rect::from_min_max(
                                    egui::pos2(area.left(), rect.top()),
                                    rect.max,
                                );
                                let painter = ui.painter_at(paint_clip);
                                terminal_paint::draw_with_extras(
                                    &painter,
                                    screen,
                                    rect,
                                    (rows.get(), cols.get()),
                                    egui::vec2(cell_w, cell_h),
                                    &font,
                                    None,
                                    highlight,
                                    None,
                                    None,
                                    None,
                                    terminal_paint::PaintExtras {
                                        wcag_min_contrast,
                                        ..Default::default()
                                    },
                                );
                            });
                    }
                } else {
                    ui.small(crate::i18n::text("msg.0cb1511e03222608"));
                }
            });
        self.asciicast_player_visible = open;
        if request_open_cast || request_save_cast {
            if let (Some(owner), Some(broker)) = (
                ui_dialogs::owner_identity(ctx, picker_vp),
                self.file_picker_broker.as_mut(),
            ) {
                broker.activate_owner(owner);
                let dir = directories::BaseDirs::new()
                    .map(|dirs| dirs.home_dir().to_path_buf())
                    .unwrap_or_default();
                let is_save = request_save_cast;
                let req = file_picker::Request {
                    id: egui::Id::new(if is_save {
                        "asciicast-save-picker"
                    } else {
                        "asciicast-open-picker"
                    }),
                    owner: picker_vp,
                    title: Some(if is_save {
                        "msg.751cebe42c129d08"
                    } else {
                        "msg.ff97f45cd0cc4ef6"
                    }),
                    mode: if is_save {
                        file_picker::Mode::SaveFile
                    } else {
                        file_picker::Mode::OpenFile
                    },
                    directory: dir,
                    suggested_name: if is_save {
                        std::ffi::OsString::from("recording.cast")
                    } else {
                        Default::default()
                    },
                    filters: vec![file_picker::Filter {
                        label: "Asciicast".into(),
                        extensions: vec!["cast".into()],
                    }],
                };
                if let Ok(ticket) = broker.client().submit(req, owner) {
                    self.asciicast_picker = Some((ticket, owner, is_save));
                }
            }
        }
    }

    fn show_summon_hotkey_window(&mut self, ctx: &egui::Context) {
        if !self.summon_hotkey_visible {
            return;
        }
        let mut open = true;
        let mut apply_hotkey: Option<Option<tray::SummonHotkey>> = None;
        let supported = tray::summon_hotkey_supported_on_platform();
        ui_dialogs::Window::new("msg.fce323bebb78180d")
            .id(egui::Id::new("summon-hotkey-window"))
            .default_width(440.0)
            .open(&mut open)
            .show(ctx, |ui| {
                if !supported {
                    ui.small(crate::i18n::text("msg.b9c8c0073f8b982e"));
                } else if let Some(hint_key) = tray::summon_hotkey_platform_hint() {
                    ui.small(crate::i18n::text(hint_key));
                }
                ui.add_enabled_ui(supported, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut self.summon_hotkey_draft.ctrl, "Ctrl");
                        ui.checkbox(&mut self.summon_hotkey_draft.alt, "Alt");
                        ui.checkbox(&mut self.summon_hotkey_draft.shift, "Shift");
                        ui.checkbox(&mut self.summon_hotkey_draft.super_key, "Super");
                    });
                    ui.horizontal(|ui| {
                        ui_widgets::field_label(ui, crate::i18n::text("msg.3779bad16a9c7823"));
                        ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.summon_hotkey_draft.key),
                        );
                    });
                });
                if !self.summon_hotkey_error.is_empty() {
                    ui.colored_label(
                        egui::Color32::from_rgb(230, 88, 88),
                        &self.summon_hotkey_error,
                    );
                }
                ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            supported,
                            egui::Button::new(crate::i18n::text("msg.407f871778d31070")),
                        )
                        .clicked()
                    {
                        self.summon_hotkey_error.clear();
                        apply_hotkey = Some(None);
                    }
                    if ui
                        .add_enabled(
                            supported,
                            ui_widgets::primary_button(
                                ui,
                                crate::i18n::text("msg.e15f960d93eb4ee8"),
                            ),
                        )
                        .clicked()
                    {
                        if self.summon_hotkey_draft.is_valid() {
                            self.summon_hotkey_error.clear();
                            apply_hotkey = Some(Some(self.summon_hotkey_draft.clone()));
                        } else {
                            self.summon_hotkey_error =
                                crate::i18n::text("msg.b1772b3ea402e8d0").to_owned();
                        }
                    }
                });
            });
        self.summon_hotkey_visible = open;
        if let Some(next_hotkey) = apply_hotkey {
            let applied = self
                .tray
                .as_mut()
                .map_or(next_hotkey.is_none(), |tray| {
                    tray.set_summon_hotkey(next_hotkey.as_ref())
                });
            if applied {
                self.summon_hotkey = next_hotkey.clone();
                let to_save = self.summon_hotkey.clone();
                let err_tx = self.bg_save_error_tx.clone();
                let ctx_wake = ctx.clone();
                let _ = std::thread::Builder::new()
                    .name("summon-hotkey-save".into())
                    .spawn(move || {
                        if let Err(err) = storage::save("summon-hotkey.json", &to_save) {
                            let _ = err_tx.send(err.to_string());
                            ctx_wake.request_repaint();
                        }
                    });
            } else {
                self.summon_hotkey_error =
                    crate::i18n::text("msg.4b7de6e19c51a1c2").to_owned();
            }
        }
    }

    fn show_tunnels_window(&mut self, ctx: &egui::Context) {
        self.tunnels
            .show(ctx, &self.sessions, self.ssh_agent.socket());
    }

    fn saved_host_names(&self) -> Vec<String> {
        let mut hosts = Vec::with_capacity(self.sessions.len());
        for s in &self.sessions {
            if !s.host.trim().is_empty() {
                hosts.push(s.host.clone());
            }
            if !s.name.trim().is_empty() && s.name != s.host {
                hosts.push(s.name.clone());
            }
        }
        hosts
    }

    fn shell_path_style_for_tab(tab: &Terminal) -> terminal_intake::ShellPathStyle {
        let tag = tab.shell_tag();
        if tag.eq_ignore_ascii_case("wsl") {
            terminal_intake::ShellPathStyle::Wsl
        } else if tag.eq_ignore_ascii_case("cmd") {
            terminal_intake::ShellPathStyle::Cmd
        } else if tag.eq_ignore_ascii_case("pwsh") || tag.eq_ignore_ascii_case("powershell") {
            terminal_intake::ShellPathStyle::PowerShell
        } else if tab.ssh_host().is_some() {
            terminal_intake::ShellPathStyle::Posix
        } else {
            #[cfg(windows)]
            {
                terminal_intake::ShellPathStyle::PowerShell
            }
            #[cfg(not(windows))]
            {
                terminal_intake::ShellPathStyle::Posix
            }
        }
    }

    fn dispatch_host_tools_exec(
        &mut self,
        tab_idx: usize,
        command: String,
        kind: HostToolsRequestKind,
    ) {
        self.host_tools_next_req_id = self.host_tools_next_req_id.wrapping_add(1).max(1);
        let req_id = self.host_tools_next_req_id;
        let generation = self.host_tools_state.generation;
        if let Some(tab) = self.tabs.get(tab_idx) {
            let tab_id = tab.id;
            if tab.send_host_tools_exec(req_id, command) {
                self.host_tools_state.active_request_id = Some(req_id);
                self.host_tools_pending_req = Some((req_id, tab_id, generation, kind));
                self.host_tools_state.error.clear();
            } else {
                self.host_tools_state.active_request_id = None;
                self.host_tools_pending_req = None;
                self.host_tools_state.error = crate::i18n::text("msg.2c25291a9fd0d547").to_owned();
            }
        }
    }

    fn show_host_tools_window(&mut self, ctx: &egui::Context) {
        if !self.host_tools_state.is_open {
            self.host_tools_state.pending_mutation = None;
            self.host_tools_pending_req = None;
            return;
        }
        if let Some(bound_id) = self.host_tools_state.bound_tab_id() {
            if let Some(fresh) = self.build_host_tools_target(bound_id) {
                let _ = self
                    .host_tools_state
                    .bind_target(fresh, self.host_tools_state.service_manager);
            } else {
                self.host_tools_state.on_target_closed(bound_id);
                self.host_tools_pending_req = None;
            }
        }
        let available_targets = self.available_host_tools_targets();
        let target_idx = self
            .host_tools_state
            .bound_tab_id()
            .and_then(|tid| self.tabs.iter().position(|t| t.id == tid && !t.ended));
        if let Some(idx) = target_idx {
            if let Some(cmd) = self.host_tools_state.pending_command.take() {
                if self.host_tools_pending_req.is_none() {
                    let active_tab = self.host_tools_state.active_tab;
                    self.dispatch_host_tools_exec(idx, cmd, HostToolsRequestKind::Tab(active_tab));
                } else {
                    self.host_tools_state.pending_command = Some(cmd);
                }
            }
        } else {
            self.host_tools_state.pending_command = None;
            self.host_tools_pending_req = None;
        }
        let target_tab_id = target_idx.and_then(|i| self.tabs.get(i).map(|t| t.id));
        let target_is_prod = target_idx
            .and_then(|i| self.tabs.get(i))
            .is_some_and(|t| self.tab_is_prod(t));
        let mut open = true;
        let active_pollers = if self.appearance.ssh_monitoring_enabled() {
            self.monitoring_leases.active_pollers()
        } else {
            0
        };
        let loading = self.host_tools_pending_req.is_some();
        let mut exec_request: Option<(String, HostToolsRequestKind)> = None;
        let mut requested_mutation: Option<(
            host_tools::HostToolAction,
            String,
            Option<host_tools::ContainerRuntime>,
        )> = None;
        let mut chosen_target: Option<host_tools::HostToolsTarget> = None;
        let service_manager = self.host_tools_state.service_manager;
        ui_dialogs::Window::new("msg.773a69332e58c610")
            .id(egui::Id::new("host-tools-window"))
            .default_size([640.0, 440.0])
            .open(&mut open)
            .show(ctx, |ui| {
                if let Some(picked) = host_tools::HostToolsPanelState::show_target_picker(
                    ui,
                    &self.host_tools_state.target_binding,
                    &available_targets,
                ) {
                    chosen_target = Some(picked);
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    for (tab, label_key) in [
                        (host_tools::HostToolTab::ListeningPorts, "msg.bf941c42d82725f5"),
                        (host_tools::HostToolTab::Services, "msg.f556c531064f1bb5"),
                        (host_tools::HostToolTab::Containers, "msg.038f914c71cb84d1"),
                    ] {
                        if ui
                            .add_enabled(
                                target_idx.is_some(),
                                egui::SelectableLabel::new(
                                    self.host_tools_state.active_tab == tab,
                                    crate::i18n::text(label_key),
                                ),
                            )
                            .clicked()
                        {
                            if tab == host_tools::HostToolTab::Services
                                && service_manager == host_tools::ServiceManagerKind::Unknown
                            {
                                let _ = self.host_tools_state.select_tab(tab, service_manager);
                                exec_request = Some((
                                    host_tools::detect_service_manager_command().to_owned(),
                                    HostToolsRequestKind::DetectManager,
                                ));
                            } else if let Some(cmd) =
                                self.host_tools_state.select_tab(tab, service_manager)
                            {
                                exec_request = Some((cmd, HostToolsRequestKind::Tab(tab)));
                            }
                        }
                    }
                    if ui
                        .add_enabled(
                            !loading && target_idx.is_some(),
                            egui::Button::new(crate::i18n::text("msg.603e460bf59cac0f")),
                        )
                        .clicked()
                    {
                        let cmd = self.host_tools_state.refresh(service_manager);
                        exec_request = Some((
                            cmd,
                            HostToolsRequestKind::Tab(self.host_tools_state.active_tab),
                        ));
                    }
                });
                ui.separator();
                ui.small(crate::tr_format!(
                    "msg.9a89ca398c47d25e",
                    count = active_pollers
                ));
                if loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.small(crate::i18n::text("msg.b6bdda06ec50fb8e"));
                    });
                }
                if !self.host_tools_state.error.is_empty() {
                    ui.colored_label(
                        egui::Color32::from_rgb(230, 88, 88),
                        &self.host_tools_state.error,
                    );
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("host-tools-table-scroll")
                    .max_height(260.0)
                    .show(ui, |ui| match self.host_tools_state.active_tab {
                        host_tools::HostToolTab::ListeningPorts => {
                            if self.host_tools_state.ports.is_empty() {
                                ui.small(crate::i18n::text("msg.5734d47e160225cc"));
                            } else {
                                for row in &self.host_tools_state.ports {
                                    ui.horizontal(|ui| {
                                        let addr = self.streamer_mode.mask_display(&row.local_addr);
                                        ui.monospace(format!(
                                            "{} {} {}:{} {}",
                                            row.proto, row.state, addr, row.port, row.process
                                        ));
                                    });
                                }
                            }
                        }
                        host_tools::HostToolTab::Services => {
                            if self.host_tools_state.services.is_empty() {
                                ui.small(crate::i18n::text("msg.5734d47e160225cc"));
                            } else {
                                for row in &self.host_tools_state.services {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.monospace(format!(
                                            "{} [{} / {}]",
                                            row.name, row.active_state, row.sub_state
                                        ));
                                        if ui
                                            .small_button(crate::i18n::text("msg.641003b38b076c7b"))
                                            .clicked()
                                        {
                                            if let Some(cmd) =
                                                host_tools::journalctl_command(&row.name)
                                            {
                                                exec_request = Some((
                                                    cmd,
                                                    HostToolsRequestKind::ServiceLogs(
                                                        row.name.clone(),
                                                    ),
                                                ));
                                            }
                                        }
                                        if ui
                                            .small_button(crate::i18n::text("msg.e402fc0643e2c005"))
                                            .clicked()
                                        {
                                            requested_mutation = Some((
                                                host_tools::HostToolAction::RestartService,
                                                row.name.clone(),
                                                None,
                                            ));
                                        }
                                        if ui
                                            .small_button(crate::i18n::text("msg.3396400da0c46e24"))
                                            .clicked()
                                        {
                                            requested_mutation = Some((
                                                host_tools::HostToolAction::StopService,
                                                row.name.clone(),
                                                None,
                                            ));
                                        }
                                    });
                                }
                            }
                        }
                        host_tools::HostToolTab::Containers => {
                            if self.host_tools_state.containers.is_empty() {
                                ui.small(crate::i18n::text("msg.5734d47e160225cc"));
                            } else {
                                for row in &self.host_tools_state.containers {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.monospace(format!(
                                            "{} ({}) [{}]",
                                            row.name, row.image, row.status
                                        ));
                                        if ui
                                            .small_button(crate::i18n::text("msg.e402fc0643e2c005"))
                                            .clicked()
                                        {
                                            requested_mutation = Some((
                                                host_tools::HostToolAction::RestartContainer,
                                                row.id.clone(),
                                                Some(row.runtime),
                                            ));
                                        }
                                        if ui
                                            .small_button(crate::i18n::text("msg.3396400da0c46e24"))
                                            .clicked()
                                        {
                                            requested_mutation = Some((
                                                host_tools::HostToolAction::StopContainer,
                                                row.id.clone(),
                                                Some(row.runtime),
                                            ));
                                        }
                                    });
                                }
                            }
                        }
                    });
                if let Some(unit) = &self.host_tools_state.log_title {
                    ui.separator();
                    ui.strong(format!(
                        "{}: {}",
                        crate::i18n::text("msg.641003b38b076c7b"),
                        unit
                    ));
                    egui::ScrollArea::vertical()
                        .id_salt("host-tools-log-scroll")
                        .max_height(140.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&self.host_tools_state.log_output)
                                        .monospace(),
                                )
                                .wrap(),
                            );
                        });
                }
            });
        if !open {
            self.host_tools_state.close();
            self.host_tools_pending_req = None;
            return;
        }
        if let Some(picked) = chosen_target {
            self.host_tools_pending_req = None;
            let _ = self
                .host_tools_state
                .bind_target(picked, host_tools::ServiceManagerKind::Unknown);
            return;
        }
        if let (Some(idx), Some((cmd, kind))) = (target_idx, exec_request) {
            self.dispatch_host_tools_exec(idx, cmd, kind);
        }
        if let (Some(tab_id), Some((action, target, runtime))) = (target_tab_id, requested_mutation) {
            let policy = host_tools::evaluate_action_policy(action, &target, target_is_prod);
            if policy.requires_confirmation {
                self.host_tools_state.pending_mutation = Some(host_tools::PendingHostMutation {
                    tab_id,
                    action,
                    target: policy.target_name,
                    runtime,
                    is_prod_confirm: policy.requires_prod_enhanced_confirmation,
                    confirm_text: String::new(),
                });
            }
        }
        if let Some(mut mutation) = self.host_tools_state.pending_mutation.take() {
            if self.host_tools_state.bound_tab_id() != Some(mutation.tab_id) {
                return;
            }
            let mut modal_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            let title_key = if mutation.is_prod_confirm {
                "msg.2082eff66ecf9f69"
            } else {
                "msg.773a69332e58c610"
            };
            ui_dialogs::Window::new(title_key)
                .id(egui::Id::new("host-tools-mutation-confirm"))
                .modal(true)
                .collapsible(false)
                .resizable(false)
                .default_width(420.0)
                .open(&mut modal_open)
                .show(ctx, |ui| {
                    if mutation.is_prod_confirm {
                        ui.ctx().input_mut(|input| {
                            input.events.retain(|event| {
                                !matches!(
                                    event,
                                    egui::Event::Key {
                                        key: egui::Key::Enter,
                                        ..
                                    }
                                )
                            });
                        });
                        egui::Frame::none()
                            .fill(Color32::from_rgb(86, 18, 18))
                            .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
                            .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                            .rounding(4.0)
                            .show(ui, |ui| {
                                ui.colored_label(
                                    Color32::from_rgb(255, 220, 220),
                                    format!("[PROD] {}", mutation.target),
                                );
                            });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui_widgets::field_label(ui, crate::i18n::text("msg.0918b4ba92684eaa"));
                            ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut mutation.confirm_text)
                                    .hint_text(&mutation.target),
                            );
                        });
                    } else {
                        ui.monospace(&mutation.target);
                    }
                    let can_confirm =
                        !mutation.is_prod_confirm || mutation.confirm_text.trim() == mutation.target;
                    ui_widgets::dialog_actions(ui, |ui| {
                        cancelled = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        confirmed = ui
                            .add_enabled(
                                can_confirm,
                                ui_widgets::primary_button(
                                    ui,
                                    crate::i18n::text("msg.27bca309f5f89bc6"),
                                ),
                            )
                            .clicked();
                    });
                    if !mutation.is_prod_confirm
                        && can_confirm
                        && !cancelled
                        && !confirmed
                        && ui_widgets::modal_enter_pressed(ui)
                    {
                        confirmed = true;
                    }
                });
            if confirmed {
                if self.host_tools_state.bound_tab_id() == Some(mutation.tab_id) {
                    if let Some(idx) = self.tabs.iter().position(|t| t.id == mutation.tab_id) {
                        if let Some(cmd) = host_tools::mutation_command(
                            mutation.action,
                            &mutation.target,
                            service_manager,
                            mutation.runtime,
                        ) {
                            self.dispatch_host_tools_exec(
                                idx,
                                cmd,
                                HostToolsRequestKind::Mutation,
                            );
                        }
                    }
                }
            } else if modal_open && !cancelled {
                self.host_tools_state.pending_mutation = Some(mutation);
            }
        }
    }

    fn sync_output_triggers_to_tabs(&mut self) {
        let store = self.output_triggers_manager.to_store();
        for tab in &mut self.tabs {
            tab.sync_output_triggers(&store);
        }
    }

    fn format_trigger_mutation_error(err: output_triggers::TriggerMutationError) -> String {
        match err {
            output_triggers::TriggerMutationError::RuleLimitReached { current, max } => {
                crate::tr_format!("msg.04117558df3fd608", count = current, max = max)
            }
            output_triggers::TriggerMutationError::OverflowRuleCannotEnable { max } => {
                crate::tr_format!("msg.57439306e1592716", max = max)
            }
            output_triggers::TriggerMutationError::DuplicateUserId(id) => {
                crate::tr_format!("msg.c26637a35abf5b74", id = id)
            }
            output_triggers::TriggerMutationError::WriteBlockedByLoadError(msg) => {
                crate::tr_format!("msg.53923ce6a7022638", error = msg)
            }
            output_triggers::TriggerMutationError::Validation(msg) => msg,
            output_triggers::TriggerMutationError::RuleNotFound
            | output_triggers::TriggerMutationError::RevisionMismatch { .. } => {
                crate::i18n::text("msg.2c25291a9fd0d547").to_owned()
            }
        }
    }

    fn show_output_triggers_window(&mut self, ctx: &egui::Context) {
        if !self.output_triggers_visible {
            self.output_trigger_pending_delete = None;
            self.output_trigger_pending_enable = None;
            return;
        }
        let mut open = true;
        let mut store_changed = false;
        let mut toggle_requests: Vec<(u64, String, bool, bool)> = Vec::new();
        let mut edit_internal_id: Option<u64> = None;
        let mut delete_request: Option<(u64, String)> = None;
        let mut reload_clicked = false;
        let mut recover_clicked = false;
        let mut retry_save_clicked = false;
        let mut discard_clicked = false;
        let write_blocked = self.output_triggers_manager.is_write_blocked();
        let active_count = self.output_triggers_manager.active_count();
        let total_count = self.output_triggers_manager.total_count();
        let overflow_count = self.output_triggers_manager.overflow_count();
        let load_error = self.output_triggers_manager.load_error.clone();
        let save_error = self.output_triggers_manager.save_error.clone();
        let is_dirty = self.output_triggers_manager.is_dirty();
        let save_in_flight = self.output_triggers_manager.save_in_flight;
        let owner_vp = ui_dialogs::Window::new("msg.2e969c21c966bf28")
            .id(egui::Id::new("output-triggers-window"))
            .viewport_id();
        ui_dialogs::Window::new("msg.2e969c21c966bf28")
            .id(egui::Id::new("output-triggers-window"))
            .default_size([620.0, 520.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.small(crate::tr_format!(
                        "msg.1113b430b2f5b6ac",
                        count = active_count,
                        max = output_triggers::MAX_TRIGGER_RULES
                    ));
                    if overflow_count > 0 {
                        ui.colored_label(
                            Color32::from_rgb(245, 190, 90),
                            format!(
                                "({total_count}) {}",
                                crate::tr_format!(
                                    "msg.57439306e1592716",
                                    max = output_triggers::MAX_TRIGGER_RULES
                                )
                            ),
                        );
                    }
                });
                if let Some(err) = &load_error {
                    ui_widgets::error_notification(
                        ui,
                        &crate::tr_format!("msg.53923ce6a7022638", error = err),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(crate::i18n::text("msg.da28911d8b6db75c")).clicked() {
                            reload_clicked = true;
                        }
                        if ui.button(crate::i18n::text("msg.bebf4bbe6b2fb7a6")).clicked() {
                            recover_clicked = true;
                        }
                    });
                }
                if let Some(err) = &save_error {
                    ui_widgets::error_notification(
                        ui,
                        &crate::tr_format!("msg.99e4093f7df98bd3", error = err),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(crate::i18n::text("msg.3c320d7fe3f06ae7")).clicked() {
                            retry_save_clicked = true;
                        }
                        if ui.button(crate::i18n::text("msg.92095ef71ae4c01c")).clicked() {
                            discard_clicked = true;
                        }
                    });
                } else if is_dirty {
                    ui.horizontal_wrapped(|ui| {
                        if save_in_flight {
                            ui.spinner();
                        }
                        ui.colored_label(
                            Color32::from_rgb(245, 190, 90),
                            crate::i18n::text("msg.9b9d652d5e295875"),
                        );
                        if !save_in_flight
                            && ui.small_button(crate::i18n::text("msg.3c320d7fe3f06ae7")).clicked()
                        {
                            retry_save_clicked = true;
                        }
                        if ui.small_button(crate::i18n::text("msg.92095ef71ae4c01c")).clicked() {
                            discard_clicked = true;
                        }
                    });
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("output-triggers-list")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        let entries = self.output_triggers_manager.entries();
                        if entries.is_empty() {
                            ui.small(crate::i18n::text("msg.5734d47e160225cc"));
                        }
                        for entry in entries {
                            let is_overflow = self
                                .output_triggers_manager
                                .is_overflow_rule(entry.internal_id);
                            ui.push_id(("trigger-row", entry.internal_id), |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let mut enabled_val = entry.spec.enabled;
                                    let cb_enabled = !write_blocked && (!is_overflow || enabled_val);
                                    if ui
                                        .add_enabled(cb_enabled, egui::Checkbox::without_text(&mut enabled_val))
                                        .changed()
                                    {
                                        let needs_confirm = enabled_val
                                            && entry.spec.requires_enable_confirmation();
                                        toggle_requests.push((
                                            entry.internal_id,
                                            entry.spec.id.clone(),
                                            enabled_val,
                                            needs_confirm,
                                        ));
                                    }
                                    ui.strong(&entry.spec.id);
                                    ui.monospace(&entry.spec.pattern);
                                    ui.small(format!("{} ms", entry.spec.cooldown_ms));
                                    if is_overflow {
                                        ui.colored_label(
                                            Color32::from_rgb(245, 190, 90),
                                            crate::tr_format!(
                                                "msg.57439306e1592716",
                                                max = output_triggers::MAX_TRIGGER_RULES
                                            ),
                                        );
                                    }
                                    if ui
                                        .add_enabled(
                                            !write_blocked,
                                            egui::Button::new(crate::i18n::text(
                                                "msg.59792556fd068248",
                                            ))
                                            .small(),
                                        )
                                        .clicked()
                                    {
                                        edit_internal_id = Some(entry.internal_id);
                                    }
                                    if ui
                                        .add_enabled(
                                            !write_blocked,
                                            egui::Button::new(crate::i18n::text(
                                                "msg.be99b13612015a48",
                                            ))
                                            .small(),
                                        )
                                        .clicked()
                                    {
                                        delete_request =
                                            Some((entry.internal_id, entry.spec.id.clone()));
                                    }
                                });
                            });
                        }
                    });
                if let Some(internal_id) = edit_internal_id {
                    if let Some(entry) = self.output_triggers_manager.find(internal_id) {
                        self.output_trigger_draft.editing_internal_id = Some(entry.internal_id);
                        self.output_trigger_draft.editing_rule_revision = Some(entry.rule_revision);
                        self.output_trigger_draft.id = entry.spec.id.clone();
                        self.output_trigger_draft.pattern = entry.spec.pattern.clone();
                        self.output_trigger_draft.cooldown_ms = entry.spec.cooldown_ms;
                        self.output_trigger_draft.enabled = entry.spec.enabled;
                        self.output_trigger_draft.error.clear();
                        match &entry.spec.action {
                            output_triggers::TriggerAction::Notify { title, message } => {
                                self.output_trigger_draft.action_kind = TriggerActionKind::Notify;
                                self.output_trigger_draft.notify_title = title.clone();
                                self.output_trigger_draft.notify_message = message.clone();
                            }
                            output_triggers::TriggerAction::HighlightTab { color_rgb } => {
                                self.output_trigger_draft.action_kind =
                                    TriggerActionKind::HighlightTab;
                                self.output_trigger_draft.highlight_rgb = *color_rgb;
                            }
                            output_triggers::TriggerAction::RunCommand { command } => {
                                self.output_trigger_draft.action_kind =
                                    TriggerActionKind::RunCommand;
                                self.output_trigger_draft.run_command = command.clone();
                            }
                        }
                    }
                }
                ui.separator();
                ui.add_enabled_ui(!write_blocked, |ui| {
                    ui.horizontal(|ui| {
                        ui_widgets::field_label(ui, crate::i18n::text("msg.9e25d0859e87154a"));
                        ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.output_trigger_draft.id),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui_widgets::field_label(ui, crate::i18n::text("msg.72ed3ab98243f564"));
                        ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.output_trigger_draft.pattern),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui_widgets::field_label(ui, crate::i18n::text("msg.f1d900200500c329"));
                        ui.add(
                            egui::DragValue::new(&mut self.output_trigger_draft.cooldown_ms)
                                .range(0..=3_600_000),
                        );
                    });
                    ui.checkbox(
                        &mut self.output_trigger_draft.enabled,
                        crate::i18n::text("msg.4d1d43042e73c2dc"),
                    );
                    let action_label = |kind: TriggerActionKind| match kind {
                        TriggerActionKind::Notify => crate::i18n::text("msg.0c047ad553357460"),
                        TriggerActionKind::HighlightTab => {
                            crate::i18n::text("msg.92ab62ad6f3c1e6b")
                        }
                        TriggerActionKind::RunCommand => crate::i18n::text("msg.8b372c12c268cc55"),
                    };
                    ui.horizontal(|ui| {
                        ui_widgets::field_label(ui, crate::i18n::text("msg.6b53aafe28bdd5aa"));
                        egui::ComboBox::from_id_salt("output-trigger-action-kind")
                            .selected_text(action_label(self.output_trigger_draft.action_kind))
                            .width(ui.available_width().max(120.0))
                            .show_ui(ui, |ui| {
                                for kind in [
                                    TriggerActionKind::Notify,
                                    TriggerActionKind::HighlightTab,
                                    TriggerActionKind::RunCommand,
                                ] {
                                    ui.selectable_value(
                                        &mut self.output_trigger_draft.action_kind,
                                        kind,
                                        action_label(kind),
                                    );
                                }
                            });
                    });
                    match self.output_trigger_draft.action_kind {
                        TriggerActionKind::Notify => {
                            ui.horizontal(|ui| {
                                ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.0918b4ba92684eaa"),
                                );
                                ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(
                                        &mut self.output_trigger_draft.notify_title,
                                    ),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.3091aca226efa497"),
                                );
                                ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(
                                        &mut self.output_trigger_draft.notify_message,
                                    ),
                                );
                            });
                        }
                        TriggerActionKind::HighlightTab => {
                            ui.horizontal(|ui| {
                                ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.92ab62ad6f3c1e6b"),
                                );
                                let mut color = egui::Color32::from_rgb(
                                    self.output_trigger_draft.highlight_rgb[0],
                                    self.output_trigger_draft.highlight_rgb[1],
                                    self.output_trigger_draft.highlight_rgb[2],
                                );
                                if ui.color_edit_button_srgba(&mut color).changed() {
                                    self.output_trigger_draft.highlight_rgb =
                                        [color.r(), color.g(), color.b()];
                                }
                            });
                        }
                        TriggerActionKind::RunCommand => {
                            ui.horizontal(|ui| {
                                ui_widgets::field_label(
                                    ui,
                                    crate::i18n::text("msg.8b372c12c268cc55"),
                                );
                                ui_widgets::pasteable_singleline(
                                    ui,
                                    egui::TextEdit::singleline(
                                        &mut self.output_trigger_draft.run_command,
                                    ),
                                );
                            });
                            ui.small(crate::i18n::text("msg.34b7dc33ce6a195e"));
                        }
                    }
                    let adding_new = self.output_trigger_draft.editing_internal_id.is_none();
                    let limit_blocked = adding_new && !self.output_triggers_manager.can_add_rule();
                    if limit_blocked {
                        ui.colored_label(
                            Color32::from_rgb(230, 88, 88),
                            crate::tr_format!(
                                "msg.04117558df3fd608",
                                count = total_count,
                                max = output_triggers::MAX_TRIGGER_RULES
                            ),
                        );
                    }
                    if !self.output_trigger_draft.error.is_empty() {
                        ui.colored_label(
                            egui::Color32::from_rgb(230, 88, 88),
                            &self.output_trigger_draft.error,
                        );
                    }
                    ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.407f871778d31070"))
                            .clicked()
                        {
                            self.output_trigger_draft = OutputTriggerDraft::default();
                        }
                        let primary_key =
                            if self.output_trigger_draft.editing_internal_id.is_some() {
                                "msg.b4d30cae52894cf0"
                            } else {
                                "msg.367aee8f1acc5bb4"
                            };
                        if ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text(primary_key),
                            !limit_blocked,
                        )
                        .clicked()
                        {
                            let id = if self.output_trigger_draft.id.trim().is_empty() {
                                self.output_triggers_manager.next_unique_user_id()
                            } else {
                                self.output_trigger_draft.id.trim().to_owned()
                            };
                            let action = match self.output_trigger_draft.action_kind {
                                TriggerActionKind::Notify => {
                                    output_triggers::TriggerAction::Notify {
                                        title: self.output_trigger_draft.notify_title.clone(),
                                        message: self.output_trigger_draft.notify_message.clone(),
                                    }
                                }
                                TriggerActionKind::HighlightTab => {
                                    output_triggers::TriggerAction::HighlightTab {
                                        color_rgb: self.output_trigger_draft.highlight_rgb,
                                    }
                                }
                                TriggerActionKind::RunCommand => {
                                    output_triggers::TriggerAction::RunCommand {
                                        command: self.output_trigger_draft.run_command.clone(),
                                    }
                                }
                            };
                            let spec = output_triggers::TriggerRuleSpec {
                                id,
                                pattern: self.output_trigger_draft.pattern.clone(),
                                cooldown_ms: self.output_trigger_draft.cooldown_ms,
                                action,
                                enabled: self.output_trigger_draft.enabled,
                            };
                            if let Err(err) =
                                output_triggers::OutputTriggerStore::validate_spec(&spec)
                            {
                                self.output_trigger_draft.error = err.to_string();
                            } else if self.output_triggers_manager.has_duplicate_user_id(
                                &spec.id,
                                self.output_trigger_draft.editing_internal_id,
                            ) {
                                self.output_trigger_draft.error =
                                    crate::tr_format!("msg.c26637a35abf5b74", id = &spec.id);
                            } else {
                                let prev_enabled_cmd = self
                                    .output_trigger_draft
                                    .editing_internal_id
                                    .and_then(|eid| self.output_triggers_manager.find(eid))
                                    .is_some_and(|e| {
                                        e.spec.enabled && e.spec.requires_enable_confirmation()
                                    });
                                let needs_confirm = spec.enabled
                                    && spec.requires_enable_confirmation()
                                    && !prev_enabled_cmd;
                                if needs_confirm {
                                    self.output_trigger_pending_enable =
                                        Some(PendingTriggerEnable::SaveDraft {
                                            spec,
                                            editing_internal_id: self
                                                .output_trigger_draft
                                                .editing_internal_id,
                                            editing_rule_revision: self
                                                .output_trigger_draft
                                                .editing_rule_revision,
                                        });
                                } else {
                                    let res = if let Some(eid) =
                                        self.output_trigger_draft.editing_internal_id
                                    {
                                        self.output_triggers_manager.update_rule(
                                            eid,
                                            self.output_trigger_draft.editing_rule_revision,
                                            spec,
                                            false,
                                        )
                                    } else {
                                        self.output_triggers_manager
                                            .add_rule(spec, false)
                                            .map(|_| ())
                                    };
                                    match res {
                                        Ok(()) => {
                                            self.output_trigger_draft =
                                                OutputTriggerDraft::default();
                                            store_changed = true;
                                        }
                                        Err(err) => {
                                            self.output_trigger_draft.error =
                                                Self::format_trigger_mutation_error(err);
                                        }
                                    }
                                }
                            }
                        }
                    });
                });
            });
        self.output_triggers_visible = open;
        if reload_clicked {
            self.output_triggers_manager
                .start_reload(Some(ctx.clone()));
        }
        if recover_clicked {
            match self.output_triggers_manager.recover_corrupt_with_backup() {
                Ok(_) => {
                    self.output_trigger_draft = OutputTriggerDraft::default();
                    store_changed = true;
                }
                Err(err) => {
                    self.error = err.to_string();
                }
            }
        }
        if retry_save_clicked {
            self.output_triggers_manager.retry_save();
        }
        if discard_clicked {
            if let Err(err) = self.output_triggers_manager.discard_unsaved_and_reload() {
                self.error = err.to_string();
            }
            self.output_trigger_draft = OutputTriggerDraft::default();
        }
        for (internal_id, display_id, next_enabled, needs_confirm) in toggle_requests {
            if needs_confirm {
                self.output_trigger_pending_enable =
                    Some(PendingTriggerEnable::ToggleExisting {
                        internal_id,
                        display_id,
                    });
            } else {
                match self
                    .output_triggers_manager
                    .set_rule_enabled(internal_id, next_enabled)
                {
                    Ok(()) => {
                        if self.output_trigger_draft.editing_internal_id == Some(internal_id) {
                            self.output_trigger_draft.enabled = next_enabled;
                            self.output_trigger_draft.editing_rule_revision = self
                                .output_triggers_manager
                                .find(internal_id)
                                .map(|e| e.rule_revision);
                        }
                        store_changed = true;
                    }
                    Err(err) => {
                        self.output_trigger_draft.error = Self::format_trigger_mutation_error(err);
                    }
                }
            }
        }
        if let Some(del) = delete_request {
            self.output_trigger_pending_delete = Some(del);
        }
        if let Some((del_id, del_name)) = self.output_trigger_pending_delete.clone() {
            let mut modal_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            ui_dialogs::Window::new("msg.be99b13612015a48")
                .id(egui::Id::new("output-trigger-delete-confirm"))
                .owner(owner_vp)
                .open(&mut modal_open)
                .modal(true)
                .collapsible(false)
                .resizable(false)
                .default_width(400.0)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.c76aa1948b59b26b", id = &del_name));
                    ui_widgets::dialog_actions(ui, |ui| {
                        cancelled = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        confirmed = ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.be99b13612015a48"),
                        )
                        .clicked();
                    });
                    cancelled |= ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            if confirmed {
                self.output_trigger_pending_delete = None;
                match self.output_triggers_manager.delete_rule(del_id) {
                    Ok(_) => {
                        if self.output_trigger_draft.editing_internal_id == Some(del_id) {
                            self.output_trigger_draft = OutputTriggerDraft::default();
                        }
                        store_changed = true;
                    }
                    Err(err) => {
                        self.output_trigger_draft.error = Self::format_trigger_mutation_error(err);
                    }
                }
            } else if cancelled || !modal_open {
                self.output_trigger_pending_delete = None;
            }
        }
        if let Some(pending) = self.output_trigger_pending_enable.take() {
            let display_id = match &pending {
                PendingTriggerEnable::ToggleExisting { display_id, .. } => display_id.clone(),
                PendingTriggerEnable::SaveDraft { spec, .. } => spec.id.clone(),
            };
            let mut modal_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            ui_dialogs::Window::new("msg.7bc83e1a4ec1b8d7")
                .id(egui::Id::new("output-trigger-enable-cmd-confirm"))
                .owner(owner_vp)
                .open(&mut modal_open)
                .modal(true)
                .collapsible(false)
                .resizable(false)
                .default_width(440.0)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.7ac7eeece6260572", id = &display_id));
                    ui.small(crate::i18n::text("msg.34b7dc33ce6a195e"));
                    ui_widgets::dialog_actions(ui, |ui| {
                        cancelled = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        confirmed = ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.27bca309f5f89bc6"),
                        )
                        .clicked();
                    });
                    cancelled |= ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            if confirmed {
                match pending {
                    PendingTriggerEnable::ToggleExisting { internal_id, .. } => {
                        match self
                            .output_triggers_manager
                            .set_rule_enabled(internal_id, true)
                        {
                            Ok(()) => {
                                if self.output_trigger_draft.editing_internal_id
                                    == Some(internal_id)
                                {
                                    self.output_trigger_draft.enabled = true;
                                    self.output_trigger_draft.editing_rule_revision = self
                                        .output_triggers_manager
                                        .find(internal_id)
                                        .map(|e| e.rule_revision);
                                }
                                store_changed = true;
                            }
                            Err(err) => {
                                self.output_trigger_draft.error =
                                    Self::format_trigger_mutation_error(err);
                            }
                        }
                    }
                    PendingTriggerEnable::SaveDraft {
                        spec,
                        editing_internal_id,
                        editing_rule_revision,
                    } => {
                        let res = if let Some(eid) = editing_internal_id {
                            self.output_triggers_manager.update_rule(
                                eid,
                                editing_rule_revision,
                                spec,
                                false,
                            )
                        } else {
                            self.output_triggers_manager
                                .add_rule(spec, false)
                                .map(|_| ())
                        };
                        match res {
                            Ok(()) => {
                                self.output_trigger_draft = OutputTriggerDraft::default();
                                store_changed = true;
                            }
                            Err(err) => {
                                self.output_trigger_draft.error =
                                    Self::format_trigger_mutation_error(err);
                            }
                        }
                    }
                }
            } else if modal_open && !cancelled {
                self.output_trigger_pending_enable = Some(pending);
            }
        }
        if store_changed {
            self.sync_output_triggers_to_tabs();
        }
    }

    fn build_and_open_incident_report(&mut self, ctx: &egui::Context) {
        let mut blocks = Vec::new();
        let mut primary_host = String::new();
        let mut primary_env = String::new();
        for (idx, tab) in self.tabs.iter().enumerate() {
            if idx == self.selected {
                if let Some(prof) = tab.ssh_profile_for_navigation() {
                    primary_host = terminal_directory::format_host_port(&prof.host, prof.port);
                    primary_env = prof.environment.clone();
                } else {
                    primary_host = tab.tab_title().into_owned();
                }
            }
            let screen = tab.parser.screen();
            let spans = terminal_block_fold::extract_command_blocks_full(
                screen,
                tab.block_fold_state(),
            );
            let cwd = tab
                .shell_directory()
                .and_then(|d| d.path().map(str::to_owned))
                .or_else(|| tab.local_cwd().map(|p| p.to_string_lossy().into_owned()));
            let (_, screen_cols) = screen.size();
            let screen_cols = screen_cols.get();
            for span in spans {
                let command = screen
                    .row_text_at_abs(span.start_abs_row, 0, screen_cols)
                    .unwrap_or_default();
                let mut output_lines = Vec::new();
                for abs_row in (span.start_abs_row + 1)..=span.end_abs_row {
                    if let Some(line) = screen.row_text_at_abs(abs_row, 0, screen_cols) {
                        output_lines.push(line);
                    }
                }
                blocks.push(document_reader::Osc133Block {
                    command,
                    output: output_lines.join("\n"),
                    exit_code: span.exit_code.map(i32::from),
                    started_at: None,
                    cwd: cwd.clone(),
                });
            }
        }
        let builder = document_reader::IncidentReportBuilder {
            title: crate::i18n::text("msg.46711feede2d154f").to_owned(),
            host: primary_host,
            environment: primary_env,
            summary: String::new(),
            blocks,
            diff_before: None,
            diff_after: None,
        };
        let markdown = builder.build_markdown();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let filename = format!("incident-report-{ts}.md");
        let path = storage::path(&filename)
            .unwrap_or_else(|_| std::env::temp_dir().join(&filename));
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx_wake = ctx.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("incident-report-write".into())
            .spawn(move || {
                let res = std::fs::write(&path, markdown)
                    .map(|()| path)
                    .map_err(anyhow::Error::from);
                let _ = tx.send(res);
                ctx_wake.request_repaint();
            })
        {
            self.error = err.to_string();
        } else {
            self.incident_report_rx = Some(rx);
        }
    }

    fn active_split_pane_index(&self) -> Option<usize> {
        let active_id = self.tabs.get(self.selected)?.id;
        if let Some(ms) = &self.multi_split {
            if ms.uses_tab_ids() {
                return ms.pane_index_for_tab_id(active_id);
            }
            return ms.tabs.iter().position(|&idx| idx == self.selected);
        }
        let pair = self.split_tabs?;
        pair.iter().position(|&id| id == active_id)
    }

    fn sync_split_tabs_from_multi_split(&mut self) {
        if let Some(ms) = &self.multi_split {
            self.split_layout = ms.layout;
            if ms.uses_tab_ids() && ms.tab_ids.len() >= 2 {
                self.split_tabs = Some([ms.tab_ids[0], ms.tab_ids[1]]);
                return;
            }
        }
        self.split_tabs = None;
    }

    fn toggle_active_pane_zoom(&mut self, active_pane: usize) {
        if self.multi_split.is_none() {
            if let Some([left, right]) = self.split_tabs {
                let ms = workspace_tabs::MultiSplit::with_tab_ids(
                    vec![left, right],
                    self.split_layout,
                );
                self.multi_split = Some(ms);
            }
        }
        if let Some(ms) = &mut self.multi_split {
            ms.layout = self.split_layout;
            let alive = |id: u64| {
                self.tabs.iter().any(|t| t.id == id) && !self.detached_tabs.contains(&id)
            };
            let valid = if ms.uses_tab_ids() {
                ms.retain_valid_tab_ids(alive)
            } else {
                ms.normalize(self.tabs.len())
            };
            if valid {
                let _ = ms.toggle_zoom(active_pane);
            } else {
                self.multi_split = None;
                self.split_tabs = None;
            }
        }
    }

    fn sync_multi_split_and_zoom(&mut self, ctx: &egui::Context) {
        if self.multi_split.is_none() {
            if let Some([left, right]) = self.split_tabs {
                self.multi_split = Some(workspace_tabs::MultiSplit::with_tab_ids(
                    vec![left, right],
                    self.split_layout,
                ));
            }
        }
        if let Some(ms) = &mut self.multi_split {
            ms.layout = self.split_layout;
            let tabs = &self.tabs;
            let detached = &self.detached_tabs;
            let valid = if ms.uses_tab_ids() {
                ms.retain_valid_tab_ids(|id| {
                    tabs.iter().any(|t| t.id == id) && !detached.contains(&id)
                })
            } else {
                ms.normalize(tabs.len())
            };
            if !valid {
                self.multi_split = None;
                self.split_tabs = None;
                return;
            }
        } else {
            return;
        }
        self.sync_split_tabs_from_multi_split();
        if !self.confirm_application_exit
            && !ui_dialogs::modal_is_open(ctx)
            && !self.screensaver.is_active()
            && !self.rdp_keyboard_active(ctx)
            && !self.command_palette.is_open()
        {
            let zoom_pressed = ctx.input_mut(|i| {
                let mods = i.modifiers;
                if workspace_tabs::MultiSplit::is_zoom_shortcut(egui::Key::Z, mods)
                    && i.key_pressed(egui::Key::Z)
                {
                    let _ = i.consume_key(mods, egui::Key::Z);
                    true
                } else {
                    false
                }
            });
            if zoom_pressed {
                let active_pane = self.active_split_pane_index().unwrap_or(0);
                self.toggle_active_pane_zoom(active_pane);
            }
        }
    }

    fn terminal_input_id(tab: &Terminal) -> egui::Id {
        egui::Id::new(("terminal-input", tab.id))
    }

    fn terminal_keyboard_active(&self, ctx: &egui::Context) -> bool {
        !self.command_palette.is_open()
            && !ui_dialogs::modal_is_open(ctx)
            && ctx.input(|i| i.raw.focused)
            && self.tabs.iter().any(|tab| {
                (!tab.ended || tab.is_copy_mode())
                    && !tab.compatibility.line_mode
                    && ctx.memory(|m| m.has_focus(Self::terminal_input_id(tab)))
            })
    }
    fn rdp_keyboard_active(&self, ctx: &egui::Context) -> bool {
        !self.command_palette.is_open()
            && !ui_dialogs::modal_is_open(ctx)
            && !self.screensaver.is_active()
            && self.rdp_tab_active()
            && self.rdp.focused_client().is_some()
    }
    fn update_terminal_keyboard_capture(&self, ctx: &egui::Context) {
        let capture = self.terminal_keyboard_active(ctx);
        let rdp_capture = self.rdp_keyboard_active(ctx);
        egui_winit::set_terminal_keyboard_capture(ctx, capture);
        ctx.options_mut(|options| options.zoom_with_keyboard = !(capture || rdp_capture));
    }

    fn ssh_font_zoom(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.command_palette.is_open()
            || ui_dialogs::modal_blocks_viewport(ctx, input.viewport_id)
        {
            return;
        }
        let pointer = input
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                egui::Event::PointerMoved(pos) => Some(*pos),
                egui::Event::PointerGone => Some(egui::Pos2::new(f32::INFINITY, f32::INFINITY)),
                _ => None,
            })
            .or_else(|| ctx.pointer_hover_pos());
        if input.viewport_id == egui::ViewportId::ROOT {
            if let Some(tab) = self
                .attached_selected_terminal()
                .filter(|tab| tab.ssh_authenticated())
            {
                if let Some(profile) = tab.ssh_profile_for_navigation().cloned() {
                    let tab_id = tab.id;
                    if self.ssh_explorer_open() {
                        let keys = self.files.explorer_has_focus(ctx);
                        let wheel = self
                            .ssh_explorer_rect
                            .is_some_and(|rect| pointer.is_some_and(|pos| rect.contains(pos)));
                        let (steps, reset) = terminal_input::take_font_zoom_with_reset_for(
                            &mut input.events,
                            keys,
                            wheel,
                        );
                        if reset || steps != 0.0 {
                            let view = ssh_view_zoom::View::Explorer;
                            let default_size = egui::TextStyle::Body.resolve(&ctx.style()).size;
                            let next = if reset {
                                default_size
                            } else {
                                self.ssh_view_zoom
                                    .get_or_average(&profile, view)
                                    .unwrap_or(default_size)
                                    + steps
                            };
                            self.ssh_view_zoom.set(&profile, view, next);
                        }
                    }
                    if self.ai.panel_height(tab_id, 1000.0) > 0. {
                        let keys = self.ai.panel_has_focus(ctx, tab_id);
                        let wheel = self
                            .ssh_ai_panel_rect
                            .is_some_and(|rect| pointer.is_some_and(|pos| rect.contains(pos)));
                        let (steps, reset) = terminal_input::take_font_zoom_with_reset_for(
                            &mut input.events,
                            keys,
                            wheel,
                        );
                        if reset || steps != 0.0 {
                            let view = ssh_view_zoom::View::Ai;
                            let default_size = egui::TextStyle::Body.resolve(&ctx.style()).size;
                            let next = if reset {
                                default_size
                            } else {
                                self.ssh_view_zoom
                                    .get_or_average(&profile, view)
                                    .unwrap_or(default_size)
                                    + steps
                            };
                            self.ssh_view_zoom.set(&profile, view, next);
                        }
                    }
                }
            }
        }
        let detached_ids = &self.detached_tabs;
        let Some(tab) = self.tabs.iter_mut().find(|tab| {
            let expected_vp = if detached_ids.contains(&tab.id) {
                ui_dialogs::Window::new_display("")
                    .id(egui::Id::new(("detached-terminal-window", tab.id)))
                    .viewport_id()
            } else {
                egui::ViewportId::ROOT
            };
            if input.viewport_id != expected_vp {
                return false;
            }
            let canvas = Self::terminal_input_id(tab);
            let input_id = if tab.compatibility.line_mode {
                canvas.with("line-editor")
            } else {
                canvas
            };
            !tab.ime.is_composing()
                && ctx.memory(|memory| memory.has_focus(input_id))
        }) else {
            return;
        };
        let (steps, reset) =
            terminal_input::take_font_zoom_with_reset_for(&mut input.events, true, true);
        if reset || steps != 0.0 {
            let default = tab
                .ssh_options()
                .and_then(|options| options.font_size)
                .map_or(self.appearance.font_size(), |size| {
                    f32::from(size.clamp(12, 26))
                });
            let size = if reset {
                default
            } else {
                (tab.font_zoom.unwrap_or(default) + steps).clamp(8.0, 40.0)
            };
            tab.font_zoom = Some(size);
            if let Some(profile) = tab.ssh_profile_for_navigation() {
                self.ssh_view_zoom
                    .set(profile, ssh_view_zoom::View::Terminal, size);
            }
        }
    }

    fn handle_peer_events(&mut self, ctx: &egui::Context) {
        let events = self
            .peer_sync
            .as_mut()
            .map(instance::PeerSync::poll)
            .unwrap_or_default();
        for event in events {
            match event {
                instance::PeerEvent::WelcomeLayout => self.appearance.reload_welcome_layout(),
                instance::PeerEvent::Appearance => {
                    self.appearance.reload_external(ctx);
                    self.sync_env_registries();
                    self.files
                        .set_verify_transfer_checksum(self.appearance.verify_sftp_checksum());
                    self.ssh_reachability
                        .set_mode(self.appearance.reachability_mode());
                    terminal::sync_shell_proxy_export(self.appearance.shell_proxy_export());
                    sftp::workspace_set_monitoring_enabled(
                        self.appearance.ssh_monitoring_enabled(),
                    );
                }
                instance::PeerEvent::Language => {
                    if i18n::reload_external() {
                        ctx.request_repaint();
                    }
                }
                instance::PeerEvent::SshProfiles => {
                    if let Ok(loaded) = session::load() {
                        if let Some(index) = self.editing_session {
                            let target = self
                                .sessions
                                .get(index)
                                .map(|s| (vault::profile_key(s), s.name.clone()));
                            self.sessions = loaded;
                            self.editing_session = target.and_then(|(key, name)| {
                                self.sessions.iter().position(|s| {
                                    vault::profile_key(s) == key && s.name == name
                                })
                            });
                        } else if self.pending_saved_remove.is_none() {
                            self.sessions = loaded;
                        }
                        self.register_known_streamer_identities();
                    }
                }
                instance::PeerEvent::ConnectionOrder => {
                    if let Ok(order) = storage::load("saved-connection-order.json") {
                        self.connection_order = order;
                    }
                }
                instance::PeerEvent::FtpProfiles => self.ftp.reload_external_profiles(),
                instance::PeerEvent::RdpProfiles => self.rdp.reload_external_profiles(),
                instance::PeerEvent::VncProfiles => self.vnc.reload_external_profiles(),
                instance::PeerEvent::S3Profiles => self.s3.reload_external_profiles(),
                instance::PeerEvent::ShareProfiles => self.network_shares.reload_external_profiles(),
                instance::PeerEvent::PortProfiles => self.ports.reload_external_profiles(),
                instance::PeerEvent::Macros => self.macros.reload_external(),
                instance::PeerEvent::SshZoom => {
                    if self.ssh_view_zoom.reload_external() {
                        for tab in &mut self.tabs {
                            if let Some(profile) = tab.ssh_profile_for_navigation() {
                                if let Some(size) = self
                                    .ssh_view_zoom
                                    .get(profile, ssh_view_zoom::View::Terminal)
                                {
                                    tab.font_zoom = Some(size);
                                }
                            }
                        }
                    }
                }
                instance::PeerEvent::Vault => self.vault.sync_external(),
                instance::PeerEvent::PanelLayout(key) => {
                    ui_widgets::reload_panel_preference(ctx, &key);
                }
                instance::PeerEvent::WindowPlacement(key) => {
                    ui_dialogs::reload_window_placement(&key);
                }
            }
        }
    }

    fn new_session(&mut self) {
        if let Some((_, _, stop, _)) = self.draft_connection_test.take() {
            stop.store(true, std::sync::atomic::Ordering::Release);
        }
        self.profile_picker = None;
        self.draft_certificate_file = None;
        self.draft_certificate_import = None;
        self.draft_certificate_unlock = None;
        self.draft_password = zeroize::Zeroizing::new(String::new());
        self.draft_password_changed = false;
        self.ppk_import_state.clear();
        if !self.dialog || self.editing_session.is_some() {
            self.draft = Session::default();
        }
        self.draft.apply_connection_defaults();
        self.editing_session = None;
        self.dialog = true;
    }

    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        ui_dialogs::register_main_window(cc);
        cc.egui_ctx.set_embed_viewports(false);
        Self::new_with_context(&cc.egui_ctx, true)
    }

    fn new_with_context(ctx: &egui::Context, enable_tray: bool) -> Self {
        register_runtime_hooks();
        ui_fonts::install(ctx);
        let mut appearance = theme::Appearance::new(ctx);
        appearance.open_if_colors_unconfigured();
        let (sessions, error) = match session::load() {
            Ok(s) => (s, String::new()),
            Err(e) => (Vec::new(), format!("{e:#}")),
        };
        let (close_preference_snapshot, close_preference_result) =
            storage::JsonSnapshot::load::<Option<ClosePreference>>("application-close.json");
        let close_preference_error = close_preference_result
            .as_ref()
            .err()
            .map(|e| format!("{e:#}"));
        let close_preference = close_preference_result.ok().flatten();
        let mut streamer_mode = streamer_mode::StreamerModeConfig::default();
        streamer_mode.salt = rand_core::RngCore::next_u64(&mut rand_core::OsRng);
        let (network_watcher, network_watch_rx) = {
            let (tx, rx) = std::sync::mpsc::sync_channel::<()>(8);
            match network_watch::NetworkWatcher::start(tx) {
                Ok(watcher) => (Some(watcher), Some(rx)),
                Err(_) => (None, None),
            }
        };
        let command_history_load_rx = {
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx_wake = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("command-history-load".into())
                .spawn(move || {
                    let history = terminal_completion::CommandHistory::load();
                    let _ = tx.send(history);
                    ctx_wake.request_repaint();
                });
            Some(rx)
        };
        let wsl_distros_rx = {
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx_wake = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("wsl-distros-load".into())
                .spawn(move || {
                    let distros: Vec<String> = file_picker::enumerate_wsl_places_from_registry()
                        .into_iter()
                        .map(|place| place.name)
                        .collect();
                    let _ = tx.send(distros);
                    ctx_wake.request_repaint();
                });
            Some(rx)
        };
        let mut output_triggers_manager = output_triggers::OutputTriggerManager::new();
        output_triggers_manager.start_initial_load(Some(ctx.clone()));
        let intake_dir = storage::path("intake")
            .unwrap_or_else(|_| std::env::temp_dir().join("quasar-intake"));
        terminal_intake::spawn_cleanup_local_intake(intake_dir);
        let mut highlight_config = terminal_highlight::HighlightConfig::load();
        let initial_appearance_highlight = appearance.terminal_highlight();
        highlight_config.enabled = initial_appearance_highlight;
        sftp::workspace_set_monitoring_enabled(appearance.ssh_monitoring_enabled());
        let summon_hotkey: Option<tray::SummonHotkey> =
            storage::load("summon-hotkey.json").ok().flatten();
        let (bg_save_error_tx, bg_save_error_rx) = std::sync::mpsc::channel();
        let mut app = Self {
            file_picker_broker: Some(file_picker_broker::Broker::new(ctx)),
            ai: ai_assistant::Manager::default(),
            tray: enable_tray.then(|| tray::Tray::new(ctx).ok()).flatten(),
            sessions,
            instance_mailbox: None,
            peer_sync: enable_tray
                .then(|| instance::PeerSync::start(ctx.clone()).ok())
                .flatten(),
            connection_links: Default::default(),
            proxy_pending_profiles: Default::default(),
            vault_pending_ssh: Default::default(),
            vault_pending_reconnect: Default::default(),
            x11_pending_profiles: Default::default(),
            restoration_vault_epoch: None,
            ssh_auto_route_cache: Default::default(),
            catalog: session_catalog::Manager::default(),
            connection_order: storage::load("saved-connection-order.json").unwrap_or_default(),
            connection_selection: connection_tree::Selection::default(),
            saved_list_transfer: connection_list_transfer_ui::Manager::default(),
            saved_ssh_queue: std::collections::VecDeque::new(),
            saved_launch_queue: std::collections::VecDeque::new(),
            shared: shared_sessions::Manager::new(),
            shortcuts: session_shortcut::Manager::default(),
            workspace_tabs: workspace_tabs::Manager::open(),
            restoring_tabs: None,
            ssh_view_zoom: ssh_view_zoom::Store::load(),
            ssh_explorer_rect: None,
            ssh_ai_panel_rect: None,
            renaming_tab: None,
            tabs: Vec::new(),
            closing_terminal_logs: Vec::new(),
            selected: 0,
            pending_close: None,
            pending_close_queue: std::collections::VecDeque::new(),
            skip_tab_close_confirmation: storage::load("terminal-tab-close.json").unwrap_or(false),
            confirm_application_exit: false,
            root_window_state: root_window::State::default(),
            root_window_fit: root_window::StartupFit::default(),
            hide_to_tray_pending: false,
            remember_application_close: false,
            close_preference,
            close_preference_snapshot,
            winrm: winrm::Dialog::default(),
            approved_exit_generation: None,
            #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
            app_update: app_update::Update::default(),
            tabs_scroll: 0.0,
            sessions_visible: true,
            ssh_explorer_visible: Default::default(),
            split_tabs: None,
            split_layout: SplitLayout::default(),
            detached_tabs: Default::default(),
            detached_rdp_tabs: Default::default(),
            highlight_config,
            highlight_editor_open: false,
            highlight_editor_state: terminal_highlight::RulesEditorState::new(),
            draft: Session::default(),
            draft_error: String::new(),
            draft_password: zeroize::Zeroizing::new(String::new()),
            draft_password_changed: false,
            draft_certificate_file: None,
            draft_certificate_import: None,
            connect_after_certificate_import: false,
            draft_connection_test: None,
            draft_certificate_unlock: None,
            profile_picker: None,
            ssh_preflights: Vec::new(),
            pending_ssh_focus: None,
            ssh_password_create: None,
            ssh_password_delete: None,
            pending_ssh_password_insert: None,
            ssh_reachability: Default::default(),
            file_manager_opened: Default::default(),
            pending_saved_remove: None,
            profile_move_offers: Default::default(),
            pending_other_remove: None,
            editing_session: None,
            screensaver: screensaver::ScreenSaver::default(),
            terminal_fonts: terminal_fonts::Manager::new(ctx),
            terminal_bell: terminal_bell::Bell::default(),
            storage_settings: storage_ui::Settings::default(),
            protocol_settings: protocol_registration::Settings::default(),
            x11_settings: x11::Settings::new(),
            ssh_agent: ssh_agent::Manager::default(),
            ssh_agent_tab: None,
            s3: s3_browser::Browser::default(),
            dialog: false,
            error,
            message_log: message_log::MessageLog::default(),
            connection_error_log: connection_error_log::Journal::new(ctx),
            filter: String::new(),
            connection_search: false,
            broadcast: false,
            macros: macros::Manager::new(),
            recorder: None,
            last_macro_target: None,
            macro_prompt: None,
            files: files::Manager::new(),
            ftp: ftp_ui::Manager::default(),
            network_shares: network_shares::Manager::new(),
            wake: wake_on_lan::Manager::default(),
            sockets: socket_view::Manager::default(),
            scanner: network_scan::Manager::default(),
            diagnostics: network_diagnostics::Manager::default(),
            command_palette: command_palette::Palette::default(),
            calculator: calculator::Calculator::default(),
            images: image_viewer::Viewer::default(),
            editor: text_editor::Editor::default(),
            key_generator: key_generator::Manager::default(),
            scheduler: scheduler::Manager::default(),
            appearance,
            network_proxy: network_proxy::Manager::default(),
            vault: vault::Manager::new(),
            vnc: vnc::Manager::new(),
            rdp: rdp::Manager::new(),
            active_rdp_tab: None,
            ports: ports::Manager::new(),
            ports_last_pending_reconnect: None,
            servers: servers::Manager::default(),
            browser_processes: launchers::Manager::browser_only(),
            pending_paste: None,
            pending_paste_target: None,
            pending_paste_viewport: None,
            pending_link_confirm: None,
            pending_prod_close: None,
            pending_broadcast_prod_confirm: false,
            broadcast_include_prod: false,
            closed_tabs: std::collections::VecDeque::new(),
            wave_launcher: workspace_tabs::WaveLauncher::new(),
            wave_sessions: std::collections::HashMap::new(),
            workspace_sets_open: false,
            workspace_sets_focus_name: false,
            workspace_sets: Vec::new(),
            workspace_sets_stamp: workspace_tabs::WorkspaceSetsStamp::default(),
            workspace_sets_corrupt_error: None,
            workspace_sets_worker: workspace_tabs::WorkspaceSetsAsyncWorker::default(),
            workspace_sets_include_layout: true,
            workspace_set_name: String::new(),
            workspace_sets_error: String::new(),
            workspace_set_pending_delete: None,
            workspace_set_pending_save: None,
            workspace_set_collision: None,
            workspace_set_conflict: None,
            run_on_hosts_vault_prompted_epoch: None,
            deploy_vault_prompted_epoch: None,
            run_on_hosts_reported_deny: None,
            deploy_reported_deny: None,
            run_on_hosts: run_on_hosts_ui::Manager::default(),
            known_hosts: known_hosts_ui::Manager::default(),
            terminal_export_picker: None,
            zmodem_picker: None,
            highlight_rules_picker: None,
            ctl_server: enable_tray
                .then(|| runtime_ctl::CtlServer::init().ok())
                .flatten(),
            snippets_controller: saved_snippets::SnippetStoreController::load_sync(),
            snippets_ui: saved_snippets::SnippetLibraryUi::default(),
            snippets_visible: false,
            host_tools_state: host_tools::HostToolsPanelState::default(),
            host_tools_next_req_id: 1,
            host_tools_pending_req: None,
            monitoring_leases: remote_monitor::MonitoringLeases::new(),
            monitoring_lease_tabs: std::collections::HashMap::new(),
            streamer_mode,
            network_watcher,
            network_watch_rx,
            network_change_count: 0,
            summon_hotkey_draft: summon_hotkey.clone().unwrap_or_else(|| tray::SummonHotkey {
                ctrl: true,
                alt: true,
                shift: false,
                super_key: false,
                key: "T".into(),
            }),
            summon_hotkey,
            process_is_elevated: terminal_activity::current_process_is_elevated(),
            tunnels: tunnel::Manager::new(),
            multi_split: None,
            split_resize_throttle: workspace_tabs::SplitResizeThrottle::new(),
            broadcast_groups: workspace_tabs::BroadcastGroups::default(),
            diagnostic_export_status: None,
            diagnostic_export_pick_requested: false,
            diagnostic_export_picker: None,
            diagnostic_export_rx: None,
            diagnostic_recent_messages: std::collections::VecDeque::new(),
            ppk_import_state: ssh_dialog::PpkImportState::default(),
            port_forwards_state: ssh_port_forward::PortForwardsPanelState::default(),
            asciicast_player_visible: false,
            asciicast_player: None,
            asciicast_player_parser: None,
            asciicast_player_last_time: None,
            asciicast_export_status: None,
            asciicast_last_cast_text: None,
            asciicast_picker: None,
            asciicast_io_rx: None,
            summon_hotkey_visible: false,
            summon_hotkey_error: String::new(),
            command_history: terminal_completion::CommandHistory::default(),
            command_history_load_rx,
            wsl_distros: Vec::new(),
            wsl_distros_rx,
            evicted_inline_image_ids: Vec::new(),
            output_triggers_manager,
            output_triggers_visible: false,
            output_trigger_draft: OutputTriggerDraft::default(),
            output_trigger_pending_delete: None,
            output_trigger_pending_enable: None,
            tab_trigger_highlights: std::collections::HashMap::new(),
            pending_clipboard_intake: None,
            pending_local_png_saves: Vec::new(),
            last_appearance_highlight: initial_appearance_highlight,
            auto_reconnect_pending: std::collections::HashMap::new(),
            post_reconnect_restore: std::collections::HashMap::new(),
            auto_reconnect_seen_ended: std::collections::HashSet::new(),
            terminal_export_rx: None,
            highlight_rules_io_rx: None,
            incident_report_rx: None,
            editor_pending_markdown_preview: None,
            pending_network_share_label: None,
            bg_save_error_tx,
            bg_save_error_rx,
            remembered_decisions: remembered_decisions::WindowState::default(),
            decision_undo_banner: None,
            cert_trust_ui: saved_connections::CertTrustUi::new(),
            group_add_menu: None,
            pending_paste_transform: paste_guard::PasteTransform::AsIs,
        };
        app.sync_snippets_to_consumers();
        app.register_known_streamer_identities();
        app.files
            .set_verify_transfer_checksum(app.appearance.verify_sftp_checksum());
        app.ssh_reachability
            .set_mode(app.appearance.reachability_mode());
        terminal::sync_shell_proxy_export(app.appearance.shell_proxy_export());
        if let (Some(tray), Some(hk)) = (&mut app.tray, &app.summon_hotkey) {
            let _ = tray.set_summon_hotkey(Some(hk));
        }
        if !app.error.is_empty() {
            app.message_log.push(app.error.clone());
        }
        if let Some(err) = close_preference_error {
            app.message_log.push(err);
        }
        if let Some(err) = app.network_shares.startup_load_error() {
            app.message_log.push(err);
        }
        if let Some(err) = app.s3.take_startup_load_error() {
            app.message_log.push(err);
        }
        app.sync_env_registries();
        if !app.workspace_tabs.has_pending_restore() {
            match workspace_tabs::load_pinned_checked() {
                Ok(Some(pinned)) => app.reopen_tabs(pinned),
                Ok(None) => {}
                Err(err) => app.message_log.push(format!("{err:#}")),
            }
        }
        app
    }

    fn named_credential_deny_message(deny: vault::NamedCredentialDeny) -> &'static str {
        match deny {
            vault::NamedCredentialDeny::NotFound => crate::i18n::text("msg.2fd1c0a5ab092b02"),
            vault::NamedCredentialDeny::HostPatternMismatch => {
                crate::i18n::text("msg.3ada6b0bf954e5b3")
            }
            vault::NamedCredentialDeny::UnencryptedDisallowed => {
                crate::i18n::text("msg.92ead0094f2e2e8c")
            }
            vault::NamedCredentialDeny::IntegrityMismatch => {
                crate::i18n::text("msg.e2370c08c8de00c0")
            }
            vault::NamedCredentialDeny::Rejected => crate::i18n::text("msg.fd24f6992147f986"),
            vault::NamedCredentialDeny::VaultLocked => crate::i18n::text("msg.254d0cfefcb3d816"),
        }
    }

    fn resolve_vault_secrets_for_session(
        &mut self,
        profile: &Session,
        passwords: &mut std::collections::HashMap<String, zeroize::Zeroizing<String>>,
        passphrases: &mut std::collections::HashMap<String, zeroize::Zeroizing<String>>,
    ) -> Result<(), vault::NamedCredentialDeny> {
        if !self.vault.is_unlocked() {
            return Ok(());
        }
        if let Some(cid) = profile
            .credential_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            let named_key = vault::named_credential_key(cid);
            if !passwords.contains_key(&named_key) && !passphrases.contains_key(&named_key) {
                match self
                    .vault
                    .resolve_named_credential_now(cid, &profile.host, true)
                {
                    Ok(Some(creds)) => {
                        if !creds.password.is_empty() {
                            passwords.insert(
                                named_key.clone(),
                                zeroize::Zeroizing::new(creds.password.clone()),
                            );
                        }
                        if !creds.passphrase.is_empty() {
                            passphrases.insert(
                                named_key,
                                zeroize::Zeroizing::new(creds.passphrase.clone()),
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(deny) => return Err(deny),
                }
            }
        }
        let pkey = vault::profile_key(profile);
        if !passwords.contains_key(&pkey) && !passphrases.contains_key(&pkey) {
            if let Some(creds) = self.vault.resolve_key_now(&pkey) {
                if !creds.password.is_empty() {
                    passwords.insert(pkey.clone(), zeroize::Zeroizing::new(creds.password.clone()));
                }
                if !creds.passphrase.is_empty() {
                    passphrases.insert(pkey, zeroize::Zeroizing::new(creds.passphrase.clone()));
                }
            }
        }
        Ok(())
    }

    fn open_deploy_key_for_session_index(&mut self, index: usize) {
        if !enterprise_policy::current().allow_ssh {
            self.error = crate::i18n::text("msg.596ebff47c93b467").into();
            return;
        }
        let req = self
            .sessions
            .get(index)
            .map(key_generator::Manager::read_public_key_bundle_for_session)
            .unwrap_or_else(|| key_generator::DeployKeyRequest {
                private_path: std::path::PathBuf::new(),
                public_path: std::path::PathBuf::new(),
                public_key: String::new(),
                fingerprint: String::new(),
            });
        self.deploy_vault_prompted_epoch = None;
        self.deploy_reported_deny = None;
        self.key_generator
            .open_deploy_for_profile_with_paths(index, req, None, None);
    }

    fn open_deploy_key_for_profile(&mut self, profile: &Session) {
        if !enterprise_policy::current().allow_ssh {
            self.error = crate::i18n::text("msg.596ebff47c93b467").into();
            return;
        }
        let target_key = vault::profile_key(profile);
        let matched_idx = self
            .sessions
            .iter()
            .position(|saved| {
                vault::profile_key(saved) == target_key && saved.name == profile.name
            })
            .or_else(|| {
                self.sessions
                    .iter()
                    .position(|saved| vault::profile_key(saved) == target_key)
            });
        let req = key_generator::Manager::read_public_key_bundle_for_session(profile);
        self.deploy_vault_prompted_epoch = None;
        self.deploy_reported_deny = None;
        match matched_idx {
            Some(idx) => {
                self.key_generator
                    .open_deploy_for_profile_with_paths(idx, req, None, None);
            }
            None => {
                self.key_generator
                    .open_deploy_for_ad_hoc_session(profile.clone(), req.public_key);
            }
        }
    }

    fn open(&mut self, profile: Option<Session>) {
        if let Some(profile) = profile.as_ref() {
            if !enterprise_policy::current().allow_ssh {
                self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                return;
            }
            if profile.x11 && self.x11_settings.starting() {
                if self.x11_pending_profiles.len() < 16 {
                    self.x11_pending_profiles.push_back(profile.clone());
                } else {
                    self.error = crate::i18n::text("msg.f1638430783afb97").into();
                }
                return;
            }
            let has_named_cred = !profile.uses_openssh()
                && profile
                    .credential_id
                    .as_deref()
                    .is_some_and(|id| !id.trim().is_empty());
            if let Some(cred_id) = has_named_cred
                .then(|| profile.credential_id.as_deref().map(str::trim))
                .flatten()
            {
                match self
                    .vault
                    .request_named_credential(cred_id, &profile.host, true)
                {
                    Ok(_) => {}
                    Err(vault::NamedCredentialDeny::VaultLocked)
                        if !self.vault.is_status_loaded() || self.vault.may_have_vault() =>
                    {
                        let epoch = self.vault.cancellation_epoch();
                        if self.vault_pending_ssh.len() < 16 {
                            self.vault_pending_ssh.push_back((epoch, profile.clone()));
                        } else {
                            self.error = crate::i18n::text("msg.f1638430783afb97").into();
                        }
                        return;
                    }
                    Err(deny) => {
                        self.error = Self::named_credential_deny_message(deny).into();
                    }
                }
            }
            if profile.vault_certificate.is_some() && !self.vault.is_unlocked() {
                self.vault.visible = true;
                let epoch = self.vault.cancellation_epoch();
                if self.vault_pending_ssh.len() < 16 {
                    self.vault_pending_ssh.push_back((epoch, profile.clone()));
                } else {
                    self.error = crate::i18n::text("msg.f1638430783afb97").into();
                }
                return;
            }
        }
        if profile.is_some() && !network_proxy::credentials_ready() {
            self.vault.visible = true;
            if self.proxy_pending_profiles.len() < 16 {
                self.proxy_pending_profiles.push_back((self.vault.cancellation_epoch(), profile.unwrap()));
            } else {
                self.error = crate::i18n::text("msg.f1638430783afb97").into();
            }
            return;
        }
        if let Some(profile) = profile {
            let needs_disk_cert_check = profile.vault_certificate.is_none()
                && profile.key.is_empty()
                && !profile.certificate.is_empty();
            if !needs_disk_cert_check {
                match self.ssh_terminal(profile) {
                    Ok(terminal) => self.push_terminal(terminal),
                    Err(error) => self.error = format!("{error:#}"),
                }
                return;
            }
            let (send, receive) = std::sync::mpsc::channel();
            if self.ssh_preflights.len() >= 16 {
                self.error = crate::i18n::text("msg.f1638430783afb97").into();
                return;
            }
            self.ssh_preflights.push((
                profile.name.clone(),
                format!("{}:{}", profile.host, profile.port),
                receive,
            ));
            std::thread::spawn(move || {
                let _ = send.send(ssh_session_info::normalize_profile(profile));
            });
            return;
        }
        let result = self.local_terminal(text_codec::TextEncoding::Utf8);
        match result {
            Ok(t) => self.push_terminal(t),
            Err(e) => self.error = format!("{e:#}"),
        }
    }

    fn local_terminal(&self, encoding: text_codec::TextEncoding) -> anyhow::Result<Terminal> {
        let mut command = terminal::local_command();
        terminal::apply_local_home(&mut command, false)?;
        let mut terminal =
            Terminal::spawn(crate::i18n::text("msg.25e6167fd50c87a3").into(), command)?;
        terminal.mark_restorable_local();
        terminal.set_encoding(encoding)?;
        Ok(terminal)
    }

    fn ssh_terminal(&mut self, profile: Session) -> anyhow::Result<Terminal> {
        let name = profile.name.clone();
        let endpoint = format!("{}:{}", profile.host, profile.port);
        let result = self.connect_ssh_terminal(profile);
        if let Err(error) = &result {
            self.connection_error_log.record(
                connection_error_log::Protocol::Ssh,
                &name,
                &endpoint,
                &format!("{error:#}"),
            );
        }
        result
    }

    fn spawn_openssh_terminal(
        &mut self,
        profile: Session,
        certificate: Option<&str>,
    ) -> anyhow::Result<Terminal> {
        if profile.x11 {
            let mut x11_check = portable_pty::CommandBuilder::new("ssh");
            self.x11_settings.apply(&mut x11_check)?;
        }
        let diagnostic = ssh_session_info::OpenSsh::new(&profile)?;
        let mut command_profile = profile.clone();
        if let Some(certificate) = certificate {
            command_profile.certificate = diagnostic.install_certificate(certificate)?;
            command_profile.vault_certificate = None;
        }
        let mut command = command_profile.command_with_terminal_options_and_registry(
            &diagnostic.options(),
            Some(self.appearance.env_registry()),
            false,
        )?;
        let proxy_cleanup_args: Vec<String> = command
            .get_argv()
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let cleanup_proxy_files = |args: &[String]| {
            for arg in args {
                if arg.contains("ProxyCommand=") {
                    network_proxy::cleanup_proxy_option_file(arg);
                }
            }
        };
        if let Some(socket) = self.ssh_agent.socket() {
            command.env("SSH_AUTH_SOCK", socket);
        }
        if profile.x11 {
            if let Err(error) = self.x11_settings.apply(&mut command) {
                cleanup_proxy_files(&proxy_cleanup_args);
                return Err(error);
            }
        }
        let connection = match terminal_io::Connection::pty_ssh(command, diagnostic) {
            Ok(connection) => connection,
            Err(error) => {
                cleanup_proxy_files(&proxy_cleanup_args);
                return Err(error);
            }
        };
        let mut terminal = Terminal::from_io(profile.name.clone(), connection, None);
        terminal.set_encoding(profile.encoding)?;
        terminal.track_ssh_directory(profile);
        Ok(terminal)
    }

    fn connect_ssh_terminal(&mut self, profile: Session) -> anyhow::Result<Terminal> {
        self.connect_ssh_terminal_with_options(profile, None, true)
    }

    fn connect_ssh_terminal_with_options(
        &mut self,
        profile: Session,
        explicit_password: Option<zeroize::Zeroizing<String>>,
        allow_openssh_fallback: bool,
    ) -> anyhow::Result<Terminal> {
        if !enterprise_policy::current().allow_ssh {
            anyhow::bail!(crate::i18n::text("msg.596ebff47c93b467"));
        }
        let certificate = if let Some(id) = profile.vault_certificate.as_deref() {
            if !self.vault.is_unlocked() {
                self.vault.visible = true;
                anyhow::bail!(crate::i18n::text("msg.ea549be251e88886"));
            }
            Some(
                self.vault
                    .ssh_certificate(id)
                    .map(|value| zeroize::Zeroizing::new(value.to_owned()))
                    .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.6282324c263a0082")))?,
            )
        } else {
            None
        };
        if enterprise_policy::current().allow_ping
            && profile.jump.trim().is_empty()
            && profile.file_proxy.is_none()
        {
            self.ssh_reachability
                .start_endpoint(&profile.host, profile.port);
        }
        profile.options.validate()?;
        let origin = profile.clone();
        let mut launch_profile = profile;
        sftp::set_profile_totp_config(
            &launch_profile.host,
            launch_profile.port,
            &launch_profile.user,
            launch_profile.totp_config(),
        );
        if launch_profile.totp_enabled {
            let secret = self.vault.resolve_ssh_totp_secret_now(&launch_profile);
            sftp::set_profile_totp_secret(
                &launch_profile.host,
                launch_profile.port,
                &launch_profile.user,
                secret,
            );
        } else {
            sftp::clear_profile_totp_secret(
                &launch_profile.host,
                launch_profile.port,
                &launch_profile.user,
            );
        }
        if launch_profile.options.connect_method == ssh_options::ConnectMethod::Auto {
            let key = vault::profile_key(&launch_profile);
            if let Some(&cached) = self.ssh_auto_route_cache.get(&key) {
                if !cached.is_openssh() {
                    launch_profile.options.connect_method = cached;
                }
            }
        }
        if !launch_profile.uses_openssh() {
            if explicit_password.is_none() {
                if let Some(cred_id) = launch_profile
                    .credential_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                {
                    if let Err(deny) =
                        self.vault
                            .request_named_credential(cred_id, &launch_profile.host, true)
                    {
                        self.error = Self::named_credential_deny_message(deny).into();
                    }
                }
            }
            let fallback = allow_openssh_fallback && origin.can_auto_fallback_to_openssh();
            let mut terminal = self.files.ssh_terminal_with_options(
                launch_profile,
                self.ssh_agent.socket(),
                explicit_password,
                fallback,
            )?;
            terminal.ssh_fallback_tried_builtin = true;
            terminal.ssh_fallback_origin_profile = Some(origin);
            return Ok(terminal);
        }
        let active_method = if launch_profile.options.connect_method.is_openssh() {
            launch_profile.options.connect_method
        } else {
            ssh_options::ConnectMethod::OpenSsh
        };
        let mut terminal = self.spawn_openssh_terminal(
            launch_profile,
            certificate.as_ref().map(|value| value.as_str()),
        )?;
        terminal.ssh_active_method = active_method;
        terminal.ssh_fallback_tried_openssh.push(active_method);
        terminal.ssh_fallback_origin_profile = Some(origin);
        if !allow_openssh_fallback {
            terminal.ssh_fallback_exhausted = true;
        }
        terminal.push_ssh_connect_log(format!("[OpenSSH] Method: {}", active_method.log_name()));
        Ok(terminal)
    }

    fn persist_ssh_connect_method(
        &mut self,
        origin: &Session,
        method: ssh_options::ConnectMethod,
    ) {
        if method == ssh_options::ConnectMethod::Auto {
            return;
        }
        let origin_key = vault::profile_key(origin);
        if !method.is_openssh() {
            self.ssh_auto_route_cache.insert(origin_key.clone(), method);
        }
        let matched_idx = self
            .sessions
            .iter()
            .position(|saved| vault::profile_key(saved) == origin_key && saved.name == origin.name)
            .or_else(|| {
                self.sessions
                    .iter()
                    .position(|saved| vault::profile_key(saved) == origin_key)
            });
        if let Some(idx) = matched_idx {
            if self.sessions[idx].options.connect_method != method {
                let mut updated = self.sessions.clone();
                updated[idx].options.connect_method = method;
                if session::save(&self.sessions, &updated).is_ok() {
                    self.sessions = updated;
                    if self.editing_session == Some(idx) {
                        self.draft.options.connect_method = method;
                    }
                }
            } else if self.editing_session == Some(idx) {
                self.draft.options.connect_method = method;
            }
        }
    }

    fn save_ssh_profile(&mut self) -> anyhow::Result<()> {
        self.draft.apply_connection_defaults();
        let mut profile = self.draft.clone();
        if profile.name.trim().is_empty() {
            profile.name = profile.host.clone();
        }
        profile.group = profile.group.trim().to_owned();
        profile.fixed_title = profile.fixed_title.trim().to_owned();
        let mut updated = self.sessions.clone();
        let previous = self.editing_session.and_then(|index| self.sessions.get(index)).cloned();
        if let Some(index) = self.editing_session {
            updated[index] = profile.clone();
        } else {
            updated.push(profile.clone());
        }
        session::save(&self.sessions, &updated)?;
        if let Some(pending_totp) = self.ppk_import_state.take_pending_totp_secret() {
            match pending_totp {
                Some(secret) => {
                    let _ = self.vault.store_ssh_totp_secret(&profile, secret);
                }
                None => {
                    let _ = self.vault.remove_ssh_totp_secret(&profile);
                }
            }
        }
        self.ppk_import_state.clear();
        let password = std::mem::take(&mut self.draft_password);
        let password = if self.draft_password_changed { password } else { Default::default() };
        self.draft_password_changed = false;
        self.sessions = updated;
        self.register_known_streamer_identities();
        self.offer_profile_move(previous, profile, password);
        self.draft = Session::default();
        self.draft_certificate_file = None;
        self.editing_session = None;
        self.dialog = false;
        Ok(())
    }

    fn offer_profile_move(
        &mut self,
        previous: Option<Session>,
        destination: Session,
        password: zeroize::Zeroizing<String>,
    ) {
        if let Some(previous) = previous.filter(|old| self.vault.should_offer_profile_move(old, &destination)) {
            self.profile_move_offers.push_back(ProfileMoveOffer {
                previous,
                destination,
                password,
                waiting: None,
            });
        } else {
            self.files.offer_password(destination, password);
        }
    }

    fn show_profile_move_offer(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;
        let Some(mut offer) = self.profile_move_offers.pop_front() else { return };
        let new = vault::profile_key(&offer.destination);
        let is_current = self.sessions.iter().any(|profile| vault::profile_key(profile) == new);
        if let Some(waiting) = &offer.waiting {
            match waiting.try_recv() {
                Err(TryRecvError::Empty) => {
                    self.profile_move_offers.push_front(offer);
                    return;
                }
                Ok(Err(error)) => self.error = crate::tr_format!("msg.4a206d31e5bb6789", error = error),
                Ok(Ok(_)) | Err(TryRecvError::Disconnected) => {}
            }
        } else if is_current {
            let old = vault::profile_key(&offer.previous);
            let shared = self.sessions.iter().any(|profile| vault::profile_key(profile) == old);
            let describe = |profile: &Session| {
                let mut label = vault::profile_label(profile);
                if !profile.key.is_empty() {
                    label.push_str(" · ");
                    label.push_str(&profile.key);
                }
                label
            };
            let mut open = true;
            let mut confirm = false;
            let mut decline = false;
            ui_dialogs::Window::new("msg.78dd73fcda60e0c2")
                .id(egui::Id::new("ssh-profile-move-credentials"))
                .modal(true)
                .open(&mut open)
                .default_width(540.)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.ae3dee92c522def0"));
                    ui.add(egui::Label::new(format!("{} → {}", describe(&offer.previous), describe(&offer.destination))).wrap());
                    if shared {
                        ui.label(crate::i18n::text("msg.7fd3f590c17bbea9"));
                    }
                    ui_widgets::dialog_actions(ui, |ui| {
                        decline = ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked();
                        confirm = ui_widgets::primary_action(ui, crate::i18n::text("msg.78dd73fcda60e0c2")).clicked();
                    });
                    if !decline && !confirm && ui_widgets::modal_enter_pressed(ui) {
                        confirm = true;
                    }
                });
            if open && !decline {
                if confirm {
                    let transfer = vault::ProfileMove {
                        old, new, label: vault::profile_label(&offer.destination),
                        shared_source_confirmed: shared,
                    };
                    match self.vault.move_saved_profile(transfer) {
                        Ok(waiting) => {
                            offer.waiting = Some(waiting);
                            self.profile_move_offers.push_front(offer);
                            return;
                        }
                        Err(error) => self.error = crate::tr_format!("msg.4a206d31e5bb6789", error = error),
                    }
                } else {
                    self.profile_move_offers.push_front(offer);
                    return;
                }
            }
        }
        if is_current {
            self.files.offer_password(offer.destination, offer.password);
        }
    }

    fn start_save_ssh_profile(&mut self) -> anyhow::Result<()> {
        self.draft.validate_file_proxy()?;
        self.draft.validate_command()?;
        if let Some(path) = self.draft_certificate_file.clone() {
            if !self.vault.is_unlocked() {
                self.draft_certificate_unlock = Some(self.vault.cancellation_epoch());
                self.vault.visible = true;
                return Ok(());
            }
            self.draft_certificate_import = Some(self.vault.import_ssh_certificate(path)?);
        } else {
            self.save_ssh_profile()?;
        }
        Ok(())
    }

    fn pick_ssh_profile_file(&mut self, ui: &egui::Ui, target: SshProfileFile) {
        if self.profile_picker.is_some() {
            return;
        }
        let viewport = ui.ctx().viewport_id();
        let (Some(owner), Some(broker)) = (
            ui_dialogs::owner_identity(ui.ctx(), viewport),
            self.file_picker_broker.as_mut(),
        ) else {
            self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
            return;
        };
        let (title, mode, preference) = match target {
            SshProfileFile::Key => (
                "msg.17f00b12c6c25727",
                file_picker::Mode::OpenFile,
                "ssh-credential-directory.json",
            ),
            SshProfileFile::Certificate => (
                "msg.98b8815f7256ba96",
                file_picker::Mode::OpenFile,
                "ssh-credential-directory.json",
            ),
            SshProfileFile::LogFolder => (
                "msg.db143e557c168541",
                file_picker::Mode::Folder,
                "ssh-log-directory.json",
            ),
        };
        broker.activate_owner(owner);
        let request = file_picker::Request {
            id: egui::Id::new("ssh-profile-file-picker"),
            owner: viewport,
            title: Some(title),
            mode,
            directory: directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default(),
            suggested_name: Default::default(),
            filters: Vec::new(),
        };
        let options = file_picker::Options {
            compact: true,
            directory_preference: Some(preference),
            ..Default::default()
        };
        match broker.client().submit_with_options(request, owner, options) {
            Ok(ticket) => self.profile_picker = Some((ticket, target, owner, self.editing_session)),
            Err(_) => self.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into(),
        }
    }

    fn sync_env_registries(&mut self) {
        let registry = self.appearance.env_registry().clone();
        self.rdp.set_env_registry(&registry);
        self.vnc.set_env_registry(&registry);
        self.ftp.set_env_registry(&registry);
        self.ports.set_env_registry(&registry);
        self.files.set_env_registry(&registry);
        for tab in &mut self.tabs {
            let is_prod = registry.is_prod(tab.environment());
            tab.set_prod_environment(is_prod);
        }
    }

    fn apply_terminal_defaults(&self, terminal: &mut Terminal) {
        let is_prod = self.tab_is_prod(terminal);
        terminal.set_prod_environment(is_prod);
        terminal.set_completion_mode(self.appearance.completion_mode());
        terminal.set_inline_graphics_enabled(self.appearance.inline_graphics_enabled());
        terminal.sync_output_triggers(&self.output_triggers_manager.to_store());
        terminal.set_command_history(self.command_history.clone());
        if !self.wsl_distros.is_empty() {
            terminal.set_wsl_distros(self.wsl_distros.clone());
        }
    }

    fn start_port_terminal_logging(&self, terminal: &mut Terminal) {
        if terminal.is_cold() || terminal.ended || terminal.log.is_active() {
            return;
        }
        let global = self.appearance.global_session_logging();
        match terminal.workspace_tab() {
            Some(workspace_tabs::Tab::Port(profile)) => {
                let cfg = profile.effective_logging_config();
                if let Some(effective) = cfg.resolve_effective(&global) {
                    if let Ok(root) = storage::path("logs") {
                        let log_ctx = profile.log_template_context();
                        let _ = terminal.log.start_session_log(root, effective, log_ctx);
                    }
                }
            }
            Some(workspace_tabs::Tab::Ssh(_)) => {}
            _ if terminal.ssh_host().is_none() => {
                if global.mode == terminal_log::LogMode::Always {
                    if let Some(effective) = global.resolve_effective(&global) {
                        if let Ok(root) = storage::path("logs") {
                            let log_ctx = terminal_log::LogTemplateContext {
                                host: "localhost".into(),
                                session: terminal.title.clone(),
                                ..Default::default()
                            };
                            let _ = terminal.log.start_session_log(root, effective, log_ctx);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn push_terminal(&mut self, mut terminal: Terminal) {
        if let Some(prev) = self.tabs.get_mut(self.selected) {
            prev.shrink_idle_buffers();
        }
        if self.active_rdp_tab.take().is_some() {
            self.rdp.release_all_input();
        }
        if terminal.ssh_host().is_some() && !terminal.is_cold() {
            self.pending_ssh_focus = Some(terminal.id);
        }
        terminal.font_zoom = terminal.ssh_profile_for_navigation()
            .and_then(|profile| self.ssh_view_zoom.get_or_average(profile, ssh_view_zoom::View::Terminal));
        terminal.configure_history(self.appearance.scrollback_lines());
        terminal.configure_global_logging(self.appearance.global_session_logging());
        terminal.set_highlight_config(self.highlight_config.clone());
        self.apply_terminal_defaults(&mut terminal);
        self.start_port_terminal_logging(&mut terminal);
        let tab_id = terminal.id;
        let is_prod = self.tab_is_prod(&terminal);
        self.broadcast_groups.register_tab(tab_id, is_prod);
        self.tabs.push(terminal);
        self.selected = self.tabs.len() - 1;
    }

    fn push_terminal_background(&mut self, mut terminal: Terminal) {
        terminal.font_zoom = terminal.ssh_profile_for_navigation()
            .and_then(|profile| self.ssh_view_zoom.get_or_average(profile, ssh_view_zoom::View::Terminal));
        terminal.configure_history(self.appearance.scrollback_lines());
        terminal.configure_global_logging(self.appearance.global_session_logging());
        terminal.set_highlight_config(self.highlight_config.clone());
        self.apply_terminal_defaults(&mut terminal);
        self.start_port_terminal_logging(&mut terminal);
        let tab_id = terminal.id;
        let is_prod = self.tab_is_prod(&terminal);
        self.broadcast_groups.register_tab(tab_id, is_prod);
        let was_empty = self.tabs.is_empty();
        self.tabs.push(terminal);
        if was_empty {
            self.selected = 0;
        }
    }

    fn replace_terminal(&mut self, target: u64, terminal: Terminal) -> anyhow::Result<()> {
        self.replace_terminal_background(target, terminal, false)
    }

    fn replace_terminal_background(
        &mut self,
        target: u64,
        mut terminal: Terminal,
        preserve_selection: bool,
    ) -> anyhow::Result<()> {
        self.ai.disable(target);
        let index = self
            .tabs
            .iter()
            .position(|tab| tab.id == target)
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.caf817dccf6a7142")))?;
        if let Some(log) = self.tabs[index].log.take_for_tab_close() {
            self.closing_terminal_logs.push(log);
        }
        self.evicted_inline_image_ids
            .extend(self.tabs[index].drain_all_inline_image_ids());
        if let Some((host, port, user)) = self.monitoring_lease_tabs.remove(&target) {
            self.monitoring_leases.release(&host, port, &user);
        }
        self.auto_reconnect_pending.remove(&target);
        self.post_reconnect_restore.remove(&target);
        self.auto_reconnect_seen_ended.remove(&target);
        self.tab_trigger_highlights.remove(&target);
        if let Some(visible) = self.ssh_explorer_visible.remove(&target) {
            self.ssh_explorer_visible.insert(terminal.id, visible);
        }
        let was_snippets_target = self.snippets_ui.bound_tab_id() == Some(target);
        let was_pf_target = self.port_forwards_state.bound_tab_id() == Some(target);
        let was_ht_target = self.host_tools_state.bound_tab_id() == Some(target);
        let was_detached = self.detached_tabs.remove(&target);
        if was_detached {
            self.detached_tabs.insert(terminal.id);
        }
        let reconnected_id = terminal.id;
        let reconnected_label = self.streamer_mode.mask_display(&terminal.tab_title());
        let reconnected_host = terminal
            .ssh_profile_for_navigation()
            .map(|p| terminal_directory::format_host_port(&p.host, p.port));
        let reconnected_env = terminal.environment().to_owned();
        let reconnected_is_prod = self.tab_is_prod(&terminal);
        if was_snippets_target {
            self.snippets_ui.bind_target(saved_snippets::SnippetTargetInfo {
                tab_id: reconnected_id,
                tab_label: reconnected_label.clone(),
                host: reconnected_host.clone(),
                environment: reconnected_env.clone(),
                is_prod: reconnected_is_prod,
                detached: was_detached,
            });
        }
        if was_pf_target {
            self.port_forwards_state.bind_target(ssh_port_forward::PortForwardsTarget {
                tab_id: reconnected_id,
                label: reconnected_label.clone(),
                host: reconnected_host.clone(),
                environment: reconnected_env.clone(),
                is_prod: reconnected_is_prod,
            });
        }
        if was_ht_target {
            self.host_tools_pending_req = None;
            let _ = self.host_tools_state.bind_target(
                host_tools::HostToolsTarget {
                    tab_id: reconnected_id,
                    label: reconnected_label,
                    host: reconnected_host,
                    environment: reconnected_env,
                    is_prod: reconnected_is_prod,
                },
                self.host_tools_state.service_manager,
            );
        }
        if let Some(wave_target) = self.wave_sessions.remove(&target) {
            self.wave_sessions.insert(terminal.id, wave_target);
        }
        let _ = self.wave_launcher.remap_tab_id(target, terminal.id);
        terminal.font_zoom = terminal.ssh_profile_for_navigation()
            .and_then(|profile| self.ssh_view_zoom.get_or_average(profile, ssh_view_zoom::View::Terminal));
        terminal.configure_history(self.appearance.scrollback_lines());
        terminal.configure_global_logging(self.appearance.global_session_logging());
        terminal.set_highlight_config(self.highlight_config.clone());
        self.apply_terminal_defaults(&mut terminal);
        let is_prod = self.tab_is_prod(&terminal);
        self.broadcast_groups.remap_tab_id(target, terminal.id, is_prod);
        self.start_port_terminal_logging(&mut terminal);
        if let Some(pair) = &mut self.split_tabs {
            for id in pair {
                if *id == target {
                    *id = terminal.id;
                }
            }
        }
        if let Some(ms) = &mut self.multi_split {
            let _ = ms.remap_tab_id(target, terminal.id);
        }
        terminal.pinned = self.tabs[index].pinned;
        terminal.custom_title = self.tabs[index].custom_title.clone();
        if self.tabs[index].has_visible_output() && !self.tabs[index].is_cold() {
            terminal.preserve_scrollback_from(&self.tabs[index]);
        }
        if terminal.ssh_host().is_some() && !preserve_selection && !was_detached {
            self.selected = index;
            self.pending_ssh_focus = Some(terminal.id);
        }
        self.tabs[index] = terminal;
        Ok(())
    }

    fn reconnect_terminal_tab(&mut self, target: u64, profile: terminal::Reconnect) {
        if self.wave_launcher.explicit_connect_prod(target) {
            self.wave_sessions.insert(target, profile);
            self.poll_wave_launcher_with_focus(Some(target));
            return;
        }
        self.reconnect_terminal_tab_with_focus(target, profile, false);
    }

    fn reconnect_terminal_tab_with_focus(
        &mut self,
        target: u64,
        profile: terminal::Reconnect,
        preserve_selection: bool,
    ) {
        let policy = enterprise_policy::current();
        if let terminal::Reconnect::Ssh(ref ssh_profile) = profile {
            if !policy.allow_ssh {
                let err = crate::i18n::text("msg.596ebff47c93b467").to_owned();
                if self.wave_sessions.remove(&target).is_some() {
                    let _ = self.wave_launcher.mark_failed(target, err.clone());
                }
                self.error = err;
                return;
            }
            let has_named_cred = !ssh_profile.uses_openssh()
                && ssh_profile
                    .credential_id
                    .as_deref()
                    .is_some_and(|id| !id.trim().is_empty());
            let mut needs_named_unlock = false;
            if let Some(cred_id) = has_named_cred
                .then(|| ssh_profile.credential_id.as_deref().map(str::trim))
                .flatten()
            {
                match self
                    .vault
                    .request_named_credential(cred_id, &ssh_profile.host, true)
                {
                    Ok(_) => {}
                    Err(vault::NamedCredentialDeny::VaultLocked)
                        if !self.vault.is_status_loaded() || self.vault.may_have_vault() =>
                    {
                        needs_named_unlock = true;
                    }
                    Err(deny) => {
                        self.error = Self::named_credential_deny_message(deny).into();
                    }
                }
            }
            let needs_cert_unlock =
                ssh_profile.vault_certificate.is_some() && !self.vault.is_unlocked();
            let needs_proxy_creds = !network_proxy::credentials_ready()
                && (!self.vault.is_status_loaded()
                    || (!self.vault.is_unlocked() && self.vault.may_have_vault())
                    || network_proxy::connection_vault_load_pending(&self.vault));
            if needs_named_unlock || needs_cert_unlock || needs_proxy_creds {
                if needs_cert_unlock
                    || (!self.vault.is_unlocked()
                        && self.vault.is_status_loaded()
                        && self.vault.may_have_vault())
                {
                    self.vault.visible = true;
                }
                let epoch = self.vault.cancellation_epoch();
                if self.vault_pending_reconnect.len() < 16 {
                    self.vault_pending_reconnect
                        .push_back((epoch, target, ssh_profile.clone()));
                } else {
                    let err = crate::i18n::text("msg.f1638430783afb97").to_owned();
                    if self.wave_sessions.remove(&target).is_some() {
                        let _ = self.wave_launcher.mark_failed(target, err.clone());
                    }
                    self.error = err;
                }
                return;
            }
        } else if let terminal::Reconnect::Port(ref port_profile) = profile {
            if !port_profile.allowed_by_policy(&policy) {
                let err = crate::i18n::text("msg.596ebff47c93b467").to_owned();
                if self.wave_sessions.remove(&target).is_some() {
                    let _ = self.wave_launcher.mark_failed(target, err.clone());
                }
                self.error = err;
                return;
            }
        }
        let result = match profile {
            terminal::Reconnect::Local(encoding) => self
                .local_terminal(encoding)
                .and_then(|tab| self.replace_terminal_background(target, tab, preserve_selection)),
            terminal::Reconnect::Ssh(profile) => {
                let has_named_cred = profile
                    .credential_id
                    .as_deref()
                    .is_some_and(|id| !id.trim().is_empty());
                let saved_pw = (!has_named_cred)
                    .then(|| self.files.terminal_password(target))
                    .flatten();
                self.connect_ssh_terminal_with_options(profile, saved_pw.clone(), true)
                    .and_then(|tab| {
                        if let Some(pw) = saved_pw {
                            self.files.set_terminal_password(tab.id, pw);
                        }
                        self.replace_terminal_background(target, tab, preserve_selection)
                    })
            }
            terminal::Reconnect::Port(profile) => self
                .ports
                .reconnect(profile, target)
                .and_then(|opened| match opened {
                    Some(opened) => {
                        self.replace_terminal_background(target, opened.terminal, preserve_selection)
                    }
                    None => Ok(()),
                }),
            terminal::Reconnect::Launcher(_) => Ok(()),
        };
        if let Err(error) = result {
            let text = format!("{error:#}");
            if self.wave_sessions.remove(&target).is_some() {
                let _ = self.wave_launcher.mark_failed(target, text.clone());
            }
            self.error = text;
        }
    }

    fn close_terminal_tab(&mut self, id: u64) {
        self.close_terminal_tab_inner(id, false);
    }

    fn close_terminal_tab_inner(&mut self, id: u64, force: bool) {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        if !force && self.tabs[index].pinned {
            return;
        }
        self.ai.disable(id);
        if let Some(log) = self.tabs[index].log.take_for_tab_close() {
            self.closing_terminal_logs.push(log);
        }
        self.evicted_inline_image_ids
            .extend(self.tabs[index].drain_all_inline_image_ids());
        if let Some((host, port, user)) = self.monitoring_lease_tabs.remove(&id) {
            self.monitoring_leases.release(&host, port, &user);
        }
        self.auto_reconnect_pending.remove(&id);
        self.post_reconnect_restore.remove(&id);
        self.auto_reconnect_seen_ended.remove(&id);
        self.tab_trigger_highlights.remove(&id);
        self.snippets_ui.on_target_closed(id);
        self.port_forwards_state.on_target_closed(id);
        if self.host_tools_state.on_target_closed(id) {
            self.host_tools_pending_req = None;
        }
        if let Some(saved_tab) = self.tabs[index].workspace_tab() {
            self.closed_tabs
                .push_front(ClosedWorkspaceTab::Terminal(saved_tab));
            while self.closed_tabs.len() > 10 {
                self.closed_tabs.pop_back();
            }
        }
        self.tabs.remove(index);
        self.broadcast_groups.remove_tab(id);
        if let Some(ms) = &mut self.multi_split {
            let valid = if ms.uses_tab_ids() {
                ms.remove_pane_id(id)
            } else {
                ms.close_or_tear_off_tab(index, self.tabs.len())
            };
            if !valid {
                self.multi_split = None;
                self.split_tabs = None;
            } else {
                self.sync_split_tabs_from_multi_split();
            }
        }
        self.detached_tabs.remove(&id);
        self.wave_sessions.remove(&id);
        let _ = self.wave_launcher.mark_failed(id, "closed".to_owned());
        if index < self.selected {
            self.selected -= 1;
        }
        self.selected = self.selected.min(self.tabs.len().saturating_sub(1));
        if self.split_tabs.is_some_and(|pair| pair.contains(&id)) {
            self.split_tabs = None;
        }
        self.pending_close_queue.retain(|queued| *queued != id);
        if self.pending_close == Some(id) {
            self.pending_close = self.pending_close_queue.pop_front();
        }
        if self.pending_ssh_focus == Some(id) {
            self.pending_ssh_focus = None;
        }
        if self.ssh_agent_tab == Some(id) {
            self.ssh_agent_tab = None;
            self.ssh_agent.refresh();
        }
    }

    pub(crate) fn reopen_closed_tab(&mut self) {
        let Some(saved) = self.closed_tabs.pop_front() else {
            return;
        };
        let policy = enterprise_policy::current();
        match saved {
            ClosedWorkspaceTab::Terminal(workspace_tabs::Tab::Local(encoding)) => {
                match self.local_terminal(encoding) {
                    Ok(tab) => self.push_terminal(tab),
                    Err(error) => self.error = format!("{error:#}"),
                }
            }
            ClosedWorkspaceTab::Terminal(workspace_tabs::Tab::Ssh(profile)) => {
                if !policy.allow_ssh {
                    self.error = crate::i18n::text("msg.c1412715ab2ece66").into();
                    return;
                }
                let tab = Terminal::cold_ssh(profile);
                self.push_terminal(tab);
            }
            ClosedWorkspaceTab::Terminal(workspace_tabs::Tab::Port(profile)) => {
                if !profile.allowed_by_policy(&policy) {
                    self.error = crate::i18n::text("msg.c003626c5a577c84").into();
                    return;
                }
                let tab = Terminal::cold_port(profile);
                self.push_terminal(tab);
            }
            ClosedWorkspaceTab::Terminal(workspace_tabs::Tab::Launcher(_)) => {}
            ClosedWorkspaceTab::Rdp(profile) => {
                if !policy.allow_rdp {
                    self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                    return;
                }
                if let Some(prev) = self.tabs.get_mut(self.selected) {
                    prev.shrink_idle_buffers();
                }
                let id = self.rdp.open_cold_tab(profile);
                self.active_rdp_tab = Some(id);
            }
        }
    }

    fn profiles_revision_hash(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.sessions.hash(&mut hasher);
        hasher.finish()
    }

    pub(crate) fn open_run_on_hosts_for_sessions(&mut self, sessions: Vec<Session>) {
        if !enterprise_policy::current().allow_ssh {
            self.error = crate::i18n::text("msg.c1412715ab2ece66").into();
            return;
        }
        let registry = self.appearance.env_registry().clone();
        let revision = self.profiles_revision_hash();
        self.run_on_hosts.open_sessions(
            &sessions,
            |session| {
                let resolved = registry.resolve(&session.environment);
                (resolved.is_prod(), resolved.display_label)
            },
            revision,
        );
    }

    fn start_wave_targets_with_meta(
        &mut self,
        targets: Vec<(terminal::Reconnect, bool, Option<String>)>,
    ) {
        if targets.is_empty() {
            return;
        }
        let policy = enterprise_policy::current();
        let registry = self.appearance.env_registry().clone();
        let mut items = Vec::with_capacity(targets.len());
        let had_tabs = !self.tabs.is_empty();
        for (target, pinned, custom_title) in targets {
            match target {
                terminal::Reconnect::Ssh(profile) => {
                    if !policy.allow_ssh {
                        continue;
                    }
                    let is_prod = registry.is_prod(&profile.environment);
                    let label = if profile.name.trim().is_empty() {
                        format!("{}@{}", profile.user, profile.host)
                    } else {
                        profile.name.clone()
                    };
                    let mut tab = Terminal::cold_ssh(profile.clone());
                    tab.pinned = pinned;
                    tab.custom_title = custom_title;
                    let tab_id = tab.id;
                    self.push_terminal_background(tab);
                    if !is_prod {
                        self.wave_sessions
                            .insert(tab_id, terminal::Reconnect::Ssh(profile));
                    }
                    items.push(workspace_tabs::WaveItem {
                        tab_id,
                        label,
                        is_prod,
                        cold: true,
                    });
                }
                terminal::Reconnect::Port(profile) => {
                    if !profile.allowed_by_policy(&policy) {
                        continue;
                    }
                    let is_prod = registry.is_prod(&profile.environment);
                    let label = if profile.name.trim().is_empty() {
                        profile.preview()
                    } else {
                        profile.name.clone()
                    };
                    let mut tab = Terminal::cold_port(profile.clone());
                    tab.pinned = pinned;
                    tab.custom_title = custom_title;
                    let tab_id = tab.id;
                    self.push_terminal_background(tab);
                    if !is_prod {
                        self.wave_sessions
                            .insert(tab_id, terminal::Reconnect::Port(profile));
                    }
                    items.push(workspace_tabs::WaveItem {
                        tab_id,
                        label,
                        is_prod,
                        cold: true,
                    });
                }
                terminal::Reconnect::Local(encoding) => {
                    match self.local_terminal(encoding) {
                        Ok(mut tab) => {
                            tab.pinned = pinned;
                            tab.custom_title = custom_title;
                            self.push_terminal_background(tab);
                        }
                        Err(err) => self.error = format!("{err:#}"),
                    }
                }
                terminal::Reconnect::Launcher(_) => {}
            }
        }
        if !had_tabs && !self.tabs.is_empty() {
            self.selected = 0;
        }
        if !items.is_empty() {
            self.wave_launcher.enqueue_batch(items, false);
            self.poll_wave_launcher();
        }
    }

    fn start_wave_targets(&mut self, targets: Vec<terminal::Reconnect>) {
        self.start_wave_targets_with_meta(
            targets
                .into_iter()
                .map(|t| (t, false, None))
                .collect(),
        );
    }

    fn poll_wave_launcher(&mut self) {
        self.poll_wave_launcher_with_focus(None);
    }

    fn poll_wave_launcher_with_focus(&mut self, focus_tab: Option<u64>) {
        if self.wave_launcher.is_idle() {
            return;
        }
        let tracked_ids: Vec<u64> = self.wave_sessions.keys().copied().collect();
        for tab_id in tracked_ids {
            if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
                let is_ssh = tab.ssh_host().is_some();
                if is_ssh {
                    if tab.ssh_authenticated() {
                        if self.wave_launcher.mark_connected(tab_id) {
                            self.wave_sessions.remove(&tab_id);
                        }
                    } else if !tab.is_cold() && (tab.ended || tab.ssh_connect_failed()) {
                        let reason = if tab.error.is_empty() {
                            "disconnected".to_owned()
                        } else {
                            tab.error.clone()
                        };
                        if self.wave_launcher.mark_failed(tab_id, reason) {
                            self.wave_sessions.remove(&tab_id);
                        }
                    }
                } else if !tab.is_cold() {
                    if tab.ended {
                        let reason = if tab.error.is_empty() {
                            "disconnected".to_owned()
                        } else {
                            tab.error.clone()
                        };
                        if self.wave_launcher.mark_failed(tab_id, reason) {
                            self.wave_sessions.remove(&tab_id);
                        }
                    } else if self.wave_launcher.mark_connected(tab_id) {
                        self.wave_sessions.remove(&tab_id);
                    }
                }
            } else if self.wave_launcher.mark_failed(tab_id, "closed".to_owned()) {
                self.wave_sessions.remove(&tab_id);
            }
        }
        for item in self.wave_launcher.next_wave() {
            if let Some(target_reconnect) = self.wave_sessions.get(&item.tab_id).cloned() {
                let preserve_selection = focus_tab != Some(item.tab_id);
                self.reconnect_terminal_tab_with_focus(
                    item.tab_id,
                    target_reconnect,
                    preserve_selection,
                );
            }
        }
    }

    fn open_workspace_sets_window(&mut self, ctx: &egui::Context, focus_name: bool) {
        self.workspace_sets_error.clear();
        self.workspace_set_collision = None;
        self.workspace_set_conflict = None;
        self.workspace_set_pending_save = None;
        self.workspace_sets_include_layout =
            self.multi_split.is_some() || self.split_tabs.is_some();
        if let Err(err) = self.workspace_sets_worker.start_load(Some(ctx.clone())) {
            self.workspace_sets_error = format!("{err:#}");
        }
        self.workspace_sets_focus_name = focus_name;
        self.workspace_sets_open = true;
    }

    fn poll_workspace_sets_worker(&mut self, ctx: &egui::Context) {
        let Some(reply) = self.workspace_sets_worker.poll() else {
            return;
        };
        match reply {
            workspace_tabs::WorkspaceSetsAsyncReply::Loaded(outcome) => match outcome {
                workspace_tabs::WorkspaceSetsLoadOutcome::Loaded { sets, stamp } => {
                    self.workspace_sets = sets;
                    self.workspace_sets_stamp = stamp;
                    self.workspace_sets_corrupt_error = None;
                    self.workspace_sets_error.clear();
                }
                workspace_tabs::WorkspaceSetsLoadOutcome::NotFound { stamp } => {
                    self.workspace_sets.clear();
                    self.workspace_sets_stamp = stamp;
                    self.workspace_sets_corrupt_error = None;
                    self.workspace_sets_error.clear();
                }
                workspace_tabs::WorkspaceSetsLoadOutcome::CorruptOrReadError { error } => {
                    self.workspace_sets.clear();
                    self.workspace_sets_corrupt_error = Some(error);
                    self.workspace_sets_error.clear();
                }
            },
            workspace_tabs::WorkspaceSetsAsyncReply::Upserted(outcome) => match outcome {
                workspace_tabs::WorkspaceSetWriteOutcome::Saved { sets, stamp } => {
                    self.workspace_sets = sets;
                    self.workspace_sets_stamp = stamp;
                    self.workspace_sets_corrupt_error = None;
                    self.workspace_set_name.clear();
                    self.workspace_sets_error.clear();
                    self.workspace_set_pending_save = None;
                    self.workspace_set_collision = None;
                    self.workspace_set_conflict = None;
                    ui_widgets::success_notification(ctx, "msg.f34df481a98cec8d");
                }
                workspace_tabs::WorkspaceSetWriteOutcome::NameCollision {
                    requested_name,
                    existing_name,
                    ..
                } => {
                    if let Some(pending) = self.workspace_set_pending_save.take() {
                        self.workspace_set_collision =
                            Some((pending, requested_name, existing_name));
                    }
                }
                workspace_tabs::WorkspaceSetWriteOutcome::FileChangedConflict { error } => {
                    let pending = self.workspace_set_pending_save.take();
                    self.workspace_set_conflict = Some((pending, None, error));
                }
                workspace_tabs::WorkspaceSetWriteOutcome::BlockedByCorruptFile { error } => {
                    self.workspace_set_pending_save = None;
                    self.workspace_sets_corrupt_error = Some(error);
                }
                workspace_tabs::WorkspaceSetWriteOutcome::Failed { error } => {
                    self.workspace_set_pending_save = None;
                    self.workspace_sets_error = error;
                }
            },
            workspace_tabs::WorkspaceSetsAsyncReply::Deleted(outcome) => match outcome {
                workspace_tabs::WorkspaceSetWriteOutcome::Saved { sets, stamp } => {
                    self.workspace_sets = sets;
                    self.workspace_sets_stamp = stamp;
                    self.workspace_sets_corrupt_error = None;
                    self.workspace_sets_error.clear();
                    self.workspace_set_conflict = None;
                }
                workspace_tabs::WorkspaceSetWriteOutcome::FileChangedConflict { error } => {
                    self.workspace_set_conflict = Some((None, None, error));
                }
                workspace_tabs::WorkspaceSetWriteOutcome::BlockedByCorruptFile { error } => {
                    self.workspace_sets_corrupt_error = Some(error);
                }
                workspace_tabs::WorkspaceSetWriteOutcome::Failed { error } => {
                    self.workspace_sets_error = error;
                }
                workspace_tabs::WorkspaceSetWriteOutcome::NameCollision { .. } => {}
            },
            workspace_tabs::WorkspaceSetsAsyncReply::Recovered(res) => match res {
                Ok((_, stamp)) => {
                    self.workspace_sets.clear();
                    self.workspace_sets_stamp = stamp;
                    self.workspace_sets_corrupt_error = None;
                    self.workspace_sets_error.clear();
                }
                Err(error) => {
                    self.workspace_sets_error = error;
                }
            },
        }
    }

    fn launch_workspace_set_wave(&mut self, set: &workspace_tabs::WorkspaceSet) {
        let registry = self.appearance.env_registry().clone();
        let snapshot = set.to_restore_snapshot(Some(&registry));
        let policy = enterprise_policy::current();
        let mut wave_targets = Vec::new();
        let mut opened_ids: Vec<Option<u64>> = vec![None; snapshot.tabs.len()];
        for (index, tab) in snapshot.tabs.iter().cloned().enumerate() {
            let meta = snapshot.tab_meta.get(index).cloned().unwrap_or_default();
            let restored = workspace_tabs::WorkspaceTab::new(tab.clone(), meta.cold)
                .for_startup_restore_with_registry(false, Some(&registry));
            match tab {
                workspace_tabs::Tab::Local(encoding) => match self.local_terminal(encoding) {
                    Ok(mut term) => {
                        term.pinned = meta.pinned;
                        term.custom_title = meta.custom_title;
                        opened_ids[index] = Some(term.id);
                        self.push_terminal_background(term);
                    }
                    Err(err) => self.error = format!("{err:#}"),
                },
                workspace_tabs::Tab::Ssh(profile) => {
                    if !policy.allow_ssh {
                        self.error = crate::i18n::text("msg.c003626c5a577c84").into();
                        continue;
                    }
                    if restored.is_prod_with_registry(Some(&registry)) || restored.cold {
                        let mut cold = Terminal::cold_ssh(profile);
                        cold.pinned = meta.pinned;
                        cold.custom_title = meta.custom_title;
                        let tab_id = cold.id;
                        let is_prod = restored.is_prod_with_registry(Some(&registry));
                        let label = cold.tab_title().into_owned();
                        opened_ids[index] = Some(tab_id);
                        self.push_terminal_background(cold);
                        if is_prod {
                            self.wave_launcher.enqueue(
                                workspace_tabs::WaveItem {
                                    tab_id,
                                    label,
                                    is_prod: true,
                                    cold: true,
                                },
                                false,
                            );
                        }
                    } else {
                        wave_targets.push((
                            index,
                            terminal::Reconnect::Ssh(profile),
                            meta.pinned,
                            meta.custom_title,
                        ));
                    }
                }
                workspace_tabs::Tab::Port(profile) => {
                    if !profile.allowed_by_policy(&policy) {
                        self.error = crate::i18n::text("msg.c003626c5a577c84").into();
                        continue;
                    }
                    if restored.is_prod_with_registry(Some(&registry)) || restored.cold {
                        let mut cold = Terminal::cold_port(profile);
                        cold.pinned = meta.pinned;
                        cold.custom_title = meta.custom_title;
                        let tab_id = cold.id;
                        let is_prod = restored.is_prod_with_registry(Some(&registry));
                        let label = cold.tab_title().into_owned();
                        opened_ids[index] = Some(tab_id);
                        self.push_terminal_background(cold);
                        if is_prod {
                            self.wave_launcher.enqueue(
                                workspace_tabs::WaveItem {
                                    tab_id,
                                    label,
                                    is_prod: true,
                                    cold: true,
                                },
                                false,
                            );
                        }
                    } else {
                        wave_targets.push((
                            index,
                            terminal::Reconnect::Port(profile),
                            meta.pinned,
                            meta.custom_title,
                        ));
                    }
                }
                workspace_tabs::Tab::Launcher(_) => {}
            }
        }
        let before_wave = self.tabs.len();
        let plain_targets: Vec<(terminal::Reconnect, bool, Option<String>)> = wave_targets
            .iter()
            .map(|(_, reconnect, pinned, title)| (reconnect.clone(), *pinned, title.clone()))
            .collect();
        self.start_wave_targets_with_meta(plain_targets);
        for (offset, (orig_idx, _, _, _)) in wave_targets.iter().enumerate() {
            if let Some(tab) = self.tabs.get(before_wave + offset) {
                opened_ids[*orig_idx] = Some(tab.id);
            }
        }
        if snapshot.multi_split().is_some() {
            let mut restoration = workspace_tabs::Restoration::new(snapshot);
            restoration.opened = opened_ids;
            let alive_ids: Vec<u64> = self
                .tabs
                .iter()
                .filter(|t| !self.detached_tabs.contains(&t.id))
                .map(|t| t.id)
                .collect();
            if let Some((ms, active_id)) = restoration.resolve_restored_split(&alive_ids) {
                self.multi_split = Some(ms);
                self.sync_split_tabs_from_multi_split();
                if let Some(sel_idx) = active_id
                    .and_then(|id| self.tabs.iter().position(|t| t.id == id))
                {
                    self.selected = sel_idx;
                }
            }
        }
    }

    fn show_workspace_sets_window(&mut self, ctx: &egui::Context) {
        self.poll_workspace_sets_worker(ctx);
        if !self.workspace_sets_open {
            return;
        }
        let mut open = self.workspace_sets_open;
        let mut save_requested = false;
        let mut reload_requested = false;
        let mut recover_requested = false;
        let mut restore_cold_idx: Option<usize> = None;
        let mut restore_wave_idx: Option<usize> = None;
        let mut delete_name: Option<String> = None;
        let mut close_clicked = false;
        let has_savable_tabs = self.tabs.iter().any(|tab| tab.workspace_tab().is_some());
        let has_active_split = self.multi_split.is_some() || self.split_tabs.is_some();
        let write_blocked =
            self.workspace_sets_corrupt_error.is_some() || self.workspace_sets_worker.is_busy();
        let env_registry = self.appearance.env_registry().clone();
        let owner_vp = ui_dialogs::Window::new("msg.8a992f069b2eb3fe")
            .id(egui::Id::new("workspace-sets-window"))
            .viewport_id();

        ui_dialogs::Window::new("msg.8a992f069b2eb3fe")
            .id(egui::Id::new("workspace-sets-window"))
            .open(&mut open)
            .default_size([560.0, 440.0])
            .show(ctx, |ui| {
                if let Some(err) = self.workspace_sets_corrupt_error.clone() {
                    ui_widgets::error_notification(
                        ui,
                        &format!("{}: {err}", crate::i18n::text("msg.3503f87d45f084b6")),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                !self.workspace_sets_worker.is_busy(),
                                egui::Button::new(crate::i18n::text("msg.da28911d8b6db75c")),
                            )
                            .clicked()
                        {
                            reload_requested = true;
                        }
                        if ui
                            .add_enabled(
                                !self.workspace_sets_worker.is_busy(),
                                egui::Button::new(crate::i18n::text("msg.bebf4bbe6b2fb7a6")),
                            )
                            .clicked()
                        {
                            recover_requested = true;
                        }
                    });
                    ui.separator();
                }
                ui.horizontal(|ui| {
                    ui_widgets::field_label(ui, crate::i18n::text("msg.c9eb348f52b2f5a5"));
                    let save_label = crate::i18n::text("msg.a8cc1bf91222485f");
                    let save_width = ui
                        .fonts(|fonts| {
                            fonts.layout_no_wrap(
                                save_label.to_owned(),
                                egui::TextStyle::Button.resolve(ui.style()),
                                egui::Color32::WHITE,
                            )
                        })
                        .size()
                        .x
                        + ui.spacing().button_padding.x * 2.0_f32
                        + ui.spacing().item_spacing.x * 2.0_f32
                        + 16.0_f32;
                    let field_width = (ui.available_width() - save_width).max(96.0_f32);
                    let edit = ui_widgets::pasteable_singleline_with_id(
                        ui,
                        ui.make_persistent_id("workspace-set-name-input"),
                        egui::TextEdit::singleline(&mut self.workspace_set_name)
                            .desired_width(field_width)
                            .char_limit(80),
                    );
                    if self.workspace_sets_focus_name {
                        edit.request_focus();
                        self.workspace_sets_focus_name = false;
                    }
                    let can_save = !write_blocked
                        && has_savable_tabs
                        && !self.workspace_set_name.trim().is_empty();
                    if ui_widgets::primary_enabled(ui, save_label, can_save)
                        .on_disabled_hover_text(crate::i18n::text("msg.ba573cd783f25203"))
                        .clicked()
                        || (can_save
                            && edit.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        save_requested = true;
                    }
                });
                if has_active_split {
                    ui.checkbox(
                        &mut self.workspace_sets_include_layout,
                        crate::i18n::text("msg.953b236d60cf6321"),
                    );
                }
                ui.separator();
                if self.workspace_sets_worker.is_busy() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.small(crate::i18n::text("msg.b6bdda06ec50fb8e"));
                    });
                }
                if self.workspace_sets.is_empty() {
                    ui.weak(crate::i18n::text("msg.8a7f661eb9bfa971"));
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("workspace-sets-list")
                        .max_height(260.0)
                        .show(ui, |ui| {
                            for (index, set) in self.workspace_sets.iter().enumerate() {
                                ui.push_id(("workspace-set", index, &set.name), |ui| {
                                    egui::Frame::group(ui.style())
                                        .inner_margin(8.0)
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal_wrapped(|ui| {
                                                ui.strong(&set.name);
                                                ui.small(crate::tr_format!(
                                                    "msg.1aec51173eb2458b",
                                                    count = set.tabs.len()
                                                ));
                                                let prod = set.prod_count(Some(&env_registry));
                                                if prod > 0 {
                                                    ui.colored_label(
                                                        Color32::from_rgb(255, 140, 140),
                                                        crate::tr_format!(
                                                            "msg.19cb51075c87fcaa",
                                                            count = prod
                                                        ),
                                                    );
                                                }
                                            });
                                            ui.horizontal_wrapped(|ui| {
                                                if ui
                                                    .button(crate::i18n::text(
                                                        "msg.a46e268dfc76369f",
                                                    ))
                                                    .clicked()
                                                {
                                                    restore_cold_idx = Some(index);
                                                }
                                                if ui_widgets::primary_action(
                                                    ui,
                                                    crate::i18n::text("msg.c59bbc633ba58690"),
                                                )
                                                .clicked()
                                                {
                                                    restore_wave_idx = Some(index);
                                                }
                                                if ui
                                                    .add_enabled(
                                                        !write_blocked,
                                                        egui::Button::new(crate::i18n::text(
                                                            "msg.038edde9e7beb6d5",
                                                        )),
                                                    )
                                                    .clicked()
                                                {
                                                    delete_name = Some(set.name.clone());
                                                }
                                            });
                                        });
                                });
                            }
                        });
                }
                ui_widgets::error_notification(ui, &self.workspace_sets_error);
                ui_widgets::dialog_actions(ui, |ui| {
                    close_clicked = ui
                        .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                        .clicked();
                });
            });

        self.workspace_sets_open = open && !close_clicked;

        if reload_requested {
            if let Err(err) = self.workspace_sets_worker.start_load(Some(ctx.clone())) {
                self.workspace_sets_error = format!("{err:#}");
            }
        } else if recover_requested {
            if let Err(err) = self
                .workspace_sets_worker
                .start_recover_with_backup(Some(ctx.clone()))
            {
                self.workspace_sets_error = format!("{err:#}");
            }
        } else if save_requested && !write_blocked {
            let snapshot = self.collect_workspace_snapshot();
            let set = workspace_tabs::WorkspaceSet::from_snapshot_with_layout(
                &self.workspace_set_name,
                &snapshot,
                Some(&env_registry),
                has_active_split && self.workspace_sets_include_layout,
            );
            self.workspace_set_pending_save = Some(set.clone());
            if let Err(err) = self.workspace_sets_worker.start_upsert(
                Some(ctx.clone()),
                set,
                self.workspace_sets_stamp.clone(),
                workspace_tabs::CollisionPolicy::AskOnCollision,
            ) {
                self.workspace_set_pending_save = None;
                self.workspace_sets_error = format!("{err:#}");
            }
        }
        if let Some(index) = restore_cold_idx {
            if let Some(set) = self.workspace_sets.get(index).cloned() {
                self.reopen_tabs(set.to_cold_snapshot());
                self.workspace_sets_open = false;
            }
        } else if let Some(index) = restore_wave_idx {
            if let Some(set) = self.workspace_sets.get(index).cloned() {
                self.launch_workspace_set_wave(&set);
                self.workspace_sets_open = false;
            }
        }
        if let Some(name) = delete_name {
            self.workspace_set_pending_delete = Some(name);
        }
        if let Some(target_name) = self.workspace_set_pending_delete.clone() {
            let mut confirm_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            ui_dialogs::Window::new("msg.5db87549827bde55")
                .id(egui::Id::new("workspace-set-delete-confirmation"))
                .owner(owner_vp)
                .open(&mut confirm_open)
                .modal(true)
                .collapsible(false)
                .resizable(false)
                .default_width(380.0)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!(
                        "msg.b1ce0ddd41b9da54",
                        name = &target_name
                    ));
                    ui_widgets::dialog_actions(ui, |ui| {
                        cancelled = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        confirmed = ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.038edde9e7beb6d5"),
                        )
                        .clicked();
                    });
                    if !cancelled && !confirmed && ui_widgets::modal_enter_pressed(ui) {
                        confirmed = true;
                    }
                    cancelled |= ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            if confirmed {
                self.workspace_set_pending_delete = None;
                if let Err(err) = self.workspace_sets_worker.start_delete(
                    Some(ctx.clone()),
                    target_name,
                    self.workspace_sets_stamp.clone(),
                ) {
                    self.workspace_sets_error = format!("{err:#}");
                }
            } else if cancelled || !confirm_open {
                self.workspace_set_pending_delete = None;
            }
        }
        if let Some((set, requested_name, existing_name)) = self.workspace_set_collision.clone() {
            let mut modal_open = true;
            let mut replace = false;
            let mut rename = false;
            let mut cancel = false;
            ui_dialogs::Window::new("msg.c20163fda1931290")
                .id(egui::Id::new("workspace-set-collision-confirmation"))
                .owner(owner_vp)
                .open(&mut modal_open)
                .modal(true)
                .collapsible(false)
                .resizable(false)
                .default_width(440.0)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!(
                        "msg.3c13849908f2f396",
                        name = &requested_name,
                        existing = &existing_name
                    ));
                    ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        rename = ui
                            .button(crate::i18n::text("msg.02e4f11754bcebce"))
                            .clicked();
                        replace = ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.c20163fda1931290"),
                        )
                        .clicked();
                    });
                    cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            if replace {
                self.workspace_set_collision = None;
                self.workspace_set_pending_save = Some(set.clone());
                if let Err(err) = self.workspace_sets_worker.start_upsert(
                    Some(ctx.clone()),
                    set,
                    self.workspace_sets_stamp.clone(),
                    workspace_tabs::CollisionPolicy::ReplaceExisting,
                ) {
                    self.workspace_set_pending_save = None;
                    self.workspace_sets_error = format!("{err:#}");
                }
            } else if rename {
                self.workspace_set_collision = None;
                self.workspace_sets_focus_name = true;
            } else if cancel || !modal_open {
                self.workspace_set_collision = None;
            }
        }
        if let Some((pending_set, _pending_del, error_msg)) = self.workspace_set_conflict.clone() {
            let mut modal_open = true;
            let mut reload = false;
            let mut force_replace = false;
            let mut cancel = false;
            ui_dialogs::Window::new("msg.8a992f069b2eb3fe")
                .id(egui::Id::new("workspace-set-conflict-confirmation"))
                .owner(owner_vp)
                .open(&mut modal_open)
                .modal(true)
                .collapsible(false)
                .resizable(false)
                .default_width(440.0)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.11e7602e445031bc"));
                    ui.small(&error_msg);
                    ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        if pending_set.is_some()
                            && ui
                                .button(crate::i18n::text("msg.b185aa6ce911413f"))
                                .clicked()
                        {
                            force_replace = true;
                        }
                        reload = ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.da28911d8b6db75c"),
                        )
                        .clicked();
                    });
                    cancel |= ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            if reload {
                self.workspace_set_conflict = None;
                if let Err(err) = self.workspace_sets_worker.start_load(Some(ctx.clone())) {
                    self.workspace_sets_error = format!("{err:#}");
                }
            } else if force_replace {
                self.workspace_set_conflict = None;
                if let Some(set) = pending_set {
                    let fresh_stamp = match workspace_tabs::load_workspace_sets_checked() {
                        workspace_tabs::WorkspaceSetsLoadOutcome::Loaded { stamp, .. }
                        | workspace_tabs::WorkspaceSetsLoadOutcome::NotFound { stamp } => {
                            Some(stamp)
                        }
                        workspace_tabs::WorkspaceSetsLoadOutcome::CorruptOrReadError { error } => {
                            self.workspace_sets_corrupt_error = Some(error);
                            None
                        }
                    };
                    if let Some(stamp) = fresh_stamp {
                        self.workspace_sets_stamp = stamp.clone();
                        self.workspace_set_pending_save = Some(set.clone());
                        if let Err(err) = self.workspace_sets_worker.start_upsert(
                            Some(ctx.clone()),
                            set,
                            stamp,
                            workspace_tabs::CollisionPolicy::ReplaceExisting,
                        ) {
                            self.workspace_set_pending_save = None;
                            self.workspace_sets_error = format!("{err:#}");
                        }
                    }
                }
            } else if cancel || !modal_open {
                self.workspace_set_conflict = None;
            }
        }
        if !self.workspace_sets_open {
            self.workspace_set_pending_delete = None;
            self.workspace_set_collision = None;
            self.workspace_set_conflict = None;
            self.workspace_set_pending_save = None;
        }
    }

    fn tab_is_prod(&self, tab: &Terminal) -> bool {
        self.appearance.env_registry().is_prod(tab.environment())
    }

    fn request_terminal_paste_for(&mut self, index: usize, text: String, broadcast: bool) {
        self.request_terminal_paste_inner(index, text, broadcast, false);
    }

    fn request_terminal_paste_with_preview_for(
        &mut self,
        index: usize,
        text: String,
        broadcast: bool,
    ) {
        self.request_terminal_paste_inner(index, text, broadcast, true);
    }

    fn request_terminal_paste_inner(
        &mut self,
        index: usize,
        text: String,
        broadcast: bool,
        force_preview: bool,
    ) {
        if text.is_empty() {
            return;
        }
        let Some(selected_tab) = self.tabs.get(index) else {
            return;
        };
        let selected_id = selected_tab.id;
        let is_detached = self.detached_tabs.contains(&selected_id);
        let broadcast = broadcast && !is_detached;
        let selected_is_prod = self.tab_is_prod(selected_tab);
        let any_broadcast_prod = broadcast
            && self.broadcast_include_prod
            && self.tabs.iter().any(|tab| {
                !tab.ended && !self.detached_tabs.contains(&tab.id) && self.tab_is_prod(tab)
            });
        let is_prod = selected_is_prod || any_broadcast_prod;
        let policy = self.appearance.paste_newline_policy();
        let analysis = if force_preview {
            Some(paste_guard::analyze(&text))
        } else {
            paste_guard::should_confirm_paste_with_policy(&text, is_prod, policy)
        };
        if let Some(analysis) = analysis {
            let owner_viewport = if is_detached {
                ui_dialogs::Window::new_display("")
                    .id(egui::Id::new(("detached-terminal-window", selected_id)))
                    .viewport_id()
            } else {
                egui::ViewportId::ROOT
            };
            self.pending_paste_transform = if analysis.trailing_break && analysis.lines == 1 {
                paste_guard::PasteTransform::StripTrailingNewline
            } else {
                paste_guard::PasteTransform::AsIs
            };
            self.pending_paste = Some(paste_guard::PendingPaste {
                text,
                analysis,
                is_prod,
                broadcast,
            });
            self.pending_paste_target = Some(selected_id);
            self.pending_paste_viewport = Some(owner_viewport);
        } else {
            self.execute_confirmed_paste_for(Some(selected_id), &text, broadcast);
        }
    }

    fn execute_confirmed_paste_for(
        &mut self,
        target_id: Option<u64>,
        text: &str,
        broadcast: bool,
    ) {
        if text.is_empty() {
            return;
        }
        if broadcast {
            self.send_terminal_input(|tab| tab.paste(text));
        } else {
            let tab = match target_id {
                Some(id) => self.tabs.iter_mut().find(|t| t.id == id),
                None => self.tabs.get_mut(self.selected),
            };
            if let Some(tab) = tab {
                if !tab.ended {
                    match tab.paste(text) {
                        Ok(bytes) => {
                            if Some(tab.id) != self.ssh_agent_tab {
                                self.macros.record(&bytes);
                            }
                        }
                        Err(err) => self.error = err.to_string(),
                    }
                }
            }
        }
    }

    fn queue_prod_close(&mut self, targets: Vec<ProdCloseTarget>) {
        if targets.is_empty() {
            return;
        }
        match &mut self.pending_prod_close {
            Some(existing) => {
                for target in targets {
                    if !existing.contains(&target) {
                        existing.push(target);
                    }
                }
            }
            None => self.pending_prod_close = Some(targets),
        }
    }

    fn enqueue_pending_close(&mut self, tab_id: u64) {
        if self.pending_close.is_none() {
            self.pending_close = Some(tab_id);
        } else if self.pending_close != Some(tab_id)
            && !self.pending_close_queue.contains(&tab_id)
        {
            self.pending_close_queue.push_back(tab_id);
        }
    }

    fn compact_inactive_terminals(&mut self) {
        let active_attached = (!self.rdp_tab_active()).then_some(self.selected);
        let split = self.split_tabs;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            let visible = active_attached == Some(idx)
                || split.is_some_and(|pair| pair.contains(&tab.id))
                || self.detached_tabs.contains(&tab.id);
            if !visible {
                tab.shrink_idle_buffers();
            }
        }
    }

    fn close_rdp_tab_by_id(&mut self, rdp_id: u64) {
        self.detached_rdp_tabs.remove(&rdp_id);
        if let Some(profile) = self.rdp.client_profile_by_id(rdp_id) {
            self.closed_tabs
                .push_front(ClosedWorkspaceTab::Rdp(profile));
            while self.closed_tabs.len() > 10 {
                self.closed_tabs.pop_back();
            }
        }
        let rdp_entries = self.rdp.tab_entries();
        if let Some(rdp_idx) = rdp_entries.iter().position(|(id, _, _, _)| *id == rdp_id) {
            self.rdp.close_client_at(rdp_idx);
        }
        if self.active_rdp_tab == Some(rdp_id) {
            self.active_rdp_tab = self
                .attached_rdp_entries()
                .first()
                .map(|(_, id, _, _, _)| *id);
        }
    }

    fn request_close_tabs(&mut self, ids: Vec<u64>) {
        let mut live_prod = Vec::new();
        let mut others = Vec::new();
        for id in ids {
            if let Some(tab) = self.tabs.iter().find(|t| t.id == id) {
                if tab.pinned {
                    continue;
                }
                if !tab.ended && !tab.is_cold() && self.tab_is_prod(tab) {
                    live_prod.push(ProdCloseTarget::Terminal(id));
                } else {
                    others.push(id);
                }
            }
        }
        for id in others {
            self.close_terminal_tab(id);
        }
        self.queue_prod_close(live_prod);
    }

    fn request_close_rdp_tabs(&mut self, rdp_ids: Vec<u64>) {
        let env_registry = self.appearance.env_registry().clone();
        let rdp_entries = self.rdp.tab_entries();
        let mut live_prod = Vec::new();
        let mut others = Vec::new();
        for rdp_id in rdp_ids {
            if let Some((_, _, disconnected, env)) =
                rdp_entries.iter().find(|(id, _, _, _)| *id == rdp_id)
            {
                if !*disconnected && env_registry.is_prod(env) {
                    live_prod.push(ProdCloseTarget::Rdp(rdp_id));
                } else {
                    others.push(rdp_id);
                }
            }
        }
        for rdp_id in others {
            self.close_rdp_tab_by_id(rdp_id);
        }
        self.queue_prod_close(live_prod);
    }

    fn accept_port_terminal(&mut self, opened: ports::Opened) {
        if let Some(index) = opened.restore {
            if !self
                .restoring_tabs
                .as_ref()
                .is_some_and(|restore| restore.waiting == Some(index))
            {
                return;
            }
            let id = opened.terminal.id;
            self.push_terminal(opened.terminal);
            if let Some(restore) = &mut self.restoring_tabs {
                restore.opened[index] = Some(id);
                restore.waiting = None;
            }
        } else if let Some(target) = opened.replace {
            let preserve_selection = self.wave_sessions.contains_key(&target);
            if let Err(error) =
                self.replace_terminal_background(target, opened.terminal, preserve_selection)
            {
                self.error = crate::tr_format!("msg.c77415fbf5960f2b", error = error);
            }
        } else {
            self.push_terminal(opened.terminal);
        }
    }

    fn create_shortcut(&mut self, index: usize) -> anyhow::Result<()> {
        let profile = self
            .sessions
            .get(index)
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.49141c90da891e1b")))?;
        let title = profile.name.clone();
        let id = match &profile.shortcut_id {
            Some(id) if session_shortcut::valid_id(id) => id.clone(),
            _ => {
                let id = session_shortcut::new_id()?;
                let mut updated = self.sessions.clone();
                updated[index].shortcut_id = Some(id.clone());
                session::save(&self.sessions, &updated)?;
                self.sessions = updated;
                if self.editing_session == Some(index) {
                    self.draft.shortcut_id = Some(id.clone());
                }
                id
            }
        };
        self.shortcuts.start(title, id)
    }

    fn reopen_tabs(&mut self, snapshot: workspace_tabs::Snapshot) {
        if snapshot.sessions_collapsed
            && !snapshot.tabs.is_empty()
            && snapshot.tab_meta.iter().any(|meta| meta.pinned)
        {
            self.sessions_visible = false;
        }
        self.restoring_tabs = Some(workspace_tabs::Restoration::new(snapshot));
    }

    fn advance_restoration(&mut self) {
        if !network_proxy::credentials_ready() {
            return;
        }
        let Some(mut restore) = self.restoring_tabs.take() else {
            return;
        };
        if let Some(index) = restore.waiting {
            if self.ports.pending_restore() == Some(index) {
                self.restoring_tabs = Some(restore);
                return;
            }
            restore
                .failures
                .push(crate::tr_format!("msg.852b9fe705b21381", index + 1));
            restore.waiting = None;
        }
        if self.ports.choosing_device() {
            self.restoring_tabs = Some(restore);
            return;
        }
        if let Some((index, tab)) = restore.pending.pop_front() {
            if matches!(&tab, workspace_tabs::Tab::Ssh(profile) if profile.x11 && self.x11_settings.starting())
            {
                restore.pending.push_front((index, tab));
                self.restoring_tabs = Some(restore);
                return;
            }
            let mut handled_placeholder = false;
            let policy = enterprise_policy::current();
            let tab_allowed = match &tab {
                workspace_tabs::Tab::Ssh(_) => policy.allow_ssh,
                workspace_tabs::Tab::Port(profile) => profile.allowed_by_policy(&policy),
                workspace_tabs::Tab::Local(_) | workspace_tabs::Tab::Launcher(_) => true,
            };
            if !tab_allowed {
                let notice = crate::i18n::text("msg.c003626c5a577c84").to_owned();
                if self.error != notice {
                    self.message_log.push(notice.clone());
                    self.error = notice;
                }
                handled_placeholder = true;
            }
            if !handled_placeholder {
                let saved_cold = restore.tab_meta.get(index).is_some_and(|meta| meta.cold);
                let restored_entry = workspace_tabs::WorkspaceTab::new(tab.clone(), saved_cold)
                    .for_startup_restore_with_registry(false, Some(self.appearance.env_registry()));
                let is_prod_tab =
                    restored_entry.is_prod_with_registry(Some(self.appearance.env_registry()));
                if restored_entry.cold || restore.is_cold(index, is_prod_tab) {
                    let cold_tab = match &tab {
                        workspace_tabs::Tab::Ssh(profile) => {
                            Some(Terminal::cold_ssh(profile.clone()))
                        }
                        workspace_tabs::Tab::Port(profile) => {
                            Some(Terminal::cold_port(profile.clone()))
                        }
                        workspace_tabs::Tab::Local(encoding) => self.local_terminal(*encoding).ok(),
                        workspace_tabs::Tab::Launcher(_) => None,
                    };
                    if let Some(mut cold) = cold_tab {
                        if let Some(meta) = restore.tab_meta.get(index) {
                            cold.pinned = meta.pinned;
                            cold.custom_title = meta.custom_title.clone();
                        }
                        restore.opened[index] = Some(cold.id);
                        self.push_terminal(cold);
                    }
                    handled_placeholder = true;
                }
            }
            if !handled_placeholder {
                if let workspace_tabs::Tab::Ssh(ref profile) = tab {
                    if profile.vault_certificate.is_some() && !self.vault.is_unlocked() {
                        let current_epoch = self.vault.cancellation_epoch();
                        match self.restoration_vault_epoch {
                            None => {
                                self.vault.visible = true;
                                self.restoration_vault_epoch = Some(current_epoch);
                                restore.pending.push_front((index, tab));
                                self.restoring_tabs = Some(restore);
                                return;
                            }
                            Some(epoch)
                                if epoch == current_epoch
                                    && (self.vault.visible || self.vault.is_busy()) =>
                            {
                                restore.pending.push_front((index, tab));
                                self.restoring_tabs = Some(restore);
                                return;
                            }
                            Some(_) => {
                                let mut placeholder = Terminal::ended_ssh(
                                    profile.name.clone(),
                                    profile.clone(),
                                    crate::i18n::text("msg.ea549be251e88886").into(),
                                );
                                if let Some(meta) = restore.tab_meta.get(index) {
                                    placeholder.pinned = meta.pinned;
                                    placeholder.custom_title = meta.custom_title.clone();
                                }
                                restore.opened[index] = Some(placeholder.id);
                                self.push_terminal(placeholder);
                                handled_placeholder = true;
                            }
                        }
                    } else if self.vault.is_unlocked() {
                        self.restoration_vault_epoch = None;
                    }
                }
            }
            if !handled_placeholder {
                let ssh_fallback_profile = match &tab {
                    workspace_tabs::Tab::Ssh(profile) => Some(profile.clone()),
                    _ => None,
                };
                let result = match tab {
                    workspace_tabs::Tab::Local(encoding) => self.local_terminal(encoding).map(Some),
                    workspace_tabs::Tab::Ssh(profile) => self.ssh_terminal(profile).map(Some),
                    workspace_tabs::Tab::Port(profile) => self
                        .ports
                        .restore(profile, index)
                        .map(|opened| opened.map(|opened| opened.terminal)),
                    workspace_tabs::Tab::Launcher(_) => {
                        Err(anyhow::anyhow!(crate::i18n::text("msg.ed1364e67f55e478")))
                    }
                };
                match result {
                    Ok(Some(mut tab)) => {
                        if let Some(meta) = restore.tab_meta.get(index) {
                            tab.pinned = meta.pinned;
                            tab.custom_title = meta.custom_title.clone();
                        }
                        restore.opened[index] = Some(tab.id);
                        self.push_terminal(tab);
                    }
                    Ok(None) => restore.waiting = Some(index),
                    Err(error) => {
                        if let (Some(profile), Some(meta)) =
                            (ssh_fallback_profile, restore.tab_meta.get(index))
                        {
                            if meta.pinned {
                                let mut placeholder = Terminal::ended_ssh(
                                    profile.name.clone(),
                                    profile,
                                    format!("{error:#}"),
                                );
                                placeholder.pinned = true;
                                placeholder.custom_title = meta.custom_title.clone();
                                restore.opened[index] = Some(placeholder.id);
                                self.push_terminal(placeholder);
                            }
                        }
                        restore.failures.push(crate::tr_format!(
                            "msg.f0f2e2daf0906a32",
                            index + 1,
                            error = error
                        ));
                    }
                }
            }
        }
        if !restore.pending.is_empty() || restore.waiting.is_some() {
            self.restoring_tabs = Some(restore);
            return;
        }
        let mut selected = restore
            .selected
            .and_then(|index| restore.opened.get(index).copied().flatten())
            .and_then(|id| self.tabs.iter().position(|tab| tab.id == id));
        let alive_tab_ids: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| !self.detached_tabs.contains(&tab.id))
            .map(|tab| tab.id)
            .collect();
        if let Some((ms, active_tab_id)) = restore.resolve_restored_split(&alive_tab_ids) {
            self.multi_split = Some(ms);
            self.sync_split_tabs_from_multi_split();
            if let Some(active_idx) = active_tab_id
                .and_then(|id| self.tabs.iter().position(|tab| tab.id == id))
            {
                selected = Some(active_idx);
            }
        }
        if let Some(selected) = selected {
            self.selected = selected;
        }
        if !restore.failures.is_empty() {
            self.error = crate::tr_format!("msg.a035b1220d85e2a6", restore.failures.len());
        }
        self.restoration_vault_epoch = None;
        self.workspace_tabs.report_restoration(restore.failures);
    }

    fn collect_pinned_snapshot(&self) -> workspace_tabs::Snapshot {
        let mut snapshot = workspace_tabs::Snapshot::default();
        let mut id_to_snapshot_idx: std::collections::HashMap<u64, usize> =
            std::collections::HashMap::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            if !tab.pinned {
                continue;
            }
            if let Some(saved_tab) = tab.workspace_tab() {
                let snap_idx = snapshot.tabs.len();
                id_to_snapshot_idx.insert(tab.id, snap_idx);
                if index == self.selected {
                    snapshot.selected = Some(snap_idx);
                }
                snapshot.tabs.push(saved_tab);
                snapshot.tab_meta.push(workspace_tabs::TabMeta {
                    pinned: true,
                    custom_title: tab.custom_title.clone(),
                    cold: tab.is_cold(),
                });
            }
        }
        if let Some(restore) = &self.restoring_tabs {
            for (index, tab) in &restore.pending {
                if let Some(meta) = restore.tab_meta.get(*index).filter(|meta| meta.pinned) {
                    snapshot.tabs.push(tab.clone());
                    snapshot.tab_meta.push(meta.clone());
                }
            }
        }
        if !snapshot.tabs.is_empty() {
            let active_tab_id = self.tabs.get(self.selected).map(|t| t.id);
            let saved_multi = self.multi_split.as_ref().and_then(|ms| {
                ms.to_snapshot_with_indices(
                    |id| id_to_snapshot_idx.get(&id).copied(),
                    active_tab_id,
                )
            });
            if let Some(ms) = saved_multi {
                snapshot.set_multi_split(Some(ms));
            }
            if snapshot.selected.is_none() {
                snapshot.selected = Some(0);
            }
            snapshot.sessions_collapsed = !self.sessions_visible;
        }
        snapshot
    }

    fn save_pinned_tabs(&mut self) {
        if self.workspace_tabs.is_secondary_instance() {
            return;
        }
        let snapshot = self.collect_pinned_snapshot();
        self.workspace_tabs.save_pinned_tabs(snapshot);
    }

    fn save_pinned_tabs_on_exit(&mut self) {
        if self.workspace_tabs.is_secondary_instance() || self.restoring_tabs.is_some() {
            return;
        }
        self.save_pinned_tabs();
        self.workspace_tabs.flush_pinned();
    }

    fn collect_workspace_snapshot(&self) -> workspace_tabs::Snapshot {
        let mut snapshot = workspace_tabs::Snapshot::default();
        let mut id_to_snapshot_idx: std::collections::HashMap<u64, usize> =
            std::collections::HashMap::new();
        let mut split_indices = [None, None];
        for (index, tab) in self.tabs.iter().enumerate() {
            if let Some(saved_tab) = tab.workspace_tab() {
                let snap_idx = snapshot.tabs.len();
                id_to_snapshot_idx.insert(tab.id, snap_idx);
                if index == self.selected {
                    snapshot.selected = Some(snap_idx);
                }
                if let Some(pair) = self.split_tabs {
                    if let Some(slot) = pair.iter().position(|&id| id == tab.id) {
                        split_indices[slot] = Some(snap_idx);
                    }
                }
                snapshot.tabs.push(saved_tab);
                snapshot.tab_meta.push(workspace_tabs::TabMeta {
                    pinned: tab.pinned,
                    custom_title: tab.custom_title.clone(),
                    cold: tab.is_cold(),
                });
            }
        }
        let active_tab_id = self.tabs.get(self.selected).map(|t| t.id);
        let saved_multi = self.multi_split.as_ref().and_then(|ms| {
            ms.to_snapshot_with_indices(|id| id_to_snapshot_idx.get(&id).copied(), active_tab_id)
        });
        if let Some(ms) = saved_multi {
            snapshot.set_multi_split(Some(ms));
        } else if let [Some(left), Some(right)] = split_indices {
            snapshot.split = Some(workspace_tabs::Split::new_pair(
                [left, right],
                self.split_layout,
            ));
        }
        snapshot.sessions_collapsed =
            !self.sessions_visible && snapshot.tab_meta.iter().any(|meta| meta.pinned);
        snapshot
    }

    fn observe_workspace(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|input| input.viewport().close_requested());
        if self.restoring_tabs.is_some() && !closing {
            return;
        }
        let snapshot = self.collect_workspace_snapshot();
        if closing && !ui_dialogs::can_finalize_application_close(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.restoring_tabs.is_none() {
                self.workspace_tabs.observe_open_tabs(snapshot);
            }
        } else if closing {
            match self
                .workspace_tabs
                .guard_clean_exit(ui_dialogs::application_exit_generation(ctx))
            {
                workspace_tabs::CloseGate::Ready => {
                    self.save_pinned_tabs_on_exit();
                    self.files.flush_recent_directories();
                    self.vnc.flush();
                    self.rdp.flush();
                    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                    if !self.app_update.commit_shutdown(ctx) {
                        self.approved_exit_generation = None;
                        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                        ui_dialogs::cancel_application_close(ctx);
                    }
                }
                workspace_tabs::CloseGate::ReviewRequired => {
                    self.approved_exit_generation = None;
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    ui_dialogs::cancel_application_close(ctx);
                }
            }
        } else {
            self.workspace_tabs.observe_open_tabs(snapshot);
        }
    }

    fn advance_saved_launch_queue(&mut self, ctx: &egui::Context) {
        let policy = enterprise_policy::current();
        let mut policy_blocked = false;
        let vault_epoch = self.vault.cancellation_epoch();
        let queued = std::mem::take(&mut self.saved_launch_queue);
        for (entry, trace, epoch) in queued {
            if epoch != vault_epoch {
                continue;
            }
            if !self.other_saved_entry_allowed_by_policy(entry.kind, entry.index, &policy) {
                policy_blocked = true;
                continue;
            }
            self.saved_launch_queue.push_back((entry, trace, epoch));
        }
        if policy_blocked {
            self.error = crate::i18n::text("msg.596ebff47c93b467").into();
        }
        let s3_uses_global_proxy = |s3: &s3_browser::Browser, entry: &saved_connections::Entry| {
            s3.transfer_profiles().get(entry.index).is_some_and(|profile| {
                network_proxy::connection_uses_proxy_for_s3(
                    &profile.endpoint_url,
                    &profile.region,
                    &profile.bucket,
                )
            })
        };
        let mut proxy_needs_vault = false;
        let mut proxy_creds_missing = false;
        let mut waiting_vault_status = false;
        self.saved_launch_queue.retain(|(entry, _, _)| {
            let uses_proxy = match entry.kind {
                saved_connections::Kind::Rdp => self.rdp.saved_entry_uses_global_proxy(entry),
                saved_connections::Kind::S3 => s3_uses_global_proxy(&self.s3, entry),
                _ => false,
            };
            if !uses_proxy || network_proxy::credentials_ready() {
                return true;
            }
            if !self.vault.is_status_loaded() {
                waiting_vault_status = true;
                return true;
            }
            if !self.vault.is_unlocked() && self.vault.may_have_vault() {
                proxy_needs_vault = true;
                return true;
            }
            if self.vault.is_unlocked() && network_proxy::connection_vault_load_pending(&self.vault) {
                return true;
            }
            proxy_creds_missing = true;
            false
        });
        if waiting_vault_status {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
        }
        if proxy_needs_vault {
            self.vault.visible = true;
        }
        if proxy_creds_missing {
            self.error = crate::i18n::text("msg.7f059ac080457cf7").into();
        }
        let ready = self.saved_launch_queue.iter().position(|(entry, _, _)| {
            use saved_connections::Kind;
            match entry.kind {
                Kind::Rdp => {
                    !self.rdp.saved_launch_pending()
                        && (!self.rdp.saved_entry_uses_global_proxy(entry)
                            || network_proxy::credentials_ready())
                }
                Kind::Vnc => !self.vnc.saved_launch_pending(),
                Kind::Ftp => !self.ftp.saved_launch_pending(),
                Kind::S3 => {
                    !self.s3.saved_launch_pending()
                        && (!s3_uses_global_proxy(&self.s3, entry)
                            || network_proxy::credentials_ready())
                }
                Kind::Smb | Kind::Nfs => !self.network_shares.saved_launch_pending(),
                _ => true,
            }
        });
        if let Some((entry, trace, _)) = ready.and_then(|index| self.saved_launch_queue.remove(index)) {
            let result = if entry.kind == saved_connections::Kind::Rdp {
                self.rdp.launch_saved_with_trace(&entry, &mut self.vault, trace)
            } else {
                self.edit_other_saved(&entry).map(|_| match entry.kind {
                    saved_connections::Kind::Ftp => self.ftp.connect_saved(),
                    saved_connections::Kind::Smb | saved_connections::Kind::Nfs => {
                        self.pending_network_share_label =
                            Some(format!("{} · {}", entry.kind.label(), entry.name));
                        self.network_shares.connect_saved()
                    }
                    saved_connections::Kind::S3 => self.s3.connect_saved(),
                    saved_connections::Kind::Vnc => self.vnc.connect_saved(&mut self.vault),
                    saved_connections::Kind::Ports => self.ports.connect_saved(),
                    _ => {}
                })
            };
            if let Err(error) = result {
                self.error = error.to_string();
            } else if let Some(error) = self.rdp.take_launch_error() {
                self.error = error;
            }
        }
        if !self.saved_launch_queue.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
        }
    }

    fn review_workspace_shutdown(&mut self, ctx: &egui::Context) {
        let Some(decision) = self.workspace_tabs.show_shutdown_review(ctx) else {
            return;
        };
        ui_dialogs::cancel_application_close(ctx);
        self.approved_exit_generation = None;
        let generation = ui_dialogs::application_exit_generation(ctx);
        match decision {
            workspace_tabs::ShutdownDecision::Stay => {}
            workspace_tabs::ShutdownDecision::Retry => {
                self.approved_exit_generation = Some(generation);
                ui_dialogs::request_application_close(ctx);
            }
            workspace_tabs::ShutdownDecision::CloseWithoutState => {
                match self
                    .workspace_tabs
                    .allow_unsaved_shutdown(generation)
                {
                    Ok(()) => {
                        self.approved_exit_generation = Some(generation);
                        ui_dialogs::request_application_close(ctx);
                    }
                    Err(error) => {
                        self.error = crate::tr_format!("msg.073c44a064c49e3b", error = error)
                    }
                }
            }
        }
    }

    

    fn multiple_live_terminals(&self) -> bool {
        let mut terminals = self
            .tabs
            .iter()
            .filter(|tab| !tab.ended && !self.detached_tabs.contains(&tab.id));
        let ssh = terminals
            .clone()
            .filter(|tab| tab.ssh_host().is_some())
            .count();
        if ssh == 0 {
            terminals.nth(1).is_some()
        } else {
            ssh > 1
        }
    }

    fn send_terminal_input(&mut self, send: impl Fn(&mut Terminal) -> anyhow::Result<Vec<u8>>) {
        let mut recorded = None;
        let broadcast = self.broadcast && self.multiple_live_terminals();
        let include_prod = self.broadcast_include_prod;
        let env_registry = self.appearance.env_registry().clone();
        let selected_id = self.tabs.get(self.selected).map(|tab| tab.id);
        let sender_group = selected_id.and_then(|id| self.broadcast_groups.group_of(id).map(str::to_owned));
        let group_targets: std::collections::HashSet<u64> = selected_id
            .filter(|_| sender_group.is_some())
            .map(|id| {
                self.broadcast_groups
                    .targets_for_sender(id)
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
        let agent_selected = self
            .tabs
            .get(self.selected)
            .is_some_and(|tab| Some(tab.id) == self.ssh_agent_tab);
        let selected_unauth_ssh = self
            .tabs
            .get(self.selected)
            .is_some_and(|tab| tab.ssh_host().is_some() && !tab.ssh_authenticated());
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let agent = Some(tab.id) == self.ssh_agent_tab;
            let unauth_ssh = tab.ssh_host().is_some() && !tab.ssh_authenticated();
            let detached = self.detached_tabs.contains(&tab.id);
            let is_prod = env_registry.is_prod(tab.environment());
            let excluded_by_group = if sender_group.is_some() {
                !group_targets.contains(&tab.id)
            } else {
                self.broadcast_groups.group_of(tab.id).is_some()
                    || self.broadcast_groups.is_receive_excluded(tab.id)
            };
            let excluded_prod = (!include_prod && is_prod) || excluded_by_group;
            if !tab.ended
                && !detached
                && (i == self.selected
                    || (broadcast
                        && !agent_selected
                        && !selected_unauth_ssh
                        && !agent
                        && !unauth_ssh
                        && !excluded_prod))
            {
                match send(tab) {
                    Ok(bytes) => {
                        if !agent && (recorded.is_none() || i == self.selected) {
                            recorded = Some(bytes);
                        }
                    }
                    Err(e) => self.error = e.to_string(),
                }
            }
        }
        if let Some(bytes) = recorded {
            self.macros.record(&bytes);
        }
    }

    fn send_to_terminal_index(
        &mut self,
        index: usize,
        send: impl Fn(&mut Terminal) -> anyhow::Result<Vec<u8>>,
    ) {
        let is_detached = self
            .tabs
            .get(index)
            .is_some_and(|tab| self.detached_tabs.contains(&tab.id));
        if is_detached {
            let mut recorded = None;
            if let Some(tab) = self.tabs.get_mut(index) {
                let agent = Some(tab.id) == self.ssh_agent_tab;
                if !tab.ended {
                    match send(tab) {
                        Ok(bytes) => {
                            if !agent {
                                recorded = Some(bytes);
                            }
                        }
                        Err(e) => self.error = e.to_string(),
                    }
                }
            }
            if let Some(bytes) = recorded {
                self.macros.record(&bytes);
            }
        } else {
            self.selected = index;
            self.send_terminal_input(send);
        }
    }

    fn attached_terminal_indices(&self) -> Vec<usize> {
        (0..self.tabs.len())
            .filter(|&i| !self.detached_tabs.contains(&self.tabs[i].id))
            .collect()
    }

    fn attached_rdp_entries(&self) -> Vec<(usize, u64, String, bool, String)> {
        self.rdp
            .tab_entries()
            .into_iter()
            .enumerate()
            .filter(|(_, (id, _, _, _))| !self.detached_rdp_tabs.contains(id))
            .map(|(idx, (id, title, disconnected, env))| (idx, id, title, disconnected, env))
            .collect()
    }

    fn detach_terminal_tab(&mut self, real_index: usize) {
        let Some(tab_id) = self.tabs.get(real_index).map(|t| t.id) else {
            return;
        };
        self.detached_tabs.insert(tab_id);
        let removed_from_multi = self
            .multi_split
            .as_mut()
            .is_some_and(|ms| ms.contains_tab_id(tab_id));
        if let Some(ms) = &mut self.multi_split {
            if ms.uses_tab_ids() && ms.contains_tab_id(tab_id) {
                if !ms.remove_pane_id(tab_id) {
                    self.multi_split = None;
                    self.split_tabs = None;
                } else {
                    self.sync_split_tabs_from_multi_split();
                }
            }
        }
        if removed_from_multi
            || self
                .split_tabs
                .is_some_and(|pair| pair[0] == tab_id || pair[1] == tab_id)
        {
            if self.multi_split.is_none() {
                self.split_tabs = None;
            }
            let notice = crate::i18n::text("msg.7ff00328d0f9f040").to_owned();
            self.message_log.push(notice.clone());
            self.error = notice;
        }
        if self.selected == real_index {
            let attached = self.attached_terminal_indices();
            if let Some(&next_idx) = attached
                .iter()
                .find(|&&i| i > real_index)
                .or_else(|| attached.last())
            {
                self.selected = next_idx;
            } else {
                let attached_rdp = self.attached_rdp_entries();
                if let Some(&(rdp_idx, rdp_id, _, _, _)) = attached_rdp.first() {
                    self.rdp.select_client(rdp_idx);
                    self.active_rdp_tab = Some(rdp_id);
                } else {
                    self.active_rdp_tab = None;
                }
            }
        }
        self.compact_inactive_terminals();
    }

    fn detach_rdp_tab(&mut self, rdp_id: u64) {
        self.detached_rdp_tabs.insert(rdp_id);
        if self.active_rdp_tab == Some(rdp_id) {
            let attached_rdp = self.attached_rdp_entries();
            if let Some(&(rdp_idx, next_id, _, _, _)) = attached_rdp.first() {
                self.rdp.select_client(rdp_idx);
                self.active_rdp_tab = Some(next_id);
            } else {
                self.active_rdp_tab = None;
                let attached_terms = self.attached_terminal_indices();
                if let Some(&first_term) = attached_terms.first() {
                    self.selected = first_term;
                }
            }
        }
    }

    fn reattach_terminal_tab(&mut self, tab_id: u64) {
        self.detached_tabs.remove(&tab_id);
        if let Some(index) = self.tabs.iter().position(|t| t.id == tab_id) {
            self.selected = index;
            self.active_rdp_tab = None;
        }
        self.compact_inactive_terminals();
    }

    fn reattach_rdp_tab(&mut self, ctx: &egui::Context, rdp_id: u64) {
        self.rdp.exit_detached_fullscreen(ctx, rdp_id);
        self.detached_rdp_tabs.remove(&rdp_id);
        if let Some(rdp_idx) = self
            .rdp
            .tab_entries()
            .iter()
            .position(|(id, _, _, _)| *id == rdp_id)
        {
            self.rdp.select_client(rdp_idx);
            self.active_rdp_tab = Some(rdp_id);
        }
        self.compact_inactive_terminals();
    }

    fn show_detached_windows(&mut self, ctx: &egui::Context) {
        self.detached_tabs
            .retain(|id| self.tabs.iter().any(|tab| tab.id == *id));
        let rdp_entries = self.rdp.tab_entries();
        self.detached_rdp_tabs
            .retain(|id| rdp_entries.iter().any(|(entry_id, _, _, _)| entry_id == id));

        let detached_ids: Vec<u64> = self.detached_tabs.iter().copied().collect();
        let mut reattach_tabs: Vec<u64> = Vec::new();
        let mut close_tabs: Vec<u64> = Vec::new();
        let mut reconnect = None;
        let mut start_macro = None;
        let palette_owns_input = self.command_palette.is_open();

        let policy = enterprise_policy::current();
        let explorer_policy_allowed = policy.allow_sftp || policy.allow_scp;
        let env_registry = self.appearance.env_registry().clone();

        let mut open_palette_from_detached = false;
        let mut reopen_closed_from_detached = false;
        for tab_id in detached_ids {
            let Some(index) = self.tabs.iter().position(|t| t.id == tab_id) else {
                continue;
            };
            let title = self
                .streamer_mode
                .mask_display(&self.tabs[index].tab_title());
            let resolved_env = env_registry.resolve(self.tabs[index].environment());
            let tab_activity = self.tabs[index].activity();
            let detected_agent = self.tabs[index].detected_agent();
            let ssh_profile = match self.tabs[index].workspace_tab() {
                Some(workspace_tabs::Tab::Ssh(profile)) if !self.tabs[index].ended => Some(profile),
                _ => None,
            };
            let explorer_open = explorer_policy_allowed
                && self
                    .ssh_explorer_visible
                    .get(&tab_id)
                    .copied()
                    .unwrap_or(false)
                && ssh_profile.is_some();
            if let Some(profile) = &ssh_profile {
                if explorer_open {
                    self.files.ensure_ssh_for_detached(tab_id, profile);
                }
            }
            let mut open = true;
            let mut reattach = false;
            ui_dialogs::Window::new_display(title)
                .id(egui::Id::new(("detached-terminal-window", tab_id)))
                .default_size([960.0, 640.0])
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button(crate::i18n::text("msg.226282081f9db0f2"))
                            .clicked()
                        {
                            reattach = true;
                        }
                        if !resolved_env.is_none() {
                            env_labels::draw_badge(ui, &resolved_env);
                        }
                        match tab_activity {
                            terminal_activity::TabActivity::Idle => {}
                            terminal_activity::TabActivity::Running => {
                                ui.small(
                                    egui::RichText::new("●")
                                        .color(self.appearance.accent()),
                                );
                            }
                            terminal_activity::TabActivity::NeedsInput => {
                                ui.small(
                                    egui::RichText::new("?")
                                        .color(egui::Color32::from_rgb(245, 166, 35)),
                                );
                            }
                            terminal_activity::TabActivity::CompletedOk => {
                                ui.small(
                                    egui::RichText::new("✓")
                                        .color(egui::Color32::from_rgb(76, 195, 138)),
                                );
                            }
                            terminal_activity::TabActivity::CompletedFailed(_) => {
                                ui.small(
                                    egui::RichText::new("✗")
                                        .color(egui::Color32::from_rgb(230, 88, 88)),
                                );
                            }
                        }
                        if let Some(agent) = detected_agent {
                            ui.small(
                                egui::RichText::new(agent.badge_label())
                                    .color(self.appearance.accent()),
                            );
                        }
                        if self.broadcast {
                            ui.small(crate::i18n::text("msg.1aae2ff8bb665315"));
                        }
                    });
                    ui.separator();
                    if explorer_open {
                        egui::SidePanel::left(egui::Id::new(("detached-ssh-explorer", tab_id)))
                            .resizable(true)
                            .default_width(240.0)
                            .show_inside(ui, |ui| {
                                self.files.render_detached_ssh_explorer(ui, tab_id);
                            });
                    }
                    let mut detached_input = None;
                    egui::CentralPanel::default().show_inside(ui, |ui| {
                        if self.tabs.get(index).is_some_and(|t| self.tab_is_prod(t)) {
                            env_labels::paint_prod_top_stripe(ui.painter(), ui.max_rect());
                        }
                        detached_input = self.show_terminal_pane(
                            ui,
                            index,
                            false,
                            &mut reconnect,
                            &mut start_macro,
                        );
                    });
                    let vp_ctx = ui.ctx();
                    let blocked = palette_owns_input
                        || ui_dialogs::modal_blocks_viewport(vp_ctx, vp_ctx.viewport_id());
                    let detached_capture = !blocked
                        && vp_ctx.input(|i| i.raw.focused)
                        && self.tabs.get(index).is_some_and(|tab| {
                            (!tab.ended || tab.is_copy_mode())
                                && !tab.compatibility.line_mode
                                && vp_ctx.memory(|m| m.has_focus(Self::terminal_input_id(tab)))
                        });
                    if vp_ctx.input(|i| i.raw.focused) {
                        if let Some(tab) = self.tabs.get_mut(index) {
                            tab.mark_activity_seen();
                        }
                    }
                    egui_winit::set_terminal_keyboard_capture(vp_ctx, detached_capture);
                    vp_ctx.options_mut(|options| options.zoom_with_keyboard = !detached_capture);
                    if !blocked {
                        if command_palette::take_shortcut_in_viewport(vp_ctx, detached_capture) {
                            open_palette_from_detached = true;
                        }
                        if !self.closed_tabs.is_empty()
                            && vp_ctx.input_mut(|i| {
                                i.raw.focused
                                    && consume_key_exact(
                                        i,
                                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                                        egui::Key::T,
                                    )
                            })
                        {
                            reopen_closed_from_detached = true;
                        }
                        let detached_macro_target = self
                            .tabs
                            .get(index)
                            .filter(|tab| {
                                !tab.ended
                                    && Some(tab.id) != self.ssh_agent_tab
                                    && !tab.ime.is_composing()
                                    && vp_ctx.memory(|m| m.has_focus(Self::terminal_input_id(tab)))
                                    && vp_ctx.input(|i| i.raw.focused)
                            })
                            .map(|tab| tab.id);
                        if detached_macro_target.is_some() {
                            if let Err(error) =
                                self.macros.handle_hotkeys(vp_ctx, detached_macro_target, None)
                            {
                                self.error = error.to_string();
                            }
                        }
                        if !open_palette_from_detached {
                            if let Some(input) = detached_input {
                                self.dispatch_terminal_input(vp_ctx, input);
                            }
                        }
                    }
                });
            if reattach {
                reattach_tabs.push(tab_id);
            } else if !open {
                close_tabs.push(tab_id);
            }
        }

        for tab_id in reattach_tabs {
            self.reattach_terminal_tab(tab_id);
        }
        let mut prod_close = Vec::new();
        let mut pinned_reattach = Vec::new();
        for tab_id in close_tabs {
            if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
                if tab.pinned {
                    pinned_reattach.push(tab_id);
                    continue;
                }
                if !tab.ended && !tab.is_cold() && self.tab_is_prod(tab) {
                    prod_close.push(ProdCloseTarget::Terminal(tab_id));
                } else {
                    self.enqueue_pending_close(tab_id);
                }
            }
        }
        for tab_id in pinned_reattach {
            self.reattach_terminal_tab(tab_id);
        }
        self.queue_prod_close(prod_close);
        if let Some((target, profile)) = reconnect {
            self.reconnect_terminal_tab(target, profile);
        }
        if let Some((binding, target)) = start_macro {
            if let Err(error) = self.macros.start_bound(binding, target) {
                self.error = crate::tr_format!("msg.f051603ab3026d2d", error = error);
            }
        }

        let detached_rdp_ids: Vec<u64> = self.detached_rdp_tabs.iter().copied().collect();
        let mut reattach_rdp: Vec<u64> = Vec::new();
        let mut close_rdp: Vec<u64> = Vec::new();
        for rdp_id in detached_rdp_ids {
            let (raw_title, rdp_env) = rdp_entries
                .iter()
                .find(|(id, _, _, _)| *id == rdp_id)
                .map(|(_, title, _, env)| (title.clone(), env.clone()))
                .unwrap_or_else(|| ("RDP".to_owned(), String::new()));
            let title = self.streamer_mode.mask_display(&raw_title);
            let resolved_env = env_registry.resolve(&rdp_env);
            let is_fullscreen = self.rdp.is_detached_fullscreen(rdp_id);
            let mut open = true;
            let mut reattach = false;
            ui_dialogs::Window::new_display(title)
                .id(egui::Id::new(("detached-rdp-window", rdp_id)))
                .default_size([1120.0, 720.0])
                .body_scroll(false)
                .restore_fullscreen_before_close()
                .open(&mut open)
                .show(ctx, |ui| {
                    let vp_ctx = ui.ctx();
                    let blocked = palette_owns_input
                        || ui_dialogs::modal_blocks_viewport(vp_ctx, vp_ctx.viewport_id());
                    if !blocked {
                        if command_palette::take_shortcut_in_viewport(vp_ctx, false) {
                            open_palette_from_detached = true;
                        }
                        if !self.closed_tabs.is_empty()
                            && vp_ctx.input_mut(|i| {
                                i.raw.focused
                                    && consume_key_exact(
                                        i,
                                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                                        egui::Key::T,
                                    )
                            })
                        {
                            reopen_closed_from_detached = true;
                        }
                    }
                    if !is_fullscreen {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .button(crate::i18n::text("msg.226282081f9db0f2"))
                                .clicked()
                            {
                                reattach = true;
                            }
                            if !resolved_env.is_none() {
                                env_labels::draw_badge(ui, &resolved_env);
                            }
                        });
                        ui.separator();
                    }
                    self.rdp.show_client_by_id(ui, rdp_id, |viewport, id| {
                        if let Err(error) = self.macros.handle_hotkeys(
                            viewport,
                            None,
                            Some(macros::Target::Rdp(id)),
                        ) {
                            self.error = error.to_string();
                        }
                    });
                });
            if reattach {
                reattach_rdp.push(rdp_id);
            } else if !open {
                close_rdp.push(rdp_id);
            }
        }
        for rdp_id in reattach_rdp {
            self.reattach_rdp_tab(ctx, rdp_id);
        }
        self.request_close_rdp_tabs(close_rdp);
        if reopen_closed_from_detached {
            self.reopen_closed_tab();
        }
        if open_palette_from_detached {
            self.command_palette.open(ctx);
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
        }
    }

    fn show_highlight_rules_editor(&mut self, ctx: &egui::Context) {
        let mut picker_changed = false;
        if let Some(rx) = &self.highlight_rules_io_rx {
            match rx.try_recv() {
                Ok(HighlightRulesIoResult::Exported) => {
                    self.highlight_rules_io_rx = None;
                    self.highlight_editor_state.error = None;
                }
                Ok(HighlightRulesIoResult::Imported(imported)) => {
                    self.highlight_rules_io_rx = None;
                    self.highlight_config = imported;
                    self.highlight_editor_state.error = None;
                    picker_changed = true;
                }
                Ok(HighlightRulesIoResult::Failed(err)) => {
                    self.highlight_rules_io_rx = None;
                    self.highlight_editor_state.error = Some(err);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.highlight_rules_io_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some((ticket, owner, is_export)) = &self.highlight_rules_picker {
            if let Some(reply) = ticket.try_take() {
                let owner_live = ui_dialogs::owner_identity_live(ctx, *owner);
                let is_export = *is_export;
                self.highlight_rules_picker = None;
                if owner_live && self.highlight_editor_open {
                    match reply {
                        file_picker_broker::Reply::Selected(selection) => {
                            if let Some(path) = selection.paths.into_iter().next() {
                                let (tx, rx) = std::sync::mpsc::channel();
                                let ctx_wake = ctx.clone();
                                if is_export {
                                    let cfg = self.highlight_config.clone();
                                    if let Err(err) = std::thread::Builder::new()
                                        .name("highlight-rules-export".into())
                                        .spawn(move || {
                                            let res = cfg.export_json().and_then(|json| {
                                                use std::io::Write;
                                                let dir = path
                                                    .parent()
                                                    .filter(|p| !p.as_os_str().is_empty())
                                                    .unwrap_or_else(|| std::path::Path::new("."));
                                                let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
                                                tmp.write_all(json.as_bytes())?;
                                                tmp.as_file().sync_all()?;
                                                tmp.persist(&path)
                                                    .map_err(|e| anyhow::Error::from(e.error))?;
                                                Ok(())
                                            });
                                            let outcome = match res {
                                                Ok(()) => HighlightRulesIoResult::Exported,
                                                Err(e) => HighlightRulesIoResult::Failed(e.to_string()),
                                            };
                                            let _ = tx.send(outcome);
                                            ctx_wake.request_repaint();
                                        })
                                    {
                                        self.highlight_editor_state.error = Some(err.to_string());
                                    } else {
                                        self.highlight_rules_io_rx = Some(rx);
                                    }
                                } else {
                                    let invalid_msg =
                                        crate::i18n::text("msg.5c758e6fa580a64a").to_owned();
                                    if let Err(err) = std::thread::Builder::new()
                                        .name("highlight-rules-import".into())
                                        .spawn(move || {
                                            const MAX_HIGHLIGHT_IMPORT_BYTES: u64 = 1024 * 1024;
                                            let res = (|| -> anyhow::Result<terminal_highlight::HighlightConfig> {
                                                use std::io::Read;
                                                let file = std::fs::File::open(&path)?;
                                                let mut buf = Vec::new();
                                                file.take(MAX_HIGHLIGHT_IMPORT_BYTES + 1)
                                                    .read_to_end(&mut buf)?;
                                                if buf.len() as u64 > MAX_HIGHLIGHT_IMPORT_BYTES {
                                                    anyhow::bail!(invalid_msg.clone());
                                                }
                                                let text = String::from_utf8(buf)
                                                    .map_err(|_| anyhow::anyhow!(invalid_msg.clone()))?;
                                                terminal_highlight::HighlightConfig::import_json(&text)
                                            })();
                                            let outcome = match res {
                                                Ok(imported) => {
                                                    HighlightRulesIoResult::Imported(imported)
                                                }
                                                Err(e) => HighlightRulesIoResult::Failed(e.to_string()),
                                            };
                                            let _ = tx.send(outcome);
                                            ctx_wake.request_repaint();
                                        })
                                    {
                                        self.highlight_editor_state.error = Some(err.to_string());
                                    } else {
                                        self.highlight_rules_io_rx = Some(rx);
                                    }
                                }
                            }
                        }
                        file_picker_broker::Reply::Failed(err) => {
                            self.highlight_editor_state.error = Some(err.to_string());
                        }
                        file_picker_broker::Reply::Cancelled => {}
                    }
                }
            }
        }
        if !self.highlight_editor_open {
            self.highlight_rules_picker = None;
            return;
        }
        let mut open = self.highlight_editor_open;
        let mut changed = picker_changed;
        let labels = terminal_highlight::RulesEditorLabels {
            enable: crate::i18n::text("msg.4e4f9ce78ff82aaa"),
            preset_errors: crate::i18n::text("msg.bb095483d8f2c234"),
            preset_warnings: crate::i18n::text("msg.d6155fcb9bcd1193"),
            preset_success: crate::i18n::text("msg.402a33d0ca1ce364"),
            preset_network: crate::i18n::text("msg.7cd3867041f3c269"),
            preset_urls_paths: crate::i18n::text("msg.d1dfa65b83a1829d"),
            preset_http_timestamps: crate::i18n::text("msg.f1325a93ad4b47c3"),
            rule_name: crate::i18n::text("msg.9e25d0859e87154a"),
            rule_pattern: crate::i18n::text("msg.72ed3ab98243f564"),
            rule_fg: crate::i18n::text("msg.d76a10ce552fd330"),
            rule_bg: crate::i18n::text("msg.03449d9a17c34ab3"),
            rule_bold: crate::i18n::text("msg.00a3cbfbbccbc18e"),
            rule_case_insensitive: crate::i18n::text("msg.bcbf4077489dfbca"),
            add_rule: crate::i18n::text("msg.1e91e7ae3331b3fe"),
            delete_rule: crate::i18n::text("msg.be99b13612015a48"),
        };
        ui_dialogs::Window::new("msg.8462cc50c43007c8")
            .id(egui::Id::new("terminal-highlight-rules-editor"))
            .default_size([560.0, 440.0])
            .open(&mut open)
            .show(ctx, |ui| {
                changed |= terminal_highlight::show_rules_editor(
                    ui,
                    &mut self.highlight_config,
                    &mut self.highlight_editor_state,
                    &labels,
                );
                ui.separator();
                let picker_busy = self.highlight_rules_picker.is_some();
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !picker_busy,
                            egui::Button::new(crate::i18n::text("msg.361d70696aab9702")),
                        )
                        .clicked()
                    {
                        let viewport = ui.ctx().viewport_id();
                        if let (Some(owner), Some(broker)) = (
                            ui_dialogs::owner_identity(ui.ctx(), viewport),
                            self.file_picker_broker.as_mut(),
                        ) {
                            broker.activate_owner(owner);
                            let req = file_picker::Request {
                                id: egui::Id::new("highlight-rules-export-picker"),
                                owner: viewport,
                                title: Some("msg.361d70696aab9702"),
                                mode: file_picker::Mode::SaveFile,
                                directory: directories::BaseDirs::new()
                                    .map(|dirs| dirs.home_dir().to_path_buf())
                                    .unwrap_or_default(),
                                suggested_name: std::ffi::OsString::from(
                                    "terminal-highlights.json",
                                ),
                                filters: vec![file_picker::Filter {
                                    label: "JSON".into(),
                                    extensions: vec!["json".into()],
                                }],
                            };
                            match broker.client().submit(req, owner) {
                                Ok(ticket) => {
                                    self.highlight_rules_picker = Some((ticket, owner, true));
                                }
                                Err(_) => {
                                    self.highlight_editor_state.error =
                                        Some(crate::i18n::text("msg.cc993a7d4be5ccd4").into());
                                }
                            }
                        }
                    }
                    if ui
                        .add_enabled(
                            !picker_busy,
                            egui::Button::new(crate::i18n::text("msg.011008fbaa2d6945")),
                        )
                        .clicked()
                    {
                        let viewport = ui.ctx().viewport_id();
                        if let (Some(owner), Some(broker)) = (
                            ui_dialogs::owner_identity(ui.ctx(), viewport),
                            self.file_picker_broker.as_mut(),
                        ) {
                            broker.activate_owner(owner);
                            let req = file_picker::Request {
                                id: egui::Id::new("highlight-rules-import-picker"),
                                owner: viewport,
                                title: Some("msg.011008fbaa2d6945"),
                                mode: file_picker::Mode::OpenFile,
                                directory: directories::BaseDirs::new()
                                    .map(|dirs| dirs.home_dir().to_path_buf())
                                    .unwrap_or_default(),
                                suggested_name: Default::default(),
                                filters: vec![file_picker::Filter {
                                    label: "JSON".into(),
                                    extensions: vec!["json".into()],
                                }],
                            };
                            match broker.client().submit(req, owner) {
                                Ok(ticket) => {
                                    self.highlight_rules_picker = Some((ticket, owner, false));
                                }
                                Err(_) => {
                                    self.highlight_editor_state.error =
                                        Some(crate::i18n::text("msg.cc993a7d4be5ccd4").into());
                                }
                            }
                        }
                    }
                });
            });
        self.highlight_editor_open = open;
        if changed {
            self.appearance
                .set_terminal_highlight(self.highlight_config.enabled);
            self.last_appearance_highlight = self.highlight_config.enabled;
            let cfg_to_save = self.highlight_config.clone();
            let err_tx = self.bg_save_error_tx.clone();
            let ctx_wake = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("highlight-config-save".into())
                .spawn(move || {
                    if let Err(err) = cfg_to_save.save() {
                        let _ = err_tx.send(err.to_string());
                        ctx_wake.request_repaint();
                    }
                });
            for tab in &mut self.tabs {
                tab.set_highlight_config(self.highlight_config.clone());
            }
        }
    }

    fn show_workspace_ui(&mut self, ctx: &egui::Context) -> bool {
        let compact = ctx.screen_rect().width() < 850.;
        let main_workspace_empty =
            self.attached_terminal_indices().is_empty() && self.attached_rdp_entries().is_empty();
        egui::TopBottomPanel::top("brand").show(ctx, |ui| {
            if render_main_window_header_with_status(
                ui,
                compact,
                main_workspace_empty && !self.appearance.minimalist_mode(),
                self.appearance.reduced_motion(),
                !ui_dialogs::modal_is_open(ctx),
                self.process_is_elevated,
                self.streamer_mode.enabled,
            ) {
                self.command_palette.open(ctx);
            }
        });
        if !self.appearance.minimalist_mode()
            && !ui_dialogs::modal_is_open(ctx)
            && self.screensaver.show(
                ctx,
                self.appearance.screensaver_minutes(),
                self.appearance.reduced_motion(),
                self.appearance.accent(),
            )
        {
            #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
            self.app_update.dialogs(ctx);
            self.message_log.show(ctx);
            return false;
        }
        let short_terminal = ctx.screen_rect().height() < 420. && !self.tabs.is_empty();
        let layout_focus = false;
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        self.app_update.dialogs(ctx);
        let mut cancel_restoration = false;
        if let Some(restore) = &self.restoring_tabs {
            egui::TopBottomPanel::top("workspace-restoration-progress").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let total = restore.opened.len();
                    let waiting = if restore.waiting.is_some() { 1 } else { 0 };
                    let processed = total.saturating_sub(restore.pending.len() + waiting);
                    let opened = restore.opened.iter().filter(|id| id.is_some()).count();
                    ui.label(crate::tr_format!("msg.a696bad275095f70", opened = opened));
                    crate::motion::progress(
                        ui,
                        egui::Id::new("workspace-restoration-progress-bar"),
                        processed as f32 / total.max(1) as f32,
                        format!("{processed} / {total}"),
                        restore.waiting.is_none(),
                        self.appearance.motion_style(),
                    );
                    if restore.waiting.is_some() {
                        ui.small(crate::i18n::text("msg.875d1db2076f36d9"));
                    }
                    if ui
                        .button(crate::i18n::text("msg.d7f96ce15df8489a"))
                        .on_hover_text(crate::i18n::text("msg.806481315cd44149"))
                        .clicked()
                    {
                        cancel_restoration = true;
                    }
                });
            });
        }
        if cancel_restoration {
            self.ports.cancel_restore();
            if let Some(restore) = self.restoring_tabs.take() {
                self.restoration_vault_epoch = None;
                self.workspace_tabs.report_restoration(restore.failures);
            }
        }
        render_root_navigation_rail(ctx, |ui, region| match region {
            NavigationRailRegion::SettingsMenu => self.settings_menu_contents(ui),
            NavigationRailRegion::Navigation => self.navigation(ui),
        });
        let attached_ssh = self.attached_selected_terminal().and_then(|tab| {
            match tab.workspace_tab() {
                Some(workspace_tabs::Tab::Ssh(profile)) if !tab.ended => {
                    Some((tab.id, tab.ssh_authenticated(), profile))
                }
                _ => None,
            }
        });
        self.files
            .retain_ssh(&self.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>());
        if let Some((tab_id, authenticated, profile)) = &attached_ssh {
            let explorer_visible = self.ssh_explorer_open();
            let attach_explorer = (self.files.visible || explorer_visible) && *authenticated;
            if attach_explorer
                || (!profile.uses_openssh() && (!profile.separate_explorer() || !*authenticated))
            {
                self.files.ensure_ssh(
                    *tab_id,
                    profile,
                    &self.sessions,
                    self.ssh_agent.socket(),
                    attach_explorer,
                );
            }
        }
        let palette_owns_input = self.command_palette.is_open();
        self.show_command_palette(ctx);
        self.show_sessions_panel(ctx);
        while let Some(profile) = self.saved_ssh_queue.front() {
            let needs_vault_unlock = (profile.vault_certificate.is_some()
                || (!profile.uses_openssh()
                    && profile
                        .credential_id
                        .as_deref()
                        .is_some_and(|id| !id.trim().is_empty())))
                && !self.vault.is_unlocked();
            let available = if needs_vault_unlock {
                self.vault_pending_ssh.len() < 16
            } else if !network_proxy::credentials_ready() {
                self.proxy_pending_profiles.len() < 16
            } else {
                self.ssh_preflights.len() < 16
            };
            if !available {
                break;
            }
            let profile = self.saved_ssh_queue.pop_front().expect("queued profile");
            self.open(Some(profile));
        }
        self.advance_saved_launch_queue(ctx);
        if let Some(entry) = self.pending_other_remove.clone() {
            let is_prod = self.appearance.env_registry().is_prod(&entry.environment);
            let mut open = true;
            let mut confirmed = false;
            let mut cancel = false;
            ui_dialogs::Window::new("msg.3970fdcea77bba8c")
                .id(egui::Id::new("saved-other-delete-confirmation"))
                .open(&mut open)
                .modal(true)
                .show(ctx, |ui| {
                    if is_prod {
                        ui.ctx().input_mut(|input| {
                            input.events.retain(|event| {
                                !matches!(
                                    event,
                                    egui::Event::Key {
                                        key: egui::Key::Enter,
                                        ..
                                    }
                                )
                            });
                        });
                        egui::Frame::none()
                            .fill(Color32::from_rgb(86, 18, 18))
                            .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
                            .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                            .rounding(4.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("[PROD] {}", entry.name))
                                            .strong()
                                            .color(Color32::from_rgb(255, 220, 220)),
                                    )
                                    .wrap(),
                                );
                            });
                        ui.add_space(6.0);
                    }
                    ui.label(crate::tr_format!(
                        "msg.1b2adeb9e98027a8",
                        entry.name,
                        entry.kind.label()
                    ));
                    ui_widgets::dialog_actions(ui, |ui| {
                        cancel = ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked();
                        confirmed = ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.038edde9e7beb6d5"),
                        )
                        .clicked();
                    });
                    if !is_prod && !cancel && !confirmed && ui_widgets::modal_enter_pressed(ui) {
                        confirmed = true;
                    }
                });
            if confirmed && open {
                if let Err(error) = self.remove_other_saved(&entry) {
                    self.error = error.to_string();
                }
                self.pending_other_remove = None;
            } else if cancel || !open {
                self.pending_other_remove = None;
            }
        }
        if let Some(profile) = self.pending_saved_remove.clone() {
            let is_prod = self.appearance.env_registry().is_prod(&profile.environment);
            let mut open = true;
            let mut confirmed = false;
            let mut cancel = false;
            ui_dialogs::Window::new("msg.3970fdcea77bba8c")
                .id(egui::Id::new("saved-ssh-delete-confirmation"))
                .open(&mut open)
                .modal(true)
                .show(ctx, |ui| {
                    if is_prod {
                        ui.ctx().input_mut(|input| {
                            input.events.retain(|event| {
                                !matches!(
                                    event,
                                    egui::Event::Key {
                                        key: egui::Key::Enter,
                                        ..
                                    }
                                )
                            });
                        });
                        egui::Frame::none()
                            .fill(Color32::from_rgb(86, 18, 18))
                            .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
                            .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                            .rounding(4.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!(
                                            "[PROD] {} ({}@{})",
                                            profile.name, profile.user, profile.host
                                        ))
                                        .strong()
                                        .color(Color32::from_rgb(255, 220, 220)),
                                    )
                                    .wrap(),
                                );
                            });
                        ui.add_space(6.0);
                    }
                    ui.label(crate::tr_format!(
                        "msg.35d64287a96fbe2a",
                        profile.name,
                        profile.user,
                        profile.host,
                        profile.port
                    ));
                    ui_widgets::dialog_actions(ui, |ui| {
                        let cancel_button =
                            ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"));
                        let confirm_button = ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.038edde9e7beb6d5"),
                        );
                        
                        cancel = cancel_button.clicked();
                        confirmed = confirm_button.clicked();
                    });
                    if !is_prod && !cancel && !confirmed && ui_widgets::modal_enter_pressed(ui) {
                        confirmed = true;
                    }
                });
            if confirmed {
                let expected = serde_json::to_value(&profile).ok();
                if let Some(i) = self.sessions.iter().position(|saved| {
                    expected.is_some() && serde_json::to_value(saved).ok() == expected
                }) {
                    let mut updated = self.sessions.clone();
                    updated.remove(i);
                    match session::save(&self.sessions, &updated) {
                        Ok(()) => {
                            self.sessions = updated;
                            if let Some(editing) = self.editing_session {
                                if editing == i {
                                    self.dialog = false;
                                    self.editing_session = None;
                                    self.draft = Session::default();
                                    self.draft_password = zeroize::Zeroizing::new(String::new());
                                    self.draft_password_changed = false;
                                    self.connect_after_certificate_import = false;
                                } else if editing > i {
                                    self.editing_session = Some(editing - 1);
                                }
                            }
                        }
                        Err(e) => self.error = e.to_string(),
                    }
                } else {
                    self.error = crate::i18n::text("msg.ee3e080c2f8e02e7").into();
                }
                self.pending_saved_remove = None;
            } else if cancel || !open {
                self.pending_saved_remove = None;
            }
        }
        let stopped_recording = self.show_status_bar(ctx, compact, short_terminal);
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        self.app_update.show_banner_with_minimalist(
            ctx,
            self.appearance.reduced_motion(),
            enterprise_policy::current().allow_auto_update && !ui_dialogs::modal_is_open(ctx),
            self.appearance.minimalist_mode(),
        );
        self.message_log.show(ctx);
        let mut reconnect = None;
        let mut start_macro = None;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(&ctx.style()).inner_margin(egui::Margin {
                    left: 5.,
                    right: 8.,
                    top: 8.,
                    bottom: 8.,
                }),
            )
            .show(ctx, |ui| {
                let attached_terms = self.attached_terminal_indices();
                let attached_rdp = self.attached_rdp_entries();
                if attached_terms.is_empty() && attached_rdp.is_empty() {
                    self.active_rdp_tab = None;
                    if !self.closed_tabs.is_empty() {
                        let mut reopen_clicked = false;
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(crate::i18n::text("msg.4ea37f68f868f7df"))
                                        .shortcut_text("Ctrl+Shift+T"),
                                )
                                .clicked()
                            {
                                reopen_clicked = true;
                            }
                        });
                        if reopen_clicked {
                            self.reopen_closed_tab();
                            return;
                        }
                    }
                    let policy = enterprise_policy::current();
                    let allow_ping = policy.allow_ping && !cfg!(test);
                    let other_profiles = self.other_saved_entries();
                    enum MatrixOrigin {
                        Ssh(usize),
                        Other(usize),
                    }
                    let mut matrix_origins = Vec::new();
                    let mut matrix_targets = Vec::new();
                    if policy.allow_ssh || !policy.hide_disabled_ui {
                        for (idx, profile) in self.sessions.iter().enumerate() {
                            matrix_origins.push(MatrixOrigin::Ssh(idx));
                            matrix_targets.push(matrix_servers::ServerTarget {
                                key: saved_connections::credential_key(
                                    "welcome-ssh",
                                    (
                                        &profile.name,
                                        &profile.group,
                                        &profile.host,
                                        &profile.user,
                                        profile.port,
                                    ),
                                ),
                                label: if profile.name.trim().is_empty() {
                                    profile.host.clone()
                                } else {
                                    profile.name.clone()
                                },
                                address: profile.host.clone(),
                                group: profile.group.clone(),
                                ping_host: (allow_ping && policy.allow_ssh).then(|| {
                                    matrix_servers::format_ping_endpoint(
                                        &profile.host,
                                        profile.port,
                                    )
                                }),
                            });
                        }
                    }
                    for (idx, entry) in other_profiles.iter().enumerate() {
                        let allowed =
                            self.other_saved_entry_allowed_by_policy(entry.kind, entry.index, &policy);
                        if policy.hide_disabled_ui && !allowed {
                            continue;
                        }
                        matrix_origins.push(MatrixOrigin::Other(idx));
                        matrix_targets.push(matrix_servers::ServerTarget {
                            key: entry.welcome_key(),
                            label: entry.name.clone(),
                            address: entry.address.clone(),
                            group: entry.group.clone(),
                            ping_host: if allow_ping && allowed {
                                entry.ping_host.clone()
                            } else {
                                None
                            },
                        });
                    }
                    let mut occurrences = std::collections::HashMap::new();
                    for server in &mut matrix_targets {
                        let occurrence = occurrences.entry(server.key.clone()).or_insert(0usize);
                        if *occurrence > 0 {
                            server.key.push_str(&format!(":{occurrence}"));
                        }
                        *occurrence += 1;
                    }
                    if let Some(card_action) =
                        self.appearance.welcome_with_actions(ui, &matrix_targets)
                    {
                        match card_action {
                            matrix_servers::CardContextAction::Connect(index) => {
                                match matrix_origins.get(index) {
                                    Some(&MatrixOrigin::Ssh(ssh_idx)) => {
                                        if let Some(profile) = self.sessions.get(ssh_idx).cloned() {
                                            if policy.allow_ssh {
                                                self.saved_ssh_queue.push_back(profile);
                                            } else {
                                                self.error =
                                                    crate::i18n::text("msg.596ebff47c93b467")
                                                        .into();
                                            }
                                        }
                                    }
                                    Some(&MatrixOrigin::Other(other_idx)) => {
                                        if let Some(entry) = other_profiles.get(other_idx).cloned()
                                        {
                                            if self.other_saved_entry_allowed_by_policy(
                                                entry.kind,
                                                entry.index,
                                                &policy,
                                            ) {
                                                self.saved_launch_queue.push_back((
                                                    entry,
                                                    false,
                                                    self.vault.cancellation_epoch(),
                                                ));
                                            } else {
                                                self.error =
                                                    crate::i18n::text("msg.596ebff47c93b467")
                                                        .into();
                                            }
                                        }
                                    }
                                    None => {}
                                }
                            }
                            matrix_servers::CardContextAction::Edit(index) => {
                                match matrix_origins.get(index) {
                                    Some(&MatrixOrigin::Ssh(ssh_idx)) => {
                                        if policy.allow_ssh {
                                            self.open_ssh_profile_editor(ssh_idx);
                                        } else {
                                            self.error =
                                                crate::i18n::text("msg.596ebff47c93b467").into();
                                        }
                                    }
                                    Some(&MatrixOrigin::Other(other_idx)) => {
                                        if let Some(entry) = other_profiles.get(other_idx).cloned()
                                        {
                                            if self.other_saved_entry_allowed_by_policy(
                                                entry.kind,
                                                entry.index,
                                                &policy,
                                            ) {
                                                if let Err(error) =
                                                    self.open_saved_editor(&entry, ui.ctx())
                                                {
                                                    self.error = error.to_string();
                                                }
                                            } else {
                                                self.error =
                                                    crate::i18n::text("msg.596ebff47c93b467")
                                                        .into();
                                            }
                                        }
                                    }
                                    None => {}
                                }
                            }
                            matrix_servers::CardContextAction::Duplicate(index) => {
                                match matrix_origins.get(index) {
                                    Some(&MatrixOrigin::Ssh(ssh_idx)) => {
                                        if policy.allow_ssh {
                                            if let Err(error) = self.duplicate_saved_ssh(ssh_idx) {
                                                self.error = error.to_string();
                                            }
                                        } else {
                                            self.error =
                                                crate::i18n::text("msg.596ebff47c93b467").into();
                                        }
                                    }
                                    Some(&MatrixOrigin::Other(other_idx)) => {
                                        if let Some(entry) = other_profiles.get(other_idx).cloned()
                                        {
                                            if self.other_saved_entry_allowed_by_policy(
                                                entry.kind,
                                                entry.index,
                                                &policy,
                                            ) {
                                                let result = self
                                                    .duplicate_other_saved(&entry)
                                                    .and_then(|dup| {
                                                        self.open_saved_editor(&dup, ui.ctx())
                                                    });
                                                if let Err(error) = result {
                                                    self.error = error.to_string();
                                                }
                                            } else {
                                                self.error =
                                                    crate::i18n::text("msg.596ebff47c93b467")
                                                        .into();
                                            }
                                        }
                                    }
                                    None => {}
                                }
                            }
                            matrix_servers::CardContextAction::Delete(index) => {
                                match matrix_origins.get(index) {
                                    Some(&MatrixOrigin::Ssh(ssh_idx)) => {
                                        self.pending_saved_remove =
                                            self.sessions.get(ssh_idx).cloned();
                                        self.pending_other_remove = None;
                                    }
                                    Some(&MatrixOrigin::Other(other_idx)) => {
                                        self.pending_other_remove =
                                            other_profiles.get(other_idx).cloned();
                                        self.pending_saved_remove = None;
                                    }
                                    None => {}
                                }
                            }
                            matrix_servers::CardContextAction::ResetPosition(_) => {}
                        }
                    }
                    return;
                }
                let mut focus_terminal = layout_focus;
                if let Some(rdp_id) = self.active_rdp_tab {
                    if !attached_rdp.iter().any(|(_, id, _, _, _)| *id == rdp_id) {
                        if attached_terms.is_empty() {
                            if let Some(&(rdp_idx, next_id, _, _, _)) = attached_rdp.first() {
                                self.rdp.select_client(rdp_idx);
                                self.active_rdp_tab = Some(next_id);
                            } else {
                                self.active_rdp_tab = None;
                            }
                        } else {
                            self.active_rdp_tab = None;
                        }
                    }
                } else if attached_terms.is_empty() {
                    if let Some(&(rdp_idx, next_id, _, _, _)) = attached_rdp.first() {
                        self.rdp.select_client(rdp_idx);
                        self.active_rdp_tab = Some(next_id);
                    }
                }
                if self.active_rdp_tab.is_none()
                    && !attached_terms.contains(&self.selected)
                {
                    if let Some(&first_term) = attached_terms.first() {
                        self.selected = first_term;
                    }
                }
                let terminal_count = attached_terms.len();
                let mut titles: Vec<_> = attached_terms
                    .iter()
                    .map(|&real_idx| {
                        let tab = &self.tabs[real_idx];
                        let base_title = if let Some(custom) = tab
                            .custom_title
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                        {
                            custom.to_owned()
                        } else {
                            match tab.ssh_profile_for_navigation() {
                                Some(profile) if profile.name.trim().is_empty() => {
                                    profile.host.clone()
                                }
                                Some(profile) => profile.name.clone(),
                                None => tab.tab_title().into_owned(),
                            }
                        };
                        let mut display = self.streamer_mode.mask_display(&base_title);
                        let status_prefix = match tab.activity() {
                            terminal_activity::TabActivity::Idle => None,
                            terminal_activity::TabActivity::Running => Some("●"),
                            terminal_activity::TabActivity::NeedsInput => Some("?"),
                            terminal_activity::TabActivity::CompletedOk => Some("✓"),
                            terminal_activity::TabActivity::CompletedFailed(_) => Some("✗"),
                        };
                        if let Some(glyph) = status_prefix {
                            display = format!("{glyph} {display}");
                        } else if self.tab_trigger_highlights.contains_key(&tab.id) {
                            display = format!("◆ {display}");
                        }
                        if let Some(agent) = tab.detected_agent() {
                            display.push_str(&format!(" [{}]", agent.badge_label()));
                        }
                        (tab.id, display)
                    })
                    .collect();
                for (_, rdp_id, title, _, _) in &attached_rdp {
                    titles.push((
                        rdp_id | (1u64 << 63),
                        self.streamer_mode.mask_display(title),
                    ));
                }
                let active_rdp_strip_index = self
                    .active_rdp_tab
                    .and_then(|rdp_id| {
                        attached_rdp.iter().position(|(_, id, _, _, _)| *id == rdp_id)
                    });
                let selected_term_strip_index = attached_terms
                    .iter()
                    .position(|&i| i == self.selected)
                    .unwrap_or(0);
                let unified_selected = active_rdp_strip_index
                    .map(|index| terminal_count + index)
                    .unwrap_or_else(|| selected_term_strip_index.min(titles.len().saturating_sub(1)));
                let duplicate = if active_rdp_strip_index.is_some() {
                    None
                } else {
                    self.tabs
                        .get(self.selected)
                        .filter(|tab| !self.detached_tabs.contains(&tab.id))
                        .and_then(|tab| match tab.workspace_tab() {
                            Some(workspace_tabs::Tab::Ssh(profile)) => Some(profile),
                            _ => None,
                        })
                };
                let action = ui
                    .horizontal(|ui| {
                        if active_rdp_strip_index.is_none() {
                            if let Some(tab) = self
                                .tabs
                                .get(self.selected)
                                .filter(|tab| !self.detached_tabs.contains(&tab.id))
                            {
                                let id = tab.id;
                                let shell_tag = tab.shell_tag();
                                let tab_activity = tab.activity();
                                let detected_agent = tab.detected_agent();
                                focus_terminal |= self.terminal_layout_controls(ui, id);
                                if !shell_tag.is_empty() {
                                    ui.small(
                                        egui::RichText::new(format!("[{shell_tag}]"))
                                            .monospace()
                                            .color(egui::Color32::from_gray(170)),
                                    );
                                }
                                if let Some(rgb) = self.tab_trigger_highlights.get(&id) {
                                    ui.small(
                                        egui::RichText::new("◆").color(
                                            egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                        ),
                                    );
                                }
                                match tab_activity {
                                    terminal_activity::TabActivity::Idle => {}
                                    terminal_activity::TabActivity::Running => {
                                        ui.small(
                                            egui::RichText::new("●")
                                                .color(self.appearance.accent()),
                                        );
                                    }
                                    terminal_activity::TabActivity::NeedsInput => {
                                        ui.small(
                                            egui::RichText::new("?")
                                                .color(egui::Color32::from_rgb(245, 166, 35)),
                                        );
                                    }
                                    terminal_activity::TabActivity::CompletedOk => {
                                        ui.small(
                                            egui::RichText::new("✓")
                                                .color(egui::Color32::from_rgb(76, 195, 138)),
                                        );
                                    }
                                    terminal_activity::TabActivity::CompletedFailed(_) => {
                                        ui.small(
                                            egui::RichText::new("✗")
                                                .color(egui::Color32::from_rgb(230, 88, 88)),
                                        );
                                    }
                                }
                                if let Some(agent) = detected_agent {
                                    ui.small(
                                        egui::RichText::new(agent.badge_label())
                                            .color(self.appearance.accent()),
                                    );
                                }
                            }
                        }
                        let mut activity: Vec<_> = attached_terms
                            .iter()
                            .map(|&i| {
                                self.tabs[i].unread_output()
                                    || matches!(
                                        self.tabs[i].activity(),
                                        terminal_activity::TabActivity::Running
                                            | terminal_activity::TabActivity::NeedsInput
                                    )
                            })
                            .collect();
                        activity.resize(titles.len(), false);
                        let mut ended: Vec<_> = attached_terms
                            .iter()
                            .map(|&i| self.tabs[i].ended)
                            .collect();
                        for (_, _, _, disconnected, _) in &attached_rdp {
                            ended.push(*disconnected);
                        }
                        let mut reconnected: Vec<_> = attached_terms
                            .iter()
                            .map(|&i| {
                                let tab = &self.tabs[i];
                                tab.reconnected_attention
                                    || self.files.parked_needs_attention(tab.id)
                            })
                            .collect();
                        for (_, rdp_id, _, _, _) in &attached_rdp {
                            reconnected.push(self.rdp.client_needs_attention(*rdp_id));
                        }
                        let mut pinned: Vec<_> = attached_terms
                            .iter()
                            .map(|&i| self.tabs[i].pinned)
                            .collect();
                        pinned.resize(titles.len(), false);
                        let mut supports_terminal_actions = vec![true; terminal_count];
                        supports_terminal_actions.resize(titles.len(), false);
                        let picked = (titles.len() > 1)
                            .then(|| {
                                ui_widgets::tab_picker(
                                    ui,
                                    &titles,
                                    unified_selected,
                                    self.appearance.reduced_motion(),
                                    |strip_idx| {
                                        attached_terms.get(strip_idx).and_then(|&real_idx| {
                                            self.tabs.get(real_idx).and_then(|tab| {
                                                tab.ssh_profile_for_navigation().map(|profile| {
                                                    self.streamer_mode.mask_display(&format!(
                                                        "{}@{}:{}",
                                                        profile.user, profile.host, profile.port
                                                    ))
                                                })
                                            })
                                        })
                                    },
                                )
                            })
                            .flatten();
                        if active_rdp_strip_index.is_none()
                            && (self.split_tabs.is_some() || self.multi_split.is_some())
                        {
                            if ui_widgets::icon_button(
                                ui,
                                ui_widgets::Icon::ResetSplit,
                                crate::i18n::text("msg.df9cc9068b5cd284"),
                                true,
                                true,
                            )
                            .clicked()
                            {
                                self.split_tabs = None;
                                self.multi_split = None;
                                self.compact_inactive_terminals();
                                if self.tabs.iter().any(|t| t.pinned) {
                                    self.save_pinned_tabs();
                                }
                                focus_terminal = true;
                            }
                        }
                        let env_registry = self.appearance.env_registry().clone();
                        let mut environments: Vec<env_labels::ResolvedEnvironment> = attached_terms
                            .iter()
                            .map(|&i| env_registry.resolve(self.tabs[i].environment()))
                            .collect();
                        for (_, _, _, _, env) in &attached_rdp {
                            environments.push(env_registry.resolve(env));
                        }
                        environments.resize(titles.len(), env_labels::ResolvedEnvironment::none());
                        let mut can_copy_host: Vec<bool> = attached_terms
                            .iter()
                            .map(|&i| self.tabs[i].ssh_profile_for_navigation().is_some())
                            .collect();
                        can_copy_host.resize(titles.len(), false);
                        let can_copy_ssh = can_copy_host.clone();
                        let active_split_preview = self.multi_split.as_ref().map(|ms| {
                            let slot_count = ms.active_pane_count().max(ms.layout.max_panes());
                            let title_for = |id: u64| -> Option<String> {
                                titles
                                    .iter()
                                    .find(|(tid, _)| *tid == id)
                                    .map(|(_, label)| label.clone())
                            };
                            let slot_titles: Vec<Option<String>> = if ms.uses_slots() {
                                ms.slot_tab_ids
                                    .iter()
                                    .map(|slot_id| slot_id.and_then(title_for))
                                    .collect()
                            } else {
                                (0..slot_count)
                                    .map(|slot| ms.tab_ids.get(slot).copied().and_then(title_for))
                                    .collect()
                            };
                            ui_widgets::ActiveSplitPreview {
                                layout: ms.layout,
                                ratio: ms.ratio,
                                secondary_ratio: ms.secondary_ratio,
                                slot_titles,
                                tab_ids: ms.tab_ids.clone(),
                            }
                        });
                        let mut action = ui_widgets::tab_strip_with_split(
                            ui,
                            &titles,
                            unified_selected,
                            &mut self.tabs_scroll,
                            duplicate.is_some(),
                            &activity,
                            &ended,
                            &reconnected,
                            &pinned,
                            &supports_terminal_actions,
                            &environments,
                            &can_copy_host,
                            &can_copy_ssh,
                            !self.closed_tabs.is_empty(),
                            active_split_preview.as_ref(),
                        );
                        action.selected = picked.or(action.selected);
                        action
                    })
                    .inner;
                if action.reset_split {
                    self.split_tabs = None;
                    self.multi_split = None;
                    self.compact_inactive_terminals();
                    if self.tabs.iter().any(|t| t.pinned) {
                        self.save_pinned_tabs();
                    }
                    focus_terminal = true;
                }
                if let Some(snap) = action.split_snap {
                    if snap.tab_index < terminal_count {
                        let real_idx = attached_terms[snap.tab_index];
                        let tab_id = self.tabs[real_idx].id;
                        if self.active_rdp_tab.is_some() {
                            self.rdp.release_all_input();
                        }
                        self.active_rdp_tab = None;
                        if let Some(ms) = &mut self.multi_split {
                            ms.assign_tab_to_slot(snap.slot, tab_id);
                        } else {
                            self.multi_split = Some(workspace_tabs::MultiSplit::with_slot(
                                snap.layout,
                                snap.ratio,
                                snap.slot,
                                tab_id,
                            ));
                        }
                        if let Some(ms) = &self.multi_split {
                            self.split_layout = ms.layout;
                        }
                        self.sync_split_tabs_from_multi_split();
                        if self.tabs.iter().any(|t| t.pinned) {
                            self.save_pinned_tabs();
                        }
                        self.selected = real_idx;
                        self.compact_inactive_terminals();
                        self.tabs[real_idx].mark_output_read();
                        self.tabs[real_idx].reconnected_attention = false;
                        focus_terminal = true;
                    }
                }
                if let Some(strip_idx) = action.selected {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        if self.active_rdp_tab.is_some() {
                            self.rdp.release_all_input();
                        }
                        self.active_rdp_tab = None;
                        self.selected = real_idx;
                        self.compact_inactive_terminals();
                        self.tabs[real_idx].mark_output_read();
                        self.tabs[real_idx].reconnected_attention = false;
                        focus_terminal = true;
                    } else if let Some(&(rdp_idx, rdp_id, _, _, _)) =
                        attached_rdp.get(strip_idx - terminal_count)
                    {
                        self.rdp.select_client(rdp_idx);
                        self.active_rdp_tab = Some(rdp_id);
                        self.compact_inactive_terminals();
                    }
                }
                let close = action.close;
                if action.duplicate {
                    if let Some(profile) = duplicate {
                        let source_id = self.tabs[self.selected].id;
                        let inherit_explorer = self
                            .ssh_explorer_visible
                            .get(&source_id)
                            .copied()
                            .unwrap_or(false);
                        let source = &self.tabs[self.selected];
                        if source.ssh_authenticated()
                            && !profile.uses_openssh()
                            && network_proxy::credentials_ready()
                        {
                            match self.files.duplicate_native_ssh(
                                source.id, profile.clone(), self.ssh_agent.socket(),
                            ) {
                                Some(Ok(terminal)) => {
                                    let new_id = terminal.id;
                                    self.ssh_explorer_visible.insert(new_id, inherit_explorer);
                                    self.push_terminal(terminal);
                                }
                                Some(Err(error)) => self.error = format!("{error:#}"),
                                None => self.open(Some(profile)),
                            }
                        } else {
                            self.open(Some(profile));
                        }
                    }
                }
                if let Some(strip_idx) = action.double_clicked {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        if self.active_rdp_tab.is_some() {
                            self.rdp.release_all_input();
                        }
                        self.active_rdp_tab = None;
                        self.selected = real_idx;
                        self.compact_inactive_terminals();
                        self.tabs[real_idx].mark_output_read();
                        self.tabs[real_idx].reconnected_attention = false;
                        focus_terminal = true;
                        if self.tabs[real_idx].ended {
                            if let Some(profile) = self.tabs[real_idx].reconnect_profile() {
                                let target = self.tabs[real_idx].id;
                                self.reconnect_terminal_tab(target, profile);
                            }
                        }
                    } else if let Some(&(rdp_idx, rdp_id, _, disconnected, _)) =
                        attached_rdp.get(strip_idx - terminal_count)
                    {
                        self.rdp.select_client(rdp_idx);
                        self.active_rdp_tab = Some(rdp_id);
                        self.compact_inactive_terminals();
                        if disconnected {
                            self.rdp.reconnect_client_at(rdp_idx, &mut self.vault);
                        }
                    }
                }
                if let Some(strip_idx) = action.toggle_pin {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        self.tabs[real_idx].pinned = !self.tabs[real_idx].pinned;
                        self.save_pinned_tabs();
                    }
                }
                if let Some(strip_idx) = action.rename {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        let current = titles
                            .get(strip_idx)
                            .map(|(_, t)| t.clone())
                            .unwrap_or_default();
                        self.renaming_tab = Some((self.tabs[real_idx].id, current, true));
                    }
                }
                if let Some(strip_idx) = action.connect {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        if let Some(profile) = self.tabs[real_idx].reconnect_profile() {
                            let target = self.tabs[real_idx].id;
                            self.reconnect_terminal_tab(target, profile);
                        }
                    } else if let Some(&(rdp_idx, rdp_id, _, _, _)) =
                        attached_rdp.get(strip_idx - terminal_count)
                    {
                        self.rdp.select_client(rdp_idx);
                        self.active_rdp_tab = Some(rdp_id);
                        self.rdp.reconnect_client_at(rdp_idx, &mut self.vault);
                    }
                }
                if let Some(strip_idx) = action.disconnect {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        let id = self.tabs[real_idx].id;
                        self.ai.disable(id);
                        self.tabs[real_idx].disconnect();
                    } else if let Some(&(rdp_idx, _, _, _, _)) =
                        attached_rdp.get(strip_idx - terminal_count)
                    {
                        self.rdp.disconnect_client_at(rdp_idx);
                    }
                }
                if let Some(strip_idx) = action.duplicate_tab {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        if let Some(workspace_tabs::Tab::Ssh(profile)) =
                            self.tabs[real_idx].workspace_tab()
                        {
                            let source_id = self.tabs[real_idx].id;
                            let inherit_explorer = self
                                .ssh_explorer_visible
                                .get(&source_id)
                                .copied()
                                .unwrap_or(false);
                            let source = &self.tabs[real_idx];
                            if source.ssh_authenticated()
                                && !profile.uses_openssh()
                                && network_proxy::credentials_ready()
                            {
                                match self.files.duplicate_native_ssh(
                                    source.id,
                                    profile.clone(),
                                    self.ssh_agent.socket(),
                                ) {
                                    Some(Ok(terminal)) => {
                                        let new_id = terminal.id;
                                        self.ssh_explorer_visible
                                            .insert(new_id, inherit_explorer);
                                        self.push_terminal(terminal);
                                    }
                                    Some(Err(error)) => self.error = format!("{error:#}"),
                                    None => self.open(Some(profile)),
                                }
                            } else {
                                self.open(Some(profile));
                            }
                        } else if let Some(profile) = self.tabs[real_idx].reconnect_profile() {
                            match profile {
                                terminal::Reconnect::Local(enc) => {
                                    match self.local_terminal(enc) {
                                        Ok(term) => self.push_terminal(term),
                                        Err(error) => self.error = format!("{error:#}"),
                                    }
                                }
                                terminal::Reconnect::Ssh(p) => self.open(Some(p)),
                                terminal::Reconnect::Port(p) => {
                                    match self.ports.reconnect(p, 0) {
                                        Ok(Some(opened)) => self.push_terminal(opened.terminal),
                                        Ok(None) => {}
                                        Err(error) => self.error = format!("{error:#}"),
                                    }
                                }
                                terminal::Reconnect::Launcher(_) => {}
                            }
                        }
                    }
                }
                if let Some(strip_idx) = action.detach {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        self.detach_terminal_tab(real_idx);
                    } else if let Some(&(_, rdp_id, _, _, _)) =
                        attached_rdp.get(strip_idx - terminal_count)
                    {
                        self.detach_rdp_tab(rdp_id);
                    }
                }
                if let Some(strip_idx) = action.copy_host {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        if let Some(profile) = self.tabs[real_idx].ssh_profile_for_navigation() {
                            let addr =
                                terminal_directory::format_host_port(&profile.host, profile.port);
                            ui_widgets::copy_text_with_toast(ctx, addr);
                        }
                    }
                }
                if let Some(strip_idx) = action.copy_ssh_command {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        if let Some(profile) = self.tabs[real_idx].ssh_profile_for_navigation() {
                            ui_widgets::copy_text_with_toast(
                                ctx,
                                profile.to_openssh_command_line(),
                            );
                        }
                    }
                }
                if action.reopen_closed {
                    self.reopen_closed_tab();
                }
                if let Some(strip_idx) = action.close_others {
                    if strip_idx < terminal_count {
                        let keep_id = self.tabs[attached_terms[strip_idx]].id;
                        let term_ids: Vec<u64> = attached_terms
                            .iter()
                            .filter_map(|&real_idx| {
                                let tab = &self.tabs[real_idx];
                                (tab.id != keep_id && !tab.pinned).then_some(tab.id)
                            })
                            .collect();
                        let rdp_ids: Vec<u64> =
                            attached_rdp.iter().map(|&(_, id, _, _, _)| id).collect();
                        self.request_close_tabs(term_ids);
                        self.request_close_rdp_tabs(rdp_ids);
                    } else if let Some(&(_, keep_rdp_id, _, _, _)) =
                        attached_rdp.get(strip_idx - terminal_count)
                    {
                        let term_ids: Vec<u64> = attached_terms
                            .iter()
                            .filter_map(|&real_idx| {
                                let tab = &self.tabs[real_idx];
                                (!tab.pinned).then_some(tab.id)
                            })
                            .collect();
                        let rdp_ids: Vec<u64> = attached_rdp
                            .iter()
                            .filter_map(|&(_, id, _, _, _)| (id != keep_rdp_id).then_some(id))
                            .collect();
                        self.request_close_tabs(term_ids);
                        self.request_close_rdp_tabs(rdp_ids);
                    }
                }
                if let Some(strip_idx) = action.close_right {
                    if strip_idx < terminal_count {
                        let term_ids: Vec<u64> = attached_terms
                            .iter()
                            .skip(strip_idx + 1)
                            .filter_map(|&real_idx| {
                                let tab = &self.tabs[real_idx];
                                (!tab.pinned).then_some(tab.id)
                            })
                            .collect();
                        let rdp_ids: Vec<u64> =
                            attached_rdp.iter().map(|&(_, id, _, _, _)| id).collect();
                        self.request_close_tabs(term_ids);
                        self.request_close_rdp_tabs(rdp_ids);
                    } else {
                        let rdp_strip_idx = strip_idx - terminal_count;
                        let rdp_ids: Vec<u64> = attached_rdp
                            .iter()
                            .skip(rdp_strip_idx + 1)
                            .map(|&(_, id, _, _, _)| id)
                            .collect();
                        self.request_close_rdp_tabs(rdp_ids);
                    }
                }
                if action.close_ended {
                    self.close_ended_attached_tabs();
                }
                if let Some((from, to)) = action.reorder {
                    self.reorder_attached_terminal_tabs(from, to);
                }
                if let Some(strip_idx) = close {
                    if strip_idx < terminal_count {
                        let real_idx = attached_terms[strip_idx];
                        let tab = &self.tabs[real_idx];
                        if !tab.pinned {
                            if !tab.ended && !tab.is_cold() && self.tab_is_prod(tab) {
                                self.queue_prod_close(vec![ProdCloseTarget::Terminal(tab.id)]);
                            } else {
                                let closing_id = tab.id;
                                self.enqueue_pending_close(closing_id);
                            }
                        }
                    } else if let Some(&(_, closing_id, _, _, _)) =
                        attached_rdp.get(strip_idx - terminal_count)
                    {
                        self.request_close_rdp_tabs(vec![closing_id]);
                    }
                }
                if self.rdp_tab_active() {
                    ui_widgets::set_active_split_sector_rects(ctx, &[]);
                    ui.separator();
                    self.rdp.show_active_tab(ui, |viewport, id| {
                        if let Err(error) =
                            self.macros.handle_hotkeys(viewport, None, Some(macros::Target::Rdp(id)))
                        {
                            self.error = error.to_string();
                        }
                    });
                    return;
                }
                let Some(active) = self
                    .tabs
                    .get(self.selected)
                    .filter(|tab| !self.detached_tabs.contains(&tab.id))
                else {
                    self.split_tabs = None;
                    return;
                };
                let active_id = active.id;
                if !ui_dialogs::modal_is_open(ctx) && self.pending_ssh_focus == Some(active_id) {
                    if active.ended {
                        self.pending_ssh_focus = None;
                    } else if active.ssh_host().is_none()
                        || (active.ssh_authenticated() && !active.show_ssh_connect_screen())
                    {
                        self.pending_ssh_focus = None;
                        focus_terminal = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                let uses_slotted_split = self
                    .multi_split
                    .as_ref()
                    .is_some_and(workspace_tabs::MultiSplit::uses_slots);
                if !uses_slotted_split {
                    if let Some(ms) = &mut self.multi_split {
                        if ms.uses_tab_ids() && !ms.contains_tab_id(active_id) {
                            if let Some(last) = ms.tab_ids.last_mut() {
                                *last = active_id;
                            }
                        }
                    } else if let Some(pair) = &mut self.split_tabs {
                        if !pair.contains(&active_id) {
                            pair[1] = active_id;
                        }
                    }
                }
                let slotted_indices: Option<Vec<Option<usize>>> =
                    if let Some(ms) = self.multi_split.as_ref().filter(|ms| ms.uses_slots()) {
                        ms.contains_tab_id(active_id).then(|| {
                            ms.slot_tab_ids
                                .iter()
                                .map(|slot_id| {
                                    slot_id.and_then(|id| {
                                        self.tabs
                                            .iter()
                                            .position(|t| t.id == id && !self.detached_tabs.contains(&id))
                                    })
                                })
                                .collect()
                        })
                    } else {
                        None
                    };
                let pane_indices: Vec<usize> = if let Some(slots) = &slotted_indices {
                    slots.iter().copied().flatten().collect()
                } else if let Some(ms) = &self.multi_split {
                    if ms.uses_slots() {
                        Vec::new()
                    } else if ms.uses_tab_ids() {
                        ms.tab_ids
                            .iter()
                            .filter_map(|&id| self.tabs.iter().position(|t| t.id == id))
                            .collect()
                    } else {
                        ms.tabs
                            .iter()
                            .copied()
                            .filter(|&i| i < self.tabs.len())
                            .collect()
                    }
                } else if let Some([left, right]) = self.split_tabs {
                    [left, right]
                        .iter()
                        .filter_map(|&id| self.tabs.iter().position(|t| t.id == id))
                        .collect()
                } else {
                    Vec::new()
                };
                for (index, tab) in self.tabs.iter_mut().enumerate() {
                    if index != self.selected
                        && !pane_indices.contains(&index)
                        && !self.detached_tabs.contains(&tab.id)
                    {
                        tab.ime.clear();
                        if let Err(error) = tab.release_mouse() {
                            self.error = error.to_string();
                        }
                    }
                }
                ui.separator();
                let selected = self.selected;
                let zoomed_pane = self.multi_split.as_ref().and_then(|ms| ms.zoomed_pane);
                let zoomed_index = zoomed_pane
                    .and_then(|slot| {
                        if let Some(slots) = &slotted_indices {
                            slots.get(slot).copied().flatten()
                        } else {
                            pane_indices.get(slot).copied()
                        }
                    })
                    .unwrap_or(selected);
                let mut inputs: Vec<Option<TerminalInput>> = Vec::new();
                let render_slots: Option<Vec<Option<usize>>> = if zoomed_pane.is_none() {
                    if let Some(slots) = slotted_indices {
                        (slots.len() >= 2).then_some(slots)
                    } else if pane_indices.len() >= 2 {
                        Some(pane_indices.iter().copied().map(Some).collect())
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(slots) = render_slots {
                    let (_, area) = ui.allocate_space(ui.available_size().max(egui::Vec2::ZERO));
                    let mut ratio = self
                        .multi_split
                        .as_ref()
                        .map_or(0.5_f32, |ms| ms.ratio);
                    let mut secondary_ratio = self
                        .multi_split
                        .as_ref()
                        .map_or(0.5_f32, |ms| ms.secondary_ratio);
                    let effective_layout = match slots.len() {
                        2 => match self.split_layout {
                            SplitLayout::Auto | SplitLayout::SideBySide | SplitLayout::Stacked => {
                                self.split_layout
                            }
                            _ => SplitLayout::SideBySide,
                        },
                        3 => match self.split_layout {
                            SplitLayout::OnePlusTwo | SplitLayout::TwoPlusOne => self.split_layout,
                            _ => SplitLayout::OnePlusTwo,
                        },
                        _ => SplitLayout::Grid2x2,
                    };
                    let (rectangles, divider_changed) = ui_widgets::resizable_multi_split(
                        ui,
                        "workspace-terminals",
                        area,
                        effective_layout,
                        &mut ratio,
                        &mut secondary_ratio,
                    );
                    ui_widgets::set_active_split_sector_rects(ctx, &rectangles);
                    if let Some(ms) = &mut self.multi_split {
                        ms.ratio = ratio;
                        ms.secondary_ratio = secondary_ratio;
                    }
                    let now = std::time::Instant::now();
                    let pointer_down = ctx.input(|i| i.pointer.any_down());
                    let allow_pty_resize = if divider_changed {
                        self.split_resize_throttle.on_drag(now)
                    } else if !pointer_down && self.split_resize_throttle.has_pending() {
                        self.split_resize_throttle.on_release(now)
                    } else {
                        true
                    };
                    if divider_changed && !allow_pty_resize {
                        ctx.request_repaint_after(std::time::Duration::from_millis(
                            workspace_tabs::SPLIT_RESIZE_THROTTLE_MS,
                        ));
                    }
                    let high_contrast = self.appearance.wcag_min_contrast() >= 7.0;
                    let dim_color = workspace_tabs::inactive_pane_dim_color(high_contrast);
                    let pane_labels: Vec<Option<String>> = self
                        .multi_split
                        .as_ref()
                        .map(|ms| ms.pane_labels.clone())
                        .unwrap_or_default();
                    for (slot, (slot_tab, rect)) in
                        slots.into_iter().zip(rectangles.into_iter()).enumerate()
                    {
                        if let Some(index) = slot_tab {
                            let mut pane = ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt(("split-terminal-pane", self.tabs[index].id))
                                    .max_rect(rect)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                            );
                            pane.set_clip_rect(ui.clip_rect().intersect(rect));
                            if let Some(Some(label)) = pane_labels.get(slot) {
                                pane.small(
                                    egui::RichText::new(label)
                                        .strong()
                                        .color(self.appearance.accent()),
                                );
                            }
                            let pane_input = self.show_terminal_pane(
                                &mut pane,
                                index,
                                focus_terminal && index == selected,
                                &mut reconnect,
                                &mut start_macro,
                            );
                            if index != selected {
                                if let Some(dim) = dim_color {
                                    let is_prod = self.tab_is_prod(&self.tabs[index]);
                                    let dim_rect =
                                        workspace_tabs::inactive_pane_dim_rect(rect, is_prod);
                                    ui.painter().rect_filled(dim_rect, 0.0, dim);
                                }
                            }
                            inputs.push(pane_input);
                        } else {
                            let mut empty_pane = ui.new_child(
                                egui::UiBuilder::new()
                                    .id_salt(("split-empty-sector", slot))
                                    .max_rect(rect)
                                    .layout(egui::Layout::centered_and_justified(
                                        egui::Direction::TopDown,
                                    )),
                            );
                            empty_pane.set_clip_rect(ui.clip_rect().intersect(rect));
                            empty_pane.painter().rect(
                                rect.shrink(1.0),
                                4.0,
                                Color32::from_rgb(16, 19, 24),
                                egui::Stroke::new(1.0_f32, Color32::from_rgb(48, 56, 66)),
                            );
                            empty_pane.vertical_centered(|ui| {
                                let avail_h = ui.available_height();
                                ui.add_space(((avail_h - 44.0) * 0.5).max(8.0));
                                ui.label(
                                    RichText::new(crate::tr_format!(
                                        "msg.353b5d239cf6637f",
                                        number = slot + 1
                                    ))
                                    .strong()
                                    .color(ui.visuals().text_color()),
                                );
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(crate::i18n::text("msg.86185a9830ea621c"))
                                            .small()
                                            .color(ui.visuals().weak_text_color()),
                                    )
                                    .wrap(),
                                );
                            });
                        }
                    }
                } else {
                    ui_widgets::set_active_split_sector_rects(ctx, &[]);
                    inputs.push(self.show_terminal_pane(
                        ui,
                        zoomed_index,
                        focus_terminal,
                        &mut reconnect,
                        &mut start_macro,
                    ));
                }
                if !palette_owns_input {
                    for input in inputs.into_iter().flatten() {
                        self.dispatch_terminal_input(ctx, input);
                    }
                }
            });
        if let Some((target, profile)) = reconnect {
            if self.tabs.iter().any(|tab| {
                tab.id == target && (tab.ended || matches!(profile, terminal::Reconnect::Ssh(_)))
            }) {
                let result = match profile {
                    terminal::Reconnect::Local(encoding) => self
                        .local_terminal(encoding)
                        .and_then(|tab| self.replace_terminal(target, tab)),
                    terminal::Reconnect::Ssh(profile) => {
                        self.reconnect_terminal_tab(target, terminal::Reconnect::Ssh(profile));
                        Ok(())
                    }
                    terminal::Reconnect::Launcher(_) => {
                        Err(anyhow::anyhow!(crate::i18n::text("msg.91d0284e401ce973")))
                    }
                    terminal::Reconnect::Port(profile) => {
                        self.reconnect_terminal_tab(target, terminal::Reconnect::Port(profile));
                        Ok(())
                    }
                };
                if let Err(error) = result {
                    self.error = crate::tr_format!("msg.c77415fbf5960f2b", error = error);
                }
            }
        }
        if let Some((binding, target)) = start_macro {
            if let Err(error) = self.macros.start_bound(binding, target) {
                self.error = crate::tr_format!("msg.f051603ab3026d2d", error = error);
            }
        }
        stopped_recording
    }

    fn show_status_bar(&mut self, ctx: &egui::Context, compact: bool, short_terminal: bool) -> bool {
        let footer = egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            let mut stopped_recording = false;
            ui.horizontal_wrapped(|ui| {
                if short_terminal {
                    ui.menu_button(crate::i18n::text("msg.9022ba3739723a99"), |ui| {
                        crate::ui_widgets::configure_singleline_menu(ui);
                        if let Some(message) = self.shortcuts.message() {
                            ui.label(message);
                        }
                        ui_dialogs::windows_menu(ui);
                        crate::remote_sessions_menu(ui, &mut self.rdp, &mut self.vnc);
                    });
                }
                self.message_log.footer(ui);
                ui.label(if short_terminal {
                    self.tabs.len().to_string()
                } else {
                    crate::tr_format!("msg.497991f2c225af6f", self.tabs.len())
                })
                .on_hover_text(crate::i18n::text("msg.b5c2a8ced3ad43ee"));
                if !short_terminal {
                    ui_dialogs::windows_menu(ui);
                    crate::remote_sessions_menu(ui, &mut self.rdp, &mut self.vnc);
                }
                if !self.x11_pending_profiles.is_empty() {
                    ui.small(crate::i18n::text("msg.44b36874173d4693"));
                }
                if !short_terminal {
                    if let Some(message) = self.shortcuts.message() {
                        ui.small(message);
                    }
                }
                if self.multiple_live_terminals() {
                    let broadcast = ui.add(egui::Checkbox::new(
                        &mut self.broadcast,
                        if ctx.screen_rect().width() < 450. || compact {
                            crate::i18n::text("msg.03132201881a55fb")
                        } else {
                            crate::i18n::text("msg.c69ff4ddbe7414b1")
                        },
                    ))
                    .on_hover_text(crate::i18n::text("msg.f589d0e728dff50e"));
                    
                    let _ = broadcast;
                }
                if self.broadcast && self.multiple_live_terminals() {
                    ui.colored_label(
                        Color32::YELLOW,
                        if short_terminal {
                            "●"
                        } else {
                            crate::i18n::text("msg.1c47eef7622a2f11")
                        },
                    )
                    .on_hover_text(crate::i18n::text("msg.1c47eef7622a2f11"));
                    let has_live_prod = self.tabs.iter().any(|tab| {
                        !tab.ended && !self.detached_tabs.contains(&tab.id) && self.tab_is_prod(tab)
                    });
                    if has_live_prod && !self.broadcast_include_prod {
                        if ui
                            .small_button(
                                egui::RichText::new(crate::i18n::text("msg.66d650d014d411ab"))
                                    .color(egui::Color32::from_rgb(255, 160, 160)),
                            )
                            .clicked()
                        {
                            self.pending_broadcast_prod_confirm = true;
                        }
                    } else if has_live_prod && self.broadcast_include_prod {
                        ui.colored_label(
                            egui::Color32::from_rgb(255, 120, 120),
                            crate::i18n::text("msg.5558521558504e15"),
                        );
                        if ui
                            .small_button(crate::i18n::text("msg.b3da6f529da0493f"))
                            .clicked()
                        {
                            self.broadcast_include_prod = false;
                        }
                    }
                }
                if let Some(banner) = self.decision_undo_banner.clone() {
                    if banner.is_expired() {
                        self.decision_undo_banner = None;
                    } else {
                        ui.separator();
                        ui.small(crate::i18n::text(banner.message_key()));
                        if ui
                            .small_button(crate::i18n::text("msg.a152317ae85de7b1"))
                            .clicked()
                        {
                            match banner.kind {
                                remembered_decisions::UndoKind::AppClose => {
                                    match self.close_preference_snapshot.save(
                                        "application-close.json",
                                        &None::<ClosePreference>,
                                    ) {
                                        Ok(()) => {
                                            self.close_preference = None;
                                            self.decision_undo_banner = None;
                                        }
                                        Err(err) => {
                                            self.error = crate::tr_format!(
                                                "msg.9f5f493870943b68",
                                                error = err
                                            );
                                        }
                                    }
                                }
                                remembered_decisions::UndoKind::TabClose => {
                                    match storage::save("terminal-tab-close.json", &false) {
                                        Ok(()) => {
                                            self.skip_tab_close_confirmation = false;
                                            self.decision_undo_banner = None;
                                        }
                                        Err(err) => {
                                            self.error = crate::tr_format!(
                                                "msg.9f5f493870943b68",
                                                error = err
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        if ui
                            .small_button(crate::i18n::text("msg.c3ff7ea0c2dacc89"))
                            .clicked()
                        {
                            self.open_remembered_decisions(ctx, Some(banner.topic()));
                        }
                        if ui
                            .small_button(crate::i18n::text("msg.a7a4033657e89fc9"))
                            .clicked()
                        {
                            self.decision_undo_banner = None;
                        }
                    }
                }
                if self.macros.is_recording() {
                    ui.colored_label(
                        Color32::LIGHT_RED,
                        if short_terminal {
                            "●"
                        } else {
                            crate::i18n::text("msg.1181a5e16170153b")
                        },
                    )
                    .on_hover_text(crate::i18n::text("msg.49c7182efe70b2b5"));
                    let stop = ui_widgets::icon_button(
                        ui,
                        ui_widgets::Icon::Stop,
                        crate::i18n::text("msg.93d003133c0f0ffa"),
                        true,
                        true,
                    );
                    
                    if stop.clicked() {
                        self.macros.finish_recording_from_ui(ctx, stop.rect);
                        self.recorder = None;
                        stopped_recording = true;
                    }
                }
            });
            if !self.error.is_empty() {
                self.message_log.push(std::mem::take(&mut self.error));
            }
            stopped_recording
        });
        
        footer.inner
    }

    fn terminal_layout_controls(&mut self, ui: &mut egui::Ui, active_id: u64) -> bool {
        let changed = false;
        ui.menu_button("⋯", |ui| {
            crate::ui_widgets::configure_singleline_menu(ui);
            let mut excluded = self.broadcast_groups.is_receive_excluded(active_id);
            if ui
                .checkbox(
                    &mut excluded,
                    crate::i18n::text("msg.4312de740c5283b1"),
                )
                .changed()
            {
                self.broadcast_groups.set_receive_excluded(active_id, excluded);
            }
            let current_group = self
                .broadcast_groups
                .group_of(active_id)
                .map(str::to_owned);
            ui.menu_button(crate::i18n::text("msg.b64bf718c91bc0cd"), |ui| {
                crate::ui_widgets::configure_singleline_menu(ui);
                if ui
                    .selectable_label(
                        current_group.is_none(),
                        crate::i18n::text("msg.9ed5aecdd190af4c"),
                    )
                    .clicked()
                {
                    self.broadcast_groups.set_group(active_id, None);
                    ui.close_menu();
                }
                let mut groups = vec!["A".to_owned(), "B".to_owned(), "C".to_owned()];
                for existing in self.broadcast_groups.all_groups() {
                    if !groups.iter().any(|g| g.eq_ignore_ascii_case(&existing)) {
                        groups.push(existing);
                    }
                }
                for group in groups {
                    let selected_group = current_group
                        .as_deref()
                        .is_some_and(|g| g.eq_ignore_ascii_case(&group));
                    if ui.selectable_label(selected_group, &group).clicked() {
                        self.broadcast_groups.set_group(active_id, Some(&group));
                        ui.close_menu();
                    }
                }
            });
        });

        changed
    }
    fn show_terminal_pane(
        &mut self,
        ui: &mut egui::Ui,
        selected: usize,
        focus_terminal: bool,
        reconnect: &mut Option<(u64, terminal::Reconnect)>,
        start_macro: &mut Option<(macros::Startup, u64)>,
    ) -> Option<TerminalInput> {
        let id = self.tabs.get(selected)?.id;
        let available = ui.available_size().max(egui::Vec2::ZERO);
        let mut height = self.ai.panel_height(id, available.y);
        if height <= 0. {
            return self.show_terminal_content(
                ui,
                selected,
                focus_terminal,
                reconnect,
                start_macro,
            );
        }
        let (_, area) = ui.allocate_space(available);
        let grip = egui::Rect::from_min_max(
            egui::pos2(
                area.left(),
                (area.bottom() - height - ui_widgets::PANEL_SPLITTER_GAP).max(area.top()),
            ),
            egui::pos2(area.right(), (area.bottom() - height).max(area.top())),
        );
        let resize = ui_widgets::vertical_splitter(
            ui,
            grip,
            ui.id().with(("ai-height-grip", id)),
            &mut height,
            available.y,
            self.appearance.accent(),
        );
        if resize.dragged() {
            self.ai.set_panel_height(id, height);
        }
        if resize.drag_stopped() {
            self.ai.finish_panel_resize();
        }
        let terminal_rect = egui::Rect::from_min_max(
            area.min,
            egui::pos2(
                area.right(),
                (area.bottom() - height - ui_widgets::PANEL_SPLITTER_GAP).max(area.top()),
            ),
        );
        let chat_rect = egui::Rect::from_min_max(
            egui::pos2(area.left(), (area.bottom() - height).max(area.top())),
            area.max,
        );
        let mut terminal_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("ai-terminal-area", id))
                .max_rect(terminal_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        terminal_ui.set_clip_rect(ui.clip_rect().intersect(terminal_rect));
        let result = self.show_terminal_content(
            &mut terminal_ui,
            selected,
            focus_terminal,
            reconnect,
            start_macro,
        );
        let mut chat = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("ai-chat-panel", id))
                .max_rect(chat_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        chat.set_clip_rect(ui.clip_rect().intersect(chat_rect));
        self.ssh_ai_panel_rect = Some(chat_rect);
        let ai_font_size = self
            .tabs
            .get(selected)
            .and_then(Terminal::ssh_profile_for_navigation)
            .and_then(|profile| self.ssh_view_zoom.get_or_average(profile, ssh_view_zoom::View::Ai));
        self.ai.set_panel_font_size(ai_font_size);
        self.ai.panel(&mut chat, id);
        result
    }

    fn show_terminal_content(
        &mut self,
        ui: &mut egui::Ui,
        selected: usize,
        focus_terminal: bool,
        reconnect: &mut Option<(u64, terminal::Reconnect)>,
        start_macro: &mut Option<(macros::Startup, u64)>,
    ) -> Option<TerminalInput> {
        let ctx = ui.ctx().clone();
        let tab_is_prod = self
            .tabs
            .get(selected)
            .is_some_and(|t| self.appearance.env_registry().is_prod(t.environment()));
        let global_lock_on_log_fail = self.appearance.lock_input_on_log_failure();
        let ai_can_accept_output = self
            .tabs
            .get(selected)
            .is_some_and(|t| self.ai.can_accept_terminal_output(t.id));
        let mut deferred_paste: Option<String> = None;
        let mut requested_async_paste = false;
        let mut requested_async_paste_preview = false;
        let mut open_terminal_input_decisions = false;
        let mut send_output_to_ai: Option<(u64, String)> = None;
        let mut deploy_key_for_ssh: Option<Session> = None;
        let mut requested_export: Option<(u64, terminal_export::ExportKind)> = None;
        let mut requested_zmodem_pick: Option<(u64, zmodem::ZmodemDirection)> = None;
        let other_bubble_tab_live = ctx
            .data(|data| data.get_temp::<(u64, egui::Pos2)>(egui::Id::new("terminal-paste-bubble-state")))
            .is_some_and(|(bid, _)| {
                self.tabs
                    .iter()
                    .any(|t| t.id == bid && !t.ended && !t.compatibility.line_mode)
            });
        let tab = self.tabs.get_mut(selected)?;
        let profile_lock = tab
            .ssh_profile_for_navigation()
            .is_some_and(|p| p.logging.lock_input_on_log_failure)
            || matches!(
                tab.workspace_tab(),
                Some(workspace_tabs::Tab::Port(p)) if p.logging.lock_input_on_log_failure
            );
        tab.log
            .set_lock_input_on_failure(global_lock_on_log_fail || profile_lock);
        let is_active_pane = self.detached_tabs.contains(&tab.id) || selected == self.selected;
        let search_input_id = ui.make_persistent_id("terminal-search-query-input");
        let pane_shortcut_target = is_active_pane
            || ctx.memory(|m| {
                m.has_focus(Self::terminal_input_id(tab))
                    || m.has_focus(Self::terminal_input_id(tab).with("line-editor"))
                    || m.has_focus(search_input_id)
            });
        if pane_shortcut_target
            && !self.command_palette.is_open()
            && !ui_dialogs::modal_blocks_viewport(&ctx, ctx.viewport_id())
            && ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F)
                    || i.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::F,
                    )
            })
        {
            tab.toggle_search();
            if !tab.is_search_open() && tab.take_search_refocus_terminal() {
                let input_id = Self::terminal_input_id(tab);
                ctx.memory_mut(|m| m.request_focus(input_id));
            }
        }
        if tab.is_cold() {
            if let Some(profile) = tab.reconnect_profile() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::i18n::text("msg.d7f93eb93be38d49"));
                    let connect_clicked = ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.36b4c0b07f08c596"),
                    )
                    .clicked();
                    let cold_input_free = !ctx.wants_keyboard_input()
                        || ctx.memory(|m| m.has_focus(Self::terminal_input_id(tab)));
                    let r_pressed = !ui_dialogs::modal_is_open(&ctx)
                        && !self.command_palette.is_open()
                        && cold_input_free
                        && ctx.input_mut(|i| consume_key_exact(i, egui::Modifiers::NONE, egui::Key::R));
                    if connect_clicked || r_pressed {
                        *reconnect = Some((tab.id, profile));
                    }
                });
            }
        }
        if tab.log.error_state().is_some() {
            tab.log.show_failure_banner(ui);
        }
        if tab.zmodem_ui.is_visible() {
            let policy_allowed = tab.zmodem_policy_allowed();
            match tab.zmodem_ui.show_card(ui, tab_is_prod, policy_allowed) {
                zmodem::ZmodemUiAction::PickDestination { direction } => {
                    requested_zmodem_pick = Some((tab.id, direction));
                }
                zmodem::ZmodemUiAction::Cancel => {
                    tab.cancel_zmodem();
                }
                zmodem::ZmodemUiAction::Dismiss => {
                    tab.zmodem_ui.dismiss();
                }
                zmodem::ZmodemUiAction::None => {}
            }
        }
        if tab.startup_macro().is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.small(crate::i18n::text("msg.b5132b58f4032d31"));
                if ui
                    .add_enabled(
                        self.macros.available_for_startup() && tab.ssh_authenticated(),
                        egui::Button::new(crate::i18n::text("msg.e111bd87922b7aa6")),
                    )
                    .on_hover_text(crate::i18n::text("msg.46e5a5969fd9e0d9"))
                    .clicked()
                {
                    *start_macro = tab.take_startup_macro().map(|binding| (binding, tab.id));
                }
                if ui
                    .small_button(crate::i18n::text("msg.35716d53aa28fdc2"))
                    .clicked()
                {
                    tab.take_startup_macro();
                }
            });
        }
        if !tab.is_cold() {
            if let Some(profile) = tab.banner_reconnect_profile() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(profile.ended_label());
                    if ui.button(profile.action_label()).clicked() {
                        *reconnect = Some((tab.id, profile));
                    }
                    if ui
                        .small_button(crate::i18n::text("msg.0a2a4b8377619b34"))
                        .clicked()
                    {
                        tab.dismiss_reconnect();
                    }
                });
            }
        }
        let bell = (self.appearance.terminal_bell()
            && self.appearance.reduced_motion()
            && tab.bell_age().is_some())
        .then(|| self.appearance.accent());
        tab.log.notify(ui);
        let toolbar_extras = terminal_toolbar::ToolbarExtras {
            active_port_forwards: tab.active_port_forwards().len(),
            streamer_mode: self.streamer_mode.enabled,
            host_tools_available: tab.ssh_authenticated() || tab.shell_directory().is_some(),
        };
        let animate_motion =
            !self.appearance.minimalist_mode() && !self.appearance.reduced_motion();
        let (open_search, toolbar_actions) = terminal_toolbar::show_with_extras(
            ui,
            tab,
            &mut self.error,
            bell,
            animate_motion,
            tab_is_prod,
            toolbar_extras,
            |ui, tab, error| {
                use terminal_toolbar::{command_button, command_menu};
                use ui_widgets::Icon;

                if let Some(mut profile) = tab.ssh_profile_for_navigation().cloned() {
                    if command_button(
                        ui,
                        Icon::Refresh,
                        crate::i18n::text("msg.67c06a6c012f69b0"),
                        false,
                        true,
                    )
                    .clicked()
                    {
                        profile.encoding = tab.encoding();
                        *reconnect = Some((tab.id, terminal::Reconnect::Ssh(profile)));
                    }
                }

                let log_menu = command_menu(
                    ui,
                    Icon::Log,
                    crate::i18n::text("msg.97c459a6bb7c9174"),
                    |ui| {
                        tab.log.show(ui, tab.ended, self.file_picker_broker.as_mut(), tab.id);
                        ui.separator();
                        for (label_key, kind) in [
                            ("msg.d23cab316034de0d", terminal_export::ExportKind::FullTxt),
                            ("msg.213a4a7dacf2f9a4", terminal_export::ExportKind::FullHtml),
                            ("msg.010cd4579f7d2df1", terminal_export::ExportKind::VisibleTxt),
                            ("msg.9840d1046916b0bb", terminal_export::ExportKind::VisibleHtml),
                        ] {
                            if ui.button(crate::i18n::text(label_key)).clicked() {
                                requested_export = Some((tab.id, kind));
                                ui.close_menu();
                            }
                        }
                    },
                );
                if tab.log.is_active() {
                    let dot = egui::pos2(
                        log_menu.response.rect.right() - 6.0,
                        log_menu.response.rect.top() + 6.0,
                    );
                    ui.painter()
                        .circle_filled(dot, 3.5, egui::Color32::from_rgb(230, 68, 68));
                }
                if command_button(
                    ui,
                    Icon::Break,
                    crate::i18n::text("msg.485dfe8d43d07dea"),
                    false,
                    !tab.ended && tab.can_break(),
                ).clicked() {
                    if let Err(failure) = tab.send_break() {
                        *error = failure.to_string();
                    }
                }
                if enterprise_policy::current().allow_ai_assistant {
                    self.ai.toolbar(ui, tab);
                }
                let hl_active = tab.highlight_enabled();
                if command_button(
                    ui,
                    Icon::Compare,
                    crate::i18n::text("msg.1471ad0bd54983fe"),
                    hl_active,
                    true,
                )
                .clicked()
                {
                    tab.set_highlight_enabled(!hl_active);
                }
                if command_button(
                    ui,
                    Icon::Edit,
                    crate::i18n::text("msg.8462cc50c43007c8"),
                    self.highlight_editor_open,
                    true,
                )
                .clicked()
                {
                    self.highlight_editor_open = !self.highlight_editor_open;
                }
                let title = tab.tab_title();
                self.macros.terminal_toolbar(
                    ui,
                    (!tab.ended && self.ssh_agent_tab != Some(tab.id))
                        .then_some((tab.id, title.as_ref())),
                );
                if command_button(
                    ui,
                    Icon::Plus,
                    crate::i18n::text("msg.9d39bf25612f9fb2"),
                    false,
                    true,
                ).clicked() {
                    self.macros.add_terminal_command();
                }
            },
        );
        ui.separator();
        let _ = &open_search;
        let mut finished_asciicast: Option<asciicast::AsciicastRecorder> = None;
        let mut open_snippets_for_tab: Option<u64> = None;
        let mut toggle_port_forwards_for_tab: Option<u64> = None;
        let mut toggle_host_tools_for_tab: Option<u64> = None;
        for toolbar_action in toolbar_actions {
            match toolbar_action {
                terminal_toolbar::ToolbarAction::OpenSnippets => {
                    open_snippets_for_tab = Some(tab.id);
                }
                terminal_toolbar::ToolbarAction::ToggleCopyMode => {
                    tab.toggle_copy_mode();
                }
                terminal_toolbar::ToolbarAction::TogglePortForwards => {
                    toggle_port_forwards_for_tab = Some(tab.id);
                }
                terminal_toolbar::ToolbarAction::OpenHostTools => {
                    toggle_host_tools_for_tab = Some(tab.id);
                }
                terminal_toolbar::ToolbarAction::ToggleAsciicast => {
                    if tab.is_asciicast_recording() {
                        finished_asciicast = tab.stop_asciicast();
                    } else {
                        let masked_title = self.streamer_mode.mask_display(&tab.title);
                        tab.start_asciicast(Some(masked_title));
                    }
                }
                terminal_toolbar::ToolbarAction::ToggleStreamerMode => {
                    self.streamer_mode.enabled = !self.streamer_mode.enabled;
                }
            }
        }
        if let Some(cmd) = terminal_toolbar::take_pending_paste(&ctx, tab.id) {
            deferred_paste = Some(cmd);
        }
        let mut toggled_ssh_monitoring: Option<bool> = None;
        if let Some(directory) = tab
            .shell_directory()
            .filter(|_| ui.available_height() > 100.)
        {
            let profile = &directory.profile;
            let metrics = directory.metrics();
            let resolved_ip = metrics.ip.as_deref().or_else(|| {
                profile
                    .host
                    .trim()
                    .parse::<std::net::IpAddr>()
                    .ok()
                    .map(|_| profile.host.trim())
            });
            let masked_jump = (!profile.jump.trim().is_empty())
                .then(|| self.streamer_mode.mask_display(profile.jump.trim()));
            let masked_ip = resolved_ip.map(|ip| self.streamer_mode.mask_display(ip));
            let masked_path = directory
                .path()
                .map(|path| self.streamer_mode.mask_display(path));
            let title_host = self.streamer_mode.mask_display(
                metrics
                    .hostname
                    .as_deref()
                    .filter(|h| !h.is_empty())
                    .unwrap_or_else(|| profile.host.trim()),
            );
            let status_data = SshStatusBarData {
                tab_id: tab.id,
                jump: masked_jump.as_deref().unwrap_or(""),
                resolved_ip: masked_ip.as_deref(),
                path: masked_path.as_deref(),
                title_host: &title_host,
                cpu: directory.cpu_samples(),
                cpu_times: directory.cpu_sample_times(),
                load: metrics.load,
                memory: metrics.memory,
                disk: metrics.disk,
                uptime: metrics.uptime,
                accent: self.appearance.accent(),
                monitoring_enabled: self.appearance.ssh_monitoring_enabled(),
            };
            egui::TopBottomPanel::bottom(egui::Id::new(("ssh-status", tab.id)))
                .frame(egui::Frame::side_top_panel(ui.style()).fill(egui::Color32::from_gray(42)))
                .show_separator_line(true)
                .show_inside(ui, |ui| {
                    ui.visuals_mut().override_text_color = Some(egui::Color32::from_gray(210));
                    toggled_ssh_monitoring = show_ssh_status_bar_contents(ui, &status_data);
                });
        }
        if let Some(enabled) = toggled_ssh_monitoring {
            if let Err(err) = self.appearance.try_set_ssh_monitoring_enabled(enabled) {
                self.error = crate::tr_format!("msg.9f5f493870943b68", error = err);
            } else {
                sftp::workspace_set_monitoring_enabled(enabled);
                ctx.request_repaint();
            }
        }
        let line_id = Self::terminal_input_id(tab).with("line-editor");
        if focus_terminal && tab.compatibility.line_mode {
            ctx.memory_mut(|memory| memory.request_focus(line_id));
        }
        let submitted_line = tab.compatibility.line_editor_guarded(ui, !tab.ended, line_id);
        let default_font_size = tab
            .ssh_options()
            .and_then(|options| options.font_size)
            .map_or(self.appearance.font_size(), |size| {
                f32::from(size.clamp(12, 26))
            });
        let font_size = tab.font_zoom.unwrap_or(default_font_size);
        let font = if tab
            .ssh_options()
            .is_some_and(|options| options.bundled_font)
        {
            egui::FontId::monospace(font_size)
        } else {
            self.terminal_fonts.font(font_size)
        };
        let cell_width = ui.fonts(|f| f.glyph_width(&font, 'M'));
        let cell_height =
            ((ui.fonts(|fonts| fonts.row_height(&font)).ceil() + 2.0) * self.appearance.line_height_scale()).max(4.0);
        let available = ui.available_size().max(egui::Vec2::ZERO);
        let left_padding = terminal_paint::TERMINAL_LEFT_PADDING;
        let horizontal_padding = left_padding + 2.0;
        let cols = (((available.x - horizontal_padding).max(0.0) / cell_width) as u16).clamp(10, 400);
        let rows = (((available.y - 4.0).max(0.0) / cell_height) as u16).clamp(2, 200);
        
        if let Err(e) = tab.resize(rows, cols) {
            self.error = e.to_string();
        }
        let (rows, cols) = tab.actual_size();
        let search_scroll = tab.take_search_scroll_request();
        let input_revision = tab.input_revision();
        let input_scroll_id = egui::Id::new(("terminal-canvas-input-revision", tab.id));
        let input_changed = ctx.data_mut(|data| {
            let previous = data.get_temp::<u64>(input_scroll_id);
            data.insert_temp(input_scroll_id, input_revision);
            previous.is_some_and(|revision| revision != input_revision)
        });
        
        let canvas_output = egui::ScrollArea::both()
            .id_salt(("terminal-canvas", tab.id))
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .animated(false)
            .show_viewport(ui, |ui, viewport| {
        let canvas_size = egui::vec2(
            f32::from(cols) * cell_width + horizontal_padding,
            f32::from(rows) * cell_height + 4.0,
        ).max(viewport.size());
        let (_, area) = ui.allocate_space(canvas_size);
        let mut rect = area.shrink(2.0);
        rect.min.x = area.left() + left_padding;
        let visible_rect = rect.intersect(ui.clip_rect());
        let connect_screen_active = tab.show_ssh_connect_screen();
        let response = ui.interact(
            rect,
            Self::terminal_input_id(tab),
            if connect_screen_active {
                egui::Sense::hover()
            } else {
                egui::Sense::click_and_drag()
            },
        );
        if visible_rect.is_positive() {
            self.files.terminal_drop_zone(ui, visible_rect, tab.id);
        }
        if connect_screen_active || tab.is_cold() {
            if response.has_focus() {
                response.surrender_focus();
            }
        } else if response.clicked()
            || response.secondary_clicked()
            || (focus_terminal && !tab.compatibility.line_mode)
        {
            response.request_focus();
        }
        if response.has_focus() {
            ctx.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
        }
        let application_mouse = tab.mouse_reporting();
        let modifiers = ctx.input(|input| input.modifiers);
        let rectangular = modifiers.ctrl && modifiers.alt;
        let local_mouse = !application_mouse || modifiers.shift || rectangular;
        let mouse_view = terminal_mouse::View {
            rect,
            cell: egui::vec2(cell_width, cell_height),
            rows,
            cols,
            hovered: response.contains_pointer() && !rectangular,
        };
        if let Err(error) = tab.report_mouse(&ctx, mouse_view) {
            self.error = error.to_string();
        }
        if response.hovered() && !local_mouse {
            ctx.input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
        }
        let dragging = response.dragged_by(egui::PointerButton::Primary);
        if (response.contains_pointer() || dragging)
            && local_mouse
            && (dragging
                || canvas_size.y <= viewport.height()
                    && !(modifiers.shift && canvas_size.x > viewport.width()))
        {
            let scroll = ctx.input(|i| i.raw_scroll_delta.y);
            if scroll.abs() > 0.0 {
                tab.scroll(if scroll > 0.0 { 3 } else { -3 });
                ctx.input_mut(|input| input.smooth_scroll_delta.y = 0.0);
            }
        }
        let visible_abs_rows = tab.visible_abs_rows_for_viewport();
        let folded = tab.visible_block_headers_cached();
        let bidi_enabled = self.appearance.terminal_bidi()
            && !application_mouse
            && !tab.parser.screen().alternate_screen();
        if bidi_enabled {
            tab.ensure_bidi_cached(rows, cols);
        }
        let screen = tab.parser.screen();
        let bidi = if bidi_enabled {
            tab.bidi_cache
                .as_ref()
                .and_then(|(_, _, _, _, layout)| layout.as_ref())
        } else {
            None
        };
        let mut double_click_open_paste_bubble = false;
        if local_mouse && response.triple_clicked_by(egui::PointerButton::Primary) {
            if let Some(position) = response.interact_pointer_pos() {
                let row = (((position.y - rect.top()) / cell_height).max(0.0) as u16).min(rows - 1);
                let abs_row = terminal_selection::viewport_start(screen) + usize::from(row);
                tab.selection = terminal_selection::HistorySelection::line_at(screen, abs_row);
            }
        } else if local_mouse && response.double_clicked_by(egui::PointerButton::Primary) {
            let mode = self.appearance.terminal_double_click_mode();
            if mode == theme::TerminalDoubleClickMode::PasteBubble {
                tab.selection = None;
                double_click_open_paste_bubble = true;
            } else if let Some(position) = response.interact_pointer_pos() {
                let row = (((position.y - rect.top()) / cell_height).max(0.0) as u16).min(rows - 1);
                let visual_col =
                    (((position.x - rect.left()) / cell_width).max(0.0) as u16).min(cols - 1);
                let col = bidi.map_or(visual_col, |layout| layout.logical(row, visual_col));
                let abs_row = terminal_selection::viewport_start(screen) + usize::from(row);
                if let Some(word_sel) =
                    terminal_selection::HistorySelection::word_at(screen, abs_row, col)
                {
                    tab.selection = Some(word_sel);
                } else {
                    tab.selection = None;
                    double_click_open_paste_bubble = true;
                }
            }
        } else if local_mouse && response.clicked_by(egui::PointerButton::Primary) {
            tab.selection = None;
        }
        if local_mouse
            && (response.drag_started_by(egui::PointerButton::Primary)
                || response.dragged_by(egui::PointerButton::Primary))
        {
            response.request_focus();
            if let Some(position) = response.interact_pointer_pos() {
                let row = (((position.y - rect.top()) / cell_height).max(0.0) as u16).min(rows - 1);
                let visual_col =
                    (((position.x - rect.left()) / cell_width).max(0.0) as u16).min(cols - 1);
                let selection_is_rectangular =
                    if response.drag_started_by(egui::PointerButton::Primary) {
                        rectangular
                    } else {
                        tab.selection.is_some_and(|selection| selection.rectangular)
                    };
                let col = if selection_is_rectangular {
                    visual_col
                } else {
                    bidi.map_or(visual_col, |layout| layout.logical(row, visual_col))
                };
                if response.drag_started_by(egui::PointerButton::Primary) {
                    let cell = (row, col);
                    tab.selection = Some(terminal_selection::HistorySelection::new(
                        screen, cell, cell, rectangular,
                    ));
                } else if let Some(selection) = &mut tab.selection {
                    selection.end = (
                        terminal_selection::viewport_start(screen) + usize::from(row),
                        col,
                    );
                }
            }
        }
        let hovered_link = if local_mouse && !connect_screen_active {
            terminal_mouse::hover_link(&ctx, &mouse_view, screen, bidi)
        } else {
            None
        };
        let clicked_link = if local_mouse && !connect_screen_active {
            terminal_mouse::ctrl_clicked_link(
                &response,
                &mouse_view,
                screen,
                modifiers,
                bidi,
            )
        } else {
            None
        };
        let visible_selection = tab
            .selection
            .and_then(|selection| selection.visible(screen))
            .or_else(|| {
                tab.copy_mode
                    .as_ref()
                    .and_then(|cm| cm.to_history_selection(screen))
                    .and_then(|selection| selection.visible(screen))
            });
        let paint_clip = egui::Rect::from_min_max(
            egui::pos2(area.left(), rect.top()),
            rect.max,
        );
        let painter = ui.painter_at(paint_clip);
        let ssh_opts = tab.ssh_options().cloned();
        let show_prompt_error_markers = self.appearance.show_prompt_error_markers();
        let highlight_prompt_row = match tab.active_prompt_highlight() {
            Some((row, remaining)) => {
                ctx.request_repaint_after(remaining);
                Some(row)
            }
            None => None,
        };
        let visible_hl = tab.visible_search_highlights();
        let ghost_suffix_owned = tab.ghost_suffix().map(str::to_owned);
        let idle_for = tab.idle_duration();
        let copy_mode_cursor = tab.copy_mode_cursor();
        let smooth_cursor = self.appearance.smooth_cursor() && animate_motion;
        let wcag_min_contrast = self.appearance.wcag_min_contrast();
        let hl_enabled = tab.highlight_enabled();
        let inline_images = &tab.inline_images;
        let highlighter = &mut tab.highlighter;
        let mut row_hl = |row: u16, c: u16| highlighter.highlight_row(screen, row, c);
        let paint_hits = terminal_paint::draw_with_extras_and_folding(
            &painter,
            screen,
            rect,
            (rows, cols),
            egui::vec2(cell_width, cell_height),
            &font,
            visible_selection,
            self.appearance.terminal_highlight(),
            bidi,
            ssh_opts.as_ref(),
            hl_enabled.then_some(&mut row_hl),
            terminal_paint::PaintExtras {
                hovered_link: hovered_link.as_ref().map(|h| &h.link),
                hovered_row: hovered_link.as_ref().map(|h| h.row),
                show_prompt_error_markers,
                highlight_prompt_row,
                output_highlighting_enabled: Some(hl_enabled),
                ghost_suffix: ghost_suffix_owned.as_deref(),
                idle_for,
                smooth_cursor,
                wcag_min_contrast,
                line_height_scale: 1.0,
                search_highlights: &visible_hl,
                copy_mode_cursor,
                folded_headers: &folded,
                inline_images: Some(inline_images),
            },
            visible_abs_rows.as_deref(),
        );
        let clicked_fold_abs_row = if local_mouse
            && !connect_screen_active
            && response.clicked_by(egui::PointerButton::Primary)
        {
            response
                .interact_pointer_pos()
                .and_then(|pos| terminal_paint::hit_test_fold_target(&paint_hits, pos))
        } else {
            None
        };
        let ctx_fold_id = egui::Id::new(("terminal-ctx-fold-target", tab.id));
        if local_mouse && !connect_screen_active && response.secondary_clicked() {
            let fold_target = response.interact_pointer_pos().and_then(|pos| {
                if let Some(start_abs_row) = terminal_paint::hit_test_fold_target(&paint_hits, pos)
                {
                    return Some((
                        start_abs_row,
                        tab.block_fold_state().is_folded(start_abs_row),
                    ));
                }
                if !rect.contains(pos) {
                    return None;
                }
                let vis_row = (((pos.y - rect.top()) / cell_height).max(0.0) as u16)
                    .min(rows.saturating_sub(1));
                let abs_row = visible_abs_rows
                    .as_ref()
                    .and_then(|vis| vis.get(usize::from(vis_row)).copied())
                    .unwrap_or_else(|| {
                        screen.history_position().saturating_sub(screen.scrollback())
                            + usize::from(vis_row)
                    });
                let blocks = terminal_block_fold::extract_command_blocks_full(
                    screen,
                    tab.block_fold_state(),
                );
                terminal_block_fold::block_at_start_row(&blocks, abs_row)
                    .or_else(|| terminal_block_fold::block_containing_row(&blocks, abs_row))
                    .filter(|b| b.hidden_line_count() > 0)
                    .map(|b| (b.start_abs_row, tab.block_fold_state().is_folded(b.start_abs_row)))
            });
            ctx.data_mut(|data| {
                if let Some(target) = fold_target {
                    data.insert_temp(ctx_fold_id, target);
                } else {
                    data.remove::<(usize, bool)>(ctx_fold_id);
                }
            });
        }
        let context_fold_target: Option<(usize, bool)> =
            ctx.data(|data| data.get_temp(ctx_fold_id));
        if tab_is_prod {
            env_labels::paint_prod_top_stripe(&painter, visible_rect);
        }
        if let Some(cm) = tab.copy_mode.as_ref() {
            let mut badge = crate::i18n::text("msg.e5e39e019ac0d257").to_owned();
            match cm.visual {
                terminal_copy_mode::VisualKind::None => {}
                terminal_copy_mode::VisualKind::Char => {
                    badge.push_str(" · ");
                    badge.push_str(crate::i18n::text("msg.8d255c93ed520217"));
                }
                terminal_copy_mode::VisualKind::Line => {
                    badge.push_str(" · ");
                    badge.push_str(crate::i18n::text("msg.d5b8515829dc7c6b"));
                }
                terminal_copy_mode::VisualKind::Block => {
                    badge.push_str(" · ");
                    badge.push_str(crate::i18n::text("msg.fc52cf98ef551b2e"));
                }
            }
            if cm.is_search_input_active() || cm.search_query.is_some() {
                let query_text = cm.search_query.as_deref().unwrap_or("");
                badge.push_str(" · ");
                badge.push_str(&crate::tr_format!(
                    "msg.489ecb4198b8e766",
                    query = query_text
                ));
            }
            let badge_font = egui::FontId::proportional(12.0);
            let galley = ui.fonts(|f| f.layout_no_wrap(badge, badge_font, Color32::WHITE));
            let pill_size = galley.size() + egui::vec2(14.0, 6.0);
            let pill_pos = egui::pos2(
                visible_rect.left() + 6.0,
                (visible_rect.bottom() - pill_size.y - 6.0).max(visible_rect.top() + 4.0),
            );
            let pill_rect = egui::Rect::from_min_size(pill_pos, pill_size);
            painter.rect_filled(
                pill_rect,
                4.0,
                egui::Color32::from_rgba_unmultiplied(30, 88, 60, 232),
            );
            painter.rect_stroke(
                pill_rect,
                4.0,
                egui::Stroke::new(1.0_f32, self.appearance.accent()),
            );
            painter.galley(pill_rect.min + egui::vec2(7.0, 3.0), galley, Color32::WHITE);
        }
        if let Some(hovered) = &hovered_link {
            let preview_uri = self.streamer_mode.mask_display(&hovered.link.uri);
            terminal_paint::draw_link_preview(&painter, visible_rect, &font, &preview_uri);
        }
        if self.appearance.terminal_bell() && !self.appearance.reduced_motion() {
            if let Some(age) = tab.bell_age().filter(|age| age.as_millis() < 320) {
                let opacity = (1.0 - age.as_secs_f32() / 0.32).max(0.0);
                painter.rect_stroke(
                    rect.shrink(1.0),
                    4.0,
                    egui::Stroke::new(2.0_f32, self.appearance.accent().gamma_multiply(opacity)),
                );
            }
        }
        let (cursor_row, cursor_col) = screen.cursor_position();
        let cursor_col = cursor_col.min(cols - 1);
        let visual_cursor = bidi.map_or(cursor_col, |layout| layout.visual(cursor_row, cursor_col));
        let cursor_position = rect.min
            + egui::vec2(
                visual_cursor as f32 * cell_width,
                cursor_row.min(rows - 1) as f32 * cell_height,
            );
        let cursor_rect =
            egui::Rect::from_min_size(cursor_position, egui::vec2(cell_width, cell_height));
        let focused = response.has_focus() && ctx.input(|input| input.raw.focused);
        
        if let Some((first, _)) = search_scroll {
            let column = bidi.map_or(first.1, |layout| layout.visual(first.0, first.1));
            let position = rect.min + egui::vec2(
                f32::from(column) * cell_width,
                f32::from(first.0) * cell_height,
            );
            let target = egui::Rect::from_min_size(position, egui::vec2(cell_width, cell_height));
            
            ui.scroll_to_rect(target, Some(egui::Align::Center));
        } else if focused && (input_changed || tab.ime.is_composing()) {
            ui.scroll_to_rect(cursor_rect, None);
        }
        if !screen.hide_cursor() && !tab.ended && screen.scrollback() == 0 {
            terminal_paint::draw_cursor_with_options(
                &painter,
                cursor_rect,
                terminal_paint::CursorPaintOptions {
                    style: screen.cursor_style(),
                    ssh: tab.ssh_host().is_some(),
                    focused,
                    reduced_motion: self.appearance.reduced_motion(),
                    minimalist_mode: self.appearance.minimalist_mode(),
                    smooth_cursor,
                    layout_english: terminal_paint::is_english_keyboard_layout(&ctx, focused),
                    idle_for,
                    time: ctx.input(|input| input.time),
                    smooth_id: Some(egui::Id::new(("quasar-smooth-cursor", tab.id))),
                },
            );
        }
        if let Some(abs_row) = clicked_fold_abs_row {
            tab.toggle_fold_at_abs_row(abs_row);
        }
        if tab.completion_popup_open() && !tab.ended && !connect_screen_active {
            let items = tab.completion_display_items();
            if !items.is_empty() {
                let popup_pos = egui::pos2(
                    cursor_rect.left().clamp(visible_rect.left(), (visible_rect.right() - 220.0).max(visible_rect.left())),
                    (cursor_rect.bottom() + 2.0).min((visible_rect.bottom() - 160.0).max(visible_rect.top())),
                );
                let mut picked_completion_idx: Option<usize> = None;
                egui::Area::new(egui::Id::new(("terminal-completion-popup", tab.id)))
                    .order(egui::Order::Foreground)
                    .fixed_pos(popup_pos)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_min_width(180.0);
                            ui.set_max_width(360.0);
                            egui::ScrollArea::vertical()
                                .id_salt(("terminal-completion-scroll", tab.id))
                                .max_height(180.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    for (idx, (text, is_selected)) in items.iter().enumerate() {
                                        if ui
                                            .selectable_label(
                                                *is_selected,
                                                egui::RichText::new(text).monospace(),
                                            )
                                            .clicked()
                                        {
                                            picked_completion_idx = Some(idx);
                                        }
                                    }
                                });
                        });
                    });
                if let Some(chosen_idx) = picked_completion_idx {
                    let current = tab.completion_selected();
                    let delta = chosen_idx as isize - current as isize;
                    if delta != 0 {
                        tab.move_completion_selection(delta);
                    }
                    if let Some(accepted) = tab.accept_completion_selected() {
                        deferred_paste = Some(accepted);
                    } else {
                        tab.close_completion_popup();
                    }
                }
            }
        }
        if !tab.ended && !connect_screen_active && tab.ssh_host().is_none() && visible_rect.is_positive() {
            let pointer_in_term = ctx
                .input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()))
                .is_some_and(|p| visible_rect.contains(p));
            if pointer_in_term {
                let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
                    i.raw
                        .dropped_files
                        .iter()
                        .filter_map(|f| f.path.clone())
                        .collect()
                });
                if !dropped.is_empty() {
                    let style = Self::shell_path_style_for_tab(tab);
                    let escaped: Vec<String> = dropped
                        .iter()
                        .map(|p| terminal_intake::escape_path_for_shell(&p.to_string_lossy(), style))
                        .collect();
                    deferred_paste = Some(escaped.join(" "));
                }
            }
        }
        let ime_enabled = focused && !tab.ended && !tab.compatibility.line_mode;
        let mut events = tab.ime.events(&ctx, ime_enabled);
        if focused && (tab.ended || tab.compatibility.line_mode) {
            if tab.is_copy_mode() {
                events = ctx.input(|input| input.events.clone());
            } else {
                let has_selection = tab.selection.is_some();
                events = ctx.input(|input| input.events.iter().filter(|event| {
                    terminal_input::is_copy_key_event(event)
                        || matches!(event, egui::Event::Key { key, pressed: true, modifiers, .. }
                            if terminal_input::clipboard_shortcut(*key, *modifiers, has_selection)
                                == Some(terminal_input::Input::Copy)
                                || terminal_copy_mode::CopyModeState::is_toggle_shortcut(*key, *modifiers)
                                || tab.history_scroll_key(*key, *modifiers).is_some()
                                || terminal_input::prompt_jump_shortcut(*key, *modifiers).is_some())
                }).cloned().collect());
            }
        }
        if ime_enabled && visible_rect.is_positive() {
            let ime_size = cursor_rect.size().min(visible_rect.size());
            let ime_max = (visible_rect.max - ime_size).max(visible_rect.min);
            let ime_position = egui::pos2(
                cursor_rect.left().clamp(visible_rect.left(), ime_max.x),
                cursor_rect.top().clamp(visible_rect.top(), ime_max.y),
            );
            let ime_cursor_rect = egui::Rect::from_min_size(ime_position, ime_size);
            ctx.output_mut(|output| {
                output.ime = Some(egui::output::IMEOutput { rect: visible_rect, cursor_rect: ime_cursor_rect })
            });
            tab.ime.paint(
                &painter,
                visible_rect,
                ime_cursor_rect,
                font.clone(),
                self.appearance.accent(),
            );
        }
        let terminal_id = tab.id;
        if local_mouse
            && (response.drag_stopped_by(egui::PointerButton::Primary)
                || (response.double_clicked_by(egui::PointerButton::Primary)
                    && !double_click_open_paste_bubble)
                || response.triple_clicked_by(egui::PointerButton::Primary))
        {
            if let Some(text) = terminal_selection::copy_on_select_text(
                tab.selection,
                tab.parser.screen_mut(),
                bidi_enabled,
                self.appearance.copy_on_select(),
            ) {
                ui_widgets::copy_text_with_toast(&ctx, text);
            }
        }
        if let Some(clicked) = clicked_link {
            let policy = enterprise_policy::current();
            let decision = terminal_links::decide_detected(
                &clicked.link,
                tab.is_local_session(),
                policy.preset == enterprise_policy::Preset::Airgapped,
            );
            match decision {
                terminal_links::LinkAction::OpenExternal(uri) => {
                    if let Err(err) = open::that_detached(&uri) {
                        self.error = err.to_string();
                    }
                }
                other => {
                    self.pending_link_confirm =
                        Some((terminal_id, ctx.viewport_id(), clicked.link, other));
                }
            }
        }
        let mouse_paste_mode = self.appearance.mouse_paste_mode();
        if local_mouse && !tab.ended && response.middle_clicked() {
            if let Some(terminal_mouse::MouseClipboardAction::RequestPaste) =
                terminal_mouse::mouse_paste_action(
                    mouse_paste_mode,
                    egui::PointerButton::Middle,
                    tab.selection.is_some(),
                )
            {
                response.request_focus();
                requested_async_paste = true;
            }
        }
        let mut quick_menu_active = false;
        let is_ssh_tab = tab.ssh_options().is_some();
        let ssh_profile = tab.ssh_profile_for_navigation().cloned();
        let can_write_term = if is_ssh_tab {
            ssh_tab_ready_for_write(tab)
        } else {
            !tab.ended
        };
        let vault_unlocked = self.vault.is_unlocked();
        let vault_may_exist = self.vault.may_have_vault();
        let ctx_menu_open = ctx
            .data(|d| {
                d.get_temp::<SshContextMenuState>(egui::Id::new((
                    "ssh-terminal-context-menu",
                    terminal_id,
                )))
            })
            .is_some();
        let ctx_menu_active = local_mouse && (ctx_menu_open || response.secondary_clicked());
        let quick_menu_state = if is_ssh_tab {
            ctx.data(|d| {
                d.get_temp::<SshQuickMenuState>(egui::Id::new(("ssh-quick-menu", terminal_id)))
            })
        } else {
            None
        };
        let pure_shift_now =
            modifiers.shift && !modifiers.ctrl && !modifiers.alt && !modifiers.command;
        let pure_alt_now =
            modifiers.alt && !modifiers.ctrl && !modifiers.shift && !modifiers.command;
        let quick_menu_needs_passwords = is_ssh_tab
            && (quick_menu_state.as_ref().is_some_and(|s| {
                s.active == Some(SshQuickMenuKind::Passwords)
                    || s.shift_hold_since.is_some()
                    || s.shift_last_tap_at.is_some()
            }) || (focused && !connect_screen_active && pure_shift_now)
                || (focused && !connect_screen_active && modifiers.ctrl && modifiers.alt));
        let saved_passwords = if is_ssh_tab
            && vault_unlocked
            && (ctx_menu_active || quick_menu_needs_passwords)
        {
            ssh_profile
                .as_ref()
                .map(|profile| self.vault.ssh_terminal_passwords(profile))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let selection = if ctx_menu_active && tab.selection.is_some() {
            tab.selected_text(bidi_enabled)
        } else {
            None
        };
        let last_command_output = if ctx_menu_active {
            tab.last_command_output()
        } else {
            None
        };
        let can_reconnect = tab.reconnect_profile().is_some();
        let has_custom_zoom = tab
            .font_zoom
            .is_some_and(|size| (size - default_font_size).abs() > 0.01);
        let has_history_dir = tab.shell_directory().is_some();
        let mut term_action = if !local_mouse {
            None
        } else if mouse_paste_mode == paste_guard::MousePasteMode::RightClick
            && !modifiers.shift
            && response.secondary_clicked()
        {
            match terminal_mouse::mouse_paste_action(
                mouse_paste_mode,
                egui::PointerButton::Secondary,
                selection.is_some(),
            ) {
                Some(terminal_mouse::MouseClipboardAction::CopySelection) => {
                    Some(SshContextAction::Copy)
                }
                Some(terminal_mouse::MouseClipboardAction::RequestPaste) if can_write_term => {
                    Some(SshContextAction::Paste)
                }
                _ => None,
            }
        } else {
            show_ssh_terminal_context_menu_with_osc133(
                &ctx,
                terminal_id,
                &response,
                selection.as_deref(),
                can_write_term,
                is_ssh_tab && ssh_profile.is_some(),
                vault_unlocked,
                vault_may_exist,
                &saved_passwords,
                last_command_output.is_some(),
                is_ssh_tab && ai_can_accept_output && last_command_output.is_some(),
                context_fold_target,
                TerminalMenuCaps {
                    can_reconnect,
                    has_custom_zoom,
                    has_history_dir: is_ssh_tab && has_history_dir,
                },
            )
        };
        let explicit_quick_menu = match term_action {
            Some(SshContextAction::OpenCommandHistory) => {
                term_action = None;
                Some(SshQuickMenuKind::History)
            }
            _ => None,
        };
        if is_ssh_tab {
            let need_history = explicit_quick_menu.is_some()
                || quick_menu_state.as_ref().is_some_and(|s| {
                    s.active == Some(SshQuickMenuKind::History)
                        || s.alt_hold_since.is_some()
                        || s.alt_last_tap_at.is_some()
                })
                || (focused && !connect_screen_active && pure_alt_now)
                || (focused && !connect_screen_active && modifiers.alt && modifiers.shift);
            let history_entries: Vec<String> = if need_history {
                tab.shell_directory()
                    .map(|dir| dir.history().iter().take(50).cloned().collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let quick_result = show_ssh_quick_menu_with_options(
                &ctx,
                terminal_id,
                &response,
                focused && !connect_screen_active,
                visible_rect,
                cursor_rect,
                can_write_term,
                ssh_profile.is_some(),
                has_history_dir,
                vault_unlocked,
                vault_may_exist,
                &saved_passwords,
                &history_entries,
                self.appearance.accent(),
                self.appearance.ssh_quick_menus_enabled(),
                self.appearance.ssh_quick_menu_hold_ms(),
                explicit_quick_menu,
            );
            quick_menu_active = quick_result.active;
            if quick_result.return_focus {
                response.request_focus();
            }
            if term_action.is_none() {
                term_action = quick_result.password_action;
            }
            if let Some(command) = quick_result.history_command {
                if tab.ssh_authenticated() {
                    if tab.compatibility.line_mode
                        && !tab_is_prod
                        && !terminal_compat::line_needs_paste_guard(&command)
                    {
                        tab.compatibility.replace_input_line(command);
                    } else {
                        deferred_paste = Some(command);
                    }
                }
                response.request_focus();
            }
        }
        if let Some(action) = term_action {
            match action {
                SshContextAction::Copy => {
                    if let Some(text) = selection {
                        ui_widgets::copy_text_with_toast(&ctx, text);
                        tab.selection = None;
                    }
                }
                SshContextAction::Paste => {
                    response.request_focus();
                    requested_async_paste = true;
                }
                SshContextAction::PasteWithPreview => {
                    response.request_focus();
                    requested_async_paste_preview = true;
                }
                SshContextAction::OpenTerminalInputSettings => {
                    open_terminal_input_decisions = true;
                }
                SshContextAction::SelectAll => {
                    tab.select_all();
                }
                SshContextAction::Find => {
                    tab.open_search();
                }
                SshContextAction::ClearBuffer => {
                    tab.clear_history();
                }
                SshContextAction::ResetZoom => {
                    tab.font_zoom = None;
                    if let Some(profile) = ssh_profile.as_ref() {
                        self.ssh_view_zoom
                            .set(profile, ssh_view_zoom::View::Terminal, default_font_size);
                    }
                }
                SshContextAction::Reconnect => {
                    if let Some(profile) = tab.reconnect_profile() {
                        *reconnect = Some((terminal_id, profile));
                    }
                }
                SshContextAction::OpenCommandHistory => {}
                SshContextAction::ToggleFoldBlock(start_abs_row) => {
                    tab.toggle_fold_at_abs_row(start_abs_row);
                }
                SshContextAction::CopyLastCommandOutput => {
                    if let Some(output) = last_command_output {
                        ui_widgets::copy_text_with_toast(&ctx, output);
                    }
                }
                SshContextAction::SendLastOutputToAi => {
                    if let Some(output) = last_command_output {
                        send_output_to_ai = Some((terminal_id, output));
                    }
                }
                SshContextAction::UnlockVault => {
                    self.vault.open_unlock();
                }
                SshContextAction::CreatePassword(cursor_pos) => {
                    if let Some(profile) = ssh_profile {
                        self.ssh_password_create = Some(SshPasswordCreateDialog {
                            tab_id: terminal_id,
                            profile,
                            hint: String::new(),
                            password: zeroize::Zeroizing::new(String::new()),
                            focus_hint: true,
                            focus_password: false,
                            editing_key: None,
                            cursor_pos,
                            overwrite_confirm: None,
                        });
                    }
                }
                SshContextAction::EditPassword(key, hint, cursor_pos) => {
                    if let Some(profile) = ssh_profile {
                        self.ssh_password_create = Some(SshPasswordCreateDialog {
                            tab_id: terminal_id,
                            profile,
                            hint,
                            password: zeroize::Zeroizing::new(String::new()),
                            focus_hint: false,
                            focus_password: true,
                            editing_key: Some(key),
                            cursor_pos,
                            overwrite_confirm: None,
                        });
                    }
                }
                SshContextAction::InsertPassword(key, cursor_pos) => {
                    if can_write_term && self.vault.request_key(key.clone()) {
                        self.pending_ssh_password_insert = Some(PendingSshPasswordInsert {
                            tab_id: terminal_id,
                            key,
                            cursor_pos,
                            pending_enter: false,
                            created_at: std::time::Instant::now(),
                        });
                    }
                    if !connect_screen_active {
                        response.request_focus();
                    }
                }
                SshContextAction::DeletePassword(key, hint) => {
                    self.ssh_password_delete = Some(SshPasswordDeleteDialog { key, hint });
                }
                SshContextAction::DeployPublicKey => {
                    if let Some(profile) = ssh_profile {
                        deploy_key_for_ssh = Some(profile);
                    }
                }
            }
        }
        let bubble_state_id = egui::Id::new("terminal-paste-bubble-state");
        let mut opened_bubble_this_frame = false;
        if tab.ssh_host().is_some()
            && !tab.ended
            && !tab.compatibility.line_mode
            && double_click_open_paste_bubble
        {
            if let Some(pos) = response.interact_pointer_pos() {
                ctx.data_mut(|data| data.insert_temp(bubble_state_id, (terminal_id, pos)));
                opened_bubble_this_frame = true;
            }
        }
        let active_bubble: Option<(u64, egui::Pos2)> =
            ctx.data(|data| data.get_temp(bubble_state_id));
        if let Some((bubble_tab_id, bubble_pos)) = active_bubble {
            if bubble_tab_id != terminal_id {
                if !other_bubble_tab_live {
                    ctx.data_mut(|data| data.remove::<(u64, egui::Pos2)>(bubble_state_id));
                }
            } else if tab.ended || tab.compatibility.line_mode {
                ctx.data_mut(|data| data.remove::<(u64, egui::Pos2)>(bubble_state_id));
            } else {
                let screen = ctx.screen_rect();
                let label = crate::i18n::text("msg.051272a3fc9579ce");
                let font_id = egui::TextStyle::Button.resolve(&ctx.style());
                let galley = ctx.fonts(|fonts| {
                    fonts.layout_no_wrap(label.to_owned(), font_id, egui::Color32::WHITE)
                });
                let est_size = galley.size() + egui::vec2(28.0, 20.0);
                let pos = ui_widgets::cursor_toast_position(bubble_pos, est_size, screen);
                let mut pasted = false;
                let area_resp = egui::Area::new(egui::Id::new(("terminal-paste-bubble", terminal_id)))
                    .order(egui::Order::Foreground)
                    .fixed_pos(pos)
                    .show(&ctx, |ui| {
                        egui::Frame::popup(ui.style())
                            .inner_margin(6.0)
                            .show(ui, |ui| {
                                if ui.button(label).clicked() {
                                    pasted = true;
                                }
                            });
                    });
                if pasted {
                    response.request_focus();
                    requested_async_paste = true;
                    ctx.data_mut(|data| data.remove::<(u64, egui::Pos2)>(bubble_state_id));
                } else if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    ctx.data_mut(|data| data.remove::<(u64, egui::Pos2)>(bubble_state_id));
                } else if !opened_bubble_this_frame {
                    let clicked_outside = ctx.input(|i| {
                        i.pointer.any_pressed()
                            && i.pointer
                                .interact_pos()
                                .is_none_or(|p| !area_resp.response.rect.contains(p))
                    });
                    if clicked_outside {
                        ctx.data_mut(|data| data.remove::<(u64, egui::Pos2)>(bubble_state_id));
                    }
                }
            }
        }
        if tab.show_ssh_connect_screen() {
            if self.streamer_mode.enabled {
                let masked_lines: Vec<String> = tab
                    .ssh_connect_log()
                    .iter()
                    .map(|line| self.streamer_mode.mask_display(line))
                    .collect();
                paint_ssh_connect_screen(ui, rect, &font, &masked_lines, !tab.ended);
            } else {
                paint_ssh_connect_screen(ui, rect, &font, tab.ssh_connect_log(), !tab.ended);
            }
        }
        if tab.ended && !tab.show_ssh_connect_screen() {
            painter.text(
                rect.right_bottom(),
                egui::Align2::RIGHT_BOTTOM,
                crate::i18n::text("msg.f2fde0e2e526d4a3"),
                font,
                Color32::GRAY,
            );
        }
        
        if !tab.show_ssh_connect_screen() && ((focused && !quick_menu_active) || submitted_line.is_some()) {
            Some(TerminalInput {
                index: selected,
                focus_id: response.id,
                selection: events
                    .iter()
                    .any(terminal_input::is_copy_key_event)
                    .then(|| tab.selected_text(bidi_enabled))
                    .flatten(),
                events,
                submitted_line,
            })
        } else {
            None
        }
            });
        let target_tab_id = tab.id;
        
        if let Some((tab_id, output)) = send_output_to_ai {
            let _ = self.ai.append_filtered_output_to_draft(tab_id, &output);
        }
        if let Some(profile) = deploy_key_for_ssh {
            self.open_deploy_key_for_profile(&profile);
        }
        if let Some((tab_id, kind)) = requested_export {
            if let (Some(owner), Some(broker)) = (
                ui_dialogs::owner_identity(&ctx, ctx.viewport_id()),
                self.file_picker_broker.as_mut(),
            ) {
                broker.activate_owner(owner);
                let dir = std::env::current_dir().unwrap_or_default();
                let req = terminal_export::file_picker_request(kind, tab_id, ctx.viewport_id(), dir);
                if let Ok(ticket) = broker.client().submit(req, owner) {
                    self.terminal_export_picker = Some((ticket, tab_id, kind));
                }
            }
        }
        if let Some((tab_id, direction)) = requested_zmodem_pick {
            if let (Some(owner), Some(broker)) = (
                ui_dialogs::owner_identity(&ctx, ctx.viewport_id()),
                self.file_picker_broker.as_mut(),
            ) {
                broker.activate_owner(owner);
                let dir = std::env::current_dir().unwrap_or_default();
                let req = zmodem::file_picker_request(direction, tab_id, ctx.viewport_id(), dir);
                if let Ok(ticket) = broker.client().submit(req, owner) {
                    self.zmodem_picker = Some((ticket, tab_id, direction));
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.mark_zmodem_selecting_path();
                    }
                }
            }
        }
        if let Some(recorder) = finished_asciicast {
            self.finish_asciicast_recording(&ctx, recorder);
        }
        if open_terminal_input_decisions {
            self.open_remembered_decisions(
                &ctx,
                Some(remembered_decisions::DecisionTopic::MouseAndMenus),
            );
        }
        if let Some(tab_id) = open_snippets_for_tab {
            self.open_snippets_for_tab(&ctx, Some(tab_id));
        }
        if let Some(tab_id) = toggle_port_forwards_for_tab {
            let same_open = self.port_forwards_state.visible
                && self.port_forwards_state.bound_tab_id() == Some(tab_id);
            if same_open {
                self.port_forwards_state.close();
            } else {
                self.open_port_forwards_for_tab(&ctx, Some(tab_id));
            }
        }
        if let Some(tab_id) = toggle_host_tools_for_tab {
            let same_open = self.host_tools_state.is_open
                && self.host_tools_state.bound_tab_id() == Some(tab_id);
            if same_open {
                self.host_tools_state.close();
                self.host_tools_pending_req = None;
            } else {
                self.open_host_tools_for_tab(&ctx, Some(tab_id));
            }
        }
        if requested_async_paste_preview {
            let broadcast = !self.detached_tabs.contains(&target_tab_id)
                && self.broadcast
                && self.multiple_live_terminals();
            self.start_clipboard_intake_with_preview_for_tab(&ctx, target_tab_id, broadcast);
        } else if requested_async_paste {
            let broadcast = !self.detached_tabs.contains(&target_tab_id)
                && self.broadcast
                && self.multiple_live_terminals();
            self.start_clipboard_intake_for_tab(&ctx, target_tab_id, broadcast);
        }
        if let Some(text) = deferred_paste {
            self.request_terminal_paste_for(selected, text, false);
        }
        canvas_output.inner
    }

    fn start_clipboard_intake_for_tab(
        &mut self,
        ctx: &egui::Context,
        tab_id: u64,
        broadcast: bool,
    ) {
        let pending = terminal_intake::spawn_probe_clipboard_intake(Some(ctx.clone()));
        self.pending_clipboard_intake =
            Some((tab_id, ctx.viewport_id(), broadcast, false, pending));
    }

    fn start_clipboard_intake_with_preview_for_tab(
        &mut self,
        ctx: &egui::Context,
        tab_id: u64,
        broadcast: bool,
    ) {
        let pending = terminal_intake::spawn_probe_clipboard_intake(Some(ctx.clone()));
        self.pending_clipboard_intake =
            Some((tab_id, ctx.viewport_id(), broadcast, true, pending));
    }

    fn dispatch_copy_mode_events(
        tab: &mut Terminal,
        events: &[egui::Event],
    ) -> Option<String> {
        let mut yanked = None;
        let mut idx = 0;
        while idx < events.len() {
            match &events[idx] {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let paired_text = if !modifiers.ctrl && !modifiers.command && !modifiers.alt {
                        if let Some(egui::Event::Text(text)) = events.get(idx + 1) {
                            idx += 1;
                            Some(text.as_str())
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(terminal_copy_mode::CopyModeAction::YankAndExit(text)) =
                        tab.handle_copy_mode_key(*key, paired_text, *modifiers)
                    {
                        yanked = Some(text);
                    }
                }
                egui::Event::Text(text)
                    if tab
                        .copy_mode
                        .as_ref()
                        .is_some_and(terminal_copy_mode::CopyModeState::is_search_input_active) =>
                {
                    if let Some(terminal_copy_mode::CopyModeAction::YankAndExit(text)) = tab
                        .handle_copy_mode_key(
                            egui::Key::A,
                            Some(text.as_str()),
                            egui::Modifiers::NONE,
                        )
                    {
                        yanked = Some(text);
                    }
                }
                _ => {}
            }
            idx += 1;
        }
        yanked
    }

    fn save_command_history_async(&self) {
        let snapshot = self.command_history.clone();
        let err_tx = self.bg_save_error_tx.clone();
        std::thread::spawn(move || {
            if let Err(err) = snapshot.save() {
                let _ = err_tx.send(err.to_string());
            }
        });
    }

    fn dispatch_terminal_input(&mut self, ctx: &egui::Context, input: TerminalInput) {
        let TerminalInput {
            index,
            focus_id,
            events,
            selection,
            submitted_line,
        } = input;
        let is_detached = self
            .tabs
            .get(index)
            .is_some_and(|tab| self.detached_tabs.contains(&tab.id));
        if let Some(submission) = submitted_line {
            match submission {
                terminal_compat::LineSubmission::Direct(bytes) => {
                    self.send_to_terminal_index(index, |tab| {
                        tab.write(&bytes)?;
                        Ok(bytes.clone())
                    });
                }
                terminal_compat::LineSubmission::GuardedPaste(text) => {
                    let broadcast = !is_detached && self.broadcast && self.multiple_live_terminals();
                    self.request_terminal_paste_for(index, text, broadcast);
                }
            }
        }
        if ctx.memory(|memory| memory.has_focus(focus_id)) {
            let Some(tab_id) = self.tabs.get(index).map(|tab| tab.id) else {
                return;
            };
            if !is_detached {
                self.selected = index;
            }
            let copy_mode_active = self.tabs[index].is_copy_mode();
            let toggle_copy_mode_pressed = events.iter().any(|ev| {
                matches!(
                    ev,
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if terminal_copy_mode::CopyModeState::is_toggle_shortcut(*key, *modifiers)
                )
            });
            if copy_mode_active || toggle_copy_mode_pressed {
                if let Some(text) = Self::dispatch_copy_mode_events(&mut self.tabs[index], &events) {
                    ui_widgets::copy_text_with_toast(ctx, text);
                }
                return;
            }
            let paste_id = egui::Id::new(("terminal-explicit-paste", tab_id));
            let requested = ctx
                .data_mut(|data| data.get_temp::<f64>(paste_id))
                .is_some_and(|time| ctx.input(|i| i.time) - time < 2.);
            if events.iter().any(|e| matches!(e, egui::Event::Paste(_))) {
                ctx.data_mut(|data| data.remove::<f64>(paste_id));
            }
            let saved_hosts = self.saved_host_names();
            for event in terminal_input::events_with_explicit_paste(
                &events,
                ctx.input(|i| i.modifiers),
                requested,
            ) {
                match event {
                    terminal_input::Input::Bytes(bytes) => {
                        if (bytes == b"\r" || bytes == b"\n")
                            && self
                                .pending_ssh_password_insert
                                .as_ref()
                                .is_some_and(|p| p.tab_id == tab_id)
                        {
                            if let Some(pending) = &mut self.pending_ssh_password_insert {
                                pending.pending_enter = true;
                            }
                        } else {
                            if bytes == b"\r" || bytes == b"\n" {
                                let line = self.tabs[index].extract_current_input_line();
                                if self.tabs[index].record_completion_command(&line) {
                                    self.command_history.record(&line);
                                    self.save_command_history_async();
                                }
                            }
                            self.send_to_terminal_index(index, |tab| {
                                tab.write(&bytes)?;
                                Ok(bytes.clone())
                            });
                        }
                    }
                    terminal_input::Input::Key(key, modifiers) => {
                        match self.tabs[index].completion_handle_key(key, modifiers, &saved_hosts) {
                            terminal_completion::CompletionKeyAction::Consumed
                            | terminal_completion::CompletionKeyAction::OpenPopup => {
                                continue;
                            }
                            terminal_completion::CompletionKeyAction::AcceptWord(text)
                            | terminal_completion::CompletionKeyAction::AcceptFull(text)
                            | terminal_completion::CompletionKeyAction::AcceptCandidate(text) => {
                                let broadcast = !is_detached
                                    && self.broadcast
                                    && self.multiple_live_terminals();
                                self.request_terminal_paste_for(index, text, broadcast);
                                continue;
                            }
                            terminal_completion::CompletionKeyAction::PassThrough => {}
                        }
                        if key == egui::Key::Enter
                            && !modifiers.ctrl
                            && !modifiers.alt
                            && self
                                .pending_ssh_password_insert
                                .as_ref()
                                .is_some_and(|p| p.tab_id == tab_id)
                        {
                            if let Some(pending) = &mut self.pending_ssh_password_insert {
                                pending.pending_enter = true;
                            }
                            continue;
                        }
                        if let Some(shortcut) = terminal_input::clipboard_shortcut(
                            key,
                            modifiers,
                            selection.as_ref().is_some_and(|text| !text.is_empty()),
                        ) {
                            match shortcut {
                                terminal_input::Input::Copy => {
                                    if let Some(text) = selection.clone() {
                                        ui_widgets::copy_text_with_toast(ctx, text);
                                    }
                                    if key == egui::Key::C
                                        && (modifiers.ctrl || modifiers.command)
                                        && !modifiers.shift
                                        && !modifiers.alt
                                    {
                                        self.tabs[index].selection = None;
                                    }
                                }
                                terminal_input::Input::RequestPaste => {
                                    let broadcast = !is_detached
                                        && self.broadcast
                                        && self.multiple_live_terminals();
                                    self.start_clipboard_intake_for_tab(ctx, tab_id, broadcast);
                                }
                                _ => unreachable!(),
                            }
                            continue;
                        }
                        if key == egui::Key::C
                            && modifiers.ctrl
                            && !modifiers.alt
                            && !modifiers.shift
                        {
                            self.tabs[index].drop_flood_until_quiescent();
                        }
                        if let Some(jump) = terminal_input::prompt_jump_shortcut(key, modifiers) {
                            match jump {
                                terminal_input::PromptJump::Prev => {
                                    self.tabs[index].jump_prev_prompt();
                                }
                                terminal_input::PromptJump::Next => {
                                    self.tabs[index].jump_next_prompt();
                                }
                            }
                            continue;
                        }
                        if !modifiers.ctrl && !modifiers.alt {
                            if let Some(delta) = self.tabs[index].history_scroll_key(key, modifiers)
                            {
                                self.tabs[index].scroll(delta);
                                continue;
                            }
                        }
                        if matches!(key, egui::Key::Enter) {
                            let line = self.tabs[index].extract_current_input_line();
                            if self.tabs[index].record_completion_command(&line) {
                                self.command_history.record(&line);
                                self.save_command_history_async();
                            }
                            self.tabs[index].close_completion_popup();
                        }
                        self.send_to_terminal_index(index, |tab| {
                            let encoded = tab.encode_key(key, modifiers);
                            tab.write(&encoded)?;
                            Ok(encoded)
                        });
                    }
                    terminal_input::Input::Keypad(text) => {
                        if let Some(key) = terminal_keypad::Key::physical_event(&text) {
                            self.send_to_terminal_index(index, |tab| {
                                let encoded =
                                    key.bytes(tab.parser.screen().application_keypad());
                                tab.write(&encoded)?;
                                Ok(encoded)
                            });
                        }
                    }
                    terminal_input::Input::Paste(text) => {
                        let broadcast =
                            !is_detached && self.broadcast && self.multiple_live_terminals();
                        let preview_id =
                            egui::Id::new(("terminal-explicit-paste-preview", tab_id));
                        let now = ctx.input(|i| i.time);
                        let force_preview = ctx.data_mut(|data| {
                            let hit = data
                                .get_temp::<f64>(preview_id)
                                .is_some_and(|time| now - time < 2.);
                            data.remove::<f64>(preview_id);
                            hit
                        });
                        if force_preview {
                            self.request_terminal_paste_with_preview_for(index, text, broadcast);
                        } else {
                            self.request_terminal_paste_for(index, text, broadcast);
                        }
                    }
                    terminal_input::Input::Copy => {
                        if let Some(text) = &selection {
                            ui_widgets::copy_text_with_toast(ctx, text.clone());
                            let explicit_keep = events.iter().any(|ev| {
                                matches!(
                                    ev,
                                    egui::Event::Key {
                                        key,
                                        physical_key,
                                        pressed: true,
                                        modifiers,
                                        ..
                                    } if (modifiers.ctrl
                                        && modifiers.shift
                                        && (*key == egui::Key::C
                                            || *physical_key == Some(egui::Key::C)))
                                        || (modifiers.ctrl
                                            && !modifiers.shift
                                            && (*key == egui::Key::Insert
                                                || *physical_key == Some(egui::Key::Insert)))
                                )
                            });
                            if !explicit_keep {
                                self.tabs[index].selection = None;
                            }
                        }
                    }
                    terminal_input::Input::RequestPaste => {
                        let broadcast =
                            !is_detached && self.broadcast && self.multiple_live_terminals();
                        self.start_clipboard_intake_for_tab(ctx, tab_id, broadcast);
                    }
                }
            }
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        Color32::BLACK.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        input_inject::release_all();
        if !std::thread::panicking() {
            self.save_pinned_tabs_on_exit();
        }
        for id in self.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>() {
            self.close_terminal_tab_inner(id, true);
        }
        self.workspace_tabs.flush_pinned();
        if !std::thread::panicking() {
            if let Err(error) = self.root_window_state.save() {
                eprintln!("{error:#}");
            }
        }
        self.ssh_view_zoom.flush();
        terminal_directory::flush_history();
        self.peer_sync.take();
        self.network_proxy.flush_save_queue(&mut self.vault);
        self.vault
            .flush_and_lock(std::time::Duration::from_secs(3), true);
        self.file_picker_broker.take();
        self.rdp.disconnect_all();
        if !std::thread::panicking() {
            self.rdp.flush();
        }
        self.s3.disconnect();
        if self.approved_exit_generation.is_some() && !std::thread::panicking() {
            if !self.connection_error_log.finish_rdp() {
                eprintln!("RDP journal did not confirm clearing the exit checkpoint");
            }
        }
        network_shares::release_all_leases_with_timeout(std::time::Duration::from_secs(3));
        ui_widgets::flush_panel_preferences();
    }
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let presses = egui_winit::take_terminal_key_presses(input.viewport_id);
        if !input.focused {
            return;
        }
        if presses.is_empty() {
            self.ssh_font_zoom(ctx, input);
            return;
        }
        let detached_ids = &self.detached_tabs;
        let Some(tab) = self.tabs.iter().find(|tab| {
            let expected_vp = if detached_ids.contains(&tab.id) {
                ui_dialogs::Window::new_display("")
                    .id(egui::Id::new(("detached-terminal-window", tab.id)))
                    .viewport_id()
            } else {
                egui::ViewportId::ROOT
            };
            input.viewport_id == expected_vp
                && !tab.ended
                && !tab.compatibility.line_mode
                && !tab.ime.is_composing()
                && ctx.memory(|memory| memory.has_focus(Self::terminal_input_id(tab)))
        }) else {
            self.ssh_font_zoom(ctx, input);
            return;
        };
        let is_detached = self.detached_tabs.contains(&tab.id);
        if input.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::PointerButton { pressed: true, .. }
                    | egui::Event::Key {
                        key: egui::Key::Tab,
                        pressed: true,
                        ..
                    }
                    | egui::Event::Ime(_)
            )
        }) {
            return;
        }
        let application_keypad = tab.parser.screen().application_keypad();
        for press in presses.into_iter().rev() {
            if press.events.end > input.events.len() {
                continue;
            }
            let replacement = match press.key {
                egui_winit::TerminalKey::Keypad(numeric) if application_keypad => {
                    Some(egui::Event::Text(format!("\0{}", char::from(numeric))))
                }
                egui_winit::TerminalKey::GroupPaste { repeat }
                    if !is_detached && self.broadcast && self.multiple_live_terminals() =>
                {
                    (!repeat).then(|| egui::Event::Text("\0P".into()))
                }
                _ => continue,
            };
            input.events.splice(press.events, replacement);
        }
        self.ssh_font_zoom(ctx, input);
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.update_ui(ctx);
    }
}

impl App {
    fn collect_vnc_prod_barriers(
        vnc_entries: &[(u64, String, bool, String)],
        env_registry: &env_labels::Registry,
    ) -> (Vec<String>, Vec<(macros::Target, String)>) {
        let mut headers = Vec::new();
        let mut macro_targets = Vec::new();
        for (id, title, is_live, env) in vnc_entries {
            if *is_live && env_registry.is_prod(env) {
                headers.push(format!("[PROD] {title}"));
                macro_targets.push((macros::Target::Vnc(*id), title.clone()));
            }
        }
        (headers, macro_targets)
    }

    fn live_prod_session_headers(&self) -> Vec<String> {
        let env_registry = self.appearance.env_registry().clone();
        let mut headers = Vec::new();
        for tab in &self.tabs {
            if !tab.ended && !tab.is_cold() && self.tab_is_prod(tab) {
                if let Some(profile) = tab.ssh_profile_for_navigation() {
                    headers.push(format!("[PROD] {}@{}", profile.user, profile.host));
                } else {
                    headers.push(format!("[PROD] {}", tab.tab_title()));
                }
            }
        }
        for (_, title, disconnected, env) in self.rdp.tab_entries() {
            if !disconnected && env_registry.is_prod(&env) {
                headers.push(format!("[PROD] {title}"));
            }
        }
        let (vnc_headers, _) =
            Self::collect_vnc_prod_barriers(&self.vnc.live_entries(), &env_registry);
        headers.extend(vnc_headers);
        headers
    }

    fn collect_prod_macro_targets(&self) -> Vec<(macros::Target, String)> {
        let env_registry = self.appearance.env_registry().clone();
        let mut prod_macro_targets = Vec::new();
        for tab in &self.tabs {
            if !tab.ended && !tab.is_cold() && self.tab_is_prod(tab) {
                let label = if let Some(profile) = tab.ssh_profile_for_navigation() {
                    format!("{}@{}", profile.user, profile.host)
                } else {
                    tab.tab_title().into_owned()
                };
                prod_macro_targets.push((macros::Target::Terminal(tab.id), label));
            }
        }
        for (id, title, disconnected, env) in self.rdp.tab_entries() {
            if !disconnected && env_registry.is_prod(&env) {
                prod_macro_targets.push((macros::Target::Rdp(id), title));
            }
        }
        let (_, vnc_targets) =
            Self::collect_vnc_prod_barriers(&self.vnc.live_entries(), &env_registry);
        prod_macro_targets.extend(vnc_targets);
        prod_macro_targets
    }

    fn is_busy_activity(&self) -> bool {
        self.macros.target().is_some()
            || self.files.has_active_transfer()
            || self
                .tabs
                .iter()
                .any(|t| t.ssh_host().is_some() && !t.ended && !t.ssh_authenticated())
            || self
                .rdp
                .has_live_visible_session(self.active_rdp_tab, &self.detached_rdp_tabs)
    }

    fn build_ssh_transport_context(
        &mut self,
        profiles: &[Session],
    ) -> run_on_hosts::TransportContext {
        let mut transport = run_on_hosts::TransportContext {
            agent_socket: self.ssh_agent.socket().map(std::path::Path::to_path_buf),
            ..Default::default()
        };
        if !self.vault.is_unlocked() {
            return transport;
        }
        let populate_hop = |hop: &Session,
                                vault: &mut vault::Manager,
                                saved_sessions: &[Session],
                                transport: &mut run_on_hosts::TransportContext| {
            let hop_key = vault::profile_key(hop);
            let matched_saved = saved_sessions
                .iter()
                .find(|s| vault::profile_key(s) == hop_key);
            if let Some(cert_id) = hop
                .vault_certificate
                .as_deref()
                .or_else(|| matched_saved.and_then(|s| s.vault_certificate.as_deref()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Some(cert) = vault.ssh_certificate(cert_id) {
                    transport.certificates.insert(
                        cert_id.to_owned(),
                        zeroize::Zeroizing::new(cert.to_owned()),
                    );
                }
            }
            if let Some(cid) = hop
                .credential_id
                .as_deref()
                .or_else(|| matched_saved.and_then(|s| s.credential_id.as_deref()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Ok(Some(creds)) = vault.resolve_named_credential_now(cid, &hop.host, true) {
                    if !creds.password.is_empty() {
                        transport.hop_passwords.insert(
                            hop_key.clone(),
                            zeroize::Zeroizing::new(creds.password.clone()),
                        );
                    }
                    if !creds.passphrase.is_empty() {
                        transport.hop_passphrases.insert(
                            hop_key.clone(),
                            zeroize::Zeroizing::new(creds.passphrase.clone()),
                        );
                    }
                }
            }
            if let Some(creds) = vault.resolve_key_now(&hop_key) {
                if !creds.password.is_empty() && !transport.hop_passwords.contains_key(&hop_key) {
                    transport.hop_passwords.insert(
                        hop_key.clone(),
                        zeroize::Zeroizing::new(creds.password.clone()),
                    );
                }
                if !creds.passphrase.is_empty() && !transport.hop_passphrases.contains_key(&hop_key)
                {
                    transport.hop_passphrases.insert(
                        hop_key,
                        zeroize::Zeroizing::new(creds.passphrase.clone()),
                    );
                }
            }
        };
        for profile in profiles {
            if let Some(cert_id) = profile
                .vault_certificate
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Some(cert) = self.vault.ssh_certificate(cert_id) {
                    transport.certificates.insert(
                        cert_id.to_owned(),
                        zeroize::Zeroizing::new(cert.to_owned()),
                    );
                }
            }
            if let Some(cid) = profile
                .credential_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let nkey = vault::named_credential_key(cid);
                if let Ok(Some(creds)) =
                    self.vault
                        .resolve_named_credential_now(cid, &profile.host, true)
                {
                    if !creds.gateway_password.is_empty() {
                        transport.proxy_passwords.insert(
                            nkey,
                            zeroize::Zeroizing::new(creds.gateway_password.clone()),
                        );
                    }
                }
            }
            let pkey = vault::profile_key(profile);
            let mut profile_gateway_pw = None;
            if let Some(creds) = self.vault.resolve_key_now(&pkey) {
                if !creds.gateway_password.is_empty() {
                    let gw_pw = zeroize::Zeroizing::new(creds.gateway_password.clone());
                    profile_gateway_pw = Some(gw_pw.clone());
                    transport.proxy_passwords.insert(pkey, gw_pw);
                }
            }
            if let Some(proxy) = &profile.file_proxy {
                if proxy.kind.is_ssh() {
                    if let Ok(gateway) = proxy.gateway() {
                        let gw_key = vault::profile_key(&gateway);
                        populate_hop(&gateway, &mut self.vault, &self.sessions, &mut transport);
                        if !transport.hop_passwords.contains_key(&gw_key) {
                            if let Some(gw_pw) = profile_gateway_pw {
                                transport.hop_passwords.insert(gw_key, gw_pw);
                            }
                        }
                    }
                } else {
                    let endpoint_key = format!(
                        "proxy:{}@{}:{}",
                        proxy.username.trim(),
                        proxy.host.trim(),
                        proxy.port
                    );
                    if let Some(creds) = self.vault.resolve_key_now(&endpoint_key) {
                        if !creds.password.is_empty() {
                            transport.proxy_passwords.insert(
                                endpoint_key,
                                zeroize::Zeroizing::new(creds.password.clone()),
                            );
                        }
                    }
                }
            }
            if let Ok(hops) = sftp::jump::parse_for_target(&profile.jump, profile) {
                for hop in &hops {
                    populate_hop(hop, &mut self.vault, &self.sessions, &mut transport);
                }
            }
        }
        transport
    }

    fn handle_markdown_action(
        &mut self,
        ctx: &egui::Context,
        action: document_reader::MarkdownAction,
    ) {
        match action {
            document_reader::MarkdownAction::CopyCode(code) => {
                ui_widgets::copy_text_with_toast(ctx, code);
            }
            document_reader::MarkdownAction::InsertCode(code) => {
                let target = (!self.rdp_tab_active()
                    && self.selected < self.tabs.len()
                    && !self.tabs[self.selected].ended)
                    .then_some(self.selected)
                    .or_else(|| self.tabs.iter().position(|t| !t.ended));
                if let Some(idx) = target {
                    self.request_terminal_paste_for(idx, code, false);
                }
            }
            document_reader::MarkdownAction::LinkClicked {
                url,
                label,
                decision: _,
            } => {
                let airgapped =
                    enterprise_policy::current().preset == enterprise_policy::Preset::Airgapped;
                let vis = (!label.is_empty()).then_some(label.as_str());
                let evaluated = terminal_links::decide(&url, vis, true, airgapped);
                match evaluated {
                    terminal_links::LinkAction::OpenExternal(uri) => {
                        if let Err(err) = open::that_detached(&uri) {
                            self.error = err.to_string();
                        }
                    }
                    other => {
                        let tab_id = self
                            .tabs
                            .get(self.selected)
                            .map(|t| t.id)
                            .unwrap_or(0);
                        let detected = terminal_links::DetectedLink {
                            start_col: 0,
                            end_col: 0,
                            uri: url,
                            visible_text: (!label.is_empty()).then_some(label),
                            is_osc8: false,
                            link_id: None,
                        };
                        self.pending_link_confirm =
                            Some((tab_id, ctx.viewport_id(), detected, other));
                    }
                }
            }
        }
    }

    fn poll_async_background_tasks(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.command_history_load_rx {
            match rx.try_recv() {
                Ok(history) => {
                    self.command_history = history;
                    for tab in &mut self.tabs {
                        tab.set_command_history(self.command_history.clone());
                    }
                    self.command_history_load_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.command_history_load_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.wsl_distros_rx {
            match rx.try_recv() {
                Ok(distros) => {
                    self.wsl_distros = distros;
                    for tab in &mut self.tabs {
                        tab.set_wsl_distros(self.wsl_distros.clone());
                    }
                    self.wsl_distros_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.wsl_distros_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let trigger_poll = self.output_triggers_manager.poll(Some(ctx));
        if trigger_poll.store_changed {
            self.sync_output_triggers_to_tabs();
        }
        self.poll_diagnostic_export(ctx);
        self.poll_asciicast_io(ctx);
        if let Some((tab_id, vp, broadcast, force_preview, mut pending)) =
            self.pending_clipboard_intake.take()
        {
            if let Some(result) = pending.try_take() {
                let target_idx = self.tabs.iter().position(|t| t.id == tab_id && !t.ended);
                match result {
                    Some(terminal_intake::ClipboardIntake::PngImage(png_bytes)) => {
                        if let Some(idx) = target_idx {
                            let is_ssh = self.tabs[idx].ssh_host().is_some();
                            if is_ssh
                                && self.tabs[idx]
                                    .send_intake_upload("clipboard.png".to_owned(), png_bytes.clone())
                            {
                            } else {
                                let intake_dir = storage::path("intake").unwrap_or_else(|_| {
                                    std::env::temp_dir().join("quasar-intake")
                                });
                                let rx = terminal_intake::spawn_save_png_exclusive(
                                    intake_dir,
                                    "clipboard".to_owned(),
                                    png_bytes,
                                    Some(ctx.clone()),
                                );
                                self.pending_local_png_saves.push((tab_id, broadcast, rx));
                            }
                        }
                    }
                    Some(terminal_intake::ClipboardIntake::FilePaths(paths)) => {
                        if let Some(idx) = target_idx {
                            if !paths.is_empty() {
                                let style = Self::shell_path_style_for_tab(&self.tabs[idx]);
                                let escaped: Vec<String> = paths
                                    .iter()
                                    .map(|p| {
                                        terminal_intake::escape_path_for_shell(
                                            &p.to_string_lossy(),
                                            style,
                                        )
                                    })
                                    .collect();
                                if force_preview {
                                    self.request_terminal_paste_with_preview_for(
                                        idx,
                                        escaped.join(" "),
                                        broadcast,
                                    );
                                } else {
                                    self.request_terminal_paste_for(
                                        idx,
                                        escaped.join(" "),
                                        broadcast,
                                    );
                                }
                            }
                        }
                    }
                    None => {
                        if target_idx.is_some() {
                            let now_time = ctx.input(|i| i.time);
                            ctx.data_mut(|data| {
                                data.insert_temp(
                                    egui::Id::new(("terminal-explicit-paste", tab_id)),
                                    now_time,
                                );
                                if force_preview {
                                    data.insert_temp(
                                        egui::Id::new(("terminal-explicit-paste-preview", tab_id)),
                                        now_time,
                                    );
                                }
                            });
                            ctx.send_viewport_cmd_to(vp, egui::ViewportCommand::RequestPaste);
                            ctx.request_repaint_of(vp);
                        }
                    }
                }
            } else {
                self.pending_clipboard_intake =
                    Some((tab_id, vp, broadcast, force_preview, pending));
            }
        }
        let mut completed_png_saves = Vec::new();
        self.pending_local_png_saves.retain(|(tab_id, broadcast, rx)| {
            match rx.try_recv() {
                Ok(res) => {
                    completed_png_saves.push((*tab_id, *broadcast, res));
                    false
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => true,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
            }
        });
        for (tab_id, broadcast, res) in completed_png_saves {
            match res {
                Ok(path) => {
                    if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id && !t.ended) {
                        let style = Self::shell_path_style_for_tab(&self.tabs[idx]);
                        let escaped =
                            terminal_intake::escape_path_for_shell(&path.to_string_lossy(), style);
                        self.request_terminal_paste_for(idx, escaped, broadcast);
                    }
                }
                Err(err) => self.error = format!("{err:#}"),
            }
        }
        if let Some(rx) = &self.terminal_export_rx {
            match rx.try_recv() {
                Ok(Ok(_)) => {
                    self.terminal_export_rx = None;
                    ui_widgets::success_notification(ctx, "msg.6b4a5ee8aafac29a");
                }
                Ok(Err(err)) => {
                    self.terminal_export_rx = None;
                    self.error = err;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.terminal_export_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.incident_report_rx {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    self.incident_report_rx = None;
                    self.editor.open_path(path);
                    self.editor_pending_markdown_preview =
                        Some(std::time::Instant::now() + std::time::Duration::from_millis(160));
                }
                Ok(Err(err)) => {
                    self.incident_report_rx = None;
                    self.error = format!("{err:#}");
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.incident_report_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.evicted_inline_image_ids.is_empty() {
            let ids = std::mem::take(&mut self.evicted_inline_image_ids);
            terminal_paint::remove_inline_image_textures(ctx, &ids);
        }
        while let Ok(err) = self.bg_save_error_rx.try_recv() {
            self.error = err.clone();
            self.message_log.push(err);
        }
        let appearance_hl = self.appearance.terminal_highlight();
        if appearance_hl != self.last_appearance_highlight {
            self.last_appearance_highlight = appearance_hl;
            self.highlight_config.enabled = appearance_hl;
            for tab in &mut self.tabs {
                tab.set_highlight_config(self.highlight_config.clone());
            }
            let cfg_to_save = self.highlight_config.clone();
            let err_tx = self.bg_save_error_tx.clone();
            let ctx_wake = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("highlight-config-save".into())
                .spawn(move || {
                    if let Err(err) = cfg_to_save.save() {
                        let _ = err_tx.send(err.to_string());
                        ctx_wake.request_repaint();
                    }
                });
        }
        self.files
            .set_verify_transfer_checksum(self.appearance.verify_sftp_checksum());
        terminal::sync_shell_proxy_export(self.appearance.shell_proxy_export());
    }

    fn update_ui(&mut self, ctx: &egui::Context) {
        egui_winit::set_rdp_keyboard_capture(ctx, None);
        egui_winit::set_remote_clipboard_capture(ctx, false);
        if ctx.viewport_id() == egui::ViewportId::ROOT && self.root_window_fit.settle(ctx) {
            ctx.input(|input| {
                self.root_window_state.observe(
                    input.viewport(), input.screen_rect().size(), input.pixels_per_point(),
                );
            });
        }
        self.closing_terminal_logs.retain_mut(|log| {
            let Some(error) = log.poll_closed() else {
                return true;
            };
            if !error.is_empty() {
                self.message_log.push(error);
            }
            false
        });
        let ssh_endpoints: Vec<(String, u16)> =
            if enterprise_policy::current().allow_ping {
                let mut seen: std::collections::HashSet<(String, u16)> =
                    std::collections::HashSet::new();
                for tab in &self.tabs {
                    if let Some(profile) = tab.ssh_profile_for_navigation() {
                        if profile.jump.trim().is_empty() && profile.file_proxy.is_none() {
                            seen.insert((profile.host.clone(), profile.port));
                        }
                    }
                }
                if self.sessions_visible && !cfg!(test) {
                    for profile in &self.sessions {
                        if profile.jump.trim().is_empty() && profile.file_proxy.is_none() {
                            seen.insert((profile.host.clone(), profile.port));
                        }
                    }
                    for endpoint in self.rdp.reachability_endpoints() {
                        seen.insert(endpoint);
                    }
                }
                seen.into_iter().collect()
            } else {
                Vec::new()
            };
        self.ssh_reachability
            .set_mode(self.appearance.reachability_mode());
        self.ssh_reachability.watch_endpoints(&ssh_endpoints);
        let mut prepared = Vec::new();
        self.ssh_preflights
            .retain(|(name, endpoint, job)| match job.try_recv() {
                Ok(result) => {
                    prepared.push((name.clone(), endpoint.clone(), result));
                    false
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => true,
                Err(_) => false,
            });
        for (name, endpoint, result) in prepared {
            match result {
                Ok(profile) => match self.ssh_terminal(profile) {
                    Ok(terminal) => self.push_terminal(terminal),
                    Err(error) => self.error = format!("{error:#}"),
                },
                Err(error) => {
                    self.error = format!("{error:#}");
                    self.connection_error_log.record(
                        connection_error_log::Protocol::Ssh,
                        &name,
                        &endpoint,
                        &self.error,
                    );
                }
            }
        }
        if !self.ssh_preflights.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(20));
        }
        let mut group_choices: std::collections::BTreeSet<String> = self
            .sessions
            .iter()
            .map(|s| s.group.trim().to_owned())
            .collect();
        group_choices.extend(self.other_saved_entries().into_iter().map(|s| s.group));
        group_choices.remove("");
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("saved-connection-group-choices"),
                group_choices.into_iter().collect::<Vec<_>>(),
            )
        });
        let _window_completion = ui_dialogs::frame_completion(ctx);
        let mut hide_to_tray = std::mem::take(&mut self.hide_to_tray_pending);
        let generation = ui_dialogs::application_exit_generation(ctx);
        if self.approved_exit_generation != Some(generation) {
            self.approved_exit_generation = None;
        }
        if ctx.viewport_id() == egui::ViewportId::ROOT
            && ctx.input(|input| input.viewport().close_requested())
            && self.approved_exit_generation != Some(generation)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.input_mut(|input| {
                if let Some(viewport) = input.raw.viewports.get_mut(&egui::ViewportId::ROOT) {
                    viewport
                        .events
                        .retain(|event| *event != egui::ViewportEvent::Close);
                }
            });
            if !self.confirm_application_exit
                && !ui_dialogs::modal_blocks_viewport(ctx, egui::ViewportId::ROOT)
            {
                self.remember_application_close = false;
                let has_live_prod = !self.live_prod_session_headers().is_empty();
                match self.close_preference {
                    Some(ClosePreference::Tray)
                        if self.tray.is_some()
                            && tray::supports_hide_to_tray()
                            && !ui_dialogs::modal_is_open(ctx) =>
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }
                    Some(ClosePreference::Exit) if !has_live_prod => {
                        self.approved_exit_generation = Some(generation);
                        ui_dialogs::request_application_close(ctx);
                    }
                    _ => self.confirm_application_exit = true,
                }
            }
        }
        ui_dialogs::begin_frame(ctx);
        if !self.multiple_live_terminals() {
            self.broadcast = false;
            self.broadcast_include_prod = false;
        }
        if !self.broadcast {
            self.broadcast_include_prod = false;
        }
        if !self.confirm_application_exit
            && !ui_dialogs::modal_is_open(ctx)
            && !self.screensaver.is_active()
        {
            if ui_dialogs::take_tool_command_palette_shortcut(ctx) {
                self.command_palette.open(ctx);
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Visible(true),
                );
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Minimized(false),
                );
                ctx.send_viewport_cmd_to(
                    egui::ViewportId::ROOT,
                    egui::ViewportCommand::Focus,
                );
            } else if !self.rdp_keyboard_active(ctx) {
                let term_kb = self.terminal_keyboard_active(ctx);
                let text_edit_focused = ctx
                    .memory(|m| m.focused())
                    .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
                if command_palette::take_shortcut_with_capture(ctx, term_kb) {
                    self.command_palette.open(ctx);
                } else if !self.command_palette.is_open() {
                    if ctx.input_mut(|i| {
                        consume_key_exact(
                            i,
                            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                            egui::Key::T,
                        )
                    }) {
                        if !self.closed_tabs.is_empty() {
                            self.reopen_closed_tab();
                        }
                    } else if ctx.input_mut(|i| {
                        consume_key_exact(
                            i,
                            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                            egui::Key::W,
                        ) || consume_key_exact(i, egui::Modifiers::CTRL, egui::Key::F4)
                    }) {
                        self.close_active_attached_tab();
                    } else if ctx.input_mut(|i| {
                        consume_key_exact(
                            i,
                            egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                            egui::Key::Tab,
                        ) || consume_key_exact(i, egui::Modifiers::CTRL, egui::Key::PageUp)
                    }) {
                        self.cycle_attached_tab(-1);
                    } else if ctx.input_mut(|i| {
                        consume_key_exact(i, egui::Modifiers::CTRL, egui::Key::Tab)
                            || consume_key_exact(i, egui::Modifiers::CTRL, egui::Key::PageDown)
                    }) {
                        self.cycle_attached_tab(1);
                    } else if !term_kb
                        && !text_edit_focused
                        && ctx.input_mut(|i| {
                            consume_key_exact(i, egui::Modifiers::COMMAND, egui::Key::T)
                        })
                    {
                        self.open(None);
                    } else if !term_kb
                        && !text_edit_focused
                        && ctx.input_mut(|i| {
                            consume_key_exact(i, egui::Modifiers::COMMAND, egui::Key::W)
                        })
                    {
                        self.close_active_attached_tab();
                    } else if !term_kb
                        && ctx.input_mut(|i| {
                            consume_key_exact(i, egui::Modifiers::NONE, egui::Key::F11)
                        })
                    {
                        let (maximized, fullscreen) = ctx.input(|input| {
                            let viewport = input.viewport();
                            (
                                viewport.maximized == Some(true),
                                viewport.fullscreen == Some(true),
                            )
                        });
                        let cmd = if crate::root_window::is_gnome() {
                            egui::ViewportCommand::Maximized(!maximized)
                        } else {
                            egui::ViewportCommand::Fullscreen(!fullscreen)
                        };
                        ctx.send_viewport_cmd(cmd);
                    }
                }
            }
        }
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        if self.app_update.poll_with_minimalist(
            ctx,
            self.tabs.iter().any(|tab| !tab.ended)
                || self.rdp.live_count() > 0
                || self.vnc.live_count() > 0
                || self.files.has_active_connection()
                || self.network_shares.has_active_connection()
                || self.s3.has_active_connection()
                || !self.ssh_preflights.is_empty()
                || !self.saved_launch_queue.is_empty(),
            self.appearance.minimalist_mode(),
        ) {
            hide_to_tray = false;
            self.confirm_application_exit = false;
            self.approved_exit_generation = Some(ui_dialogs::application_exit_generation(ctx));
            ui_dialogs::request_application_close(ctx);
        }
        if self.confirm_application_exit {
            let prod_headers = self.live_prod_session_headers();
            let mut open = true;
            let mut decision = None;
            let mut cancel = false;
            let has_tray = self.tray.is_some() && tray::supports_hide_to_tray();
            ui_dialogs::Window::new("msg.631e5fffb9f18e7a")
                .id(egui::Id::new("application-exit-confirmation"))
                .default_width(360.)
                .modal_min_width(360.)
                .open(&mut open)
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    if !prod_headers.is_empty() {
                        ui.ctx().input_mut(|input| {
                            input.events.retain(|event| {
                                !matches!(
                                    event,
                                    egui::Event::Key {
                                        key: egui::Key::Enter,
                                        ..
                                    }
                                )
                            });
                        });
                        egui::Frame::none()
                            .fill(Color32::from_rgb(86, 18, 18))
                            .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
                            .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                            .rounding(4.0)
                            .show(ui, |ui| {
                                for header in &prod_headers {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(header)
                                                .strong()
                                                .color(Color32::from_rgb(255, 220, 220)),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                        ui.add_space(6.0);
                    }
                    if has_tray {
                        ui.label(crate::i18n::text("msg.4b48e0702598876c"));
                        let mut open_decisions = false;
                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(
                                &mut self.remember_application_close,
                                crate::i18n::text("msg.c4e9854c527bf651"),
                            );
                            if ui.link(crate::i18n::text("msg.c3ff7ea0c2dacc89")).clicked() {
                                open_decisions = true;
                            }
                        });
                        if open_decisions {
                            cancel = true;
                            self.open_remembered_decisions(
                                ctx,
                                Some(remembered_decisions::DecisionTopic::AppClose),
                            );
                        }
                        ui_widgets::dialog_actions(ui, |ui| {
                            cancel = ui
                                .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                                .clicked();
                            if ui_widgets::primary_action(
                                ui,
                                crate::i18n::text("msg.42e5d3ea2e63f365"),
                            )
                            .clicked()
                            {
                                decision = Some(ClosePreference::Exit);
                            }
                            if ui
                                .button(crate::i18n::text("msg.61c58a9ff4770f81"))
                                .clicked()
                            {
                                decision = Some(ClosePreference::Tray);
                            }
                        });
                    } else {
                        ui.label(crate::i18n::text("msg.302835f1dede3274"));
                        let (cancelled, exit) = ui_widgets::application_exit_actions(ui);
                        cancel = cancelled;
                        decision = exit.then_some(ClosePreference::Exit);
                    }
                    if prod_headers.is_empty()
                        && !self.remember_application_close
                        && !cancel
                        && decision.is_none()
                        && ui_widgets::modal_enter_pressed(ui)
                    {
                        decision = Some(ClosePreference::Exit);
                    }
                });
            if !open || cancel {
                self.confirm_application_exit = false;
                self.remember_application_close = false;
                self.approved_exit_generation = None;
                ui_dialogs::cancel_application_close(ctx);
            } else if let Some(choice) = decision {
                let mut save_failed = false;
                if self.remember_application_close {
                    match self
                        .close_preference_snapshot
                        .save("application-close.json", &Some(choice))
                    {
                        Ok(()) => {
                            self.close_preference = Some(choice);
                            if choice == ClosePreference::Tray {
                                self.decision_undo_banner = Some(
                                    remembered_decisions::DecisionUndoBanner::new(
                                        remembered_decisions::UndoKind::AppClose,
                                    ),
                                );
                            }
                        }
                        Err(error) => {
                            let _ = self
                                .close_preference_snapshot
                                .replace_with_backup("application-close.json", &Some(choice))
                                .map(|_| self.close_preference = Some(choice))
                                .map_err(|backup_err| {
                                    save_failed = true;
                                    self.error = format!("{error:#}; {backup_err:#}");
                                    self.message_log.push(self.error.clone());
                                });
                        }
                    }
                }
                if save_failed {
                    self.approved_exit_generation = None;
                    ui_dialogs::cancel_application_close(ctx);
                } else {
                    self.confirm_application_exit = false;
                    self.remember_application_close = false;
                    match choice {
                        ClosePreference::Tray => {
                            self.approved_exit_generation = None;
                            ui_dialogs::cancel_application_close(ctx);
                            self.hide_to_tray_pending = true;
                            ctx.request_repaint();
                        }
                        ClosePreference::Exit => {
                            self.approved_exit_generation =
                                Some(ui_dialogs::application_exit_generation(ctx));
                            ui_dialogs::request_application_close(ctx);
                        }
                    }
                }
            }
        }
        if let Some(result) = self.winrm.show(ctx) {
            match result {
                Ok(terminal) => self.push_terminal(terminal),
                Err(error) => self.error = format!("{error:#}"),
            }
        }
        while let Some(err) = crate::i18n::take_error() {
            self.message_log.push(err);
        }
        self.update_terminal_keyboard_capture(ctx);
        if !self.rdp_tab_active() {
            egui_winit::set_rdp_keyboard_capture(ctx, None);
            egui_winit::set_remote_clipboard_capture(
                ctx,
                self.files.wants_clipboard_paste_capture(ctx),
            );
        }
        let terminal_keyboard_active = self.terminal_keyboard_active(ctx);
        let has_live_prod_for_tray = !self.live_prod_session_headers().is_empty();
        let mut tray_dead = false;
        let mut tray_focus_tab_id: Option<u64> = None;
        let mut tray_new_local_terminal = false;
        if let Some(tray) = &mut self.tray {
            for action in tray.poll_actions(ui_dialogs::modal_is_open(ctx)) {
                match action {
                    tray::TrayAction::Show => {
                        hide_to_tray = false;
                        self.hide_to_tray_pending = false;
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
                    }
                    tray::TrayAction::Hide => {
                        if tray::supports_hide_to_tray() && !ui_dialogs::modal_is_open(ctx) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        }
                    }
                    tray::TrayAction::NewLocalTerminal => {
                        hide_to_tray = false;
                        self.hide_to_tray_pending = false;
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
                        tray_new_local_terminal = true;
                    }
                    tray::TrayAction::FocusTab(tab_id) => {
                        hide_to_tray = false;
                        self.hide_to_tray_pending = false;
                        tray_focus_tab_id = Some(tab_id);
                    }
                    tray::TrayAction::Exit => {
                        if !ui_dialogs::modal_is_open(ctx) {
                            if has_live_prod_for_tray {
                                self.remember_application_close = false;
                                self.confirm_application_exit = true;
                            } else {
                                self.approved_exit_generation =
                                    Some(ui_dialogs::application_exit_generation(ctx));
                                ui_dialogs::request_application_close(ctx);
                            }
                        }
                    }
                }
            }
            if !tray.is_alive() {
                tray_dead = true;
            }
        }
        if tray_new_local_terminal {
            self.open(None);
        }
        if let Some(tab_id) = tray_focus_tab_id {
            self.focus_terminal_tab_by_id(ctx, tab_id);
        }
        if tray_dead {
            self.tray = None;
            hide_to_tray = false;
            self.hide_to_tray_pending = false;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
        }
        self.x11_settings.poll();
        self.poll_runtime_ctl(ctx);
        self.poll_network_watch(ctx);
        self.poll_async_background_tasks(ctx);
        self.sync_multi_split_and_zoom(ctx);
        self.tunnels.poll(self.ssh_agent.socket());
        if !self.x11_settings.starting() {
            while let Some(profile) = self.x11_pending_profiles.pop_front() {
                self.open(Some(profile));
            }
        }
        let actions = self
            .instance_mailbox
            .as_mut()
            .map(instance::Mailbox::poll)
            .unwrap_or_default();
        if !actions.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
            for action in actions {
                self.run_startup_action(ctx, action);
            }
        }
        self.handle_peer_events(ctx);
        let mut quiet_close = Vec::new();
        let mut reboot_retries: Vec<(u64, Session, Option<std::time::Instant>, u32)> = Vec::new();
        let mut resolved_connect_methods: Vec<(Session, ssh_options::ConnectMethod)> = Vec::new();
        let mut ssh_fallbacks: Vec<(
            u64,
            Session,
            ssh_options::ConnectMethod,
            bool,
            Vec<ssh_options::ConnectMethod>,
            Vec<String>,
            Option<String>,
        )> = Vec::new();
        let now = std::time::Instant::now();
        for cancelled_tab_id in self.files.take_auth_cancelled_tabs() {
            self.auto_reconnect_pending.remove(&cancelled_tab_id);
            self.auto_reconnect_seen_ended.insert(cancelled_tab_id);
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == cancelled_tab_id) {
                tab.mark_ssh_auth_cancelled();
                tab.reboot_reconnecting = false;
                tab.reboot_next_attempt = None;
                tab.ssh_fallback_exhausted = true;
            }
        }
        self.ssh_explorer_visible.retain(|id, _| self.tabs.iter().any(|tab| tab.id == *id));
        let global_logging = self.appearance.global_session_logging();
        let global_lock_on_log_fail = global_logging.lock_input_on_log_failure;
        let drain_budget = terminal::DrainBudget::for_renderer(
            self.appearance.graphics_mode() == theme::GraphicsMode::Software,
        );
        let minimalist_mode = self.appearance.minimalist_mode();
        let completion_mode = self.appearance.completion_mode();
        let inline_graphics_enabled = self.appearance.inline_graphics_enabled();
        let env_registry = self.appearance.env_registry().clone();
        let saved_hosts = if completion_mode != terminal_completion::CompletionMode::Off {
            self.saved_host_names()
        } else {
            Vec::new()
        };
        let root_focused = ctx.input(|i| i.raw.focused);
        let mut trigger_notifications: Vec<(u64, String, String)> = Vec::new();
        let mut trigger_commands: Vec<(u64, String)> = Vec::new();
        let mut trigger_blocked_logs: Vec<String> = Vec::new();
        let mut activity_notifications: Vec<(u64, terminal_activity::SafeNotification)> = Vec::new();
        let mut activity_check_deadline: Option<std::time::Duration> = None;
        let mut shell_proxy_warnings: Vec<String> = Vec::new();
        let mut intake_upload_pastes: Vec<(u64, std::result::Result<String, String>)> = Vec::new();
        let mut host_tools_results: Vec<(u64, u64, std::result::Result<String, String>)> =
            Vec::new();
        let mut sync_pause_deadline: Option<std::time::Duration> = None;
        let mut any_tab_polled_unpaused = false;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            let was_authenticated = tab.ssh_authenticated();
            let tab_is_prod = env_registry.is_prod(tab.environment());
            tab.set_prod_environment(tab_is_prod);
            tab.configure_global_logging(global_logging.clone());
            let profile_lock = tab
                .ssh_profile_for_navigation()
                .is_some_and(|p| p.logging.lock_input_on_log_failure)
                || matches!(
                    tab.workspace_tab(),
                    Some(workspace_tabs::Tab::Port(p)) if p.logging.lock_input_on_log_failure
                );
            tab.log
                .set_lock_input_on_failure(global_lock_on_log_fail || profile_lock);
            tab.set_answerback(self.appearance.terminal_answerback());
            tab.set_command_history_depth(50);
            tab.set_completion_mode(completion_mode);
            tab.set_inline_graphics_enabled(inline_graphics_enabled);
            tab.sync_inline_image_policy(minimalist_mode);
            let poll = tab.poll_with_budget_outcome(drain_budget);
            if let Some(warn) = tab.take_shell_proxy_warning() {
                shell_proxy_warnings.push(warn);
            }
            let evicted = tab.take_evicted_inline_image_ids();
            if !evicted.is_empty() {
                self.evicted_inline_image_ids.extend(evicted);
            }
            for upload_res in tab.take_intake_upload_results() {
                intake_upload_pastes.push((tab.id, upload_res));
            }
            for (req_id, res) in tab.take_host_tools_results() {
                host_tools_results.push((tab.id, req_id, res));
            }
            if completion_mode != terminal_completion::CompletionMode::Off
                && !tab.ended
                && !tab.is_cold()
            {
                tab.refresh_completion_from_screen(ctx, &saved_hosts);
            }
            if tab.sync_output_repaint_paused() {
                let rem = tab
                    .sync_output_remaining_deadline(now)
                    .unwrap_or(std::time::Duration::from_millis(16));
                sync_pause_deadline =
                    Some(sync_pause_deadline.map_or(rem, |prev| prev.min(rem)));
            } else if poll.budget_exhausted {
                any_tab_polled_unpaused = true;
            }
            let is_detached = self.detached_tabs.contains(&tab.id);
            let is_visible = (idx == self.selected && self.active_rdp_tab.is_none())
                || is_detached
                || self
                    .split_tabs
                    .is_some_and(|pair| pair.contains(&tab.id))
                || self
                    .multi_split
                    .as_ref()
                    .is_some_and(|ms| ms.tab_ids.contains(&tab.id));
            let is_focused_active = if is_detached {
                let vp_id = ui_dialogs::Window::new_display("")
                    .id(egui::Id::new(("detached-terminal-window", tab.id)))
                    .viewport_id();
                ctx.input(|i| {
                    i.raw
                        .viewports
                        .get(&vp_id)
                        .and_then(|vp| vp.focused)
                        .unwrap_or(false)
                })
            } else {
                root_focused && idx == self.selected && self.active_rdp_tab.is_none()
            };
            if is_focused_active {
                tab.mark_activity_seen();
                self.tab_trigger_highlights.remove(&tab.id);
            }
            if let Some(activity) = tab.poll_activity(now) {
                if !is_focused_active {
                    let masked_title = self.streamer_mode.mask_display(&tab.tab_title());
                    if let Some(payload) =
                        terminal_activity::build_safe_notification_payload(&masked_title, activity)
                    {
                        activity_notifications.push((tab.id, payload));
                    }
                }
            }
            if let Some(rem) = tab.time_until_needs_input_check(now) {
                activity_check_deadline =
                    Some(activity_check_deadline.map_or(rem, |prev| prev.min(rem)));
            }
            tab.maybe_compact_hidden_scrollback(!is_visible, now);
            for outcome in tab.take_trigger_outcomes() {
                match outcome {
                    output_triggers::TriggerOutcome::Notify { title, message, .. } => {
                        let safe_title = terminal_activity::sanitize_tab_title(
                            &self.streamer_mode.mask_display(&title),
                        );
                        let safe_body = terminal_activity::sanitize_tab_title(
                            &self.streamer_mode.mask_display(&message),
                        );
                        trigger_notifications.push((tab.id, safe_title, safe_body));
                    }
                    output_triggers::TriggerOutcome::HighlightTab { color_rgb, .. } => {
                        self.tab_trigger_highlights.insert(tab.id, color_rgb);
                        tab.reconnected_attention = true;
                    }
                    output_triggers::TriggerOutcome::RunCommand { command, .. } => {
                        if tab_is_prod {
                            trigger_blocked_logs
                                .push(crate::i18n::text("msg.34b7dc33ce6a195e").to_owned());
                        } else if !tab.ended {
                            trigger_commands.push((tab.id, command));
                        }
                    }
                    output_triggers::TriggerOutcome::BlockedProdAutoExec { .. } => {
                        trigger_blocked_logs
                            .push(crate::i18n::text("msg.34b7dc33ce6a195e").to_owned());
                    }
                }
            }
            if let Some(method) = tab.take_resolved_connect_method() {
                if let Some(origin) = tab
                    .ssh_fallback_origin_profile
                    .clone()
                    .or_else(|| tab.ssh_profile_for_navigation().cloned())
                {
                    resolved_connect_methods.push((origin, method));
                }
            }
            if !was_authenticated && tab.ssh_authenticated() {
                tab.reconnect_breaker.record_connected(now);
                self.auto_reconnect_seen_ended.remove(&tab.id);
                if let Some(profile) = tab.ssh_profile_for_navigation() {
                    if !self.monitoring_lease_tabs.contains_key(&tab.id) {
                        let _ = self.monitoring_leases.acquire(
                            &profile.host,
                            profile.port,
                            &profile.user,
                        );
                        self.monitoring_lease_tabs.insert(
                            tab.id,
                            (profile.host.clone(), profile.port, profile.user.clone()),
                        );
                    }
                }
                if let Some(restore) = self.post_reconnect_restore.remove(&tab.id) {
                    let current_descs: Vec<ssh_reconnect::ForwardDescriptor> = tab
                        .active_port_forwards()
                        .into_iter()
                        .map(|r| ssh_reconnect::ForwardDescriptor {
                            id: r.id,
                            active: true,
                            manually_stopped: false,
                        })
                        .collect();
                    let ids_to_restore = restore.snapshot.forwards_to_restore(&current_descs);
                    for rule in restore.forwards {
                        if ids_to_restore.contains(&rule.id) {
                            let _ = tab.send_forward_command(
                                ssh_port_forward::ForwardCommand::Add(rule),
                            );
                        }
                    }
                    let now_hms = chrono::Local::now().format("%H:%M:%S").to_string();
                    let banner = crate::tr_format!("msg.8d1264b0d5152380", time = now_hms);
                    let marker = ssh_reconnect::format_reconnect_scrollback_marker(&banner, &[]);
                    tab.parser.process(&marker);
                    let cmds = ssh_reconnect::build_post_reconnect_commands_with_registry(
                        &restore.snapshot,
                        tab.environment(),
                        Some(&env_registry),
                        None,
                    );
                    for cmd in cmds {
                        let _ = tab.write(cmd.as_bytes());
                    }
                }
                if tab.ssh_active_method.is_openssh() {
                    if let Some(origin) = tab
                        .ssh_fallback_origin_profile
                        .clone()
                        .or_else(|| tab.ssh_profile_for_navigation().cloned())
                    {
                        if origin.can_auto_fallback_to_openssh()
                            || origin.options.connect_method.is_openssh()
                        {
                            let method = tab.ssh_active_method;
                            tab.update_ssh_profile_connect_method(method);
                            resolved_connect_methods.push((origin, method));
                        }
                    }
                }
                if tab.has_ssh_explorer() {
                    self.ssh_explorer_visible.entry(tab.id).or_insert(true);
                }
                if idx == self.selected && self.active_rdp_tab.is_none() {
                    self.pending_ssh_focus = Some(tab.id);
                }
                if tab.awaiting_reboot_restore {
                    tab.awaiting_reboot_restore = false;
                    tab.reboot_reconnecting = false;
                    tab.reboot_next_attempt = None;
                    if idx != self.selected || self.active_rdp_tab.is_some() {
                        tab.reconnected_attention = true;
                    }
                }
            }
            if let Some(last_err) = tab.take_openssh_fallback() {
                if tab.awaiting_reboot_restore || tab.reboot_reconnecting {
                    tab.mark_ssh_connect_failed(last_err);
                    continue;
                }
                let next = tab
                    .ssh_fallback_origin_profile
                    .clone()
                    .or_else(|| tab.ssh_profile_for_navigation().cloned())
                    .filter(Session::can_auto_fallback_to_openssh)
                    .and_then(|origin| {
                        let uplinks = ssh_connect::discover_uplink_state();
                        let loopback = ssh_connect::is_loopback_host(&origin.host);
                        let method = ssh_connect::plan_openssh_methods(
                            origin.options.connect_method,
                            !uplinks.uplinks.is_empty(),
                            loopback,
                        )
                        .into_iter()
                        .find(|candidate| !tab.ssh_fallback_tried_openssh.contains(candidate))?;
                        Some((origin, method))
                    });
                tab.ssh_fallback_exhausted = true;
                if let Some((origin, method)) = next {
                    ssh_fallbacks.push((
                        tab.id,
                        origin,
                        method,
                        true,
                        tab.ssh_fallback_tried_openssh.clone(),
                        tab.ssh_connect_log().to_vec(),
                        Some(last_err),
                    ));
                } else {
                    tab.mark_ssh_connect_failed(last_err);
                }
            }
            if tab.ended
                && !tab.ssh_ever_authenticated()
                && !tab.exit_pending()
                && tab.ssh_active_method.is_openssh()
                && !tab.ssh_fallback_exhausted
            {
                tab.ssh_fallback_exhausted = true;
                let is_transport = tab.ssh_last_raw_error.as_deref().map_or(
                    !tab.has_visible_output() && tab.ssh_exit_code() == Some(255),
                    ssh_connect::is_openssh_transport_failure,
                );
                if is_transport {
                    if let Some(origin) = tab
                        .ssh_fallback_origin_profile
                        .clone()
                        .or_else(|| tab.ssh_profile_for_navigation().cloned())
                        .filter(Session::can_auto_fallback_to_openssh)
                    {
                        let uplinks = ssh_connect::discover_uplink_state();
                        let loopback = ssh_connect::is_loopback_host(&origin.host);
                        let next_method = ssh_connect::plan_openssh_methods(
                            origin.options.connect_method,
                            !uplinks.uplinks.is_empty(),
                            loopback,
                        )
                        .into_iter()
                        .find(|candidate| !tab.ssh_fallback_tried_openssh.contains(candidate))
                        .or_else(|| {
                            (!tab.ssh_fallback_tried_builtin)
                                .then_some(ssh_options::ConnectMethod::Auto)
                        });
                        if let Some(next_method) = next_method {
                            let fallback_err = tab.ssh_last_raw_error.clone();
                            tab.error.clear();
                            ssh_fallbacks.push((
                                tab.id,
                                origin,
                                next_method,
                                tab.ssh_fallback_tried_builtin,
                                tab.ssh_fallback_tried_openssh.clone(),
                                tab.ssh_connect_log().to_vec(),
                                fallback_err,
                            ));
                        }
                    }
                }
            }
            if tab.ended
                && !tab.is_cold()
                && !tab.exit_pending()
                && !tab.reboot_reconnecting
                && tab.ssh_ever_authenticated()
                && !tab.ssh_auth_cancelled()
                && !self.auto_reconnect_seen_ended.contains(&tab.id)
            {
                if let Some(profile) = tab
                    .ssh_profile_for_navigation()
                    .cloned()
                    .filter(|p| p.offer_reconnect)
                {
                    self.auto_reconnect_seen_ended.insert(tab.id);
                    if !tab.reconnect_breaker.is_open() {
                        if let Some(delay) = tab.reconnect_breaker.on_disconnect(now) {
                            let saved_forwards = tab.active_port_forwards();
                            let descriptors: Vec<ssh_reconnect::ForwardDescriptor> = saved_forwards
                                .iter()
                                .map(|r| ssh_reconnect::ForwardDescriptor {
                                    id: r.id.clone(),
                                    active: true,
                                    manually_stopped: false,
                                })
                                .collect();
                            let remote_cwd = tab
                                .shell_directory()
                                .and_then(|dir| dir.path().map(str::to_owned));
                            let snapshot = ssh_reconnect::GraceSnapshot::capture(
                                remote_cwd.clone(),
                                &descriptors,
                                remote_cwd,
                                false,
                            );
                            self.auto_reconnect_pending.insert(
                                tab.id,
                                PendingAutoReconnect {
                                    profile,
                                    snapshot,
                                    saved_forwards,
                                    next_attempt_at: now + delay,
                                },
                            );
                        }
                    }
                }
            }
            if tab.ended && tab.reboot_reconnecting {
                if let Some(next_at) = tab.reboot_next_attempt {
                    if now >= next_at {
                        if tab.schedule_next_reboot_attempt() {
                            if let Some(profile) = tab.ssh_profile_for_navigation().cloned() {
                                reboot_retries.push((
                                    tab.id,
                                    profile,
                                    tab.reboot_deadline,
                                    tab.reboot_attempts,
                                ));
                            }
                        }
                    } else {
                        ctx.request_repaint_after(
                            next_at
                                .saturating_duration_since(now)
                                .min(std::time::Duration::from_secs(1)),
                        );
                    }
                }
            }
            tab.poll_paste(ctx);
            if tab.take_audible_bell() && self.appearance.terminal_bell_sound() {
                self.terminal_bell.play();
            }
            let quiet = tab.take_quiet_close();
            if quiet {
                quiet_close.push(tab.id);
            }
            let defer_openssh_error = !tab.ended
                && !tab.ssh_authenticated()
                && tab.ssh_active_method.is_openssh()
                && !tab.ssh_fallback_exhausted;
            if !tab.error.is_empty() && !defer_openssh_error {
                let error = std::mem::take(&mut tab.error);
                if !(quiet || tab.exit_pending()) {
                    if let Some(workspace_tabs::Tab::Ssh(profile)) = tab.workspace_tab() {
                        if !tab.ssh_authenticated() {
                            if let Some(cred_id) = profile
                                .credential_id
                                .as_deref()
                                .map(str::trim)
                                .filter(|id| !id.is_empty())
                            {
                                let auth_rejected = tab
                                    .ssh_last_raw_error
                                    .as_deref()
                                    .is_some_and(is_raw_ssh_auth_failure)
                                    || is_localized_ssh_auth_failure(&error);
                                if auth_rejected {
                                    self.vault.mark_rejected(cred_id);
                                }
                            }
                        }
                        self.connection_error_log.record(
                            connection_error_log::Protocol::Ssh,
                            &profile.name,
                            &terminal_directory::format_host_port(&profile.host, profile.port),
                            &error,
                        );
                    }
                    self.error = format!("{}: {}", tab.title, error);
                }
            }
        }
        if any_tab_polled_unpaused {
            ctx.request_repaint();
        }
        if let Some(rem) = sync_pause_deadline {
            ctx.request_repaint_after(rem);
        }
        if let Some(rem) = activity_check_deadline {
            ctx.request_repaint_after(rem);
        }
        if !self.evicted_inline_image_ids.is_empty() {
            let ids = std::mem::take(&mut self.evicted_inline_image_ids);
            terminal_paint::remove_inline_image_textures(ctx, &ids);
        }
        for warn in shell_proxy_warnings {
            self.record_diagnostic_message(warn);
        }
        for msg in trigger_blocked_logs {
            self.record_diagnostic_message(msg);
        }
        for (tab_id, cmd) in trigger_commands {
            let mut failed_label: Option<String> = None;
            if let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|t| t.id == tab_id && !t.ended && !env_registry.is_prod(t.environment()))
            {
                let mut line = cmd;
                if !line.ends_with('\n') && !line.ends_with('\r') {
                    line.push('\n');
                }
                if tab.write(line.as_bytes()).is_err() {
                    failed_label = Some(tab.tab_title().into_owned());
                }
            } else {
                failed_label = Some(format!("#{tab_id}"));
            }
            if let Some(label) = failed_label {
                let msg = crate::tr_format!("msg.998785a5ad7bfdf4", id = label);
                self.record_diagnostic_message(msg.clone());
                self.error = msg;
            }
        }
        for (tab_id, title, body) in trigger_notifications {
            self.record_diagnostic_message(format!("{title}: {body}"));
            if let Some(tray) = &mut self.tray {
                let _ = tray.notify_tab(tab_id, &title, &body, 0);
            }
        }
        for (tab_id, payload) in activity_notifications {
            if let Some(tray) = &mut self.tray {
                let _ = tray.notify_tab(
                    tab_id,
                    &payload.title,
                    &payload.body,
                    payload.severity.as_u8(),
                );
            }
        }
        for (tab_id, upload_res) in intake_upload_pastes {
            match upload_res {
                Ok(remote_path) => {
                    if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id && !t.ended) {
                        let escaped = terminal_intake::escape_path_for_shell(
                            &remote_path,
                            terminal_intake::ShellPathStyle::Posix,
                        );
                        self.request_terminal_paste_for(idx, escaped, false);
                    }
                }
                Err(err) => {
                    self.error = err;
                }
            }
        }
        for (tab_id, req_id, res) in host_tools_results {
            if let Some((pending_id, pending_tab_id, pending_gen, kind)) =
                self.host_tools_pending_req.take()
            {
                if pending_id == req_id
                    && pending_tab_id == tab_id
                    && self.host_tools_state.accepts_response(tab_id, pending_gen)
                {
                    self.host_tools_state.active_request_id = None;
                    match res {
                        Ok(stdout) => match kind {
                            HostToolsRequestKind::DetectManager => {
                                self.host_tools_state.service_manager =
                                    host_tools::detect_service_manager(&stdout);
                                let cmd = host_tools::command_for_tab(
                                    host_tools::HostToolTab::Services,
                                    self.host_tools_state.service_manager,
                                );
                                if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
                                    self.dispatch_host_tools_exec(
                                        idx,
                                        cmd,
                                        HostToolsRequestKind::Tab(
                                            host_tools::HostToolTab::Services,
                                        ),
                                    );
                                }
                            }
                            HostToolsRequestKind::Tab(host_tools::HostToolTab::ListeningPorts) => {
                                self.host_tools_state.ports =
                                    host_tools::parse_ss_listening_ports(&stdout);
                                self.host_tools_state.error.clear();
                            }
                            HostToolsRequestKind::Tab(host_tools::HostToolTab::Services) => {
                                self.host_tools_state.services = host_tools::parse_services(
                                    self.host_tools_state.service_manager,
                                    &stdout,
                                );
                                self.host_tools_state.error.clear();
                            }
                            HostToolsRequestKind::Tab(host_tools::HostToolTab::Containers) => {
                                let mut rows = host_tools::parse_containers(
                                    host_tools::ContainerRuntime::Docker,
                                    &stdout,
                                );
                                if rows.is_empty() {
                                    rows = host_tools::parse_containers(
                                        host_tools::ContainerRuntime::Podman,
                                        &stdout,
                                    );
                                }
                                self.host_tools_state.containers = rows;
                                self.host_tools_state.error.clear();
                            }
                            HostToolsRequestKind::ServiceLogs(unit) => {
                                self.host_tools_state.log_title = Some(unit);
                                self.host_tools_state.log_output = stdout;
                                self.host_tools_state.error.clear();
                            }
                            HostToolsRequestKind::Mutation => {
                                self.host_tools_state.error.clear();
                                let active_tab = self.host_tools_state.active_tab;
                                let cmd = self
                                    .host_tools_state
                                    .refresh(self.host_tools_state.service_manager);
                                if let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) {
                                    self.dispatch_host_tools_exec(
                                        idx,
                                        cmd,
                                        HostToolsRequestKind::Tab(active_tab),
                                    );
                                }
                            }
                        },
                        Err(err) => {
                            self.host_tools_state.error = err;
                        }
                    }
                } else {
                    self.host_tools_pending_req =
                        Some((pending_id, pending_tab_id, pending_gen, kind));
                }
            }
        }
        let mut due_auto_reconnects = Vec::new();
        let mut next_auto_reconnect_wait: Option<std::time::Duration> = None;
        self.auto_reconnect_pending.retain(|&tab_id, pending| {
            if !self.tabs.iter().any(|t| t.id == tab_id && t.ended) {
                return false;
            }
            if now >= pending.next_attempt_at {
                true
            } else {
                let rem = pending.next_attempt_at.saturating_duration_since(now);
                next_auto_reconnect_wait =
                    Some(next_auto_reconnect_wait.map_or(rem, |prev| prev.min(rem)));
                true
            }
        });
        let due_ids: Vec<u64> = self
            .auto_reconnect_pending
            .iter()
            .filter_map(|(&tab_id, pending)| (now >= pending.next_attempt_at).then_some(tab_id))
            .collect();
        for tab_id in due_ids {
            if let Some(pending) = self.auto_reconnect_pending.remove(&tab_id) {
                due_auto_reconnects.push((tab_id, pending));
            }
        }
        if let Some(wait) = next_auto_reconnect_wait {
            ctx.request_repaint_after(wait.min(std::time::Duration::from_secs(1)));
        }
        for (target_id, pending) in due_auto_reconnects {
            let breaker = self
                .tabs
                .iter()
                .find(|t| t.id == target_id)
                .map(|t| t.reconnect_breaker.clone());
            let saved_password = self.files.terminal_password(target_id);
            if let Ok(mut replacement) = self.connect_ssh_terminal_with_options(
                pending.profile,
                saved_password.clone(),
                false,
            ) {
                if let Some(password) = saved_password {
                    self.files.set_terminal_password(replacement.id, password);
                }
                if let Some(breaker) = breaker {
                    replacement.reconnect_breaker = breaker;
                }
                replacement.preserve_ssh_ever_authenticated();
                let replacement_id = replacement.id;
                self.post_reconnect_restore.insert(
                    replacement_id,
                    PostReconnectRestore {
                        snapshot: pending.snapshot,
                        forwards: pending.saved_forwards,
                    },
                );
                let _ = self.replace_terminal_background(target_id, replacement, true);
            }
        }
        for (origin, method) in resolved_connect_methods {
            self.persist_ssh_connect_method(&origin, method);
        }
        for (target_id, origin, next_method, tried_builtin, mut tried_openssh, prev_log, last_err) in
            ssh_fallbacks
        {
            let mut attempt_profile = origin.clone();
            attempt_profile.options.connect_method = next_method;
            let spawned = if next_method.is_openssh() {
                tried_openssh.push(next_method);
                self.spawn_openssh_terminal(attempt_profile, None)
                    .map(|mut terminal| {
                        terminal.ssh_active_method = next_method;
                        terminal.ssh_fallback_tried_builtin = tried_builtin;
                        terminal.ssh_fallback_tried_openssh = tried_openssh;
                        terminal.ssh_fallback_origin_profile = Some(origin.clone());
                        terminal.carry_ssh_connect_log(&prev_log);
                        terminal.push_ssh_connect_log(format!(
                            "[OpenSSH] Method: {}",
                            next_method.log_name()
                        ));
                        terminal
                    })
            } else {
                self.files
                    .ssh_terminal(attempt_profile, self.ssh_agent.socket())
                    .map(|mut terminal| {
                        terminal.ssh_fallback_tried_builtin = true;
                        terminal.ssh_fallback_tried_openssh = tried_openssh;
                        terminal.ssh_fallback_origin_profile = Some(origin.clone());
                        terminal.carry_ssh_connect_log(&prev_log);
                        terminal.push_ssh_connect_log(
                            "OpenSSH failed; probing built-in SSH routes...",
                        );
                        terminal
                    })
            };
            match spawned {
                Ok(replacement) => {
                    let replacement_id = replacement.id;
                    let is_openssh = next_method.is_openssh();
                    let _ = self.replace_terminal_background(target_id, replacement, true);
                    if is_openssh {
                        self.files
                            .switch_tab_to_openssh_sftp(replacement_id, &origin);
                    }
                }
                Err(spawn_error) => {
                    let message = last_err.unwrap_or_else(|| format!("{spawn_error:#}"));
                    if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == target_id) {
                        tab.mark_ssh_connect_failed(message);
                    }
                }
            }
        }
        for id in quiet_close {
            self.close_terminal_tab(id);
        }
        for (target_id, profile, deadline, attempts) in reboot_retries {
            let saved_password = self.files.terminal_password(target_id);
            if let Ok(mut replacement) =
                self.connect_ssh_terminal_with_options(profile, saved_password.clone(), false)
            {
                if let Some(password) = saved_password {
                    self.files.set_terminal_password(replacement.id, password);
                }
                replacement.awaiting_reboot_restore = true;
                replacement.reboot_deadline = deadline;
                replacement.reboot_attempts = attempts;
                let _ = self.replace_terminal_background(target_id, replacement, true);
            } else if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == target_id) {
                tab.cancel_reboot_reconnect();
            }
        }
        if self.active_rdp_tab.is_none() {
            if let Some(tab) = self.tabs.get_mut(self.selected) {
                tab.mark_output_read();
                tab.reconnected_attention = false;
            }
        }
        if enterprise_policy::current().allow_ai_assistant {
            self.ai.sync(ctx, &mut self.tabs);
        }
        if self
            .ssh_agent_tab
            .is_some_and(|id| !self.tabs.iter().any(|tab| tab.id == id && !tab.ended))
        {
            self.ssh_agent_tab = None;
            self.ssh_agent.refresh();
        }
        self.ports.poll();
        self.advance_restoration();
        self.browser_processes.poll();
        if let Some(error) = self.browser_processes.take_error() {
            self.error = error;
        }
        self.files.poll();
        for cid in self.files.take_rejected_credential_ids() {
            self.vault.mark_rejected(&cid);
        }
        if let Some(open_req) = self.files.take_pending_terminal_open() {
            match open_req {
                files::OpenTerminalRequest::Local { cwd } => {
                    let mut command = terminal::local_command();
                    command.cwd(cwd);
                    match Terminal::spawn(
                        crate::i18n::text("msg.25e6167fd50c87a3").into(),
                        command,
                    ) {
                        Ok(mut tab) => {
                            tab.mark_restorable_local();
                            self.push_terminal(tab);
                        }
                        Err(err) => self.error = format!("{err:#}"),
                    }
                }
                files::OpenTerminalRequest::RemoteSsh {
                    mut profile,
                    cd_command,
                    ..
                } => {
                    if enterprise_policy::current().allow_ssh {
                        profile.remote_command =
                            format!("{cd_command}; exec \"${{SHELL:-/bin/sh}}\" -i");
                        profile.remote_command_pty = true;
                        profile.keep_remote_shell = false;
                        self.open(Some(profile));
                    } else {
                        self.error = crate::i18n::text("msg.c1412715ab2ece66").into();
                    }
                }
            }
        }
        if let Some((origin, method)) = self.files.take_resolved_connect_method() {
            self.persist_ssh_connect_method(&origin, method);
        }
        for (index, tab) in self.tabs.iter().enumerate() {
            if index != self.selected || tab.ended || self.file_manager_opened.contains(&tab.id) {
                continue;
            }
            if let Some(workspace_tabs::Tab::Ssh(profile)) = tab.workspace_tab() {
                if tab.ssh_authenticated() {
                    self.file_manager_opened.insert(tab.id);
                    let enabled = self
                        .sessions
                        .iter()
                        .find(|saved| {
                            saved.name == profile.name
                                && vault::profile_key(saved) == vault::profile_key(&profile)
                        })
                        .map(|saved| saved.open_file_manager)
                        .unwrap_or(profile.open_file_manager)
                        && profile.options.sftp_browser_enabled();
                    if enabled {
                        self.files.visible = true;
                    }
                }
            }
        }
        if !ui_dialogs::modal_is_open(ctx) {
            self.files.begin_file_frame(ctx);
        }
        self.wake.poll();
        self.servers.poll();
        self.sockets.poll();
        self.scanner.poll();
        self.diagnostics.poll(&mut self.scanner);
        self.images.poll(ctx);
        self.editor.poll();
        if let Some(deadline) = self.editor_pending_markdown_preview {
            self.editor
                .set_reader_mode(text_editor::ReaderMode::MarkdownPreview);
            if std::time::Instant::now() >= deadline {
                self.editor_pending_markdown_preview = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
            }
        }
        if let Some(action) = self.editor.take_markdown_action() {
            self.handle_markdown_action(ctx, action);
        }
        if let Some(action) = self.files.take_markdown_action() {
            self.handle_markdown_action(ctx, action);
        }
        self.terminal_fonts.poll_in_appearance(ctx, self.appearance.visible);
        self.key_generator.poll();
        if let Some(cid) = self.key_generator.take_deploy_rejected_credential_id() {
            self.vault.mark_rejected(&cid);
        }
        if let Some(request) = self.key_generator.take_deploy_request() {
            self.deploy_vault_prompted_epoch = None;
            self.deploy_reported_deny = None;
            self.key_generator.open_deploy_modal(request);
        }
        self.run_on_hosts.poll();
        for cid in self.run_on_hosts.take_rejected_credential_ids() {
            self.vault.mark_rejected(&cid);
        }
        self.poll_wave_launcher();
        if let Some((ticket, tab_id, kind)) = &self.terminal_export_picker {
            if let Some(reply) = ticket.try_take() {
                let (tab_id, kind) = (*tab_id, *kind);
                self.terminal_export_picker = None;
                match reply {
                    file_picker_broker::Reply::Selected(selection) => {
                        if let Some(path) = selection.paths.into_iter().next() {
                            if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
                                let title = tab.tab_title().into_owned();
                                let palette = theme::active_colors(ctx);
                                let screen = tab.parser.screen().clone();
                                self.terminal_export_rx = Some(
                                    terminal_export::spawn_export_async(
                                        screen,
                                        kind,
                                        palette,
                                        title,
                                        path,
                                        Some(ctx.clone()),
                                    ),
                                );
                            }
                        }
                    }
                    file_picker_broker::Reply::Failed(err) => self.error = err.to_string(),
                    file_picker_broker::Reply::Cancelled => {}
                }
            }
        }
        if let Some((ticket, tab_id, direction)) = &self.zmodem_picker {
            if let Some(reply) = ticket.try_take() {
                let (tab_id, direction) = (*tab_id, *direction);
                self.zmodem_picker = None;
                match reply {
                    file_picker_broker::Reply::Selected(selection) => {
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                            match direction {
                                zmodem::ZmodemDirection::Receive => {
                                    if let Some(dir) = selection.paths.into_iter().next() {
                                        tab.start_zmodem_receive(dir);
                                    }
                                }
                                zmodem::ZmodemDirection::Send => {
                                    if !selection.paths.is_empty() {
                                        tab.start_zmodem_send(selection.paths);
                                    }
                                }
                            }
                        }
                    }
                    file_picker_broker::Reply::Failed(err) => {
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                            tab.zmodem_ui.mark_failed(err.to_string());
                        }
                    }
                    file_picker_broker::Reply::Cancelled => {
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                            tab.cancel_zmodem();
                        }
                    }
                }
            }
        }
        self.scheduler.poll();
        self.catalog.poll(ctx);
        self.shared.poll();
        if let Err(error) = self.shortcuts.poll() {
            self.error = crate::tr_format!("msg.acdb881d044a9b2f", error = error);
        }
        self.shortcuts.show(ctx, self.file_picker_broker.as_mut());
        if let Some(error) = self.shortcuts.take_error() {
            self.error = crate::tr_format!("msg.acdb881d044a9b2f", error = error);
        }
        self.vnc.poll(ctx);
        self.rdp
            .poll_with_detached(ctx, self.active_rdp_tab, &self.detached_rdp_tabs);
        for mut retrieved in self.vault.poll() {
            if self
                .pending_ssh_password_insert
                .as_ref()
                .is_some_and(|pending| pending.key == retrieved.key)
            {
                if let Some(pending) = self.pending_ssh_password_insert.take() {
                    if !retrieved.credentials.password.is_empty() {
                        self.send_ssh_terminal_password(
                            ctx,
                            pending.tab_id,
                            &retrieved.credentials.password,
                            pending.cursor_pos,
                            pending.pending_enter,
                        );
                    }
                }
                continue;
            }
            self.s3.fill_saved(&retrieved.key, &retrieved.credentials);
            self.ftp.fill_saved(&retrieved.key, &retrieved.credentials);
            self.network_shares
                .fill_saved(&retrieved.key, &retrieved.credentials);
            if self.network_proxy.accept_retrieved(&retrieved) {
                continue;
            }
            if self.ai.accept_vault_key(&retrieved.key, &retrieved.credentials) {
                continue;
            }
            if self.dialog
                && vault::profile_key(&self.draft) == retrieved.key
                && !self.draft_password_changed
            {
                self.draft_password =
                    zeroize::Zeroizing::new(retrieved.credentials.password.clone());
            }
            self.files
                .fill_saved(&retrieved.key, &mut retrieved.credentials, &self.sessions);
            self.vnc
                .fill_saved(&retrieved.key, &mut retrieved.credentials);
            self.rdp
                .fill_saved(&retrieved.key, &mut retrieved.credentials);
        }
        if let Some(pending) = &self.pending_ssh_password_insert {
            if !self.vault.is_busy()
                || pending.created_at.elapsed() >= std::time::Duration::from_secs(3)
            {
                self.pending_ssh_password_insert = None;
            }
        }
        let removed_certificates = self.vault.take_cleared_certificate_refs();
        if !removed_certificates.is_empty() {
            session::clear_vault_certificate_references(&mut self.sessions, &removed_certificates);
            session::clear_vault_certificate_references(
                std::slice::from_mut(&mut self.draft),
                &removed_certificates,
            );
        }
        if !terminal_keyboard_active
            && !self.rdp_keyboard_active(ctx)
            && ctx.input(|i| i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::L))
        {
            self.vault.lock();
        }
        self.show_saved_list_transfer(ctx);
        if !self.vault.is_unlocked() {
            network_proxy::clear_passwords();
            if !self.draft_password_changed {
                self.draft_password = zeroize::Zeroizing::new(String::new());
            }
            self.files.clear_saved_credentials();
            self.vnc.clear_saved_credentials();
            self.rdp.clear_saved_credentials();
            self.ai.clear_vault_key();
            self.pending_ssh_password_insert = None;
        }
        self.ai.sync_vault(&mut self.vault);
        let vault_epoch = self.vault.cancellation_epoch();
        self.proxy_pending_profiles.retain(|(epoch, _)| *epoch == vault_epoch);
        if network_proxy::credentials_ready() {
            while self.ssh_preflights.len() < 16 {
                let Some((_, profile)) = self.proxy_pending_profiles.pop_front() else { break };
                self.open(Some(profile));
            }
        }
        self.vault_pending_ssh
            .retain(|(epoch, _)| *epoch == vault_epoch);
        let vault_unlock_abandoned = !self.vault.is_unlocked()
            && !self.vault.visible
            && !self.vault.is_busy()
            && self.vault.is_status_loaded();
        let mut dropped_wave_targets = Vec::new();
        self.vault_pending_reconnect.retain(|(epoch, target, _)| {
            let keep = *epoch == vault_epoch && !vault_unlock_abandoned;
            if !keep {
                dropped_wave_targets.push(*target);
            }
            keep
        });
        for target in dropped_wave_targets {
            if self.wave_sessions.remove(&target).is_some() {
                let _ = self
                    .wave_launcher
                    .mark_failed(target, crate::i18n::text("msg.ea549be251e88886").to_owned());
            }
        }
        if self.vault.is_unlocked() {
            while self.ssh_preflights.len() < 16 && self.proxy_pending_profiles.len() < 16 {
                let Some((_, profile)) = self.vault_pending_ssh.pop_front() else { break };
                self.open(Some(profile));
            }
        }
        let reconnect_ready = self.vault.is_status_loaded()
            && (network_proxy::credentials_ready()
                || !network_proxy::connection_vault_load_pending(&self.vault));
        if reconnect_ready && !self.vault_pending_reconnect.is_empty() {
            let pending = std::mem::take(&mut self.vault_pending_reconnect);
            for (epoch, target, profile) in pending {
                let needs_named_unlock = !profile.uses_openssh()
                    && profile
                        .credential_id
                        .as_deref()
                        .is_some_and(|id| !id.trim().is_empty())
                    && !self.vault.is_unlocked()
                    && (!self.vault.is_status_loaded() || self.vault.may_have_vault());
                if (profile.vault_certificate.is_some() && !self.vault.is_unlocked())
                    || needs_named_unlock
                {
                    self.vault_pending_reconnect
                        .push_back((epoch, target, profile));
                } else if !network_proxy::credentials_ready()
                    && !self.vault.is_unlocked()
                    && self.vault.may_have_vault()
                {
                    self.vault.visible = true;
                    self.vault_pending_reconnect
                        .push_back((epoch, target, profile));
                } else {
                    let preserve_selection = self.wave_sessions.contains_key(&target);
                    self.reconnect_terminal_tab_with_focus(
                        target,
                        terminal::Reconnect::Ssh(profile),
                        preserve_selection,
                    );
                }
            }
        }
        if let Some(target) = self.macros.target() {
            let alive = match target {
                macros::Target::Terminal(id) => {
                    self.tabs.iter().any(|tab| tab.id == id && !tab.ended)
                }
                macros::Target::Vnc(id) => self.vnc.has_client(id),
                macros::Target::Rdp(id) => self.rdp.has_client(id),
                macros::Target::Window(_) | macros::Target::Desktop => true,
            };
            if !alive {
                self.macros
                    .cancel(crate::i18n::text("msg.943d2b4be19d4d8d").into());
            }
        }
        {
            let prod_macro_targets = self.collect_prod_macro_targets();
            self.macros.set_prod_targets(prod_macro_targets);
        }
        let macro_target = (!self.command_palette.is_open() && !self.rdp_tab_active())
            .then(|| {
                self.tabs.iter().find(|tab| {
                    !self.detached_tabs.contains(&tab.id)
                        && !tab.ended
                        && Some(tab.id) != self.ssh_agent_tab
                        && !tab.ime.is_composing()
                        && ctx.memory(|memory| memory.has_focus(Self::terminal_input_id(tab)))
                        && ctx.input(|input| {
                            input.raw.focused
                                && !input.events.iter().any(|event| {
                                    matches!(
                                        event,
                                        egui::Event::PointerButton { pressed: true, .. }
                                            | egui::Event::Ime(_)
                                            | egui::Event::Key {
                                                key: egui::Key::Tab,
                                                pressed: true,
                                                ..
                                            }
                                    )
                                })
                        })
                })
            })
            .flatten()
            .map(|tab| tab.id);
        let remote_macro_target = self
            .vnc
            .focused_client()
            .map(macros::Target::Vnc)
            .or_else(|| {
                self.active_rdp_tab
                    .and_then(|_| self.rdp.focused_client())
                    .map(macros::Target::Rdp)
            });
        if !ui_dialogs::modal_is_open(ctx) && !self.command_palette.is_open() {
            if let Err(error) = self
                .macros
                .handle_hotkeys(ctx, macro_target, remote_macro_target)
            {
                self.error = error.to_string();
            }
        }
        if self.macros.available_for_startup() {
            if let Some(tab) = self
                .tabs
                .iter_mut()
                .find(|tab| tab.startup_macro().is_some() && tab.ssh_startup_ready())
            {
                if let Some(binding) = tab.take_startup_macro() {
                    if let Err(error) = self.macros.start_bound(binding, tab.id) {
                        self.error = crate::tr_format!("msg.f051603ab3026d2d", error = error);
                    }
                }
            }
        }
        match self.macros.recording_target() {
            Some(macros::RecordingTarget::Window) | Some(macros::RecordingTarget::Desktop) => {
                if self.recorder.is_none() {
                    let desktop =
                        self.macros.recording_target() == Some(macros::RecordingTarget::Desktop);
                    match input_record::start(desktop) {
                        Ok(recorder) => self.recorder = Some(recorder),
                        Err(error) => self.macros.fail_recording(crate::tr_format!(
                            "msg.9866c072701c4621",
                            error = error
                        )),
                    }
                }
                if let Some(recorder) = &self.recorder {
                    for event in recorder.drain() {
                        match event {
                            input_record::Event::Key(vk, down) => {
                                self.macros.record_key(u32::from(vk), down)
                            }
                            input_record::Event::Pointer(x, y, buttons) => {
                                self.macros.record_pointer(x, y, buttons)
                            }
                            input_record::Event::ScreenPointer(x, y, buttons) => {
                                self.macros.record_screen_pointer(x, y, buttons)
                            }
                            input_record::Event::Overflow => self
                                .macros
                                .stop_recording(crate::i18n::text("msg.6cbd76c469c7be1b")),
                        }
                    }
                }
            }
            _ => self.recorder = None,
        }
        if let Some(target) = self.macros.target() {
            let allowed = match target {
                macros::Target::Vnc(id) => self.vnc.input_allowed(id),
                macros::Target::Rdp(id) => self.rdp.input_allowed(id),
                _ => true,
            };
            self.macros.validate_target(allowed);
        }
        if self.last_macro_target != self.macros.target() {
            match self.last_macro_target {
                Some(macros::Target::Vnc(id)) => self.vnc.release_playback(id),
                Some(macros::Target::Rdp(id)) => self.rdp.release_playback(id),
                Some(macros::Target::Window(_) | macros::Target::Desktop) => {
                    input_inject::release_all()
                }
                _ => {}
            }
        }
        self.last_macro_target = self.macros.target();
        if let Some((target, revision, deadline)) = self.macro_prompt {
            if self.macros.target() != Some(macros::Target::Terminal(target)) {
                self.macro_prompt = None;
            } else if let Some(tab) = self.tabs.iter().find(|tab| tab.id == target && !tab.ended) {
                if tab.macro_prompt_ready(revision) {
                    self.macro_prompt = None;
                } else if std::time::Instant::now() >= deadline {
                    self.macros
                        .cancel(crate::i18n::text("msg.bfbee2317613672a").into());
                    self.macro_prompt = None;
                }
            } else {
                self.macros
                    .cancel(crate::i18n::text("msg.bfc30747f83d3b0c").into());
                self.macro_prompt = None;
            }
        }
        if let Some(step) = self
            .macro_prompt
            .is_none()
            .then(|| self.macros.tick())
            .flatten()
        {
            match step {
                macros::Step::Terminal(target, bytes) => {
                    if let Some(tab) = self
                        .tabs
                        .iter_mut()
                        .find(|tab| tab.id == target && !tab.ended)
                    {
                        match tab.write_macro_step(&bytes, self.macros.has_remaining_steps()) {
                            Ok(Some(revision)) => {
                                let deadline =
                                    std::time::Instant::now() + std::time::Duration::from_secs(600);
                                self.macro_prompt = Some((target, revision, deadline));
                            }
                            Ok(None) => {}
                            Err(error) => self.macros.cancel(error.to_string()),
                        }
                    } else {
                        self.macros
                            .cancel(crate::i18n::text("msg.bfc30747f83d3b0c").into());
                    }
                }
                macros::Step::Key(target, symbol, down) => {
                    let sent = match target {
                        macros::Target::Vnc(id) => self.vnc.send_key(id, symbol, down),
                        macros::Target::Rdp(id) => self.rdp.send_key(id, symbol, down),
                        macros::Target::Window(_) | macros::Target::Desktop => {
                            u16::try_from(symbol).is_ok_and(|vk| input_inject::key(vk, down))
                        }
                        macros::Target::Terminal(_) => false,
                    };
                    self.macros
                        .dispatch_result(sent, crate::i18n::text("msg.e24534bb0f06fb1a"));
                }
                macros::Step::Pointer(target, x, y, buttons) => {
                    let sent = match target {
                        macros::Target::Vnc(id) => self.vnc.send_pointer(id, x, y, buttons),
                        macros::Target::Rdp(id) => self.rdp.send_pointer(id, x, y, buttons),
                        macros::Target::Window(_) | macros::Target::Desktop => {
                            input_inject::pointer(x, y, buttons)
                        }
                        macros::Target::Terminal(_) => false,
                    };
                    self.macros
                        .dispatch_result(sent, crate::i18n::text("msg.e24534bb0f06fb1a"));
                }
                macros::Step::ScreenPointer(target, x, y, buttons) => {
                    let sent =
                        matches!(target, macros::Target::Window(_) | macros::Target::Desktop)
                            && input_inject::screen_pointer(x, y, buttons);
                    self.macros
                        .dispatch_result(sent, crate::i18n::text("msg.6e7eba263e592861"));
                }
                macros::Step::Text(target, text) => {
                    let sent = match target {
                        macros::Target::Vnc(id) => self.vnc.send_text(id, &text),
                        macros::Target::Rdp(id) => self.rdp.send_text(id, &text),
                        macros::Target::Window(_) | macros::Target::Desktop => {
                            input_inject::text(&text)
                        }
                        macros::Target::Terminal(_) => false,
                    };
                    self.macros
                        .dispatch_result(sent, crate::i18n::text("msg.e24534bb0f06fb1a"));
                }
            }
        }
        if let Some(error) = self.macros.take_surface_error() {
            self.error = error;
        }
        if self.macros.target().is_none() {
            self.macro_prompt = None;
            match self.last_macro_target.take() {
                Some(macros::Target::Vnc(id)) => self.vnc.release_playback(id),
                Some(macros::Target::Rdp(id)) => self.rdp.release_playback(id),
                Some(macros::Target::Desktop | macros::Target::Window(_)) => {
                    input_inject::release_all();
                }
                _ => {}
            }
        }
        if !terminal_keyboard_active
            && ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Space))
        {
            self.macros.open_editor(ctx);
        }
        ui_widgets::register_repaint_context(ctx);
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let root_visible = !minimized && !self.hide_to_tray_pending;
        let any_detached_term_visible = self.detached_tabs.iter().any(|&id| {
            let vp_id = ui_dialogs::Window::new_display("")
                .id(egui::Id::new(("detached-terminal-window", id)))
                .viewport_id();
            ctx.input(|i| {
                i.raw
                    .viewports
                    .get(&vp_id)
                    .is_some_and(|vp| !vp.minimized.unwrap_or(false))
            })
        });
        sftp::workspace_set_window_visible((!minimized && root_visible) || any_detached_term_visible);
        sftp::workspace_set_monitoring_enabled(self.appearance.ssh_monitoring_enabled());
        let detached_rdp_live_visible = self.detached_rdp_tabs.iter().any(|&id| {
            let single: std::collections::HashSet<u64> = std::iter::once(id).collect();
            if !self.rdp.has_live_visible_session(None, &single) {
                return false;
            }
            let vp_id = ui_dialogs::Window::new_display("")
                .id(egui::Id::new(("detached-rdp-window", id)))
                .viewport_id();
            let vp_minimized = ctx.input(|i| {
                i.raw
                    .viewports
                    .get(&vp_id)
                    .and_then(|vp| vp.minimized)
                    .unwrap_or(false)
            });
            !vp_minimized
        });
        let busy_activity = self.is_busy_activity();
        let repaint_ms = if busy_activity && (!minimized || detached_rdp_live_visible) {
            33
        } else {
            1000
        };
        if !(self.appearance.minimalist_mode() && !busy_activity) {
            ctx.request_repaint_after(std::time::Duration::from_millis(repaint_ms));
        }
        let rdp_fullscreen = self.rdp.show_fullscreen_tab(ctx, self.active_rdp_tab, |viewport, id| {
            if let Err(error) =
                self.macros.handle_hotkeys(viewport, None, Some(macros::Target::Rdp(id)))
            {
                self.error = error.to_string();
            }
        });
        ui_dialogs::set_main_window_fullscreen(
            rdp_fullscreen || ctx.input(|input| input.viewport().fullscreen == Some(true)),
        );
        let stopped_recording = if rdp_fullscreen {
            false
        } else {
            self.show_workspace_ui(ctx)
        };
        if let Some(id) = self.pending_close {
            let mut decision = self.skip_tab_close_confirmation.then_some(true);
            let mut cancel_all_remaining = false;
            let mut open_decisions_from_tab_close = false;
            let remaining_after_current = self.pending_close_queue.len();
            let mut remember = ctx.data_mut(|data| {
                data.get_temp::<bool>(egui::Id::new(("remember-terminal-tab-close", id)))
                    .unwrap_or(false)
            });
            let mut dialog_open = true;
            if decision.is_none() {
                crate::ui_dialogs::Window::new("msg.1eb13c38f282d56b")
                .open(&mut dialog_open)
                .modal(true)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.fdf1c3ccbd97bf63"));
                    if remaining_after_current > 0 {
                        ui.small(crate::tr_format!(
                            "msg.e1effc47cf42d2aa",
                            count = remaining_after_current
                        ));
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut remember, crate::i18n::text("msg.c4e9854c527bf651"));
                        if ui.link(crate::i18n::text("msg.c3ff7ea0c2dacc89")).clicked() {
                            open_decisions_from_tab_close = true;
                            decision = Some(false);
                        }
                    });
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }
                        if remaining_after_current > 0
                            && ui
                                .button(crate::i18n::text("msg.41063c9e7a6f5cb9"))
                                .clicked()
                        {
                            cancel_all_remaining = true;
                            decision = Some(false);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.42e5d3ea2e63f365"),
                        )
                        .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                    if decision.is_none() && !remember && ui_widgets::modal_enter_pressed(ui) {
                        decision = Some(true);
                    }
                });
            }
            if !dialog_open {
                decision = Some(false);
            }
            ctx.data_mut(|data| {
                let key = egui::Id::new(("remember-terminal-tab-close", id));
                if decision.is_some() {
                    data.remove::<bool>(key);
                } else {
                    data.insert_temp(key, remember);
                }
            });
            if open_decisions_from_tab_close {
                self.pending_close = None;
                self.pending_close_queue.clear();
                self.open_remembered_decisions(
                    ctx,
                    Some(remembered_decisions::DecisionTopic::TabClose),
                );
            } else if cancel_all_remaining {
                self.pending_close = None;
                self.pending_close_queue.clear();
            } else if let Some(confirmed) = decision {
                self.pending_close = self.pending_close_queue.pop_front();
                if confirmed {
                    if remember {
                        match storage::save("terminal-tab-close.json", &true) {
                            Ok(()) => {
                                self.skip_tab_close_confirmation = true;
                                self.decision_undo_banner = Some(
                                    remembered_decisions::DecisionUndoBanner::new(
                                        remembered_decisions::UndoKind::TabClose,
                                    ),
                                );
                            }
                            Err(error) => {
                                self.error = crate::tr_format!(
                                    "msg.9f5f493870943b68",
                                    error = error
                                );
                                self.message_log.push(self.error.clone());
                            }
                        }
                    }
                    self.close_terminal_tab(id);
                }
            }
        }
        if let Some((tab_id, mut draft, mut focus)) = self.renaming_tab.take() {
            let mut open = true;
            let mut decision = None;
            ui_dialogs::Window::new("msg.066b17c8fca8cf0c")
                .open(&mut open)
                .id(egui::Id::new("rename-tab-dialog"))
                .collapsible(false)
                .modal(true)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        crate::ui_widgets::field_label(
                            ui,
                            crate::i18n::text("msg.121601ce3f85ea70"),
                        );
                        let input = crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut draft)
                                .desired_width(f32::INFINITY)
                                .char_limit(80),
                        );
                        if focus {
                            input.request_focus();
                            focus = false;
                        }
                    });
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.e15f960d93eb4ee8"),
                        )
                        .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                    if decision.is_none() && ui_widgets::modal_enter_pressed(ui) {
                        decision = Some(true);
                    }
                    if decision.is_none()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    {
                        decision = Some(false);
                    }
                });
            if !open {
                decision = Some(false);
            }
            match decision {
                Some(true) => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        let trimmed = draft.trim().to_owned();
                        tab.custom_title = (!trimmed.is_empty()).then_some(trimmed);
                    }
                    self.save_pinned_tabs();
                }
                Some(false) => {}
                None => {
                    self.renaming_tab = Some((tab_id, draft, focus));
                }
            }
        }
        self.show_ssh_password_dialogs(ctx);
        self.macros.show(
            ctx,
            self.attached_selected_terminal()
                .filter(|tab| !tab.ended && Some(tab.id) != self.ssh_agent_tab)
                .map(|tab| tab.id),
            self.vnc
                .focused_client()
                .map(macros::Target::Vnc)
                .or_else(|| {
                    self.rdp
                        .macro_client(self.active_rdp_tab)
                        .map(macros::Target::Rdp)
                }),
        );
        let mut terminal_focus = self.macros.take_recording_terminal_focus();
        if stopped_recording {
            terminal_focus = self
                .attached_selected_terminal()
                .filter(|tab| !tab.ended && Some(tab.id) != self.ssh_agent_tab)
                .map(|tab| tab.id);
        }
        if let Some(id) = terminal_focus {
            if let Some(tab) = self
                .attached_selected_terminal()
                .filter(|tab| tab.id == id && !tab.ended)
            {
                let mut input = Self::terminal_input_id(tab);
                if tab.compatibility.line_mode {
                    input = input.with("line-editor");
                }
                ctx.memory_mut(|memory| memory.request_focus(input));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        let rdp_active = self.rdp_tab_active();
        let directory = (!rdp_active)
            .then(|| self.tabs.get(self.selected))
            .flatten()
            .filter(|tab| !self.detached_tabs.contains(&tab.id))
            .and_then(Terminal::ssh_directory);
        self.files.follow_ssh_directory(directory);
        self.files.show(
            ctx,
            &self.sessions,
            &mut self.vault,
            self.ssh_agent.socket(),
            self.appearance.motion_style(),
        );
        if let Some(image_path) = self.files.take_pending_image_open() {
            self.images.open_path(image_path);
            ui_dialogs::Window::new("msg.0a6258a5f30f27c8").focus_existing(ctx);
        }
        if let Some(request) = self.files.take_pending_network_share_launch() {
            let target_kind = match request.protocol {
                network_shares::Protocol::Smb => saved_connections::Kind::Smb,
                network_shares::Protocol::Nfs => saved_connections::Kind::Nfs,
            };
            if let Some(entry) = self.network_shares.saved_entries().into_iter().find(|entry| {
                entry.kind == target_kind
                    && entry.name == request.name
                    && entry.group.trim() == request.group.trim()
            }) {
                let policy = enterprise_policy::current();
                if self.other_saved_entry_allowed_by_policy(entry.kind, entry.index, &policy) {
                    self.saved_launch_queue.push_back((
                        entry,
                        false,
                        self.vault.cancellation_epoch(),
                    ));
                } else {
                    self.error = crate::i18n::text("msg.596ebff47c93b467").into();
                }
            }
        }
        if let Some((tab_id, path)) = self.files.take_pending_terminal_cd() {
            if let Some(command) = files::posix_cd_command(&path) {
                if let Some(tab) = self
                    .tabs
                    .iter_mut()
                    .find(|tab| tab.id == tab_id && !tab.ended && tab.ssh_authenticated())
                {
                    if let Err(error) = tab.write(command.as_bytes()) {
                        self.error = error.to_string();
                    }
                }
            }
        }
        for (tab_id, metrics) in self.files.take_host_metrics() {
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id && !tab.ended) {
                tab.record_host_metrics(metrics);
            }
        }
        if let Some(broker) = self.file_picker_broker.as_mut() {
            self.files.process_file_pickers(ctx, broker);
        }
        if let Some((target, old, profile, password, update)) =
            self.files.pending_reauthentication.take()
        {
            if update {
                let mut updated = self.sessions.clone();
                for saved in &mut updated {
                    if saved.name == old.name
                        && vault::profile_key(saved) == vault::profile_key(&old)
                    {
                        saved.user = profile.user.clone();
                    }
                }
                match session::save(&self.sessions, &updated) {
                    Ok(()) => {
                        self.sessions = updated;
                        self.offer_profile_move(Some(old), profile.clone(), password.clone());
                    }
                    Err(error) => {
                        self.error = crate::tr_format!("msg.4a206d31e5bb6789", error = error)
                    }
                }
            }
            match self
                .files
                .ssh_terminal(profile.clone(), self.ssh_agent.socket())
            {
                Ok(terminal) => {
                    self.files.auth_prefill = Some((vault::profile_key(&profile), password));
                    if let Err(error) = self.replace_terminal(target, terminal) {
                        self.error = format!("{error:#}");
                    }
                }
                Err(error) => self.error = format!("{error:#}"),
            }
        }
        self.ftp.process_vault(&mut self.vault);
        self.network_shares.process_vault(&mut self.vault);
        self.ftp.show(
            ctx,
            self.appearance.motion_style(),
            self.file_picker_broker.as_mut(),
        );
        if let Some(mut request) = self.ftp.take_open_request() {
            match self.files.open_file_connection(
                &request.profile,
                &mut request.password,
                self.ssh_agent.socket(),
            ) {
                Ok(()) => self.ftp.visible = false,
                Err(error) => self
                    .ftp
                    .restore_open_password(request.password, error.to_string()),
            }
        }
        self.s3.process_vault(&mut self.vault);
        self.s3
            .show_with_broker(ctx, self.file_picker_broker.as_mut());
        self.network_shares.show(ctx);
        if let Some(path) = self.network_shares.take_open_path() {
            let label = self.pending_network_share_label.take();
            match self.files.open_network_folder_labeled(path, None, label) {
                Ok(()) => self.network_shares.opened(),
                Err(error) => self.network_shares.open_failed(error.to_string()),
            }
        }
        self.wake.show(ctx);
        self.servers.show(ctx);
        self.sockets
            .show_with_broker(ctx, self.file_picker_broker.as_mut());
        self.scanner
            .show_with_broker(ctx, self.file_picker_broker.as_mut());
        self.diagnostics
            .show_with_broker(ctx, &mut self.scanner, self.file_picker_broker.as_mut());
        self.calculator.show(ctx);
        self.images
            .show_with_broker(ctx, self.file_picker_broker.as_mut());
        self.editor.show(ctx);
        if let Some(broker) = self.file_picker_broker.as_mut() {
            self.editor.process_file_picker(ctx, broker);
        }
        self.key_generator
            .show(ctx, self.file_picker_broker.as_mut());
        let mut key_applied: Option<(usize, std::path::PathBuf)> = None;
        let mut deploy_passwords = std::collections::HashMap::new();
        let mut deploy_passphrases = std::collections::HashMap::new();
        let mut deploy_transport = run_on_hosts::TransportContext {
            agent_socket: self.ssh_agent.socket().map(std::path::Path::to_path_buf),
            ..Default::default()
        };
        if self.key_generator.deploy_modal_open() {
            if let Some(selected_profile) = self
                .key_generator
                .deploy_modal_selected_profile(&self.sessions)
                .cloned()
            {
                let needs_vault = selected_profile
                    .credential_id
                    .as_deref()
                    .is_some_and(|id| !id.trim().is_empty())
                    || selected_profile.vault_certificate.is_some()
                    || self.vault.has_saved(&selected_profile);
                if !self.vault.is_unlocked() && needs_vault && self.vault.may_have_vault() {
                    let epoch = self.vault.cancellation_epoch();
                    if self.deploy_vault_prompted_epoch != Some(epoch) {
                        self.deploy_vault_prompted_epoch = Some(epoch);
                        self.vault.open_unlock();
                    }
                } else {
                    if let Err(deny) = self.resolve_vault_secrets_for_session(
                        &selected_profile,
                        &mut deploy_passwords,
                        &mut deploy_passphrases,
                    ) {
                        let msg = Self::named_credential_deny_message(deny).to_owned();
                        if self.deploy_reported_deny.as_deref() != Some(msg.as_str()) {
                            self.deploy_reported_deny = Some(msg.clone());
                            self.error = msg;
                        }
                    }
                    deploy_transport =
                        self.build_ssh_transport_context(std::slice::from_ref(&selected_profile));
                }
            }
        } else {
            self.deploy_vault_prompted_epoch = None;
            self.deploy_reported_deny = None;
        }
        self.key_generator.show_deploy_modal_with_context(
            ctx,
            &self.sessions,
            &deploy_passwords,
            &deploy_passphrases,
            &deploy_transport,
            self.file_picker_broker.as_mut(),
            |idx, path| {
                key_applied = Some((idx, path.to_path_buf()));
            },
        );
        if let Some(cid) = self.key_generator.take_deploy_rejected_credential_id() {
            self.vault.mark_rejected(&cid);
        }
        if let Some((idx, path)) = key_applied {
            if idx < self.sessions.len() {
                let mut updated = self.sessions.clone();
                key_generator::Manager::apply_private_key_to_session(&mut updated[idx], &path);
                if let Err(err) = session::save(&self.sessions, &updated) {
                    self.error = format!("{err:#}");
                } else {
                    self.sessions = updated;
                    ui_widgets::success_notification(ctx, "msg.9946f90564b334c8");
                }
            }
        }
        let revision = self.profiles_revision_hash();
        let mut run_passwords = std::collections::HashMap::new();
        let mut run_passphrases = std::collections::HashMap::new();
        let mut run_transport = run_on_hosts::TransportContext {
            agent_socket: self.ssh_agent.socket().map(std::path::Path::to_path_buf),
            ..Default::default()
        };
        if self.run_on_hosts.visible {
            let targets = self.run_on_hosts.needed_vault_targets();
            let needs_vault = targets.iter().any(|t| {
                t.credential_id.is_some()
                    || t.profile.vault_certificate.is_some()
                    || self.vault.has_key(&t.profile_key)
            });
            if !self.vault.is_unlocked() && needs_vault && self.vault.may_have_vault() {
                let epoch = self.vault.cancellation_epoch();
                if self.run_on_hosts_vault_prompted_epoch != Some(epoch) {
                    self.run_on_hosts_vault_prompted_epoch = Some(epoch);
                    self.vault.open_unlock();
                }
            } else if self.vault.is_unlocked() {
                let mut target_profiles = Vec::with_capacity(targets.len());
                for target in &targets {
                    target_profiles.push(target.profile.clone());
                    if let Err(deny) = self.resolve_vault_secrets_for_session(
                        &target.profile,
                        &mut run_passwords,
                        &mut run_passphrases,
                    ) {
                        let msg = Self::named_credential_deny_message(deny).to_owned();
                        if self.run_on_hosts_reported_deny.as_deref() != Some(msg.as_str()) {
                            self.run_on_hosts_reported_deny = Some(msg.clone());
                            self.error = msg;
                        }
                    }
                }
                run_transport = self.build_ssh_transport_context(&target_profiles);
            }
        } else {
            self.run_on_hosts_vault_prompted_epoch = None;
            self.run_on_hosts_reported_deny = None;
        }
        let run_outcome = self.run_on_hosts.show_with_snippets(
            ctx,
            revision,
            &run_passwords,
            &run_passphrases,
            &run_transport,
            self.file_picker_broker.as_mut(),
            &mut self.snippets_controller,
        );
        if run_outcome.store_changed {
            self.sync_snippets_to_consumers();
        }
        if run_outcome.open_snippet_library {
            self.open_snippets_for_active_target(ctx);
        }
        for cid in self.run_on_hosts.take_rejected_credential_ids() {
            self.vault.mark_rejected(&cid);
        }
        self.known_hosts.show(ctx);
        self.show_workspace_sets_window(ctx);
        self.show_broadcast_prod_dialog(ctx);
        self.show_snippets_window(ctx);
        self.show_host_tools_window(ctx);
        self.show_port_forwards_window(ctx);
        self.show_asciicast_player_window(ctx);
        self.show_summon_hotkey_window(ctx);
        self.show_output_triggers_window(ctx);
        self.show_remembered_decisions_window(ctx);
        self.cert_trust_ui.show_modal(ctx);
        self.show_tunnels_window(ctx);
        if let Some(command) = self.ssh_agent.show_with_broker(
            ctx,
            self.ssh_agent_tab.is_some(),
            self.file_picker_broker.as_mut(),
        ) {
            match Terminal::spawn(crate::i18n::text("msg.8769b9f1f4948eaf").into(), command) {
                Ok(tab) => {
                    self.ssh_agent_tab = Some(tab.id);
                    ctx.memory_mut(|memory| memory.request_focus(Self::terminal_input_id(&tab)));
                    self.push_terminal(tab);
                }
                Err(error) => {
                    self.error = crate::tr_format!("msg.6533c01659f6dde7", error = error);
                    self.ssh_agent.visible = true;
                }
            }
        }
        self.scheduler.show(ctx);
        self.catalog
            .show_with_broker(ctx, &mut self.sessions, self.file_picker_broker.as_mut());
        self.shared.show(ctx, self.file_picker_broker.as_mut());
        let can_restore = self.restoring_tabs.is_none() && !self.ports.choosing_device();
        if let Some(snapshot) = self.workspace_tabs.show(ctx, can_restore) {
            self.reopen_tabs(snapshot);
        }
        let startup_vault = egui::Id::new("startup-vault-unlock-reviewed");
        if !ctx.data(|data| data.get_temp::<bool>(startup_vault).unwrap_or(false))
            && (self.vault.needs_unlock() || self.vault.is_unlocked())
        {
            if self.vault.needs_unlock() {
                self.vault.visible = true;
            }
            ctx.data_mut(|data| data.insert_temp(startup_vault, true));
        }
        self.show_profile_move_offer(ctx);
        let profile_editor_id = egui::Id::new("ssh-profile-editor");
        self.rdp.update_vault_owner(ctx, &self.vault);
        let vault_owner =
            (self.dialog && self.draft_certificate_unlock.is_some() && !self.vault.is_unlocked())
                .then(|| egui::ViewportId::from_hash_of(("codebase-dialog", profile_editor_id)))
                .filter(|owner| ui_dialogs::owner_identity(ctx, *owner).is_some())
                .or_else(|| self.rdp.vault_owner(ctx))
                .unwrap_or_else(|| ctx.viewport_id());
        self.vault.show_for_owner_with_broker(
            ctx,
            &self.sessions,
            vault_owner,
            self.file_picker_broker.as_mut(),
        );
        self.network_proxy.ui(ctx, &mut self.vault);
        let record_vnc = self.macros.recording_remote_for(macros::Target::Vnc(0));
        let record_rdp = self.macros.recording_remote_for(macros::Target::Rdp(0));
        self.vnc.show(
            ctx,
            &mut self.vault,
            &self.sessions,
            self.ssh_agent.socket(),
            record_vnc,
        );
        self.vnc.drain_recording(&mut self.macros);
        self.rdp.checkpoint_activity(&mut self.connection_error_log);
        self.rdp.show_modals_and_background(
            ctx,
            &mut self.vault,
            record_rdp,
            self.file_picker_broker.as_mut(),
            |viewport, id| {
                if let Err(error) = self.macros.handle_hotkeys(viewport, None, Some(macros::Target::Rdp(id))) {
                    self.error = error.to_string();
                }
            },
        );
        if let Some(id) = self.rdp.take_newly_opened_client_id() {
            self.active_rdp_tab = Some(id);
        }
        if let Some(error) = self.rdp.take_launch_error() {
            self.error = error;
        }
        self.rdp.drain_recording(&mut self.macros);
        if self
            .ports
            .pending_reconnect()
            .is_some_and(|id| !self.tabs.iter().any(|tab| tab.id == id))
        {
            self.ports.cancel_reconnect();
        }
        let ports_pending_before = self
            .ports
            .pending_reconnect()
            .or(self.ports_last_pending_reconnect);
        let opened_port = self.ports.show(ctx);
        let ports_pending_after = self.ports.pending_reconnect();
        self.ports_last_pending_reconnect = ports_pending_after;
        if let Some(opened) = opened_port {
            self.accept_port_terminal(opened);
        } else if let Some(cancelled_target) =
            ports_pending_before.filter(|_| ports_pending_after.is_none())
        {
            if self
                .tabs
                .iter()
                .any(|t| t.id == cancelled_target && t.is_cold())
                && self.wave_sessions.remove(&cancelled_target).is_some()
            {
                let _ = self
                    .wave_launcher
                    .mark_failed(cancelled_target, "cancelled".to_owned());
            }
        }
        let appearance_was_visible = self.appearance.visible;
        self.appearance
            .show_settings(ctx, self.file_picker_broker.as_mut(), &mut self.terminal_fonts);
        if appearance_was_visible || self.appearance.visible {
            self.sync_env_registries();
        }
        self.update_terminal_keyboard_capture(ctx);
        if !self.rdp_tab_active() {
            egui_winit::set_rdp_keyboard_capture(ctx, None);
            egui_winit::set_remote_clipboard_capture(
                ctx,
                self.files.wants_clipboard_paste_capture(ctx),
            );
        }
        if !self.macros.is_recording() {
            self.recorder = None;
        }
        if enterprise_policy::current().allow_ai_assistant {
            self.ai
                .show_settings(ctx, self.file_picker_broker.as_mut(), Some(&mut self.vault));
            self.ai.show_dialogs(ctx, &mut self.tabs);
        }
        self.storage_settings.show(ctx);
        self.show_detached_windows(ctx);
        while let Some(rdp_id) = self.rdp.take_pending_prod_close() {
            self.queue_prod_close(vec![ProdCloseTarget::Rdp(rdp_id)]);
        }
        self.show_paste_guard_dialog(ctx);
        self.show_link_confirm_dialog(ctx);
        self.show_prod_close_dialog(ctx);
        self.show_highlight_rules_editor(ctx);
        self.protocol_settings.show(ctx);
        self.x11_settings.show(ctx);
        self.confirm_connection_link(ctx);
        
        if !self.dialog {
            self.profile_picker = None;
            self.draft_certificate_import = None;
            self.draft_certificate_file = None;
            self.draft_certificate_unlock = None;
        }
        if let Some(epoch) = self.draft_certificate_unlock {
            if epoch != self.vault.cancellation_epoch() {
                self.draft_certificate_unlock = None;
            } else if self.vault.available() {
                self.draft_certificate_unlock = None;
                if let Err(error) = self.start_save_ssh_profile() {
                    self.error = format!("{error:#}");
                }
            }
        }
        if self.dialog {
            if let Some((ticket, target, owner, editing)) = &self.profile_picker {
                if let Some(result) = ticket.try_take() {
                    if ui_dialogs::owner_identity_live(ctx, *owner)
                        && *editing == self.editing_session
                    {
                        match result {
                            file_picker_broker::Reply::Selected(selection) => {
                                if let Some(path) = selection.paths.into_iter().next() {
                                    match target {
                                        SshProfileFile::Key => {
                                            self.draft.key = path.to_string_lossy().into_owned()
                                        }
                                        SshProfileFile::Certificate => {
                                            self.draft_certificate_file = Some(path)
                                        }
                                        SshProfileFile::LogFolder => {
                                            self.draft.options.log_path = path
                                                .join("quasar-ssh.log")
                                                .to_string_lossy()
                                                .into_owned();
                                        }
                                    }
                                }
                            }
                            file_picker_broker::Reply::Failed(error) => {
                                self.error = crate::i18n::phrase(
                                    "msg.c6b9df78c0d73c03",
                                    &[("error", error.to_string())],
                                )
                            }
                            file_picker_broker::Reply::Cancelled => {}
                        }
                    }
                    self.profile_picker = None;
                }
            }
            let mut open = true;
            let title = if self.editing_session.is_some() {
                crate::i18n::text("msg.5356b73283205d12")
            } else {
                crate::i18n::text("msg.a43249e6ce0c85bf")
            };
            crate::ui_dialogs::Window::new_display(title)
                .id(profile_editor_id)
                .open(&mut open)
                .default_width(1180.0)
                .owner_modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    if let Some((host, port, _stop, result)) = &self.draft_connection_test {
                        match result.try_recv() {
                            Ok(outcome) => {
                                if self.draft.host.trim() == host.as_str()
                                    && self.draft.port == *port
                                {
                                    match outcome {
                                        Ok(()) => {
                                            self.draft_error.clear();
                                            ui_widgets::success_notification(
                                                ui.ctx(),
                                                "msg.e0840d8190037e65",
                                            );
                                        }
                                        Err(error) => {
                                            let msg = crate::tr_format!(
                                                "msg.bcd9465d3092264a",
                                                error = error
                                            );
                                            self.draft_error = msg.clone();
                                            ui_widgets::error_notification(ui, &msg);
                                        }
                                    }
                                }
                                self.draft_connection_test = None;
                            }
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                let msg = crate::i18n::text("msg.a51b2115f93bf90d").to_owned();
                                self.draft_error = msg.clone();
                                ui_widgets::error_notification(ui, &msg);
                                self.draft_connection_test = None;
                            }
                            Err(std::sync::mpsc::TryRecvError::Empty) => {}
                        }
                    }
                    if self.draft_certificate_import.is_some()
                        || self.draft_certificate_unlock.is_some()
                    {
                        ui.disable();
                    }
                        let env_registry = self.appearance.env_registry().clone();
                        self.vault.ensure_named_credentials_loaded();
                        let named_creds = self.vault.named_credentials().to_vec();
                        let stale_cred_id = self
                            .draft
                            .credential_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|cid| !cid.is_empty() && !named_creds.iter().any(|c| c.id == *cid))
                            .map(str::to_owned);
                        ui_widgets::resizable_columns(ui, "ssh-profile-settings", 2, |panels| {
                        let ui = &mut panels[0];
                        egui::Frame::none()
                            .inner_margin(egui::Margin {
                                right: 12.0,
                                ..Default::default()
                            })
                            .show(ui, |ui| {
                                let fields = render_ssh_profile_fields(
                                    ui,
                                    &mut self.draft,
                                    &mut self.draft_password,
                                    &mut self.draft_password_changed,
                                    self.draft_certificate_file.is_some(),
                                    &self.macros,
                                    self.appearance.accent(),
                                );
                                env_labels::selector_field(
                                    ui,
                                    "ssh-draft-environment",
                                    &mut self.draft.environment,
                                    &env_registry,
                                );
                                if !named_creds.is_empty() || stale_cred_id.is_some() {
                                    let format_named_cred =
                                        |cred: &vault::NamedCredentialMeta| -> String {
                                            let mut text = if cred.username.trim().is_empty() {
                                                cred.label.clone()
                                            } else {
                                                format!("{} ({})", cred.label, cred.username)
                                            };
                                            if self.vault.is_rejected(&cred.id) {
                                                text.push_str(&format!(
                                                    " [{}]",
                                                    crate::i18n::text("msg.fbb2cdeebb417c04")
                                                ));
                                            }
                                            text
                                        };
                                    let selected_cred_rejected = self
                                        .draft
                                        .credential_id
                                        .as_deref()
                                        .is_some_and(|cid| self.vault.is_rejected(cid));
                                    ui_widgets::connection_field(
                                        ui,
                                        crate::i18n::text("msg.e41e73414f047ba2"),
                                        false,
                                        |ui| {
                                            let selected_label = if stale_cred_id.is_some() {
                                                crate::i18n::text("msg.5a86e5d090b0143a").to_owned()
                                            } else {
                                                self.draft
                                                    .credential_id
                                                    .as_deref()
                                                    .and_then(|cid| {
                                                        named_creds
                                                            .iter()
                                                            .find(|c| c.id == cid)
                                                            .map(format_named_cred)
                                                    })
                                                    .unwrap_or_else(|| {
                                                        crate::i18n::text("msg.43e5ab70f691a6a6")
                                                            .to_owned()
                                                    })
                                            };
                                            egui::ComboBox::from_id_salt("ssh-draft-named-cred")
                                                .selected_text(selected_label)
                                                .width(ui.available_width().max(110.0))
                                                .show_ui(ui, |ui| {
                                                    if ui
                                                        .selectable_value(
                                                            &mut self.draft.credential_id,
                                                            None,
                                                            crate::i18n::text("msg.43e5ab70f691a6a6"),
                                                        )
                                                        .clicked()
                                                    {}
                                                    for cred in &named_creds {
                                                        let label = format_named_cred(cred);
                                                        if ui
                                                            .selectable_value(
                                                                &mut self.draft.credential_id,
                                                                Some(cred.id.clone()),
                                                                label,
                                                            )
                                                            .clicked()
                                                            && self.draft.user.trim().is_empty()
                                                        {
                                                            self.draft.user = cred.username.clone();
                                                        }
                                                    }
                                                });
                                        },
                                    );
                                    if selected_cred_rejected {
                                        ui.colored_label(
                                            egui::Color32::from_rgb(245, 190, 90),
                                            crate::i18n::text("msg.fd24f6992147f986"),
                                        );
                                    }
                                    if stale_cred_id.is_some() {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(245, 190, 90),
                                                crate::i18n::text("msg.5a86e5d090b0143a"),
                                            );
                                            if ui
                                                .small_button(crate::i18n::text(
                                                    "msg.404b41bf6230cad8",
                                                ))
                                                .clicked()
                                            {
                                                self.draft.credential_id = None;
                                            }
                                        });
                                    }
                                }
                                if let Some(error) = fields.error {
                                    self.error = error;
                                }
                                if fields.load_password {
                                    self.draft_password_changed = false;
                                    self.vault.request(&self.draft);
                                }
                                if fields.remove_certificate {
                                    self.draft_certificate_file = None;
                                }
                                if fields.key_file {
                                    self.pick_ssh_profile_file(ui, SshProfileFile::Key);
                                } else if fields.certificate_file {
                                    self.pick_ssh_profile_file(ui, SshProfileFile::Certificate);
                                }
                                ssh_options::ssh_fields(ui, &mut self.draft);
                                ssh_dialog::show_profile_extensions(
                                    ui,
                                    &mut self.draft,
                                    &mut self.ppk_import_state,
                                );
                            });

                        let ui = &mut panels[1];
                        ssh_options::browser_behavior(ui, &mut self.draft);
                        if ssh_options::terminal_fields(ui, &mut self.draft.options) {
                            self.pick_ssh_profile_file(ui, SshProfileFile::LogFolder);
                        }
                        egui::Frame::group(ui.style())
                            .inner_margin(10.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.strong(crate::i18n::text("msg.e4749fa13b9c4803"));
                                let logging = &mut self.draft.logging;
                                ui_widgets::connection_field(
                                    ui,
                                    crate::i18n::text("msg.28f1fe6a8f764487"),
                                    false,
                                    |ui| {
                                        let mode_text = match logging.mode {
                                            terminal_log::LogMode::FollowGlobal => crate::i18n::text(
                                                terminal_log::phrases::MODE_FOLLOW_GLOBAL,
                                            ),
                                            terminal_log::LogMode::Always => {
                                                crate::i18n::text(terminal_log::phrases::MODE_ALWAYS)
                                            }
                                            terminal_log::LogMode::Never => {
                                                crate::i18n::text(terminal_log::phrases::MODE_NEVER)
                                            }
                                        };
                                        egui::ComboBox::from_id_salt("ssh-draft-log-mode")
                                            .selected_text(mode_text)
                                            .width(ui.available_width().max(120.0))
                                            .show_ui(ui, |ui| {
                                                for (mode, key) in [
                                                    (
                                                        terminal_log::LogMode::FollowGlobal,
                                                        terminal_log::phrases::MODE_FOLLOW_GLOBAL,
                                                    ),
                                                    (
                                                        terminal_log::LogMode::Always,
                                                        terminal_log::phrases::MODE_ALWAYS,
                                                    ),
                                                    (
                                                        terminal_log::LogMode::Never,
                                                        terminal_log::phrases::MODE_NEVER,
                                                    ),
                                                ] {
                                                    ui.selectable_value(
                                                        &mut logging.mode,
                                                        mode,
                                                        crate::i18n::text(key),
                                                    );
                                                }
                                            });
                                    },
                                );
                                ui_widgets::connection_field(
                                    ui,
                                    crate::i18n::text("msg.ddecf86b2073d4af"),
                                    false,
                                    |ui| {
                                        let fmt_text = match logging.format {
                                            terminal_log::LogFormat::Plain => {
                                                crate::i18n::text(terminal_log::phrases::FORMAT_PLAIN)
                                            }
                                            terminal_log::LogFormat::Raw => {
                                                crate::i18n::text(terminal_log::phrases::FORMAT_RAW)
                                            }
                                        };
                                        egui::ComboBox::from_id_salt("ssh-draft-log-format")
                                            .selected_text(fmt_text)
                                            .width(ui.available_width().max(120.0))
                                            .show_ui(ui, |ui| {
                                                for (fmt, key) in [
                                                    (
                                                        terminal_log::LogFormat::Plain,
                                                        terminal_log::phrases::FORMAT_PLAIN,
                                                    ),
                                                    (
                                                        terminal_log::LogFormat::Raw,
                                                        terminal_log::phrases::FORMAT_RAW,
                                                    ),
                                                ] {
                                                    ui.selectable_value(
                                                        &mut logging.format,
                                                        fmt,
                                                        crate::i18n::text(key),
                                                    );
                                                }
                                            });
                                    },
                                );
                                ui_widgets::connection_field(
                                    ui,
                                    crate::i18n::text("msg.8e40fd8371800b61"),
                                    false,
                                    |ui| {
                                        let ts_text = match logging.timestamps {
                                            terminal_log::TimestampMode::Off => crate::i18n::text(
                                                terminal_log::phrases::TIMESTAMPS_OFF,
                                            ),
                                            terminal_log::TimestampMode::Local => crate::i18n::text(
                                                terminal_log::phrases::TIMESTAMPS_LOCAL,
                                            ),
                                            terminal_log::TimestampMode::Utc => crate::i18n::text(
                                                terminal_log::phrases::TIMESTAMPS_UTC,
                                            ),
                                        };
                                        egui::ComboBox::from_id_salt("ssh-draft-log-timestamps")
                                            .selected_text(ts_text)
                                            .width(ui.available_width().max(120.0))
                                            .show_ui(ui, |ui| {
                                                for (ts, key) in [
                                                    (
                                                        terminal_log::TimestampMode::Off,
                                                        terminal_log::phrases::TIMESTAMPS_OFF,
                                                    ),
                                                    (
                                                        terminal_log::TimestampMode::Local,
                                                        terminal_log::phrases::TIMESTAMPS_LOCAL,
                                                    ),
                                                    (
                                                        terminal_log::TimestampMode::Utc,
                                                        terminal_log::phrases::TIMESTAMPS_UTC,
                                                    ),
                                                ] {
                                                    ui.selectable_value(
                                                        &mut logging.timestamps,
                                                        ts,
                                                        crate::i18n::text(key),
                                                    );
                                                }
                                            });
                                    },
                                );
                                ui_widgets::connection_field(
                                    ui,
                                    crate::i18n::text("msg.27c27bb87afa83ba"),
                                    false,
                                    |ui| {
                                        let pol_text = match logging.existing_policy {
                                            terminal_log::ExistingLogPolicy::NewNumbered => {
                                                crate::i18n::text(
                                                    terminal_log::phrases::POLICY_NEW_NUMBERED,
                                                )
                                            }
                                            terminal_log::ExistingLogPolicy::SafeAppend => {
                                                crate::i18n::text(
                                                    terminal_log::phrases::POLICY_SAFE_APPEND,
                                                )
                                            }
                                        };
                                        egui::ComboBox::from_id_salt("ssh-draft-log-policy")
                                            .selected_text(pol_text)
                                            .width(ui.available_width().max(120.0))
                                            .show_ui(ui, |ui| {
                                                for (pol, key) in [
                                                    (
                                                        terminal_log::ExistingLogPolicy::NewNumbered,
                                                        terminal_log::phrases::POLICY_NEW_NUMBERED,
                                                    ),
                                                    (
                                                        terminal_log::ExistingLogPolicy::SafeAppend,
                                                        terminal_log::phrases::POLICY_SAFE_APPEND,
                                                    ),
                                                ] {
                                                    ui.selectable_value(
                                                        &mut logging.existing_policy,
                                                        pol,
                                                        crate::i18n::text(key),
                                                    );
                                                }
                                            });
                                    },
                                );
                                ui_widgets::connection_field(
                                    ui,
                                    crate::i18n::text("msg.2f95b86f3d8411af"),
                                    false,
                                    |ui| {
                                        ui.add(
                                            egui::DragValue::new(&mut logging.rotate_mb)
                                                .range(0..=10_000),
                                        );
                                    },
                                );
                                ui_widgets::connection_field(
                                    ui,
                                    crate::i18n::text("msg.9c6418517a413342"),
                                    false,
                                    |ui| {
                                        ui_widgets::pasteable_singleline(
                                            ui,
                                            egui::TextEdit::singleline(&mut logging.template),
                                        );
                                    },
                                );
                                ui.checkbox(
                                    &mut logging.lock_input_on_log_failure,
                                    crate::i18n::text("msg.7c379934b56d07d7"),
                                );
                            });
                        egui::Frame::group(ui.style())
                            .inner_margin(12.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.heading(crate::i18n::text("msg.c7ac9a340921ab21"));
                                ui.label(crate::i18n::text("msg.a32cbfa9d919f79c"));
                                let a = &mut self.draft.algorithms;
                                ssh_algorithm_picker(
                                    ui,
                                    crate::i18n::text("msg.2dc15cfdf25f3ad1"),
                                    &mut a.ciphers,
                                    "cipher",
                                    crate::i18n::text("msg.89307e9572e9e189"),
                                );
                                ssh_algorithm_picker(
                                    ui,
                                    crate::i18n::text("msg.04e2034738a1598a"),
                                    &mut a.key_exchange,
                                    "kex",
                                    crate::i18n::text("msg.182f2835f62cbef0"),
                                );
                                ssh_algorithm_picker(
                                    ui,
                                    crate::i18n::text("msg.6d08cdc729f4c2d6"),
                                    &mut a.macs,
                                    "mac",
                                    crate::i18n::text("msg.3a8d3aeda1a2cf52"),
                                );
                                ssh_algorithm_picker(
                                    ui,
                                    crate::i18n::text("msg.e4481b520484b052"),
                                    &mut a.host_keys,
                                    "HostKeyAlgorithms",
                                    crate::i18n::text("msg.97323c0003a1fc1b"),
                                );
                                ssh_algorithm_picker(
                                    ui,
                                    crate::i18n::text("msg.57213fbb6283dce9"),
                                    &mut a.public_keys,
                                    "PubkeyAcceptedAlgorithms",
                                    crate::i18n::text("msg.1ba16bfd6e0c4e41"),
                                );
                            });
                        ui.group(|ui| {
                            ui.set_width(ui.available_width());
                            ui.heading(crate::i18n::text("msg.c77cc046b6b114df"));
                            let mut enabled = self.draft.file_proxy.is_some();
                            if ui
                                .checkbox(&mut enabled, crate::i18n::text("msg.84c367efbcce357c"))
                                .changed()
                            {
                                self.draft.file_proxy = enabled.then(ssh_proxy::Proxy::default);
                                self.draft.terminal_proxy = enabled;
                            }
                            if let Some(proxy) = &mut self.draft.file_proxy {
                                ui.horizontal_wrapped(|ui| {
                                    let previous_kind = proxy.kind;
                                    egui::ComboBox::from_id_salt("ssh-file-proxy")
                                        .selected_text(proxy.kind.label())
                                        .show_ui(ui, |ui| {
                                            for kind in [
                                                ssh_proxy::Kind::Http,
                                                ssh_proxy::Kind::Socks4,
                                                ssh_proxy::Kind::Socks4a,
                                                ssh_proxy::Kind::Socks5,
                                                ssh_proxy::Kind::Telnet,
                                                ssh_proxy::Kind::LocalCommand,
                                                ssh_proxy::Kind::SshForward,
                                                ssh_proxy::Kind::SshCommand,
                                            ] {
                                                ui.selectable_value(
                                                    &mut proxy.kind,
                                                    kind,
                                                    kind.label(),
                                                );
                                            }
                                        });
                                    if proxy.kind.is_ssh() && !previous_kind.is_ssh() {
                                        proxy.port = 22;
                                    }
                                    if proxy.kind == ssh_proxy::Kind::Telnet
                                        && previous_kind != ssh_proxy::Kind::Telnet
                                    {
                                        proxy.port = 23;
                                    }
                                    if proxy.kind != ssh_proxy::Kind::LocalCommand {
                                        ui_widgets::pasteable_singleline_with_id(
                                            ui,
                                            ui.make_persistent_id("ssh-file-proxy-host"),
                                            egui::TextEdit::singleline(&mut proxy.host)
                                                .hint_text(crate::i18n::text(
                                                    "msg.ef480d15ab4e95b6",
                                                ))
                                                .desired_width(
                                                    (ui.available_width() - 100.).max(40.),
                                                ),
                                        );
                                        ui.add(
                                            egui::DragValue::new(&mut proxy.port).range(1..=65535),
                                        );
                                    }
                                });
                                if proxy.kind == ssh_proxy::Kind::LocalCommand {
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.d638ffc48f8c4aca"),
                                    );
                                    ui_widgets::pasteable_singleline(
                                        ui,
                                        egui::TextEdit::singleline(&mut proxy.program)
                                            .hint_text(crate::i18n::text("msg.9109ce9a3cd85b47")),
                                    );
                                    ui.small(crate::i18n::text("msg.4517dcf86185ee25"));
                                    let mut remove = None;
                                    for (index, argument) in proxy.arguments.iter_mut().enumerate()
                                    {
                                        ui.push_id(("command-proxy-argument", index), |ui| {
                                            ui.horizontal(|ui| {
                                                ui_widgets::pasteable_singleline_with_id(
                                                    ui,
                                                    ui.make_persistent_id((
                                                        "command-proxy-argument-input",
                                                        index,
                                                    )),
                                                    egui::TextEdit::singleline(argument)
                                                        .desired_width(
                                                            (ui.available_width() - 160.).max(40.),
                                                        ),
                                                );
                                                if ui
                                                    .small_button(crate::i18n::text(
                                                        "msg.1ba6f85347b14ed0",
                                                    ))
                                                    .clicked()
                                                {
                                                    remove = Some(index);
                                                }
                                            });
                                        });
                                    }
                                    if let Some(index) = remove {
                                        proxy.arguments.remove(index);
                                    }
                                    if ui
                                        .add_enabled(
                                            proxy.arguments.len() < 64,
                                            egui::Button::new(crate::i18n::text(
                                                "msg.307a373a38523411",
                                            )),
                                        )
                                        .clicked()
                                    {
                                        proxy.arguments.push(String::new());
                                    }
                                    ui.small(crate::i18n::text("msg.986df3079421d1c7"));
                                    ui.small(crate::i18n::text("msg.18f0911054d204a6"));
                                } else if proxy.kind == ssh_proxy::Kind::Telnet {
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.88d8c0e9c59c3798"),
                                    );
                                    ui_widgets::pasteable_multiline(
                                        ui,
                                        egui::TextEdit::multiline(&mut proxy.telnet_command)
                                            .desired_rows(2)
                                            .char_limit(4096)
                                            .hint_text(r"connect %h %p\r\n"),
                                    );
                                    ui.small(crate::i18n::text("msg.2bb43ad41654b7da"));
                                    ui.small(crate::i18n::text("msg.905bd7db525ff9a6"));
                                } else if proxy.kind.is_ssh() {
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.e435bde557666b7a"),
                                    );
                                    ui_widgets::pasteable_singleline(
                                        ui,
                                        egui::TextEdit::singleline(&mut proxy.ssh_user),
                                    );
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.9b0f7b75c943e91f"),
                                    );
                                    ui_widgets::pasteable_singleline(
                                        ui,
                                        egui::TextEdit::singleline(&mut proxy.ssh_key),
                                    );
                                    ui.small(crate::i18n::text("msg.a05de61bd2ac3cad"));
                                    if proxy.kind == ssh_proxy::Kind::SshCommand {
                                        crate::ui_widgets::field_label(
                                            ui,
                                            crate::i18n::text("msg.a26413b50a0c18d5"),
                                        );
                                        ui_widgets::pasteable_multiline(
                                            ui,
                                            egui::TextEdit::multiline(&mut proxy.ssh_command)
                                                .desired_rows(2)
                                                .char_limit(8192)
                                                .hint_text("nc %h %p"),
                                        );
                                        ui.small(crate::i18n::text("msg.441cb1c25968c4f8"));
                                    } else {
                                        ui.small(crate::i18n::text("msg.17e672e5cc00e003"));
                                    }
                                } else {
                                    ui.small(crate::i18n::text("msg.3c3c43f9912cb76d"));
                                }
                                if matches!(
                                    proxy.kind,
                                    ssh_proxy::Kind::Socks4 | ssh_proxy::Kind::Socks4a
                                ) {
                                    ui.small(if proxy.kind == ssh_proxy::Kind::Socks4a {
                                        crate::i18n::text("msg.de9decc74a7d3724")
                                    } else {
                                        crate::i18n::text("msg.856108ee7651d728")
                                    });
                                }
                                ui.checkbox(
                                    &mut self.draft.terminal_proxy,
                                    crate::i18n::text("msg.e18577dac3cb7a06"),
                                )
                                .on_hover_text(crate::i18n::text("msg.676d6990e95a371b"));
                            }
                        });
                        ui.checkbox(
                            &mut self.draft.offer_reconnect,
                            crate::i18n::text("msg.361f8adc8769ad22"),
                        );
                    });
                    if let Some(response) = ui
                        .memory(|memory| memory.focused())
                        .and_then(|id| ui.ctx().read_response(id))
                        .filter(|response| response.gained_focus() && !ui.clip_rect().contains_rect(response.rect))
                    {
                        ui.scroll_to_rect(response.rect, None);
                    }
                    if !self.draft_error.is_empty() {
                        ui_widgets::error_notification(ui, &self.draft_error);
                    }
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            self.dialog = false;
                            self.editing_session = None;
                            self.draft_error.clear();
                            self.draft_password = zeroize::Zeroizing::new(String::new());
                            self.draft_password_changed = false;
                            self.ppk_import_state.clear();
                        }
                        let draft_valid = self.draft.validate_endpoint().is_ok()
                            && self.draft.validate_file_proxy().is_ok()
                            && self.draft.options.validate().is_ok()
                            && ssh_dialog::validate_profile_extensions(
                                &self.draft,
                                &self.ppk_import_state,
                            )
                            .is_ok()
                            && self.profile_picker.is_none();
                        let draft_has_changes = self
                            .editing_session
                            .and_then(|idx| self.sessions.get(idx))
                            .map_or(true, |saved| *saved != self.draft)
                            || self.draft_password_changed
                            || self.draft_certificate_file.is_some()
                            || self.ppk_import_state.totp_dirty;
                        if ui_widgets::profile_save_button(
                            ui,
                            self.editing_session.is_some(),
                            crate::i18n::text("msg.45c18dd6b9035529"),
                            draft_valid && draft_has_changes,
                        ) {
                            self.draft_error.clear();
                            if let Err(error) = self.start_save_ssh_profile() {
                                self.draft_error = format!("{error:#}");
                            }
                        }
                        if ui
                            .add_enabled(
                                draft_valid,
                                crate::ui_widgets::primary_button(
                                    ui,
                                    crate::i18n::text("msg.36b4c0b07f08c596"),
                                ),
                            )
                            .clicked()
                        {
                            self.draft_error.clear();
                            let mut profile_to_open = self.draft.clone();
                            profile_to_open.apply_connection_defaults();
                            if profile_to_open.name.trim().is_empty() {
                                profile_to_open.name = profile_to_open.host.clone();
                            }
                            let save_ok = if draft_has_changes {
                                match self.start_save_ssh_profile() {
                                    Ok(()) => true,
                                    Err(error) => {
                                        self.draft_error = format!("{error:#}");
                                        false
                                    }
                                }
                            } else {
                                self.dialog = false;
                                self.editing_session = None;
                                self.draft_password = zeroize::Zeroizing::new(String::new());
                                self.draft_password_changed = false;
                                self.ppk_import_state.clear();
                                true
                            };
                            if save_ok {
                                if !self.dialog {
                                    self.open(Some(profile_to_open));
                                } else if self.draft_certificate_import.is_some()
                                    || self.draft_certificate_unlock.is_some()
                                {
                                    self.connect_after_certificate_import = true;
                                }
                            }
                        }
                        let testing = self.draft_connection_test.is_some();
                        let can_test = !testing
                            && self.draft.validate_endpoint().is_ok()
                            && !self.draft.user.trim().is_empty();
                        let test_label = if testing {
                            crate::i18n::text("msg.57c8c4bbbf75645b")
                        } else {
                            crate::i18n::text("msg.f938a731f61dc215")
                        };
                        let test_button = egui::Button::new(test_label);
                        if ui
                            .add_enabled(can_test, if can_test { test_button } else { test_button.sense(egui::Sense::hover()) })
                            .on_hover_text(crate::i18n::text("msg.14d067995f384174"))
                            .clicked()
                        {
                            self.draft_error.clear();
                            let mut profile_to_test = self.draft.clone();
                            profile_to_test.apply_connection_defaults();
                            let host = profile_to_test.host.trim().to_owned();
                            let port = profile_to_test.port;
                            let password = if !self.draft_password.is_empty() {
                                self.draft_password.clone()
                            } else {
                                self.files.login_password(&profile_to_test)
                            };
                            let agent_socket = self.ssh_agent.socket().map(std::path::Path::to_owned);
                            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                            let worker_stop = std::sync::Arc::clone(&stop);
                            let (send, result) = std::sync::mpsc::channel();
                            self.draft_connection_test = Some((host, port, stop, result));
                            let ctx = ui.ctx().clone();
                            std::thread::spawn(move || {
                                let outcome = sftp::test_ssh_connection(
                                    &profile_to_test,
                                    password,
                                    agent_socket.as_deref(),
                                    worker_stop,
                                )
                                .map_err(|error| format!("{error:#}"));
                                let _ = send.send(outcome);
                                ctx.request_repaint();
                            });
                        }
                    });
                });
            self.dialog &= open;
            if !open {
                self.editing_session = None;
                self.draft_password = zeroize::Zeroizing::new(String::new());
                self.draft_password_changed = false;
            }
        }
        if !self.dialog {
            self.draft_error.clear();
            if let Some((_, _, stop, _)) = self.draft_connection_test.take() {
                stop.store(true, std::sync::atomic::Ordering::Release);
            }
            self.profile_picker = None;
            self.draft_certificate_file = None;
            self.draft_certificate_import = None;
            self.draft_certificate_unlock = None;
            self.draft_password = zeroize::Zeroizing::new(String::new());
            self.draft_password_changed = false;
            self.ppk_import_state.clear();
            self.connect_after_certificate_import = false;
        } else if let Some(job) = &self.draft_certificate_import {
            use std::sync::mpsc::TryRecvError;
            match job.try_recv() {
                Ok(result) => {
                    self.draft_certificate_import = None;
                    match result {
                        Ok(id) => {
                            self.draft.vault_certificate = Some(id);
                            self.draft.certificate.clear();
                            self.draft_certificate_file = None;
                            let should_connect =
                                std::mem::take(&mut self.connect_after_certificate_import);
                            let mut profile_to_open = self.draft.clone();
                            profile_to_open.apply_connection_defaults();
                            if profile_to_open.name.trim().is_empty() {
                                profile_to_open.name = profile_to_open.host.clone();
                            }
                            match self.save_ssh_profile() {
                                Ok(()) => {
                                    if should_connect {
                                        self.open(Some(profile_to_open));
                                    }
                                }
                                Err(error) => self.error = format!("{error:#}"),
                            }
                        }
                        Err(error) => {
                            self.connect_after_certificate_import = false;
                            self.error = format!("{error:#}");
                        }
                    }
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(25));
                }
                Err(TryRecvError::Disconnected) => {
                    self.draft_certificate_import = None;
                    self.connect_after_certificate_import = false;
                    self.error = crate::i18n::text("msg.3d972afae77b6ef3").into();
                }
            }
        }
        self.review_workspace_shutdown(ctx);
        self.observe_workspace(ctx);
        if let Some(error) = self.workspace_tabs.poll_pinned_error() {
            self.error = error;
        }
        if let Some(broker) = &mut self.file_picker_broker {
            broker.update(ctx);
        }
        if !self.error.is_empty() {
            self.message_log.push(std::mem::take(&mut self.error));
        }
        self.rdp.collect_errors(&mut self.connection_error_log);
        self.vnc.collect_errors(&mut self.connection_error_log);
        self.ftp.collect_errors(&mut self.connection_error_log);
        self.s3.collect_errors(&mut self.connection_error_log);
        self.network_shares
            .collect_errors(&mut self.connection_error_log);
        self.files.collect_errors(&mut self.connection_error_log);
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        self.app_update.collect_logs(&mut self.connection_error_log);
        self.connection_error_log.show(ctx);
        self.message_log.notify(ctx);
        if !self.ssh_preflights.is_empty() {
            let lines: Vec<String> = self
                .ssh_preflights
                .iter()
                .map(|(name, endpoint, _)| format!("Connecting to {name} ({endpoint})..."))
                .collect();
            egui::Area::new(egui::Id::new("ssh-connecting-log-overlay"))
                .order(egui::Order::Foreground)
                .interactable(false)
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -32.0))
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.vertical(|ui| {
                                for line in &lines {
                                    ui.monospace(line);
                                }
                            });
                        });
                    });
                });
        }
        crate::ui_widgets::show_notifications(ctx);
        if hide_to_tray && !self.confirm_application_exit && self.tray.is_some() {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(false));
        }
    }
}

fn paint_ssh_connect_screen(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    font: &egui::FontId,
    lines: &[String],
    connecting: bool,
) {
    ui.painter()
        .with_clip_rect(rect)
        .rect_filled(rect, 0.0, Color32::BLACK);
    let pad = 12.0;
    let inner = rect.shrink(pad);
    if inner.width() <= 1.0 || inner.height() <= 1.0 {
        return;
    }
    let soft_green = Color32::from_rgb(92, 184, 116);
    let accent_green = Color32::from_rgb(138, 224, 156);
    let text_lines: Vec<String> = if lines.is_empty() {
        vec!["Connecting...".into()]
    } else {
        lines.to_vec()
    };
    let show_blink_cursor = connecting && ((ui.input(|i| i.time) * 2.0) as i64) % 2 == 0;
    if connecting {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(350));
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = inner.width().max(40.0);
    for (idx, line) in text_lines.iter().enumerate() {
        let color = if line.starts_with("ERROR:") {
            accent_green
        } else {
            soft_green
        };
        let mut text = line.clone();
        if idx + 1 < text_lines.len() {
            text.push('\n');
        }
        job.append(
            &text,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color,
                line_height: Some(font.size * 1.3),
                ..Default::default()
            },
        );
    }
    let full_text = text_lines.join("\n");
    ui.allocate_new_ui(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
        |ui| {
            ui.set_clip_rect(inner);
            egui::ScrollArea::vertical()
                .id_salt(ui.id().with("ssh-connect-log-scroll"))
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let response = ui.add(egui::Label::new(job).selectable(true));
                    if show_blink_cursor {
                        ui.painter().text(
                            egui::pos2(response.rect.left(), response.rect.bottom() + 2.0),
                            egui::Align2::LEFT_TOP,
                            "_",
                            font.clone(),
                            accent_green,
                        );
                    }
                    response.context_menu(|ui| {
                        crate::ui_widgets::configure_singleline_menu(ui);
                        if ui
                            .add(
                                egui::Button::new(crate::i18n::text("msg.1ecddf40bfeb28ab"))
                                    .shortcut_text("Ctrl+C"),
                            )
                            .clicked()
                        {
                            ui.close_menu();
                            crate::ui_widgets::copy_text_with_toast(ui.ctx(), full_text.clone());
                        }
                    });
                });
        },
    );
}

#[derive(Clone, Debug)]
struct SshContextMenuState {
    pos: egui::Pos2,
    submenu_open: bool,
    submenu_height: Option<f32>,
    last_main_rect: Option<egui::Rect>,
    last_sub_rect: Option<egui::Rect>,
}

#[derive(Clone, Copy, Default)]
struct TerminalMenuCaps {
    can_reconnect: bool,
    has_custom_zoom: bool,
    has_history_dir: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum SshContextAction {
    Copy,
    Paste,
    PasteWithPreview,
    OpenTerminalInputSettings,
    SelectAll,
    Find,
    ClearBuffer,
    Reconnect,
    ResetZoom,
    OpenCommandHistory,
    ToggleFoldBlock(usize),
    CopyLastCommandOutput,
    SendLastOutputToAi,
    UnlockVault,
    CreatePassword(Option<egui::Pos2>),
    EditPassword(String, String, Option<egui::Pos2>),
    InsertPassword(String, Option<egui::Pos2>),
    DeletePassword(String, String),
    DeployPublicKey,
}

fn copyable_small(ui: &mut egui::Ui, display: &str, copy_value: &str) {
    let label = ui.add(
        egui::Label::new(egui::RichText::new(display).small())
            .selectable(true)
            .sense(egui::Sense::click()),
    );
    label.context_menu(|ui| {
        crate::ui_widgets::configure_singleline_menu(ui);
        if ui
            .add_enabled(
                !copy_value.is_empty(),
                egui::Button::new(crate::i18n::text("msg.ac848ea8ff2381e6")),
            )
            .clicked()
        {
            ui_widgets::copy_text_with_toast(ui.ctx(), copy_value.to_owned());
            ui.close_menu();
        }
    });
}

fn is_raw_ssh_auth_failure(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("permission denied")
        || lower.contains("authentication failed")
        || lower.contains("too many authentication")
        || lower.contains("auth fail")
        || lower.contains("session(-16)")
        || lower.contains("session(-17)")
        || lower.contains("session(-18)")
        || lower.contains("session(-19)")
}

fn is_localized_ssh_auth_failure(localized: &str) -> bool {
    [
        "msg.114492657339a0cb",
        "msg.2b2fc1f4ae1a5c4c",
        "msg.2e4ddfc0eddf216e",
        "msg.93b26e8ce8569c2e",
    ]
    .iter()
    .any(|key| {
        let phrase = crate::i18n::text(key);
        !phrase.is_empty() && localized.contains(phrase)
    })
}

fn set_ssh_context_menu_style(style: &mut egui::Style) {
    style.spacing.button_padding = egui::vec2(6.0, 2.0);
    style.visuals.widgets.active.bg_stroke = egui::Stroke::NONE;
    style.visuals.widgets.hovered.bg_stroke = egui::Stroke::NONE;
    style.visuals.widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    style.visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
}

fn pointer_moving_towards_rect(ctx: &egui::Context, rect: Option<egui::Rect>) -> bool {
    let Some(rect) = rect else {
        return false;
    };
    ctx.input(|i| {
        let Some(pos) = i.pointer.hover_pos() else {
            return false;
        };
        let expanded = rect.expand(6.0);
        let delta = i.pointer.delta();
        if delta.length_sq() > 0.0 && expanded.intersects_ray(pos, delta.normalized()) {
            return true;
        }
        if i.pointer.is_still() {
            return false;
        }
        expanded.intersects_ray(pos, i.pointer.direction().normalized())
    })
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn show_ssh_terminal_context_menu(
    ctx: &egui::Context,
    terminal_id: u64,
    response: &egui::Response,
    selection: Option<&str>,
    can_write_ssh: bool,
    has_profile: bool,
    vault_unlocked: bool,
    vault_may_exist: bool,
    saved_passwords: &[vault::SshTerminalPasswordEntry],
) -> Option<SshContextAction> {
    show_ssh_terminal_context_menu_with_osc133(
        ctx,
        terminal_id,
        response,
        selection,
        can_write_ssh,
        has_profile,
        vault_unlocked,
        vault_may_exist,
        saved_passwords,
        false,
        false,
        None,
        TerminalMenuCaps::default(),
    )
}

#[allow(clippy::too_many_arguments)]
fn show_ssh_terminal_context_menu_with_osc133(
    ctx: &egui::Context,
    terminal_id: u64,
    response: &egui::Response,
    selection: Option<&str>,
    can_write_ssh: bool,
    has_profile: bool,
    vault_unlocked: bool,
    vault_may_exist: bool,
    saved_passwords: &[vault::SshTerminalPasswordEntry],
    has_last_output: bool,
    can_send_output_to_ai: bool,
    fold_action: Option<(usize, bool)>,
    caps: TerminalMenuCaps,
) -> Option<SshContextAction> {
    let state_id = egui::Id::new(("ssh-terminal-context-menu", terminal_id));
    let mut state = ctx.data(|d| d.get_temp::<SshContextMenuState>(state_id));
    let mut opened_this_frame = false;

    if response.secondary_clicked() {
        let pos = response
            .interact_pointer_pos()
            .or_else(|| ctx.input(|i| i.pointer.latest_pos()))
            .unwrap_or_else(|| response.rect.center());
        let prev_height = state.as_ref().and_then(|s| s.submenu_height);
        state = Some(SshContextMenuState {
            pos,
            submenu_open: false,
            submenu_height: prev_height,
            last_main_rect: None,
            last_sub_rect: None,
        });
        opened_this_frame = true;
    }

    let Some(mut menu) = state else {
        return None;
    };

    let screen = ctx.screen_rect();
    let max_menu_width = (screen.width() - 24.0).max(220.0);
    let mut main_items: Vec<(&str, &str)> = vec![
        (i18n::text("msg.1ecddf40bfeb28ab"), "Ctrl+Shift+C"),
        (i18n::text("msg.ec79f4d0c884351f"), "Ctrl+Shift+V"),
        (i18n::text("msg.ee8c7e7be0d059a0"), ""),
        (i18n::text("msg.694df0097fdefe5a"), ""),
        (i18n::text("msg.be6156b8e4de367a"), "Ctrl+Shift+F"),
        (i18n::text("msg.780f44206744957d"), ""),
        (i18n::text("msg.b40f0749a6635a64"), "Ctrl+0"),
        (i18n::text("msg.21cb4ddb6fa82eaf"), ""),
    ];
    if let Some((_, is_folded)) = fold_action {
        let key = if is_folded {
            "msg.5333838335873b6e"
        } else {
            "msg.54409625fa426a98"
        };
        main_items.push((i18n::text(key), ""));
    }
    if has_last_output {
        main_items.push((i18n::text("msg.267e9439ef6109bb"), ""));
        if can_send_output_to_ai {
            main_items.push((i18n::text("msg.7dbac1f84836568d"), ""));
        }
    }
    if has_profile {
        main_items.push((i18n::text("msg.be9411acdddb7b9c"), "▸"));
        if crate::enterprise_policy::current().allow_ssh {
            main_items.push((i18n::text("msg.405203f2169d9221"), ""));
        }
    }
    if caps.has_history_dir {
        main_items.push((i18n::text("msg.1bf90a590a0b3005"), "Alt+Shift+H"));
    }
    if caps.can_reconnect {
        main_items.push((i18n::text("msg.f5f84b959a73999f"), ""));
    }
    let main_menu_width = ui_widgets::measure_ctx_menu_width(
        ctx,
        &main_items,
        36.0,
        220.0,
        max_menu_width,
    );
    let sub_menu_width = ui_widgets::measure_ctx_menu_width(
        ctx,
        &[(i18n::text("msg.e2be34974ae4f610"), "")],
        36.0,
        248.0,
        max_menu_width,
    );
    let mut action: Option<SshContextAction> = None;
    let mut close_all = false;
    let mut any_item_active = false;
    let mut pwd_btn_rect: Option<egui::Rect> = None;
    let mut row_h = 28.0_f32;
    let mut hovered_other_main_item = false;
    let menu_frame = ui_widgets::menu_popup_frame(&ctx.style());
    let menu_frame_margin = menu_frame.total_margin().sum();

    let main_area_id = egui::Id::new(("ssh-terminal-context-main", terminal_id));
    let main_area = egui::Area::new(main_area_id)
        .kind(egui::UiKind::Menu)
        .order(egui::Order::Foreground)
        .fixed_pos(menu.pos)
        .default_width(main_menu_width)
        .constrain_to(screen.shrink(4.0))
        .sense(egui::Sense::hover())
        .show(ctx, |ui| {
            set_ssh_context_menu_style(ui.style_mut());
            ui_widgets::configure_singleline_menu(ui);
            ui_widgets::menu_popup_frame(ui.style()).show(ui, |ui| {
                ui.set_width(main_menu_width);
                row_h = ui.spacing().interact_size.y.max(24.0) + ui.spacing().item_spacing.y;
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    let copy_resp = ui.add_enabled(
                        selection.is_some(),
                        egui::Button::new(i18n::text("msg.1ecddf40bfeb28ab"))
                            .shortcut_text("Ctrl+Shift+C"),
                    );
                    if copy_resp.clicked() {
                        action = Some(SshContextAction::Copy);
                        close_all = true;
                    }
                    let paste_resp = ui.add_enabled(
                        can_write_ssh,
                        egui::Button::new(i18n::text("msg.ec79f4d0c884351f"))
                            .shortcut_text("Ctrl+Shift+V"),
                    );
                    if paste_resp.clicked() {
                        action = Some(SshContextAction::Paste);
                        close_all = true;
                    }
                    let paste_preview_resp = ui.add_enabled(
                        can_write_ssh,
                        egui::Button::new(i18n::text("msg.ee8c7e7be0d059a0")),
                    );
                    if paste_preview_resp.clicked() {
                        action = Some(SshContextAction::PasteWithPreview);
                        close_all = true;
                    }
                    let select_all_resp = ui.button(i18n::text("msg.694df0097fdefe5a"));
                    if select_all_resp.clicked() {
                        action = Some(SshContextAction::SelectAll);
                        close_all = true;
                    }
                    ui.separator();
                    let find_resp = ui.add(
                        egui::Button::new(i18n::text("msg.be6156b8e4de367a"))
                            .shortcut_text("Ctrl+Shift+F"),
                    );
                    if find_resp.clicked() {
                        action = Some(SshContextAction::Find);
                        close_all = true;
                    }
                    let clear_resp = ui.button(i18n::text("msg.780f44206744957d"));
                    if clear_resp.clicked() {
                        action = Some(SshContextAction::ClearBuffer);
                        close_all = true;
                    }
                    let reset_zoom_resp = ui.add_enabled(
                        caps.has_custom_zoom,
                        egui::Button::new(i18n::text("msg.b40f0749a6635a64"))
                            .shortcut_text("Ctrl+0"),
                    );
                    if reset_zoom_resp.clicked() {
                        action = Some(SshContextAction::ResetZoom);
                        close_all = true;
                    }
                    if copy_resp.hovered()
                        || paste_resp.hovered()
                        || paste_preview_resp.hovered()
                        || select_all_resp.hovered()
                        || find_resp.hovered()
                        || clear_resp.hovered()
                        || reset_zoom_resp.hovered()
                    {
                        hovered_other_main_item = true;
                    }
                    if copy_resp.is_pointer_button_down_on()
                        || paste_resp.is_pointer_button_down_on()
                        || paste_preview_resp.is_pointer_button_down_on()
                        || select_all_resp.is_pointer_button_down_on()
                        || find_resp.is_pointer_button_down_on()
                        || clear_resp.is_pointer_button_down_on()
                        || reset_zoom_resp.is_pointer_button_down_on()
                    {
                        any_item_active = true;
                    }
                    if let Some((fold_row, is_folded)) = fold_action {
                        ui.separator();
                        let label_key = if is_folded {
                            "msg.5333838335873b6e"
                        } else {
                            "msg.54409625fa426a98"
                        };
                        let fold_btn = ui.button(i18n::text(label_key));
                        if fold_btn.hovered() {
                            hovered_other_main_item = true;
                        }
                        if fold_btn.is_pointer_button_down_on() {
                            any_item_active = true;
                        }
                        if fold_btn.clicked() {
                            action = Some(SshContextAction::ToggleFoldBlock(fold_row));
                            close_all = true;
                        }
                    }
                    if has_last_output {
                        ui.separator();
                        let copy_out = ui.button(i18n::text("msg.267e9439ef6109bb"));
                        if copy_out.hovered() {
                            hovered_other_main_item = true;
                        }
                        if copy_out.is_pointer_button_down_on() {
                            any_item_active = true;
                        }
                        if copy_out.clicked() {
                            action = Some(SshContextAction::CopyLastCommandOutput);
                            close_all = true;
                        }
                        if can_send_output_to_ai {
                            let send_ai = ui.button(i18n::text("msg.7dbac1f84836568d"));
                            if send_ai.hovered() {
                                hovered_other_main_item = true;
                            }
                            if send_ai.is_pointer_button_down_on() {
                                any_item_active = true;
                            }
                            if send_ai.clicked() {
                                action = Some(SshContextAction::SendLastOutputToAi);
                                close_all = true;
                            }
                        }
                    }
                    if has_profile || caps.has_history_dir {
                        ui.separator();
                        if has_profile {
                            let pwd_btn = ui
                                .add(
                                    egui::Button::new(i18n::text("msg.be9411acdddb7b9c"))
                                        .shortcut_text("▸"),
                                )
                                .on_hover_text(i18n::text("msg.1baf73fa26a70c67"));
                            pwd_btn_rect = Some(pwd_btn.rect);
                            
                            if pwd_btn.hovered() || pwd_btn.clicked() {
                                menu.submenu_open = true;
                            }
                            if pwd_btn.is_pointer_button_down_on() {
                                any_item_active = true;
                            }
                        }
                        if caps.has_history_dir {
                            let hist_btn = ui.add_enabled(
                                can_write_ssh,
                                egui::Button::new(i18n::text("msg.1bf90a590a0b3005"))
                                    .shortcut_text("Alt+Shift+H"),
                            );
                            if hist_btn.hovered() {
                                hovered_other_main_item = true;
                            }
                            if hist_btn.is_pointer_button_down_on() {
                                any_item_active = true;
                            }
                            if hist_btn.clicked() {
                                action = Some(SshContextAction::OpenCommandHistory);
                                close_all = true;
                            }
                        }
                        if has_profile && crate::enterprise_policy::current().allow_ssh {
                            let deploy_btn =
                                ui.button(i18n::text("msg.405203f2169d9221"));
                            if deploy_btn.hovered() {
                                hovered_other_main_item = true;
                            }
                            if deploy_btn.is_pointer_button_down_on() {
                                any_item_active = true;
                            }
                            if deploy_btn.clicked() {
                                action = Some(SshContextAction::DeployPublicKey);
                                close_all = true;
                            }
                        }
                    }
                    ui.separator();
                    let input_settings_btn = ui.button(i18n::text("msg.21cb4ddb6fa82eaf"));
                    if input_settings_btn.hovered() {
                        hovered_other_main_item = true;
                    }
                    if input_settings_btn.is_pointer_button_down_on() {
                        any_item_active = true;
                    }
                    if input_settings_btn.clicked() {
                        action = Some(SshContextAction::OpenTerminalInputSettings);
                        close_all = true;
                    }
                    if caps.can_reconnect {
                        ui.separator();
                        let reconnect_btn = ui.button(i18n::text("msg.f5f84b959a73999f"));
                        if reconnect_btn.hovered() {
                            hovered_other_main_item = true;
                        }
                        if reconnect_btn.is_pointer_button_down_on() {
                            any_item_active = true;
                        }
                        if reconnect_btn.clicked() {
                            action = Some(SshContextAction::Reconnect);
                            close_all = true;
                        }
                    }
                });
            });
        });
    let main_rect = main_area.response.rect;
    let pointer_in_prev_sub = ctx.input(|i| {
        i.pointer
            .hover_pos()
            .is_some_and(|p| menu.last_sub_rect.is_some_and(|r| r.expand(4.0).contains(p)))
    });
    if hovered_other_main_item
        && !pointer_in_prev_sub
        && !pointer_moving_towards_rect(ctx, menu.last_sub_rect)
    {
        menu.submenu_open = false;
    }

    let mut submenu_rect: Option<egui::Rect> = None;

    if menu.submenu_open && has_profile {
        if let Some(btn_rect) = pwd_btn_rect {
            let est_rows = 1usize
                + if !vault_unlocked && vault_may_exist {
                    1
                } else {
                    saved_passwords.len().min(15)
                };
            let est_height = menu.submenu_height.unwrap_or_else(|| {
                est_rows as f32 * row_h + menu_frame_margin.y + 14.0
            });
            let full_sub_width = sub_menu_width + menu_frame_margin.x;
            let (sub_top_left, max_scroll_h) = compute_ssh_passwords_submenu_top_left(
                main_rect,
                btn_rect,
                egui::vec2(full_sub_width, est_height),
                screen,
                row_h,
                menu_frame_margin,
            );
            let sub_area_id = egui::Id::new(("ssh-passwords-submenu-area", terminal_id));
            let sub_area = egui::Area::new(sub_area_id)
                .kind(egui::UiKind::Menu)
                .order(egui::Order::Foreground)
                .fixed_pos(sub_top_left)
                .default_width(sub_menu_width)
                .constrain_to(screen.shrink(4.0))
                .sense(egui::Sense::hover())
                .show(ctx, |ui| {
                    set_ssh_context_menu_style(ui.style_mut());
                    ui_widgets::configure_singleline_menu(ui);
                    ui_widgets::menu_popup_frame(ui.style()).show(ui, |ui| {
                        ui.set_width(sub_menu_width);
                        let create_resp = ui
                            .with_layout(
                                egui::Layout::top_down_justified(egui::Align::Min),
                                |ui| {
                                    ui.add_enabled(
                                        can_write_ssh,
                                        egui::Button::new(i18n::text("msg.e2be34974ae4f610")),
                                    )
                                },
                            )
                            .inner;
                        
                        if create_resp.is_pointer_button_down_on() || create_resp.hovered() {
                            any_item_active = true;
                        }
                        if create_resp.clicked() {
                            let cursor = ctx.input(|i| {
                                i.pointer.latest_pos().or(i.pointer.interact_pos())
                            });
                            action = Some(SshContextAction::CreatePassword(cursor));
                            close_all = true;
                        }
                        if !vault_unlocked && vault_may_exist {
                            ui.separator();
                            let unlock_resp = ui
                                .with_layout(
                                    egui::Layout::top_down_justified(egui::Align::Min),
                                    |ui| ui.button(i18n::text("msg.8e5148011dbe1960")),
                                )
                                .inner;
                            if unlock_resp.is_pointer_button_down_on() || unlock_resp.hovered() {
                                any_item_active = true;
                            }
                            if unlock_resp.clicked() {
                                action = Some(SshContextAction::UnlockVault);
                                close_all = true;
                            }
                        } else if !saved_passwords.is_empty() {
                            ui.separator();
                            let show_scroll = saved_passwords.len() > 15
                                || (saved_passwords.len() as f32 * row_h) > max_scroll_h;
                            let scroll_reserve = if show_scroll {
                                ui.spacing().scroll.bar_width
                                    + ui.spacing().scroll.bar_inner_margin
                                    + ui.spacing().scroll.bar_outer_margin
                                    + 4.0
                            } else {
                                0.0
                            };
                            let mut render_entries = |ui: &mut egui::Ui| {
                                for entry in saved_passwords {
                                    ui.push_id(&entry.key, |ui| {
                                        ui.horizontal(|ui| {
                                            let icon_size = 24.0;
                                            let gap = ui.spacing().item_spacing.x;
                                            let name_width = (sub_menu_width
                                                - scroll_reserve
                                                - icon_size * 2.0
                                                - gap * 2.0)
                                                .max(100.0);
                                            let name_resp = ui
                                                .allocate_ui_with_layout(
                                                    egui::vec2(name_width, icon_size),
                                                    egui::Layout::top_down_justified(
                                                        egui::Align::Min,
                                                    ),
                                                    |ui| {
                                                        ui.add_enabled(
                                                            can_write_ssh,
                                                            egui::Button::new(&entry.hint)
                                                                .truncate(),
                                                        )
                                                    },
                                                )
                                                .inner;
                                            
                                            if name_resp.is_pointer_button_down_on()
                                                || name_resp.hovered()
                                            {
                                                any_item_active = true;
                                            }
                                            if name_resp.clicked() {
                                                let cursor = ctx.input(|i| {
                                                    i.pointer
                                                        .latest_pos()
                                                        .or(i.pointer.interact_pos())
                                                });
                                                action = Some(SshContextAction::InsertPassword(
                                                    entry.key.clone(),
                                                    cursor,
                                                ));
                                                close_all = true;
                                            }
                                            let edit_resp = ui_widgets::sized_icon_button(
                                                ui,
                                                ui_widgets::Icon::Edit,
                                                i18n::text("msg.ce56529561074048"),
                                                false,
                                                true,
                                                icon_size,
                                                0.0,
                                            );
                                            
                                            if edit_resp.is_pointer_button_down_on()
                                                || edit_resp.hovered()
                                            {
                                                any_item_active = true;
                                            }
                                            if edit_resp.clicked() {
                                                let cursor = ctx.input(|i| {
                                                    i.pointer
                                                        .latest_pos()
                                                        .or(i.pointer.interact_pos())
                                                });
                                                action = Some(SshContextAction::EditPassword(
                                                    entry.key.clone(),
                                                    entry.hint.clone(),
                                                    cursor,
                                                ));
                                                close_all = true;
                                            }
                                            let del_resp = ui_widgets::sized_icon_button(
                                                ui,
                                                ui_widgets::Icon::Delete,
                                                i18n::text("msg.c6f400e19032609b"),
                                                false,
                                                true,
                                                icon_size,
                                                0.0,
                                            );
                                            
                                            if del_resp.is_pointer_button_down_on()
                                                || del_resp.hovered()
                                            {
                                                any_item_active = true;
                                            }
                                            if del_resp.clicked() {
                                                action = Some(SshContextAction::DeletePassword(
                                                    entry.key.clone(),
                                                    entry.hint.clone(),
                                                ));
                                                close_all = true;
                                            }
                                        });
                                    });
                                }
                            };
                            if show_scroll {
                                ui.spacing_mut().scroll.floating = false;
                                egui::ScrollArea::vertical()
                                    .id_salt(("ssh-terminal-passwords-scroll", terminal_id))
                                    .max_height(max_scroll_h.min(row_h * 15.0))
                                    .auto_shrink([false, true])
                                    .show(ui, render_entries);
                            } else {
                                render_entries(ui);
                            }
                        }
                    });
                });
            ctx.move_to_top(sub_area.response.layer_id);
            submenu_rect = Some(sub_area.response.rect);
            menu.submenu_height = Some(sub_area.response.rect.height());
            
        }
    }

    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let clicked_outside = !opened_this_frame
        && !any_item_active
        && ctx.input(|i| i.pointer.any_pressed())
        && {
            let pos = ctx.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
            let in_any = |r: egui::Rect| pos.is_some_and(|p| r.expand(4.0).contains(p));
            !in_any(main_rect)
                && !menu.last_main_rect.is_some_and(in_any)
                && !submenu_rect.is_some_and(in_any)
                && !menu.last_sub_rect.is_some_and(in_any)
        };

    menu.last_main_rect = Some(main_rect);
    menu.last_sub_rect = submenu_rect;

    if close_all || escape || clicked_outside {
        ctx.data_mut(|d| d.remove::<SshContextMenuState>(state_id));
    } else {
        ctx.data_mut(|d| d.insert_temp(state_id, menu));
    }

    if action.is_some() {
        ctx.request_repaint();
    }

    action
}

const SSH_QUICK_MENU_HOLD_SECONDS: f64 = 1.0;
const SSH_QUICK_MENU_DOUBLE_TAP_WINDOW_SECONDS: f64 = 0.4;
const SSH_QUICK_MENU_TAP_MAX_HOLD_SECONDS: f64 = 0.35;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SshQuickMenuKind {
    Passwords,
    History,
}

#[derive(Clone, Copy, Default)]
struct SshQuickMenuState {
    shift_hold_since: Option<f64>,
    shift_hold_dirty: bool,
    shift_last_tap_at: Option<f64>,
    alt_hold_since: Option<f64>,
    alt_hold_dirty: bool,
    alt_last_tap_at: Option<f64>,
    active: Option<SshQuickMenuKind>,
    opened_via_chord: bool,
    selected: usize,
}

#[derive(Default)]
struct SshQuickMenuResult {
    active: bool,
    return_focus: bool,
    password_action: Option<SshContextAction>,
    history_command: Option<String>,
}

fn quick_menu_digit_pressed(ctx: &egui::Context, need_shift: bool, need_alt: bool) -> Option<usize> {
    ctx.input(|i| {
        if need_shift
            && (!i.modifiers.shift || i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command)
        {
            return None;
        }
        if need_alt
            && (!i.modifiers.alt || i.modifiers.ctrl || i.modifiers.shift || i.modifiers.command)
        {
            return None;
        }
        for event in &i.events {
            if let egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat: false,
                ..
            } = event
            {
                let k = physical_key.unwrap_or(*key);
                let digit = match k {
                    egui::Key::Num1 => Some(1),
                    egui::Key::Num2 => Some(2),
                    egui::Key::Num3 => Some(3),
                    egui::Key::Num4 => Some(4),
                    egui::Key::Num5 => Some(5),
                    egui::Key::Num6 => Some(6),
                    egui::Key::Num7 => Some(7),
                    egui::Key::Num8 => Some(8),
                    egui::Key::Num9 => Some(9),
                    _ => None,
                };
                if digit.is_some() {
                    return digit;
                }
            }
        }
        None
    })
}

fn paint_quick_menu_digit_badge(
    painter: &egui::Painter,
    row_rect: egui::Rect,
    digit: usize,
    accent: egui::Color32,
) {
    let radius = 9.5;
    let center = egui::pos2(row_rect.left() + radius + 1.0, row_rect.top() + radius + 1.0);
    let luma =
        0.299 * f32::from(accent.r()) + 0.587 * f32::from(accent.g()) + 0.114 * f32::from(accent.b());
    let fg = if luma > 140.0 {
        egui::Color32::BLACK
    } else {
        egui::Color32::WHITE
    };
    painter.circle(
        center,
        radius,
        accent,
        egui::Stroke::new(1.0_f32, egui::Color32::from_black_alpha(180)),
    );
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        digit.to_string(),
        egui::FontId::proportional(13.0),
        fg,
    );
}

#[allow(clippy::too_many_arguments)]
fn compute_ssh_quick_menu_placement(
    cursor_rect: egui::Rect,
    visible_rect: egui::Rect,
    screen: egui::Rect,
    menu_width: f32,
    header_height: f32,
    list_rows: usize,
    row_h: f32,
    frame_margin: egui::Vec2,
) -> (egui::Pos2, f32) {
    let margin = 8.0;
    let gap = 4.0;
    let bottom_pad = row_h;
    let full_w = menu_width + frame_margin.x;
    let max_x = (screen.right() - margin - full_w).max(screen.left() + margin);

    let (anchor_x, below_y, above_bottom_y) =
        if cursor_rect.is_positive() && visible_rect.contains(cursor_rect.center()) {
            (
                cursor_rect.left().clamp(screen.left() + margin, max_x),
                cursor_rect.bottom() + gap,
                cursor_rect.top() - gap,
            )
        } else {
            let cx = (visible_rect.center().x - full_w * 0.5)
                .clamp(screen.left() + margin, max_x);
            let cy = visible_rect.center().y;
            (cx, cy, cy)
        };

    let raw_list_h = if list_rows == 0 {
        0.0
    } else {
        list_rows as f32 * row_h + 6.0
    };
    let desired_total_h = header_height + raw_list_h + frame_margin.y;
    let space_below = (screen.bottom() - margin - bottom_pad - below_y).max(0.0);
    let space_above = (above_bottom_y - (screen.top() + margin)).max(0.0);

    if desired_total_h <= space_below {
        let max_scroll_h = raw_list_h.max(row_h);
        (egui::pos2(anchor_x, below_y), max_scroll_h)
    } else {
        let max_screen_h = (screen.height() - margin * 2.0 - bottom_pad).max(header_height + row_h * 2.0);
        let max_above_total = if space_above >= desired_total_h {
            desired_total_h
        } else {
            space_above.max(max_screen_h)
        };
        let clamped_total_h = desired_total_h.min(max_above_total);
        let y = (above_bottom_y - clamped_total_h).max(screen.top() + margin);
        let avail_for_list = (screen.bottom() - margin - bottom_pad - y - header_height - frame_margin.y)
            .min(above_bottom_y - y - header_height - frame_margin.y)
            .max(row_h * 2.0);
        let max_scroll_h = if desired_total_h <= space_above {
            raw_list_h.max(row_h)
        } else {
            raw_list_h.min(avail_for_list.max(screen.bottom() - margin - bottom_pad - y - header_height - frame_margin.y)).max(row_h)
        };
        (egui::pos2(anchor_x, y), max_scroll_h)
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn show_ssh_quick_menu(
    ctx: &egui::Context,
    terminal_id: u64,
    response: &egui::Response,
    focused: bool,
    visible_rect: egui::Rect,
    cursor_rect: egui::Rect,
    can_write_ssh: bool,
    has_profile: bool,
    has_history_dir: bool,
    vault_unlocked: bool,
    vault_may_exist: bool,
    saved_passwords: &[vault::SshTerminalPasswordEntry],
    history_entries: &[String],
    accent: egui::Color32,
) -> SshQuickMenuResult {
    show_ssh_quick_menu_with_options(
        ctx,
        terminal_id,
        response,
        focused,
        visible_rect,
        cursor_rect,
        can_write_ssh,
        has_profile,
        has_history_dir,
        vault_unlocked,
        vault_may_exist,
        saved_passwords,
        history_entries,
        accent,
        true,
        (SSH_QUICK_MENU_HOLD_SECONDS * 1000.0) as u32,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn show_ssh_quick_menu_with_options(
    ctx: &egui::Context,
    terminal_id: u64,
    _response: &egui::Response,
    focused: bool,
    visible_rect: egui::Rect,
    cursor_rect: egui::Rect,
    can_write_ssh: bool,
    has_profile: bool,
    has_history_dir: bool,
    vault_unlocked: bool,
    vault_may_exist: bool,
    saved_passwords: &[vault::SshTerminalPasswordEntry],
    history_entries: &[String],
    accent: egui::Color32,
    hold_enabled: bool,
    hold_ms: u32,
    explicit_open: Option<SshQuickMenuKind>,
) -> SshQuickMenuResult {
    const PWD_WIDTH: f32 = 264.0;
    const HIST_WIDTH: f32 = 340.0;
    let hold_seconds = f64::from(hold_ms.clamp(0, 1500)) / 1000.0;

    let state_id = egui::Id::new(("ssh-quick-menu", terminal_id));
    let mut state = ctx
        .data(|d| d.get_temp::<SshQuickMenuState>(state_id))
        .unwrap_or_default();
    let mut result = SshQuickMenuResult::default();

    let modal_open = ui_dialogs::modal_is_open(ctx);
    let context_menu_open = ctx
        .data(|d| d.get_temp::<SshContextMenuState>(egui::Id::new(("ssh-terminal-context-menu", terminal_id))))
        .is_some();

    if modal_open || context_menu_open || !can_write_ssh {
        state.shift_hold_since = None;
        state.shift_hold_dirty = false;
        state.shift_last_tap_at = None;
        state.alt_hold_since = None;
        state.alt_hold_dirty = false;
        state.alt_last_tap_at = None;
        if state.active.is_some() {
            state.active = None;
            state.opened_via_chord = false;
        }
        ctx.data_mut(|d| d.insert_temp(state_id, state));
        return result;
    }

    let chord_passwords = focused
        && has_profile
        && ctx.input_mut(|i| {
            !i.modifiers.shift
                && i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::ALT, egui::Key::P)
        });
    let chord_history = focused
        && has_history_dir
        && ctx.input_mut(|i| {
            !i.modifiers.ctrl
                && !i.modifiers.command
                && i.consume_key(egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::H)
        });

    let (
        now,
        modifiers,
        has_other_input,
        has_non_digit_cancel_key,
        pointer_any_pressed,
        key_up,
        key_down,
        key_enter,
        key_esc,
    ) = ctx.input(|i| {
        let other_input = i.events.iter().any(|ev| match ev {
            egui::Event::Key { pressed: true, .. }
            | egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::PointerButton { pressed: true, .. } => true,
            _ => false,
        });
        let non_digit_cancel = i.events.iter().any(|ev| match ev {
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                ..
            } => {
                let k = physical_key.unwrap_or(*key);
                !matches!(
                    k,
                    egui::Key::ArrowUp
                        | egui::Key::ArrowDown
                        | egui::Key::Enter
                        | egui::Key::Escape
                        | egui::Key::Num1
                        | egui::Key::Num2
                        | egui::Key::Num3
                        | egui::Key::Num4
                        | egui::Key::Num5
                        | egui::Key::Num6
                        | egui::Key::Num7
                        | egui::Key::Num8
                        | egui::Key::Num9
                )
            }
            _ => false,
        });
        (
            i.time,
            i.modifiers,
            other_input,
            non_digit_cancel,
            i.pointer.any_pressed(),
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
        )
    });

    let pure_shift = modifiers.shift && !modifiers.ctrl && !modifiers.alt && !modifiers.command;
    let pure_alt = modifiers.alt && !modifiers.ctrl && !modifiers.shift && !modifiers.command;
    let mut opened_this_frame = false;

    if let Some(kind) = explicit_open
        .or(chord_passwords.then_some(SshQuickMenuKind::Passwords))
        .or(chord_history.then_some(SshQuickMenuKind::History))
    {
        state.active = Some(kind);
        state.opened_via_chord = true;
        state.selected = 0;
        state.shift_hold_since = None;
        state.shift_last_tap_at = None;
        state.alt_hold_since = None;
        state.alt_last_tap_at = None;
        opened_this_frame = true;
    } else if state.active.is_none() {
        let no_modifiers =
            !modifiers.shift && !modifiers.alt && !modifiers.ctrl && !modifiers.command;
        if hold_enabled && focused && pure_shift && has_profile {
            state.alt_hold_since = None;
            state.alt_hold_dirty = false;
            state.alt_last_tap_at = None;
            if has_other_input {
                state.shift_hold_dirty = true;
                state.shift_hold_since = None;
                state.shift_last_tap_at = None;
            } else if !state.shift_hold_dirty && state.shift_hold_since.is_none() {
                state.shift_hold_since = Some(now);
            }
            if !state.shift_hold_dirty {
                if let Some(since) = state.shift_hold_since {
                    let elapsed = (now - since).max(0.0);
                    if elapsed >= hold_seconds {
                        state.active = Some(SshQuickMenuKind::Passwords);
                        state.opened_via_chord = false;
                        state.selected = 0;
                        state.shift_hold_since = None;
                        state.shift_last_tap_at = None;
                        opened_this_frame = true;
                    } else {
                        let rem = (hold_seconds - elapsed).max(0.05);
                        ctx.request_repaint_after(std::time::Duration::from_secs_f64(rem));
                    }
                }
            }
        } else if hold_enabled && focused && pure_alt && has_history_dir {
            state.shift_hold_since = None;
            state.shift_hold_dirty = false;
            state.shift_last_tap_at = None;
            if has_other_input {
                state.alt_hold_dirty = true;
                state.alt_hold_since = None;
                state.alt_last_tap_at = None;
            } else if !state.alt_hold_dirty && state.alt_hold_since.is_none() {
                state.alt_hold_since = Some(now);
            }
            if !state.alt_hold_dirty {
                if let Some(since) = state.alt_hold_since {
                    let elapsed = (now - since).max(0.0);
                    if elapsed >= hold_seconds {
                        state.active = Some(SshQuickMenuKind::History);
                        state.opened_via_chord = false;
                        state.selected = 0;
                        state.alt_hold_since = None;
                        state.alt_last_tap_at = None;
                        opened_this_frame = true;
                    } else {
                        let rem = (hold_seconds - elapsed).max(0.05);
                        ctx.request_repaint_after(std::time::Duration::from_secs_f64(rem));
                    }
                }
            }
        } else {
            if hold_enabled && focused && no_modifiers && !has_other_input {
                if let Some(since) = state.shift_hold_since.take() {
                    if !state.shift_hold_dirty
                        && has_profile
                        && (now - since).max(0.0) <= SSH_QUICK_MENU_TAP_MAX_HOLD_SECONDS
                    {
                        if state.shift_last_tap_at.is_some_and(|prev| {
                            (now - prev) >= 0.0
                                && (now - prev) <= SSH_QUICK_MENU_DOUBLE_TAP_WINDOW_SECONDS
                        }) {
                            state.active = Some(SshQuickMenuKind::Passwords);
                            state.opened_via_chord = true;
                            state.selected = 0;
                            state.shift_last_tap_at = None;
                            state.alt_last_tap_at = None;
                            opened_this_frame = true;
                        } else {
                            state.shift_last_tap_at = Some(now);
                        }
                    } else {
                        state.shift_last_tap_at = None;
                    }
                } else if let Some(since) = state.alt_hold_since.take() {
                    if !state.alt_hold_dirty
                        && has_history_dir
                        && (now - since).max(0.0) <= SSH_QUICK_MENU_TAP_MAX_HOLD_SECONDS
                    {
                        if state.alt_last_tap_at.is_some_and(|prev| {
                            (now - prev) >= 0.0
                                && (now - prev) <= SSH_QUICK_MENU_DOUBLE_TAP_WINDOW_SECONDS
                        }) {
                            state.active = Some(SshQuickMenuKind::History);
                            state.opened_via_chord = true;
                            state.selected = 0;
                            state.alt_last_tap_at = None;
                            state.shift_last_tap_at = None;
                            opened_this_frame = true;
                        } else {
                            state.alt_last_tap_at = Some(now);
                        }
                    } else {
                        state.alt_last_tap_at = None;
                    }
                }
            } else {
                state.shift_hold_since = None;
                state.alt_hold_since = None;
                state.shift_last_tap_at = None;
                state.alt_last_tap_at = None;
            }
            if state.shift_last_tap_at.is_some_and(|prev| {
                (now - prev) > SSH_QUICK_MENU_DOUBLE_TAP_WINDOW_SECONDS
            }) {
                state.shift_last_tap_at = None;
            }
            if state.alt_last_tap_at.is_some_and(|prev| {
                (now - prev) > SSH_QUICK_MENU_DOUBLE_TAP_WINDOW_SECONDS
            }) {
                state.alt_last_tap_at = None;
            }
            let any_mod_held = !no_modifiers;
            state.shift_hold_dirty = any_mod_held;
            state.alt_hold_dirty = any_mod_held;
        }
    }

    let Some(kind) = state.active else {
        ctx.data_mut(|d| d.insert_temp(state_id, state));
        return result;
    };

    let modifier_released = !state.opened_via_chord
        && match kind {
            SshQuickMenuKind::Passwords => !pure_shift,
            SshQuickMenuKind::History => !pure_alt,
        };
    if modifier_released {
        let any_mod_held = modifiers.shift || modifiers.alt || modifiers.ctrl || modifiers.command;
        state.active = None;
        state.opened_via_chord = false;
        state.shift_hold_since = None;
        state.shift_hold_dirty = any_mod_held;
        state.alt_hold_since = None;
        state.alt_hold_dirty = any_mod_held;
        result.return_focus = true;
        ctx.data_mut(|d| d.insert_temp(state_id, state));
        return result;
    }

    if !state.opened_via_chord && !opened_this_frame && has_non_digit_cancel_key {
        state.active = None;
        state.opened_via_chord = false;
        state.shift_hold_since = None;
        state.shift_hold_dirty = true;
        state.alt_hold_since = None;
        state.alt_hold_dirty = true;
        result.return_focus = true;
        ctx.data_mut(|d| d.insert_temp(state_id, state));
        return result;
    }

    result.active = true;
    let screen = ctx.screen_rect();
    let frame_margin = egui::Frame::menu(&ctx.style()).total_margin().sum();
    let mut close_menu = false;
    let mut selection_moved = false;

    if key_esc {
        close_menu = true;
    }

    match kind {
        SshQuickMenuKind::Passwords => {
            let count = saved_passwords.len();
            if count > 0 {
                if state.selected >= count {
                    state.selected = count - 1;
                }
                if !opened_this_frame && key_down {
                    state.selected = (state.selected + 1) % count;
                    selection_moved = true;
                } else if !opened_this_frame && key_up {
                    state.selected = if state.selected == 0 { count - 1 } else { state.selected - 1 };
                    selection_moved = true;
                }
            } else {
                state.selected = 0;
            }

            if !close_menu && !opened_this_frame {
                if let Some(digit) = quick_menu_digit_pressed(ctx, !state.opened_via_chord, false) {
                    if let Some(entry) = saved_passwords.get(digit - 1) {
                        let cursor = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
                        result.password_action =
                            Some(SshContextAction::InsertPassword(entry.key.clone(), cursor));
                        close_menu = true;
                    }
                } else if key_enter {
                    if let Some(entry) = saved_passwords.get(state.selected) {
                        let cursor = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
                        result.password_action =
                            Some(SshContextAction::InsertPassword(entry.key.clone(), cursor));
                        close_menu = true;
                    } else if !vault_unlocked && vault_may_exist {
                        result.password_action = Some(SshContextAction::UnlockVault);
                        close_menu = true;
                    } else {
                        let cursor = ctx.input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()));
                        result.password_action = Some(SshContextAction::CreatePassword(cursor));
                        close_menu = true;
                    }
                }
            }

            let show_badges = pure_shift || state.opened_via_chord;
            let row_h = 30.0_f32;
            let extra_unlock = usize::from(!vault_unlocked && vault_may_exist);
            let header_height = 68.0 + extra_unlock as f32 * 34.0;
            let list_rows = if vault_unlocked || !vault_may_exist {
                saved_passwords.len()
            } else {
                0
            };
            let (menu_pos, max_scroll_h) = compute_ssh_quick_menu_placement(
                cursor_rect,
                visible_rect,
                screen,
                PWD_WIDTH,
                header_height,
                list_rows,
                row_h,
                frame_margin,
            );
            let area_id = egui::Id::new(("ssh-quick-passwords-area", terminal_id));
            let area = egui::Area::new(area_id)
                .kind(egui::UiKind::Menu)
                .order(egui::Order::Foreground)
                .fixed_pos(menu_pos)
                .default_width(PWD_WIDTH)
                .constrain_to(screen.shrink(8.0))
                .sense(egui::Sense::hover())
                .show(ctx, |ui| {
                    set_ssh_context_menu_style(ui.style_mut());
                    egui::Frame::menu(ui.style())
                        .stroke(egui::Stroke::new(1.5_f32, accent))
                        .show(ui, |ui| {
                            ui.set_width(PWD_WIDTH);
                            ui.label(
                                egui::RichText::new(i18n::text("msg.be9411acdddb7b9c"))
                                    .strong()
                                    .color(accent),
                            );
                            ui.separator();
                            let create_resp = ui
                                .with_layout(
                                    egui::Layout::top_down_justified(egui::Align::Min),
                                    |ui| {
                                        ui.add_enabled(
                                            can_write_ssh,
                                            egui::Button::new(i18n::text("msg.e2be34974ae4f610")),
                                        )
                                    },
                                )
                                .inner;
                            if create_resp.clicked() {
                                let cursor = ctx.input(|i| {
                                    i.pointer.latest_pos().or(i.pointer.interact_pos())
                                });
                                result.password_action =
                                    Some(SshContextAction::CreatePassword(cursor));
                                close_menu = true;
                            }
                            if !vault_unlocked && vault_may_exist {
                                ui.separator();
                                let unlock_resp = ui
                                    .with_layout(
                                        egui::Layout::top_down_justified(egui::Align::Min),
                                        |ui| ui.button(i18n::text("msg.8e5148011dbe1960")),
                                    )
                                    .inner;
                                if unlock_resp.clicked() {
                                    result.password_action = Some(SshContextAction::UnlockVault);
                                    close_menu = true;
                                }
                            } else if !saved_passwords.is_empty() {
                                ui.separator();
                                egui::ScrollArea::vertical()
                                    .id_salt(("ssh-quick-pwd-scroll", terminal_id))
                                    .max_height(max_scroll_h)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        for (idx, entry) in saved_passwords.iter().enumerate() {
                                            let is_selected = idx == state.selected;
                                            ui.push_id(&entry.key, |ui| {
                                                let row_resp = ui
                                                    .horizontal(|ui| {
                                                        let icon_size = 26.0;
                                                        let gap = ui.spacing().item_spacing.x;
                                                        let name_width = (PWD_WIDTH
                                                            - icon_size * 2.0
                                                            - gap * 2.0
                                                            - 12.0)
                                                            .max(100.0);
                                                        let label = if show_badges && idx < 9 {
                                                            format!("     {}", entry.hint)
                                                        } else {
                                                            entry.hint.clone()
                                                        };
                                                        let mut btn =
                                                            egui::Button::new(label).truncate();
                                                        if is_selected {
                                                            btn = btn
                                                                .fill(accent.gamma_multiply(0.22))
                                                                .stroke(egui::Stroke::new(
                                                                    1.5_f32, accent,
                                                                ));
                                                        }
                                                        let name_resp = ui
                                                            .allocate_ui_with_layout(
                                                                egui::vec2(name_width, icon_size),
                                                                egui::Layout::top_down_justified(
                                                                    egui::Align::Min,
                                                                ),
                                                                |ui| ui.add_enabled(can_write_ssh, btn),
                                                            )
                                                            .inner;
                                                        if show_badges && idx < 9 {
                                                            paint_quick_menu_digit_badge(
                                                                ui.painter(),
                                                                name_resp.rect,
                                                                idx + 1,
                                                                accent,
                                                            );
                                                        }
                                                        if name_resp.hovered() {
                                                            state.selected = idx;
                                                        }
                                                        if name_resp.clicked() {
                                                            let cursor = ctx.input(|i| {
                                                                i.pointer
                                                                    .latest_pos()
                                                                    .or(i.pointer.interact_pos())
                                                            });
                                                            result.password_action = Some(
                                                                SshContextAction::InsertPassword(
                                                                    entry.key.clone(),
                                                                    cursor,
                                                                ),
                                                            );
                                                            close_menu = true;
                                                        }
                                                        if ui_widgets::sized_icon_button(
                                                            ui,
                                                            ui_widgets::Icon::Edit,
                                                            i18n::text("msg.ce56529561074048"),
                                                            false,
                                                            true,
                                                            icon_size,
                                                            0.0,
                                                        )
                                                        .clicked()
                                                        {
                                                            let cursor = ctx.input(|i| {
                                                                i.pointer
                                                                    .latest_pos()
                                                                    .or(i.pointer.interact_pos())
                                                            });
                                                            result.password_action = Some(
                                                                SshContextAction::EditPassword(
                                                                    entry.key.clone(),
                                                                    entry.hint.clone(),
                                                                    cursor,
                                                                ),
                                                            );
                                                            close_menu = true;
                                                        }
                                                        if ui_widgets::sized_icon_button(
                                                            ui,
                                                            ui_widgets::Icon::Delete,
                                                            i18n::text("msg.be99b13612015a48"),
                                                            false,
                                                            true,
                                                            icon_size,
                                                            0.0,
                                                        )
                                                        .clicked()
                                                        {
                                                            result.password_action = Some(
                                                                SshContextAction::DeletePassword(
                                                                    entry.key.clone(),
                                                                    entry.hint.clone(),
                                                                ),
                                                            );
                                                            close_menu = true;
                                                        }
                                                        name_resp
                                                    })
                                                    .inner;
                                                if is_selected && selection_moved {
                                                    row_resp.scroll_to_me(Some(egui::Align::Center));
                                                }
                                            });
                                        }
                                    });
                            }
                        });
                });
            if show_badges && (vault_unlocked || !vault_may_exist) && !saved_passwords.is_empty() {
                paint_ssh_quick_menu_hint_bubble(
                    ctx,
                    egui::Id::new(("ssh-quick-passwords-hint", terminal_id)),
                    area.response.rect,
                    screen,
                    accent,
                    i18n::text("msg.fbcd57ec68ed5b74"),
                );
            }
            if !opened_this_frame && pointer_any_pressed {
                let inside = ctx.input(|i| {
                    i.pointer
                        .interact_pos()
                        .or(i.pointer.latest_pos())
                        .is_some_and(|p| area.response.rect.contains(p))
                });
                if !inside {
                    close_menu = true;
                }
            }
        }
        SshQuickMenuKind::History => {
            let count = history_entries.len();
            if count > 0 {
                if state.selected >= count {
                    state.selected = count - 1;
                }
                if !opened_this_frame && key_down {
                    state.selected = (state.selected + 1) % count;
                    selection_moved = true;
                } else if !opened_this_frame && key_up {
                    state.selected = if state.selected == 0 { count - 1 } else { state.selected - 1 };
                    selection_moved = true;
                }
            } else {
                state.selected = 0;
            }

            if !close_menu && !opened_this_frame {
                if let Some(digit) = quick_menu_digit_pressed(ctx, false, !state.opened_via_chord) {
                    if let Some(cmd) = history_entries.get(digit - 1) {
                        result.history_command = Some(cmd.clone());
                        close_menu = true;
                    }
                } else if key_enter {
                    if let Some(cmd) = history_entries.get(state.selected) {
                        result.history_command = Some(cmd.clone());
                        close_menu = true;
                    }
                }
            }

            let show_badges = pure_alt || state.opened_via_chord;
            let row_h = 30.0_f32;
            let header_height = 36.0;
            let (menu_pos, max_scroll_h) = compute_ssh_quick_menu_placement(
                cursor_rect,
                visible_rect,
                screen,
                HIST_WIDTH,
                header_height,
                history_entries.len().max(1),
                row_h,
                frame_margin,
            );
            let area_id = egui::Id::new(("ssh-quick-history-area", terminal_id));
            let area = egui::Area::new(area_id)
                .kind(egui::UiKind::Menu)
                .order(egui::Order::Foreground)
                .fixed_pos(menu_pos)
                .default_width(HIST_WIDTH)
                .constrain_to(screen.shrink(8.0))
                .sense(egui::Sense::hover())
                .show(ctx, |ui| {
                    set_ssh_context_menu_style(ui.style_mut());
                    egui::Frame::menu(ui.style())
                        .stroke(egui::Stroke::new(1.5_f32, accent))
                        .show(ui, |ui| {
                            ui.set_width(HIST_WIDTH);
                            ui.label(
                                egui::RichText::new(i18n::text("msg.9543fcb92e7c0b7f"))
                                    .strong()
                                    .color(accent),
                            );
                            ui.separator();
                            if history_entries.is_empty() {
                                ui.weak("—");
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt(("ssh-quick-hist-scroll", terminal_id))
                                    .max_height(max_scroll_h)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        for (idx, entry) in history_entries.iter().enumerate() {
                                            let is_selected = idx == state.selected;
                                            let btn_h = 26.0;
                                            let row_resp = ui
                                                .horizontal(|ui| {
                                                    let gap = ui.spacing().item_spacing.x;
                                                    let cmd_width =
                                                        (HIST_WIDTH - btn_h - gap - 12.0).max(120.0);
                                                    let display = if show_badges && idx < 9 {
                                                        format!("     {entry}")
                                                    } else {
                                                        entry.clone()
                                                    };
                                                    let mut btn = egui::Button::new(
                                                        egui::RichText::new(display).monospace(),
                                                    )
                                                    .truncate();
                                                    if is_selected {
                                                        btn = btn
                                                            .fill(accent.gamma_multiply(0.22))
                                                            .stroke(egui::Stroke::new(1.5_f32, accent));
                                                    }
                                                    let cmd_resp = ui
                                                        .allocate_ui_with_layout(
                                                            egui::vec2(cmd_width, btn_h),
                                                            egui::Layout::top_down_justified(
                                                                egui::Align::Min,
                                                            ),
                                                            |ui| ui.add(btn),
                                                        )
                                                        .inner;
                                                    if show_badges && idx < 9 {
                                                        paint_quick_menu_digit_badge(
                                                            ui.painter(),
                                                            cmd_resp.rect,
                                                            idx + 1,
                                                            accent,
                                                        );
                                                    }
                                                    if cmd_resp.hovered() {
                                                        state.selected = idx;
                                                    }
                                                    if cmd_resp.clicked() {
                                                        result.history_command =
                                                            Some(entry.clone());
                                                        close_menu = true;
                                                    }
                                                    if ui_widgets::sized_icon_button(
                                                        ui,
                                                        ui_widgets::Icon::Copy,
                                                        i18n::text("msg.55312bdc05de0eb1"),
                                                        false,
                                                        true,
                                                        btn_h,
                                                        0.0,
                                                    )
                                                    .clicked()
                                                    {
                                                        ui_widgets::copy_text_with_toast(
                                                            ui.ctx(),
                                                            entry.clone(),
                                                        );
                                                    }
                                                    cmd_resp
                                                })
                                                .inner;
                                            if is_selected && selection_moved {
                                                row_resp.scroll_to_me(Some(egui::Align::Center));
                                            }
                                        }
                                    });
                            }
                        });
                });
            if show_badges && !history_entries.is_empty() {
                paint_ssh_quick_menu_hint_bubble(
                    ctx,
                    egui::Id::new(("ssh-quick-history-hint", terminal_id)),
                    area.response.rect,
                    screen,
                    accent,
                    i18n::text("msg.77bdee04758813cf"),
                );
            }
            if !opened_this_frame && pointer_any_pressed {
                let inside = ctx.input(|i| {
                    i.pointer
                        .interact_pos()
                        .or(i.pointer.latest_pos())
                        .is_some_and(|p| area.response.rect.contains(p))
                });
                if !inside {
                    close_menu = true;
                }
            }
        }
    }

    if close_menu {
        state.active = None;
        state.opened_via_chord = false;
        state.shift_hold_since = None;
        state.shift_hold_dirty = true;
        state.alt_hold_since = None;
        state.alt_hold_dirty = true;
        result.return_focus = true;
    }

    ctx.data_mut(|d| d.insert_temp(state_id, state));
    result
}

fn paint_ssh_quick_menu_hint_bubble(
    ctx: &egui::Context,
    id: egui::Id,
    menu_rect: egui::Rect,
    screen: egui::Rect,
    accent: egui::Color32,
    text: &str,
) {
    let margin = 8.0;
    let gap = 10.0;
    let space_right = screen.right() - margin - (menu_rect.right() + gap);
    let space_left = menu_rect.left() - gap - (screen.left() + margin);
    let max_w = 240.0_f32.min((screen.width() - margin * 2.0).max(120.0));
    let arrow_side = if space_right >= 150.0 {
        Some(true)
    } else if space_left >= 150.0 {
        Some(false)
    } else {
        None
    };
    let wrap_w = match arrow_side {
        Some(true) => space_right.min(max_w).max(120.0),
        Some(false) => space_left.min(max_w).max(120.0),
        None => max_w,
    };
    let text_wrap = (wrap_w - 20.0).max(96.0);
    let font_id = egui::TextStyle::Body.resolve(&ctx.style());
    let est_size = ctx.fonts(|fonts| {
        let galley = fonts.layout(
            text.to_owned(),
            font_id,
            egui::Color32::from_rgb(232, 245, 236),
            text_wrap,
        );
        galley.size() + egui::vec2(22.0, 16.0)
    });
    let min_top = screen.top() + margin;
    let max_top = (screen.bottom() - margin - est_size.y).max(min_top);
    let anchor = match arrow_side {
        Some(true) => egui::pos2(
            menu_rect.right() + gap,
            menu_rect.top().clamp(min_top, max_top),
        ),
        Some(false) => egui::pos2(
            (menu_rect.left() - gap - est_size.x).max(screen.left() + margin),
            menu_rect.top().clamp(min_top, max_top),
        ),
        None => {
            let x = menu_rect.left().clamp(
                screen.left() + margin,
                (screen.right() - est_size.x - margin).max(screen.left() + margin),
            );
            if menu_rect.top() - gap - min_top >= est_size.y {
                egui::pos2(x, (menu_rect.top() - gap - est_size.y).max(min_top))
            } else {
                egui::pos2(x, (menu_rect.bottom() + gap).min(max_top))
            }
        }
    };
    let area = egui::Area::new(id)
        .order(egui::Order::Tooltip)
        .interactable(false)
        .fixed_pos(anchor)
        .constrain_to(screen.shrink(margin))
        .show(ctx, |ui| {
            let fill = egui::Color32::from_rgb(16, 28, 22);
            let frame = egui::Frame::popup(ui.style())
                .fill(fill)
                .stroke(egui::Stroke::new(1.25_f32, accent))
                .rounding(egui::Rounding::same(8.0))
                .inner_margin(egui::Margin::symmetric(10.0, 7.0));
            let resp = frame.show(ui, |ui| {
                ui.set_max_width(text_wrap);
                ui.label(
                    egui::RichText::new(text).color(egui::Color32::from_rgb(232, 245, 236)),
                );
            });
            let rect = resp.response.rect;
            if let Some(on_right) = arrow_side {
                let target_y = (menu_rect.top() + 18.0)
                    .clamp(menu_rect.top() + 8.0, (menu_rect.bottom() - 8.0).max(menu_rect.top() + 8.0));
                let tip_y = target_y.clamp(rect.top() + 8.0, (rect.bottom() - 8.0).max(rect.top() + 8.0));
                let painter = ui.painter();
                let points = if on_right {
                    vec![
                        egui::pos2(rect.left() + 0.5, tip_y - 6.0),
                        egui::pos2(rect.left() - 6.5, tip_y),
                        egui::pos2(rect.left() + 0.5, tip_y + 6.0),
                    ]
                } else {
                    vec![
                        egui::pos2(rect.right() - 0.5, tip_y - 6.0),
                        egui::pos2(rect.right() + 6.5, tip_y),
                        egui::pos2(rect.right() - 0.5, tip_y + 6.0),
                    ]
                };
                painter.add(egui::Shape::convex_polygon(
                    points.clone(),
                    fill,
                    egui::Stroke::NONE,
                ));
                painter.line_segment([points[0], points[1]], egui::Stroke::new(1.25_f32, accent));
                painter.line_segment([points[1], points[2]], egui::Stroke::new(1.25_f32, accent));
            }
        });
    
    #[cfg(not(test))]
    let _ = &area;
}

fn compute_ssh_passwords_submenu_top_left(
    main_rect: egui::Rect,
    row_rect: egui::Rect,
    est_size: egui::Vec2,
    screen: egui::Rect,
    row_h: f32,
    frame_margin: egui::Vec2,
) -> (egui::Pos2, f32) {
    let margin = 8.0;
    let gap = 2.0;
    let x = if main_rect.right() + gap + est_size.x <= screen.right() - margin {
        main_rect.right() + gap
    } else {
        (main_rect.left() - gap - est_size.x).max(screen.left() + margin)
    };
    let space_below = (screen.bottom() - margin - row_rect.top()).max(0.0);
    let space_above = (row_rect.bottom() - (screen.top() + margin)).max(0.0);
    let open_upward = space_below < est_size.y && space_above > space_below;
    let (y, avail_v) = if open_upward {
        let bottom = row_rect.bottom() + frame_margin.y * 0.5;
        let top = (bottom - est_size.y).max(screen.top() + margin);
        (top, space_above)
    } else {
        let top = (row_rect.top() - frame_margin.y * 0.5)
            .min((screen.bottom() - margin - est_size.y).max(screen.top() + margin));
        (top, space_below)
    };
    let max_scroll_h = (avail_v - row_h - 28.0).max(row_h * 3.0);
    (egui::pos2(x, y), max_scroll_h)
}

fn consume_key_exact(
    input: &mut egui::InputState,
    expected: egui::Modifiers,
    key: egui::Key,
) -> bool {
    let want_ctrl = expected.ctrl || expected.command;
    let want_alt = expected.alt;
    let want_shift = expected.shift;
    let want_mac = expected.mac_cmd;
    let mut consumed = false;
    input.events.retain(|event| {
        if !consumed {
            if let egui::Event::Key {
                key: ev_key,
                pressed: true,
                modifiers,
                ..
            } = event
            {
                let has_ctrl = modifiers.ctrl || modifiers.command;
                if *ev_key == key
                    && has_ctrl == want_ctrl
                    && modifiers.alt == want_alt
                    && modifiers.shift == want_shift
                    && modifiers.mac_cmd == want_mac
                {
                    consumed = true;
                    return false;
                }
            }
        }
        true
    });
    consumed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasteGuardDecision {
    PasteAsIs,
    PasteWithoutTrailingNewline,
    PasteCollapsedSingleLine,
    Cancel,
}

pub(crate) fn render_paste_guard_modal_body_with_mode(
    ui: &mut egui::Ui,
    pending: &paste_guard::PendingPaste,
    selected_transform: &mut paste_guard::PasteTransform,
) -> Option<PasteGuardDecision> {
    let mut decision = None;
    if pending.is_prod {
        egui::Frame::none()
            .fill(Color32::from_rgb(86, 18, 18))
            .stroke(egui::Stroke::new(1.5_f32, Color32::from_rgb(220, 68, 68)))
            .inner_margin(egui::Margin::symmetric(8.0, 5.0))
            .rounding(4.0)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(crate::i18n::text("msg.52afc78962852d5c"))
                            .strong()
                            .color(Color32::from_rgb(255, 220, 220)),
                    )
                    .wrap(),
                );
            });
    } else if pending.analysis.lines > 1 {
        ui.add(egui::Label::new(crate::i18n::text("msg.cc14b97bfd7c3389")).wrap());
    } else if pending.analysis.trailing_break {
        ui.add(egui::Label::new(crate::i18n::text("msg.f8bbc08882377f3b")).wrap());
    }
    if pending.analysis.hidden > 0 {
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!(
                    "{} ({})",
                    crate::i18n::text("msg.a1fd4577278953ff"),
                    pending.analysis.hidden
                ))
                .color(Color32::from_rgb(245, 190, 90)),
            )
            .wrap(),
        );
    }
    if pending.analysis.is_dangerous() {
        ui.add(
            egui::Label::new(
                egui::RichText::new(crate::i18n::text("msg.21703b1f17899156"))
                    .strong()
                    .color(Color32::from_rgb(255, 140, 140)),
            )
            .wrap(),
        );
    }
    ui.small(format!(
        "{}: {} · {}",
        crate::i18n::text("msg.cc14b97bfd7c3389"),
        pending.analysis.lines,
        pending.analysis.breaks
    ));
    let previews = paste_guard::preview_transforms(&pending.text);
    ui.horizontal_wrapped(|ui| {
        for item in &previews {
            ui.selectable_value(selected_transform, item.transform, item.transform.label());
        }
    });
    let active_preview = previews
        .iter()
        .find(|p| p.transform == *selected_transform)
        .unwrap_or(&previews[0]);
    ui.small(crate::tr_format!(
        "msg.12989142694d5aee",
        mode = active_preview.transform.label()
    ));
    let preview_height = (ui.available_height() - 48.0).clamp(64.0, 200.0);
    egui::Frame::none()
        .fill(Color32::from_rgb(14, 18, 15))
        .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(44, 62, 48)))
        .inner_margin(6.0)
        .rounding(4.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("paste-guard-preview")
                .max_height(preview_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&active_preview.preview).monospace(),
                        )
                        .wrap(),
                    );
                });
        });
    ui_widgets::dialog_actions(ui, |ui| {
        if ui
            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
            .clicked()
        {
            decision = Some(PasteGuardDecision::Cancel);
        }
        if ui
            .button(crate::i18n::text("msg.2fb82b2e61cda48f"))
            .clicked()
        {
            decision = Some(PasteGuardDecision::PasteCollapsedSingleLine);
        }
        if ui
            .button(crate::i18n::text("msg.54131af4916b2ea0"))
            .clicked()
        {
            decision = Some(PasteGuardDecision::PasteWithoutTrailingNewline);
        }
        if ui_widgets::primary_action(ui, crate::i18n::text("msg.8d476ba473b27ae1")).clicked() {
            decision = Some(PasteGuardDecision::PasteAsIs);
        }
    });
    decision
}



impl App {
    fn send_ssh_terminal_password(
        &mut self,
        ctx: &egui::Context,
        tab_id: u64,
        password: &str,
        cursor_pos: Option<egui::Pos2>,
        send_enter: bool,
    ) {
        if password.is_empty() {
            return;
        }
        let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id && ssh_tab_ready_for_write(tab))
        else {
            return;
        };
        match tab.write_secret(password) {
            Ok(()) => {
                if send_enter {
                    let _ = tab.write(b"\r");
                }
                let input_id = Self::terminal_input_id(tab);
                ctx.memory_mut(|memory| memory.request_focus(input_id));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                ui_widgets::cursor_toast_with_fade(ctx, "msg.0a4d6c0099e2fb11", cursor_pos, 2.5);
            }
            Err(error) => {
                self.error = error.to_string();
            }
        }
    }

    fn show_ssh_password_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(pending) = &self.pending_ssh_password_insert {
            if !self
                .tabs
                .iter()
                .any(|tab| tab.id == pending.tab_id && ssh_tab_ready_for_write(tab))
                || pending.created_at.elapsed() >= std::time::Duration::from_secs(3)
            {
                self.pending_ssh_password_insert = None;
            }
        }
        if let Some(mut dialog) = self.ssh_password_create.take() {
            let mut open = true;
            let mut decision = None;
            let can_save = !dialog.hint.trim().is_empty() && !dialog.password.is_empty();
            ui_dialogs::Window::new("msg.530a6da18bdace0b")
                .open(&mut open)
                .id(egui::Id::new("ssh-password-create-dialog"))
                .default_width(380.0)
                .modal_min_width(360.0)
                .collapsible(false)
                .modal(true)
                .resizable(false)
                .show(ctx, |ui| {
                    let mut enter_pressed = false;
                    egui::Grid::new("ssh-password-create-grid")
                        .num_columns(2)
                        .spacing([8.0, 8.0])
                        .show(ui, |ui| {
                            ui_widgets::field_label(ui, i18n::text("msg.576077460ea8b800"));
                            let hint_resp = ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut dialog.hint)
                                    .char_limit(120)
                                    .desired_width(f32::INFINITY),
                            );
                            if dialog.focus_hint {
                                hint_resp.request_focus();
                                dialog.focus_hint = false;
                            }
                            if hint_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                enter_pressed = true;
                            }
                            ui.end_row();

                            ui_widgets::field_label(ui, i18n::text("msg.cb1a2074b3a027ff"));
                            let pass_resp = ui_widgets::secret_text_edit_enabled(
                                ui,
                                true,
                                ui.make_persistent_id("ssh-terminal-password-input"),
                                None,
                                &mut *dialog.password,
                            );
                            if dialog.focus_password {
                                pass_resp.request_focus();
                                dialog.focus_password = false;
                            }
                            if pass_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                enter_pressed = true;
                            }
                            ui.end_row();
                        });
                    let trimmed_hint = dialog.hint.trim();
                    let candidate_key = if trimmed_hint.is_empty() {
                        String::new()
                    } else {
                        vault::ssh_terminal_password_key(&dialog.profile, trimmed_hint)
                    };
                    let collides = !candidate_key.is_empty()
                        && self.vault.is_unlocked()
                        && dialog.editing_key.as_deref() != Some(candidate_key.as_str())
                        && self.vault.has_key(&candidate_key);
                    if !collides {
                        dialog.overwrite_confirm = None;
                    }
                    if collides && dialog.overwrite_confirm.as_deref() == Some(trimmed_hint) {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(crate::tr_format!(
                                    "msg.0e21a7bbd96d100d",
                                    hint = trimmed_hint
                                ))
                                .color(ui.visuals().warn_fg_color),
                            )
                            .wrap(),
                        );
                    }
                    ui.add_space(4.0);
                    ui_widgets::dialog_actions(ui, |ui| {
                        if ui.button(i18n::text("msg.8fbe9b75cbdfbfa6")).clicked() {
                            decision = Some(false);
                        }
                        let ok_label = if collides
                            && dialog.overwrite_confirm.as_deref() == Some(trimmed_hint)
                        {
                            i18n::text("msg.27bca309f5f89bc6")
                        } else {
                            i18n::text("msg.dc0de6b1dc5cf3af")
                        };
                        let ok_resp = ui.add_enabled_ui(can_save, |ui| {
                            ui_widgets::primary_action(ui, ok_label)
                        });
                        if ok_resp.inner.clicked() {
                            decision = Some(true);
                        }
                    });
                    if decision.is_none()
                        && can_save
                        && (enter_pressed
                            || ui.input_mut(|i| {
                                consume_key_exact(i, egui::Modifiers::NONE, egui::Key::Enter)
                            }))
                    {
                        decision = Some(true);
                    }
                    if decision.is_none()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    {
                        decision = Some(false);
                    }
                });
            if !open {
                decision = Some(false);
            }
            match decision {
                Some(true) if can_save => {
                    let hint = dialog.hint.trim().to_owned();
                    let new_key = vault::ssh_terminal_password_key(&dialog.profile, &hint);
                    let collides = self.vault.is_unlocked()
                        && dialog.editing_key.as_deref() != Some(new_key.as_str())
                        && self.vault.has_key(&new_key);
                    if collides && dialog.overwrite_confirm.as_deref() != Some(hint.as_str()) {
                        dialog.overwrite_confirm = Some(hint);
                        self.ssh_password_create = Some(dialog);
                    } else {
                        let was_unlocked = self.vault.is_unlocked();
                        let secret = dialog.password;
                        if let Some(old_key) = dialog.editing_key {
                            let ok = if old_key != new_key {
                                self.vault.replace_ssh_terminal_password(
                                    &dialog.profile,
                                    old_key,
                                    &hint,
                                    secret.clone(),
                                )
                            } else {
                                self.vault.store_ssh_terminal_password(
                                    &dialog.profile,
                                    &hint,
                                    secret.clone(),
                                )
                            };
                            if !ok {
                                self.message_log
                                    .push(i18n::text("msg.460203a3a597bc17").to_owned());
                            }
                        } else if !self.vault.store_ssh_terminal_password(
                            &dialog.profile,
                            &hint,
                            secret.clone(),
                        ) {
                            self.message_log
                                .push(i18n::text("msg.460203a3a597bc17").to_owned());
                        }
                        let pointer = ctx
                            .input(|i| i.pointer.latest_pos().or(i.pointer.interact_pos()))
                            .or(dialog.cursor_pos);
                        self.send_ssh_terminal_password(ctx, dialog.tab_id, &secret, pointer, false);
                        if !was_unlocked {
                            ui_widgets::notify(
                                ctx,
                                egui::Id::new("ssh-term-pwd-unlock-needed"),
                                i18n::text("msg.db0eb6e3ad0c31ca"),
                            );
                        }
                    }
                }
                Some(_) => {}
                None => {
                    self.ssh_password_create = Some(dialog);
                }
            }
        }

        if let Some(dialog) = self.ssh_password_delete.take() {
            let mut open = true;
            let mut decision = None;
            ui_dialogs::Window::new("msg.c6f400e19032609b")
                .open(&mut open)
                .id(egui::Id::new("ssh-password-delete-dialog"))
                .default_width(360.0)
                .modal_min_width(340.0)
                .collapsible(false)
                .modal(true)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!(
                        "msg.aadb6a587fee885c",
                        name = &dialog.hint
                    ));
                    ui.add_space(4.0);
                    ui_widgets::dialog_actions(ui, |ui| {
                        if ui.button(i18n::text("msg.8fbe9b75cbdfbfa6")).clicked() {
                            decision = Some(false);
                        }
                        if ui_widgets::primary_action(ui, i18n::text("msg.be99b13612015a48"))
                            .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                    if decision.is_none() && ui_widgets::modal_enter_pressed(ui) {
                        decision = Some(true);
                    }
                    if decision.is_none()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    {
                        decision = Some(false);
                    }
                });
            if !open {
                decision = Some(false);
            }
            match decision {
                Some(true) => {
                    if !self.vault.remove_key(dialog.key) {
                        self.message_log
                            .push(i18n::text("msg.460203a3a597bc17").to_owned());
                    }
                }
                Some(false) => {}
                None => {
                    self.ssh_password_delete = Some(dialog);
                }
            }
        }
    }

    fn other_saved_entries(&self) -> Vec<saved_connections::Entry> {
        let mut entries =
            saved_connections::collect(&self.ftp, &self.s3, &self.rdp, &self.vnc, &self.ports);
        entries.extend(self.network_shares.saved_entries());
        entries
    }
    fn open_saved_editor(
        &mut self,
        entry: &saved_connections::Entry,
        ctx: &egui::Context,
    ) -> anyhow::Result<()> {
        if !entry.allowed_by_policy(&enterprise_policy::current()) {
            anyhow::bail!(crate::i18n::text("msg.596ebff47c93b467"));
        }
        use saved_connections::Kind;
        self.edit_other_saved(entry)?;
        match entry.kind {
            Kind::Ftp => ui_dialogs::focus_existing_dialog(ctx, egui::Id::new("file-connection-editor")),
            Kind::S3 => ui_dialogs::Window::new("msg.1b651a3d59685c51").focus_existing(ctx),
            Kind::Rdp => self.rdp.open_connection_form(ctx),
            Kind::Vnc => {
                self.vnc.show_connection_form();
                vnc::Manager::focus_window(ctx);
            }
            Kind::Ports => ui_dialogs::Window::new("msg.6f0720f9f58bc9f2").focus_existing(ctx),
            Kind::Smb | Kind::Nfs => network_shares::Manager::focus_form(ctx),
            Kind::Launcher | Kind::Tunnel => {}
        }
        Ok(())
    }

    fn open_ssh_profile_editor(&mut self, index: usize) {
        let Some(profile) = self.sessions.get(index).cloned() else {
            return;
        };
        self.profile_picker = None;
        self.draft_certificate_file = None;
        self.draft_certificate_import = None;
        self.draft_certificate_unlock = None;
        self.draft_password = zeroize::Zeroizing::new(String::new());
        self.draft_password_changed = false;
        self.ppk_import_state
            .load_for_profile(self.vault.has_ssh_totp_secret(&profile));
        if self.vault.available() && self.vault.has_saved(&profile) {
            self.vault.request(&profile);
        }
        self.draft = profile;
        self.draft.apply_connection_defaults();
        self.draft_error.clear();
        self.editing_session = Some(index);
        self.dialog = true;
    }

    fn close_active_attached_tab(&mut self) {
        if let Some(rdp_id) = self
            .active_rdp_tab
            .filter(|id| !self.detached_rdp_tabs.contains(id))
        {
            self.request_close_rdp_tabs(vec![rdp_id]);
            return;
        }
        if let Some(tab) = self.attached_selected_terminal() {
            if tab.pinned {
                return;
            }
            if !tab.ended && !tab.is_cold() && self.tab_is_prod(tab) {
                self.queue_prod_close(vec![ProdCloseTarget::Terminal(tab.id)]);
            } else {
                let closing_id = tab.id;
                self.enqueue_pending_close(closing_id);
            }
        }
    }

    fn cycle_attached_tab(&mut self, delta: isize) {
        let attached_terms = self.attached_terminal_indices();
        let attached_rdp = self.attached_rdp_entries();
        let total = attached_terms.len() + attached_rdp.len();
        if total <= 1 {
            return;
        }
        let current = self
            .active_rdp_tab
            .and_then(|rdp_id| {
                attached_rdp
                    .iter()
                    .position(|(_, id, _, _, _)| *id == rdp_id)
                    .map(|idx| attached_terms.len() + idx)
            })
            .or_else(|| attached_terms.iter().position(|&idx| idx == self.selected))
            .unwrap_or(0);
        let next = (current as isize + delta).rem_euclid(total as isize) as usize;
        if next < attached_terms.len() {
            let real_idx = attached_terms[next];
            if self.active_rdp_tab.is_some() {
                self.rdp.release_all_input();
            }
            self.active_rdp_tab = None;
            self.selected = real_idx;
            self.compact_inactive_terminals();
            self.tabs[real_idx].mark_output_read();
            self.tabs[real_idx].reconnected_attention = false;
        } else if let Some(&(rdp_idx, rdp_id, _, _, _)) =
            attached_rdp.get(next - attached_terms.len())
        {
            self.rdp.select_client(rdp_idx);
            self.active_rdp_tab = Some(rdp_id);
            self.compact_inactive_terminals();
        }
    }

    fn close_ended_attached_tabs(&mut self) {
        let attached_terms = self.attached_terminal_indices();
        let term_ids: Vec<u64> = attached_terms
            .into_iter()
            .filter_map(|real_idx| {
                let tab = &self.tabs[real_idx];
                (tab.ended && !tab.pinned).then_some(tab.id)
            })
            .collect();
        let rdp_ids: Vec<u64> = self
            .attached_rdp_entries()
            .into_iter()
            .filter_map(|(_, id, _, disconnected, _)| disconnected.then_some(id))
            .collect();
        self.request_close_tabs(term_ids);
        self.request_close_rdp_tabs(rdp_ids);
    }

    fn reorder_attached_terminal_tabs(&mut self, from_strip: usize, to_strip: usize) {
        let attached_terms = self.attached_terminal_indices();
        if from_strip >= attached_terms.len()
            || to_strip >= attached_terms.len()
            || from_strip == to_strip
        {
            return;
        }
        let selected_id = self.tabs.get(self.selected).map(|tab| tab.id);
        let real_from = attached_terms[from_strip];
        let real_to = attached_terms[to_strip];
        let moved = self.tabs.remove(real_from);
        self.tabs.insert(real_to, moved);
        if let Some(id) = selected_id {
            if let Some(pos) = self.tabs.iter().position(|tab| tab.id == id) {
                self.selected = pos;
            }
        }
        self.save_pinned_tabs();
    }

    fn duplicate_saved_ssh(&mut self, index: usize) -> anyhow::Result<()> {
        let mut profile = self.sessions[index].clone();
        profile.name = saved_connections::duplicate_name(
            &profile.name,
            self.sessions.iter().filter(|item| item.group.trim() == profile.group.trim())
                .map(|item| item.name.as_str()),
        );
        let mut updated = self.sessions.clone();
        updated.push(profile);
        session::save(&self.sessions, &updated)?;
        self.sessions = updated;
        let new_index = self.sessions.len() - 1;
        self.open_ssh_profile_editor(new_index);
        Ok(())
    }

    fn duplicate_other_saved(&mut self, entry: &saved_connections::Entry) -> anyhow::Result<saved_connections::Entry> {
        use saved_connections::Kind;
        match entry.kind {
            Kind::Ftp => self.ftp.duplicate_saved(entry),
            Kind::S3 => self.s3.duplicate_saved(entry),
            Kind::Rdp => self.rdp.duplicate_saved(entry),
            Kind::Vnc => self.vnc.duplicate_saved(entry),
            Kind::Ports => self.ports.duplicate_saved(entry),
            Kind::Smb | Kind::Nfs => self.network_shares.duplicate_saved(entry),
            Kind::Launcher | Kind::Tunnel => {
                Err(anyhow::anyhow!(crate::i18n::text("msg.808b99205ee23588")))
            }
        }
    }

    fn edit_other_saved(&mut self, entry: &saved_connections::Entry) -> anyhow::Result<()> {
        use saved_connections::Kind;
        match entry.kind {
            Kind::Ftp => self.ftp.edit_saved(entry),
            Kind::S3 => self.s3.edit_saved(entry),
            Kind::Rdp => self.rdp.edit_saved(entry),
            Kind::Vnc => self.vnc.edit_saved(entry),
            Kind::Ports => self.ports.edit_saved(entry),
            Kind::Smb | Kind::Nfs => self.network_shares.edit_saved(entry),
            Kind::Launcher | Kind::Tunnel => {
                Err(anyhow::anyhow!(crate::i18n::text("msg.808b99205ee23588")))
            }
        }
    }
    fn remove_other_saved(&mut self, entry: &saved_connections::Entry) -> anyhow::Result<()> {
        use saved_connections::Kind;
        match entry.kind {
            Kind::Ftp => self.ftp.remove_saved(entry),
            Kind::S3 => self.s3.remove_saved(entry),
            Kind::Rdp => self.rdp.remove_saved(entry),
            Kind::Vnc => self.vnc.remove_saved(entry),
            Kind::Ports => self.ports.remove_saved(entry),
            Kind::Smb | Kind::Nfs => self.network_shares.remove_saved(entry),
            Kind::Launcher | Kind::Tunnel => {
                Err(anyhow::anyhow!(crate::i18n::text("msg.808b99205ee23588")))
            }
        }
    }
}

fn sidebar_panel_header(ui: &mut egui::Ui, title: &str, remind: bool) -> bool {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ui_widgets::CONTROL),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let close = ui_widgets::sliding_chevron(
                ui,
                crate::i18n::text("msg.87b737d42c19e138"),
                remind,
            )
            .clicked();
            ui.add(
                egui::Label::new(
                    egui::RichText::new(crate::i18n::text(title)).strong(),
                )
                .truncate()
                .halign(egui::Align::Min),
            );
            close
        },
    )
    .inner
}

fn open_window(ctx: &egui::Context, visible: &mut bool, window: ui_dialogs::Window<'_>) {
    *visible = true;
    window.focus_existing(ctx);
}

fn menu_item(ui: &mut egui::Ui, title: &str, visible: &mut bool) {
    menu_window(ui, crate::i18n::text(title), visible, ui_dialogs::Window::new(title));
}

fn menu_window(ui: &mut egui::Ui, label: &str, visible: &mut bool, window: ui_dialogs::Window<'_>) {
    navigation_menu::toggle_window(ui, label, visible, window);
}

#[allow(dead_code)]
fn render_main_window_header(
    ui: &mut egui::Ui,
    compact: bool,
    welcome: bool,
    reduced: bool,
    enabled: bool,
) {
    let _ = render_main_window_header_with_status(ui, compact, welcome, reduced, enabled, false, false);
}

fn render_main_window_header_with_status(
    ui: &mut egui::Ui,
    compact: bool,
    welcome: bool,
    reduced: bool,
    enabled: bool,
    elevated: bool,
    streamer_active: bool,
) -> bool {
    use egui::ViewportCommand;
    use ui_widgets::Icon;
    let mut open_palette = false;
    let (maximized, fullscreen) = ui.input(|input| {
        let viewport = input.viewport();
        (viewport.maximized == Some(true), viewport.fullscreen == Some(true))
    });
    let (icon, tip) = if maximized {
        (Icon::Restore, "msg.2503aa6e85cd2955")
    } else {
        (Icon::Maximize, "msg.5a24191433348d88")
    };
    let fullscreen_tip = if fullscreen {
        "msg.cc2057c744b27c51"
    } else {
        "msg.9ea39974988478c1"
    };
    let gnome_dock_safe = crate::root_window::is_gnome();
    let fullscreen_cmd = if gnome_dock_safe {
        ViewportCommand::Maximized(!maximized)
    } else {
        ViewportCommand::Fullscreen(!fullscreen)
    };
    let actions = [
        (Icon::Close, "msg.db9cc7b22ffdf323", ViewportCommand::Close, true),
        (Icon::FitScreen, fullscreen_tip, fullscreen_cmd, true),
        (icon, tip, ViewportCommand::Maximized(!maximized), !fullscreen || gnome_dock_safe),
        (
            Icon::Minimize,
            "msg.36c25d9ffcfd800a",
            ViewportCommand::Minimized(true),
            true,
        ),
    ];
    ui.horizontal(|ui| {
        let mut heading = egui::text::LayoutJob::default();
        RichText::new("QUASAR")
            .size(if compact { 20. } else { 25. })
            .strong()
            .color(crate::globe::BRAND_ORANGE)
            .append_to(
                &mut heading,
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
        let spacing = ui.spacing().item_spacing.x;
        RichText::new(env!("QUASAR_RELEASE_VERSION"))
            .size(if compact { 12. } else { 14. })
            .color(egui::Color32::WHITE)
            .append_to(
                &mut heading,
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Center,
            );
        heading.sections[1].leading_space = spacing;
        let heading_width = ui.painter().layout_job(heading.clone()).size().x;
        let actions_width = (actions.len() + 1) as f32 * (ui_widgets::CONTROL + spacing);
        let available = (ui.available_width() - actions_width - 2.0).max(1.0);
        let scale = (available / heading_width).min(1.0);
        if scale < 1.0 {
            for section in &mut heading.sections {
                section.format.font_id.size *= scale;
                section.leading_space *= scale;
            }
        }
        let title = ui.add(
            egui::Label::new(heading)
                .wrap_mode(egui::TextWrapMode::Extend)
                .selectable(false)
                .sense(egui::Sense::click_and_drag()),
        );
        if elevated {
            egui::Frame::none()
                .fill(Color32::from_rgb(120, 28, 28))
                .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(235, 92, 92)))
                .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                .rounding(4.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(i18n::text("msg.65caeea4f25d2415"))
                            .small()
                            .strong()
                            .color(Color32::from_rgb(255, 224, 224)),
                    );
                });
        }
        if streamer_active {
            egui::Frame::none()
                .fill(Color32::from_rgb(48, 36, 92))
                .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(155, 128, 245)))
                .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                .rounding(4.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(i18n::text("msg.4c4eeedd863ca700"))
                            .small()
                            .strong()
                            .color(Color32::from_rgb(235, 225, 255)),
                    );
                })
                .response
                .on_hover_text(i18n::text("msg.940f64d84ef4c68b"));
        }
        
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut caption_right = ui.max_rect().right();
            let mut max_rect = None;
            for (icon, tip, command, available) in actions {
                let response = ui_widgets::icon_button(ui, icon, i18n::text(tip), false, enabled && available);
                caption_right = caption_right.min(response.rect.left());
                if matches!(icon, Icon::Maximize | Icon::Restore) && enabled && available {
                    max_rect = Some(response.rect);
                }
                
                if response.clicked() {
                    ui.ctx().send_viewport_cmd(command);
                }
            }
            let palette_tip = ui_widgets::tooltip_with_shortcut(
                i18n::text(command_palette::TITLE),
                "Ctrl+Shift+P",
            );
            let palette_btn = ui_widgets::icon_button(ui, Icon::Search, &palette_tip, false, enabled);
            caption_right = caption_right.min(palette_btn.rect.left());
            if palette_btn.clicked() {
                open_palette = true;
            }
            if ui.available_width() >= 108.0 {
                ui.add_space(12.0);
                theme::welcome_credits(ui, welcome, reduced);
            }
            let (_, gap) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), ui_widgets::CONTROL),
                egui::Sense::click_and_drag(),
            );
            let row = title.rect.union(gap.rect);
            let caption = egui::Rect::from_min_max(
                egui::pos2(ui.clip_rect().left(), row.top()),
                egui::pos2(caption_right, row.bottom()),
            );
            let native = ui_dialogs::set_main_window_caption(ui.ctx(), (enabled && !fullscreen).then_some(caption));
            ui_dialogs::set_main_window_max_button(ui.ctx(), (enabled && !fullscreen).then_some(max_rect).flatten());
            let resize_edge = handle_frameless_resize(ui.ctx(), enabled && !native && !maximized && !fullscreen);
            if enabled && !native && !fullscreen && !resize_edge {
                if title.double_clicked() || gap.double_clicked() {
                    ui.ctx()
                        .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                } else if title.drag_started() || gap.drag_started() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
                }
            }
        });
    });
    open_palette
}

fn find_third_party_notices() -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("THIRD-PARTY-NOTICES.txt"));
            #[cfg(unix)]
            if let Some(prefix) = parent.parent() {
                candidates.push(prefix.join("share/licenses/quasar-terminal/THIRD-PARTY-NOTICES.txt"));
                candidates.push(prefix.join("share/doc/quasar-terminal/THIRD-PARTY-NOTICES.txt"));
                candidates.push(prefix.join("share/quasar-terminal/THIRD-PARTY-NOTICES.txt"));
            }
        }
    }
    #[cfg(unix)]
    {
        candidates.push(std::path::PathBuf::from(
            "/usr/share/licenses/quasar-terminal/THIRD-PARTY-NOTICES.txt",
        ));
        candidates.push(std::path::PathBuf::from(
            "/usr/share/doc/quasar-terminal/THIRD-PARTY-NOTICES.txt",
        ));
        candidates.push(std::path::PathBuf::from(
            "/usr/share/quasar-terminal/THIRD-PARTY-NOTICES.txt",
        ));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn frameless_resize_direction(
    screen: egui::Rect,
    pos: egui::Pos2,
) -> Option<egui::ResizeDirection> {
    const EDGE: f32 = 6.0;
    const CORNER: f32 = 12.0;
    let left = pos.x - screen.left() <= EDGE;
    let right = screen.right() - pos.x <= EDGE;
    let top = pos.y - screen.top() <= EDGE;
    let bottom = screen.bottom() - pos.y <= EDGE;
    let near_left = pos.x - screen.left() <= CORNER;
    let near_right = screen.right() - pos.x <= CORNER;
    let near_top = pos.y - screen.top() <= CORNER;
    let near_bottom = screen.bottom() - pos.y <= CORNER;
    if (top && near_left) || (left && near_top) {
        Some(egui::ResizeDirection::NorthWest)
    } else if (top && near_right) || (right && near_top) {
        Some(egui::ResizeDirection::NorthEast)
    } else if (bottom && near_left) || (left && near_bottom) {
        Some(egui::ResizeDirection::SouthWest)
    } else if (bottom && near_right) || (right && near_bottom) {
        Some(egui::ResizeDirection::SouthEast)
    } else if left {
        Some(egui::ResizeDirection::West)
    } else if right {
        Some(egui::ResizeDirection::East)
    } else if top {
        Some(egui::ResizeDirection::North)
    } else if bottom {
        Some(egui::ResizeDirection::South)
    } else {
        None
    }
}

fn handle_frameless_resize(ctx: &egui::Context, active: bool) -> bool {
    if !active {
        return false;
    }
    let screen = ctx.screen_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return false;
    };
    let Some(dir) = frameless_resize_direction(screen, pos) else {
        return false;
    };
    let cursor = match dir {
        egui::ResizeDirection::North | egui::ResizeDirection::South => {
            egui::CursorIcon::ResizeVertical
        }
        egui::ResizeDirection::East | egui::ResizeDirection::West => {
            egui::CursorIcon::ResizeHorizontal
        }
        egui::ResizeDirection::NorthWest | egui::ResizeDirection::SouthEast => {
            egui::CursorIcon::ResizeNwSe
        }
        egui::ResizeDirection::NorthEast | egui::ResizeDirection::SouthWest => {
            egui::CursorIcon::ResizeNeSw
        }
    };
    ctx.set_cursor_icon(cursor);
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
    }
    true
}

fn ssh_algorithm_picker(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    query: &'static str,
    tip: &str,
) {
    type Choices = std::sync::Arc<std::sync::Mutex<Option<Result<Vec<String>, String>>>>;
    let id = egui::Id::new(("ssh-supported-algorithms", query));
    let choices = ui
        .ctx()
        .data(|data| data.get_temp::<Choices>(id))
        .unwrap_or_else(|| {
            let choices: Choices = Default::default();
            ui.ctx()
                .data_mut(|data| data.insert_temp(id, choices.clone()));
            let out = choices.clone();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let mut command = std::process::Command::new("ssh");
                command.args(["-Q", query]);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    command.creation_flags(0x08000000);
                }
                let result = command
                    .output()
                    .map_err(|_| crate::i18n::text("msg.644f4d2ba1a84302").to_owned())
                    .and_then(|output| {
                        if output.status.success() {
                            Ok(String::from_utf8_lossy(&output.stdout)
                                .lines()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .collect())
                        } else {
                            Err(crate::i18n::text("msg.41772fadf2242e82").into())
                        }
                    });
                *out.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
                ctx.request_repaint();
            });
            choices
        });
    let label_width = [
        crate::i18n::text("msg.2dc15cfdf25f3ad1"),
        crate::i18n::text("msg.04e2034738a1598a"),
        crate::i18n::text("msg.6d08cdc729f4c2d6"),
        crate::i18n::text("msg.e4481b520484b052"),
        crate::i18n::text("msg.57213fbb6283dce9"),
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
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, ui_widgets::CONTROL),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(label_width);
                ui_widgets::field_label(ui, label).on_hover_text(tip);
            },
        );
        egui::ComboBox::from_id_salt(("ssh-algorithm-choice", query))
            .width(ui.available_width())
            .truncate()
            .selected_text(if value.is_empty() {
                crate::i18n::text("msg.754f30779f0d0e73")
            } else {
                value.as_str()
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    value,
                    String::new(),
                    crate::i18n::text("msg.754f30779f0d0e73"),
                );
                let choices = choices.lock().unwrap_or_else(|error| error.into_inner());
                match choices.as_ref() {
                    Some(Ok(values)) => {
                        for choice in values {
                            ui.selectable_value(value, choice.clone(), choice);
                        }
                    }
                    Some(Err(error)) => {
                        ui.label(error);
                    }
                    None => {
                        ui.label(crate::i18n::text("msg.c33e00d21c4e7205"));
                    }
                }
            })
            .response
            .on_hover_text(tip);
    });
}
struct SshProfileFields {
    load_password: bool,
    key_file: bool,
    certificate_file: bool,
    remove_certificate: bool,
    error: Option<String>,
    
}

fn split_pasted_ssh_endpoint(host: &mut String, user: &mut String, port: &mut u16) {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return;
    }
    let without_scheme = trimmed.strip_prefix("ssh://").unwrap_or(trimmed);
    let (parsed_user, endpoint) = match without_scheme.rsplit_once('@') {
        Some((u, rest)) if !u.is_empty() && !rest.is_empty() => (Some(u), rest),
        _ => (None, without_scheme),
    };
    let (parsed_host, parsed_port) = if let Some(rest) = endpoint.strip_prefix('[') {
        if let Some((ip, suffix)) = rest.split_once("]:") {
            if ip.parse::<std::net::Ipv6Addr>().is_ok() {
                if let Ok(p) = suffix.parse::<u16>() {
                    if p != 0 {
                        (Some(format!("[{ip}]")), Some(p))
                    } else {
                        (None, None)
                    }
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        }
    } else if endpoint.parse::<std::net::Ipv6Addr>().is_ok() {
        (Some(endpoint.to_owned()), None)
    } else if let Some((h, p_str)) = endpoint.rsplit_once(':') {
        if !h.is_empty() && !h.contains(':') {
            if let Ok(p) = p_str.parse::<u16>() {
                if p != 0 {
                    (Some(h.to_owned()), Some(p))
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        }
    } else if parsed_user.is_some() || trimmed.starts_with("ssh://") {
        (Some(endpoint.to_owned()), None)
    } else {
        (None, None)
    };
    if let Some(new_host) = parsed_host {
        if let Some(u) = parsed_user {
            if user.trim().is_empty() {
                *user = u.to_owned();
            }
        }
        if let Some(p) = parsed_port {
            *port = p;
        }
        *host = new_host;
    }
}

fn render_ssh_profile_fields(
    ui: &mut egui::Ui,
    draft: &mut Session,
    password: &mut String,
    password_changed: &mut bool,
    certificate_file_selected: bool,
    macros: &macros::Manager,
    accent: egui::Color32,
) -> SshProfileFields {
    let mut result = SshProfileFields {
        load_password: false,
        key_file: false,
        certificate_file: false,
        remove_certificate: false,
        error: None,
        
    };
    let label_width = [
        crate::i18n::text("msg.907efbd4ce48253b"),
        crate::i18n::text("msg.0918b4ba92684eaa"),
        crate::i18n::text("msg.5a03382f1926059f"),
        crate::i18n::text("msg.2a5c42af7c00743b"),
        crate::i18n::text("msg.cb1a2074b3a027ff"),
        crate::i18n::text("msg.722c7446f2d2c5af"),
        crate::i18n::text("msg.bd8f871c79bbc7e6"),
        crate::i18n::text("msg.5a3d139a3992fde9"),
        crate::i18n::text("msg.5436d2e81a9c2270"),
        crate::i18n::text("msg.9d6c25d204ace2ce"),
        crate::i18n::text("msg.ce98d52f12c155c5"),
        crate::i18n::text("msg.8fca5c6816b2de44"),
        crate::i18n::text("msg.e524088a49ca4df6"),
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
    macro_rules! field {
        ($label:expr, $body:expr) => {{
            ui.horizontal(|ui| {
                let label = ui
                    .allocate_ui_with_layout(
                        egui::vec2(label_width, ui_widgets::CONTROL),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_min_width(label_width);
                            ui_widgets::field_label(ui, crate::i18n::text($label))
                        },
                    )
                    .inner;
                
                ui.spacing_mut().text_edit_width = ui.available_width();
                let value = ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), ui_widgets::CONTROL),
                    egui::Layout::left_to_right(egui::Align::Center),
                    $body,
                );
                
                #[cfg(not(test))]
                let _ = (&label, &value);
            });
        }};
    }
    field!("msg.907efbd4ce48253b", |ui| {
        saved_connections::group_selector(ui, &mut draft.group);
    });
    field!("msg.0918b4ba92684eaa", |ui| {
        ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(&mut draft.name));
    });
    field!("msg.5a03382f1926059f", |ui| {
        let port_label = crate::i18n::text("msg.90947197f86bfdea");
        let port_label_width = ui_widgets::measure_caption_width(ui, &[port_label]);
        let port_width = 66.0;
        let host_width = (ui.available_width()
            - port_label_width
            - port_width
            - 2.0 * ui.spacing().item_spacing.x)
            .max(32.0);
        let pasted_this_frame = ui.input(|i| {
            i.events
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_)))
        });
        let host_resp = ui.allocate_ui_with_layout(
            egui::vec2(host_width, ui_widgets::CONTROL),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(&mut draft.host)),
        );
        if host_resp.inner.lost_focus() || (host_resp.inner.changed() && pasted_this_frame) {
            split_pasted_ssh_endpoint(&mut draft.host, &mut draft.user, &mut draft.port);
        }
        ui_widgets::field_label(ui, port_label);
        ui.add_sized(
            [port_width, ui_widgets::CONTROL],
            egui::DragValue::new(&mut draft.port).range(1..=65535),
        );
    });
    field!("msg.2a5c42af7c00743b", |ui| {
        ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(&mut draft.user));
    });
    field!("msg.cb1a2074b3a027ff", |ui| {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let width = (ui.available_width() - ui_widgets::CONTROL - ui.spacing().item_spacing.x - 8.0).max(24.0);
            *password_changed |= ui_widgets::secret_text_edit_enabled(
                ui,
                true,
                ui.make_persistent_id("ssh-profile-password"),
                Some(egui::vec2(width, ui_widgets::CONTROL)),
                password,
            )
            .changed();
            result.load_password = ui_widgets::icon_button(
                ui,
                ui_widgets::Icon::Connections,
                crate::i18n::text("msg.14769554b90e5702"),
                false,
                true,
            )
            .clicked();
        });
    });
    field!("msg.722c7446f2d2c5af", |ui| {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let width = (ui.available_width() - ui_widgets::CONTROL - ui.spacing().item_spacing.x).max(32.0);
            ui.allocate_ui_with_layout(
                egui::vec2(width, ui_widgets::CONTROL),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(&mut draft.key))
                        .on_hover_text(crate::i18n::text("msg.44926b756faba661"))
                },
            );
            result.key_file = ui_widgets::icon_button(
                ui,
                ui_widgets::Icon::Folder,
                crate::i18n::text("msg.4be08399e54b6c7b"),
                false,
                true,
            )
            .clicked();
        });
    });
    field!("msg.bd8f871c79bbc7e6", |ui| {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let has_certificate = certificate_file_selected
                || draft.vault_certificate.is_some()
                || !draft.certificate.is_empty();
            let buttons = if has_certificate { 2.0 } else { 1.0 };
            let width = (ui.available_width()
                - buttons * (ui_widgets::CONTROL + ui.spacing().item_spacing.x))
                .max(1.0);
            let status = crate::i18n::text(if certificate_file_selected {
                "msg.88f5b9ee90b268f5"
            } else if draft.vault_certificate.is_some() {
                "msg.8c822b190d4f90fd"
            } else if !draft.certificate.is_empty() {
                "msg.85f4b416203fa331"
            } else {
                "msg.8b245f7562803c4e"
            });
            let label = ui.add_sized(
                [width, ui_widgets::CONTROL],
                egui::Label::new(status).truncate().halign(egui::Align::Min),
            );
            label.on_hover_text(if draft.certificate.is_empty() { status } else { &draft.certificate });
            if has_certificate {
                result.remove_certificate = ui_widgets::icon_button(
                    ui,
                    ui_widgets::Icon::Close,
                    crate::i18n::text("msg.14313f52e3e45e9d"),
                    false,
                    true,
                )
                .clicked();
                if result.remove_certificate {
                    draft.certificate.clear();
                    draft.vault_certificate = None;
                }
            }
            result.certificate_file = ui_widgets::icon_button(
                ui,
                ui_widgets::Icon::Folder,
                crate::i18n::text("msg.98b8815f7256ba96"),
                false,
                true,
            )
            .clicked();
        });
    });
    field!("msg.5a3d139a3992fde9", |ui| {
        ui.horizontal(|ui| {
            draft.icon.show(ui, accent);
            egui::ComboBox::from_id_salt("ssh-profile-icon")
                .width(ui.available_width())
                .truncate()
                .selected_text(draft.icon.label())
                .show_ui(ui, |ui| {
                    for icon in profile_icon::ProfileIcon::ALL {
                        ui.selectable_value(&mut draft.icon, icon, icon.label());
                    }
                });
        });
    });
    field!("msg.5436d2e81a9c2270", |ui| {
        ui_widgets::pasteable_singleline(
            ui,
            egui::TextEdit::singleline(&mut draft.fixed_title)
                .hint_text(crate::i18n::text("msg.022c9a1a98debd2d"))
                .char_limit(96),
        );
    });
    field!("msg.9d6c25d204ace2ce", |ui| {
        if let Err(error) = macros.startup_picker(ui, &mut draft.startup_macro) {
            result.error = Some(format!("{error:#}"));
        }
    });
    field!("msg.ce98d52f12c155c5", |ui| {
        ui_widgets::pasteable_singleline(ui, egui::TextEdit::singleline(&mut draft.jump));
    });
    field!("msg.8fca5c6816b2de44", |ui| {
        ui.add(egui::DragValue::new(&mut draft.keepalive_seconds).range(0..=65535))
            .on_hover_text(crate::i18n::text("msg.d608dfed13b70687"));
    });
    field!("msg.e524088a49ca4df6", |ui| {
        egui::ComboBox::from_id_salt("ssh-encoding")
            .width(ui.available_width())
            .truncate()
            .selected_text(draft.encoding.label())
            .show_ui(ui, |ui| {
                for choice in text_codec::TextEncoding::ALL {
                    ui.selectable_value(&mut draft.encoding, choice, choice.label());
                }
            });
    });
    result
}








