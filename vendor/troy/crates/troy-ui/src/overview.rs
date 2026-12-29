use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::host::mask_path_for_streamer;
use crate::strings::{DefaultEnglishStrings, TroyStrings};
use crate::theme::paint_ambient_glow;
use crate::widgets::{button, hover, icon, line, sweep, title, Icon, Kind};
use egui::{
    pos2, vec2, Align, Align2, Color32, Context, CornerRadius, FontId, Key, Layout, Painter, Pos2,
    Rect, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, Window,
};
use std::f32::consts::{FRAC_PI_2, TAU};
use troy_model::path_norm::{
    classify_windows_path_bytes, extract_unc_share_root_safe, is_blocked_windows_device_path,
    WindowsPathKind,
};
use troy_model::{format_size, DiskInfo, DriveMediaType, SizeUnit, SourceKind, ThemePalette};
use troy_model::{GaugeLevel, MotionPreset};
use troy_platform::NetworkConnectResult;
use troy_state::AppState;

use crate::theme::{gauge_color, paint_card_frame, scale_alpha, to_color32};

const NARROW_WIDTH: f32 = 640.;
const MAX_CONTENT_WIDTH: f32 = 1380.;
const UNKNOWN_VALUE: &str = "—";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverviewAction {
    ScanVolume {
        path: PathBuf,
        label: String,
        is_admin: bool,
        is_hdd: bool,
    },
    QuickRescan {
        path: PathBuf,
        label: String,
        is_admin: bool,
    },
    ScanFolder,
    OpenNetworkFolderDialog,
    OpenRestoreDialog,
    RevealPath(PathBuf),
    UnstarFolder(PathBuf),
    DropPaths(Vec<PathBuf>),
}

#[derive(Clone, Copy)]
pub struct OverviewOptions<'a> {
    pub strings: &'a dyn TroyStrings,
    pub streamer_mode: bool,
}

impl OverviewOptions<'static> {
    #[must_use]
    pub fn english() -> Self {
        Self {
            strings: &DefaultEnglishStrings,
            streamer_mode: false,
        }
    }
}

pub type NetworkFolderConnectFn =
    Arc<dyn Fn(&Path, Option<&str>, Option<&str>) -> NetworkConnectResult + Send + Sync>;

pub type NetworkFolderRollbackFn = Arc<dyn Fn(&Path) + Send + Sync>;

type PendingConnectSlot = Arc<Mutex<Option<(PathBuf, NetworkConnectResult)>>>;

#[derive(Clone, Default)]
pub struct NetworkFolderDialogState {
    pub path_input: String,
    pub use_credentials: bool,
    pub username: String,
    pub password: String,
    pub show_password: bool,
    pub error: Option<String>,
    pending_connect: Option<PendingConnectSlot>,
    pending_cancel: Option<Arc<AtomicBool>>,
    rollback: Option<NetworkFolderRollbackFn>,
}

impl std::fmt::Debug for NetworkFolderDialogState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkFolderDialogState")
            .field("path_input", &self.path_input)
            .field("use_credentials", &self.use_credentials)
            .field("username", &self.username)
            .field("show_password", &self.show_password)
            .field("error", &self.error)
            .field("connecting", &self.pending_connect.is_some())
            .finish_non_exhaustive()
    }
}

impl NetworkFolderDialogState {
    #[must_use]
    pub fn with_path(path_input: String) -> Self {
        Self {
            path_input,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn is_connecting(&self) -> bool {
        self.pending_connect.is_some()
    }

    pub fn set_rollback(&mut self, rollback: NetworkFolderRollbackFn) {
        self.rollback = Some(rollback);
    }

    pub fn cancel_pending(&mut self) {
        let slot = self.pending_connect.take();
        let flag = self.pending_cancel.take();
        self.password.clear();
        let (Some(slot), Some(flag)) = (slot, flag) else {
            return;
        };
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        flag.store(true, Ordering::SeqCst);
        if let Some((path, NetworkConnectResult::Ready)) = guard.take() {
            if let Some(rollback) = &self.rollback {
                rollback(&path);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkFolderDialogOutcome {
    KeepOpen,
    Cancelled,
    Confirmed(PathBuf),
}

pub fn normalize_scan_folder_path(raw: &str) -> Result<PathBuf, String> {
    normalize_scan_folder_path_with_strings(raw, &DefaultEnglishStrings)
}

pub fn normalize_scan_folder_path_with_strings(
    raw: &str,
    strings: &dyn TroyStrings,
) -> Result<PathBuf, String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err(strings.ov_path_empty_error().into_owned());
    }

    let is_unc_like = trimmed.starts_with("\\\\") || trimmed.starts_with("//");
    if is_unc_like {
        let normalized = trimmed.replace('/', "\\");
        return match classify_windows_path_bytes(&normalized) {
            WindowsPathKind::BlockedDeviceNamespace { .. } => {
                Err(strings.ov_device_path_error().into_owned())
            }
            WindowsPathKind::MalformedExtendedEmpty => {
                Err(strings.ov_invalid_path_error().into_owned())
            }
            WindowsPathKind::ExtendedDrive { .. } | WindowsPathKind::ExtendedVolumeGuid { .. } => {
                Ok(PathBuf::from(normalized))
            }
            WindowsPathKind::ExtendedUnc { .. } | WindowsPathKind::StandardUnc { .. } => {
                if extract_unc_share_root_safe(&normalized).is_some() {
                    Ok(PathBuf::from(normalized))
                } else {
                    Err(strings.ov_unc_incomplete_error().into_owned())
                }
            }
            WindowsPathKind::StandardLocalOrRelative { .. } => Ok(PathBuf::from(normalized)),
        };
    }

    #[cfg(windows)]
    {
        Ok(PathBuf::from(trimmed.replace('/', "\\")))
    }
    #[cfg(not(windows))]
    {
        Ok(PathBuf::from(trimmed))
    }
}

fn poll_pending_connect(dialog: &mut NetworkFolderDialogState) -> Option<PathBuf> {
    let finished = dialog
        .pending_connect
        .as_ref()
        .and_then(|slot| slot.lock().unwrap_or_else(|e| e.into_inner()).take());
    let (path, res) = finished?;
    dialog.pending_connect = None;
    dialog.pending_cancel = None;
    match res {
        NetworkConnectResult::Ready => {
            dialog.password.clear();
            Some(path)
        }
        NetworkConnectResult::AuthRequired(msg) => {
            dialog.use_credentials = true;
            dialog.error = Some(msg);
            None
        }
        NetworkConnectResult::Failed(msg) => {
            dialog.error = Some(msg);
            None
        }
    }
}

fn start_connect(
    dialog: &mut NetworkFolderDialogState,
    repaint: Option<Context>,
    path: PathBuf,
    conn: &NetworkFolderConnectFn,
    strings: &dyn TroyStrings,
) {
    let slot: PendingConnectSlot = Arc::new(Mutex::new(None));
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_slot = Arc::clone(&slot);
    let worker_cancel = Arc::clone(&cancel);
    let worker_conn = Arc::clone(conn);
    let rollback = dialog.rollback.clone();
    let user = dialog
        .use_credentials
        .then(|| dialog.username.trim().to_string());
    let pass = dialog.use_credentials.then(|| dialog.password.clone());
    let panic_text = strings.ov_connect_start_failed("internal error");
    let spawned = thread::Builder::new()
        .name("troy-net-connect".to_string())
        .spawn(move || {
            if worker_cancel.load(Ordering::SeqCst) {
                return;
            }
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                worker_conn(&path, user.as_deref(), pass.as_deref())
            }))
            .unwrap_or(NetworkConnectResult::Failed(panic_text));
            let mut guard = worker_slot.lock().unwrap_or_else(|e| e.into_inner());
            if worker_cancel.load(Ordering::SeqCst) {
                if matches!(res, NetworkConnectResult::Ready) {
                    if let Some(rollback) = &rollback {
                        rollback(&path);
                    }
                }
                return;
            }
            *guard = Some((path, res));
            drop(guard);
            if let Some(ctx) = repaint {
                ctx.request_repaint();
            }
        });
    match spawned {
        Ok(_) => {
            dialog.pending_connect = Some(slot);
            dialog.pending_cancel = Some(cancel);
            dialog.error = None;
        }
        Err(err) => {
            dialog.pending_connect = None;
            dialog.pending_cancel = None;
            dialog.error = Some(strings.ov_connect_start_failed(&err.to_string()));
        }
    }
}

pub fn show_network_folder_dialog(
    ctx: &Context,
    dialog: &mut NetworkFolderDialogState,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    connector: Option<&NetworkFolderConnectFn>,
) -> NetworkFolderDialogOutcome {
    show_network_folder_dialog_with_options(
        ctx,
        dialog,
        palette,
        pick_folder,
        connector,
        &OverviewOptions::english(),
    )
}

pub fn show_network_folder_dialog_with_options(
    ctx: &Context,
    dialog: &mut NetworkFolderDialogState,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    connector: Option<&NetworkFolderConnectFn>,
    opts: &OverviewOptions<'_>,
) -> NetworkFolderDialogOutcome {
    let strings = opts.strings;
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        dialog.cancel_pending();
        return NetworkFolderDialogOutcome::Cancelled;
    }

