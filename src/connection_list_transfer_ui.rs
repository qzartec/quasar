use crate::{
    connection_list_transfer::{self as exchange, ImportOutcome, Profiles},
    file_picker::{self, Filter, Mode, Request},
    file_picker_broker::{self as picker, Broker},
    i18n::text,
    ui_dialogs::{self, Window},
    ui_widgets::{self, Icon},
    App,
};
use eframe::egui;
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
enum Operation {
    Export,
    Import,
}
impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::Export => "msg.6161f66e6d023f8a",
            Self::Import => "msg.dd03d1ff8eff2d89",
        }
    }
}

#[derive(Default)]
struct Password {
    value: Zeroizing<String>,
    factors: [String; 2],
    pending: Option<Receiver<bool>>,
    cancelled: Option<Arc<AtomicBool>>,
    denied: bool,
    focus: bool,
    was_unlocked: bool,
}

impl Drop for Password {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.cancelled {
            cancelled.store(true, Ordering::Release);
        }
    }
}

enum Work {
    Export(Profiles, BTreeSet<String>, bool),
    Import,
}

enum Complete {
    Exported { with_vault: bool },
    Imported(ImportOutcome),
}

enum Stage {
    ConfirmNoVault,
    Password(Password),
    Groups {
        profiles: Profiles,
        groups: BTreeSet<String>,
        selected: BTreeSet<String>,
        include_vault: bool,
    },
    Picker(picker::Ticket, Work),
    File(Receiver<Result<Complete, String>>),
}

struct Transfer {
    operation: Operation,
    vault_epoch: u64,
    stage: Stage,
}

#[derive(Default)]
pub(super) struct Manager {
    transfer: Option<Transfer>,
}

impl Manager {
    

