use crate::{
    connection_list_transfer::{self as exchange, ExternalImportPreview, ImportOutcome, Profiles},
    file_picker::{self, Filter, Mode, Request},
    file_picker_broker::{self as picker, Broker},
    i18n::text,
    session_importers::ImportFormat,
    ui_dialogs::{self, Window},
    ui_widgets::{self, Icon},
    App,
};

const PHRASE_IMPORT_FORMAT: &str = "msg.802ece426c016436";
const PHRASE_ROOT_GROUP_PREFIX: &str = "msg.2a2abf255ad92acf";
const PHRASE_ROOT_GROUP_HINT: &str = "msg.de31542ddf2cffd4";
const PHRASE_IMPORT_NO_PASSWORDS_NOTE: &str = "msg.a16ceab224db5c84";
const PHRASE_CHOOSE_FILE: &str = "msg.b47314f4829a0e43";
const PHRASE_CHOOSE_FOLDER: &str = "msg.582804fbabc59b32";
const PHRASE_IMPORT_DEFAULT_SSH_CONFIG: &str = "msg.6b472569c61f7a5d";
const PHRASE_PREVIEW_READY: &str = "msg.05be3932d260e9ec";
const PHRASE_PREVIEW_DUPLICATES: &str = "msg.e8560c60c2959a81";
const PHRASE_PREVIEW_SKIPPED: &str = "msg.4c414dbf180037ec";
const PHRASE_PREVIEW_UNSUPPORTED_FIELDS: &str = "msg.40370526f5fca8c6";
const PHRASE_PREVIEW_NO_PROFILES: &str = "msg.5bb63d06d58ab01d";
const PHRASE_IMPORT_ACTION: &str = "msg.848ed368817d3399";
const PHRASE_EXPORT_OPENSSH_CONFIG: &str = "msg.1ca8ca77a42cd01f";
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
    ExportOpenSsh(Vec<crate::session::Session>),
    ImportJson,
    ImportExternal {
        format: ImportFormat,
        root_prefix: String,
        folder: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupsAction {
    Continue,
    ExportJson,
    ExportOpenSsh,
}

enum Complete {
    Exported { with_vault: bool },
    Imported(ImportOutcome),
    Previewed(ExternalImportPreview, BTreeSet<String>),
}

enum ImportSourceAction {
    PickFile,
    PickFolder,
    DefaultOpenSsh(PathBuf),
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
    ImportSource {
        format: ImportFormat,
        root_prefix: String,
        default_ssh_config: Option<PathBuf>,
        default_ssh_probe: Option<Receiver<Option<PathBuf>>>,
    },
    ImportPreview {
        preview: ExternalImportPreview,
        selected_ssh: Vec<bool>,
        security_partial_hosts: BTreeSet<String>,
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
        let policy = crate::enterprise_policy::current();
        for (operation, icon, enabled) in [
            (
                Operation::Export,
                Icon::Upload,
                has_profiles && policy.allow_connection_export,
            ),
            (Operation::Import, Icon::Download, true),
        ] {
            let is_export = matches!(operation, Operation::Export);
            if is_export && !policy.allow_connection_export && policy.hide_disabled_ui {
                continue;
            }
            let tip = if is_export && !policy.allow_connection_export {
                text("msg.7f4038cdff214ba3")
            } else {
                text(operation.label())
            };
            if ui_widgets::icon_button(
                ui,
                icon,
                tip,
                false,
                enabled && self.transfer.is_none(),
            )
            .clicked()
            {
                if is_export && !policy.allow_connection_export {
                    continue;
                }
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
                    Operation::Import => enter_import_source(ctx),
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
                            Operation::Import => enter_import_source(ctx),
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
            } => {
                let has_selected_ssh = profiles
                    .ssh
                    .iter()
                    .any(|session| selected.contains(session.group.trim()));
                match show_groups(
                    ctx,
                    &groups,
                    &mut selected,
                    app.vault.may_have_vault(),
                    &mut include_vault,
                    has_selected_ssh,
                ) {
                    None => return,
                    Some(GroupsAction::Continue) => Stage::Groups {
                        profiles,
                        groups,
                        selected,
                        include_vault,
                    },
                    Some(GroupsAction::ExportJson) => {
                        if !crate::enterprise_policy::current().allow_connection_export {
                            app.error = text("msg.7f4038cdff214ba3").to_owned();
                            return;
                        }
                        match start_picker(
                            ctx,
                            app.file_picker_broker.as_mut(),
                            Work::Export(profiles, selected, include_vault),
                        ) {
                            Some(stage) => stage,
                            None => {
                                app.error = text("msg.1a74e45d37d452c6").to_owned();
                                return;
                            }
                        }
                    }
                    Some(GroupsAction::ExportOpenSsh) => {
                        if !crate::enterprise_policy::current().allow_connection_export {
                            app.error = text("msg.7f4038cdff214ba3").to_owned();
                            return;
                        }
                        let ssh_sessions: Vec<crate::session::Session> = profiles
                            .ssh
                            .into_iter()
                            .filter(|session| selected.contains(session.group.trim()))
                            .collect();
                        match start_picker(
                            ctx,
                            app.file_picker_broker.as_mut(),
                            Work::ExportOpenSsh(ssh_sessions),
                        ) {
                            Some(stage) => stage,
                            None => {
                                app.error = text("msg.1a74e45d37d452c6").to_owned();
                                return;
                            }
                        }
                    }
                }
            }
            Stage::ImportSource {
                mut format,
                mut root_prefix,
                mut default_ssh_config,
                mut default_ssh_probe,
            } => {
                if let Some(rx) = default_ssh_probe.as_ref() {
                    match rx.try_recv() {
                        Ok(found) => {
                            default_ssh_config = found;
                            default_ssh_probe = None;
                        }
                        Err(TryRecvError::Disconnected) => {
                            default_ssh_probe = None;
                        }
                        Err(TryRecvError::Empty) => {}
                    }
                }
                match show_import_source(
                    ctx,
                    &mut format,
                    &mut root_prefix,
                    default_ssh_config.as_deref(),
                ) {
                    None => return,
                    Some(None) => Stage::ImportSource {
                        format,
                        root_prefix,
                        default_ssh_config,
                        default_ssh_probe,
                    },
                    Some(Some(ImportSourceAction::DefaultOpenSsh(path))) => {
                        let job = FileJob::PreviewExternal {
                            format: ImportFormat::OpenSsh,
                            root_prefix,
                            existing: app.saved_list_snapshot(),
                        };
                        match job.start(ctx, path) {
                            Ok(receiver) => Stage::File(receiver),
                            Err(message) => {
                                app.error = message;
                                return;
                            }
                        }
                    }
                    Some(Some(ImportSourceAction::PickFile)) => {
                        let work = if format == ImportFormat::QuasarJson {
                            Work::ImportJson
                        } else {
                            Work::ImportExternal {
                                format,
                                root_prefix,
                                folder: false,
                            }
                        };
                        match start_picker(ctx, app.file_picker_broker.as_mut(), work) {
                            Some(stage) => stage,
                            None => {
                                app.error = text("msg.1a74e45d37d452c6").to_owned();
                                return;
                            }
                        }
                    }
                    Some(Some(ImportSourceAction::PickFolder)) => {
                        let work = Work::ImportExternal {
                            format,
                            root_prefix,
                            folder: true,
                        };
                        match start_picker(ctx, app.file_picker_broker.as_mut(), work) {
                            Some(stage) => stage,
                            None => {
                                app.error = text("msg.1a74e45d37d452c6").to_owned();
                                return;
                            }
                        }
                    }
                }
            }
            Stage::ImportPreview {
                mut preview,
                mut selected_ssh,
                security_partial_hosts,
            } => match show_import_preview(
                ctx,
                &preview,
                &mut selected_ssh,
                &security_partial_hosts,
            ) {
                None => return,
                Some(false) => Stage::ImportPreview {
                    preview,
                    selected_ssh,
                    security_partial_hosts,
                },
                Some(true) => {
                    if preview.format == ImportFormat::OpenSsh {
                        let mut idx = 0usize;
                        preview.profiles.ssh.retain(|_| {
                            let keep = selected_ssh.get(idx).copied().unwrap_or(true);
                            idx += 1;
                            keep
                        });
                    }
                    let job = FileJob::CommitExternal {
                        profiles: preview.profiles,
                        existing: app.saved_list_snapshot(),
                        prior_duplicates: preview.duplicates,
                    };
                    match job.start(ctx, PathBuf::new()) {
                        Ok(receiver) => Stage::File(receiver),
                        Err(message) => {
                            app.error = message;
                            return;
                        }
                    }
                }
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
                        Work::ExportOpenSsh(sessions) => FileJob::ExportOpenSsh(sessions),
                        Work::ImportJson => FileJob::ImportJson(app.saved_list_snapshot()),
                        Work::ImportExternal {
                            format,
                            root_prefix,
                            ..
                        } => FileJob::PreviewExternal {
                            format,
                            root_prefix,
                            existing: app.saved_list_snapshot(),
                        },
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
                Ok(Ok(Complete::Previewed(preview, security_partial_hosts))) => {
                    let selected_ssh = if preview.format == ImportFormat::OpenSsh {
                        crate::session_importers::default_openssh_host_selection(
                            &preview.profiles.ssh,
                            &security_partial_hosts,
                        )
                    } else {
                        vec![true; preview.profiles.ssh.len()]
                    };
                    Stage::ImportPreview {
                        preview,
                        selected_ssh,
                        security_partial_hosts,
                    }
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
                                    egui::Id::unique("transfer-vault-already-exists"),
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
    if ctx.embed_viewports() {
        let max_width = target.min((ctx.content_rect().width() - 32.0).max(180.0));
        ui.set_min_width(max_width);
        ui.set_max_width(max_width);
    } else {
        let avail = ui.available_width();
        if avail > 0.0 {
            ui.set_min_width(target.min(avail));
        }
    }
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
        .id(egui::Id::unique("saved-list-master-password"))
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
                        egui::Id::unique("saved-list-master-password-input"),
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
        .id(egui::Id::unique("saved-list-confirm-no-vault"))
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
    has_selected_ssh: bool,
) -> Option<GroupsAction> {
    let mut open = true;
    let mut cancel = false;
    let mut action = GroupsAction::Continue;
    let allow_export = crate::enterprise_policy::current().allow_connection_export;
    Window::new("msg.855490106f945d2b")
        .id(egui::Id::unique("saved-list-export-groups"))
        .open(&mut open)
        .owner_modal(true)
        .resizable(true)
        .body_scroll(false)
        .default_width(540.)
        .collapsible(false)
        .show(ctx, |ui| {
            clamp_dialog_content_width(ctx, ui, 540.0);
            let available_body = (if ctx.embed_viewports() {
                ctx.content_rect().height() - 162.0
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
                    egui::Margin::symmetric(6, 2)
                } else {
                    egui::Margin::symmetric(8, 6)
                };
                egui::Frame::NONE
                    .fill(ui.visuals().faint_bg_color)
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    ))
                    .corner_radius(egui::CornerRadius::same(6))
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
                        egui::Frame::NONE
                            .fill(ui.visuals().extreme_bg_color)
                            .stroke(egui::Stroke::new(
                                1.0_f32,
                                ui.visuals().widgets.noninteractive.bg_stroke.color,
                            ))
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(6, 2))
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
                egui::Frame::NONE
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    ))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(8, 6))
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
                let openssh_label = if compact {
                    egui::RichText::new(text(PHRASE_EXPORT_OPENSSH_CONFIG)).small()
                } else {
                    egui::RichText::new(text(PHRASE_EXPORT_OPENSSH_CONFIG))
                };
                let mut openssh_btn = egui::Button::new(openssh_label);
                if compact {
                    openssh_btn = openssh_btn.small();
                }
                if ui
                    .add_enabled(
                        allow_export && !selected.is_empty() && has_selected_ssh,
                        openssh_btn,
                    )
                    .clicked()
                {
                    action = GroupsAction::ExportOpenSsh;
                }
                cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                if ui_widgets::primary_enabled(
                    ui,
                    text("msg.a42aee58d60a7d2a"),
                    allow_export && !selected.is_empty(),
                )
                .clicked()
                {
                    action = GroupsAction::ExportJson;
                }
            });
            if !compact && !ui_dialogs::native_modal(ctx) {
                ui.add_space(6.0);
            }
        });
    (open && !cancel).then_some(action)
}

