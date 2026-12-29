use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

use egui::{Context, InputState, Key};
use troy_model::{CollectorEntry, DiskInfo, MotionPreset, NodeFlags, NodeId, RichError, ThemeMode};
use troy_platform::{
    export_collector_to_xlsx, BackupSourceItem, DeleteMode, DeletionService, FileManagerBridge,
    JanitorRecoveryReport, MotionPreferencesProvider, PreviewProvider, RestoreRequest,
    RestoreSource, SystemPathsPolicy, TaskQueueManager, TrashProvider, VolumeMonitor,
};
use troy_state::{
    map_shortcut, AppState, KeyCode, Modifiers, RepaintSchedule, ShortcutAction, ShortcutEffect,
    ToastMessage,
};

use crate::backup_ui::{
    show_backup_dialog_with_host, show_cancel_all_confirm_dialog_with_strings,
    show_task_queue_overlay_with_context, BackupDialogOutcome, BackupDialogState,
    CancelAllConfirmOutcome, OwnerFilterAction, TaskOverlayContext, TaskQueueAction,
};
use crate::chrome::{
    show_failure_history_with_strings, show_notice_banner_with_strings,
    show_quick_preview_with_host, show_recovery_banner_with_strings,
    show_shutdown_confirm_dialog_with_strings, show_shutdown_progress_dialog_with_strings,
    show_toast_and_error_with_strings, show_toolbar_with_config, ChromeAction, ShutdownChoice,
    ShutdownConfirmState, ShutdownMode,
};
use crate::collector::{
    show_collector_with_options, show_delete_confirm_dialog_with_options, CollectorAction,
    CollectorOptions, DeleteConfirmOutcome,
};
use crate::host::{rich_error_message, RemoteDestinationSelection, TroyUiHostConfig};
use crate::overview::{
    overview_with_options, show_network_folder_dialog_with_options, NetworkFolderConnectFn,
    NetworkFolderDialogOutcome, NetworkFolderDialogState, OverviewAction, OverviewOptions,
};
use crate::restore_ui::{
    show_restore_dialog_with_strings, RestoreDialogOutcome, RestoreDialogState,
};
use crate::scanning::{show_scanning_with_config, ScanningAction};
use crate::sidebar::{show_sidebar_with_policy_and_strings, SidebarAction};
use crate::sunburst_view::{SunburstAction, SunburstRenderer};
use crate::theme::{apply_theme, resolve_palette};

pub struct UiServices {
    pub policy: Arc<dyn SystemPathsPolicy>,
    pub deletion: DeletionService,
    pub trash: Arc<dyn TrashProvider>,
    pub volumes: Box<dyn VolumeMonitor>,
    pub file_manager: Box<dyn FileManagerBridge>,
    pub preview: Box<dyn PreviewProvider>,
    pub motion_prefs: Box<dyn MotionPreferencesProvider>,
}

pub type ScanRequestCallback = Box<dyn FnMut(PathBuf, String, bool, bool)>;
pub type PickSaveXlsxCallback = Box<dyn FnMut(&str) -> Option<PathBuf>>;
pub type BackupDirChangeCallback = Box<dyn FnMut(Option<&Path>)>;
pub type TaskQueuePosChangeCallback = Box<dyn FnMut(Option<[f32; 2]>)>;
pub type TableColWidthsChangeCallback = Box<dyn FnMut([Option<f32>; 6])>;
pub type StopAndShowPartialCallback = Box<dyn FnMut(u64)>;
pub type RemoteBackupConfirmCallback = Box<
    dyn FnMut(troy_platform::BackupRequest, RemoteDestinationSelection) -> Result<u64, RichError>,
>;
pub type SubtreeRescanCallback = Box<dyn FnMut(u64, NodeId, PathBuf, bool)>;
pub type RestoreRequestCallback = Box<dyn FnMut(RestoreRequest) -> Result<u64, RichError>>;
pub type RetryFailedItemsCallback = Box<dyn FnMut(String, Vec<PathBuf>) -> Result<u64, RichError>>;
pub type OpenLogsDirCallback = Box<dyn FnMut()>;
pub type ShutdownChoiceCallback = Box<dyn FnMut(ShutdownChoice)>;
pub type ScanCancelledCallback = Box<dyn FnMut(u64)>;

const VOLUME_REFRESH_MIN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);

struct SharedVolumeMonitor(Arc<dyn VolumeMonitor>);

impl VolumeMonitor for SharedVolumeMonitor {
    fn list_volumes(&self) -> Vec<DiskInfo> {
        self.0.list_volumes()
    }
}

pub struct TroyUiApp {
    pub state: AppState,
    pub services: UiServices,
    pub sunburst: SunburstRenderer,
    pub host_config: TroyUiHostConfig,
    pub last_schedule: RepaintSchedule,
    pub delete_mode: DeleteMode,
    pub system_dark: bool,
    pub on_scan_request: Option<ScanRequestCallback>,
    pub on_navigate_parent: Option<Box<dyn FnMut()>>,
    pub on_navigate_root: Option<Box<dyn FnMut()>>,
    pub on_stop_and_show_partial: Option<StopAndShowPartialCallback>,
    pub on_request_index_owners: Option<Box<dyn FnMut()>>,
    pub on_remote_backup_confirm: Option<RemoteBackupConfirmCallback>,
    pub on_subtree_rescan_request: Option<SubtreeRescanCallback>,
    pub on_restore_request: Option<RestoreRequestCallback>,
    pub on_retry_failed_items: Option<RetryFailedItemsCallback>,
    pub on_open_logs_dir: Option<OpenLogsDirCallback>,
    pub on_shutdown_choice: Option<ShutdownChoiceCallback>,
    pub on_scan_cancelled: Option<ScanCancelledCallback>,
    pub pick_folder: Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    pub connect_network_folder: Option<NetworkFolderConnectFn>,
    pub pick_save_xlsx: Option<PickSaveXlsxCallback>,
    pub on_theme_change: Option<Box<dyn FnMut(ThemeMode)>>,
    pub last_backup_dir: Option<PathBuf>,
    pub on_backup_dir_change: Option<BackupDirChangeCallback>,
    pub task_queue_pos: Option<[f32; 2]>,
    pub on_task_queue_pos_change: Option<TaskQueuePosChangeCallback>,
    pub on_table_col_widths_change: Option<TableColWidthsChangeCallback>,
    pub backup_dialog: Option<BackupDialogState>,
    pub network_folder_dialog: Option<NetworkFolderDialogState>,
    pub last_network_folder: Option<String>,
    pub confirm_delete_dialog: bool,
    pub external_modal_active: bool,
    pub confirm_cancel_all_paused: Option<Vec<u64>>,
    pub task_queue: Option<TaskQueueManager>,
    pub task_queue_expanded: bool,
    pub restore_dialog: Option<RestoreDialogState>,
    pub shutdown_confirm: Option<ShutdownConfirmState>,
    pub shutdown_mode: ShutdownMode,
    pub crash_recovery_report: Option<JanitorRecoveryReport>,
    pub startup_notice: Option<String>,
    overview_progress: f32,
    shared_volumes: Arc<dyn VolumeMonitor>,
    volume_rx: Option<Receiver<Vec<DiskInfo>>>,
    last_volume_refresh: Option<std::time::Instant>,
    shutdown_close_sent: bool,
}

impl TroyUiApp {
    #[must_use]
    pub fn new(mut services: UiServices) -> Self {
        let preset = services.motion_prefs.detect_preset();
        let mut state = AppState::new(preset);
        state.refresh_volumes(services.volumes.as_ref());
        let placeholder: Box<dyn VolumeMonitor> =
            Box::new(troy_platform::MockVolumeMonitor::new(Vec::new()));
        let shared_volumes: Arc<dyn VolumeMonitor> =
            Arc::from(std::mem::replace(&mut services.volumes, placeholder));
        services.volumes = Box::new(SharedVolumeMonitor(Arc::clone(&shared_volumes)));
        Self {
            state,
            services,
            sunburst: SunburstRenderer::new(),
            host_config: TroyUiHostConfig::default(),
            last_schedule: RepaintSchedule::None,
            delete_mode: DeleteMode::Permanent,
            system_dark: true,
            on_scan_request: None,
            on_navigate_parent: None,
            on_navigate_root: None,
            on_stop_and_show_partial: None,
            on_request_index_owners: None,
            on_remote_backup_confirm: None,
            on_subtree_rescan_request: None,
            on_restore_request: None,
            on_retry_failed_items: None,
            on_open_logs_dir: None,
            on_shutdown_choice: None,
            on_scan_cancelled: None,
            pick_folder: None,
            connect_network_folder: None,
            pick_save_xlsx: None,
            on_theme_change: None,
            last_backup_dir: None,
            on_backup_dir_change: None,
            task_queue_pos: None,
            on_task_queue_pos_change: None,
            on_table_col_widths_change: None,
            backup_dialog: None,
            network_folder_dialog: None,
            last_network_folder: None,
            confirm_delete_dialog: false,
            external_modal_active: false,
            confirm_cancel_all_paused: None,
            task_queue: None,
            task_queue_expanded: true,
            restore_dialog: None,
            shutdown_confirm: None,
            shutdown_mode: ShutdownMode::Running,
            crash_recovery_report: None,
            startup_notice: None,
            overview_progress: 0.0,
            shared_volumes,
            volume_rx: None,
            last_volume_refresh: None,
            shutdown_close_sent: false,
        }
    }

    pub fn set_crash_recovery_report(&mut self, report: JanitorRecoveryReport) {
        let notable = report.has_recovered_items()
            || !report.failed_cleanups.is_empty()
            || !report.resumable_wal_backups.is_empty();
        self.crash_recovery_report = notable.then_some(report);
    }

    pub fn set_startup_notice(&mut self, notice: String) {
        self.startup_notice = (!notice.trim().is_empty()).then_some(notice);
    }

    pub fn open_restore_dialog(&mut self, source: Option<RestoreSource>) {
        let dialog = match source {
            Some(src) => RestoreDialogState::with_source(&src),
            None => RestoreDialogState::new(),
        };
        self.restore_dialog = Some(dialog);
    }

    #[must_use]
    pub fn has_pending_mutations(&self) -> bool {
        self.task_queue
            .as_ref()
            .is_some_and(TaskQueueManager::has_active_or_cleaning_up_tasks)
            || self.state.collector.is_countdown_active()
    }

    fn pending_task_count(&self) -> usize {
        let tasks = self.task_queue.as_ref().map_or(0, |mgr| {
            mgr.snapshot()
                .tasks
                .iter()
                .filter(|t| t.status.is_active_or_queued())
                .count()
        });
        tasks + usize::from(self.state.collector.is_countdown_active())
    }

    pub fn request_shutdown_confirm(&mut self) {
        if self.shutdown_mode != ShutdownMode::Running {
            return;
        }
        self.shutdown_confirm = Some(ShutdownConfirmState {
            active_tasks: self.pending_task_count(),
            countdown_active: self.state.collector.is_countdown_active(),
        });
    }

    #[must_use]
    pub fn is_modal_active(&self) -> bool {
        self.backup_dialog.is_some()
            || self.external_modal_active
            || self.network_folder_dialog.is_some()
            || self.confirm_delete_dialog
            || self.confirm_cancel_all_paused.is_some()
            || self.restore_dialog.is_some()
            || self.shutdown_confirm.is_some()
            || self.shutdown_mode != ShutdownMode::Running
    }

    fn refresh_volumes_in_background(&mut self) {
        if self.volume_rx.is_some() {
            return;
        }
        if self
            .last_volume_refresh
            .is_some_and(|t| t.elapsed() < VOLUME_REFRESH_MIN_INTERVAL)
        {
            return;
        }
        self.last_volume_refresh = Some(std::time::Instant::now());
        let monitor = Arc::clone(&self.shared_volumes);
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("troy-volume-refresh".to_string())
            .spawn(move || {
                let _ = tx.send(monitor.list_volumes());
            });
        if spawned.is_ok() {
            self.volume_rx = Some(rx);
        }
    }