    pub(super) fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        vault: &crate::vault::Manager,
        has_profiles: bool,
    ) {
        for (operation, icon, enabled) in [
            (Operation::Export, Icon::Upload, has_profiles),
            (Operation::Import, Icon::Download, true),
        ] {
            if ui_widgets::icon_button(
                ui,
                icon,
                text(operation.label()),
                false,
                enabled && self.transfer.is_none(),
            )
            .clicked()
            {
                let stage = if vault.may_have_vault() {
                    let mut password = Password::default();
                    password.focus = true;
                    Stage::Password(password)
                } else {
                    Stage::ConfirmNoVault
                };
                self.transfer = Some(Transfer {
                    operation,
                    vault_epoch: vault.cancellation_epoch(),
                    stage,
                });
            }
        }
    }

    fn show(&mut self, ctx: &egui::Context, app: &mut App) {
        let Some(mut transfer) = self.transfer.take() else {
            return;
        };
        if transfer.vault_epoch != app.vault.cancellation_epoch()
            && !matches!(transfer.stage, Stage::File(_))
        {
            return;
        }
        let stage = match transfer.stage {
            Stage::ConfirmNoVault => match show_confirm_no_vault(ctx) {
                None => return,
                Some(false) => Stage::ConfirmNoVault,
                Some(true) => match transfer.operation {
                    Operation::Export => {
                        let profiles = app.saved_list_snapshot();
                        let groups = profiles.groups();
                        Stage::Groups {
                            profiles,
                            selected: groups.clone(),
                            groups,
                            include_vault: false,
                        }
                    }
                    Operation::Import => match start_picker(
                        ctx,
                        app.file_picker_broker.as_mut(),
                        Work::Import,
                    ) {
                        Some(stage) => stage,
                        None => {
                            app.error = text("msg.1a74e45d37d452c6").to_owned();
                            return;
                        }
                    },
                },
            },
            Stage::Password(mut password) => {
                if !show_password(ctx, &mut app.vault, &mut password) {
                    if password.pending.is_some() && !password.was_unlocked {
                        app.vault.lock();
                    }
                    return;
                }
                match password.pending.as_ref().map(Receiver::try_recv) {
                    Some(Ok(true)) => {
                        password.cancelled.take();
                        ctx.request_repaint();
                        match transfer.operation {
                            Operation::Export => {
                                let profiles = app.saved_list_snapshot();
                                let groups = profiles.groups();
                                Stage::Groups {
                                    profiles,
                                    selected: groups.clone(),
                                    groups,
                                    include_vault: false,
                                }
                            }
                            Operation::Import => match start_picker(
                                ctx,
                                app.file_picker_broker.as_mut(),
                                Work::Import,
                            ) {
                                Some(stage) => stage,
                                None => {
                                    app.error = text("msg.1a74e45d37d452c6").to_owned();
                                    return;
                                }
                            },
                        }
                    }
                    Some(Ok(false) | Err(TryRecvError::Disconnected)) => {
                        password.pending = None;
                        password.cancelled.take();
                        password.denied = true;
                        password.focus = true;
                        ctx.request_repaint();
                        Stage::Password(password)
                    }
                    _ => Stage::Password(password),
                }
            }
            Stage::Groups {
                profiles,
                groups,
                mut selected,
                mut include_vault,
            } => match show_groups(
                ctx,
                &groups,
                &mut selected,
                app.vault.may_have_vault(),
                &mut include_vault,
            ) {
                None => return,
                Some(false) => Stage::Groups {
                    profiles,
                    groups,
                    selected,
                    include_vault,
                },
                Some(true) => match start_picker(
                    ctx,
                    app.file_picker_broker.as_mut(),
                    Work::Export(profiles, selected, include_vault),
                ) {
                    Some(stage) => stage,
                    None => {
                        app.error = text("msg.1a74e45d37d452c6").to_owned();
                        return;
                    }
                },
            },
            Stage::Picker(ticket, work) => match ticket.try_take() {
                None => Stage::Picker(ticket, work),
                Some(picker::Reply::Selected(selection)) => {
                    let Some(path) = selection.paths.into_iter().next() else {
                        return;
                    };
                    let job = match work {
                        Work::Export(profiles, groups, include_vault) => {
                            FileJob::Export(profiles, groups, include_vault)
                        }
                        Work::Import => FileJob::Import(app.saved_list_snapshot()),
                    };
                    match job.start(ctx, path) {
                        Ok(receiver) => Stage::File(receiver),
                        Err(message) => {
                            app.error = message;
                            return;
                        }
                    }
                }
                Some(picker::Reply::Cancelled) => return,
                Some(picker::Reply::Failed(error)) => {
                    app.error = format!("{}: {error}", text("msg.1a74e45d37d452c6"));
                    return;
                }
            },
            Stage::File(receiver) => match receiver.try_recv() {
                Ok(Ok(Complete::Exported { with_vault })) => {
                    ui_widgets::success_notification(
                        ctx,
                        if with_vault {
                            "msg.14af16c991239de9"
                        } else {
                            "msg.d3d7690409df6a34"
                        },
                    );
                    return;
                }
                Ok(Ok(Complete::Imported(outcome))) => {
                    let added = outcome.appended.len();
                    let duplicates = outcome.duplicates;
                    let vault_imported = outcome.vault_imported;
                    app.append_saved_list(outcome.appended);
                    if vault_imported == Some(true) {
                        app.vault.sync_external();
                    }
                    if outcome.saved_all {
                        if vault_imported == Some(true) {
                            ui_widgets::success_notification(ctx, "msg.e4d0cd3f1df7153f");
                        } else {
                            ui_widgets::success_message(
                                ctx,
                                crate::tr_format!(
                                    "msg.c8d9539297afe930",
                                    added = added,
                                    duplicates = duplicates
                                ),
                            );
                            if vault_imported == Some(false) {
                                ui_widgets::notify(
                                    ctx,
                                    egui::Id::new("transfer-vault-already-exists"),
                                    text("msg.0746624455ec0a45"),
                                );
                            }
                        }
                    } else {
                        let base = crate::tr_format!("msg.9c3072bc4dfa1731", added = added);
                        if outcome.errors.is_empty() {
                            app.error = base;
                        } else {
                            let details = outcome
                                .errors
                                .iter()
                                .map(|(section, reason)| format!("{section}: {reason}"))
                                .collect::<Vec<_>>()
                                .join("; ");
                            app.error = format!("{base} ({details})");
                        }
                    }
                    return;
                }
                Ok(Err(message)) => {
                    app.error = message;
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    app.error = match transfer.operation {
                        Operation::Import => text("msg.1391f9d46507c8e1"),
                        Operation::Export => text("msg.d59192c3a76cd5dc"),
                    }
                    .to_owned();
                    return;
                }
                Err(TryRecvError::Empty) => Stage::File(receiver),
            },
        };
        transfer.stage = stage;
        self.transfer = Some(transfer);
    }
}

const GROUP_LIST_MAX_HEIGHT: f32 = 200.0;

fn clamp_dialog_content_width(ctx: &egui::Context, ui: &mut egui::Ui, default_width: f32) {
    let target = (default_width - 24.0).max(200.0);
    let max_width = if ctx.embed_viewports() {
        target.min((ctx.screen_rect().width() - 32.0).max(180.0))
    } else {
        target.min(ui.available_width())
    };
    if ctx.embed_viewports() {
        ui.set_min_width(max_width);
    }
    ui.set_max_width(max_width);
}