fn enter_import_source(ctx: &egui::Context) -> Stage {
    let (tx, rx) = mpsc::channel();
    let repaint = ctx.clone();
    let probe = std::thread::Builder::new()
        .name("import-default-ssh-probe".into())
        .spawn(move || {
            let found = crate::ssh_config::default_config_path().filter(|p| p.is_file());
            let _ = tx.send(found);
            repaint.request_repaint();
            ui_widgets::wake_ui();
        })
        .ok()
        .map(|_| rx);
    Stage::ImportSource {
        format: ImportFormat::QuasarJson,
        root_prefix: String::new(),
        default_ssh_config: None,
        default_ssh_probe: probe,
    }
}

fn show_import_source(
    ctx: &egui::Context,
    format: &mut ImportFormat,
    root_prefix: &mut String,
    default_ssh_config: Option<&std::path::Path>,
) -> Option<Option<ImportSourceAction>> {
    let mut open = true;
    let mut cancel = false;
    let mut action: Option<ImportSourceAction> = None;
    let default_ssh = (*format == ImportFormat::OpenSsh)
        .then_some(default_ssh_config)
        .flatten();
    Window::new("msg.dd03d1ff8eff2d89")
        .id(egui::Id::unique("saved-list-import-source"))
        .open(&mut open)
        .owner_modal(true)
        .resizable(true)
        .body_scroll(false)
        .default_width(500.)
        .collapsible(false)
        .show(ctx, |ui| {
            clamp_dialog_content_width(ctx, ui, 500.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.strong(text(PHRASE_IMPORT_FORMAT));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = ui_widgets::GAP;
                for &candidate in ImportFormat::ALL {
                    if ui
                        .selectable_label(*format == candidate, candidate.label())
                        .clicked()
                    {
                        *format = candidate;
                    }
                }
            });
            if *format != ImportFormat::QuasarJson {
                let prefix_caption = text(PHRASE_ROOT_GROUP_PREFIX);
                let width = ui_widgets::measure_caption_width(ui, &[prefix_caption]);
                ui_widgets::connection_field_with_width(
                    ui,
                    prefix_caption,
                    width,
                    |ui| {
                        ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(root_prefix)
                                .hint_text(text(PHRASE_ROOT_GROUP_HINT)),
                        );
                    },
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(text(PHRASE_IMPORT_NO_PASSWORDS_NOTE))
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
                if let Some(ssh_path) = default_ssh {
                    if ui.button(text(PHRASE_IMPORT_DEFAULT_SSH_CONFIG)).clicked() {
                        action = Some(ImportSourceAction::DefaultOpenSsh(ssh_path.to_path_buf()));
                    }
                }
            }
            ui.add_space(4.0);
            ui_widgets::dialog_actions(ui, |ui| {
                cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                if format.supports_folder() && ui.button(text(PHRASE_CHOOSE_FOLDER)).clicked() {
                    action = Some(ImportSourceAction::PickFolder);
                }
                if ui_widgets::primary_enabled(ui, text(PHRASE_CHOOSE_FILE), true).clicked() {
                    action = Some(ImportSourceAction::PickFile);
                }
            });
            if !ui_dialogs::native_modal(ctx) {
                ui.add_space(6.0);
            }
        });
    (open && !cancel).then_some(action)
}

