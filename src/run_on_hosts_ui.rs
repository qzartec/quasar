use crate::{
    run_on_hosts::{
        self, AbortReason, BatchHandle, DiffTag, HostStatus, RunFlow, RunPhase, RunPlan,
        TransportContext, MAX_CONCURRENCY, MAX_TIMEOUT_SECS, MIN_CONCURRENCY, MIN_TIMEOUT_SECS,
        PROD_CHECKBOX_LIMIT,
    },
    session::Session,
};
use eframe::egui;
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultTargetRequest {
    pub profile_key: String,
    pub host: String,
    pub credential_id: Option<String>,
    pub profile: Session,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunOnHostsUiOutcome {
    pub store_changed: bool,
    pub open_snippet_library: bool,
}

#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    flow: Option<RunFlow>,
    active_batch: Option<BatchHandle>,
    selected_group: usize,
    audit_written: bool,
    export_task: Option<RunExportTask>,
    rejected_credential_ids: Vec<String>,
    error: String,
    notice: Option<String>,
    snippet_picker_open: bool,
    fallback_snippets: crate::saved_snippets::SnippetStoreController,
    audit_rx: Option<Receiver<Result<(), String>>>,
    snippet_ui: crate::saved_snippets::SnippetLibraryUi,
}

#[cfg_attr(not(test), allow(dead_code))]
impl Manager {
    fn open_plan(&mut self, plan: RunPlan) {
        self.cancel_active_batch();
        self.flow = Some(RunFlow::new(plan));
        self.selected_group = 0;
        self.audit_written = false;
        self.error.clear();
        self.visible = true;
    }

    

    pub fn open_sessions(
        &mut self,
        sessions: &[Session],
        is_prod_fn: impl Fn(&Session) -> (bool, String),
        profiles_revision: u64,
    ) {
        let plan = RunPlan::from_sessions(sessions, is_prod_fn, String::new(), profiles_revision);
        self.open_plan(plan);
    }

    #[allow(dead_code)]
    pub fn apply_snippet_command(&mut self, command: String) {
        if let Some(flow) = self.flow.as_mut() {
            if matches!(flow.phase, RunPhase::Compose) {
                flow.plan.command = command;
                flow.plan.target_commands.clear();
                self.error.clear();
            }
        }
    }

    #[allow(dead_code)]
    pub fn set_snippet_store(&mut self, store: crate::saved_snippets::SnippetStore) {
        self.fallback_snippets.store = store;
        self.fallback_snippets.load_state = crate::saved_snippets::SnippetLoadState::Loaded;
    }

    

    pub fn is_running(&self) -> bool {
        self.active_batch.is_some()
    }

    pub fn take_rejected_credential_ids(&mut self) -> Vec<String> {
        std::mem::take(&mut self.rejected_credential_ids)
    }