    fn poll_volume_refresh(&mut self) -> bool {
        let Some(rx) = &self.volume_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(volumes) => {
                self.state.volumes = volumes;
                self.volume_rx = None;
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.volume_rx = None;
                false
            }
        }
    }

    fn lock_collector_for_task(&mut self, task_id: u64) {
        match self.state.tree.as_ref() {
            Some(tree) => self
                .state
                .collector
                .lock_entries_for_task_in_tree(task_id, tree),
            None => self.state.collector.lock_entries_for_task(task_id),
        }
    }

    fn collector_entries_for_sources(&self, sources: &[BackupSourceItem]) -> Vec<CollectorEntry> {
        sources
            .iter()
            .map(|src| {
                self.state
                    .collector
                    .entries()
                    .iter()
                    .find(|e| e.path == src.path)
                    .cloned()
                    .unwrap_or_else(|| CollectorEntry {
                        node_id: None,
                        path: src.path.clone(),
                        name: src.name.clone(),
                        allocated_bytes: src.allocated_bytes,
                        logical_bytes: src.allocated_bytes,
                        is_dir: src.is_dir,
                        flags: if src.is_dir {
                            NodeFlags::DIR
                        } else {
                            NodeFlags::FILE
                        },
                        created_unix_secs: None,
                        modified_unix_secs: None,
                    })
            })
            .collect()
    }

    pub fn ensure_task_queue(&mut self) -> &TaskQueueManager {
        self.task_queue.get_or_insert_with(TaskQueueManager::new)
    }

    fn ensure_task_queue_with_ctx(&mut self, ctx: &Context) -> &TaskQueueManager {
        self.task_queue.get_or_insert_with(|| {
            let mgr = TaskQueueManager::new();
            let wake_ctx = ctx.clone();
            mgr.set_repaint_callback(Arc::new(move || {
                wake_ctx.request_repaint();
            }));
            mgr
        })
    }

    #[must_use]
    pub fn with_preset(services: UiServices, preset: MotionPreset) -> Self {
        let mut app = Self::new(services);
        app.state.clock.set_preset(preset);
        app
    }

    pub fn render_ui(&mut self, ui: &mut egui::Ui, dt_sec: f32) -> RepaintSchedule {
        let ctx = ui.ctx().clone();
        let strings_arc = Arc::clone(&self.host_config.strings);
        let strings = strings_arc.as_ref();
        let scans_before: Vec<u64> = self.state.active_scans.iter().map(|s| s.id).collect();
        let tick = self.state.tick_with_outcome(dt_sec);
        let mut schedule = tick.schedule;
        if self.poll_volume_refresh() {
            schedule = schedule.merge(RepaintSchedule::Immediate);
        } else if self.volume_rx.is_some() {
            schedule = schedule.merge(RepaintSchedule::AfterMs(66));
        }

        if tick.delete_countdown_fired && !self.state.collector.is_empty() {
            let items = self.state.collector.staged_paths_with_sizes();
            let mode = self.delete_mode;
            let policy = Arc::clone(&self.services.policy);
            let trash = Arc::clone(&self.services.trash);
            let task_id = self
                .ensure_task_queue_with_ctx(&ctx)
                .enqueue_delete(items, mode, policy, trash);
            self.lock_collector_for_task(task_id);
            self.state.clock.motion.set_rolling_bytes(0.0);
            self.task_queue_expanded = true;
            schedule = schedule.merge(RepaintSchedule::Immediate);
        }

        let completed_deletes = self
            .task_queue
            .as_ref()
            .map(TaskQueueManager::poll_completed_deletes)
            .unwrap_or_default();
        if !completed_deletes.is_empty() {
            for report in completed_deletes {
                self.state.apply_delete_report(&report);
            }
            self.refresh_volumes_in_background();
            self.state
                .clock
                .motion
                .set_rolling_bytes(self.state.collector.summary().total_allocated_bytes as f64);
            schedule = schedule.merge(RepaintSchedule::Immediate);
        }

        let modal_active = self.is_modal_active();
        if !ctx.egui_wants_keyboard_input() && !modal_active {
            let shortcuts = ctx.input(extract_shortcuts);
            for action in shortcuts {
                if self.state.collector.is_countdown_active()
                    && action != ShortcutAction::CancelAction
                {
                    continue;
                }
                self.handle_shortcut(action);
            }
        }
        if !modal_active
            && !self.state.collector.is_countdown_active()
            && self.state.tree.is_some()
        {
            let (mouse_back, mouse_forward) = ctx.input(|i| {
                (
                    i.pointer.button_pressed(egui::PointerButton::Extra1),
                    i.pointer.button_pressed(egui::PointerButton::Extra2),
                )
            });
            if mouse_back {
                if !self.state.go_back() {
                    let _ = self.state.step_up();
                }
            } else if mouse_forward && !self.state.go_forward() {
                let target_dir = self.state.selected_node.filter(|&id| {
                    self.state
                        .tree
                        .as_ref()
                        .and_then(|t| t.node(id))
                        .is_some_and(|n| n.flags.is_dir() && !n.flags.is_removed())
                });
                if let Some(dir_id) = target_dir {
                    self.state.drill_down(dir_id, None);
                }
            }
        }

        if let Some(theme) = ctx.system_theme() {
            self.system_dark = theme == egui::Theme::Dark;
        }
        let is_admin = self.state.tree.as_ref().is_some_and(|t| t.is_admin);
        let palette = self.host_config.theme_override.unwrap_or_else(|| {
            resolve_palette(self.state.theme_mode, is_admin, self.system_dark)
        });
        apply_theme(&ctx, &palette);
        ui.set_style(ctx.global_style());
        let preset = self.state.clock.preset();
        ui.style_mut().animation_time = match preset {
            MotionPreset::FullMotion => 0.16,
            MotionPreset::Eco => 0.09,
            MotionPreset::Reduced => 0.0,
        };
        let in_map = self.state.tree.is_some() && self.state.active_scans.is_empty();
        let overview = self.state.tree.is_none() && self.state.active_scans.is_empty();
        let duration = match preset {
            MotionPreset::FullMotion => 0.84,
            MotionPreset::Eco => 0.35,
            MotionPreset::Reduced => 0.0,
        };
        if overview {
            if self.overview_progress == 0.0 {
                self.refresh_volumes_in_background();
            }
            self.overview_progress = if duration > 0. {
                (self.overview_progress + dt_sec.clamp(0., 0.05) / duration).min(1.)
            } else {
                1.
            };
            if self.overview_progress < 1. {
                schedule = schedule.merge(RepaintSchedule::Immediate);
            }
        } else {
            self.overview_progress = 0.0;
        }
        let intro = self.overview_progress;
        let surface = crate::theme::to_color32(palette.surface);
        let panel_frame = egui::Frame::NONE
            .fill(surface)
            .inner_margin(egui::Margin::symmetric(20, 10));

        let can_retry_failed = self.on_retry_failed_items.is_some()
            || self
                .state
                .latest_failure_report()
                .is_some_and(|r| r.operation == "delete");
        let mut chrome_actions = Vec::new();
        let mut owner_actions = Vec::new();
        let mut overview_actions = Vec::new();
        let mut scanning_actions = Vec::new();
        let mut sunburst_actions = Vec::new();
        let mut sidebar_actions = Vec::new();
        let mut collector_actions = Vec::new();
        let mut task_actions = Vec::new();

        egui::Panel::top("troy_toolbar")
            .show_separator_line(false)
            .frame(panel_frame)
            .show(ui, |ui| {
                if modal_active {
                    ui.disable();
                }
                chrome_actions.extend(show_toolbar_with_config(
                    ui,
                    &self.state,
                    &palette,
                    &self.host_config,
                ));
            });

        let collector_opts = CollectorOptions {
            streamer_mode: self.host_config.streamer_mode,
            delete_mode: self.delete_mode,
        };
        let overview_opts = OverviewOptions {
            strings,
            streamer_mode: self.host_config.streamer_mode,
        };
        if in_map {
            egui::Panel::bottom("troy_collector")
                .show_separator_line(false)
                .frame(panel_frame)
                .show(ui, |ui| {
                    if modal_active {
                        ui.disable();
                    }
                    collector_actions.extend(show_collector_with_options(
                        ui,
                        &self.state,
                        &palette,
                        strings,
                        &collector_opts,
                    ));
                });

            egui::Panel::right("troy_sidebar")
                .resizable(true)
                .max_size((ui.available_width() * 0.52).max(280.))
                .frame(egui::Frame::NONE.fill(surface).inner_margin(14))
                .default_size(355.0)
                .min_size(280.0)
                .show(ui, |ui| {
                    if modal_active {
                        ui.disable();
                    }
                    sidebar_actions.extend(show_sidebar_with_policy_and_strings(
                        ui,
                        &self.state,
                        &palette,
                        Some(self.services.policy.as_ref()),
                        strings,
                        self.host_config.streamer_mode,
                    ));
                });
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(crate::theme::to_color32(palette.canvas))
                    .inner_margin(if in_map { 10 } else { 24 }),
            )
            .show(ui, |ui| {
                if modal_active {
                    ui.disable();
                }
                chrome_actions.extend(show_toast_and_error_with_strings(
                    ui,
                    &self.state,
                    &palette,
                    strings,
                ));
                let can_open_logs = self.on_open_logs_dir.is_some();
                if let Some(report) = &self.crash_recovery_report {
                    chrome_actions.extend(show_recovery_banner_with_strings(
                        ui,
                        &palette,
                        strings,
                        report,
                        can_open_logs,
                    ));
                }
                if let Some(notice) = &self.startup_notice {
                    chrome_actions.extend(show_notice_banner_with_strings(
                        ui, &palette, strings, notice,
                    ));
                }
                chrome_actions.extend(show_failure_history_with_strings(
                    ui,
                    &self.state,
                    &palette,
                    strings,
                    self.host_config.streamer_mode,
                    can_retry_failed,
                    can_open_logs,
                ));

                if in_map {
                    self.sunburst.streamer_mode = self.host_config.streamer_mode;
                    self.sunburst.can_request_index_owners = self.on_request_index_owners.is_some();
                    sunburst_actions.extend(self.sunburst.show_with_policy_and_strings(
                        ui,
                        &self.state,
                        &palette,
                        Some(self.services.policy.as_ref()),
                        Some(&mut owner_actions),
                        self.host_config.strings.as_ref(),
                    ));
                    if self.sunburst.take_table_col_widths_dirty() {
                        if let Some(cb) = &mut self.on_table_col_widths_change {
                            cb(self.sunburst.table_col_widths());
                        }
                    }
                } else if !self.state.active_scans.is_empty() {
                    scanning_actions.extend(show_scanning_with_config(
                        ui,
                        &self.state,
                        &palette,
                        &self.host_config,
                    ));
                } else if self.host_config.embedded_mode {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() * 0.35).max(24.0));
                        ui.label(
                            egui::RichText::new(
                                self.host_config.strings.embedded_idle_hint().as_ref(),
                            )
                            .color(crate::theme::to_color32(palette.text_secondary)),
                        );
                    });
                } else {
                    overview_actions.extend(overview_with_options(
                        ui,
                        &self.state,
                        &palette,
                        intro,
                        &overview_opts,
                    ));
                }
            });

        if let Some(ref mgr) = self.task_queue {
            let snap = mgr.snapshot();
            let mut returned_count = 0usize;
            for task in &snap.tasks {
                if matches!(
                    task.status,
                    troy_platform::TaskStatus::Cancelled | troy_platform::TaskStatus::Failed(_)
                ) {
                    returned_count += self
                        .state
                        .collector
                        .cancel_in_flight_task(task.id, self.state.tree.as_ref());
                }
            }
            let active_ids: Vec<u64> = snap
                .tasks
                .iter()
                .filter(|t| !t.status.is_terminal())
                .map(|t| t.id)
                .collect();
            self.state.collector.retain_in_flight_tasks(&active_ids);
            if let Some(tree) = &self.state.tree {
                if !self.state.collector.in_flight_batches().is_empty() {
                    self.state.collector.sync_in_flight_ancestors(tree);
                }
            }
            if returned_count > 0 {
                self.state
                    .clock
                    .motion
                    .set_rolling_bytes(self.state.collector.summary().total_allocated_bytes as f64);
                schedule = schedule.merge(RepaintSchedule::Immediate);
            }
            if snap.has_any() {
                let mut skipped_map = HashMap::new();
                for task in &snap.tasks {
                    if task.skipped_files > 0 {
                        let records = mgr.task_skipped_items(task.id);
                        if !records.is_empty() {
                            skipped_map.insert(task.id, records);
                        }
                    }
                }
                let overlay_ctx = TaskOverlayContext {
                    streamer_mode: self.host_config.streamer_mode,
                    skipped_items: (!skipped_map.is_empty()).then_some(&skipped_map),
                    hide_pause: false,
                    hide_restore: self.on_restore_request.is_none(),
                };
                let mut pos_changed = false;
                task_actions.extend(show_task_queue_overlay_with_context(
                    &ctx,
                    &snap,
                    self.state.size_unit,
                    &palette,
                    &mut self.task_queue_pos,
                    &mut pos_changed,
                    strings,
                    &overlay_ctx,
                ));
                if pos_changed {
                    if let Some(cb) = &mut self.on_task_queue_pos_change {
                        cb(self.task_queue_pos);
                    }
                }
                if snap.has_running() {
                    schedule = schedule.merge(RepaintSchedule::AfterMs(66));
                }
            }
        }

        if modal_active {
            owner_actions.clear();
            overview_actions.clear();
            scanning_actions.clear();
            sunburst_actions.clear();
            sidebar_actions.clear();
            collector_actions.clear();
            task_actions.clear();
            paint_modal_scrim(&ctx, &palette);
        }

        chrome_actions.extend(show_quick_preview_with_host(
            &ctx,
            &self.state,
            &palette,
            strings,
            self.host_config.streamer_mode,
        ));

        if let Some(mut dialog) = self.backup_dialog.take() {
            if let Some(ref mgr) = self.task_queue {
                dialog.set_active_tasks(&mgr.snapshot());
            }
            let res = show_backup_dialog_with_host(
                &ctx,
                &mut dialog,
                self.state.size_unit,
                &palette,
                &mut self.pick_folder,
                self.connect_network_folder.as_ref(),
                &self.host_config,
            );
            if dialog.prefilled_dir_missing {
                dialog.prefilled_dir_missing = false;
                self.last_backup_dir = None;
                if let Some(cb) = &mut self.on_backup_dir_change {
                    cb(None);
                }
            }
            match res {
                BackupDialogOutcome::KeepOpen => {
                    if dialog.is_authenticating() {
                        schedule = schedule.merge(RepaintSchedule::AfterMs(66));
                    }
                    self.backup_dialog = Some(dialog);
                }
                BackupDialogOutcome::Cancelled => {}
                BackupDialogOutcome::Confirmed(req) => {
                    let backup_opts = dialog.to_options();
                    let dest_dir = req.destination_dir.clone();
                    let sources = req.sources.clone();
                    if !dest_dir.as_os_str().is_empty() {
                        self.last_backup_dir = Some(dest_dir.clone());
                        if let Some(cb) = &mut self.on_backup_dir_change {
                            cb(Some(&dest_dir));
                        }
                    }
                    let task_id = self
                        .ensure_task_queue_with_ctx(&ctx)
                        .enqueue_backup_with_options(req, backup_opts);
                    let entries = self.collector_entries_for_sources(&sources);
                    self.state.collector.lock_specific_paths_for_task(
                        task_id,
                        self.state.tree.as_ref(),
                        entries,
                    );
                    self.state.clock.motion.set_rolling_bytes(
                        self.state.collector.summary().total_allocated_bytes as f64,
                    );
                    self.task_queue_expanded = true;
                    let msg = strings.toast_backup_queued().into_owned();
                    self.state.set_toast(ToastMessage::info(msg));
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
                BackupDialogOutcome::ConfirmedRemote {
                    request,
                    destination,
                } => {
                    let sources = request.sources.clone();
                    let outcome = match self.on_remote_backup_confirm.as_mut() {
                        Some(cb) => {
                            cb(request, destination).map_err(|err| rich_error_message(&err))
                        }
                        None => Err(strings.remote_backup_unavailable().into_owned()),
                    };
                    match outcome {
                        Ok(task_id) => {
                            let entries = self.collector_entries_for_sources(&sources);
                            self.state.collector.lock_specific_paths_for_task(
                                task_id,
                                self.state.tree.as_ref(),
                                entries,
                            );
                            self.task_queue_expanded = true;
                            let msg = strings.toast_backup_queued().into_owned();
                            self.state.set_toast(ToastMessage::info(msg));
                        }
                        Err(detail) => {
                            dialog.confirming = false;
                            let msg = if self.on_remote_backup_confirm.is_some() {
                                strings.remote_backup_failed(&detail)
                            } else {
                                detail
                            };
                            self.state.set_toast(ToastMessage::error(msg));
                            self.backup_dialog = Some(dialog);
                        }
                    }
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
            }
        }

        if let Some(mut dialog) = self.network_folder_dialog.take() {
            match show_network_folder_dialog_with_options(
                &ctx,
                &mut dialog,
                &palette,
                &mut self.pick_folder,
                self.connect_network_folder.as_ref(),
                &overview_opts,
            ) {
                NetworkFolderDialogOutcome::KeepOpen => {
                    if dialog.is_connecting() {
                        schedule = schedule.merge(RepaintSchedule::AfterMs(66));
                    }
                    self.network_folder_dialog = Some(dialog);
                }
                NetworkFolderDialogOutcome::Cancelled => {
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
                NetworkFolderDialogOutcome::Confirmed(path) => {
                    self.last_network_folder = Some(path.to_string_lossy().into_owned());
                    overview_actions.push(OverviewAction::DropPaths(vec![path]));
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
            }
        }

        if self.confirm_delete_dialog {
            if !in_map
                || self.state.collector.is_empty()
                || self.state.collector.is_countdown_active()
            {
                self.confirm_delete_dialog = false;
            } else {
                match show_delete_confirm_dialog_with_options(
                    &ctx,
                    &self.state,
                    &palette,
                    strings,
                    &collector_opts,
                ) {
                    DeleteConfirmOutcome::KeepOpen => {}
                    DeleteConfirmOutcome::Cancelled => {
                        self.confirm_delete_dialog = false;
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                    DeleteConfirmOutcome::Confirmed => {
                        self.confirm_delete_dialog = false;
                        self.state.collector.start_delete_countdown();
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                }
            }
        }

        if let Some(mut dialog) = self.restore_dialog.take() {
            let outcome = show_restore_dialog_with_strings(
                &ctx,
                &mut dialog,
                &palette,
                &mut self.pick_folder,
                strings,
                self.state.size_unit,
                self.host_config.streamer_mode,
            );
            match outcome {
                RestoreDialogOutcome::KeepOpen => {
                    if dialog.is_running() {
                        schedule = schedule.merge(RepaintSchedule::AfterMs(66));
                    }
                    self.restore_dialog = Some(dialog);
                }
                RestoreDialogOutcome::Cancelled => {
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
                RestoreDialogOutcome::Confirmed(req) => {
                    let result = match self.on_restore_request.as_mut() {
                        Some(cb) => cb(*req).map_err(|err| {
                            strings.restore_failed(&rich_error_message(&err))
                        }),
                        None => Err(strings.restore_unavailable().into_owned()),
                    };
                    match result {
                        Ok(task_id) => {
                            self.task_queue_expanded = true;
                            self.state
                                .set_toast(ToastMessage::info(strings.restore_queued(task_id)));
                        }
                        Err(msg) => {
                            dialog.error = Some(msg);
                            self.restore_dialog = Some(dialog);
                        }
                    }
                    schedule = schedule.merge(RepaintSchedule::Immediate);
                }
            }
        }

        if self.shutdown_mode != ShutdownMode::Running {
            if self.has_pending_mutations() {
                show_shutdown_progress_dialog_with_strings(
                    &ctx,
                    self.shutdown_mode,
                    self.pending_task_count(),
                    &palette,
                    strings,
                );
                schedule = schedule.merge(RepaintSchedule::AfterMs(66));
            } else if !self.shutdown_close_sent {
                self.shutdown_close_sent = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                schedule = schedule.merge(RepaintSchedule::Immediate);
            }
        } else if let Some(confirm) = self.shutdown_confirm {
            if let Some(choice) =
                show_shutdown_confirm_dialog_with_strings(&ctx, &confirm, &palette, strings)
            {
                self.shutdown_confirm = None;
                match choice {
                    ShutdownChoice::DrainAndClose => {
                        self.shutdown_mode = ShutdownMode::DrainAndClose;
                    }
                    ShutdownChoice::CancelAndRollback => {
                        self.shutdown_mode = ShutdownMode::CancelAndRollback;
                        self.state.collector.cancel_delete();
                        if let Some(mgr) = &self.task_queue {
                            mgr.cancel_all_active();
                        }
                    }
                    ShutdownChoice::Stay => {}
                }
                if let Some(cb) = &mut self.on_shutdown_choice {
                    cb(choice);
                }
                schedule = schedule.merge(RepaintSchedule::Immediate);
            }
        }

        if let Some(paused_ids) = self.confirm_cancel_all_paused.take() {
            let has_uncancelled = self
                .task_queue
                .as_ref()
                .is_some_and(TaskQueueManager::has_uncancelled_active_tasks);
            let active_count = if has_uncancelled {
                self.task_queue
                    .as_ref()
                    .map(|m| {
                        m.snapshot()
                            .tasks
                            .iter()
                            .filter(|t| t.status.is_active_or_queued())
                            .count()
                    })
                    .unwrap_or(0)
            } else {
                0
            };
            if active_count > 0 {
                match show_cancel_all_confirm_dialog_with_strings(
                    &ctx,
                    active_count,
                    &palette,
                    strings,
                ) {
                    CancelAllConfirmOutcome::KeepOpen => {
                        self.confirm_cancel_all_paused = Some(paused_ids);
                    }
                    CancelAllConfirmOutcome::ContinueTasks => {
                        if let Some(ref mgr) = self.task_queue {
                            mgr.resume_tasks(&paused_ids);
                        }
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                    CancelAllConfirmOutcome::ConfirmCancelAll => {
                        if let Some(ref mgr) = self.task_queue {
                            mgr.cancel_all_active();
                        }
                        schedule = schedule.merge(RepaintSchedule::Immediate);
                    }
                }
            }
        }

        if !(chrome_actions.is_empty()
            && owner_actions.is_empty()
            && overview_actions.is_empty()
            && scanning_actions.is_empty()
            && sunburst_actions.is_empty()
            && sidebar_actions.is_empty()
            && collector_actions.is_empty()
            && task_actions.is_empty())
        {
            schedule = schedule.merge(RepaintSchedule::Immediate);
        }
        if self.state.collector.is_countdown_active() {
            chrome_actions.retain(|a| {
                !matches!(
                    a,
                    ChromeAction::RescanCurrent | ChromeAction::ReturnToOverview
                )
            });
            sidebar_actions.clear();
            sunburst_actions.clear();
        }
        self.apply_chrome_actions(chrome_actions);
        self.apply_owner_actions(owner_actions);
        self.apply_overview_actions(overview_actions);
        self.apply_scanning_actions(scanning_actions);
        self.apply_sunburst_actions(sunburst_actions);
        self.apply_sidebar_actions(sidebar_actions);
        self.apply_collector_actions(collector_actions);
        self.apply_task_queue_actions(task_actions);

        if let Some(cb) = &mut self.on_scan_cancelled {
            for id in scans_before {
                if !self.state.active_scans.iter().any(|s| s.id == id) {
                    cb(id);
                }
            }
        }

        self.last_schedule = schedule;
        schedule
    }

    pub fn render_frame(
        &mut self,
        ctx: &Context,
        raw_input: egui::RawInput,
        dt_sec: f32,
    ) -> (egui::FullOutput, RepaintSchedule) {
        let mut schedule = RepaintSchedule::None;
        let output = ctx.run_ui(raw_input, |ui| {
            schedule = self.render_ui(ui, dt_sec);
        });
        (output, schedule)
    }

    fn handle_shortcut(&mut self, action: ShortcutAction) {
        if action == ShortcutAction::TriggerDelete {
            if self.state.active_scans.is_empty()
                && self.state.tree.is_some()
                && !self.state.collector.is_empty()
                && !self.state.collector.is_countdown_active()
            {
                self.confirm_delete_dialog = true;
            }
            return;
        }
        let effect = self.state.apply_shortcut(action);
        match effect {
            ShortcutEffect::NeedsQuickPreview => {
                if let Some(id) = self.state.selected_node {
                    let _ = self
                        .state
                        .open_quick_preview(id, self.services.preview.as_ref());
                }
            }
            ShortcutEffect::NeedsReveal => {
                if let (Some(tree), Some(id)) = (&self.state.tree, self.state.selected_node) {
                    let path = tree.full_path(id);
                    if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                        self.state.set_toast(ToastMessage::error(err));
                    }
                }
            }
            ShortcutEffect::NeedsStageSelected => {
                if let Some(id) = self.state.selected_node {
                    let _ =
                        self.state
                            .stage_node_to_collector(id, self.services.policy.as_ref(), None);
                }
            }
            ShortcutEffect::NeedsRescanCurrent => {
                if self.state.tree.is_some() {
                    self.request_rescan_node(self.state.current_root);
                } else {
                    self.request_embedded_rescan();
                }
            }
            ShortcutEffect::NeedsRescanAll => {
                if self.state.tree.is_some() {
                    self.request_rescan_node(NodeId::ROOT);
                } else {
                    self.request_embedded_rescan();
                }
            }
            ShortcutEffect::None | ShortcutEffect::Handled => {}
        }
    }

    fn request_embedded_rescan(&mut self) {
        if self.host_config.embedded_mode {
            if let Some(cb) = &mut self.on_scan_request {
                cb(PathBuf::new(), String::new(), false, false);
            }
        }
    }

    fn request_rescan_node(&mut self, id: NodeId) {
        let Some(tree) = &self.state.tree else {
            return;
        };
        if self.state.collector.is_countdown_active()
            || self.state.collector.is_blocked_by_in_flight(tree, id)
        {
            let msg = self.host_config.strings.rescan_busy_in_task().into_owned();
            self.state.set_toast(ToastMessage::error(msg));
            return;
        }
        let path = tree.full_path(id);
        let label = tree.name(id).to_string();
        let is_admin = tree.is_admin;
        let generation_id = tree.generation_id();
        if id == NodeId::ROOT {
            if let Some(cb) = &mut self.on_scan_request {
                cb(path, label, is_admin, false);
            }
            return;
        }
        if let Some(cb) = &mut self.on_subtree_rescan_request {
            cb(generation_id, id, path, is_admin);
        } else {
            self.state.queue_subtree_rescan(path);
        }
    }

    fn retry_failed_items(&mut self) {
        let strings = Arc::clone(&self.host_config.strings);
        let Some(report) = self.state.latest_failure_report().cloned() else {
            return;
        };
        let paths: Vec<PathBuf> = report.failed_items.iter().map(|i| i.path.clone()).collect();
        if paths.is_empty() {
            return;
        }
        if let Some(cb) = self.on_retry_failed_items.as_mut() {
            let count = paths.len();
            match cb(report.operation.clone(), paths) {
                Ok(_) => {
                    self.state.clear_failure_history();
                    self.state
                        .set_toast(ToastMessage::info(strings.retry_failed_queued(count)));
                }
                Err(err) => {
                    self.state
                        .set_toast(ToastMessage::error(rich_error_message(&err)));
                }
            }
            return;
        }
        if report.operation != "delete" {
            let msg = strings.retry_failed_unavailable().into_owned();
            self.state.set_toast(ToastMessage::error(msg));
            return;
        }
        let items = self.state.retry_failed_items();
        if items.is_empty() {
            let msg = strings.retry_failed_unavailable().into_owned();
            self.state.set_toast(ToastMessage::error(msg));
            return;
        }
        let count = items.len();
        let mode = self.delete_mode;
        let policy = Arc::clone(&self.services.policy);
        let trash = Arc::clone(&self.services.trash);
        let task_id = self
            .ensure_task_queue()
            .enqueue_delete(items, mode, policy, trash);
        self.lock_collector_for_task(task_id);
        self.state.clear_failure_history();
        self.task_queue_expanded = true;
        self.state
            .set_toast(ToastMessage::info(strings.retry_failed_queued(count)));
    }

    fn apply_chrome_actions(&mut self, actions: Vec<ChromeAction>) {
        for act in actions {
            match act {
                ChromeAction::ReturnToOverview => {
                    if !self.host_config.embedded_mode {
                        self.state.return_to_overview();
                    }
                }
                ChromeAction::StepUp => {
                    self.state.step_up();
                }
                ChromeAction::NavigateParent => {
                    if let Some(cb) = &mut self.on_navigate_parent {
                        cb();
                    }
                }
                ChromeAction::NavigateRoot => {
                    if let Some(cb) = &mut self.on_navigate_root {
                        cb();
                    }
                }
                ChromeAction::GoBack => {
                    self.state.go_back();
                }
                ChromeAction::GoForward => {
                    self.state.go_forward();
                }
                ChromeAction::JumpBreadcrumb(id) => {
                    self.state.jump_to_breadcrumb(id);
                }
                ChromeAction::RescanCurrent => self.handle_shortcut(ShortcutAction::RescanCurrent),
                ChromeAction::SetTheme(mode) => {
                    self.state.theme_mode = mode;
                    if let Some(cb) = &mut self.on_theme_change {
                        cb(mode);
                    }
                }
                ChromeAction::SetSizeUnit(unit) => self.state.size_unit = unit,
                ChromeAction::SetMotionPreset(preset) => self.state.clock.set_preset(preset),
                ChromeAction::CloseQuickPreview => self.state.close_quick_preview(),
                ChromeAction::RevealPath(path) => {
                    if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                        self.state.set_toast(ToastMessage::error(err));
                    }
                }
                ChromeAction::DismissError => self.state.clear_error(),
                ChromeAction::DismissErrorToast => self.state.dismiss_error_toast(),
                ChromeAction::RetryFailedItems => self.retry_failed_items(),
                ChromeAction::OpenLogsDir => {
                    if let Some(cb) = &mut self.on_open_logs_dir {
                        cb();
                    }
                }
                ChromeAction::DismissFailureHistory => self.state.clear_failure_history(),
                ChromeAction::DismissRecoveryBanner => self.crash_recovery_report = None,
                ChromeAction::DismissStartupNotice => self.startup_notice = None,
            }
        }
    }

    fn apply_overview_actions(&mut self, actions: Vec<OverviewAction>) {
        for act in actions {
            match act {
                OverviewAction::ScanVolume {
                    path,
                    label,
                    is_admin,
                    is_hdd,
                } => {
                    if let Some(cb) = &mut self.on_scan_request {
                        cb(path, label, is_admin, is_hdd);
                    } else {
                        self.state.start_scan(path, label, is_admin, 0.0, is_hdd);
                    }
                }
                OverviewAction::QuickRescan {
                    path,
                    label,
                    is_admin,
                } => {
                    if let Some(cb) = &mut self.on_scan_request {
                        cb(path, label, is_admin, false);
                    } else {
                        self.state.start_scan(path, label, is_admin, 0.0, false);
                    }
                }
                OverviewAction::ScanFolder => {
                    if let Some(pick) = &mut self.pick_folder {
                        if let Some(path) = pick() {
                            self.apply_overview_actions(vec![OverviewAction::DropPaths(vec![
                                path,
                            ])]);
                        }
                    } else {
                        self.network_folder_dialog = Some(NetworkFolderDialogState::with_path(
                            self.last_network_folder.clone().unwrap_or_default(),
                        ));
                    }
                }
                OverviewAction::OpenNetworkFolderDialog => {
                    self.network_folder_dialog = Some(NetworkFolderDialogState::with_path(
                        self.last_network_folder.clone().unwrap_or_default(),
                    ));
                }
                OverviewAction::OpenRestoreDialog => {
                    self.open_restore_dialog(None);
                }
                OverviewAction::RevealPath(path) => {
                    if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                        self.state.set_toast(ToastMessage::error(err));
                    }
                }
                OverviewAction::UnstarFolder(path) => {
                    self.state.unstar_folder(&path);
                }
                OverviewAction::DropPaths(paths) => {
                    for p in paths {
                        let label = p
                            .file_name()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                let raw = p.to_string_lossy();
                                if raw.is_empty() {
                                    "Folder".to_string()
                                } else {
                                    raw.into_owned()
                                }
                            });
                        if let Some(cb) = &mut self.on_scan_request {
                            cb(p, label, false, false);
                        } else {
                            self.state.start_scan(p, label, false, 0.0, false);
                        }
                    }
                }
            }
        }
    }

    fn apply_scanning_actions(&mut self, actions: Vec<ScanningAction>) {
        for act in actions {
            match act {
                ScanningAction::Cancel(id) => {
                    self.state.cancel_scan(id);
                }
                ScanningAction::StopAndShowPartial(id) => {
                    if let Some(cb) = &mut self.on_stop_and_show_partial {
                        cb(id);
                    } else {
                        self.state.cancel_scan(id);
                    }
                }
            }
        }
    }

    fn set_marks(&mut self, ids: Vec<troy_model::NodeId>, marked: bool) {
        if self.state.collector.is_countdown_active() {
            return;
        }
        let Some(tree) = &self.state.tree else { return };
        let mut changed = false;
        for id in ids {
            if marked {
                if !self.state.collector.contains_node(id) {
                    changed |= self
                        .state
                        .collector
                        .stage(tree, id, self.services.policy.as_ref())
                        .is_ok();
                }
            } else {
                changed |= self.state.collector.unstage(id);
            }
        }
        if changed {
            self.state.clock.motion.trigger_pill_bounce();
            self.state
                .clock
                .motion
                .set_rolling_bytes(self.state.collector.summary().total_allocated_bytes as f64);
        }
    }

    fn apply_sunburst_actions(&mut self, actions: Vec<SunburstAction>) {
        for act in actions {
            match act {
                SunburstAction::SetMarks(ids, mark) => self.set_marks(ids, mark),
                SunburstAction::Hover(id) => self.state.hover_node(id),
                SunburstAction::Select(id) => self.state.select_node(Some(id)),
                SunburstAction::DrillDown { node_id, from_arc } => {
                    self.state.drill_down(node_id, Some(from_arc));
                }
                SunburstAction::StepUp => {
                    self.state.step_up();
                }
                SunburstAction::ExpandSmallerObjects => self.state.expand_smaller_objects(),
                SunburstAction::StageToCollector {
                    node_id,
                    arc_points,
                } => {
                    let _ = self.state.stage_node_to_collector(
                        node_id,
                        self.services.policy.as_ref(),
                        Some(arc_points),
                    );
                }
                SunburstAction::ContextMenu { node_id, .. } => {
                    self.state.select_node(Some(node_id));
                }
                SunburstAction::QuickPreview(id) => {
                    let _ = self
                        .state
                        .open_quick_preview(id, self.services.preview.as_ref());
                }
                SunburstAction::RevealInFileManager(id) => {
                    if let Some(tree) = &self.state.tree {
                        let path = tree.full_path(id);
                        if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                            self.state.set_toast(ToastMessage::error(err));
                        }
                    }
                }
                SunburstAction::RescanFolder(id) => self.request_rescan_node(id),
            }
        }
    }

    fn apply_sidebar_actions(&mut self, actions: Vec<SidebarAction>) {
        for act in actions {
            match act {
                SidebarAction::SetMarks(ids, mark) => self.set_marks(ids, mark),
                SidebarAction::Hover(id) => self.state.hover_node(id),
                SidebarAction::Select(id) => self.state.select_node(id),
                SidebarAction::DrillDown(id) => {
                    let arc = self
                        .sunburst
                        .layout_cache
                        .cached_layout()
                        .and_then(|layout| {
                            layout
                                .sectors
                                .iter()
                                .find(|s| s.node_id == Some(id))
                                .map(|s| {
                                    (s.start_angle, s.end_angle, s.inner_radius, s.outer_radius)
                                })
                        });
                    self.state.drill_down(id, arc);
                }
                SidebarAction::ExpandSmallerObjects => self.state.expand_smaller_objects(),
                SidebarAction::CloseSmallerObjects => self.state.close_smaller_objects(),
                SidebarAction::Unstage(id) => {
                    if self.state.collector.unstage(id) {
                        self.state.clock.motion.trigger_pill_bounce();
                        self.state.clock.motion.set_rolling_bytes(
                            self.state.collector.summary().total_allocated_bytes as f64,
                        );
                    }
                }
                SidebarAction::StageToCollector(id) => {
                    let _ =
                        self.state
                            .stage_node_to_collector(id, self.services.policy.as_ref(), None);
                }
                SidebarAction::QuickPreview(id) => {
                    let _ = self
                        .state
                        .open_quick_preview(id, self.services.preview.as_ref());
                }
                SidebarAction::RevealInFileManager(id) => {
                    if let Some(tree) = &self.state.tree {
                        let path = tree.full_path(id);
                        if let Err(err) = self.services.file_manager.reveal_in_file_manager(&path) {
                            self.state.set_toast(ToastMessage::error(err));
                        }
                    }
                }
                SidebarAction::RescanFolder(id) => self.request_rescan_node(id),
            }
        }
    }

    fn apply_owner_actions(&mut self, actions: Vec<OwnerFilterAction>) {
        for act in actions {
            match act {
                OwnerFilterAction::ToggleOwner(idx) => self.state.toggle_owner(idx),
                OwnerFilterAction::SelectAll => self.state.select_all_owners(),
                OwnerFilterAction::ClearAll => self.state.clear_all_owners(),
                OwnerFilterAction::RequestIndexOwners => {
                    if let Some(cb) = &mut self.on_request_index_owners {
                        cb();
                    }
                }
            }
        }
    }

    fn apply_task_queue_actions(&mut self, actions: Vec<TaskQueueAction>) {
        let Some(ref mgr) = self.task_queue else {
            return;
        };
        let mut open_restore: Option<Option<RestoreSource>> = None;
        for act in actions {
            match act {
                TaskQueueAction::Pause(id) => mgr.pause_task(id),
                TaskQueueAction::Resume(id) => mgr.resume_task(id),
                TaskQueueAction::Retry(id) => mgr.retry_task(id),
                TaskQueueAction::SkipFile(id) => mgr.skip_failed_file(id),
                TaskQueueAction::Cancel(id) => mgr.cancel_task(id),
                TaskQueueAction::RequestCancelAll => {
                    let paused_ids = mgr.pause_all_active();
                    match &mut self.confirm_cancel_all_paused {
                        Some(existing) => {
                            for id in paused_ids {
                                if !existing.contains(&id) {
                                    existing.push(id);
                                }
                            }
                        }
                        None => self.confirm_cancel_all_paused = Some(paused_ids),
                    }
                }
                TaskQueueAction::Dismiss(id) => mgr.dismiss_task(id),
                TaskQueueAction::DismissCompleted => mgr.dismiss_completed(),
                TaskQueueAction::RestoreFromTask(id) => {
                    let source = mgr.snapshot().tasks.into_iter().find(|t| t.id == id).and_then(
                        |t| match t.kind {
                            troy_platform::TaskKindSummary::BackupCopy { target_path } => {
                                Some(RestoreSource::CopyDirectory(target_path))
                            }
                            troy_platform::TaskKindSummary::BackupZip { target_path, .. } => {
                                Some(RestoreSource::ZipArchive(target_path))
                            }
                            troy_platform::TaskKindSummary::Delete { .. } => None,
                        },
                    );
                    open_restore = Some(source);
                }
            }
        }
        if let Some(source) = open_restore {
            self.open_restore_dialog(source);
        }
    }

    fn apply_collector_actions(&mut self, actions: Vec<CollectorAction>) {
        for act in actions {
            match act {
                CollectorAction::ToggleExpanded => self.state.collector.toggle_expanded(),
                CollectorAction::Unstage(id) => {
                    if self.state.collector.unstage(id) {
                        self.state.clock.motion.set_rolling_bytes(
                            self.state.collector.summary().total_allocated_bytes as f64,
                        );
                    }
                }
                CollectorAction::UnstagePath(path) => {
                    if self.state.collector.unstage_path(&path) {
                        self.state.clock.motion.set_rolling_bytes(
                            self.state.collector.summary().total_allocated_bytes as f64,
                        );
                    }
                }
                CollectorAction::RetryFailedItems => {
                    if self.state.latest_failure_report().is_some() {
                        self.retry_failed_items();
                    } else {
                        let items = self.state.retry_failed_items();
                        if !items.is_empty() {
                            let count = items.len();
                            let mode = self.delete_mode;
                            let policy = Arc::clone(&self.services.policy);
                            let trash = Arc::clone(&self.services.trash);
                            let task_id = self
                                .ensure_task_queue()
                                .enqueue_delete(items, mode, policy, trash);
                            self.lock_collector_for_task(task_id);
                            self.task_queue_expanded = true;
                            let msg = self.host_config.strings.retry_failed_queued(count);
                            self.state.set_toast(ToastMessage::info(msg));
                        }
                    }
                }
                CollectorAction::QuickPreview(id) => {
                    let _ = self
                        .state
                        .open_quick_preview(id, self.services.preview.as_ref());
                }
                CollectorAction::Clear => {
                    self.confirm_delete_dialog = false;
                    self.state.collector.clear();
                    self.state.clock.motion.set_rolling_bytes(0.0);
                }
                CollectorAction::StartDelete => {
                    if !self.state.collector.is_empty()
                        && !self.state.collector.is_countdown_active()
                    {
                        self.confirm_delete_dialog = true;
                    }
                }
                CollectorAction::CancelDelete => {
                    self.confirm_delete_dialog = false;
                    if self.state.collector.cancel_delete() {
                        let msg = self
                            .host_config
                            .strings
                            .toast_deletion_cancelled()
                            .into_owned();
                        self.state.set_toast(ToastMessage::info(msg));
                    }
                }
                CollectorAction::SetSearchQuery(q) => {
                    self.state.collector.search_query = q;
                }
                CollectorAction::ToggleSort(col) => {
                    self.state.collector.toggle_sort(col);
                }
                CollectorAction::ExportXlsx => {
                    let entries: Vec<_> = self
                        .state
                        .collector
                        .filtered_sorted_entries()
                        .into_iter()
                        .cloned()
                        .collect();
                    if entries.is_empty() {
                        let msg = self
                            .host_config
                            .strings
                            .toast_no_items_export()
                            .into_owned();
                        self.state.set_toast(ToastMessage::info(msg));
                        continue;
                    }
                    let default_name = "troy_collector_export.xlsx";
                    let out_path = self
                        .pick_save_xlsx
                        .as_mut()
                        .and_then(|pick| pick(default_name));
                    if let Some(path) = out_path {
                        match export_collector_to_xlsx(&entries, self.state.size_unit, &path) {
                            Ok(()) => {
                                let msg = self.host_config.strings.toast_exported_items(
                                    entries.len(),
                                    &path.display().to_string(),
                                );
                                self.state.set_toast(ToastMessage::info(msg));
                            }
                            Err(err) => {
                                self.state.set_toast(ToastMessage::error(err));
                            }
                        }
                    }
                }
                CollectorAction::OpenBackupDialog => {
                    if !self.state.collector.is_empty() {
                        let sources: Vec<BackupSourceItem> = self
                            .state
                            .collector
                            .entries()
                            .iter()
                            .map(BackupSourceItem::from)
                            .collect();
                        let mut dialog = BackupDialogState::from_sources(sources);
                        if let Some(ref dir) = self.last_backup_dir {
                            dialog.destination_dir = dir.to_string_lossy().into_owned();
                            dialog.prefilled_from_saved = true;
                        }
                        self.backup_dialog = Some(dialog);
                    }
                }
            }
        }
    }
}

