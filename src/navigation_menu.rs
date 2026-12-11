use crate::{i18n, ui_dialogs, ui_widgets};
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setting {
    Appearance,
    Language,
    Vault,
    Keys,
    Agent,
    Proxy,
    Storage,
    Links,
    X11,
    Ai,
    Log,
    Notices,
    CheckUpdates,
    ResetClosePrompt,
}

impl Setting {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Appearance => "msg.c407960b916f3446",
            Self::Language => "msg.9089a73112cc819e",
            Self::Vault => "msg.860617d56d94edd8",
            Self::Keys => "msg.7e499891eab45dae",
            Self::Agent => "msg.ec942199fad7c98b",
            Self::Proxy => "msg.a68ee4167406a050",
            Self::Storage => "msg.db9b2d0e7b1695b9",
            Self::Links => "msg.d991069b647d1402",
            Self::X11 => "msg.48a0421893e031cb",
            Self::Ai => "msg.7ca420dc40caac69",
            Self::Log => "msg.7a388eee87a7e5ed",
            Self::Notices => "msg.ac5ce9b5b8447f44",
            Self::CheckUpdates => "msg.3ac5a5671b397025",
            Self::ResetClosePrompt => "msg.5573d604a2fc5382",
        }
    }
}

pub(crate) fn settings(ui: &mut egui::Ui, mut draw: impl FnMut(&mut egui::Ui, Setting)) {
    use Setting::*;
    let screen = ui.ctx().screen_rect();
    let width = ui
        .available_width()
        .min((screen.width() - 24.).clamp(80., 360.));
    ui.set_max_width(width);
    ui.set_min_width(width.min(224.));
    egui::ScrollArea::vertical()
        .id_salt("rail-settings-groups")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
        .max_height((screen.height() - 56.).max(64.))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            draw(ui, Language);
            ui.separator();
            draw(ui, Appearance);
            for (heading, items) in [
                (
                    "msg.1a1b799f46dc31e1",
                    &[Vault, Keys, Agent, Proxy, Storage, Links, X11][..],
                ),
                (
                    "msg.bd38d43cf415886c",
                    &[Ai, Log, Notices, CheckUpdates, ResetClosePrompt][..],
                ),
            ]
            {
                ui.separator();
                ui.strong(i18n::text(heading));
                for &item in items {
                    draw(ui, item);
                }
            }
        });
}

pub(crate) fn window_item(
    ui: &mut egui::Ui,
    label: &str,
    open: bool,
    enabled: bool,
) -> egui::Response {
    let enabled = enabled && !ui_dialogs::modal_blocks_viewport(ui.ctx(), ui.ctx().viewport_id());
    ui_widgets::tree_menu_item_selected(ui, label, enabled, open)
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
    let response = window_item(ui, label, *open, true);
    if response.clicked() {
        if *open {
            if !target.request_modeless_close(ui.ctx()) {
                *open = false;
            }
        } else {
            *open = true;
            target.focus_existing(ui.ctx());
        }
        ui.close_menu();
    }
    response
}


