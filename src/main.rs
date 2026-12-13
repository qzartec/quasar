#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
pub(crate) const LINUX_APP_ID: &str = "codebase";
mod ai_assistant;
mod ai_failure;
mod ai_task_budget;
mod ai_auth;
mod ai_auth_ui;
mod ai_catalog_ui;
mod ai_cloud_auth;
mod ai_cloud_cli;
mod ai_cloud_routes;
mod ai_command_validation;
mod ai_connection_ui;
mod ai_connections;
mod ai_copilot;
mod ai_credentials;

mod ai_gitlab;
mod ai_integrations;
mod ai_legacy_migration;
mod ai_legacy_migration_ui;
mod ai_operations_ui;
mod ai_protocols;
mod ai_provider;
mod ai_registry;
mod ai_runtime;
mod ai_security;
mod ai_transport;
#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
mod app_update;
mod browser;
mod calculator;
mod command_proxy;

mod connection_error_log;
mod connection_errors;
mod connection_link;
mod connection_list_transfer;
mod connection_list_transfer_ui;
mod connection_tree;
mod connecting_swarm;
mod dpapi;
mod editor_format;
mod editor_syntax;
mod export_file;
mod file_ops;
mod file_picker;
mod file_picker_broker;
mod files;
mod ftp;
mod ftp_server;
mod ftp_ui;
mod globe;
mod matrix_servers;
mod http_server;
mod i18n;
mod i18n_format;
mod image_viewer;
mod input_inject;
mod input_record;
mod instance;
mod key_generator;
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
mod network_xlsx;
mod nfs_fs;
mod nfs_links;
mod nfs_server;
mod ports;
mod process_tree;
mod profile_icon;
mod protocol_registration;
mod rdp;
mod root_window;
#[cfg(windows)]
mod rdp_camera;
mod rdp_clean_path;
mod rdp_cloud;
mod rdp_entra;
mod rdp_entra_dialog;
mod rdp_entra_worker;
mod rdp_graphics_preset;
mod rdp_location;
mod rdp_relative_input;
#[cfg(windows)]
mod rdp_restricted_admin;
mod rdp_touch_input;
#[cfg(windows)]
mod rdp_touch_win32;
#[cfg(windows)]
mod rdp_smartcard;
#[cfg(windows)]
mod rdp_shell_keys;
mod rdp_file;
mod rdp_rail;
mod rdp_transport;
mod rdp_trace;
mod rdp_usb;
mod rdp_session_failure;
mod rdp_vmconnect;

mod remote_surface;
mod rfb;
mod s3_browser;
mod saved_connections;
mod scheduler;
mod screensaver;
mod server_exposure;
mod server_text;
mod session;
mod session_catalog;
mod session_shortcut;
mod sftp;
mod shared_sessions;
mod socket_view;
mod ssh_agent;
mod ssh_config;
mod ssh_connect;
mod ssh_dialog;
mod ssh_options;
mod ssh_proxy;
mod ssh_reachability;
mod ssh_recent;
mod ssh_server;
mod ssh_session_info;
mod ssh_view_zoom;
mod startup;
mod storage;
mod storage_ui;
mod system_store;
mod telnet;
mod telnet_server;
mod terminal;
mod terminal_toolbar;
mod terminal_arabic_forms;
mod terminal_bell;
mod terminal_bidi;
mod terminal_compat;
mod terminal_directory;
mod terminal_fonts;
mod terminal_highlight;
mod terminal_ime;
mod terminal_input;
mod terminal_io;
mod terminal_keypad;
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
mod transfer_queue;
mod transfer_stage;
mod tray;
mod tunnel;
mod ui_dialogs;

mod ui_fonts;



mod ui_widgets;
mod vault;
mod vnc;
mod vnc_server;
mod wake_on_lan;
mod winrm;
mod workspace_tabs;
mod x11;
#[cfg(any(target_os = "linux", windows))]
mod x11_nested;

use eframe::egui::{self, Color32, RichText};
use session::Session;
use terminal::Terminal;
use workspace_tabs::SplitLayout;

fn window_icon() -> std::sync::Arc<egui::IconData> {
    static ICON: std::sync::OnceLock<std::sync::Arc<egui::IconData>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let image = image::load_from_memory_with_format(
            include_bytes!("../assets/codebase-256.png"),
            image::ImageFormat::Png,
        )
        .expect("embedded application icon")
        .to_rgba8();
        let (width, height) = (image.width(), image.height());
        std::sync::Arc::new(egui::IconData {
            rgba: image.into_raw(),
            width,
            height,
        })
    })
    .clone()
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
            1.,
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
            egui::Stroke::new(1., egui::Color32::from_rgb(48, 72, 54)),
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
                egui::Stroke::new(2., color),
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
                    egui::Stroke::new(1., egui::Color32::from_rgb(44, 64, 48)),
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
                            egui::Stroke::new(1., grid_color),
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
                        egui::Stroke::new(1., color),
                    );
                }

                painter.line_segment(
                    [plot.left_top(), plot.left_bottom()],
                    egui::Stroke::new(1., axis_color),
                );
                painter.line_segment(
                    [plot.left_bottom(), plot.right_bottom()],
                    egui::Stroke::new(1., axis_color),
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
                            egui::Stroke::new(1., grid_color.gamma_multiply(0.8)),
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
                        egui::Stroke::new(4.5, seg_color.gamma_multiply(0.20)),
                    );
                    data_painter.line_segment([p0, p1], egui::Stroke::new(2.0, seg_color));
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
                                egui::Stroke::new(1., egui::Color32::from_gray(140)),
                            );
                            data_painter.circle_stroke(
                                pos,
                                4.5,
                                egui::Stroke::new(1.5, egui::Color32::WHITE),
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
                                egui::Stroke::new(1., color.gamma_multiply(0.8)),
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



fn desktop_options(viewport: egui::ViewportBuilder) -> eframe::NativeOptions {
    #[cfg(windows)]
    if std::env::var_os("BATAT_RENDERER").as_deref() != Some(std::ffi::OsStr::new("glow")) {
        return eframe::NativeOptions {
            viewport,
            renderer: eframe::Renderer::Wgpu,
            wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
                supported_backends: eframe::wgpu::Backends::DX12,
                ..Default::default()
            },
            ..Default::default()
        };
    }
    eframe::NativeOptions {
        viewport,
        ..Default::default()
    }
}

