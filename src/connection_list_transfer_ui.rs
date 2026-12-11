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
            Self::Export => "msg.b4d04aa3bd41b03b",
            Self::Import => "msg.6050104833bf0060",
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
    Export(Profiles, BTreeSet<String>),
    Import,
}

enum Complete {
    Exported,
    Imported(ImportOutcome),
}

enum Stage {
    Password(Password),
    Groups {
        profiles: Profiles,
        groups: BTreeSet<String>,
        selected: BTreeSet<String>,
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
                let mut password = Password::default();
                password.focus = true;
                self.transfer = Some(Transfer {
                    operation,
                    vault_epoch: vault.cancellation_epoch(),
                    stage: Stage::Password(password),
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
            } => match show_groups(ctx, &groups, &mut selected) {
                None => return,
                Some(false) => Stage::Groups {
                    profiles,
                    groups,
                    selected,
                },
                Some(true) => match start_picker(
                    ctx,
                    app.file_picker_broker.as_mut(),
                    Work::Export(profiles, selected),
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
                        Work::Export(profiles, groups) => FileJob::Export(profiles, groups),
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
                Ok(Ok(Complete::Exported)) => {
                    ui_widgets::success_notification(ctx, "msg.d3d7690409df6a34");
                    return;
                }
                Ok(Ok(Complete::Imported(outcome))) => {
                    let added = outcome.appended.len();
                    let duplicates = outcome.duplicates;
                    app.append_saved_list(outcome.appended);
                    if outcome.saved_all {
                        ui_widgets::success_message(
                            ctx,
                            crate::tr_format!(
                                "msg.c8d9539297afe930",
                                added = added,
                                duplicates = duplicates
                            ),
                        );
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

fn show_password(
    ctx: &egui::Context,
    vault: &mut crate::vault::Manager,
    password: &mut Password,
) -> bool {
    let mut open = true;
    let mut cancel = false;
    let factors_required = vault.transfer_factors_required();
    let waiting = password.pending.is_some();
    let height = if factors_required { 500. } else { 400. };
    Window::new("msg.6c0a6e5863e8c257")
        .id(egui::Id::new("saved-list-master-password"))
        .open(&mut open)
        .owner_modal(true)
        .default_size(egui::vec2(480., height))
        .collapsible(false)
        .show(ctx, |ui| {
            let mut enter = false;
            ui.add_enabled_ui(!waiting, |ui| {
                ui_widgets::connection_field(ui, text("msg.5b2cb1425470711a"), false, |ui| {
                    let mut edit = egui::TextEdit::singleline(&mut *password.value)
                        .password(true)
                        .desired_width(f32::INFINITY)
                        .show(ui);
                    edit.state.clear_undoer();
                    let response = edit.response;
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
                    crate::vault::transfer_factor_fields(ui, &mut password.factors);
                }
            });
            if waiting {
                ui.spinner();
            }
            if password.denied {
                ui.colored_label(ui.visuals().error_fg_color, text("msg.f5ec559e995beaa6"));
            }
            let valid = !waiting
                && !password.value.is_empty()
                && (!factors_required || !password.factors[0].trim().is_empty());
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
        });
    open && !cancel
}

fn show_groups(
    ctx: &egui::Context,
    groups: &BTreeSet<String>,
    selected: &mut BTreeSet<String>,
) -> Option<bool> {
    let mut open = true;
    let mut cancel = false;
    let mut accept = false;
    Window::new("msg.855490106f945d2b")
        .id(egui::Id::new("saved-list-export-groups"))
        .open(&mut open)
        .owner_modal(true)
        .body_scroll(false)
        .default_size(egui::vec2(480., 340.))
        .collapsible(false)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height((ui.available_height() - 52.).max(42.))
                .show(ui, |ui| {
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
                });
            ui_widgets::dialog_actions(ui, |ui| {
                cancel = ui.button(text("msg.8fbe9b75cbdfbfa6")).clicked();
                accept = ui_widgets::primary_enabled(
                    ui,
                    text("msg.a42aee58d60a7d2a"),
                    !selected.is_empty(),
                )
                .clicked();
            });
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
            "msg.b4d04aa3bd41b03b"
        } else {
            "msg.6050104833bf0060"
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
    Export(Profiles, BTreeSet<String>),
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
                    Self::Export(profiles, groups) => {
                        exchange::export(&path, profiles, &groups).map(|()| Complete::Exported)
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