fn show_password(
    ctx: &egui::Context,
    vault: &mut crate::vault::Manager,
    password: &mut Password,
) -> bool {
    let mut open = true;
    let mut cancel = false;
    let factors_required = vault.transfer_factors_required();
    let waiting = password.pending.is_some();
    Window::new("msg.6c0a6e5863e8c257")
        .id(egui::Id::new("saved-list-master-password"))
        .open(&mut open)
        .owner_modal(true)
        .resizable(false)
        .body_scroll(false)
        .default_width(460.)
        .collapsible(false)
        .show(ctx, |ui| {
            clamp_dialog_content_width(ctx, ui, 460.0);
            let mut enter = false;
            ui.spacing_mut().item_spacing.y = 6.0;
            let password_label = text("msg.5b2cb1425470711a");
            let caption_width = if factors_required {
                ui_widgets::measure_caption_width(
                    ui,
                    &[
                        password_label,
                        text("msg.cee5422289290e2b"),
                        text("msg.d0e36d5fc2f8a3d0"),
                    ],
                )
            } else {
                ui_widgets::measure_caption_width(ui, &[password_label])
            };
            ui.add_enabled_ui(!waiting, |ui| {
                ui_widgets::connection_field_with_width(ui, password_label, caption_width, |ui| {
                    let response = ui_widgets::secret_text_edit_enabled(
                        ui,
                        !waiting,
                        egui::Id::new("saved-list-master-password-input"),
                        None,
                        &mut *password.value,
                    );
                    if password.focus {
                        response.request_focus();
                        if response.has_focus() && ui.input(|input| input.raw.focused) {
                            password.focus = false;
                        }
                    }
                    enter = response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                });
                if factors_required {
                    crate::vault::transfer_factor_fields(ui, &mut password.factors, caption_width);
                }
            });
            if waiting {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(text("msg.79e1b445ed55f476"));
                });
            }
            if password.denied {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(text("msg.f5ec559e995beaa6"))
                            .color(ui.visuals().error_fg_color),
                    )
                    .wrap(),
                );
            }
            let valid = !waiting
                && !password.value.is_empty()
                && (!factors_required || !password.factors[0].trim().is_empty());
            ui.add_space(4.0);
            ui_widgets::dialog_actions(ui, |ui| {
                cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                if (ui_widgets::primary_enabled(ui, text("msg.a42aee58d60a7d2a"), valid).clicked()
                    || (valid && enter))
                    && !cancel
                {
                    let factors = if factors_required {
                        crate::vault::transfer_factor_paths(&password.factors)
                    } else {
                        Vec::new()
                    };
                    let cancelled = Arc::new(AtomicBool::new(false));
                    password.was_unlocked = vault.is_unlocked();
                    password.pending = vault.verify_connection_transfer(
                        std::mem::take(&mut password.value),
                        factors,
                        cancelled.clone(),
                        ui.ctx().clone(),
                    );
                    password.cancelled = password.pending.as_ref().map(|_| cancelled);
                    password.denied = password.pending.is_none();
                    password.focus = password.denied;
                }
            });
            if !ui_dialogs::native_modal(ctx) {
                ui.add_space(6.0);
            }
        });
    open && !cancel
}

fn show_confirm_no_vault(ctx: &egui::Context) -> Option<bool> {
    let mut open = true;
    let mut cancel = false;
    let mut accept = false;
    Window::new("msg.89cb7b26d8e90d9d")
        .id(egui::Id::new("saved-list-confirm-no-vault"))
        .open(&mut open)
        .owner_modal(true)
        .resizable(false)
        .body_scroll(false)
        .default_width(460.)
        .collapsible(false)
        .show(ctx, |ui| {
            clamp_dialog_content_width(ctx, ui, 460.0);
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.add(
                egui::Label::new(egui::RichText::new(text("msg.89cb7b26d8e90d9d")).strong())
                    .wrap(),
            );
            ui.add(egui::Label::new(text("msg.7c64e224a742f5ad")).wrap());
            ui_widgets::dialog_actions(ui, |ui| {
                cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                accept =
                    ui_widgets::primary_enabled(ui, text("msg.a42aee58d60a7d2a"), true).clicked();
            });
        });
    (open && !cancel).then_some(accept)
}

