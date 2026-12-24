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