    if let Some(path) = poll_pending_connect(dialog) {
        return NetworkFolderDialogOutcome::Confirmed(path);
    }

    let mut outcome = NetworkFolderDialogOutcome::KeepOpen;
    let mut is_open = true;
    let connecting = dialog.is_connecting();
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let err_col = to_color32(palette.critical);

    let vp = ctx.input(|i| i.viewport_rect());
    let dialog_w = 520.0_f32.min((vp.width() - 24.0).max(280.0));
    let dialog_h: f32 = if dialog.use_credentials { 320.0 } else { 236.0 };

    Window::new(strings.ov_network_dialog_title().as_ref())
        .open(&mut is_open)
        .collapsible(false)
        .resizable(false)
        .constrain(true)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .min_size([dialog_w, dialog_h.min((vp.height() - 24.0).max(160.0))])
        .max_width(dialog_w)
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            ui.label(
                RichText::new(strings.ov_network_dialog_prompt().as_ref())
                    .strong()
                    .color(primary),
            );
            ui.add_space(8.0);
            let mut submit = false;
            ui.horizontal(|ui| {
                let edit = ui.add_enabled(
                    !connecting,
                    egui::TextEdit::singleline(&mut dialog.path_input)
                        .desired_width((ui.available_width() - 108.0).max(60.0))
                        .hint_text(strings.ov_network_path_hint().as_ref()),
                );
                if edit.changed() {
                    dialog.error = None;
                }
                if !connecting && edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    submit = true;
                }
                if ui
                    .add_enabled(
                        !connecting,
                        egui::Button::new(strings.ov_browse_label().as_ref())
                            .min_size(Vec2::new(100.0, 28.0)),
                    )
                    .on_hover_text(strings.ov_browse_hover().as_ref())
                    .clicked()
                {
                    if let Some(picker) = pick_folder.as_mut() {
                        if let Some(dir) = picker() {
                            dialog.path_input = dir.to_string_lossy().into_owned();
                            dialog.error = None;
                        }
                    }
                }
            });

            ui.add_space(8.0);
            ui.add_enabled(
                !connecting,
                egui::Checkbox::new(
                    &mut dialog.use_credentials,
                    RichText::new(strings.ov_credentials_checkbox().as_ref()).color(primary),
                ),
            );

            if dialog.use_credentials {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [82.0, 26.0],
                        egui::Label::new(
                            RichText::new(strings.ov_username_label().as_ref())
                                .small()
                                .color(muted),
                        ),
                    );
                    let u_edit = ui.add_enabled(
                        !connecting,
                        egui::TextEdit::singleline(&mut dialog.username)
                            .desired_width(ui.available_width())
                            .hint_text(strings.ov_username_hint().as_ref()),
                    );
                    if u_edit.changed() {
                        dialog.error = None;
                    }
                    if !connecting && u_edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                    {
                        submit = true;
                    }
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [82.0, 26.0],
                        egui::Label::new(
                            RichText::new(strings.ov_password_label().as_ref())
                                .small()
                                .color(muted),
                        ),
                    );
                    let p_edit = ui.add_enabled(
                        !connecting,
                        egui::TextEdit::singleline(&mut dialog.password)
                            .password(!dialog.show_password)
                            .desired_width((ui.available_width() - 62.0).max(40.0))
                            .hint_text(strings.ov_password_hint().as_ref()),
                    );
                    if p_edit.changed() {
                        dialog.error = None;
                    }
                    if !connecting && p_edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                    {
                        submit = true;
                    }
                    let toggle_lbl = if dialog.show_password {
                        strings.ov_hide_password()
                    } else {
                        strings.ov_show_password()
                    };
                    if ui
                        .add_enabled(
                            !connecting,
                            egui::Button::new(toggle_lbl.as_ref()).min_size(Vec2::new(54.0, 26.0)),
                        )
                        .clicked()
                    {
                        dialog.show_password = !dialog.show_password;
                    }
                });
            }

            ui.add_space(6.0);
            if connecting {
                ui.label(
                    RichText::new(strings.ov_connecting_status().as_ref())
                        .small()
                        .italics()
                        .color(accent),
                );
            } else if let Some(ref err) = dialog.error {
                ui.label(RichText::new(err).small().color(err_col));
            } else {
                ui.label(
                    RichText::new(strings.ov_auth_hint().as_ref())
                        .small()
                        .color(muted),
                );
            }

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(strings.ov_cancel_button().as_ref())
                            .min_size(Vec2::new(92.0, 30.0)),
                    )
                    .clicked()
                {
                    outcome = NetworkFolderDialogOutcome::Cancelled;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let btn_text = if connecting {
                        strings.ov_connecting_button()
                    } else if dialog.use_credentials {
                        strings.ov_connect_and_scan_button()
                    } else {
                        strings.ov_scan_folder_confirm_button()
                    };
                    let scan_btn = egui::Button::new(
                        RichText::new(btn_text.as_ref())
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(accent)
                    .min_size(Vec2::new(136.0, 30.0));
                    if ui.add_enabled(!connecting, scan_btn).clicked() {
                        submit = true;
                    }
                });
            });

            if submit && !connecting {
                match normalize_scan_folder_path_with_strings(&dialog.path_input, strings) {
                    Ok(path) => {
                        if dialog.use_credentials && dialog.username.trim().is_empty() {
                            dialog.error = Some(strings.ov_username_required_error().into_owned());
                        } else if let Some(conn) = connector {
                            start_connect(dialog, Some(ctx.clone()), path, conn, strings);
                        } else {
                            dialog.password.clear();
                            outcome = NetworkFolderDialogOutcome::Confirmed(path);
                        }
                    }
                    Err(err) => dialog.error = Some(err),
                }
            }
        });

    if !is_open || outcome == NetworkFolderDialogOutcome::Cancelled {
        dialog.cancel_pending();
        return NetworkFolderDialogOutcome::Cancelled;
    }
    outcome
}

pub fn show_overview(ui: &mut Ui, state: &AppState, palette: &ThemePalette) -> Vec<OverviewAction> {
    overview_with_intro(ui, state, palette, 1.)
}

pub(crate) fn overview_with_intro(
    ui: &mut Ui,
    state: &AppState,
    pal: &ThemePalette,
    intro: f32,
) -> Vec<OverviewAction> {
    overview_with_options(ui, state, pal, intro, &OverviewOptions::english())
}