    pub fn needed_vault_targets(&self) -> Vec<VaultTargetRequest> {
        if !self.visible {
            return Vec::new();
        }
        let Some(flow) = &self.flow else {
            return Vec::new();
        };
        if matches!(flow.phase, RunPhase::Done { .. }) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut push_unique = |req: VaultTargetRequest| {
            if !out.iter().any(|existing: &VaultTargetRequest| {
                existing.profile_key == req.profile_key
                    && existing.credential_id == req.credential_id
                    && existing.host == req.host
            }) {
                out.push(req);
            }
        };
        for target in &flow.plan.targets {
            push_unique(VaultTargetRequest {
                profile_key: crate::vault::profile_key(&target.profile),
                host: target.key.host.clone(),
                credential_id: target
                    .profile
                    .credential_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned),
                profile: target.profile.clone(),
            });
            if let Some(proxy) = &target.profile.file_proxy {
                if proxy.kind.is_ssh() {
                    if let Ok(gateway) = proxy.gateway() {
                        let host = gateway
                            .host
                            .trim()
                            .trim_matches(['[', ']'])
                            .to_ascii_lowercase();
                        push_unique(VaultTargetRequest {
                            profile_key: crate::vault::profile_key(&gateway),
                            host,
                            credential_id: None,
                            profile: gateway,
                        });
                    }
                }
            }
            if let Ok(hops) = crate::sftp::jump::parse_for_target(&target.profile.jump, &target.profile) {
                for hop in hops {
                    let host = hop
                        .host
                        .trim()
                        .trim_matches(['[', ']'])
                        .to_ascii_lowercase();
                    push_unique(VaultTargetRequest {
                        profile_key: crate::vault::profile_key(&hop),
                        host,
                        credential_id: None,
                        profile: hop,
                    });
                }
            }
        }
        out
    }

    fn cancel_active_batch(&mut self) {
        if let Some(batch) = self.active_batch.take() {
            batch.cancel.store(true, Ordering::Release);
        }
    }

    fn write_audit_once(&mut self) {
        if self.audit_written {
            return;
        }
        if let Some(flow) = &self.flow {
            if !flow.results.is_empty() {
                let entry = run_on_hosts::build_audit_entry(flow);
                match crate::storage::path(run_on_hosts::AUDIT_FILE) {
                    Ok(audit_path) => {
                        let (tx, rx) = mpsc::channel();
                        self.audit_rx = Some(rx);
                        let spawn_res = thread::Builder::new()
                            .name("run-on-hosts-audit".to_owned())
                            .spawn(move || {
                                let res = run_on_hosts::append_audit_entry_at(&audit_path, entry)
                                    .map_err(|error| format!("{error:#}"));
                                let _ = tx.send(res);
                                crate::ui_widgets::wake_ui();
                            });
                        if let Err(error) = spawn_res {
                            self.audit_rx = None;
                            self.error = error.to_string();
                        }
                    }
                    Err(error) => {
                        self.error = format!("{error:#}");
                    }
                }
            }
            self.audit_written = true;
        }
    }

    fn poll_background_io(&mut self) {
        if let Some(rx) = &self.audit_rx {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    self.audit_rx = None;
                }
                Ok(Err(err)) => {
                    self.error = err;
                    self.audit_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.audit_rx = None;
                }
            }
        }
    }

    pub fn poll(&mut self) {
        self.poll_background_io();
        let mut disconnected = false;
        let mut should_cancel_batch = false;
        if let (Some(batch), Some(flow)) = (&self.active_batch, &mut self.flow) {
            loop {
                match batch.receiver.try_recv() {
                    Ok(result) => {
                        if result.status == HostStatus::AuthFailed {
                            if let Some(cid) = flow
                                .plan
                                .targets
                                .get(result.target_index)
                                .and_then(|target| target.profile.credential_id.as_deref())
                                .map(str::trim)
                                .filter(|id| !id.is_empty())
                            {
                                if !self
                                    .rejected_credential_ids
                                    .iter()
                                    .any(|existing| existing == cid)
                                {
                                    self.rejected_credential_ids.push(cid.to_owned());
                                }
                            }
                        }
                        if flow.record_result(result).is_some() {
                            should_cancel_batch = true;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if should_cancel_batch {
                batch.cancel.store(true, Ordering::Release);
            }
        }
        if let Some(flow) = &mut self.flow {
            let stage_finished = flow.finish_active_stage();
            let canary_waiting_for_batch = flow.prod_canary_ready_for_batch();
            if stage_finished || canary_waiting_for_batch || disconnected {
                if disconnected && !stage_finished && !canary_waiting_for_batch {
                    flow.finish_disconnected_stage(Instant::now());
                }
                self.active_batch = None;
            }
            if matches!(flow.phase, RunPhase::Done { .. }) {
                self.write_audit_once();
            }
        }
    }

    fn start_stage_batch(
        &mut self,
        indices: Vec<usize>,
        passwords: &HashMap<String, Zeroizing<String>>,
        passphrases: &HashMap<String, Zeroizing<String>>,
        transport: &TransportContext,
    ) {
        if indices.is_empty() {
            return;
        }
        if let Some(flow) = &self.flow {
            self.active_batch = Some(run_on_hosts::spawn_batch_with_context(
                &flow.plan,
                indices,
                passwords.clone(),
                passphrases.clone(),
                transport.clone(),
            ));
        }
    }

    fn poll_exports(&mut self, ctx: &egui::Context) {
        if let Some(task) = &mut self.export_task {
            if let Some(result) = task.poll(ctx) {
                self.export_task = None;
                match result {
                    Ok(true) => {
                        self.notice =
                            Some(crate::i18n::text("msg.6b4a5ee8aafac29a").into());
                    }
                    Ok(false) => {}
                    Err(error) => self.error = format!("{error:#}"),
                }
            }
        }
    }

    fn start_export(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::ViewportId,
        broker: &mut crate::file_picker_broker::Broker,
        format: ExportFormat,
    ) {
        let Some(flow) = self.flow.clone() else {
            return;
        };
        match RunExportTask::start(ctx, broker, viewport, format, flow) {
            Ok(task) => self.export_task = Some(task),
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        current_profiles_revision: u64,
        passwords: &HashMap<String, Zeroizing<String>>,
        passphrases: &HashMap<String, Zeroizing<String>>,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        let default_transport = TransportContext::default();
        self.show_with_transport_context(
            ctx,
            current_profiles_revision,
            passwords,
            passphrases,
            &default_transport,
            broker,
        );
    }

    pub fn show_with_transport_context(
        &mut self,
        ctx: &egui::Context,
        current_profiles_revision: u64,
        passwords: &HashMap<String, Zeroizing<String>>,
        passphrases: &HashMap<String, Zeroizing<String>>,
        transport: &TransportContext,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        let mut fallback = std::mem::take(&mut self.fallback_snippets);
        let _ = self.show_with_snippets(
            ctx,
            current_profiles_revision,
            passwords,
            passphrases,
            transport,
            broker,
            &mut fallback,
        );
        self.fallback_snippets = fallback;
    }

    pub fn show_with_snippets(
        &mut self,
        ctx: &egui::Context,
        current_profiles_revision: u64,
        passwords: &HashMap<String, Zeroizing<String>>,
        passphrases: &HashMap<String, Zeroizing<String>>,
        transport: &TransportContext,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
        snippets: &mut crate::saved_snippets::SnippetStoreController,
    ) -> RunOnHostsUiOutcome {
        let mut outcome = RunOnHostsUiOutcome::default();
        self.poll();
        self.poll_exports(ctx);
        if snippets.poll(Some(ctx)) {
            outcome.store_changed = true;
        }
        if let Some(message) = self.notice.take() {
            crate::ui_widgets::success_message(ctx, message);
        }
        if !self.visible {
            self.cancel_active_batch();
            return outcome;
        }
        let mut visible = self.visible;
        let mut close_clicked = false;
        let mut spawn_indices: Option<Vec<usize>> = None;
        let mut cancel_clicked = false;
        let mut export_mode: Option<ExportFormat> = None;
        let mut window_viewport = ctx.viewport_id();
        let is_running = self.is_running();
        let screen_rect = ctx.content_rect();
        let default_width = 920.0_f32.min((screen_rect.width() - 24.0_f32).max(280.0_f32));
        let default_height = 620.0_f32.min((screen_rect.height() - 24.0_f32).max(220.0_f32));

        crate::ui_dialogs::Window::new("msg.dd43b61dc7167a31")
            .id(egui::Id::unique("run-on-hosts-window"))
            .independent(true)
            .open(&mut visible)
            .default_size([default_width, default_height])
            .resizable(true)
            .collapsible(false)
            .body_scroll(true)
            .show(ctx, |ui| {
                window_viewport = ui.ctx().viewport_id();
                let allow_ssh = crate::enterprise_policy::current().allow_ssh;
                if !allow_ssh {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text("msg.c1412715ab2ece66"),
                    );
                }

                let Some(flow) = &mut self.flow else {
                    ui.weak(crate::i18n::text("msg.3228a135ba76133b"));
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        close_clicked = ui
                            .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                            .clicked();
                    });
                    return;
                };

                let profiles_changed = flow.plan.changed_since(current_profiles_revision);
                if profiles_changed {
                    ui.colored_label(
                        egui::Color32::LIGHT_RED,
                        crate::i18n::text(
                            "msg.608b77433c982b8d",
                        ),
                    );
                }

                ui.horizontal_wrapped(|ui| {
                    ui.strong(phase_title(&flow.phase));
                    ui.separator();
                    ui.small(crate::tr_format!(
                        "msg.960216f816c0c0e3",
                        total = flow.plan.targets.len(),
                        non_prod = flow.plan.non_prod_count(),
                        prod = flow.plan.prod_count()
                    ));
                    if flow.plan.deduplicated_count > 0 {
                        ui.small(crate::tr_format!(
                            "msg.eaa58511b2f8cc52",
                            count = flow.plan.deduplicated_count
                        ));
                    }
                });
                crate::ui_widgets::error_notification(ui, &self.error);
                ui.separator();

                enum PhaseKind {
                    Compose,
                    Preview,
                    Running,
                    Dwell,
                    ProdConfirm,
                    Done,
                }
                let phase_kind = match &flow.phase {
                    RunPhase::Compose => PhaseKind::Compose,
                    RunPhase::Preview => PhaseKind::Preview,
                    RunPhase::NonProdCanary
                    | RunPhase::NonProdBatch
                    | RunPhase::ProdCanary
                    | RunPhase::ProdBatch => PhaseKind::Running,
                    RunPhase::Dwell { .. } => PhaseKind::Dwell,
                    RunPhase::ProdConfirm { .. } => PhaseKind::ProdConfirm,
                    RunPhase::Done { .. } => PhaseKind::Done,
                };

                match phase_kind {
                    PhaseKind::Compose => {
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::text(
                                "msg.11f1f12d55981b53",
                            ));
                            if ui
                                .small_button(crate::i18n::text(
                                    "msg.4ced0a9e05b5cbac",
                                ))
                                .clicked()
                            {
                                self.snippet_picker_open = !self.snippet_picker_open;
                            }
                        });
                        if self.snippet_picker_open {
                            let snippet_ctx = crate::saved_snippets::SnippetContext {
                                host: None,
                                port: None,
                                cwd: None,
                                selection: None,
                                in_running_process_osc133c: false,
                                is_prod: flow.plan.prod_count() > 0,
                            };
                            ui.group(|ui| {
                                if let Some(action) = self.snippet_ui.show_with_targets(
                                    ui,
                                    snippets,
                                    &snippet_ctx,
                                    &[],
                                    crate::saved_snippets::SnippetUiMode::RunOnHostsPicker,
                                ) {
                                    match action {
                                        crate::saved_snippets::SnippetUiAction::ApplyPlanTemplate {
                                            template,
                                            ..
                                        } => {
                                            flow.plan.command = template;
                                            flow.plan.target_commands.clear();
                                            self.snippet_picker_open = false;
                                            self.error.clear();
                                        }
                                        crate::saved_snippets::SnippetUiAction::ApplyCommand(cmd) => {
                                            flow.plan.command = cmd;
                                            flow.plan.target_commands.clear();
                                            self.snippet_picker_open = false;
                                            self.error.clear();
                                        }
                                        crate::saved_snippets::SnippetUiAction::Insert(ins) => {
                                            flow.plan.command = ins.payload;
                                            flow.plan.target_commands.clear();
                                            self.snippet_picker_open = false;
                                            self.error.clear();
                                        }
                                        crate::saved_snippets::SnippetUiAction::OpenLibrary => {
                                            outcome.open_snippet_library = true;
                                        }
                                        crate::saved_snippets::SnippetUiAction::SelectTarget(_) => {}
                                    }
                                }
                                if self.snippet_ui.take_store_dirty() {
                                    outcome.store_changed = true;
                                }
                            });
                        }
                        crate::ui_widgets::pasteable_multiline_with_id(
                            ui,
                            ui.next_auto_id(),
                            egui::TextEdit::multiline(&mut flow.plan.command)
                                .desired_rows(4)
                                .desired_width(f32::INFINITY)
                                .code_editor()
                                .hint_text("uptime && df -h /"),
                        );
                        ui.horizontal_wrapped(|ui| {
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.d92dae9029a1e85c"),
                            );
                            let mut conc = flow.plan.concurrency;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut conc)
                                        .range(MIN_CONCURRENCY..=MAX_CONCURRENCY),
                                )
                                .changed()
                            {
                                flow.plan.set_concurrency(conc);
                            }
                            ui.separator();
                            crate::ui_widgets::field_label(
                                ui,
                                crate::i18n::text("msg.62afa62cc0840939"),
                            );
                            let mut timeout = flow.plan.timeout_secs;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut timeout)
                                        .range(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS),
                                )
                                .changed()
                            {
                                flow.plan.set_timeout_secs(timeout);
                            }
                        });
                        ui.checkbox(
                            &mut flow.plan.stop_on_first_error,
                            crate::i18n::text("msg.110764a18d1641a4"),
                        );
                        ui.small(crate::i18n::text(
                            "msg.dc65270c75818392",
                        ));
                        crate::ui_widgets::dialog_actions(ui, |ui| {
                            close_clicked = ui
                                .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                                .clicked();
                            let ready = allow_ssh
                                && !profiles_changed
                                && !flow.plan.targets.is_empty()
                                && !flow.plan.command.trim().is_empty();
                            if crate::ui_widgets::primary_enabled(
                                ui,
                                crate::i18n::text("msg.32060a34f5be5747"),
                                ready,
                            )
                            .clicked()
                            {
                                match flow.enter_preview(current_profiles_revision) {
                                    Ok(()) => self.error.clear(),
                                    Err(err) => self.error = err.to_string(),
                                }
                            }
                        });
                    }
                    PhaseKind::Preview => {
                        ui.label(crate::i18n::text("msg.051419b7837409ff"));
                        ui.group(|ui| {
                            ui.set_width(ui.available_width());
                            ui.monospace(&flow.plan.command);
                        });
                        let has_diffs = flow.plan.has_per_target_differences();
                        if has_diffs {
                            ui.colored_label(
                                egui::Color32::from_rgb(235, 195, 85),
                                crate::i18n::text("msg.30245237bad8ee02"),
                            );
                        }
                        ui.label(crate::i18n::text("msg.543695278a64589d"));
                        let preview_list_height =
                            (ui.available_height() - 56.0_f32).clamp(80.0_f32, 240.0_f32);
                        let baseline_cmd = flow.plan.command_for_target(0).to_owned();
                        egui::ScrollArea::vertical()
                            .id_salt("run-on-hosts-preview-list")
                            .max_height(preview_list_height)
                            .show(ui, |ui| {
                                for (idx, target) in flow.plan.targets.iter().enumerate() {
                                    let resolved = flow.plan.command_for_target(idx);
                                    let differs = has_diffs && idx > 0 && resolved != baseline_cmd;
                                    ui.horizontal_wrapped(|ui| {
                                        if target.is_prod {
                                            ui.colored_label(egui::Color32::LIGHT_RED, "[PROD]");
                                        } else if !target.environment.is_empty() {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(130, 195, 145),
                                                format!("[{}]", target.environment),
                                            );
                                        }
                                        ui.label(target.display_label());
                                        if differs {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(235, 195, 85),
                                                crate::i18n::text("msg.8383b31dc4e429c9"),
                                            );
                                        }
                                    });
                                    if has_diffs {
                                        ui.indent(("run-on-target-cmd", idx), |ui| {
                                            ui.monospace(resolved);
                                        });
                                    }
                                }
                            });
                        crate::ui_widgets::dialog_actions(ui, |ui| {
                            if ui.button(crate::i18n::text("msg.1a9fb1f3cf8e189a")).clicked() {
                                let _ = flow.back_to_compose();
                            }
                            let label = if flow.plan.has_non_prod() {
                                crate::i18n::text("msg.585e185230f8726f")
                            } else {
                                crate::i18n::text("msg.a1bf51324be5cc02")
                            };
                            if crate::ui_widgets::primary_enabled(
                                ui,
                                label,
                                allow_ssh && !profiles_changed,
                            )
                            .clicked()
                            {
                                match flow.start_from_preview(current_profiles_revision) {
                                    Ok(indices) => {
                                        self.error.clear();
                                        if !indices.is_empty() {
                                            spawn_indices = Some(indices);
                                        }
                                    }
                                    Err(err) => self.error = err.to_string(),
                                }
                            }
                        });
                    }
                    PhaseKind::Running => {
                        let (done, total) = flow.active_progress();
                        let frac = if total == 0 {
                            0.0_f32
                        } else {
                            (done as f32 / total as f32).clamp(0.0_f32, 1.0_f32)
                        };
                        ui.add(egui::ProgressBar::new(frac).text(format!("{done} / {total}")));
                        if is_running {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(crate::i18n::text("msg.52af6aa9b3cffe12"));
                            });
                            ctx.request_repaint_after(Duration::from_millis(80));
                        }
                        show_grouped_results(ui, &flow.results, &mut self.selected_group);
                        crate::ui_widgets::dialog_actions(ui, |ui| {
                            if (is_running || flow.prod_canary_ready_for_batch())
                                && ui.button(crate::i18n::text("msg.3396400da0c46e24")).clicked()
                            {
                                cancel_clicked = true;
                            }
                            if flow.prod_canary_ready_for_batch() {
                                if crate::ui_widgets::primary_enabled(
                                    ui,
                                    crate::i18n::text("msg.088010d5ceca2ca2"),
                                    allow_ssh && !profiles_changed,
                                )
                                .clicked()
                                {
                                    match flow.start_prod_batch(current_profiles_revision) {
                                        Ok(indices) => {
                                            self.error.clear();
                                            spawn_indices = Some(indices);
                                        }
                                        Err(err) => self.error = err.to_string(),
                                    }
                                }
                            }
                        });
                    }
                    PhaseKind::Dwell => {
                        let remaining = flow.dwell_remaining_at(Instant::now());
                        let ready = remaining.is_zero() && allow_ssh && !profiles_changed;
                        if !remaining.is_zero() {
                            ui.colored_label(
                                egui::Color32::from_rgb(235, 195, 85),
                                crate::tr_format!(
                                    "msg.3fbe62cb32c444a7",
                                    secs = format!("{:.1}", remaining.as_secs_f32())
                                ),
                            );
                            ctx.request_repaint_after(Duration::from_millis(50));
                        } else {
                            ui.colored_label(
                                egui::Color32::from_rgb(100, 210, 130),
                                crate::i18n::text(
                                    "msg.c278d985f4402ee5",
                                ),
                            );
                        }
                        show_grouped_results(ui, &flow.results, &mut self.selected_group);
                        crate::ui_widgets::dialog_actions(ui, |ui| {
                            if ui.button(crate::i18n::text("msg.3396400da0c46e24")).clicked() {
                                cancel_clicked = true;
                            }
                            let next_label = if flow.plan.non_prod_count() > 1 {
                                crate::i18n::text("msg.4853ace3023204ed")
                            } else if flow.plan.has_prod() {
                                crate::i18n::text("msg.a1bf51324be5cc02")
                            } else {
                                crate::i18n::text("msg.8be2bbf39a833998")
                            };
                            if crate::ui_widgets::primary_enabled(ui, next_label, ready).clicked() {
                                match flow.advance_from_dwell(current_profiles_revision) {
                                    Ok(indices) => {
                                        self.error.clear();
                                        if !indices.is_empty() {
                                            spawn_indices = Some(indices);
                                        }
                                    }
                                    Err(err) => self.error = err.to_string(),
                                }
                            }
                        });
                    }
                    PhaseKind::ProdConfirm => {
                        let prod_indices = flow.plan.prod_indices();
                        let prod_count = prod_indices.len();
                        ui.colored_label(
                            egui::Color32::LIGHT_RED,
                            crate::tr_format!("msg.f5b608c2a6da07b0", count = prod_count),
                        );
                        if prod_count <= PROD_CHECKBOX_LIMIT {
                            let mut to_toggle = Vec::new();
                            let confirmed_snapshot = match &flow.phase {
                                RunPhase::ProdConfirm {
                                    confirmed_hosts, ..
                                } => confirmed_hosts.clone(),
                                _ => Default::default(),
                            };
                            for &idx in &prod_indices {
                                let target = &flow.plan.targets[idx];
                                let id = target.display_id();
                                let mut checked = confirmed_snapshot.contains(&id);
                                if ui
                                    .checkbox(&mut checked, format!("[PROD] {}", target.display_label()))
                                    .changed()
                                {
                                    to_toggle.push(id);
                                }
                            }
                            for id in to_toggle {
                                flow.toggle_prod_host_confirm(&id);
                            }
                        } else {
                            let prompt_label = crate::tr_format!(
                                "msg.44336c254e61013a",
                                count = prod_count
                            );
                            let caption_width =
                                crate::ui_widgets::measure_caption_width(ui, &[&prompt_label]);
                            let mut typed_value = match &flow.phase {
                                RunPhase::ProdConfirm { typed_count, .. } => typed_count.clone(),
                                _ => String::new(),
                            };
                            let mut field_opt = None;
                            crate::ui_widgets::connection_field_with_width(
                                ui,
                                &prompt_label,
                                caption_width,
                                |ui| {
                                    field_opt = Some(
                                        crate::ui_widgets::pasteable_singleline_with_id(
                                            ui,
                                            ui.next_auto_id(),
                                            egui::TextEdit::singleline(&mut typed_value)
                                                .desired_width(f32::INFINITY)
                                                .char_limit(16),
                                        ),
                                    );
                                },
                            );
                            if let Some(field) = field_opt {
                                if field.changed() {
                                    flow.set_prod_confirm_count(typed_value);
                                }
                                if field.has_focus() {
                                    let _ = ui.input_mut(|input| {
                                        input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                                    });
                                }
                            }
                        }
                        let can_launch = flow.can_proceed_to_prod(current_profiles_revision);
                        crate::ui_widgets::dialog_actions(ui, |ui| {
                            if ui.button(crate::i18n::text("msg.8fbe9b75cbdfbfa6")).clicked() {
                                cancel_clicked = true;
                            }
                            if crate::ui_widgets::primary_enabled(
                                ui,
                                crate::i18n::text("msg.269fb62d4b34c216"),
                                can_launch,
                            )
                            .clicked()
                            {
                                match flow.start_prod_canary(current_profiles_revision) {
                                    Ok(indices) => {
                                        self.error.clear();
                                        spawn_indices = Some(indices);
                                    }
                                    Err(err) => self.error = err.to_string(),
                                }
                            }
                        });
                    }
                    PhaseKind::Done => {
                        if let Some(reason) = flow.aborted_reason() {
                            ui.colored_label(
                                egui::Color32::LIGHT_RED,
                                abort_reason_text(reason),
                            );
                        } else {
                            ui.colored_label(
                                egui::Color32::from_rgb(100, 210, 130),
                                crate::i18n::text("msg.381fb356dcea5b9a"),
                            );
                        }
                        show_grouped_results(ui, &flow.results, &mut self.selected_group);
                        let export_allowed =
                            crate::enterprise_policy::current().allow_connection_export
                                && broker.is_some()
                                && self.export_task.is_none()
                                && !flow.results.is_empty();
                        crate::ui_widgets::dialog_actions(ui, |ui| {
                            if ui
                                .add_enabled(
                                    export_allowed,
                                    egui::Button::new(crate::i18n::text("msg.361d70696aab9702")),
                                )
                                .clicked()
                            {
                                export_mode = Some(ExportFormat::Json);
                            }
                            if ui
                                .add_enabled(
                                    export_allowed,
                                    egui::Button::new(crate::i18n::text("msg.ccc5df495601aae9")),
                                )
                                .clicked()
                            {
                                export_mode = Some(ExportFormat::Tsv);
                            }
                            if ui
                                .add_enabled(
                                    export_allowed,
                                    egui::Button::new(crate::i18n::text("msg.fe3fa97fb1a261fa")),
                                )
                                .clicked()
                            {
                                export_mode = Some(ExportFormat::Xlsx);
                            }
                            close_clicked = ui
                                .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                                .clicked();
                        });
                    }
                }
            });

        if cancel_clicked {
            self.cancel_active_batch();
            if let Some(flow) = &mut self.flow {
                flow.cancel();
            }
            self.write_audit_once();
        }
        if let Some(indices) = spawn_indices {
            self.start_stage_batch(indices, passwords, passphrases, transport);
        }
        if let (Some(mode), Some(broker)) = (export_mode, broker.as_deref_mut()) {
            self.start_export(ctx, window_viewport, broker, mode);
        }
        if close_clicked {
            visible = false;
        }
        if !visible {
            self.cancel_active_batch();
        }
        self.visible = visible;
        outcome
    }
}