fn render_group_checkboxes(
    ui: &mut egui::Ui,
    groups: &BTreeSet<String>,
    selected: &mut BTreeSet<String>,
    compact: bool,
) {
    ui.spacing_mut().item_spacing.y = if compact { 1.0 } else { 3.0 };
    if compact {
        ui.spacing_mut().interact_size.y = 18.0;
    }
    for group in groups {
        let mut checked = selected.contains(group);
        let label = if group.is_empty() {
            text("msg.9ed5aecdd190af4c")
        } else {
            group
        };
        if ui.checkbox(&mut checked, label).changed() {
            if checked {
                selected.insert(group.clone());
            } else {
                selected.remove(group);
            }
        }
    }
}

fn show_groups(
    ctx: &egui::Context,
    groups: &BTreeSet<String>,
    selected: &mut BTreeSet<String>,
    can_include_vault: bool,
    include_vault: &mut bool,
) -> Option<bool> {
    let mut open = true;
    let mut cancel = false;
    let mut accept = false;
    Window::new("msg.855490106f945d2b")
        .id(egui::Id::new("saved-list-export-groups"))
        .open(&mut open)
        .owner_modal(true)
        .resizable(false)
        .body_scroll(false)
        .default_width(480.)
        .collapsible(false)
        .show(ctx, |ui| {
            clamp_dialog_content_width(ctx, ui, 480.0);
            let available_body = (if ctx.embed_viewports() {
                ctx.screen_rect().height() - 162.0
            } else {
                ctx.input(|input| input.viewport().monitor_size.map(|size| size.y))
                    .unwrap_or(720.0)
                    - 162.0
            })
            .max(100.0);
            let compact = available_body < 190.0;
            let body_spacing = if compact { 2.0 } else { 6.0 };
            ui.spacing_mut().item_spacing.y = body_spacing;

            let render_header = |ui: &mut egui::Ui,
                                 selected: &mut BTreeSet<String>,
                                 include_vault: &mut bool| {
                let notice_margin = if compact {
                    egui::Margin::symmetric(6.0, 2.0)
                } else {
                    egui::Margin::symmetric(8.0, 6.0)
                };
                egui::Frame::none()
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(egui::Stroke::new(
                        1.0,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    ))
                    .rounding(egui::Rounding::same(6.0))
                    .inner_margin(notice_margin)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let mut notice = egui::RichText::new(text("msg.847f8801db30e97b"))
                            .color(ui.visuals().warn_fg_color);
                        if compact {
                            notice = notice.small();
                        }
                        ui.add(egui::Label::new(notice).wrap());
                    });
                if can_include_vault {
                    ui.checkbox(include_vault, text("msg.33a74cc1757e5392"));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = ui_widgets::GAP;
                    let mut summary = egui::RichText::new(crate::tr_format!(
                        "msg.5010b1caf95ccde9",
                        count = selected.len()
                    ))
                    .color(ui.visuals().weak_text_color());
                    if compact {
                        summary = summary.small();
                    }
                    ui.label(summary);
                    let all_selected = selected.len() == groups.len();
                    let none_selected = selected.is_empty();
                    if ui
                        .add_enabled(
                            !all_selected,
                            egui::Button::new(text("msg.9a6e498b21abe2a3")).small(),
                        )
                        .clicked()
                    {
                        *selected = groups.clone();
                    }
                    if ui
                        .add_enabled(
                            !none_selected,
                            egui::Button::new(text("msg.8f51ce8cd7c6f479")).small(),
                        )
                        .clicked()
                    {
                        selected.clear();
                    }
                });
            };

            if compact {
                egui::ScrollArea::vertical()
                    .id_salt("saved-list-export-groups-compact-scroll")
                    .auto_shrink([false, true])
                    .max_height(available_body)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = body_spacing;
                        ui.spacing_mut().interact_size.y = 18.0;
                        render_header(ui, selected, include_vault);
                        egui::Frame::none()
                            .fill(ui.visuals().extreme_bg_color)
                            .stroke(egui::Stroke::new(
                                1.0,
                                ui.visuals().widgets.noninteractive.bg_stroke.color,
                            ))
                            .rounding(egui::Rounding::same(6.0))
                            .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                render_group_checkboxes(ui, groups, selected, true);
                            });
                    });
            } else {
                let top_y = ui.cursor().top();
                render_header(ui, selected, include_vault);
                let used_above = (ui.cursor().top() - top_y).max(0.0);
                let list_max_height = (available_body - used_above - 16.0)
                    .clamp(44.0, GROUP_LIST_MAX_HEIGHT);
                egui::Frame::none()
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(egui::Stroke::new(
                        1.0,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    ))
                    .rounding(egui::Rounding::same(6.0))
                    .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("saved-list-export-groups-scroll")
                            .auto_shrink([false, true])
                            .max_height(list_max_height)
                            .show(ui, |ui| {
                                render_group_checkboxes(ui, groups, selected, false);
                            });
                    });
            }
            if !compact {
                ui.add_space(2.0);
            }
            ui_widgets::dialog_actions(ui, |ui| {
                cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                accept = ui_widgets::primary_enabled(
                    ui,
                    text("msg.a42aee58d60a7d2a"),
                    !selected.is_empty(),
                )
                .clicked();
            });
            if !compact && !ui_dialogs::native_modal(ctx) {
                ui.add_space(6.0);
            }
        });
    (open && !cancel).then_some(accept)
}