fn drop_identity(path: &Path) -> String {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(['\\', '/']);
    if cfg!(windows) {
        trimmed.to_lowercase().replace('/', "\\")
    } else {
        trimmed.to_string()
    }
}

fn sanitize_dropped_paths(raw: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for path in raw {
        if path.as_os_str().is_empty()
            || is_blocked_windows_device_path(&path.to_string_lossy())
            || !seen.insert(drop_identity(&path))
        {
            continue;
        }
        if path.is_dir() {
            dirs.push(path);
        }
    }
    let snapshot = dirs.clone();
    dirs.retain(|p| !snapshot.iter().any(|other| other != p && p.starts_with(other)));
    dirs
}

fn safe_rect(min: Pos2, max: Pos2) -> Rect {
    Rect::from_min_max(
        min,
        pos2(max.x.max(min.x + 1.), max.y.max(min.y + 1.)),
    )
}

#[derive(Debug, Clone, Copy)]
struct HeaderLayout {
    title_pos: Pos2,
    title_width: f32,
    scan: Rect,
    network: Rect,
    restore: Rect,
    bottom: f32,
}

fn header_layout(x: f32, y: f32, w: f32) -> HeaderLayout {
    let gap = 10.;
    let (scan_w, net_w, restore_w) = (152., 144., 168.);
    let total = scan_w + net_w + restore_w + gap * 2.;
    let single_row = w >= total + 280.;
    let (row_y, bottom) = if single_row {
        (y, y + 44.)
    } else {
        (y + 54., y + 98.)
    };
    let scale = if w >= total {
        1.
    } else {
        ((w - gap * 2.) / (scan_w + net_w + restore_w)).clamp(0.1, 1.)
    };
    let (scan_w, net_w, restore_w) = (scan_w * scale, net_w * scale, restore_w * scale);
    let scan = Rect::from_center_size(pos2(x + w - scan_w * 0.5, row_y), vec2(scan_w, 42.));
    let network = Rect::from_center_size(
        pos2(scan.left() - gap - net_w * 0.5, row_y),
        vec2(net_w, 42.),
    );
    let restore = Rect::from_center_size(
        pos2(network.left() - gap - restore_w * 0.5, row_y),
        vec2(restore_w, 42.),
    );
    let title_width = if single_row {
        (restore.left() - x - gap).max(1.)
    } else {
        w.max(1.)
    };
    HeaderLayout {
        title_pos: pos2(x, y),
        title_width,
        scan,
        network,
        restore,
        bottom,
    }
}

#[derive(Debug, Clone, Copy)]
struct OverviewLayout {
    x: f32,
    header: HeaderLayout,
    top: f32,
    left: f32,
    summary: Rect,
    drop: Rect,
    list: Rect,
}

fn overview_layout(area: Rect) -> OverviewLayout {
    let w = area.width().clamp(1., MAX_CONTENT_WIDTH);
    let x = area.center().x - w * 0.5;
    let y = area.top() + 22.;
    let header = header_layout(x, y, w);
    let top = header.bottom;
    if w < NARROW_WIDTH {
        let summary = Rect::from_min_size(pos2(x, top), vec2(w, 310.));
        let drop = Rect::from_min_size(pos2(x, summary.bottom() + 12.), vec2(w, 72.));
        let list_top = drop.bottom() + 16.;
        let list = safe_rect(
            pos2(x, list_top),
            pos2(x + w, area.bottom().max(list_top + 80.)),
        );
        return OverviewLayout {
            x,
            header,
            top,
            left: w,
            summary,
            drop,
            list,
        };
    }
    let left = (w * 0.3).clamp(265., 395.);
    let h = (area.bottom() - top).clamp(370., 714.);
    let drop_h = if h < 520. { 72. } else { 106. };
    let summary = Rect::from_min_size(pos2(x, top), vec2(left, h - drop_h - 16.));
    let drop = Rect::from_min_size(pos2(x, summary.bottom() + 16.), vec2(left, drop_h));
    let list = safe_rect(
        pos2(summary.right() + 22., top),
        pos2(x + w, area.bottom().max(top + 80.)),
    );
    OverviewLayout {
        x,
        header,
        top,
        left,
        summary,
        drop,
        list,
    }
}

fn is_public_root(raw: &str) -> bool {
    let trimmed = raw.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return true;
    }
    let b = trimmed.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn mask_if_streamer(raw: &str, opts: &OverviewOptions<'_>) -> String {
    if !opts.streamer_mode || is_public_root(raw) {
        return raw.to_string();
    }
    mask_path_for_streamer(raw, opts.strings.streamer_hidden_label().as_ref())
}

fn volume_display_name(vol: &DiskInfo, opts: &OverviewOptions<'_>) -> String {
    if !opts.streamer_mode {
        return vol.name.clone();
    }
    if vol.name.contains(['\\', '/']) {
        return mask_path_for_streamer(&vol.name, opts.strings.streamer_hidden_label().as_ref());
    }
    if vol.media_type == DriveMediaType::Network && !is_public_root(&vol.name) {
        return opts.strings.streamer_hidden_label().into_owned();
    }
    vol.name.clone()
}

fn volume_captions(
    vol: &DiskInfo,
    unit: SizeUnit,
    strings: &dyn TroyStrings,
    show_purgeable: bool,
) -> (String, String) {
    if !vol.has_known_capacity() {
        let text = strings.ov_capacity_not_reported().into_owned();
        return (text.clone(), text);
    }
    let total = format_size(vol.total_bytes, unit);
    let free = if show_purgeable {
        strings.ov_purgeable_caption(&format_size(vol.purgeable_bytes, unit))
    } else {
        strings.ov_free_of(&format_size(vol.available_bytes, unit), &total)
    };
    let used = strings.ov_used_of(&format_size(vol.used_bytes, unit), &total);
    (free, used)
}

fn volume_percent_text(vol: &DiskInfo) -> String {
    if vol.has_known_capacity() {
        format!("{:.1}%", vol.usage_ratio() as f32 * 100.)
    } else {
        UNKNOWN_VALUE.to_string()
    }
}

struct CardEnv<'a, 'b> {
    state: &'a AppState,
    pal: &'a ThemePalette,
    opts: &'a OverviewOptions<'b>,
}