#[derive(Clone, Copy)]
enum ExportFormat {
    Json,
    Tsv,
    Xlsx,
}

impl ExportFormat {
    fn id(self) -> &'static str {
        match self {
            Self::Json => "run-on-hosts-json-export",
            Self::Tsv => "run-on-hosts-tsv-export",
            Self::Xlsx => "run-on-hosts-xlsx-export",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Tsv => "tsv",
            Self::Xlsx => "xlsx",
        }
    }

    fn filter_label(self) -> &'static str {
        match self {
            Self::Json => "JSON",
            Self::Tsv => "TSV",
            Self::Xlsx => "XLSX",
        }
    }
}

struct RunExportTask {
    owner: crate::ui_dialogs::OwnerIdentity,
    format: ExportFormat,
    picker: Option<crate::file_picker_broker::Ticket>,
    flow: Option<RunFlow>,
    receiver: Option<Receiver<anyhow::Result<bool>>>,
    cancelled: Arc<AtomicBool>,
}

impl RunExportTask {
    fn start(
        ctx: &egui::Context,
        broker: &mut crate::file_picker_broker::Broker,
        viewport: egui::ViewportId,
        format: ExportFormat,
        flow: RunFlow,
    ) -> anyhow::Result<Self> {
        let owner = crate::ui_dialogs::owner_identity(ctx, viewport)
            .ok_or_else(|| anyhow::anyhow!(crate::i18n::text("msg.cc993a7d4be5ccd4")))?;
        broker.activate_owner(owner);
        let extension = format.extension();
        let request = crate::file_picker::Request {
            id: egui::Id::unique(format.id()),
            owner: viewport,
            title: None,
            mode: crate::file_picker::Mode::SaveFile,
            directory: directories::BaseDirs::new()
                .map(|dirs| dirs.home_dir().to_path_buf())
                .unwrap_or_default(),
            suggested_name: format!("run-on-hosts.{extension}").into(),
            filters: vec![crate::file_picker::Filter {
                label: format.filter_label(),
                extensions: vec![extension.into()],
            }],
        };
        let picker = broker
            .client()
            .submit(request, owner)
            .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.cc993a7d4be5ccd4")))?;
        Ok(Self {
            owner,
            format,
            picker: Some(picker),
            flow: Some(flow),
            receiver: None,
            cancelled: Arc::new(AtomicBool::new(false)),
        })
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<anyhow::Result<bool>> {
        if !crate::ui_dialogs::owner_identity_live(ctx, self.owner) {
            self.cancelled.store(true, Ordering::Release);
            return Some(Ok(false));
        }
        if let Some(picker) = &self.picker {
            if let Some(reply) = picker.try_take() {
                self.picker = None;
                match reply {
                    crate::file_picker_broker::Reply::Cancelled => return Some(Ok(false)),
                    crate::file_picker_broker::Reply::Failed(error) => {
                        return Some(Err(anyhow::anyhow!("{error}")))
                    }
                    crate::file_picker_broker::Reply::Selected(selection) => {
                        let Some(path) = selection.paths.into_iter().next() else {
                            return Some(Ok(false));
                        };
                        let Some(flow) = self.flow.take() else {
                            return Some(Ok(false));
                        };
                        let overwrite_confirmed = selection.overwrite_confirmed;
                        let format = self.format;
                        let cancel = self.cancelled.clone();
                        let repaint = ctx.clone();
                        let (send, receive) = mpsc::channel();
                        let started = thread::Builder::new()
                            .name("quasar-run-on-export".into())
                            .spawn(move || {
                                let result = write_run_export(
                                    &path,
                                    &flow,
                                    format,
                                    overwrite_confirmed,
                                    &cancel,
                                );
                                let _ = send.send(result);
                                repaint.request_repaint();
                            });
                        if let Err(error) = started {
                            return Some(Err(error.into()));
                        }
                        self.receiver = Some(receive);
                    }
                }
            }
        }
        if let Some(receiver) = &self.receiver {
            match receiver.try_recv() {
                Ok(result) => return Some(result),
                Err(TryRecvError::Disconnected) => {
                    return Some(Err(anyhow::anyhow!(crate::i18n::text(
                        "msg.338fa715e4c37d54"
                    ))))
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        None
    }
}

impl Drop for RunExportTask {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

fn export_parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn persist_new_staged(staged: &Path, destination: &Path, cancel: &AtomicBool) -> anyhow::Result<bool> {
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    crate::export_file::validate(destination)?;
    let parent = export_parent_dir(destination);
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut std::fs::File::open(staged)?, &mut file)?;
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    file.as_file().sync_all()?;
    file.persist_noclobber(destination).map_err(|e| e.error)?;
    Ok(true)
}

fn publish_existing_staged(
    staged: &Path,
    destination: &Path,
    cancel: &AtomicBool,
) -> anyhow::Result<bool> {
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let parent = export_parent_dir(destination);
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut std::fs::File::open(staged)?, &mut file)?;
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    crate::export_file::publish(file, destination)?;
    Ok(true)
}

fn write_run_export(
    path: &Path,
    flow: &RunFlow,
    format: ExportFormat,
    overwrite_confirmed: bool,
    cancel: &AtomicBool,
) -> anyhow::Result<bool> {
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    let parent = export_parent_dir(path);
    match format {
        ExportFormat::Json => {
            if overwrite_confirmed {
                run_on_hosts::export_json(path, flow)?;
                Ok(true)
            } else {
                crate::export_file::validate(path)?;
                if path.try_exists()? {
                    anyhow::bail!(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        path.display().to_string(),
                    ));
                }
                let temp = tempfile::tempdir_in(parent)?;
                let staged = temp.path().join("export.json");
                run_on_hosts::export_json(&staged, flow)?;
                persist_new_staged(&staged, path, cancel)
            }
        }
        ExportFormat::Tsv => {
            if overwrite_confirmed {
                run_on_hosts::export_tsv(path, flow)?;
                Ok(true)
            } else {
                crate::export_file::validate(path)?;
                if path.try_exists()? {
                    anyhow::bail!(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        path.display().to_string(),
                    ));
                }
                let temp = tempfile::tempdir_in(parent)?;
                let staged = temp.path().join("export.tsv");
                run_on_hosts::export_tsv(&staged, flow)?;
                persist_new_staged(&staged, path, cancel)
            }
        }
        ExportFormat::Xlsx => {
            if overwrite_confirmed {
                let temp = tempfile::tempdir_in(parent)?;
                let staged = temp.path().join("export.xlsx");
                run_on_hosts::export_xlsx(&staged, flow)?;
                publish_existing_staged(&staged, path, cancel)
            } else {
                run_on_hosts::export_xlsx(path, flow)?;
                crate::export_file::success();
                Ok(true)
            }
        }
    }
}

fn phase_title(phase: &RunPhase) -> &'static str {
    match phase {
        RunPhase::Compose => crate::i18n::text("msg.dfbeeaf689916bbd"),
        RunPhase::Preview => crate::i18n::text("msg.0e42b0da767686df"),
        RunPhase::NonProdCanary => crate::i18n::text("msg.20debeba17bec411"),
        RunPhase::Dwell { .. } => crate::i18n::text("msg.b30c5acfa1f7a859"),
        RunPhase::NonProdBatch => crate::i18n::text("msg.bd19f4878c16064a"),
        RunPhase::ProdConfirm { .. } => crate::i18n::text("msg.5ae8d2a08d445940"),
        RunPhase::ProdCanary => crate::i18n::text("msg.76993de029a65153"),
        RunPhase::ProdBatch => crate::i18n::text("msg.51e4aebbab5d5a76"),
        RunPhase::Done { .. } => crate::i18n::text("msg.094366777d74047a"),
    }
}