fn start_picker(ctx: &egui::Context, broker: Option<&mut Broker>, work: Work) -> Option<Stage> {
    let broker = broker?;
    let viewport = egui::ViewportId::ROOT;
    let owner = ui_dialogs::owner_identity(ctx, viewport)?;
    let export = matches!(&work, Work::Export(..));
    broker.activate_owner(owner);
    let request = Request {
        id: egui::Id::new("saved-list-file-picker"),
        owner: viewport,
        title: Some(if export {
            "msg.6161f66e6d023f8a"
        } else {
            "msg.dd03d1ff8eff2d89"
        }),
        mode: if export {
            Mode::SaveFile
        } else {
            Mode::OpenFile
        },
        directory: directories::BaseDirs::new()
            .map(|dirs| dirs.home_dir().to_path_buf())
            .unwrap_or_default(),
        suggested_name: if export {
            "quasar-connections.json".into()
        } else {
            Default::default()
        },
        filters: vec![Filter {
            label: "JSON",
            extensions: vec!["json".into()],
        }],
    };
    let options = file_picker::Options {
        exclusive_save: export,
        ..Default::default()
    };
    let ticket = broker
        .client()
        .submit_with_options(request, owner, options)
        .ok()?;
    Some(Stage::Picker(ticket, work))
}

enum FileJob {
    Export(Profiles, BTreeSet<String>, bool),
    Import(Profiles),
}

impl FileJob {
    fn start(
        self,
        ctx: &egui::Context,
        path: PathBuf,
    ) -> Result<Receiver<Result<Complete, String>>, String> {
        let key = match &self {
            Self::Export(..) => "msg.d59192c3a76cd5dc",
            Self::Import(_) => "msg.1391f9d46507c8e1",
        };
        let base = text(key).to_owned();
        let spawn_base = base.clone();
        let (send, receiver) = mpsc::sync_channel(1);
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("saved-list-transfer".into())
            .spawn(move || {
                let result = match self {
                    Self::Export(profiles, groups, include_vault) => {
                        exchange::export_with_vault(&path, profiles, &groups, include_vault)
                            .map(|()| Complete::Exported { with_vault: include_vault })
                    }
                    Self::Import(existing) => {
                        exchange::import(&path, &existing).map(Complete::Imported)
                    }
                };
                let _ = send.send(result.map_err(|error| format!("{base}: {error:#}")));
                repaint.request_repaint();
            })
            .map_err(|error| format!("{spawn_base}: {error:#}"))?;
        Ok(receiver)
    }
}

impl App {
    pub(super) fn show_saved_list_transfer(&mut self, ctx: &egui::Context) {
        let mut transfer = std::mem::take(&mut self.saved_list_transfer);
        transfer.show(ctx, self);
        self.saved_list_transfer = transfer;
    }

    fn saved_list_snapshot(&self) -> Profiles {
        Profiles {
            ssh: self.sessions.clone(),
            ftp: self.ftp.profiles.clone(),
            rdp: self.rdp.profiles.clone(),
            vnc: self.vnc.profiles.clone(),
            shares: self.network_shares.profiles.clone(),
            ports: self.ports.profiles.clone(),
            s3: self.s3.transfer_profiles().to_vec(),
        }
    }

    fn append_saved_list(&mut self, profiles: Profiles) {
        self.sessions.extend(profiles.ssh);
        self.ftp.profiles.extend(profiles.ftp);
        self.rdp.profiles.extend(profiles.rdp);
        self.vnc.profiles.extend(profiles.vnc);
        self.network_shares.profiles.extend(profiles.shares);
        self.ports.profiles.extend(profiles.ports);
        self.s3.append_transferred_profiles(profiles.s3);
    }
}