fn show_import_preview(
    ctx: &egui::Context,
    preview: &ExternalImportPreview,
    selected_ssh: &mut Vec<bool>,
    security_partial_hosts: &BTreeSet<String>,
) -> Option<bool> {
    let mut open = true;
    let mut cancel = false;
    let mut accept = false;
    if selected_ssh.len() != preview.profiles.ssh.len() {
        *selected_ssh = if preview.format == ImportFormat::OpenSsh {
            crate::session_importers::default_openssh_host_selection(
                &preview.profiles.ssh,
                security_partial_hosts,
            )
        } else {
            vec![true; preview.profiles.ssh.len()]
        };
    }
    let selected_ready = if preview.format == ImportFormat::OpenSsh {
        let non_ssh = preview.profiles.len().saturating_sub(preview.profiles.ssh.len());
        non_ssh + selected_ssh.iter().filter(|&&checked| checked).count()
    } else {
        preview.profiles.len()
    };
    Window::new("msg.dd03d1ff8eff2d89")
        .id(egui::Id::unique("saved-list-import-preview"))
        .open(&mut open)
        .owner_modal(true)
        .resizable(true)
        .body_scroll(false)
        .default_width(520.)
        .collapsible(false)
        .show(ctx, |ui| {
            clamp_dialog_content_width(ctx, ui, 520.0);
            let available_body = (if ctx.embed_viewports() {
                ctx.content_rect().height() - 168.0
            } else {
                ctx.input(|input| input.viewport().monitor_size.map(|size| size.y))
                    .unwrap_or(720.0)
                    - 168.0
            })
            .max(100.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal_wrapped(|ui| {
                ui.strong(preview.format.label());
                ui.label("·");
                ui.label(format!("{}: {selected_ready}", text(PHRASE_PREVIEW_READY)));
                ui.label("·");
                ui.label(format!(
                    "{}: {}",
                    text(PHRASE_PREVIEW_DUPLICATES),
                    preview.duplicates
                ));
                ui.label("·");
                ui.label(format!(
                    "{}: {}",
                    text(PHRASE_PREVIEW_SKIPPED),
                    preview.skipped.len()
                ));
            });
            let pairs = preview.counts.non_zero_pairs();
            if !pairs.is_empty() {
                let breakdown = pairs
                    .iter()
                    .map(|(proto, count)| format!("{proto}: {count}"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                ui.add(egui::Label::new(egui::RichText::new(breakdown).strong()).wrap());
            } else {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(text(PHRASE_PREVIEW_NO_PROFILES))
                            .color(ui.visuals().warn_fg_color),
                    )
                    .wrap(),
                );
            }
            if preview.format == ImportFormat::OpenSsh && !preview.profiles.ssh.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = ui_widgets::GAP;
                    let all_checked = selected_ssh.iter().all(|&c| c);
                    let none_checked = selected_ssh.iter().all(|&c| !c);
                    if ui
                        .add_enabled(
                            !all_checked,
                            egui::Button::new(text("msg.9a6e498b21abe2a3")).small(),
                        )
                        .clicked()
                    {
                        selected_ssh.fill(true);
                    }
                    if ui
                        .add_enabled(
                            !none_checked,
                            egui::Button::new(text("msg.8f51ce8cd7c6f479")).small(),
                        )
                        .clicked()
                    {
                        selected_ssh.fill(false);
                    }
                });
                let host_list_h = (available_body - 140.0).clamp(54.0, 150.0);
                egui::Frame::NONE
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    ))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("saved-list-import-preview-openssh-hosts")
                            .auto_shrink([false, true])
                            .max_height(host_list_h)
                            .show(ui, |ui| {
                                for (idx, session) in preview.profiles.ssh.iter().enumerate() {
                                    let is_partial =
                                        crate::session_importers::is_security_partial_host(
                                            &session.name,
                                            security_partial_hosts,
                                        );
                                    let label = if is_partial {
                                        format!(
                                            "{} ({}:{}) [!]",
                                            session.name, session.host, session.port
                                        )
                                    } else {
                                        format!(
                                            "{} ({}:{})",
                                            session.name, session.host, session.port
                                        )
                                    };
                                    let text_val = if is_partial {
                                        egui::RichText::new(label)
                                            .small()
                                            .color(ui.visuals().warn_fg_color)
                                    } else {
                                        egui::RichText::new(label).small()
                                    };
                                    if let Some(checked) = selected_ssh.get_mut(idx) {
                                        ui.checkbox(checked, text_val);
                                    }
                                }
                            });
                    });
            }
            if !preview.unsupported_fields.is_empty() {
                let list = preview
                    .unsupported_fields
                    .iter()
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "{}: {list}",
                            text(PHRASE_PREVIEW_UNSUPPORTED_FIELDS)
                        ))
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
            }
            if !preview.warnings.is_empty() || !preview.skipped.is_empty() {
                let max_h = (available_body - 110.0).clamp(54.0, 180.0);
                egui::Frame::NONE
                    .fill(ui.visuals().extreme_bg_color)
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    ))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("saved-list-import-preview-skipped")
                            .auto_shrink([false, true])
                            .max_height(max_h)
                            .show(ui, |ui| {
                                for warning in &preview.warnings {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(warning)
                                                .small()
                                                .color(ui.visuals().warn_fg_color),
                                        )
                                        .wrap(),
                                    );
                                }
                                for item in preview.skipped.iter().take(200) {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "{}: {}",
                                                item.name, item.reason
                                            ))
                                            .small(),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                    });
            }
            ui.add_space(4.0);
            ui_widgets::dialog_actions(ui, |ui| {
                cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                accept = ui_widgets::primary_enabled(
                    ui,
                    text(PHRASE_IMPORT_ACTION),
                    selected_ready > 0,
                )
                .clicked();
            });
            if !ui_dialogs::native_modal(ctx) {
                ui.add_space(6.0);
            }
        });
    (open && !cancel).then_some(accept)
}