pub fn overview_with_options(
    ui: &mut Ui,
    state: &AppState,
    pal: &ThemePalette,
    intro: f32,
    opts: &OverviewOptions<'_>,
) -> Vec<OverviewAction> {
    let strings = opts.strings;
    let mut actions = Vec::new();
    let dropped: Vec<PathBuf> = ui.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    });
    if !dropped.is_empty() {
        let dirs = sanitize_dropped_paths(dropped);
        if !dirs.is_empty() {
            actions.push(OverviewAction::DropPaths(dirs));
        }
    }
    let dropping = ui.input(|i| !i.raw.hovered_files.is_empty());
    let mut local: Vec<_> = state
        .volumes
        .iter()
        .filter(|v| v.source_kind != SourceKind::CloudRemote)
        .collect();
    local.sort_by_key(|v| !v.is_system);
    let cloud: Vec<_> = state
        .volumes
        .iter()
        .filter(|v| v.source_kind == SourceKind::CloudRemote)
        .collect();

    let area = ui.available_rect_before_wrap();
    let layout = overview_layout(area);
    let x = layout.x;
    let top = layout.top;
    let left = layout.left;
    let summary = layout.summary;
    let p = ui.painter().clone();
    let fg = to_color32(pal.text_primary);
    let muted = to_color32(pal.text_secondary);
    let accent = to_color32(pal.accent_primary);
    line(
        &p,
        layout.header.title_pos,
        layout.header.title_width,
        strings.ov_storage_overview_title().as_ref(),
        title(ui, 30.),
        fg,
    );
    if button(
        ui,
        pal,
        layout.header.scan,
        strings.ov_scan_folder_button().as_ref(),
        Some(Icon::Folder),
        Kind::Primary,
    )
    .on_hover_text(strings.ov_scan_folder_tooltip().as_ref())
    .clicked()
    {
        actions.push(OverviewAction::ScanFolder);
    }
    if button(
        ui,
        pal,
        layout.header.network,
        strings.ov_network_path_button().as_ref(),
        Some(Icon::Folder),
        Kind::Soft,
    )
    .on_hover_text(strings.ov_network_path_tooltip().as_ref())
    .clicked()
    {
        actions.push(OverviewAction::OpenNetworkFolderDialog);
    }
    if button(
        ui,
        pal,
        layout.header.restore,
        strings.ov_restore_backup_button().as_ref(),
        Some(Icon::Tray),
        Kind::Soft,
    )
    .on_hover_text(strings.ov_restore_backup_tooltip().as_ref())
    .clicked()
    {
        actions.push(OverviewAction::OpenRestoreDialog);
    }
    paint_card_frame(&p, summary, pal, None);
    let total = local
        .iter()
        .fold(0u64, |t, d| t.saturating_add(d.total_bytes));
    let used = local
        .iter()
        .fold(0u64, |t, d| t.saturating_add(d.used_bytes))
        .min(total);
    let ratio = if total == 0 {
        0.
    } else {
        used as f32 / total as f32
    };
    let cx = summary.center().x;
    let compact = summary.height() < 430.;
    let row = if compact { 32. } else { 41. };
    let stats_y = summary.bottom() - 3. * row - 12.;
    let cy = (stats_y + top + 36.) * 0.5;
    let center = pos2(cx, cy);
    let r = ((stats_y - top - 86.) * 0.5).min(left * 0.35).max(38.);
    let blue = Color32::from_rgb(77, 115, 255);
    let mint = if pal.is_dark {
        Color32::from_rgb(56, 232, 210)
    } else {
        Color32::from_rgb(0, 167, 170)
    };
    let track = fg.lerp_to_gamma(to_color32(pal.surface), 0.88);
    p.text(
        pos2(cx, top + 26.),
        Align2::CENTER_CENTER,
        strings.ov_local_storage_heading().as_ref(),
        title(ui, 17.),
        fg,
    );
    if state.clock.preset() == MotionPreset::FullMotion {
        paint_ambient_glow(&p, center, r * 1.37, scale_alpha(accent, 0.1));
    }
    let thickness = (r * 0.145).clamp(8., 19.);
    let start = -FRAC_PI_2;
    let progress = 1. - (1. - intro).powi(3);
    for i in 0..80 {
        let t = i as f32 / 80.;
        let dir = Vec2::angled(start + t * TAU);
        let a = r + thickness * 0.5 + 7.;
        let b = a + if i % 5 == 0 { 7. } else { 3. };
        let color = if t < ratio * progress {
            blue.lerp_to_gamma(mint, t)
        } else {
            muted
        };
        p.line_segment(
            [center + dir * a, center + dir * b],
            Stroke::new(1., scale_alpha(color, 0.56)),
        );
    }
    sweep(&p, center, r, start, TAU, thickness, [track, track]);
    let span = TAU * ratio * progress;
    if span > 0.001 {
        sweep(&p, center, r, start, span, thickness, [blue, mint]);
        let end = center + Vec2::angled(start + span) * r;
        if state.clock.preset() == MotionPreset::FullMotion {
            paint_ambient_glow(&p, end, thickness * 1.65, scale_alpha(mint, 0.35));
        }
        p.circle_filled(end, thickness * 0.24, Color32::WHITE);
    }
    let pct = if total > 0 {
        format!("{:.0}%", ratio * 100.)
    } else {
        UNKNOWN_VALUE.into()
    };
    p.text(
        center - vec2(0., r * 0.07),
        Align2::CENTER_CENTER,
        pct,
        title(ui, (r * 0.46).min(54.)),
        fg,
    );
    p.text(
        center + vec2(0., r * 0.27),
        Align2::CENTER_CENTER,
        strings.ov_used_label().as_ref(),
        FontId::proportional(if compact { 12. } else { 15. }),
        muted,
    );
    p.hline(
        summary.x_range().shrink(22.),
        stats_y,
        Stroke::new(1., to_color32(pal.divider)),
    );
    let capacity_label = strings.ov_capacity_label();
    let used_label = strings.ov_used_label();
    let free_label = strings.ov_free_label();
    for (index, (label, value, tint)) in [
        (capacity_label.as_ref(), total, None),
        (used_label.as_ref(), used, Some(accent)),
        (free_label.as_ref(), total.saturating_sub(used), Some(track)),
    ]
    .into_iter()
    .enumerate()
    {
        let sy = stats_y + row * (index as f32 + 0.60);
        if let Some(color) = tint {
            p.circle_filled(pos2(x + 27., sy), 4.5, color);
        }
        p.text(
            pos2(x + if tint.is_some() { 41. } else { 22. }, sy),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(15.),
            muted,
        );
        let value_text = if total > 0 {
            format_size(value, state.size_unit)
        } else {
            UNKNOWN_VALUE.to_string()
        };
        p.text(
            pos2(summary.right() - 22., sy),
            Align2::RIGHT_CENTER,
            value_text,
            title(ui, 16.),
            fg,
        );
    }

    let drop = layout.drop;
    let resp = ui
        .interact(drop, ui.make_persistent_id("folder_drop"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let drop_label = strings.ov_drop_a11y_label();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, drop_label.as_ref()));
    let over = hover(ui, resp.id, dropping || resp.hovered() || resp.has_focus());
    p.rect(
        drop,
        12,
        scale_alpha(accent, 0.035 + over * 0.065),
        Stroke::new(1., scale_alpha(accent, 0.25 + over * 0.5)),
        StrokeKind::Inside,
    );
    icon(
        &p,
        drop.center() - vec2(0., 18. + over * 3.),
        Icon::Folder,
        accent,
    );
    let drop_hint = if dropping {
        strings.ov_drop_release_hint()
    } else {
        strings.ov_drop_click_hint()
    };
    crate::widgets::centered_line(
        &p,
        drop.center() + vec2(0., 6.),
        drop.width() - 16.,
        drop_hint.as_ref(),
        title(ui, 14.),
        muted.lerp_to_gamma(accent, over),
    );
    crate::widgets::centered_line(
        &p,
        drop.center() + vec2(0., 24.),
        drop.width() - 16.,
        strings.ov_drop_scope_hint().as_ref(),
        FontId::proportional(11.5),
        scale_alpha(muted, 0.85),
    );
    if resp.clicked() {
        actions.push(OverviewAction::ScanFolder);
    }

    let list = layout.list;
    let env = CardEnv { state, pal, opts };
    ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
        ui.spacing_mut().item_spacing.y = 10.;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 6.).max(1.));
                if local.is_empty() && cloud.is_empty() {
                    ui.label(egui::RichText::new(strings.ov_no_drives_hint().as_ref()).color(muted));
                }
                let count = local.len() + cloud.len();
                let height = ((list.height() + 10.) / count.max(1) as f32 - 10.).clamp(56., 102.);
                for (i, vol) in local.iter().enumerate() {
                    let k = ((intro - i.min(7) as f32 * 0.045) / 0.68).clamp(0., 1.);
                    render_volume_card(
                        ui,
                        vol,
                        &env,
                        height,
                        1. - (1. - k).powi(3),
                        &mut actions,
                    );
                }
                if !state.starred_folders.is_empty() {
                    ui.heading(strings.ov_starred_heading().as_ref());
                    for path in &state.starred_folders {
                        render_starred_card(ui, path, &env, &mut actions);
                    }
                }
                if !cloud.is_empty() {
                    ui.heading(strings.ov_cloud_heading().as_ref());
                    for vol in cloud {
                        render_volume_card(ui, vol, &env, height, progress, &mut actions);
                    }
                }
            });
    });
    actions
}