fn abort_reason_text(reason: &AbortReason) -> String {
    match reason {
        AbortReason::UserCancelled => crate::i18n::text("msg.af976b687902cbf4").into(),
        AbortReason::ProfilesChanged => crate::i18n::text(
            "msg.608b77433c982b8d",
        )
        .into(),
        AbortReason::PolicyDisallowed => {
            crate::i18n::text("msg.c1412715ab2ece66").into()
        }
        AbortReason::CanaryFailed { host } => {
            crate::tr_format!("msg.d7759315ded53b3e", host = host)
        }
        AbortReason::FirstErrorStop { host } => {
            crate::tr_format!("msg.38a2b72b2799103b", host = host)
        }
        AbortReason::AuthLockoutProtection {
            consecutive_auth_failures,
        } => crate::tr_format!("msg.c47d868289018f38", count = consecutive_auth_failures),
    }
}

fn show_grouped_results(
    ui: &mut egui::Ui,
    results: &[run_on_hosts::HostResult],
    selected_group: &mut usize,
) {
    if results.is_empty() {
        return;
    }
    let groups = run_on_hosts::group_results(results);
    if *selected_group >= groups.len() {
        *selected_group = 0;
    }
    ui.separator();
    let area_height = (ui.available_height() - 56.0_f32).max(96.0_f32);
    if ui.available_width() >= 680.0_f32 {
        crate::ui_widgets::resizable_columns(ui, "run-on-results", 2, |columns| {
            show_groups_list(&mut columns[0], &groups, selected_group, area_height);
            show_group_detail(&mut columns[1], &groups, *selected_group, area_height);
        });
    } else {
        show_groups_list(ui, &groups, selected_group, 120.0_f32);
        ui.separator();
        show_group_detail(ui, &groups, *selected_group, 140.0_f32);
    }
}