fn main() -> eframe::Result<()> {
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
    let language_error = i18n::initialize()
        .err()
        .map(|error| i18n::phrase("msg.ff670e0561c59be6", &[("error", format!("{error:#}"))]));
    let mailbox = match instance::connect(startup.action.as_ref(), startup.new_window) {
        Ok(instance::Launch::Forwarded) => return Ok(()),
        Ok(instance::Launch::Owner(mailbox)) => Some(mailbox),
        Ok(instance::Launch::Separate) | Err(_) => None,
    };
    let root_state = root_window::State::load();
    let options = desktop_options(
        root_state.viewport()
            .with_app_id(LINUX_APP_ID)
            .with_decorations(false)
            .with_icon(window_icon()),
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
                if !startup.temporary || is_downgrade {
                    app.app_update.start(
                        &cc.egui_ctx,
                        startup.portable,
                        update_exit_ticket,
                        is_downgrade,
                    );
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
    submitted_line: Option<Vec<u8>>,
}



impl SplitLayout {
    fn rectangles(self, area: egui::Rect) -> [egui::Rect; 2] {
        let stacked = self == Self::Stacked || (self == Self::Auto && area.width() < 760.0);
        let center = area.center();
        if stacked {
            let gap = 4.0_f32.min(area.height() / 2.0);
            [
                egui::Rect::from_min_max(area.min, egui::pos2(area.right(), center.y - gap)),
                egui::Rect::from_min_max(egui::pos2(area.left(), center.y + gap), area.max),
            ]
        } else {
            let gap = 4.0_f32.min(area.width() / 2.0);
            [
                egui::Rect::from_min_max(area.min, egui::pos2(center.x - gap, area.bottom())),
                egui::Rect::from_min_max(egui::pos2(center.x + gap, area.top()), area.max),
            ]
        }
    }
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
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
    draft: Session,
    draft_error: String,
    draft_password: zeroize::Zeroizing<String>,
    draft_password_changed: bool,
    draft_certificate_file: Option<std::path::PathBuf>,
    draft_certificate_import: Option<std::sync::mpsc::Receiver<anyhow::Result<String>>>,
    connect_after_certificate_import: bool,
    draft_connection_test: Option<(String, u16, std::sync::mpsc::Receiver<bool>)>,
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
    browser_processes: launchers::Manager,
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

impl App {
    fn navigation(&mut self, ui: &mut egui::Ui) {
        if ui_widgets::icon_button(
            ui,
            ui_widgets::Icon::NewConnection,
            crate::i18n::text("msg.8927965126ebb27d"),
            false,
            true,
        )
        .clicked()
        {
            self.open(None);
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
        let explorer_available = self.ssh_explorer_available();
        let explorer_hidden = explorer_available && !self.ssh_explorer_open();
        let remind = explorer_hidden
            && !self.appearance.reduced_motion()
            && self.tabs.get(self.selected).is_some_and(Terminal::ssh_authenticated);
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
                if navigation_menu::window_item(
                    ui,
                    crate::i18n::text(command_palette::TITLE),
                    self.command_palette.is_open(),
                    true,
                )
                .on_hover_text(ui.ctx().format_shortcut(&command_palette::SHORTCUT))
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
                menu_window(
                    ui, crate::i18n::text("msg.7b7b66bbe4d80741"), &mut self.wake.visible,
                    ui_dialogs::Window::new("msg.08527d733696b982"),
                );
                menu_window(
                    ui,
                    crate::i18n::text("msg.a84920d37bc8ffb1"),
                    &mut self.winrm.open,
                    ui_dialogs::Window::new("msg.a84920d37bc8ffb1").id(egui::Id::new("winrm-connect")),
                );
                menu_item(
                    ui,
                    "msg.74160c38485f6064",
                    &mut self.sockets.visible,
                );
                menu_item(
                    ui,
                    "msg.e50df7e7e82f7aed",
                    &mut self.scanner.visible,
                );
                menu_item(
                    ui,
                    "msg.ad8b443d19becb9a",
                    &mut self.diagnostics.visible,
                );
                self.diagnostics.ping_menu_item(ui);
                self.diagnostics.trace_menu_item(ui, false);
                self.diagnostics.trace_menu_item(ui, true);
            },
        );
        
    }

    fn add_connection_menu(&mut self, ui: &mut egui::Ui) {
        ui_widgets::icon_menu(
            ui,
            ui_widgets::Icon::Plus,
            crate::i18n::text("msg.19bb65cdf34ab271"),
            |ui| {
                if ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.01c4d3c21642b217"), true).clicked() {
                    self.new_session();
                    ui.close_menu();
                }
                if ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.723f1c9ddeaf4943"), true)
                    .clicked()
                {
                    self.ftp.open_new_connection_form();
                    ui_dialogs::Window::new("msg.a4303f9e40ad0869")
                        .id(egui::Id::new("file-connection-editor"))
                        .focus_existing(ui.ctx());
                    ui.close_menu();
                }
                if ui_widgets::tree_menu_item(
                    ui,
                    crate::i18n::text("msg.f54ab2de595965ca"),
                    self.network_shares.can_open(network_shares::Protocol::Smb),
                )
                .clicked()
                {
                    self.network_shares.open(network_shares::Protocol::Smb);
                    network_shares::Manager::focus_form(ui.ctx());
                    ui.close_menu();
                }
                if self.network_shares.nfs_menu_button(ui).clicked() {
                    self.network_shares.open(network_shares::Protocol::Nfs);
                    network_shares::Manager::focus_form(ui.ctx());
                    ui.close_menu();
                }
                menu_window(
                    ui,
                    crate::i18n::text("msg.84d31b11511895f8"),
                    &mut self.s3.visible,
                    ui_dialogs::Window::new("msg.1b651a3d59685c51"),
                );
                if ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.381e4b6890ae5f48"), true).clicked() {
                    self.rdp.open_new_connection_form(ui.ctx());
                    ui.close_menu();
                }
                if ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.e41a2b6503b00fb4"), true).clicked() {
                    self.vnc.show_connection_form();
                    vnc::Manager::focus_window(ui.ctx());
                    ui.close_menu();
                }
                menu_window(
                    ui,
                    crate::i18n::text("msg.30354bcbc9c870bc"),
                    &mut self.ports.visible,
                    ui_dialogs::Window::new("msg.6f0720f9f58bc9f2"),
                );
            },
        );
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
        self.active_rdp_tab.is_some() && self.rdp.has_clients()
    }

    fn ssh_explorer_available(&self) -> bool {
        !self.rdp_tab_active()
            && self
                .tabs
                .get(self.selected)
                .is_some_and(|tab| tab.has_ssh_explorer())
    }

    fn set_ssh_explorer_visible(&mut self, visible: bool) {
        if self.rdp_tab_active() {
            return;
        }
        if let Some(tab) = self.tabs.get(self.selected) {
            self.ssh_explorer_visible.insert(tab.id, visible);
        }
    }

    fn ssh_explorer_open(&self) -> bool {
        self.tabs.get(self.selected).is_some_and(|tab| {
                self.ssh_explorer_visible.get(&tab.id).copied().unwrap_or(false)
            })
            && self.ssh_explorer_available()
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
                .tabs
                .get(self.selected)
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
        let ended = self.tabs.get(self.selected).is_none_or(|tab| tab.ended);
        let authenticated = self
            .tabs
            .get(self.selected)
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
            let size = self.tabs[self.selected]
                .ssh_profile_for_navigation()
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
            if ui_widgets::icon_button(
                ui,
                ui_widgets::Icon::Search,
                crate::i18n::text("msg.2539fd163c97d98b"),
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
        if self.connection_search {
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(crate::i18n::text("msg.c45566f7ef3b2834")),
            );
            if focus_search {
                response.request_focus();
            }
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
        use connection_tree::{Bookmark, Entry as BookmarkEntry, Group};
        let mut groups = Group::default();
        let mut all_groups = Group::default();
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
        for (index, entry) in other_profiles.iter().enumerate() {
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
                let actions = groups.show(
                    ui,
                    !filter.is_empty(),
                    false,
                    &mut moving,
                    &mut self.connection_selection,
                    |ui, item, selected| match item {
                    BookmarkEntry::Ssh(index) => {
                        let profile = &self.sessions[index];
                        ui.horizontal(|ui| {
                            self.ssh_reachability.indicator(ui, &profile.host);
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
                            let card = saved_connections::card(
                                ui,
                                &profile.name,
                                &format!(
                                    "{}@{}:{}",
                                    profile.user, profile.host, profile.port
                                ),
                                &detail,
                                selected,
                            );
                            match card.action(Some(!self.shortcuts.busy())) {
                                Some(CardAction::Connect) => connect_selection = true,
                                Some(CardAction::Edit) => edit = Some((index, profile.clone())),
                                Some(CardAction::Duplicate) => duplicate = Some(item),
                                Some(CardAction::Shortcut) => shortcut = Some(index),
                                Some(CardAction::Remove) => remove = Some(index),
                                Some(CardAction::Trace) => {}
                                None => {}
                            }
                            card.response
                        })
                        .inner
                    }
                    BookmarkEntry::Other(index) => {
                        let entry = &other_profiles[index];
                        let card = entry.card(ui, selected);
                        match card.action(None) {
                            Some(CardAction::Connect) => connect_selection = true,
                            Some(CardAction::Edit) => other_edit = Some(entry.clone()),
                            Some(CardAction::Duplicate) => duplicate = Some(item),
                            Some(CardAction::Remove) => other_remove = Some(entry.clone()),
                            Some(CardAction::Trace) => self.saved_launch_queue.push_back((entry.clone(), true, self.vault.cancellation_epoch())),
                            Some(CardAction::Shortcut) | None => {}
                        }
                        card.response
                    }
                });
                let launch_entries = if let Some(group) = actions.group {
                    all_groups.entries_in(&group)
                } else if connect_selection {
                    groups.selected_entries(&self.connection_selection)
                } else {
                    actions.selected
                };
                for item in launch_entries {
                    match item {
                        BookmarkEntry::Ssh(index) => self.saved_ssh_queue.push_back(self.sessions[index].clone()),
                        BookmarkEntry::Other(index) => self.saved_launch_queue.push_back((other_profiles[index].clone(), false, self.vault.cancellation_epoch())),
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
                                        if response.double_clicked() {
                                            launch = Some(profile.clone());
                                        }
                                    });
                                });
                            }
                        });
                        group.header_response.context_menu(|ui| {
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
                    for (label, profiles) in self.shared.grouped("") {
                        if label == target {
                            self.saved_ssh_queue.extend(profiles.into_iter().cloned());
                        }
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
        if let Some((index, profile)) = edit {
            self.profile_picker = None;
            self.draft_certificate_file = None;
            self.draft_certificate_import = None;
            self.draft_certificate_unlock = None;
            self.draft_password = zeroize::Zeroizing::new(String::new());
            self.draft_password_changed = false;
            if self.vault.available() && self.vault.has_saved(&profile) {
                self.vault.request(&profile);
            }
            self.draft = profile;
            self.draft.apply_connection_defaults();
            self.draft_error.clear();
            self.editing_session = Some(index);
            self.dialog = true;
        }
        if let Some(i) = remove {
            self.pending_saved_remove = self.sessions.get(i).cloned();
            self.pending_other_remove = None;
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
                    let shown = self.appearance.setup_open();
                    if navigation_menu::window_item(ui, label, shown, true).clicked() {
                        if shown {
                            self.appearance.close_setup();
                        } else {
                            self.appearance.open_setup();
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
                Setting::Agent => menu_item(ui, key, &mut self.ssh_agent.visible),
                Setting::Proxy => menu_item(ui, key, &mut self.network_proxy.open),
                Setting::Storage => menu_item(ui, key, &mut self.storage_settings.visible),
                Setting::Links => menu_item(ui, key, &mut self.protocol_settings.visible),
                Setting::X11 => menu_item(ui, key, &mut self.x11_settings.visible),
                Setting::Ai => menu_window(
                    ui, label, &mut self.ai.settings_visible,
                    ui_dialogs::Window::new("msg.de885e7fab91760a").id(egui::Id::new("ai-settings")),
                ),
                Setting::Log => menu_item(ui, key, &mut self.connection_error_log.visible),
                Setting::Notices => {
                    let notices = find_third_party_notices();
                    if let Some(path) = notices {
                        if ui_widgets::tree_menu_item(ui, label, true).clicked() {
                            if let Err(error) = open::that(path) {
                                self.error = crate::tr_format!("msg.8f85e72ad2abf9a6", error = error);
                            }
                            ui.close_menu();
                        }
                    } else {
                        ui_widgets::tree_menu_item(ui, label, false);
                    }
                }
                Setting::CheckUpdates => {
                    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                    {
                        let enabled =
                            !ui_dialogs::modal_blocks_viewport(ui.ctx(), ui.ctx().viewport_id());
                        if ui_widgets::tree_menu_item(ui, label, enabled).clicked() {
                            self.app_update.check_now(ui.ctx());
                            ui.close_menu();
                        }
                    }
                    #[cfg(not(all(any(windows, target_os = "linux"), target_arch = "x86_64")))]
                    ui_widgets::tree_menu_item(ui, label, false);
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
        match action {
            Action::Focus => {}
            Action::Terminal => self.open(None),
            Action::SshProfile(id) => {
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
            Action::ConnectionLink(link) => match connection_link::ssh_profile(&link) {
                Ok(profile) if self.connection_links.len() < 16 => {
                    self.connection_links.push_back(profile)
                }
                Ok(_) => self.error = crate::i18n::text("msg.a249a85e2c1ac085").into(),
                Err(error) => self.error = format!("{error:#}"),
            },
            Action::Folder(path) => self.files.open_local_folder(path),
            Action::Settings => self.storage_settings.visible = true,
            Action::Setup => self.appearance.open_setup(),
            Action::Downgrade => {
                #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                self.app_update.start_downgrade(ctx);
                #[cfg(not(all(any(windows, target_os = "linux"), target_arch = "x86_64")))]
                let _ = ctx;
            }
            Action::Image(path) => self.images.open_path(path),
            Action::LocalPorts => self.sockets.visible = true,
            Action::Calculator => self.calculator.visible = true,
            Action::Browser(target) => {
                self.browser_processes.open_browser(&target);
                if let Some(error) = self.browser_processes.take_error() {
                    self.error = error;
                }
            }
        }
    }

    fn confirm_connection_link(&mut self, ctx: &egui::Context) {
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
            });
        if connect {
            if let Some(profile) = self.connection_links.pop_front() {
                self.open(Some(profile));
            }
        } else if cancel || !open {
            self.connection_links.pop_front();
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
                !tab.ended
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
        if input.viewport_id != egui::ViewportId::ROOT
            || self.command_palette.is_open()
            || ui_dialogs::modal_is_open(ctx)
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
        if let Some(tab) = (!self.rdp_tab_active())
            .then(|| self.tabs.get(self.selected))
            .flatten()
            .filter(|tab| tab.ssh_authenticated())
        {
            if let Some(profile) = tab.ssh_profile_for_navigation() {
                if self.ssh_explorer_open() {
                    let keys = self.files.explorer_has_focus(ctx);
                    let wheel = self
                        .ssh_explorer_rect
                        .is_some_and(|rect| pointer.is_some_and(|pos| rect.contains(pos)));
                    let (steps, reset) =
                        terminal_input::take_font_zoom_with_reset_for(&mut input.events, keys, wheel);
                    if reset || steps != 0.0 {
                        let view = ssh_view_zoom::View::Explorer;
                        let default_size = egui::TextStyle::Body.resolve(&ctx.style()).size;
                        let next = if reset {
                            default_size
                        } else {
                            self.ssh_view_zoom
                                .get_or_average(profile, view)
                                .unwrap_or(default_size)
                                + steps
                        };
                        self.ssh_view_zoom.set(profile, view, next);
                    }
                }
                if self.ai.panel_height(tab.id, 1000.0) > 0. {
                    let keys = self.ai.panel_has_focus(ctx, tab.id);
                    let wheel = self
                        .ssh_ai_panel_rect
                        .is_some_and(|rect| pointer.is_some_and(|pos| rect.contains(pos)));
                    let (steps, reset) =
                        terminal_input::take_font_zoom_with_reset_for(&mut input.events, keys, wheel);
                    if reset || steps != 0.0 {
                        let view = ssh_view_zoom::View::Ai;
                        let default_size = egui::TextStyle::Body.resolve(&ctx.style()).size;
                        let next = if reset {
                            default_size
                        } else {
                            self.ssh_view_zoom
                                .get_or_average(profile, view)
                                .unwrap_or(default_size)
                                + steps
                        };
                        self.ssh_view_zoom.set(profile, view, next);
                    }
                }
            }
        }
        let Some(tab) = self.tabs.iter_mut().find(|tab| {
            let canvas = Self::terminal_input_id(tab);
            let input_id = if tab.compatibility.line_mode {
                canvas.with("line-editor")
            } else {
                canvas
            };
            tab.ssh_authenticated()
                && !tab.ime.is_composing()
                && ctx.memory(|memory| memory.has_focus(input_id))
        }) else {
            return;
        };
        let steps = terminal_input::take_font_zoom(&mut input.events);
        if steps != 0.0 {
            let default = tab
                .ssh_options()
                .and_then(|options| options.font_size)
                .map_or(self.appearance.font_size(), |size| {
                    f32::from(size.clamp(12, 26))
                });
            let size = (tab.font_zoom.unwrap_or(default) + steps).clamp(8.0, 40.0);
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
        self.draft_connection_test = None;
        self.profile_picker = None;
        self.draft_certificate_file = None;
        self.draft_certificate_import = None;
        self.draft_certificate_unlock = None;
        self.draft_password = zeroize::Zeroizing::new(String::new());
        self.draft_password_changed = false;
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
            browser_processes: launchers::Manager::browser_only(),
        };
        if !app.error.is_empty() {
            app.message_log.push(app.error.clone());
        }
        if let Some(err) = close_preference_error {
            app.message_log.push(err);
        }
        if !app.workspace_tabs.has_pending_restore() {
            match workspace_tabs::load_pinned_checked() {
                Ok(Some(pinned)) => app.reopen_tabs(pinned),
                Ok(None) => {}
                Err(err) => app.message_log.push(format!("{err:#}")),
            }
        }
        app
    }

    fn open(&mut self, profile: Option<Session>) {
        if let Some(profile) = profile.as_ref() {
            if profile.x11 && self.x11_settings.starting() {
                if self.x11_pending_profiles.len() < 16 {
                    self.x11_pending_profiles.push_back(profile.clone());
                } else {
                    self.error = crate::i18n::text("msg.f1638430783afb97").into();
                }
                return;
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
        let mut command = command_profile.command_with_terminal_options(&diagnostic.options())?;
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
        if profile.jump.trim().is_empty() && profile.file_proxy.is_none() {
            self.ssh_reachability.start(&profile.host);
        }
        profile.options.validate()?;
        let origin = profile.clone();
        let mut launch_profile = profile;
        if launch_profile.options.connect_method == ssh_options::ConnectMethod::Auto {
            let key = vault::profile_key(&launch_profile);
            if let Some(&cached) = self.ssh_auto_route_cache.get(&key) {
                if !cached.is_openssh() {
                    launch_profile.options.connect_method = cached;
                }
            }
        }
        if !launch_profile.uses_openssh() {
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
            self.ssh_auto_route_cache.insert(origin_key, method);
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
        let password = std::mem::take(&mut self.draft_password);
        let password = if self.draft_password_changed { password } else { Default::default() };
        self.draft_password_changed = false;
        self.sessions = updated;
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

    fn push_terminal(&mut self, mut terminal: Terminal) {
        if self.active_rdp_tab.take().is_some() {
            self.rdp.release_all_input();
        }
        if terminal.ssh_host().is_some() {
            self.pending_ssh_focus = Some(terminal.id);
        }
        terminal.font_zoom = terminal.ssh_profile_for_navigation()
            .and_then(|profile| self.ssh_view_zoom.get_or_average(profile, ssh_view_zoom::View::Terminal));
        terminal.configure_history(self.appearance.scrollback_lines());
        self.tabs.push(terminal);
        self.selected = self.tabs.len() - 1;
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
        if let Some(visible) = self.ssh_explorer_visible.remove(&target) {
            self.ssh_explorer_visible.insert(terminal.id, visible);
        }
        terminal.font_zoom = terminal.ssh_profile_for_navigation()
            .and_then(|profile| self.ssh_view_zoom.get_or_average(profile, ssh_view_zoom::View::Terminal));
        terminal.configure_history(self.appearance.scrollback_lines());
        if let Some(pair) = &mut self.split_tabs {
            for id in pair {
                if *id == target {
                    *id = terminal.id;
                }
            }
        }
        terminal.pinned = self.tabs[index].pinned;
        terminal.custom_title = self.tabs[index].custom_title.clone();
        if terminal.ssh_host().is_some() && !preserve_selection {
            self.selected = index;
            self.pending_ssh_focus = Some(terminal.id);
        }
        self.tabs[index] = terminal;
        Ok(())
    }

    fn reconnect_terminal_tab(&mut self, target: u64, profile: terminal::Reconnect) {
        if let terminal::Reconnect::Ssh(ref ssh_profile) = profile {
            let needs_cert_unlock =
                ssh_profile.vault_certificate.is_some() && !self.vault.is_unlocked();
            let needs_proxy_creds = !network_proxy::credentials_ready()
                && (!self.vault.is_status_loaded()
                    || (!self.vault.is_unlocked() && self.vault.may_have_vault())
                    || network_proxy::connection_vault_load_pending(&self.vault));
            if needs_cert_unlock || needs_proxy_creds {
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
                    self.error = crate::i18n::text("msg.f1638430783afb97").into();
                }
                return;
            }
        }
        let result = match profile {
            terminal::Reconnect::Local(encoding) => self
                .local_terminal(encoding)
                .and_then(|tab| self.replace_terminal(target, tab)),
            terminal::Reconnect::Ssh(profile) => {
                let saved_pw = self.files.terminal_password(target);
                self.connect_ssh_terminal_with_options(profile, saved_pw.clone(), true)
                    .and_then(|tab| {
                        if let Some(pw) = saved_pw {
                            self.files.set_terminal_password(tab.id, pw);
                        }
                        self.replace_terminal(target, tab)
                    })
            }
            terminal::Reconnect::Port(profile) => self
                .ports
                .reconnect(profile, target)
                .and_then(|opened| match opened {
                    Some(opened) => self.replace_terminal(target, opened.terminal),
                    None => Ok(()),
                }),
            terminal::Reconnect::Launcher(_) => Ok(()),
        };
        if let Err(error) = result {
            self.error = format!("{error:#}");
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
        self.tabs.remove(index);
        if index < self.selected {
            self.selected -= 1;
        }
        self.selected = self.selected.min(self.tabs.len().saturating_sub(1));
        if self.split_tabs.is_some_and(|pair| pair.contains(&id)) {
            self.split_tabs = None;
        }
        if self.pending_close == Some(id) {
            self.pending_close = None;
        }
        if self.pending_ssh_focus == Some(id) {
            self.pending_ssh_focus = None;
        }
        if self.ssh_agent_tab == Some(id) {
            self.ssh_agent_tab = None;
            self.ssh_agent.refresh();
        }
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
            if let Err(error) = self.replace_terminal(target, opened.terminal) {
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
        if let Some(split) = restore.split {
            let [first, second] = split.tabs;
            if let (Some(left_id), Some(right_id)) = (
                restore.opened.get(first).copied().flatten(),
                restore.opened.get(second).copied().flatten(),
            ) {
                if let (Some(left_index), Some(right_index)) = (
                    self.tabs.iter().position(|tab| tab.id == left_id),
                    self.tabs.iter().position(|tab| tab.id == right_id),
                ) {
                    self.split_tabs = Some([left_id, right_id]);
                    self.split_layout = split.layout;
                    selected = Some(
                        selected
                            .filter(|&index| index == left_index || index == right_index)
                            .unwrap_or(left_index),
                    );
                }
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
        for tab in &self.tabs {
            if !tab.pinned {
                continue;
            }
            if let Some(saved_tab) = tab.workspace_tab() {
                snapshot.tabs.push(saved_tab);
                snapshot.tab_meta.push(workspace_tabs::TabMeta {
                    pinned: true,
                    custom_title: tab.custom_title.clone(),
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
            snapshot.selected = Some(0);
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

    fn observe_workspace(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|input| input.viewport().close_requested());
        if self.restoring_tabs.is_some() && !closing {
            return;
        }
        let mut snapshot = workspace_tabs::Snapshot::default();
        let mut split_indices = [None, None];
        for (index, tab) in self.tabs.iter().enumerate() {
            if let Some(saved_tab) = tab.workspace_tab() {
                if index == self.selected {
                    snapshot.selected = Some(snapshot.tabs.len());
                }
                if let Some(pair) = self.split_tabs {
                    if let Some(slot) = pair.iter().position(|&id| id == tab.id) {
                        split_indices[slot] = Some(snapshot.tabs.len());
                    }
                }
                snapshot.tabs.push(saved_tab);
                snapshot.tab_meta.push(workspace_tabs::TabMeta {
                    pinned: tab.pinned,
                    custom_title: tab.custom_title.clone(),
                });
            }
        }
        if let [Some(left), Some(right)] = split_indices {
            snapshot.split = Some(workspace_tabs::Split {
                tabs: [left, right],
                layout: self.split_layout,
            });
        }
        snapshot.sessions_collapsed =
            !self.sessions_visible && snapshot.tab_meta.iter().any(|meta| meta.pinned);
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
                    self.app_update.commit_shutdown(ctx);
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
        let vault_epoch = self.vault.cancellation_epoch();
        self.saved_launch_queue.retain(|(_, _, epoch)| *epoch == vault_epoch);
        let mut rdp_needs_vault = false;
        let mut rdp_proxy_missing = false;
        let mut waiting_vault_status = false;
        self.saved_launch_queue.retain(|(entry, _, _)| {
            if entry.kind != saved_connections::Kind::Rdp {
                return true;
            }
            if !self.rdp.saved_entry_uses_global_proxy(entry) || network_proxy::credentials_ready()
            {
                return true;
            }
            if !self.vault.is_status_loaded() {
                waiting_vault_status = true;
                return true;
            }
            if !self.vault.is_unlocked() && self.vault.may_have_vault() {
                rdp_needs_vault = true;
                return true;
            }
            if self.vault.is_unlocked() && network_proxy::connection_vault_load_pending(&self.vault) {
                return true;
            }
            rdp_proxy_missing = true;
            false
        });
        if waiting_vault_status {
            ctx.request_repaint_after(std::time::Duration::from_millis(25));
        }
        if rdp_needs_vault {
            self.vault.visible = true;
        }
        if rdp_proxy_missing {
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
                Kind::S3 => !self.s3.saved_launch_pending(),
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

    fn send(&mut self, bytes: &[u8]) {
        self.send_with(|_| bytes.to_vec());
    }

    fn send_with(&mut self, encode: impl Fn(&Terminal) -> Vec<u8>) {
        self.send_terminal_input(|tab| {
            let bytes = encode(tab);
            tab.write(&bytes)?;
            Ok(bytes)
        });
    }

    fn multiple_live_terminals(&self) -> bool {
        let mut terminals = self.tabs.iter().filter(|tab| !tab.ended);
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
            if !tab.ended
                && (i == self.selected
                    || (broadcast
                        && !agent_selected
                        && !selected_unauth_ssh
                        && !agent
                        && !unauth_ssh))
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

    fn show_workspace_ui(&mut self, ctx: &egui::Context) -> bool {
        let compact = ctx.screen_rect().width() < 850.;
        egui::TopBottomPanel::top("brand").show(ctx, |ui| {
            render_main_window_header(
                ui,
                compact,
                self.tabs.is_empty() && !self.rdp.has_clients(),
                self.appearance.reduced_motion(),
                !ui_dialogs::modal_is_open(ctx),
            );
        });
        if !ui_dialogs::modal_is_open(ctx)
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
        let mut layout_focus = false;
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
        let ssh_profile = self
            .tabs
            .get(self.selected)
            .and_then(|tab| match tab.workspace_tab() {
                Some(workspace_tabs::Tab::Ssh(profile)) if !tab.ended => Some(profile),
                _ => None,
            });
        self.files
            .retain_ssh(&self.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>());
        if let Some(profile) = &ssh_profile {
            let tab = &self.tabs[self.selected];
            let explorer_visible = self.ssh_explorer_open();
            let authenticated = tab.ssh_authenticated();
            let attach_explorer = (self.files.visible || explorer_visible) && authenticated;
            if attach_explorer
                || (!profile.uses_openssh() && (!profile.separate_explorer() || !authenticated))
            {
                self.files.ensure_ssh(
                    tab.id,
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
            let available = if profile.vault_certificate.is_some() && !self.vault.is_unlocked() {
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
            let mut open = true;
            let mut confirmed = false;
            let mut cancel = false;
            ui_dialogs::Window::new("msg.3970fdcea77bba8c")
                .id(egui::Id::new("saved-other-delete-confirmation"))
                .open(&mut open)
                .modal(true)
                .show(ctx, |ui| {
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
            let mut open = true;
            let mut confirmed = false;
            let mut cancel = false;
            ui_dialogs::Window::new("msg.3970fdcea77bba8c")
                .id(egui::Id::new("saved-ssh-delete-confirmation"))
                .open(&mut open)
                .modal(true)
                .show(ctx, |ui| {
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
        self.app_update.show_banner(
            ctx,
            self.appearance.reduced_motion(),
            !ui_dialogs::modal_is_open(ctx),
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
                let rdp_tabs = self.rdp.tab_entries();
                if self.tabs.is_empty() && rdp_tabs.is_empty() {
                    self.active_rdp_tab = None;
                    let other_profiles = self.other_saved_entries();
                    let mut matrix_targets: Vec<_> = self.sessions.iter().map(|profile| {
                        matrix_servers::ServerTarget {
                            key: saved_connections::credential_key("welcome-ssh", (
                                &profile.name, &profile.group, &profile.host, &profile.user, profile.port,
                            )),
                            label: if profile.name.trim().is_empty() {
                                profile.host.clone()
                            } else {
                                profile.name.clone()
                            },
                            address: profile.host.clone(),
                            group: profile.group.clone(),
                            ping_host: (!cfg!(test)).then(|| profile.host.clone()),
                        }
                    }).chain(other_profiles.iter().map(|entry| {
                        matrix_servers::ServerTarget {
                            key: entry.welcome_key(),
                            label: entry.name.clone(),
                            address: entry.address.clone(),
                            group: entry.group.clone(),
                            ping_host: if cfg!(test) { None } else { entry.ping_host.clone() },
                        }
                    })).collect();
                    let mut occurrences = std::collections::HashMap::new();
                    for server in &mut matrix_targets {
                        let occurrence = occurrences.entry(server.key.clone()).or_insert(0usize);
                        if *occurrence > 0 {
                            server.key.push_str(&format!(":{occurrence}"));
                        }
                        *occurrence += 1;
                    }
                    if let Some(index) = self.appearance.welcome(ui, &matrix_targets) {
                        if let Some(profile) = self.sessions.get(index).cloned() {
                            self.saved_ssh_queue.push_back(profile);
                        } else if let Some(entry) = other_profiles.get(index - self.sessions.len()).cloned() {
                            self.saved_launch_queue.push_back((entry, false, self.vault.cancellation_epoch()));
                        }
                    }
                    return;
                }
                let mut focus_terminal = layout_focus;
                if let Some(rdp_id) = self.active_rdp_tab {
                    if !rdp_tabs.iter().any(|(id, _, _)| *id == rdp_id) {
                        self.active_rdp_tab = if self.tabs.is_empty() {
                            self.rdp.selected_client_id()
                        } else {
                            None
                        };
                    }
                } else if self.tabs.is_empty() && !rdp_tabs.is_empty() {
                    self.active_rdp_tab = self.rdp.selected_client_id();
                }
                let terminal_count = self.tabs.len();
                let mut titles: Vec<_> = self
                    .tabs
                    .iter()
                    .map(|tab| {
                        let title = if let Some(custom) = tab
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
                        (tab.id, title)
                    })
                    .collect();
                for (rdp_id, title, _) in &rdp_tabs {
                    titles.push((rdp_id | (1u64 << 63), title.clone()));
                }
                let active_rdp_index = self
                    .active_rdp_tab
                    .and_then(|rdp_id| rdp_tabs.iter().position(|(id, _, _)| *id == rdp_id));
                let unified_selected = active_rdp_index
                    .map(|index| terminal_count + index)
                    .unwrap_or_else(|| self.selected.min(titles.len().saturating_sub(1)));
                let duplicate = if active_rdp_index.is_some() {
                    None
                } else {
                    self.tabs
                        .get(self.selected)
                        .and_then(|tab| match tab.workspace_tab() {
                            Some(workspace_tabs::Tab::Ssh(profile)) => Some(profile),
                            _ => None,
                        })
                };
                let action = ui
                    .horizontal(|ui| {
                        if active_rdp_index.is_none() {
                            if let Some(id) = self.tabs.get(self.selected).map(|tab| tab.id) {
                                focus_terminal |= self.terminal_layout_controls(ui, id);
                            }
                        }
                        let mut activity: Vec<_> =
                            self.tabs.iter().map(Terminal::unread_output).collect();
                        activity.resize(titles.len(), false);
                        let mut ended: Vec<_> = self.tabs.iter().map(|tab| tab.ended).collect();
                        for (_, _, disconnected) in &rdp_tabs {
                            ended.push(*disconnected);
                        }
                        let mut reconnected: Vec<_> = self
                            .tabs
                            .iter()
                            .map(|tab| {
                                tab.reconnected_attention
                                    || self.files.parked_needs_attention(tab.id)
                            })
                            .collect();
                        for (rdp_id, _, _) in &rdp_tabs {
                            reconnected.push(self.rdp.client_needs_attention(*rdp_id));
                        }
                        let mut pinned: Vec<_> = self.tabs.iter().map(|tab| tab.pinned).collect();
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
                                    |index| {
                                        self.tabs.get(index).and_then(|tab| {
                                            tab.ssh_profile_for_navigation().map(|profile| {
                                                format!(
                                                    "{}@{}:{}",
                                                    profile.user, profile.host, profile.port
                                                )
                                            })
                                        })
                                    },
                                )
                            })
                            .flatten();
                        let mut action = ui_widgets::tab_strip_with_capabilities(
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
                        );
                        if titles.len() > 1 && action.selected == Some(unified_selected) {
                            let request = ui.make_persistent_id("open-tab-search-request");
                            ui.data_mut(|d| d.insert_temp(request, true));
                            ui.ctx().request_repaint();
                            action.selected = None;
                        }
                        action.selected = picked.or(action.selected);
                        action
                    })
                    .inner;
                if let Some(index) = action.selected {
                    if index < terminal_count {
                        if self.active_rdp_tab.is_some() {
                            self.rdp.release_all_input();
                        }
                        self.active_rdp_tab = None;
                        self.selected = index;
                        self.tabs[index].mark_output_read();
                        self.tabs[index].reconnected_attention = false;
                        focus_terminal = true;
                    } else {
                        let rdp_idx = index - terminal_count;
                        self.rdp.select_client(rdp_idx);
                        self.active_rdp_tab = self.rdp.selected_client_id();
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
                if let Some(index) = action.double_clicked {
                    if index < terminal_count {
                        if self.active_rdp_tab.is_some() {
                            self.rdp.release_all_input();
                        }
                        self.active_rdp_tab = None;
                        self.selected = index;
                        self.tabs[index].mark_output_read();
                        self.tabs[index].reconnected_attention = false;
                        focus_terminal = true;
                        if self.tabs[index].ended {
                            if let Some(profile) = self.tabs[index].reconnect_profile() {
                                let target = self.tabs[index].id;
                                self.reconnect_terminal_tab(target, profile);
                            }
                        }
                    } else {
                        let rdp_idx = index - terminal_count;
                        self.rdp.select_client(rdp_idx);
                        self.active_rdp_tab = self.rdp.selected_client_id();
                        if rdp_tabs
                            .get(rdp_idx)
                            .is_some_and(|(_, _, disconnected)| *disconnected)
                        {
                            self.rdp.reconnect_client_at(rdp_idx, &mut self.vault);
                        }
                    }
                }
                if let Some(index) = action.toggle_pin {
                    if index < terminal_count {
                        self.tabs[index].pinned = !self.tabs[index].pinned;
                        self.save_pinned_tabs();
                    }
                }
                if let Some(index) = action.rename {
                    if index < terminal_count {
                        let current = titles
                            .get(index)
                            .map(|(_, t)| t.clone())
                            .unwrap_or_default();
                        self.renaming_tab = Some((self.tabs[index].id, current, true));
                    }
                }
                if let Some(index) = action.connect {
                    if index < terminal_count {
                        if let Some(profile) = self.tabs[index].reconnect_profile() {
                            let target = self.tabs[index].id;
                            self.reconnect_terminal_tab(target, profile);
                        }
                    } else {
                        let rdp_idx = index - terminal_count;
                        self.rdp.select_client(rdp_idx);
                        self.active_rdp_tab = self.rdp.selected_client_id();
                        self.rdp.reconnect_client_at(rdp_idx, &mut self.vault);
                    }
                }
                if let Some(index) = action.disconnect {
                    if index < terminal_count {
                        let id = self.tabs[index].id;
                        self.ai.disable(id);
                        self.tabs[index].disconnect();
                    } else {
                        let rdp_idx = index - terminal_count;
                        self.rdp.disconnect_client_at(rdp_idx);
                    }
                }
                if let Some(index) = action.duplicate_tab {
                    if index < terminal_count {
                        if let Some(workspace_tabs::Tab::Ssh(profile)) =
                            self.tabs[index].workspace_tab()
                        {
                            let source_id = self.tabs[index].id;
                            let inherit_explorer = self
                                .ssh_explorer_visible
                                .get(&source_id)
                                .copied()
                                .unwrap_or(false);
                            let source = &self.tabs[index];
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
                        } else if let Some(profile) = self.tabs[index].reconnect_profile() {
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
                if let Some(i) = close {
                    if i < terminal_count {
                        if !self.tabs[i].pinned {
                            self.pending_close = Some(self.tabs[i].id);
                        }
                    } else {
                        let rdp_idx = i - terminal_count;
                        let closing_id = rdp_tabs.get(rdp_idx).map(|(id, _, _)| *id);
                        self.rdp.close_client_at(rdp_idx);
                        if self.active_rdp_tab == closing_id {
                            self.active_rdp_tab = self.rdp.selected_client_id();
                        }
                    }
                }
                if self.active_rdp_tab.is_some() && self.rdp.has_clients() {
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
                let Some(active) = self.tabs.get(self.selected) else {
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
                if self.split_tabs.is_some_and(|pair| {
                    pair.iter()
                        .any(|id| !self.tabs.iter().any(|tab| tab.id == *id))
                }) {
                    self.split_tabs = None;
                }
                if let Some(pair) = &mut self.split_tabs {
                    if !pair.contains(&active_id) {
                        pair[1] = active_id;
                    }
                }
                let panes = self.split_tabs.and_then(|[left, right]| {
                    Some([
                        self.tabs.iter().position(|tab| tab.id == left)?,
                        self.tabs.iter().position(|tab| tab.id == right)?,
                    ])
                });
                for (index, tab) in self.tabs.iter_mut().enumerate() {
                    if index != self.selected && !panes.is_some_and(|pair| pair.contains(&index)) {
                        tab.ime.clear();
                        if let Err(error) = tab.release_mouse() {
                            self.error = error.to_string();
                        }
                    }
                }
                ui.separator();
                let selected = self.selected;
                let mut inputs = [None, None];
                if let Some(indices) = panes {
                    let (_, area) = ui.allocate_space(ui.available_size().max(egui::Vec2::ZERO));
                    let stacked = self.split_layout == SplitLayout::Stacked
                        || (self.split_layout == SplitLayout::Auto && area.width() < 760.);
                    let rectangles =
                        ui_widgets::resizable_pair(ui, "workspace-terminals", area, stacked);
                    for (slot, (index, rect)) in indices.into_iter().zip(rectangles).enumerate() {
                        let mut pane = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(("split-terminal-pane", self.tabs[index].id))
                                .max_rect(rect)
                                .layout(egui::Layout::top_down(egui::Align::Min)),
                        );
                        pane.set_clip_rect(ui.clip_rect().intersect(rect));
                        inputs[slot] = self.show_terminal_pane(
                            &mut pane,
                            index,
                            focus_terminal && index == selected,
                            &mut reconnect,
                            &mut start_macro,
                        );
                    }
                } else {
                    inputs[0] = self.show_terminal_pane(
                        ui,
                        selected,
                        focus_terminal,
                        &mut reconnect,
                        &mut start_macro,
                    );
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
                        match self.ports.reconnect(profile, target) {
                            Ok(Some(opened)) => {
                                self.accept_port_terminal(opened);
                                Ok(())
                            }
                            Ok(None) => Ok(()),
                            Err(error) => Err(error),
                        }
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
                        if let Some(message) = self.shortcuts.message() {
                            ui.label(message);
                        }
                        ui_dialogs::windows_menu(ui);
                        ui_widgets::remote_sessions_menu(ui, &mut self.rdp, &mut self.vnc);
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
                    ui_widgets::remote_sessions_menu(ui, &mut self.rdp, &mut self.vnc);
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
        let mut changed = false;
        let split_label = if self.split_tabs.is_some() {
            crate::i18n::text("msg.c482d476c65d4e53")
        } else {
            crate::i18n::text("msg.619ebf990f6eb6cf")
        };
        if ui_widgets::icon_button(
            ui,
            ui_widgets::Icon::SplitTerminals,
            split_label,
            self.split_tabs.is_some(),
            self.tabs.len() > 1,
        )
        .clicked()
        {
            self.split_tabs = if self.split_tabs.is_some() {
                None
            } else {
                let next = (self.selected + 1) % self.tabs.len();
                Some([active_id, self.tabs[next].id])
            };
            changed = true;
        }
        if self.split_tabs.is_some() {
            egui::ComboBox::from_id_salt("terminal-split-layout")
                .selected_text(self.split_layout.label())
                .show_ui(ui, |ui| {
                    for layout in [
                        SplitLayout::Auto,
                        SplitLayout::SideBySide,
                        SplitLayout::Stacked,
                    ] {
                        changed |= ui
                            .selectable_value(&mut self.split_layout, layout, layout.label())
                            .changed();
                    }
                });
        }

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
        let tab = self.tabs.get_mut(selected)?;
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
        if let Some(profile) = tab.reconnect_profile() {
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
        let bell = (self.appearance.terminal_bell()
            && self.appearance.reduced_motion()
            && tab.bell_age().is_some())
        .then(|| self.appearance.accent());
        tab.log.notify(ui);
        let open_search = terminal_toolbar::show(
            ui,
            tab,
            &mut self.error,
            bell,
            !self.appearance.reduced_motion(),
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
                self.ai.toolbar(ui, tab);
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
            egui::TopBottomPanel::bottom(egui::Id::new(("ssh-status", tab.id)))
                .frame(egui::Frame::side_top_panel(ui.style()).fill(egui::Color32::from_gray(42)))
                .show_separator_line(true)
                .show_inside(ui, |ui| {
                    ui.visuals_mut().override_text_color = Some(egui::Color32::from_gray(210));
                    ui.horizontal_wrapped(|ui| {
                        ui.small(format!(
                            "{}@{}:{}",
                            profile.user, profile.host, profile.port
                        ));
                        if let Some(hostname) = metrics
                            .hostname
                            .as_deref()
                            .filter(|h| !h.eq_ignore_ascii_case(profile.host.trim()))
                        {
                            ui.small("·");
                            ui.small(crate::tr_format!("msg.ec27cec93effc8a4", host = hostname));
                        }
                        if let Some(ip) = resolved_ip {
                            ui.small("·");
                            ui.small(crate::tr_format!("msg.a6c7c6d26199fdc3", ip = ip));
                        }
                        if let Some(path) = directory.path() {
                            ui.small("·");
                            ui.small(path);
                        }
                        let cpu = directory.cpu_samples();
                        let cpu_times = directory.cpu_sample_times();
                        let title_host = metrics
                            .hostname
                            .as_deref()
                            .filter(|h| !h.is_empty())
                            .unwrap_or_else(|| profile.host.trim());
                        ui.small("·");
                        show_ssh_cpu_indicator(
                            ui,
                            tab.id,
                            title_host,
                            cpu,
                            cpu_times,
                            self.appearance.accent(),
                        );
                        if let Some(load) = metrics.load {
                            ui.small("·");
                            ui.small(crate::tr_format!(
                                "msg.0a288c8ae9bc935e",
                                load = format!("{load:.2}")
                            ));
                        }
                        if let Some(percent) = metrics.memory {
                            ui.small("·");
                            let text = crate::tr_format!("msg.ae0af2edf43051f4", percent = percent);
                            ui.small(text);
                        }
                        if let Some(percent) = metrics.disk {
                            ui.small("·");
                            let text = crate::tr_format!("msg.d15f01bdd890e0e6", percent = percent);
                            ui.small(text);
                        }
                        if let Some(seconds) = metrics.uptime {
                            ui.small("·");
                            ui.small(ssh_uptime_label(seconds));
                        }
                    });
                });
        }
        let line_id = Self::terminal_input_id(tab).with("line-editor");
        if focus_terminal && tab.compatibility.line_mode {
            ctx.memory_mut(|memory| memory.request_focus(line_id));
        }
        let submitted_line = tab.compatibility.line_editor(ui, !tab.ended, line_id);
        let font_size = tab
            .ssh_options()
            .and_then(|options| options.font_size)
            .map_or(self.appearance.font_size(), |size| {
                f32::from(size.clamp(12, 26))
            });
        let font_size = tab.font_zoom.unwrap_or(font_size);
        let font = if tab
            .ssh_options()
            .is_some_and(|options| options.bundled_font)
        {
            egui::FontId::monospace(font_size)
        } else {
            self.terminal_fonts.font(font_size)
        };
        let cell_width = ui.fonts(|f| f.glyph_width(&font, 'M'));
        let cell_height = ui.fonts(|fonts| fonts.row_height(&font)).ceil() + 2.0;
        let available = ui.available_size().max(egui::Vec2::ZERO);
        let left_padding = if tab.ssh_host().is_some() { 2.0 / ui.ctx().pixels_per_point() } else { 2.0 };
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
        if connect_screen_active {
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
        if let Err(error) = tab.report_mouse(
            &ctx,
            terminal_mouse::View {
                rect,
                cell: egui::vec2(cell_width, cell_height),
                rows,
                cols,
                hovered: response.contains_pointer() && !rectangular,
            },
        ) {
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
        let screen = tab.parser.screen();
        let bidi_enabled = self.appearance.terminal_bidi()
            && !application_mouse
            && !screen.alternate_screen();
        let bidi = bidi_enabled.then(|| terminal_bidi::Layout::new(screen, rows, cols));
        if local_mouse && response.clicked_by(egui::PointerButton::Primary) {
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
                    bidi.as_ref()
                        .map_or(visual_col, |layout| layout.logical(row, visual_col))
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
        let visible_selection = tab
            .selection
            .and_then(|selection| selection.visible(screen));
        let painter = ui.painter_at(rect);
        terminal_paint::draw(
            &painter,
            screen,
            rect,
            (rows, cols),
            egui::vec2(cell_width, cell_height),
            &font,
            visible_selection,
            self.appearance.terminal_highlight(),
            bidi.as_ref(),
            tab.ssh_options(),
        );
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
        let visual_cursor = bidi
            .as_ref()
            .map_or(cursor_col, |layout| layout.visual(cursor_row, cursor_col));
        let cursor_position = rect.min
            + egui::vec2(
                visual_cursor as f32 * cell_width,
                cursor_row.min(rows - 1) as f32 * cell_height,
            );
        let cursor_rect =
            egui::Rect::from_min_size(cursor_position, egui::vec2(cell_width, cell_height));
        let focused = response.has_focus() && ctx.input(|input| input.raw.focused);
        
        if let Some((first, _)) = search_scroll {
            let column = bidi.as_ref().map_or(first.1, |layout| layout.visual(first.0, first.1));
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
            terminal_paint::draw_cursor(
                &painter,
                cursor_rect,
                screen.cursor_style(),
                tab.ssh_host().is_some(),
                focused,
                self.appearance.reduced_motion(),
                ctx.input(|input| input.time),
            );
        }
        let ime_enabled = focused && !tab.ended && !tab.compatibility.line_mode;
        let mut events = tab.ime.events(&ctx, ime_enabled);
        if focused && (tab.ended || tab.compatibility.line_mode) {
            events = ctx.input(|input| input.events.iter().filter(|event| {
                matches!(event, egui::Event::Copy)
                    || matches!(event, egui::Event::Key { key: egui::Key::C, pressed: true, modifiers, .. }
                        if modifiers.ctrl && modifiers.shift)
                    || matches!(event, egui::Event::Key { key, pressed: true, modifiers, .. }
                        if tab.history_scroll_key(*key, *modifiers).is_some())
            }).cloned().collect());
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
        let request_paste = |ctx: &egui::Context| {
            let now = ctx.input(|i| i.time);
            ctx.data_mut(|data| {
                data.insert_temp(egui::Id::new(("terminal-explicit-paste", terminal_id)), now)
            });
            response.request_focus();
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        };
        if local_mouse && response.drag_stopped_by(egui::PointerButton::Primary) {
            if let Some(text) = tab.selected_text(bidi_enabled) {
                ui_widgets::copy_text_with_toast(&ctx, text);
            }
        }
        let mut quick_menu_active = false;
        if tab.ssh_options().is_some() {
            let ssh_profile = tab.ssh_profile_for_navigation().cloned();
            let can_write_ssh = ssh_tab_ready_for_write(tab);
            let vault_unlocked = self.vault.is_unlocked();
            let vault_may_exist = self.vault.may_have_vault();
            let saved_passwords = ssh_profile
                .as_ref()
                .filter(|_| vault_unlocked)
                .map(|profile| self.vault.ssh_terminal_passwords(profile))
                .unwrap_or_default();
            let selection = tab.selected_text(bidi_enabled);
            let mut ssh_action = show_ssh_terminal_context_menu(
                &ctx,
                terminal_id,
                &response,
                selection.as_deref(),
                can_write_ssh,
                ssh_profile.is_some(),
                vault_unlocked,
                vault_may_exist,
                &saved_passwords,
            );
            let history_entries: Vec<String> = tab
                .shell_directory()
                .map(|dir| dir.history().iter().take(50).cloned().collect())
                .unwrap_or_default();
            let quick_result = show_ssh_quick_menu(
                &ctx,
                terminal_id,
                &response,
                focused && !connect_screen_active,
                visible_rect,
                cursor_rect,
                can_write_ssh,
                ssh_profile.is_some(),
                tab.shell_directory().is_some(),
                vault_unlocked,
                vault_may_exist,
                &saved_passwords,
                &history_entries,
                self.appearance.accent(),
            );
            quick_menu_active = quick_result.active;
            if quick_result.return_focus {
                response.request_focus();
            }
            if ssh_action.is_none() {
                ssh_action = quick_result.password_action;
            }
            if let Some(command) = quick_result.history_command {
                if tab.ssh_authenticated() {
                    if tab.compatibility.line_mode {
                        tab.compatibility.replace_input_line(command);
                    } else if let Err(failure) = tab.paste(&command) {
                        self.error = format!("{failure:#}");
                    }
                }
                response.request_focus();
            }
            if let Some(action) = ssh_action {
                match action {
                    SshContextAction::Copy => {
                        if let Some(text) = selection {
                            ui_widgets::copy_text_with_toast(&ctx, text);
                        }
                    }
                    SshContextAction::Paste => {
                        request_paste(&ctx);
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
                        if can_write_ssh && self.vault.request_key(key.clone()) {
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
                }
            }
        } else if response.secondary_clicked() {
            match terminal_input::right_click(tab.selected_text(bidi_enabled).as_deref()) {
                terminal_input::Clipboard::Copy(text) => {
                    ui_widgets::copy_text_with_toast(&ctx, text);
                    tab.selection = None;
                }
                terminal_input::Clipboard::Paste if !tab.ended => request_paste(&ctx),
                _ => {}
            }
        }
        let bubble_state_id = egui::Id::new("terminal-paste-bubble-state");
        let mut opened_bubble_this_frame = false;
        if tab.ssh_host().is_some()
            && !tab.ended
            && !tab.compatibility.line_mode
            && local_mouse
            && response.double_clicked_by(egui::PointerButton::Primary)
        {
            if let Some(pos) = response.interact_pointer_pos() {
                ctx.data_mut(|data| data.insert_temp(bubble_state_id, (terminal_id, pos)));
                opened_bubble_this_frame = true;
            }
        }
        let active_bubble: Option<(u64, egui::Pos2)> =
            ctx.data(|data| data.get_temp(bubble_state_id));
        if let Some((bubble_tab_id, bubble_pos)) = active_bubble {
            if bubble_tab_id != terminal_id || tab.ended || tab.compatibility.line_mode {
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
                    request_paste(&ctx);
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
            paint_ssh_connect_screen(ui, rect, &font, tab.ssh_connect_log(), !tab.ended);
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
                    .any(|event| {
                        matches!(event, egui::Event::Copy)
                            || matches!(event, egui::Event::Key {
                                key: egui::Key::C, modifiers, pressed: true, ..
                            } if modifiers.ctrl || modifiers.command)
                    })
                    .then(|| tab.selected_text(bidi_enabled))
                    .flatten(),
                events,
                submitted_line,
            })
        } else {
            None
        }
            });
        
        canvas_output.inner
    }

    fn dispatch_terminal_input(&mut self, ctx: &egui::Context, input: TerminalInput) {
        let TerminalInput {
            index,
            focus_id,
            events,
            selection,
            submitted_line,
        } = input;
        if let Some(bytes) = submitted_line {
            self.selected = index;
            self.send(&bytes);
        }
        if ctx.memory(|memory| memory.has_focus(focus_id)) {
            self.selected = index;
            let paste_id = egui::Id::new(("terminal-explicit-paste", self.tabs[index].id));
            let requested = ctx
                .data_mut(|data| data.get_temp::<f64>(paste_id))
                .is_some_and(|time| ctx.input(|i| i.time) - time < 2.);
            if events.iter().any(|e| matches!(e, egui::Event::Paste(_))) {
                ctx.data_mut(|data| data.remove::<f64>(paste_id));
            }
            for event in terminal_input::events_with_explicit_paste(
                &events,
                ctx.input(|i| i.modifiers),
                requested,
            ) {
                match event {
                    terminal_input::Input::Bytes(bytes) => {
                        let tab_id = self.tabs[index].id;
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
                            self.send(&bytes);
                        }
                    }
                    terminal_input::Input::Key(key, modifiers) => {
                        if key == egui::Key::Enter
                            && !modifiers.ctrl
                            && !modifiers.alt
                            && self
                                .pending_ssh_password_insert
                                .as_ref()
                                .is_some_and(|p| p.tab_id == self.tabs[index].id)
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
                                    ctx.copy_text(selection.clone().unwrap())
                                }
                                terminal_input::Input::RequestPaste => {
                                    let now = ctx.input(|i| i.time);
                                    ctx.data_mut(|data| data.insert_temp(paste_id, now));
                                    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                                }
                                _ => unreachable!(),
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
                        self.send_with(|tab| tab.encode_key(key, modifiers));
                    }
                    terminal_input::Input::Keypad(text) => {
                        if let Some(key) = terminal_keypad::Key::physical_event(&text) {
                            self.send_with(|tab| {
                                key.bytes(tab.parser.screen().application_keypad())
                            });
                        }
                    }
                    terminal_input::Input::Paste(text) => {
                        self.send_terminal_input(|tab| tab.paste(&text))
                    }
                    terminal_input::Input::Copy => {
                        if let Some(text) = &selection {
                            ctx.copy_text(text.clone());
                        }
                    }
                    terminal_input::Input::RequestPaste => {
                        let now = ctx.input(|i| i.time);
                        ctx.data_mut(|data| data.insert_temp(paste_id, now));
                        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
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
        let Some(tab) = self.tabs.get(self.selected) else {
            return;
        };
        if tab.ended
            || tab.compatibility.line_mode
            || tab.ime.is_composing()
            || !ctx.memory(|memory| memory.has_focus(Self::terminal_input_id(tab)))
        {
            self.ssh_font_zoom(ctx, input);
            return;
        }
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
                egui_winit::TerminalKey::GroupPaste { repeat } if self.broadcast && self.multiple_live_terminals() => {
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
        let mut ssh_hosts: std::collections::HashSet<_> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let profile = tab.ssh_profile_for_navigation()?;
                (profile.jump.trim().is_empty() && profile.file_proxy.is_none())
                    .then_some(profile.host.as_str())
            })
            .collect();
        if self.sessions_visible && !cfg!(test) {
            ssh_hosts.extend(self.sessions.iter().filter_map(|profile| {
                (profile.jump.trim().is_empty() && profile.file_proxy.is_none())
                    .then_some(profile.host.as_str())
            }));
        }
        self.ssh_reachability.watch(&ssh_hosts);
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
                match self.close_preference {
                    Some(ClosePreference::Tray)
                        if self.tray.is_some()
                            && tray::supports_hide_to_tray()
                            && !ui_dialogs::modal_is_open(ctx) =>
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                    }
                    Some(ClosePreference::Exit) => {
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
        }
        if !self.confirm_application_exit
            && !ui_dialogs::modal_is_open(ctx)
            && !self.screensaver.is_active()
            && !self.rdp_keyboard_active(ctx)
            && command_palette::take_shortcut(ctx)
        {
            self.command_palette.open(ctx);
        }
        #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
        if self.app_update.poll(
            ctx,
            self.tabs.iter().any(|tab| !tab.ended)
                || self.rdp.live_count() > 0
                || self.vnc.live_count() > 0
                || self.files.has_active_connection()
                || self.network_shares.has_active_connection()
                || self.s3.has_active_connection()
                || !self.ssh_preflights.is_empty()
                || !self.saved_launch_queue.is_empty(),
        ) {
            hide_to_tray = false;
            self.confirm_application_exit = false;
            self.approved_exit_generation = Some(ui_dialogs::application_exit_generation(ctx));
            ui_dialogs::request_application_close(ctx);
        }
        if self.confirm_application_exit {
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
                    if has_tray {
                        ui.label(crate::i18n::text("msg.4b48e0702598876c"));
                        ui.checkbox(
                            &mut self.remember_application_close,
                            crate::i18n::text("msg.c4e9854c527bf651"),
                        );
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
                });
            if !open || cancel {
                self.confirm_application_exit = false;
                self.approved_exit_generation = None;
                ui_dialogs::cancel_application_close(ctx);
            } else if let Some(choice) = decision {
                let mut save_failed = false;
                if self.remember_application_close {
                    match self
                        .close_preference_snapshot
                        .save("application-close.json", &Some(choice))
                    {
                        Ok(()) => self.close_preference = Some(choice),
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
            egui_winit::set_remote_clipboard_capture(ctx, false);
        }
        let terminal_keyboard_active = self.terminal_keyboard_active(ctx);
        let mut tray_dead = false;
        if let Some(tray) = &mut self.tray {
            for action in tray.poll(ui_dialogs::modal_is_open(ctx)) {
                match action {
                    tray::Action::Show => {
                        hide_to_tray = false;
                        self.hide_to_tray_pending = false;
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
                    }
                    tray::Action::Hide => {
                        if tray::supports_hide_to_tray() && !ui_dialogs::modal_is_open(ctx) {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        }
                    }
                    tray::Action::Exit => {
                        if !ui_dialogs::modal_is_open(ctx) {
                            self.approved_exit_generation =
                                Some(ui_dialogs::application_exit_generation(ctx));
                            ui_dialogs::request_application_close(ctx);
                        }
                    }
                }
            }
            if !tray.is_alive() {
                tray_dead = true;
            }
        }
        if tray_dead {
            self.tray = None;
            hide_to_tray = false;
            self.hide_to_tray_pending = false;
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
        }
        self.x11_settings.poll();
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
        self.ssh_explorer_visible.retain(|id, _| self.tabs.iter().any(|tab| tab.id == *id));
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            let was_authenticated = tab.ssh_authenticated();
            tab.set_answerback(self.appearance.terminal_answerback());
            tab.set_command_history_depth(50);
            tab.poll();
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
                && !tab.ssh_authenticated()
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
                    let _ = self.replace_terminal_background(target_id, replacement, true);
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
        self.ai.sync(ctx, &mut self.tabs);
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
                        && profile.options.browser != ssh_options::Browser::Disabled;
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
        self.sockets.poll();
        self.scanner.poll();
        self.diagnostics.poll(&mut self.scanner);
        self.images.poll(ctx);
        self.editor.poll();
        self.terminal_fonts.poll_in_appearance(ctx, self.appearance.visible);
        self.key_generator.poll();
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
        self.rdp.poll_with_active(ctx, self.active_rdp_tab);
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
        self.vault_pending_reconnect
            .retain(|(epoch, _, _)| *epoch == vault_epoch);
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
                if profile.vault_certificate.is_some() && !self.vault.is_unlocked() {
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
                    self.reconnect_terminal_tab(target, terminal::Reconnect::Ssh(profile));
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
        let macro_target = self
            .tabs
            .get(self.selected)
            .filter(|tab| {
                !self.command_palette.is_open()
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
        let busy_activity = self.macros.target().is_some()
            || self.files.has_active_transfer()
            || self
                .tabs
                .iter()
                .any(|t| t.ssh_host().is_some() && !t.ended && !t.ssh_authenticated())
            || self.active_rdp_tab.is_some();
        let repaint_ms = if busy_activity && !minimized {
            33
        } else {
            1000
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(repaint_ms));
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
                    ui.checkbox(&mut remember, crate::i18n::text("msg.c4e9854c527bf651"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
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
            if let Some(confirmed) = decision {
                self.pending_close = None;
                if confirmed {
                    if remember {
                        self.skip_tab_close_confirmation = true;
                        if let Err(error) = storage::save("terminal-tab-close.json", &true) {
                            self.error = error.to_string();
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
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.121601ce3f85ea70"));
                    let input = crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut draft).char_limit(80),
                    );
                    if focus {
                        input.request_focus();
                        focus = false;
                    }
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
                    if decision.is_none()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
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
            self.tabs
                .get(self.selected)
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
            terminal_focus = self.tabs.get(self.selected).filter(|tab| {
                !tab.ended && Some(tab.id) != self.ssh_agent_tab
            }).map(|tab| tab.id);
        }
        if let Some(id) = terminal_focus {
            if let Some(tab) = self
                .tabs
                .get(self.selected)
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
        let directory = self
            .tabs
            .get(self.selected)
            .and_then(Terminal::ssh_directory);
        self.files.follow_ssh_directory(directory);
        self.files.show(
            ctx,
            &self.sessions,
            &mut self.vault,
            self.ssh_agent.socket(),
            self.appearance.motion_style(),
        );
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
            match self.files.open_network_folder(path) {
                Ok(()) => self.network_shares.opened(),
                Err(error) => self.network_shares.open_failed(error.to_string()),
            }
        }
        self.wake.show(ctx);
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
        if let Some(opened) = self.ports.show(ctx) {
            self.accept_port_terminal(opened);
        }
        self.appearance
            .show_settings(ctx, self.file_picker_broker.as_mut(), &mut self.terminal_fonts);
        self.update_terminal_keyboard_capture(ctx);
        if !self.rdp_tab_active() {
            egui_winit::set_rdp_keyboard_capture(ctx, None);
            egui_winit::set_remote_clipboard_capture(ctx, false);
        }
        if !self.macros.is_recording() {
            self.recorder = None;
        }
        self.ai
            .show_settings(ctx, self.file_picker_broker.as_mut(), Some(&mut self.vault));
        self.ai.show_dialogs(ctx, &mut self.tabs);
        self.storage_settings.show(ctx);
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
                    if let Some((host, port, result)) = &self.draft_connection_test {
                        match result.try_recv() {
                            Ok(reachable) => {
                                if self.draft.host.trim() == host.as_str()
                                    && self.draft.port == *port
                                {
                                    if reachable {
                                        ui_widgets::success_notification(
                                            ui.ctx(),
                                            "msg.740a831fe51e45cd",
                                        );
                                    } else {
                                        ui_widgets::error_notification(
                                            ui,
                                            crate::i18n::text("msg.a51b2115f93bf90d"),
                                        );
                                    }
                                }
                                self.draft_connection_test = None;
                            }
                            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                ui_widgets::error_notification(
                                    ui,
                                    crate::i18n::text("msg.a51b2115f93bf90d"),
                                );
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
                            });

                        let ui = &mut panels[1];
                        ssh_options::browser_behavior(ui, &mut self.draft);
                        if ssh_options::terminal_fields(ui, &mut self.draft.options) {
                            self.pick_ssh_profile_file(ui, SshProfileFile::LogFolder);
                        }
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
                                        ui.add(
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
                                    ui.add(
                                        egui::TextEdit::singleline(&mut proxy.program)
                                            .desired_width(f32::INFINITY)
                                            .hint_text(crate::i18n::text("msg.9109ce9a3cd85b47")),
                                    );
                                    ui.small(crate::i18n::text("msg.4517dcf86185ee25"));
                                    let mut remove = None;
                                    for (index, argument) in proxy.arguments.iter_mut().enumerate()
                                    {
                                        ui.push_id(("command-proxy-argument", index), |ui| {
                                            ui.horizontal(|ui| {
                                                ui.add(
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
                                    ui.add(
                                        egui::TextEdit::multiline(&mut proxy.telnet_command)
                                            .desired_width(f32::INFINITY)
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
                                    ui.text_edit_singleline(&mut proxy.ssh_user);
                                    crate::ui_widgets::field_label(
                                        ui,
                                        crate::i18n::text("msg.9b0f7b75c943e91f"),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut proxy.ssh_key)
                                            .desired_width(f32::INFINITY),
                                    );
                                    ui.small(crate::i18n::text("msg.a05de61bd2ac3cad"));
                                    if proxy.kind == ssh_proxy::Kind::SshCommand {
                                        crate::ui_widgets::field_label(
                                            ui,
                                            crate::i18n::text("msg.a26413b50a0c18d5"),
                                        );
                                        ui.add(
                                            egui::TextEdit::multiline(&mut proxy.ssh_command)
                                                .desired_width(f32::INFINITY)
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
                        }
                        let draft_valid = self.draft.validate_endpoint().is_ok()
                            && self.draft.validate_file_proxy().is_ok()
                            && self.draft.options.validate().is_ok()
                            && self.profile_picker.is_none();
                        let draft_has_changes = self
                            .editing_session
                            .and_then(|idx| self.sessions.get(idx))
                            .map_or(true, |saved| *saved != self.draft)
                            || self.draft_password_changed
                            || self.draft_certificate_file.is_some();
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
                        let can_test = self.draft_connection_test.is_none()
                            && self.draft.validate_endpoint().is_ok();
                        let test_button = egui::Button::new(crate::i18n::text("msg.f938a731f61dc215"));
                        if ui
                            .add_enabled(can_test, if can_test { test_button } else { test_button.sense(egui::Sense::hover()) })
                            .on_hover_text(crate::i18n::text("msg.b3620e394b4bf567"))
                            .clicked()
                        {
                            let host = self.draft.host.trim().to_owned();
                            let port = self.draft.port;
                            let (send, result) = std::sync::mpsc::channel();
                            self.draft_connection_test = Some((host.clone(), port, result));
                            let ctx = ui.ctx().clone();
                            std::thread::spawn(move || {
                                let reachable = network_proxy::direct(
                                    host.trim_matches(['[', ']']),
                                    port,
                                    std::time::Duration::from_secs(4),
                                )
                                .is_ok();
                                let _ = send.send(reachable);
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
            self.draft_connection_test = None;
            self.profile_picker = None;
            self.draft_certificate_file = None;
            self.draft_certificate_import = None;
            self.draft_certificate_unlock = None;
            self.draft_password = zeroize::Zeroizing::new(String::new());
            self.draft_password_changed = false;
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

#[derive(Clone, Debug, PartialEq)]
enum SshContextAction {
    Copy,
    Paste,
    UnlockVault,
    CreatePassword(Option<egui::Pos2>),
    EditPassword(String, String, Option<egui::Pos2>),
    InsertPassword(String, Option<egui::Pos2>),
    DeletePassword(String, String),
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
        if i.pointer.is_still() {
            return false;
        }
        let Some(pos) = i.pointer.hover_pos() else {
            return false;
        };
        rect.expand(6.0)
            .intersects_ray(pos, i.pointer.direction().normalized())
    })
}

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
    const MAIN_MENU_WIDTH: f32 = 176.0;
    const SUBMENU_WIDTH: f32 = 248.0;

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
    let mut action: Option<SshContextAction> = None;
    let mut close_all = false;
    let mut any_item_active = false;
    let mut pwd_btn_rect: Option<egui::Rect> = None;
    let mut row_h = 28.0_f32;
    let mut hovered_other_main_item = false;
    let menu_frame_margin = egui::Frame::menu(&ctx.style()).total_margin().sum();

    let main_area_id = egui::Id::new(("ssh-terminal-context-main", terminal_id));
    let main_area = egui::Area::new(main_area_id)
        .kind(egui::UiKind::Menu)
        .order(egui::Order::Foreground)
        .fixed_pos(menu.pos)
        .default_width(MAIN_MENU_WIDTH)
        .constrain_to(screen.shrink(8.0))
        .sense(egui::Sense::hover())
        .show(ctx, |ui| {
            set_ssh_context_menu_style(ui.style_mut());
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_width(MAIN_MENU_WIDTH);
                row_h = ui.spacing().interact_size.y.max(24.0) + ui.spacing().item_spacing.y;
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    let cut_resp = ui.add_enabled(
                        false,
                        egui::Button::new(i18n::text("msg.1ea87aea0a4f1c25"))
                            .shortcut_text("Ctrl+X"),
                    );
                    let copy_resp = ui.add_enabled(
                        selection.is_some(),
                        egui::Button::new(i18n::text("msg.1ecddf40bfeb28ab"))
                            .shortcut_text("Ctrl+C"),
                    );
                    if copy_resp.clicked() {
                        action = Some(SshContextAction::Copy);
                        close_all = true;
                    }
                    let paste_resp = ui.add_enabled(
                        can_write_ssh,
                        egui::Button::new(i18n::text("msg.ec79f4d0c884351f"))
                            .shortcut_text("Ctrl+V"),
                    );
                    if paste_resp.clicked() {
                        action = Some(SshContextAction::Paste);
                        close_all = true;
                    }
                    if cut_resp.hovered() || copy_resp.hovered() || paste_resp.hovered() {
                        hovered_other_main_item = true;
                    }
                    if copy_resp.is_pointer_button_down_on()
                        || paste_resp.is_pointer_button_down_on()
                    {
                        any_item_active = true;
                    }
                    if has_profile {
                        ui.separator();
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
            let full_sub_width = SUBMENU_WIDTH + menu_frame_margin.x;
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
                .default_width(SUBMENU_WIDTH)
                .constrain_to(screen.shrink(8.0))
                .sense(egui::Sense::hover())
                .show(ctx, |ui| {
                    set_ssh_context_menu_style(ui.style_mut());
                    egui::Frame::menu(ui.style()).show(ui, |ui| {
                        ui.set_width(SUBMENU_WIDTH);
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
                                            let name_width = (SUBMENU_WIDTH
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

const SSH_QUICK_MENU_HOLD_SECONDS: f64 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SshQuickMenuKind {
    Passwords,
    History,
}

#[derive(Clone, Copy, Default)]
struct SshQuickMenuState {
    shift_hold_since: Option<f64>,
    shift_hold_dirty: bool,
    alt_hold_since: Option<f64>,
    alt_hold_dirty: bool,
    active: Option<SshQuickMenuKind>,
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
        egui::Stroke::new(1.0, egui::Color32::from_black_alpha(180)),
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
    const PWD_WIDTH: f32 = 264.0;
    const HIST_WIDTH: f32 = 340.0;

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
        state.alt_hold_since = None;
        state.alt_hold_dirty = false;
        if state.active.is_some() {
            state.active = None;
        }
        ctx.data_mut(|d| d.insert_temp(state_id, state));
        return result;
    }

    let (now, modifiers, has_other_input, pointer_any_pressed, key_up, key_down, key_enter, key_esc) =
        ctx.input(|i| {
            let other_input = i.events.iter().any(|ev| match ev {
                egui::Event::Key { pressed: true, .. }
                | egui::Event::Text(_)
                | egui::Event::Paste(_)
                | egui::Event::PointerButton { pressed: true, .. } => true,
                _ => false,
            });
            (
                i.time,
                i.modifiers,
                other_input,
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

    if state.active.is_none() {
        if focused && pure_shift && has_profile {
            state.alt_hold_since = None;
            state.alt_hold_dirty = false;
            if has_other_input {
                state.shift_hold_dirty = true;
            } else if state.shift_hold_since.is_none() {
                state.shift_hold_since = Some(now);
                state.shift_hold_dirty = false;
            }
            if !state.shift_hold_dirty {
                if let Some(since) = state.shift_hold_since {
                    let elapsed = (now - since).max(0.0);
                    if elapsed >= SSH_QUICK_MENU_HOLD_SECONDS {
                        state.active = Some(SshQuickMenuKind::Passwords);
                        state.selected = 0;
                        state.shift_hold_since = None;
                        opened_this_frame = true;
                    } else {
                        let rem = (SSH_QUICK_MENU_HOLD_SECONDS - elapsed).max(0.05);
                        ctx.request_repaint_after(std::time::Duration::from_secs_f64(rem));
                    }
                }
            }
        } else if focused && pure_alt && has_history_dir {
            state.shift_hold_since = None;
            state.shift_hold_dirty = false;
            if has_other_input {
                state.alt_hold_dirty = true;
            } else if state.alt_hold_since.is_none() {
                state.alt_hold_since = Some(now);
                state.alt_hold_dirty = false;
            }
            if !state.alt_hold_dirty {
                if let Some(since) = state.alt_hold_since {
                    let elapsed = (now - since).max(0.0);
                    if elapsed >= SSH_QUICK_MENU_HOLD_SECONDS {
                        state.active = Some(SshQuickMenuKind::History);
                        state.selected = 0;
                        state.alt_hold_since = None;
                        opened_this_frame = true;
                    } else {
                        let rem = (SSH_QUICK_MENU_HOLD_SECONDS - elapsed).max(0.05);
                        ctx.request_repaint_after(std::time::Duration::from_secs_f64(rem));
                    }
                }
            }
        } else {
            state.shift_hold_since = None;
            state.shift_hold_dirty = false;
            state.alt_hold_since = None;
            state.alt_hold_dirty = false;
        }
    }

    let Some(kind) = state.active else {
        ctx.data_mut(|d| d.insert_temp(state_id, state));
        return result;
    };

    let modifier_released = match kind {
        SshQuickMenuKind::Passwords => !modifiers.shift,
        SshQuickMenuKind::History => !modifiers.alt,
    };
    if modifier_released {
        state.active = None;
        state.shift_hold_since = None;
        state.shift_hold_dirty = false;
        state.alt_hold_since = None;
        state.alt_hold_dirty = false;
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
                if let Some(digit) = quick_menu_digit_pressed(ctx, true, false) {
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

            let show_badges = pure_shift;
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
                        .stroke(egui::Stroke::new(1.5, accent))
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
                                                                    1.5, accent,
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
                if let Some(digit) = quick_menu_digit_pressed(ctx, false, true) {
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

            let show_badges = pure_alt;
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
                        .stroke(egui::Stroke::new(1.5, accent))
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
                                                            .stroke(egui::Stroke::new(1.5, accent));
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
                                                        ui.ctx().copy_text(entry.clone());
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
                .stroke(egui::Stroke::new(1.25, accent))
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
                painter.line_segment([points[0], points[1]], egui::Stroke::new(1.25, accent));
                painter.line_segment([points[1], points[2]], egui::Stroke::new(1.25, accent));
            }
        });
    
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
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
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
                                    .push(i18n::text("msg.b35361d90aa2f8c7").to_owned());
                            }
                        } else if !self.vault.store_ssh_terminal_password(
                            &dialog.profile,
                            &hint,
                            secret.clone(),
                        ) {
                            self.message_log
                                .push(i18n::text("msg.b35361d90aa2f8c7").to_owned());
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
                    if decision.is_none()
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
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
                Some(true) => {
                    if !self.vault.remove_key(dialog.key) {
                        self.message_log
                            .push(i18n::text("msg.b35361d90aa2f8c7").to_owned());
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

    fn duplicate_saved_ssh(&mut self, index: usize) -> anyhow::Result<()> {
        let mut profile = self.sessions[index].clone();
        profile.name = saved_connections::duplicate_name(
            &profile.name,
            self.sessions.iter().filter(|item| item.group.trim() == profile.group.trim())
                .map(|item| item.name.as_str()),
        );
        let mut updated = self.sessions.clone();
        updated.push(profile.clone());
        session::save(&self.sessions, &updated)?;
        self.sessions = updated;
        self.saved_ssh_queue.push_back(profile);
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

fn render_main_window_header(
    ui: &mut egui::Ui,
    compact: bool,
    welcome: bool,
    reduced: bool,
    enabled: bool,
) {
    use egui::ViewportCommand;
    use ui_widgets::Icon;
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
        let actions_width = actions.len() as f32 * (ui_widgets::CONTROL + spacing);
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
        
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut caption_right = ui.max_rect().right();
            for (icon, tip, command, available) in actions {
                let response = ui_widgets::icon_button(ui, icon, i18n::text(tip), false, enabled && available);
                caption_right = caption_right.min(response.rect.left());
                
                if response.clicked() {
                    ui.ctx().send_viewport_cmd(command);
                }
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