fn render_volume_card(
    ui: &mut Ui,
    vol: &DiskInfo,
    env: &CardEnv<'_, '_>,
    h: f32,
    progress: f32,
    actions: &mut Vec<OverviewAction>,
) {
    let (state, pal, opts) = (env.state, env.pal, env.opts);
    let strings = opts.strings;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter().clone();
    let accent = to_color32(pal.accent_primary);
    let fg = to_color32(pal.text_primary);
    let muted = to_color32(pal.text_secondary);
    let active = hover(ui, resp.id, resp.contains_pointer());
    let edge = to_color32(pal.specular_rim).lerp_to_gamma(scale_alpha(accent, 0.54), active);
    paint_card_frame(&p, rect, pal, Some(edge));
    p.rect_filled(rect, 12, scale_alpha(accent, active * 0.032));
    let y = rect.center().y;
    let compact = rect.width() < 700.;
    let known = vol.has_known_capacity();
    let name_x = rect.left() + if compact { 64. } else { 82. };
    let gauge_end = rect.right() - if compact { 141. } else { 155. };
    let info_w = (rect.width() * 0.26)
        .clamp(135., 250.)
        .min((gauge_end - name_x - 60.).max(70.));
    let gauge_x = name_x + info_w;
    let gauge = Rect::from_min_size(
        pos2(gauge_x, y - 13.),
        vec2((gauge_end - gauge_x).max(1.), 7.),
    );
    let base = if !known {
        muted
    } else {
        match vol.gauge_level() {
            GaugeLevel::Green if pal.is_dark => Color32::from_rgb(55, 218, 173),
            GaugeLevel::Red if pal.is_dark => Color32::from_rgb(255, 99, 123),
            _ => gauge_color(vol.gauge_level(), pal),
        }
    };
    let drive_center = pos2(
        rect.left() + if compact { 33. } else { 42. },
        y - active * 2.,
    );
    drive_icon(&p, drive_center, base, pal);
    let raw_path = vol.mount_path.to_string_lossy();
    let path = mask_if_streamer(&raw_path, opts);
    let name: String = if vol.name == raw_path || vol.name.is_empty() {
        if vol.is_removable {
            strings.ov_removable_drive_name().into_owned()
        } else {
            strings.ov_local_drive_name().into_owned()
        }
    } else {
        volume_display_name(vol, opts)
    };
    let label = if cfg!(windows) && path.ends_with('\\') {
        format!("{} ({})", name, path.trim_end_matches('\\'))
    } else {
        name
    };
    let name_rect = line(
        &p,
        pos2(name_x, y - 11.),
        info_w - 14.,
        &label,
        title(ui, 16.),
        fg,
    );
    let show_badge = vol.is_system && name_rect.right() + 58. < gauge_x;
    let system_badge = strings.ov_system_badge();
    if show_badge {
        let badge = Rect::from_center_size(pos2(name_rect.right() + 31., y - 11.), vec2(49., 19.));
        p.rect_filled(badge, 5, scale_alpha(accent, 0.11));
        p.text(
            badge.center(),
            Align2::CENTER_CENTER,
            system_badge.as_ref(),
            title(ui, 11.),
            accent,
        );
    }
    let media = match vol.media_type {
        DriveMediaType::Ssd => "SSD".to_string(),
        DriveMediaType::Hdd => "HDD".to_string(),
        DriveMediaType::Network => strings.ov_media_network().into_owned(),
        DriveMediaType::Cloud => strings.ov_media_cloud().into_owned(),
        DriveMediaType::Unknown => String::new(),
    };
    let mount = if cfg!(windows) && path.ends_with('\\') {
        ""
    } else {
        &path
    };
    let meta = [
        media.as_str(),
        vol.filesystem.as_str(),
        if vol.is_system && !show_badge {
            system_badge.as_ref()
        } else {
            ""
        },
        mount,
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("  ·  ");
    line(
        &p,
        pos2(name_x, y + 12.),
        info_w - 14.,
        &meta,
        FontId::proportional(13.),
        muted,
    );
    let alt = (state.alt_purgeable_held || ui.input(|i| i.modifiers.alt))
        && vol.purgeable_bytes > 0
        && known;
    let (free_caption, used_caption) = volume_captions(vol, state.size_unit, strings, alt);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Group,
            true,
            format!("{label}, {meta}, {free_caption}"),
        )
    });
    resp.on_hover_text(format!("{}   {}", label, path));

    let ratio = if known { vol.usage_ratio() as f32 } else { 0. };
    p.rect_filled(gauge, 4, scale_alpha(fg, 0.10));
    let width = gauge.width() * ratio * progress;
    if width > 0.1 {
        let fill = Rect::from_min_size(gauge.min, vec2(width, gauge.height()));
        let from = match vol.gauge_level() {
            GaugeLevel::Green => Color32::from_rgb(15, 171, 170),
            GaugeLevel::Yellow => Color32::from_rgb(255, 194, 77),
            GaugeLevel::Orange => Color32::from_rgb(255, 177, 69),
            GaugeLevel::Red => Color32::from_rgb(255, 128, 86),
        };
        let r = (width * 0.5).min(fill.height() * 0.5);
        let mut mesh = egui::Mesh::default();
        let mid = fill.shrink2(vec2(r, 0.));
        for (point, col) in [
            (mid.left_top(), from),
            (mid.left_bottom(), from),
            (mid.right_top(), base),
            (mid.right_bottom(), base),
        ] {
            mesh.colored_vertex(point, col);
        }
        mesh.indices.extend_from_slice(&[0, 1, 2, 1, 2, 3]);
        p.add(egui::Shape::mesh(mesh));
        p.circle_filled(mid.left_center(), r, from);
        p.circle_filled(mid.right_center(), r, base);
    }
    if alt {
        let purge =
            (gauge.width() * vol.purgeable_bytes as f32 / vol.total_bytes as f32).min(width);
        p.rect_filled(
            Rect::from_min_size(
                gauge.min + vec2(width - purge, 0.),
                vec2(purge, gauge.height()),
            ),
            4,
            accent,
        );
    }
    let pct_color = if !known {
        muted
    } else if pal.is_dark {
        base
    } else {
        base.lerp_to_gamma(fg, 0.38)
    };
    let pct = p.text(
        pos2(gauge_end, y + 11.),
        Align2::RIGHT_CENTER,
        volume_percent_text(vol),
        title(ui, 13.),
        pct_color,
    );
    let k = if known {
        hover(
            ui,
            ui.make_persistent_id(("gauge", &vol.id)),
            ui.rect_contains_pointer(gauge.expand(6.)),
        )
    } else {
        0.
    };
    for (caption, opacity) in [(free_caption, 1. - k), (used_caption, k)] {
        if opacity > 0.001 {
            line(
                &p,
                pos2(gauge_x, y + 11.),
                pct.left() - gauge_x - 5.,
                &caption,
                FontId::proportional(13.),
                scale_alpha(muted, opacity),
            );
        }
    }

    {
        let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(&vol.id).max_rect(rect));
        let scan = |is_admin| OverviewAction::ScanVolume {
            path: vol.mount_path.clone(),
            label: vol.name.clone(),
            is_admin,
            is_hdd: vol.media_type == DriveMediaType::Hdd,
        };
        let btn = Rect::from_center_size(pos2(rect.right() - 87., y), vec2(89., 36.));
        if button(
            ui,
            pal,
            btn,
            strings.ov_scan_button().as_ref(),
            Some(Icon::Scan),
            Kind::Soft,
        )
        .clicked()
        {
            actions.push(scan(false));
        }
        let more = button(
            ui,
            pal,
            Rect::from_center_size(pos2(rect.right() - 25., y), Vec2::splat(32.)),
            "v",
            Some(Icon::More),
            Kind::Quiet,
        )
        .on_hover_text(strings.ov_drive_options_label().as_ref());
        egui::Popup::menu(&more).show(|ui| {
            if ui.button(strings.ov_scan_as_admin().as_ref()).clicked() {
                actions.push(scan(true));
                ui.close();
            }
            if ui.button(strings.ov_quick_rescan().as_ref()).clicked() {
                actions.push(OverviewAction::QuickRescan {
                    path: vol.mount_path.clone(),
                    label: vol.name.clone(),
                    is_admin: false,
                });
                ui.close();
            }
            if ui
                .button(strings.ov_reveal_in_file_manager().as_ref())
                .clicked()
            {
                actions.push(OverviewAction::RevealPath(vol.mount_path.clone()));
                ui.close();
            }
        });
    }
}