fn paint_modal_scrim(ctx: &Context, palette: &troy_model::ThemePalette) {
    let rect = ctx.content_rect();
    let area = egui::Area::new(egui::Id::unique("troy_modal_scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(rect.min)
        .interactable(false);
    let layer = area.layer();
    let shade = crate::theme::scale_alpha(crate::theme::to_color32(palette.canvas), 0.55);
    area.show(ctx, |ui| {
        ui.painter().rect_filled(rect, 0.0, shade);
    });
    ctx.memory_mut(|m| m.set_modal_layer(layer));
}

impl eframe::App for TroyUiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dt = ctx.input(|i| i.stable_dt.clamp(0.0, 0.1));
        let schedule = self.render_ui(ui, dt);
        match schedule {
            RepaintSchedule::None => {}
            RepaintSchedule::AfterMs(ms) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(ms));
            }
            RepaintSchedule::Immediate => ctx.request_repaint(),
        }
    }
}

#[must_use]
pub fn extract_shortcuts(input: &InputState) -> Vec<ShortcutAction> {
    let mut out = Vec::new();
    for event in &input.events {
        if let egui::Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers,
            ..
        } = event
        {
            if let Some(code) = map_egui_key(*key) {
                let mods = Modifiers {
                    ctrl: modifiers.ctrl || modifiers.command,
                    alt: modifiers.alt,
                    shift: modifiers.shift,
                };
                if let Some(action) = map_shortcut(mods, code) {
                    out.push(action);
                }
            }
        }
    }
    out
}