fn show_groups_list(
    ui: &mut egui::Ui,
    groups: &[run_on_hosts::ResultGroup],
    selected_group: &mut usize,
    max_height: f32,
) {
    ui.strong(crate::tr_format!(
        "msg.2a613e669fd7e8be",
        count = groups.len()
    ));
    egui::ScrollArea::vertical()
        .id_salt("run-on-groups-list")
        .max_height(max_height)
        .show(ui, |ui| {
            for group in groups {
                let code_text = group
                    .exit_code
                    .map(|c| format!("exit {c}"))
                    .unwrap_or_else(|| group.status.label().to_owned());
                let badge = if group.is_baseline {
                    crate::i18n::text("msg.f0994838fe0745b6")
                } else {
                    crate::i18n::text("msg.3f0fe144c412947b")
                };
                let label = format!(
                    "[{badge}] {} · {code_text}",
                    crate::tr_format!("msg.e87042262da128df", count = group.hosts.len())
                );
                let selected = *selected_group == group.group_id;
                if ui.selectable_label(selected, label).clicked() {
                    *selected_group = group.group_id;
                }
            }
        });
}

fn show_group_detail(
    ui: &mut egui::Ui,
    groups: &[run_on_hosts::ResultGroup],
    selected_group: usize,
    max_height: f32,
) {
    let Some(group) = groups.get(selected_group) else {
        return;
    };
    let baseline = &groups[0];
    ui.strong(crate::tr_format!(
        "msg.b719c7b8baefa457",
        count = group.hosts.len()
    ));
    egui::ScrollArea::vertical()
        .id_salt("run-on-group-detail")
        .max_height(max_height)
        .show(ui, |ui| {
            ui.small(group.hosts.join(", "));
            ui.separator();
            if group.is_baseline {
                let text = run_on_hosts::combined_group_output(group);
                if text.is_empty() {
                    ui.weak(crate::i18n::text("msg.1225d7dd8eb07bf0"));
                } else {
                    ui.monospace(text);
                }
            } else {
                ui.label(crate::i18n::text("msg.e931bb38b08c892d"));
                let diff = run_on_hosts::diff_group_against_baseline(baseline, group);
                for line in diff {
                    let (prefix, color) = match line.tag {
                        DiffTag::Equal => (" ", ui.visuals().weak_text_color()),
                        DiffTag::Delete => ("-", egui::Color32::LIGHT_RED),
                        DiffTag::Insert => ("+", egui::Color32::from_rgb(100, 210, 130)),
                    };
                    ui.colored_label(
                        color,
                        egui::RichText::new(format!("{prefix} {}", line.text)).monospace(),
                    );
                }
            }
        });
}