fn start_picker(ctx: &egui::Context, broker: Option<&mut Broker>, work: Work) -> Option<Stage> {
    let broker = broker?;
    let viewport = egui::ViewportId::ROOT;
    let owner = ui_dialogs::owner_identity(ctx, viewport)?;
    let export = matches!(&work, Work::Export(..) | Work::ExportOpenSsh(..));
    let suggested_name = match &work {
        Work::Export(..) => "quasar-connections.json".into(),
        Work::ExportOpenSsh(..) => "quasar-ssh-config".into(),
        _ => Default::default(),
    };
    let (mode, directory, filters) = match &work {
        Work::Export(..) => (
            Mode::SaveFile,
            directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default(),
            vec![Filter {
                label: "JSON",
                extensions: vec!["json".into()],
            }],
        ),
        Work::ExportOpenSsh(..) => (
            Mode::SaveFile,
            directories::BaseDirs::new()
                .map(|dirs| {
                    let ssh = dirs.home_dir().join(".ssh");
                    if ssh.is_dir() {
                        ssh
                    } else {
                        dirs.home_dir().to_path_buf()
                    }
                })
                .unwrap_or_default(),
            Vec::new(),
        ),
        Work::ImportJson => (
            Mode::OpenFile,
            directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default(),
            vec![Filter {
                label: "JSON",
                extensions: vec!["json".into()],
            }],
        ),
        Work::ImportExternal { format, folder, .. } => {
            let dir = if *format == ImportFormat::OpenSsh {
                directories::BaseDirs::new()
                    .map(|dirs| {
                        let ssh = dirs.home_dir().join(".ssh");
                        if ssh.is_dir() {
                            ssh
                        } else {
                            dirs.home_dir().to_path_buf()
                        }
                    })
                    .unwrap_or_default()
            } else {
                directories::BaseDirs::new()
                    .map(|dirs| dirs.home_dir().to_path_buf())
                    .unwrap_or_default()
            };
            let filters = if *folder || *format == ImportFormat::OpenSsh {
                Vec::new()
            } else {
                vec![Filter {
                    label: format.label(),
                    extensions: format
                        .file_extensions()
                        .iter()
                        .map(|ext| (*ext).into())
                        .collect(),
                }]
            };
            (
                if *folder {
                    Mode::Folder
                } else {
                    Mode::OpenFile
                },
                dir,
                filters,
            )
        }
    };
    broker.activate_owner(owner);
    let request = Request {
        id: egui::Id::unique("saved-list-file-picker"),
        owner: viewport,
        title: Some(if export {
            "msg.6161f66e6d023f8a"
        } else {
            "msg.dd03d1ff8eff2d89"
        }),
        mode,
        directory,
        suggested_name,
        filters,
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
    ExportOpenSsh(Vec<crate::session::Session>),
    ImportJson(Profiles),
    PreviewExternal {
        format: ImportFormat,
        root_prefix: String,
        existing: Profiles,
    },
    CommitExternal {
        profiles: Profiles,
        existing: Profiles,
        prior_duplicates: usize,
    },
}

impl FileJob {
    fn start(
        self,
        ctx: &egui::Context,
        path: PathBuf,
    ) -> Result<Receiver<Result<Complete, String>>, String> {
        let key = match &self {
            Self::Export(..) | Self::ExportOpenSsh(_) => "msg.d59192c3a76cd5dc",
            Self::ImportJson(_)
            | Self::PreviewExternal { .. }
            | Self::CommitExternal { .. } => "msg.1391f9d46507c8e1",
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
                    Self::ExportOpenSsh(sessions) => {
                        if !crate::enterprise_policy::current().allow_connection_export {
                            Err(anyhow::anyhow!("{}", text("msg.7f4038cdff214ba3")))
                        } else {
                            write_openssh_config_exclusive(&path, &sessions)
                                .map(|()| Complete::Exported { with_vault: false })
                        }
                    }
                    Self::ImportJson(existing) => {
                        exchange::import(&path, &existing).map(Complete::Imported)
                    }
                    Self::PreviewExternal {
                        format,
                        root_prefix,
                        existing,
                    } => {
                        let security_partial = if format == ImportFormat::OpenSsh {
                            crate::session_importers::detect_openssh_security_partial_hosts(&path)
                        } else {
                            BTreeSet::new()
                        };
                        exchange::preview_external(format, &path, &root_prefix, &existing)
                            .map(|preview| Complete::Previewed(preview, security_partial))
                    }
                    Self::CommitExternal {
                        profiles,
                        existing,
                        prior_duplicates,
                    } => exchange::commit_external(profiles, &existing).map(|mut outcome| {
                        outcome.duplicates = outcome.duplicates.saturating_add(prior_duplicates);
                        Complete::Imported(outcome)
                    }),
                };
                let _ = send.send(result.map_err(|error| format!("{base}: {error:#}")));
                repaint.request_repaint();
            })
            .map_err(|error| format!("{spawn_base}: {error:#}"))?;
        Ok(receiver)
    }
}

fn write_openssh_config_exclusive(
    path: &std::path::Path,
    sessions: &[crate::session::Session],
) -> anyhow::Result<()> {
    use std::io::Write;
    let content = crate::session_importers::export_sessions_to_openssh_config(sessions);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    Ok(())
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
        self.rdp.append_transferred_profiles(profiles.rdp);
        self.vnc.append_transferred_profiles(profiles.vnc);
        self.network_shares.append_transferred_profiles(profiles.shares);
        self.ports.append_transferred_profiles(profiles.ports);
        self.s3.append_transferred_profiles(profiles.s3);
    }
}