#[must_use]
pub const fn map_egui_key(key: Key) -> Option<KeyCode> {
    match key {
        Key::Enter => Some(KeyCode::Enter),
        Key::Backspace => Some(KeyCode::Backspace),
        Key::Escape => Some(KeyCode::Escape),
        Key::Space => Some(KeyCode::Space),
        Key::Delete => Some(KeyCode::Delete),
        Key::ArrowUp => Some(KeyCode::Up),
        Key::ArrowDown => Some(KeyCode::Down),
        Key::ArrowLeft => Some(KeyCode::Left),
        Key::ArrowRight => Some(KeyCode::Right),
        Key::PageUp => Some(KeyCode::PageUp),
        Key::PageDown => Some(KeyCode::PageDown),
        Key::Home => Some(KeyCode::Home),
        Key::End => Some(KeyCode::End),
        Key::F5 => Some(KeyCode::F5),
        Key::D => Some(KeyCode::Char('d')),
        Key::R => Some(KeyCode::Char('r')),
        Key::H => Some(KeyCode::Char('h')),
        Key::O => Some(KeyCode::Char('o')),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
use std::sync::Arc;

    use troy_model::{NodeFlags, NodeId, ScanTree, SizeUnit, SourceKind, ThemeMode};
    use troy_platform::{
        DeletionService, MockFileManagerBridge, MockMotionPreferencesProvider, MockPreviewProvider,
        MockSystemPathsPolicy, MockTrashProvider, MockVolumeMonitor, PreviewContent, PreviewKind,
    };
    use troy_sunburst::Point2;

    use super::*;

    fn test_services(fm_err: bool) -> UiServices {
        let fm = MockFileManagerBridge::new();
        if fm_err {
            fm.set_error("cannot reveal");
        }
        UiServices {
            policy: Arc::new(MockSystemPathsPolicy::new(vec![])),
            deletion: DeletionService::new(),
            trash: Arc::new(MockTrashProvider::new()),
            volumes: Box::new(MockVolumeMonitor::new(vec![])),
            file_manager: Box::new(fm),
            preview: Box::new(MockPreviewProvider::with_content(PreviewContent {
                path: PathBuf::from("C:\\Root\\file.bin"),
                title: "file.bin".into(),
                size_bytes: 100,
                mime_hint: "application/octet-stream".into(),
                kind: PreviewKind::MetadataOnly,
            })),
            motion_prefs: Box::new(MockMotionPreferencesProvider::new(false, false)),
        }
    }

    fn test_tree() -> (ScanTree, NodeId, NodeId) {
        let mut tree = ScanTree::new("C:\\Root", SourceKind::Folder);
        let dir = tree
            .add_child(NodeId::ROOT, "Sub", NodeFlags::DIR, 0, 0)
            .unwrap();
        let file = tree
            .add_child(dir, "file.bin", NodeFlags::FILE, 1000, 1000)
            .unwrap();
        tree.recompute_aggregates();
        (tree, dir, file)
    }

    #[test]
    fn action_dispatchers_cover_all_branches() {
        let mut app = TroyUiApp::new(test_services(true));
        let (tree, dir, file) = test_tree();
        app.state.complete_scan_with_tree(1, tree);

        app.apply_chrome_actions(vec![
            ChromeAction::SetTheme(ThemeMode::Light),
            ChromeAction::SetSizeUnit(SizeUnit::Iec),
            ChromeAction::SetMotionPreset(MotionPreset::Eco),
            ChromeAction::JumpBreadcrumb(dir),
            ChromeAction::GoBack,
            ChromeAction::GoForward,
            ChromeAction::RescanCurrent,
            ChromeAction::RevealPath(PathBuf::from("C:\\Root")),
            ChromeAction::CloseQuickPreview,
            ChromeAction::DismissError,
        ]);
        assert_eq!(app.state.theme_mode, ThemeMode::Light);
        assert_eq!(app.state.size_unit, SizeUnit::Iec);
        assert_eq!(app.state.clock.preset(), MotionPreset::Eco);
        assert!(app.state.toast.is_some());

        app.state.select_node(Some(file));
        app.handle_shortcut(ShortcutAction::RevealInFileManager);
        app.handle_shortcut(ShortcutAction::RescanCurrent);
        app.handle_shortcut(ShortcutAction::RescanAll);

        app.state.star_folder(PathBuf::from("C:\\Star"));
        app.apply_overview_actions(vec![
            OverviewAction::ScanVolume {
                path: PathBuf::from("C:\\"),
                label: "Sys".into(),
                is_admin: false,
                is_hdd: false,
            },
            OverviewAction::QuickRescan {
                path: PathBuf::from("D:\\"),
                label: "Data".into(),
                is_admin: true,
            },
            OverviewAction::ScanFolder,
            OverviewAction::RevealPath(PathBuf::from("C:\\")),
            OverviewAction::UnstarFolder(PathBuf::from("C:\\Star")),
            OverviewAction::DropPaths(vec![PathBuf::from("C:\\Drop")]),
        ]);
        assert!(app.state.starred_folders.is_empty());
        assert_eq!(app.state.active_scans.len(), 3);
        let first_id = app.state.active_scans[0].id;
        app.apply_scanning_actions(vec![ScanningAction::Cancel(first_id)]);
        assert_eq!(app.state.active_scans.len(), 2);

        app.apply_sunburst_actions(vec![
            SunburstAction::Hover(Some(dir)),
            SunburstAction::DrillDown {
                node_id: dir,
                from_arc: (0.0, 1.0, 30.0, 60.0),
            },
            SunburstAction::StepUp,
            SunburstAction::ExpandSmallerObjects,
            SunburstAction::ContextMenu {
                node_id: file,
                pos: egui::Pos2::ZERO,
            },
            SunburstAction::QuickPreview(file),
            SunburstAction::RevealInFileManager(file),
            SunburstAction::RescanFolder(dir),
            SunburstAction::StageToCollector {
                node_id: file,
                arc_points: (
                    Point2::new(0.0, 0.0),
                    Point2::new(5.0, 5.0),
                    Point2::new(10.0, 10.0),
                ),
            },
        ]);
        assert!(app.state.collector.contains_node(file));

        app.apply_sidebar_actions(vec![
            SidebarAction::Hover(Some(file)),
            SidebarAction::Select(Some(file)),
            SidebarAction::CloseSmallerObjects,
            SidebarAction::ExpandSmallerObjects,
            SidebarAction::QuickPreview(file),
            SidebarAction::RevealInFileManager(file),
            SidebarAction::RescanFolder(dir),
            SidebarAction::DrillDown(dir),
            SidebarAction::StageToCollector(file),
        ]);
        assert!(app.state.preview.is_some());

        app.apply_collector_actions(vec![
            CollectorAction::ToggleExpanded,
            CollectorAction::QuickPreview(file),
            CollectorAction::StartDelete,
            CollectorAction::CancelDelete,
            CollectorAction::Unstage(file),
            CollectorAction::Clear,
        ]);
        assert!(app.state.collector.is_empty());

        app.apply_chrome_actions(vec![ChromeAction::ReturnToOverview]);
        assert!(app.state.tree.is_none());

        let (tree2, dir2, _) = test_tree();
        app.state.complete_scan_with_tree(1, tree2);
        let calls = std::sync::Arc::new(std::sync::Mutex::new(0usize));
        let calls_c = std::sync::Arc::clone(&calls);
        app.on_scan_request = Some(Box::new(move |_, _, _, _| {
            *calls_c.lock().unwrap() += 1;
        }));
        app.apply_overview_actions(vec![
            OverviewAction::ScanVolume {
                path: PathBuf::from("C:\\"),
                label: "Sys".into(),
                is_admin: false,
                is_hdd: false,
            },
            OverviewAction::QuickRescan {
                path: PathBuf::from("D:\\"),
                label: "Data".into(),
                is_admin: false,
            },
        ]);
        let sub_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(u64, NodeId, PathBuf, bool)>::new()));
        let sub_calls_c = std::sync::Arc::clone(&sub_calls);
        app.on_subtree_rescan_request = Some(Box::new(move |gen_id, id, path, admin| {
            sub_calls_c.lock().unwrap().push((gen_id, id, path, admin));
        }));
        app.apply_sidebar_actions(vec![SidebarAction::RescanFolder(dir2)]);
        assert_eq!(*calls.lock().unwrap(), 2);
        assert_eq!(sub_calls.lock().unwrap().len(), 1);
        assert_eq!(sub_calls.lock().unwrap()[0].1, dir2);
    }

    #[test]
    #[allow(clippy::result_large_err)]
    fn subtree_rescan_modal_shutdown_recovery_and_retry_flows() {
        let mut app = TroyUiApp::new(test_services(false));
        let (tree, dir, file) = test_tree();
        app.state.complete_scan_with_tree(1, tree);

        app.state.current_root = dir;
        app.handle_shortcut(ShortcutAction::RescanCurrent);
        assert_eq!(app.state.take_pending_subtree_rescans().len(), 1);

        app.state
            .collector
            .stage(
                app.state.tree.as_ref().unwrap(),
                file,
                app.services.policy.as_ref(),
            )
            .unwrap();
        app.lock_collector_for_task(77);
        app.request_rescan_node(dir);
        assert!(app.state.active_error_toast().is_some());

        app.set_startup_notice("Preferences restored from backup".into());
        assert!(app.startup_notice.is_some());
        app.apply_chrome_actions(vec![ChromeAction::DismissStartupNotice]);
        assert!(app.startup_notice.is_none());

        app.set_crash_recovery_report(JanitorRecoveryReport {
            removed_temp_files: vec![PathBuf::from("a.troy_part")],
            ..JanitorRecoveryReport::default()
        });
        assert!(app.crash_recovery_report.is_some());
        app.apply_chrome_actions(vec![ChromeAction::DismissRecoveryBanner]);
        assert!(app.crash_recovery_report.is_none());

        let logs_opened = Arc::new(std::sync::Mutex::new(0usize));
        let logs_c = Arc::clone(&logs_opened);
        app.on_open_logs_dir = Some(Box::new(move || {
            *logs_c.lock().unwrap() += 1;
        }));
        app.apply_chrome_actions(vec![
            ChromeAction::OpenLogsDir,
            ChromeAction::DismissErrorToast,
            ChromeAction::DismissFailureHistory,
        ]);
        assert_eq!(*logs_opened.lock().unwrap(), 1);

        app.state.record_failure_report(
            "backup",
            0,
            0,
            vec![troy_state::OperationFailureItem::new(
                r"C:\Root\Sub\file.bin",
                "locked",
                None,
            )],
            None,
        );
        app.apply_chrome_actions(vec![ChromeAction::RetryFailedItems]);
        assert!(app.state.active_error_toast().is_some());

        app.on_retry_failed_items = Some(Box::new(|_, _| Ok(55)));
        app.apply_chrome_actions(vec![ChromeAction::RetryFailedItems]);
        assert!(app.state.latest_failure_report().is_none());

        app.open_restore_dialog(Some(RestoreSource::ZipArchive(PathBuf::from("a.zip"))));
        assert!(app.is_modal_active());
        app.restore_dialog = None;
        assert!(!app.is_modal_active());

        let ctx = Context::default();
        let (mut out, _) = app.render_frame(&ctx, egui::RawInput::default(), 0.016);
        out.textures_delta.clear();

        app.request_shutdown_confirm();
        assert!(app.is_modal_active());
        let (mut out, _) = app.render_frame(&ctx, egui::RawInput::default(), 0.016);
        out.textures_delta.clear();
        app.shutdown_confirm = None;
        app.shutdown_mode = ShutdownMode::DrainAndClose;
        let (mut out, _) = app.render_frame(&ctx, egui::RawInput::default(), 0.016);
        out.textures_delta.clear();
        assert!(app.shutdown_close_sent);

        app.state.start_scan(PathBuf::from(r"C:\S"), "S", false, 0.0, false);
        let cancelled = Arc::new(std::sync::Mutex::new(Vec::new()));
        let cancelled_c = Arc::clone(&cancelled);
        app.on_scan_cancelled = Some(Box::new(move |id| {
            cancelled_c.lock().unwrap().push(id);
        }));
        app.handle_shortcut(ShortcutAction::TriggerDelete);
        assert!(!app.confirm_delete_dialog);
        let mut esc = egui::RawInput::default();
        esc.events.push(egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        app.shutdown_mode = ShutdownMode::Running;
        let (mut out, _) = app.render_frame(&ctx, esc, 0.016);
        out.textures_delta.clear();
        assert!(app.state.active_scans.is_empty());
        assert_eq!(cancelled.lock().unwrap().len(), 1);

        let _ = app.ensure_task_queue();
        app.confirm_cancel_all_paused = Some(vec![10]);
        app.apply_task_queue_actions(vec![TaskQueueAction::RequestCancelAll]);
        assert_eq!(app.confirm_cancel_all_paused.as_deref(), Some(&[10][..]));

        app.state.collector.retain_in_flight_tasks(&[]);
        app.state.collector.clear();
        app.state
            .collector
            .stage(
                app.state.tree.as_ref().unwrap(),
                file,
                app.services.policy.as_ref(),
            )
            .unwrap();
        app.state.collector.start_delete_countdown();
        assert!(app.has_pending_mutations());
        let (mut out, _) = app.render_frame(&ctx, egui::RawInput::default(), 5.0);
        out.textures_delta.clear();
        assert!(!app.state.collector.is_countdown_active());
        assert!(!app.state.collector.is_empty());

        app.state.collector.start_delete_countdown();
        for _ in 0..105 {
            let (mut out, _) = app.render_frame(&ctx, egui::RawInput::default(), 0.1);
            out.textures_delta.clear();
        }
        assert!(app.task_queue.is_some());

        app.state.record_failure_report(
            "delete",
            0,
            0,
            vec![troy_state::OperationFailureItem::new(
                r"C:\Root\Sub\file.bin",
                "locked",
                None,
            )],
            None,
        );
        app.on_retry_failed_items = None;
        app.apply_chrome_actions(vec![ChromeAction::RetryFailedItems]);
        assert!(app.state.active_error_toast().is_some());

        app.on_retry_failed_items = Some(Box::new(|_, _| {
            Err(RichError::new(
                troy_model::RichErrorCode::UnclassifiedIo,
                troy_model::ErrorSubsystem::DeletionEngine,
                troy_model::OperationStage::UnlinkPermanent,
                troy_model::FailureSide::Source,
                "err.retry",
                "err.rem",
            )
            .with_technical_detail("retry denied"))
        }));
        app.apply_chrome_actions(vec![ChromeAction::RetryFailedItems]);
        assert!(app
            .state
            .active_error_toast()
            .is_some_and(|t| t.text.contains("retry denied")));

        app.last_volume_refresh = None;
        app.refresh_volumes_in_background();
        for _ in 0..50 {
            if app.poll_volume_refresh() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        let entries = app.collector_entries_for_sources(&[BackupSourceItem {
            path: PathBuf::from(r"C:\Missing\item.bin"),
            name: "item.bin".into(),
            allocated_bytes: 42,
            is_dir: false,
        }]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].allocated_bytes, 42);

        app.apply_overview_actions(vec![OverviewAction::OpenRestoreDialog]);
        assert!(app.restore_dialog.is_some());
        app.restore_dialog = None;

        app.apply_task_queue_actions(vec![TaskQueueAction::RestoreFromTask(999)]);
        assert!(app.restore_dialog.is_some());
        app.restore_dialog = None;

        app.state.collector.retain_in_flight_tasks(&[]);
        app.state.collector.clear();
        app.state
            .collector
            .stage(
                app.state.tree.as_ref().unwrap(),
                file,
                app.services.policy.as_ref(),
            )
            .unwrap();
        let file_path = app.state.tree.as_ref().unwrap().full_path(file);
        app.apply_collector_actions(vec![CollectorAction::UnstagePath(file_path)]);
        assert!(app.state.collector.is_empty());

        app.state.clear_failure_history();
        app.apply_collector_actions(vec![CollectorAction::RetryFailedItems]);
    }

    #[test]
    #[allow(clippy::result_large_err)]
    fn app_full_modal_shortcuts_export_remote_restore_and_queue_coverage() {
        use egui_kittest::kittest::Queryable;

        for key in [
            Key::Enter,
            Key::Backspace,
            Key::Escape,
            Key::Space,
            Key::Delete,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::PageUp,
            Key::PageDown,
            Key::Home,
            Key::End,
            Key::F5,
            Key::D,
            Key::R,
            Key::H,
            Key::O,
            Key::Z,
        ] {
            let mut input = InputState::default();
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            });
            let _ = extract_shortcuts(&input);
            let mapped = map_egui_key(key);
            assert_eq!(mapped.is_some(), key != Key::Z);
        }

        let mut app = TroyUiApp::with_preset(test_services(false), MotionPreset::Eco);
        app.host_config.embedded_mode = true;
        let nav_parent = Arc::new(std::sync::Mutex::new(0usize));
        let nav_root = Arc::new(std::sync::Mutex::new(0usize));
        let partial_stops = Arc::new(std::sync::Mutex::new(0usize));
        let owner_reqs = Arc::new(std::sync::Mutex::new(0usize));
        let theme_changes = Arc::new(std::sync::Mutex::new(0usize));
        let embedded_scans = Arc::new(std::sync::Mutex::new(0usize));
        let np = Arc::clone(&nav_parent);
        let nr = Arc::clone(&nav_root);
        let ps = Arc::clone(&partial_stops);
        let or = Arc::clone(&owner_reqs);
        let tc = Arc::clone(&theme_changes);
        let es = Arc::clone(&embedded_scans);
        app.on_navigate_parent = Some(Box::new(move || *np.lock().unwrap() += 1));
        app.on_navigate_root = Some(Box::new(move || *nr.lock().unwrap() += 1));
        app.on_stop_and_show_partial = Some(Box::new(move |_| *ps.lock().unwrap() += 1));
        app.on_request_index_owners = Some(Box::new(move || *or.lock().unwrap() += 1));
        app.on_theme_change = Some(Box::new(move |_| *tc.lock().unwrap() += 1));
        app.on_scan_request = Some(Box::new(move |_, _, _, _| *es.lock().unwrap() += 1));

        app.handle_shortcut(ShortcutAction::RescanCurrent);
        app.handle_shortcut(ShortcutAction::RescanAll);
        assert_eq!(*embedded_scans.lock().unwrap(), 2);

        app.apply_chrome_actions(vec![
            ChromeAction::StepUp,
            ChromeAction::NavigateParent,
            ChromeAction::NavigateRoot,
            ChromeAction::SetTheme(ThemeMode::Dark),
        ]);
        assert_eq!(*nav_parent.lock().unwrap(), 1);
        assert_eq!(*nav_root.lock().unwrap(), 1);
        assert_eq!(*theme_changes.lock().unwrap(), 1);

        let ctx = Context::default();
        let (mut out, _) = app.render_frame(&ctx, egui::RawInput::default(), 0.016);
        out.textures_delta.clear();

        app.host_config.embedded_mode = false;
        let (tree, dir, file) = test_tree();
        app.state.complete_scan_with_tree(1, tree);

        app.handle_shortcut(ShortcutAction::RescanAll);
        assert_eq!(*embedded_scans.lock().unwrap(), 3);
        app.state.select_node(Some(file));
        app.handle_shortcut(ShortcutAction::ToggleQuickPreview);
        assert!(app.state.preview.is_some());
        app.handle_shortcut(ShortcutAction::ToggleQuickPreview);
        assert!(app.state.preview.is_none());
        app.handle_shortcut(ShortcutAction::StageSelected);
        assert!(app.state.collector.contains_node(file));
        app.handle_shortcut(ShortcutAction::TriggerDelete);
        assert!(app.confirm_delete_dialog);
        app.confirm_delete_dialog = false;

        app.set_marks(vec![file], false);
        assert!(app.state.collector.is_empty());
        app.set_marks(vec![file], true);
        assert!(app.state.collector.contains_node(file));

        app.apply_owner_actions(vec![
            OwnerFilterAction::ToggleOwner(0),
            OwnerFilterAction::SelectAll,
            OwnerFilterAction::ClearAll,
            OwnerFilterAction::RequestIndexOwners,
        ]);
        assert_eq!(*owner_reqs.lock().unwrap(), 1);

        let sid = app.state.start_scan(PathBuf::from(r"C:\A"), "A", false, 0.0, false);
        app.apply_scanning_actions(vec![ScanningAction::StopAndShowPartial(sid)]);
        assert_eq!(*partial_stops.lock().unwrap(), 1);
        app.on_stop_and_show_partial = None;
        app.apply_scanning_actions(vec![ScanningAction::StopAndShowPartial(sid)]);
        assert!(app.state.active_scans.is_empty());

        app.pick_folder = Some(Box::new(|| Some(PathBuf::new())));
        app.apply_overview_actions(vec![
            OverviewAction::ScanFolder,
            OverviewAction::OpenNetworkFolderDialog,
        ]);
        assert!(app.network_folder_dialog.is_some());
        app.network_folder_dialog = None;

        app.apply_collector_actions(vec![
            CollectorAction::SetSearchQuery("file".into()),
            CollectorAction::ToggleSort(troy_state::CollectorSortColumn::Size),
        ]);
        let tmp_xlsx = std::env::temp_dir().join(format!(
            "troy_ui_app_export_{}.xlsx",
            std::process::id()
        ));
        let tmp_c = tmp_xlsx.clone();
        app.pick_save_xlsx = Some(Box::new(move |_| Some(tmp_c.clone())));
        app.apply_collector_actions(vec![CollectorAction::ExportXlsx]);
        let _ = std::fs::remove_file(&tmp_xlsx);
        app.pick_save_xlsx = Some(Box::new(|_| Some(PathBuf::from(r"Z:\nonexistent_dir_xyz\out.xlsx"))));
        app.apply_collector_actions(vec![CollectorAction::ExportXlsx]);
        app.state.collector.search_query = "no_such_match_xyz".into();
        app.apply_collector_actions(vec![CollectorAction::ExportXlsx]);
        app.state.collector.search_query.clear();

        app.last_backup_dir = Some(std::env::temp_dir());
        app.apply_collector_actions(vec![CollectorAction::OpenBackupDialog]);
        assert!(app.backup_dialog.is_some());
        app.backup_dialog = None;

        let _ = app.ensure_task_queue();
        app.apply_task_queue_actions(vec![
            TaskQueueAction::Pause(1),
            TaskQueueAction::Resume(1),
            TaskQueueAction::Retry(1),
            TaskQueueAction::SkipFile(1),
            TaskQueueAction::Cancel(1),
            TaskQueueAction::Dismiss(1),
            TaskQueueAction::DismissCompleted,
        ]);

        let tmp_root = std::env::temp_dir().join(format!("troy_ui_app_cov_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_root);
        let src_file = tmp_root.join("sample.txt");
        let _ = std::fs::write(&src_file, b"hello world");
        let bak_dir = tmp_root.join("bak_out");
        let _ = std::fs::create_dir_all(&bak_dir);

        let dir_changed = Arc::new(std::sync::Mutex::new(0usize));
        let dc = Arc::clone(&dir_changed);
        app.on_backup_dir_change = Some(Box::new(move |_| *dc.lock().unwrap() += 1));

        let mut bdialog = BackupDialogState::from_sources(vec![BackupSourceItem {
            path: src_file.clone(),
            name: "sample.txt".into(),
            allocated_bytes: 11,
            is_dir: false,
        }]);
        bdialog.destination_dir = bak_dir.to_string_lossy().into_owned();
        bdialog.prefilled_dir_missing = true;
        bdialog.confirming = true;
        app.backup_dialog = Some(bdialog);

        app.state.clock.set_preset(MotionPreset::Reduced);
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, a: &mut TroyUiApp| {
                a.render_ui(ui, 0.016);
            },
            app,
        );
        harness.set_size(egui::vec2(1280.0, 820.0));
        harness.run();
        if let Some(btn) = harness.query_by_label("Confirm & Start") {
            btn.click();
            harness.run();
        }
        assert!(*dir_changed.lock().unwrap() >= 1);

        let mut rdialog = RestoreDialogState::with_source(&RestoreSource::ZipArchive(
            tmp_root.join("demo.zip"),
        ));
        rdialog.destination_dir = bak_dir.to_string_lossy().into_owned();
        rdialog.set_preflight_fn(Arc::new(move |_| {
            Ok(troy_platform::RestorePreflightReport {
                effective_destination: bak_dir.clone(),
                file_count: 1,
                dir_count: 0,
                symlink_count: 0,
                total_uncompressed_bytes: 10,
                total_compressed_bytes: 10,
                available_space_bytes: Some(10_000),
                conflicting_files: vec![],
                threats: vec![],
                manifest_present: true,
                checksums_verified: true,
            })
        }));
        rdialog.start_preflight(harness.state().host_config.strings.as_ref());
        for _ in 0..40 {
            if rdialog.poll_preflight(harness.state().host_config.strings.as_ref()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        harness.state_mut().restore_dialog = Some(rdialog);
        harness.run();
        harness.get_by_label("Restore").click();
        harness.run();
        assert!(harness.state().restore_dialog.is_some());

        harness.state_mut().on_restore_request = Some(Box::new(|_| {
            Err(RichError::new(
                troy_model::RichErrorCode::UnclassifiedIo,
                troy_model::ErrorSubsystem::RestoreEngine,
                troy_model::OperationStage::PreflightValidation,
                troy_model::FailureSide::Destination,
                "err.restore",
                "err.rem",
            )
            .with_technical_detail("restore fail"))
        }));
        harness.get_by_label("Restore").click();
        harness.run();
        assert!(harness.state().restore_dialog.is_some());

        harness.state_mut().on_restore_request = Some(Box::new(|_| Ok(88)));
        harness.get_by_label("Restore").click();
        harness.run();
        assert!(harness.state().restore_dialog.is_none());

        let choices = Arc::new(std::sync::Mutex::new(Vec::new()));
        let ch = Arc::clone(&choices);
        harness.state_mut().on_shutdown_choice = Some(Box::new(move |c| {
            ch.lock().unwrap().push(c);
        }));
        harness.state_mut().request_shutdown_confirm();
        harness.run();
        harness.get_by_label("Return to work").click();
        harness.run();
        harness.state_mut().request_shutdown_confirm();
        harness.run();
        harness.get_by_label("Cancel safely, roll back and exit").click();
        harness.run_steps(2);
        assert_eq!(choices.lock().unwrap().len(), 2);

        harness.state_mut().shutdown_mode = ShutdownMode::Running;
        harness.state_mut().confirm_delete_dialog = true;
        harness.state_mut().state.collector.retain_in_flight_tasks(&[]);
        harness.state_mut().state.collector.clear();
        let tree_clone = harness.state().state.tree.clone().unwrap();
        let pol = Arc::clone(&harness.state().services.policy);
        let _ = harness
            .state_mut()
            .state
            .collector
            .stage(&tree_clone, dir, pol.as_ref());
        harness.run();
        if let Some(btn) = harness.query_all_by_label("Cancel").last() {
            btn.click();
            harness.run();
        }
        assert!(!harness.state().confirm_delete_dialog);

        harness.state_mut().network_folder_dialog = Some(NetworkFolderDialogState::with_path(
            tmp_root.to_string_lossy().into_owned(),
        ));
        harness.run();
        if let Some(btn) = harness.query_all_by_label("Cancel").last() {
            btn.click();
            harness.run();
        }
        assert!(harness.state().network_folder_dialog.is_none());

        if let Some(mgr) = &harness.state().task_queue {
            mgr.shutdown_gracefully();
        }
        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    struct StubRemotePicker;

    impl crate::host::DestinationPickerProvider for StubRemotePicker {
        fn list_profiles(&self) -> Vec<crate::host::SavedDestinationProfile> {
            vec![crate::host::SavedDestinationProfile {
                id: "p1".into(),
                name: "Office NAS".into(),
                protocol: "SFTP".into(),
                default_path: "/backups".into(),
                requires_password_prompt: false,
                blocked_by_policy: None,
            }]
        }

        fn browse_subfolders(
            &self,
            _profile_id: &str,
            _path: &str,
            _inline_secret: Option<&str>,
        ) -> crate::host::RemoteBrowseOutcome {
            crate::host::RemoteBrowseOutcome::Entries(vec![])
        }

        fn probe_free_space(
            &self,
            _profile_id: &str,
            _path: &str,
            _inline_secret: Option<&str>,
        ) -> Result<Option<u64>, String> {
            Ok(Some(10_000_000_000))
        }
    }

    #[test]
    #[allow(clippy::result_large_err)]
    fn app_covers_remote_backup_banners_cancel_all_and_delete_retry() {
        use egui_kittest::kittest::Queryable;

        let mut app = TroyUiApp::new(test_services(false));
        let _ = app.services.volumes.list_volumes();
        app.request_rescan_node(NodeId::ROOT);
        app.retry_failed_items();
        app.apply_task_queue_actions(vec![TaskQueueAction::DismissCompleted]);
        app.apply_collector_actions(vec![
            CollectorAction::Unstage(NodeId(99)),
            CollectorAction::UnstagePath(PathBuf::from(r"C:\Nope")),
            CollectorAction::OpenBackupDialog,
        ]);
        app.shutdown_mode = ShutdownMode::DrainAndClose;
        app.request_shutdown_confirm();
        app.shutdown_mode = ShutdownMode::Running;

        let (tree, dir, file) = test_tree();
        app.state.complete_scan_with_tree(1, tree);
        app.request_rescan_node(NodeId::ROOT);
        app.set_marks(vec![dir], true);
        app.state.collector.start_delete_countdown();
        app.set_marks(vec![file], true);
        app.state.collector.cancel_delete();
        app.state.collector.clear();
        app.set_crash_recovery_report(JanitorRecoveryReport {
            removed_temp_files: vec![PathBuf::from("x.troy_part")],
            ..JanitorRecoveryReport::default()
        });
        app.set_startup_notice("Preferences recovered".into());

        let file_path = app.state.tree.as_ref().unwrap().full_path(file);
        app.state
            .collector
            .stage(
                app.state.tree.as_ref().unwrap(),
                file,
                app.services.policy.as_ref(),
            )
            .unwrap();
        let delete_report = troy_platform::DeleteBatchReport {
            succeeded: vec![],
            failed: vec![(file_path.clone(), "locked".into())],
            total_freed_bytes: 0,
        };
        app.state.apply_delete_report(&delete_report);
        app.apply_chrome_actions(vec![ChromeAction::RetryFailedItems]);
        assert!(app.task_queue.is_some());

        app.state.collector.retain_in_flight_tasks(&[]);
        app.state.collector.clear();
        app.state
            .collector
            .stage(
                app.state.tree.as_ref().unwrap(),
                file,
                app.services.policy.as_ref(),
            )
            .unwrap();
        app.state.apply_delete_report(&delete_report);
        app.state.clear_failure_history();
        app.apply_collector_actions(vec![CollectorAction::RetryFailedItems]);
        assert!(app.state.active_info_toast().is_some());

        app.host_config.destination_picker = Some(Arc::new(StubRemotePicker));
        let tmp_dir =
            std::env::temp_dir().join(format!("troy_ui_remote_cov_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let src_file = tmp_dir.join("a.bin");
        let _ = std::fs::write(&src_file, b"payload");
        let make_remote_dialog = || {
            let mut bd = BackupDialogState::from_sources(vec![BackupSourceItem {
                path: src_file.clone(),
                name: "a.bin".into(),
                allocated_bytes: 7,
                is_dir: false,
            }]);
            bd.use_saved_connection = true;
            bd.selected_profile_id = Some("p1".into());
            bd.remote_path = "/backups".into();
            bd.remote_free_space = Some(Some(10_000_000_000));
            bd.confirming = true;
            bd
        };

        app.state.clock.set_preset(MotionPreset::Reduced);
        let mut harness = egui_kittest::Harness::new_ui_state(
            |ui, a: &mut TroyUiApp| {
                a.render_ui(ui, 0.016);
            },
            app,
        );
        harness.set_size(egui::vec2(1280.0, 820.0));
        harness.run();

        harness.state_mut().backup_dialog = Some(make_remote_dialog());
        harness.run();
        harness.get_by_label("Confirm & Start").click();
        harness.run();
        assert!(harness.state().backup_dialog.is_some());
        assert!(harness.state().state.active_error_toast().is_some());

        harness.state_mut().on_remote_backup_confirm = Some(Box::new(|_, _| {
            Err(RichError::new(
                troy_model::RichErrorCode::TransientNetworkFailure,
                troy_model::ErrorSubsystem::SmbNetwork,
                troy_model::OperationStage::WriteStagingStream,
                troy_model::FailureSide::Destination,
                "err.remote",
                "err.rem",
            )
            .with_technical_detail("remote down"))
        }));
        if let Some(bd) = harness.state_mut().backup_dialog.as_mut() {
            bd.confirming = true;
        }
        harness.run();
        harness.get_by_label("Confirm & Start").click();
        harness.run();
        assert!(harness.state().backup_dialog.is_some());

        harness.state_mut().on_remote_backup_confirm = Some(Box::new(|_, _| Ok(501)));
        if let Some(bd) = harness.state_mut().backup_dialog.as_mut() {
            bd.confirming = true;
        }
        harness.run();
        harness.get_by_label("Confirm & Start").click();
        harness.run();
        assert!(harness.state().backup_dialog.is_none());

        harness.state_mut().state.collector.retain_in_flight_tasks(&[]);
        harness.state_mut().state.collector.clear();
        let tree_clone = harness.state().state.tree.clone().unwrap();
        let pol = Arc::clone(&harness.state().services.policy);
        let _ = harness
            .state_mut()
            .state
            .collector
            .stage(&tree_clone, dir, pol.as_ref());
        harness.state_mut().state.collector.start_delete_countdown();
        harness.state_mut().request_shutdown_confirm();
        harness.run();
        harness.get_by_label("Wait for completion and exit").click();
        harness.run_steps(2);
        assert_eq!(harness.state().shutdown_mode, ShutdownMode::DrainAndClose);
        harness.state_mut().shutdown_mode = ShutdownMode::Running;
        harness.state_mut().state.collector.cancel_delete();

        let copy_id = harness.state_mut().ensure_task_queue().enqueue_backup(
            troy_platform::BackupRequest {
                destination_dir: tmp_dir.clone(),
                target_name: "copy_out".into(),
                mode: troy_platform::BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: src_file.clone(),
                    name: "a.bin".into(),
                    allocated_bytes: 7,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
        );
        let zip_id = harness.state_mut().ensure_task_queue().enqueue_backup(
            troy_platform::BackupRequest {
                destination_dir: tmp_dir.clone(),
                target_name: "zip_out.zip".into(),
                mode: troy_platform::BackupMode::Zip(troy_platform::ZipCompressionLevel::Medium),
                sources: vec![BackupSourceItem {
                    path: src_file.clone(),
                    name: "a.bin".into(),
                    allocated_bytes: 7,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
        );
        harness
            .state_mut()
            .apply_task_queue_actions(vec![TaskQueueAction::RestoreFromTask(copy_id)]);
        assert!(harness.state().restore_dialog.is_some());
        harness.state_mut().restore_dialog = None;
        harness
            .state_mut()
            .apply_task_queue_actions(vec![TaskQueueAction::RestoreFromTask(zip_id)]);
        assert!(harness.state().restore_dialog.is_some());
        harness.state_mut().restore_dialog = None;

        let bad_id = harness.state_mut().ensure_task_queue().enqueue_backup(
            troy_platform::BackupRequest {
                destination_dir: tmp_dir.clone(),
                target_name: "paused_out".into(),
                mode: troy_platform::BackupMode::Copy,
                sources: vec![BackupSourceItem {
                    path: tmp_dir.join("missing_file_xyz.bin"),
                    name: "missing_file_xyz.bin".into(),
                    allocated_bytes: 7,
                    is_dir: false,
                }],
                delete_originals_after: false,
            },
        );
        let locked_entry = CollectorEntry {
            node_id: Some(file),
            path: file_path.clone(),
            name: "file.bin".into(),
            allocated_bytes: 1000,
            logical_bytes: 1000,
            is_dir: false,
            flags: NodeFlags::FILE,
            created_unix_secs: None,
            modified_unix_secs: None,
        };
        let tree_for_lock = harness.state().state.tree.clone();
        harness.state_mut().state.collector.lock_specific_paths_for_task(
            bad_id,
            tree_for_lock.as_ref(),
            vec![locked_entry],
        );
        if let Some(mgr) = &harness.state().task_queue {
            mgr.pause_task(bad_id);
        }
        harness.state_mut().confirm_cancel_all_paused = Some(vec![]);
        harness
            .state_mut()
            .apply_task_queue_actions(vec![TaskQueueAction::RequestCancelAll]);
        harness.run_steps(2);
        let cont_btns: Vec<_> = harness.query_all_by_label("Continue").collect();
        if let Some(btn) = cont_btns.last() {
            btn.click();
            harness.run_steps(2);
        }
        if let Some(mgr) = &harness.state().task_queue {
            mgr.pause_task(bad_id);
        }
        harness.state_mut().confirm_cancel_all_paused = Some(vec![bad_id]);
        harness.run_steps(2);
        let cancel_btns: Vec<_> = harness.query_all_by_label("Cancel All").collect();
        if let Some(btn) = cancel_btns.last() {
            btn.click();
            harness.run_steps(3);
        }
        if let Some(mgr) = &harness.state().task_queue {
            mgr.cancel_task(bad_id);
        }
        for _ in 0..20 {
            harness.step();
            if harness.state().state.collector.contains_node(file) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        if let Some(mgr) = &harness.state().task_queue {
            mgr.shutdown_gracefully();
        }
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