fn drive_icon(p: &Painter, c: Pos2, led: Color32, pal: &ThemePalette) {
    let top = if pal.is_dark {
        Color32::from_rgb(111, 135, 166)
    } else {
        Color32::from_rgb(174, 193, 215)
    };
    let bottom = Color32::from_rgb(50, 65, 91);
    let face = Color32::from_rgb(34, 44, 64);
    let body = Rect::from_center_size(c + vec2(0., 7.), vec2(40., 15.));
    p.rect(body, 4, face, Stroke::new(1., top), StrokeKind::Inside);
    let mut mesh = egui::Mesh::default();
    for (x, y, col) in [
        (-19., 3., bottom),
        (19., 3., bottom),
        (14., -13., top),
        (-14., -13., top),
    ] {
        mesh.colored_vertex(c + vec2(x, y), col);
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    p.add(Shape::mesh(mesh));
    p.add(Shape::closed_line(
        [(-19., 3.), (19., 3.), (14., -13.), (-14., -13.)]
            .into_iter()
            .map(|(x, y)| c + vec2(x, y))
            .collect(),
        Stroke::new(1., top),
    ));
    for i in 0..3 {
        let x = -12. + i as f32 * 3.;
        p.line_segment([c + vec2(x, 7.), c + vec2(x, 11.)], Stroke::new(1.4, top));
    }
    let light = c + vec2(12., 9.);
    paint_ambient_glow(p, light, 6., scale_alpha(led, 0.28));
    p.circle_filled(light, 1.9, led);
}

fn render_starred_card(
    ui: &mut Ui,
    path: &std::path::Path,
    env: &CardEnv<'_, '_>,
    actions: &mut Vec<OverviewAction>,
) {
    let (palette, opts) = (env.pal, env.opts);
    let strings = opts.strings;
    let label = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map_or_else(|| strings.ov_folder_fallback_name().into_owned(), str::to_string);
    let raw_path = path.to_string_lossy();
    let shown_path = mask_if_streamer(&raw_path, opts);

    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 70.), Sense::hover());
    let p = ui.painter();
    paint_card_frame(p, rect, palette, None);
    icon(
        p,
        rect.left_center() + vec2(32., 0.),
        Icon::Folder,
        to_color32(palette.warning),
    );
    let x = rect.left() + 62.;
    let y = rect.center().y;
    let width = (rect.width() - 260.).max(1.);
    line(
        p,
        pos2(x, y - 11.),
        width,
        &label,
        title(ui, 16.),
        to_color32(palette.text_primary),
    );
    line(
        p,
        pos2(x, y + 11.),
        width,
        &shown_path,
        FontId::proportional(13.),
        to_color32(palette.text_secondary),
    );
    resp.on_hover_text(&shown_path);
    let ui = &mut ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("star", path))
            .max_rect(rect),
    );
    let scan = Rect::from_center_size(pos2(rect.right() - 140., y), vec2(90., 36.));
    if button(
        ui,
        palette,
        scan,
        strings.ov_scan_button().as_ref(),
        Some(Icon::Scan),
        Kind::Soft,
    )
    .clicked()
    {
        actions.push(OverviewAction::ScanVolume {
            path: path.to_path_buf(),
            label,
            is_admin: false,
            is_hdd: false,
        });
    }
    let unpin = Rect::from_center_size(pos2(rect.right() - 50., y), vec2(80., 36.));
    if button(
        ui,
        palette,
        unpin,
        strings.ov_unpin_button().as_ref(),
        None,
        Kind::Quiet,
    )
    .clicked()
    {
        actions.push(OverviewAction::UnstarFolder(path.to_path_buf()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    fn unique_temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "troy_overview_{tag}_{}_{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn disk(name: &str, mount: &str, total: u64, used: u64) -> DiskInfo {
        DiskInfo {
            id: format!("id-{name}"),
            name: name.to_string(),
            mount_path: PathBuf::from(mount),
            source_kind: SourceKind::Folder,
            media_type: DriveMediaType::Ssd,
            total_bytes: total,
            used_bytes: used,
            available_bytes: total.saturating_sub(used),
            purgeable_bytes: 0,
            is_system: false,
            is_removable: false,
            is_starred: false,
            filesystem: "NTFS".to_string(),
        }
    }

    fn wait_for<F: FnMut() -> bool>(mut cond: F) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[derive(Debug)]
    struct TestDroppedFile(PathBuf);

    impl egui::DroppedFile for TestDroppedFile {
        fn path(&self) -> &Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }
    }

    fn run_overview(
        width: f32,
        state: &AppState,
        raw_extra: impl FnOnce(&mut egui::RawInput),
        opts: &OverviewOptions<'_>,
    ) -> Vec<OverviewAction> {
        let ctx = Context::default();
        let pal = ThemePalette::obsidian_dark();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 700.))),
            ..Default::default()
        };
        raw_extra(&mut raw);
        let mut out = Vec::new();
        let mut full = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                out = overview_with_options(ui, state, &pal, 1., opts);
            });
        });
        full.textures_delta.clear();
        out
    }

    #[test]
    fn normalize_scan_folder_path_handles_local_unc_and_validation() {
        assert!(normalize_scan_folder_path("").is_err());
        assert!(normalize_scan_folder_path("   \"\"  ").is_err());
        assert!(normalize_scan_folder_path(r"\\only_server").is_err());
        assert!(normalize_scan_folder_path("//only_server/").is_err());
        assert!(normalize_scan_folder_path(r"\\.\C:").is_err());

        assert_eq!(
            normalize_scan_folder_path(r#"  "\\nas01\media\films"  "#).unwrap(),
            PathBuf::from(r"\\nas01\media\films")
        );
        assert_eq!(
            normalize_scan_folder_path("//192.168.1.10/Backups").unwrap(),
            PathBuf::from(r"\\192.168.1.10\Backups")
        );
        assert_eq!(
            normalize_scan_folder_path(r"\\?\UNC\nas\share\sub").unwrap(),
            PathBuf::from(r"\\?\UNC\nas\share\sub")
        );
        assert_eq!(
            normalize_scan_folder_path(r"\\?\C:\Projects").unwrap(),
            PathBuf::from(r"\\?\C:\Projects")
        );
        assert!(normalize_scan_folder_path("D:\\Projects").is_ok());
    }

    #[test]
    fn normalize_scan_folder_path_survives_non_ascii_extended_paths() {
        assert_eq!(
            normalize_scan_folder_path(r"\\?\C:\Файлы").unwrap(),
            PathBuf::from(r"\\?\C:\Файлы")
        );
        assert_eq!(
            normalize_scan_folder_path(r"\\?\UNC\сервер\общая\папка").unwrap(),
            PathBuf::from(r"\\?\UNC\сервер\общая\папка")
        );
        assert!(normalize_scan_folder_path(r"\\?\Ф").is_err());
        assert!(normalize_scan_folder_path(r"\\?\ФФФФФФ").is_err());
        assert!(normalize_scan_folder_path(r"\\?\УНК\a\b").is_err());
        assert!(normalize_scan_folder_path(r"\\Ф").is_err());
        assert!(normalize_scan_folder_path(r"\\?").is_err());
    }

    #[test]
    fn normalize_scan_folder_path_rejects_device_namespaces() {
        for raw in [
            r"\\?\",
            "//?/",
            r"\\?\GLOBALROOT\Device\HarddiskVolume1",
            r"\\?\PhysicalDrive0",
            r"\\?\pipe\secret",
            r"\\?\UNC",
            r"\\?\UNC\",
            r"\\?\UNC\server",
            r"\\.\PhysicalDrive0",
            r"\\.\pipe\x",
            "//./C:",
            r"\\?\C",
            r"\\?\Volume",
            r"\\?\Volume{abc",
        ] {
            assert!(normalize_scan_folder_path(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn normalize_scan_folder_path_allows_valid_extended_forms() {
        for raw in [
            r"\\?\C:\Data",
            r"\\?\c:\",
            r"\\?\C:",
            r"\\?\UNC\server\share",
            r"\\?\unc\server\share\x",
            r"\\?\Volume{12345678-1234-1234-1234-123456789abc}\Data",
            r"\\server\share",
            "//server/share/dir",
        ] {
            assert!(normalize_scan_folder_path(raw).is_ok(), "{raw}");
        }
    }

    #[test]
    fn normalize_errors_use_custom_strings() {
        struct Custom;
        impl TroyStrings for Custom {
            fn ov_path_empty_error(&self) -> std::borrow::Cow<'static, str> {
                std::borrow::Cow::Borrowed("LEER")
            }
        }
        assert_eq!(
            normalize_scan_folder_path_with_strings("", &Custom).unwrap_err(),
            "LEER"
        );
    }

    #[test]
    fn safe_rect_never_inverts() {
        let r = safe_rect(pos2(10., 10.), pos2(-5., 3.));
        assert!(r.max.x >= r.min.x + 1.);
        assert!(r.max.y >= r.min.y + 1.);
        let ok = safe_rect(pos2(0., 0.), pos2(50., 60.));
        assert_eq!(ok.max, pos2(50., 60.));
    }

    #[test]
    fn layout_has_no_inverted_rects_for_any_width() {
        let mut width = 20.;
        while width <= 1800. {
            for height in [160., 400., 900.] {
                let area = Rect::from_min_size(pos2(7., 3.), vec2(width, height));
                let l = overview_layout(area);
                for (name, rect) in [
                    ("summary", l.summary),
                    ("drop", l.drop),
                    ("list", l.list),
                    ("scan", l.header.scan),
                    ("network", l.header.network),
                    ("restore", l.header.restore),
                ] {
                    assert!(rect.max.x >= rect.min.x + 1., "{name} width {width}");
                    assert!(rect.max.y >= rect.min.y + 1., "{name} height {width}");
                    assert!(rect.min.x.is_finite() && rect.max.x.is_finite(), "{name}");
                }
                assert_eq!(
                    l.list.top() >= l.drop.bottom(),
                    width.min(MAX_CONTENT_WIDTH) < NARROW_WIDTH
                );
                assert!(l.header.title_width >= 1.);
            }
            width += 7.;
        }
    }

    #[test]
    fn narrow_layout_stacks_in_single_column() {
        let narrow = overview_layout(Rect::from_min_size(Pos2::ZERO, vec2(639., 800.)));
        assert!((narrow.summary.width() - 639.).abs() < 0.5);
        assert!(narrow.drop.top() >= narrow.summary.bottom());
        assert!(narrow.list.top() >= narrow.drop.bottom());
        assert!(narrow.list.left() <= narrow.summary.left() + 0.5);

        let wide = overview_layout(Rect::from_min_size(Pos2::ZERO, vec2(640., 800.)));
        assert!(wide.list.left() > wide.summary.right());
    }

    #[test]
    fn header_buttons_do_not_overlap_and_fit() {
        for width in [120., 300., 480., 639., 760., 1000., 1380.] {
            let h = header_layout(10., 22., width);
            assert!(h.restore.right() <= h.network.left() + 0.01);
            assert!(h.network.right() <= h.scan.left() + 0.01);
            assert!(h.scan.right() <= 10. + width + 0.01);
        }
        let single = header_layout(0., 22., 1000.);
        let double = header_layout(0., 22., 500.);
        assert!(double.bottom > single.bottom);
        assert!((single.scan.center().y - single.restore.center().y).abs() < 0.01);
    }

    #[test]
    fn dropped_paths_are_deduped_and_filtered_to_existing_dirs() {
        let root = unique_temp_dir("drop");
        let a = root.join("a");
        let b = root.join("b");
        let nested = a.join("inner");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let file = root.join("note.txt");
        std::fs::write(&file, b"x").unwrap();
        let missing = root.join("missing");

        let out = sanitize_dropped_paths(vec![
            a.clone(),
            a.clone(),
            file,
            missing,
            nested,
            b.clone(),
            PathBuf::new(),
        ]);
        assert_eq!(out, vec![a, b]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dropping_fifteen_files_emits_no_scan_action() {
        let root = unique_temp_dir("files");
        let mut files = Vec::new();
        for i in 0..15 {
            let f = root.join(format!("f{i}.bin"));
            std::fs::write(&f, b"x").unwrap();
            files.push(f);
        }
        let state = AppState::default();
        let actions = run_overview(
            900.,
            &state,
            |raw| {
                raw.dropped_files = files
                    .iter()
                    .map(|f| Arc::new(TestDroppedFile(f.clone())) as egui::DroppedFileHandle)
                    .collect();
            },
            &OverviewOptions::english(),
        );
        assert!(!actions
            .iter()
            .any(|a| matches!(a, OverviewAction::DropPaths(_))));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dropping_directories_emits_single_action() {
        let root = unique_temp_dir("dirs");
        let dirs: Vec<PathBuf> = (0..3)
            .map(|i| {
                let d = root.join(format!("d{i}"));
                std::fs::create_dir_all(&d).unwrap();
                d
            })
            .collect();
        let mut dropped = dirs.clone();
        dropped.extend(dirs.clone());
        let state = AppState::default();
        let actions = run_overview(
            900.,
            &state,
            |raw| {
                raw.dropped_files = dropped
                    .iter()
                    .map(|f| Arc::new(TestDroppedFile(f.clone())) as egui::DroppedFileHandle)
                    .collect();
            },
            &OverviewOptions::english(),
        );
        let drops: Vec<_> = actions
            .iter()
            .filter_map(|a| match a {
                OverviewAction::DropPaths(p) => Some(p.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(drops, vec![dirs]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn overview_renders_at_tiny_and_narrow_widths_without_panic() {
        let mut state = AppState::default();
        state.volumes.push(disk("C:", "C:\\", 1000, 400));
        state.volumes.push(disk("Cloud", "cloud://x", 0, 0));
        state.starred_folders.push(PathBuf::from(r"\\nas\share\dir"));
        for width in [40., 200., 320., 499., 639., 640., 800., 1500.] {
            let _ = run_overview(width, &state, |_| {}, &OverviewOptions::english());
        }
    }

    #[test]
    fn capacity_captions_report_unknown_capacity_honestly() {
        let strings = DefaultEnglishStrings;
        let unknown = disk("Cloud", "cloud://x", 0, 0);
        let (free, used) = volume_captions(&unknown, SizeUnit::default(), &strings, false);
        assert_eq!(free, "Capacity not reported");
        assert_eq!(used, "Capacity not reported");
        assert_eq!(volume_percent_text(&unknown), "—");

        let known = disk("D:", "D:\\", 2048, 1024);
        let (free, used) = volume_captions(&known, SizeUnit::default(), &strings, false);
        assert!(free.contains("free of"));
        assert!(used.contains("used of"));
        assert_eq!(volume_percent_text(&known), "50.0%");
    }

    #[test]
    fn streamer_mode_masks_unc_paths_and_network_names() {
        let strings = DefaultEnglishStrings;
        let on = OverviewOptions {
            strings: &strings,
            streamer_mode: true,
        };
        let off = OverviewOptions::english();
        assert_eq!(
            mask_if_streamer(r"\\corp-nas\finance\q4", &on),
            "[hidden]/q4"
        );
        assert_eq!(mask_if_streamer(r"\\corp-nas\finance\q4", &off), r"\\corp-nas\finance\q4");
        assert_eq!(mask_if_streamer("C:\\", &on), "C:\\");
        assert_eq!(mask_if_streamer("/home/alice/data", &on), "[hidden]/data");

        let mut net = disk(r"finance on \\corp-nas\finance", r"\\corp-nas\finance", 10, 5);
        net.media_type = DriveMediaType::Network;
        assert!(!volume_display_name(&net, &on).contains("corp-nas"));
        net.name = "corp-nas".to_string();
        assert_eq!(volume_display_name(&net, &on), "[hidden]");
        assert_eq!(volume_display_name(&net, &off), "corp-nas");
    }

    #[test]
    fn streamer_mode_overview_renders_with_sensitive_volumes() {
        let mut state = AppState::default();
        let mut net = disk(r"\\corp-nas\finance", r"\\corp-nas\finance", 100, 50);
        net.media_type = DriveMediaType::Network;
        state.volumes.push(net);
        state
            .starred_folders
            .push(PathBuf::from(r"C:\Users\alice\Secret"));
        let strings = DefaultEnglishStrings;
        let opts = OverviewOptions {
            strings: &strings,
            streamer_mode: true,
        };
        let _ = run_overview(900., &state, |_| {}, &opts);
    }

    #[test]
    fn connect_failure_keeps_real_error_text() {
        let conn: NetworkFolderConnectFn =
            Arc::new(|_, _, _| NetworkConnectResult::Failed("Access is denied. (5)".into()));
        let mut dialog = NetworkFolderDialogState::with_path(r"\\nas\share".into());
        start_connect(
            &mut dialog,
            None,
            PathBuf::from(r"\\nas\share"),
            &conn,
            &DefaultEnglishStrings,
        );
        assert!(dialog.is_connecting());
        assert!(wait_for(|| poll_pending_connect(&mut dialog).is_none()
            && !dialog.is_connecting()));
        assert_eq!(dialog.error.as_deref(), Some("Access is denied. (5)"));
    }

    #[test]
    fn connect_auth_required_enables_credentials() {
        let conn: NetworkFolderConnectFn =
            Arc::new(|_, _, _| NetworkConnectResult::AuthRequired("Sign in".into()));
        let mut dialog = NetworkFolderDialogState::default();
        start_connect(
            &mut dialog,
            None,
            PathBuf::from(r"\\nas\share"),
            &conn,
            &DefaultEnglishStrings,
        );
        assert!(wait_for(|| {
            poll_pending_connect(&mut dialog);
            !dialog.is_connecting()
        }));
        assert!(dialog.use_credentials);
        assert_eq!(dialog.error.as_deref(), Some("Sign in"));
    }

    #[test]
    fn connect_ready_returns_path_and_clears_password() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_worker = Arc::clone(&seen);
        let conn: NetworkFolderConnectFn = Arc::new(move |path, user, pass| {
            seen_worker.lock().unwrap().push((
                path.to_path_buf(),
                user.map(str::to_string),
                pass.map(str::to_string),
            ));
            NetworkConnectResult::Ready
        });
        let mut dialog = NetworkFolderDialogState {
            use_credentials: true,
            username: " bob ".into(),
            password: "pw".into(),
            ..NetworkFolderDialogState::default()
        };
        start_connect(
            &mut dialog,
            None,
            PathBuf::from(r"\\nas\share"),
            &conn,
            &DefaultEnglishStrings,
        );
        let mut confirmed = None;
        assert!(wait_for(|| {
            confirmed = poll_pending_connect(&mut dialog);
            confirmed.is_some()
        }));
        assert_eq!(confirmed, Some(PathBuf::from(r"\\nas\share")));
        assert!(dialog.password.is_empty());
        let calls = seen.lock().unwrap();
        assert_eq!(calls[0].1.as_deref(), Some("bob"));
        assert_eq!(calls[0].2.as_deref(), Some("pw"));
    }

    #[test]
    fn connector_panic_becomes_failure_instead_of_pending_forever() {
        let conn: NetworkFolderConnectFn = Arc::new(|_, _, _| panic!("boom"));
        let mut dialog = NetworkFolderDialogState::default();
        start_connect(
            &mut dialog,
            None,
            PathBuf::from(r"\\nas\share"),
            &conn,
            &DefaultEnglishStrings,
        );
        assert!(wait_for(|| {
            poll_pending_connect(&mut dialog);
            !dialog.is_connecting()
        }));
        assert!(dialog.error.is_some());
    }

    #[test]
    fn cancel_during_connect_rolls_back_successful_mount() {
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let started = Arc::new(AtomicBool::new(false));
        let started_worker = Arc::clone(&started);
        let conn: NetworkFolderConnectFn = Arc::new(move |_, _, _| {
            started_worker.store(true, Ordering::SeqCst);
            let _ = release_rx.lock().unwrap().recv();
            NetworkConnectResult::Ready
        });
        let rolled_back = Arc::new(Mutex::new(Vec::new()));
        let rolled_worker = Arc::clone(&rolled_back);
        let mut dialog = NetworkFolderDialogState::default();
        dialog.set_rollback(Arc::new(move |p| {
            rolled_worker.lock().unwrap().push(p.to_path_buf());
        }));
        dialog.password = "secret".into();
        start_connect(
            &mut dialog,
            None,
            PathBuf::from(r"\\nas\share"),
            &conn,
            &DefaultEnglishStrings,
        );
        assert!(wait_for(|| started.load(Ordering::SeqCst)));
        dialog.cancel_pending();
        assert!(!dialog.is_connecting());
        assert!(dialog.password.is_empty());
        release_tx.send(()).unwrap();
        assert!(wait_for(|| !rolled_back.lock().unwrap().is_empty()));
        assert_eq!(
            rolled_back.lock().unwrap()[0],
            PathBuf::from(r"\\nas\share")
        );
    }

    #[test]
    fn cancel_after_result_published_still_rolls_back() {
        let conn: NetworkFolderConnectFn = Arc::new(|_, _, _| NetworkConnectResult::Ready);
        let rolled_back = Arc::new(AtomicBool::new(false));
        let rolled_worker = Arc::clone(&rolled_back);
        let mut dialog = NetworkFolderDialogState::default();
        dialog.set_rollback(Arc::new(move |_| {
            rolled_worker.store(true, Ordering::SeqCst);
        }));
        start_connect(
            &mut dialog,
            None,
            PathBuf::from(r"\\nas\share"),
            &conn,
            &DefaultEnglishStrings,
        );
        let slot = dialog.pending_connect.clone().unwrap();
        assert!(wait_for(|| slot.lock().unwrap().is_some()));
        dialog.cancel_pending();
        assert!(rolled_back.load(Ordering::SeqCst));
    }

    #[test]
    fn debug_output_never_contains_password() {
        let dialog = NetworkFolderDialogState {
            password: "hunter2".into(),
            ..NetworkFolderDialogState::default()
        };
        assert!(!format!("{dialog:?}").contains("hunter2"));
    }
}
