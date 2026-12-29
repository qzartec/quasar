use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use egui::{
    vec2, Align, Align2, Color32, Context, CornerRadius, Layout, Rect, RichText, ScrollArea, Sense,
    Stroke, Ui, Vec2, Window,
};
use troy_model::{
    format_size, is_blocked_windows_device_path, CleanupStatus, RichError, SizeUnit, ThemePalette,
};
use troy_platform::backup::{
    validate_backup_request_with_options, BackupOptions, SkippedItemRecord,
};
use troy_platform::{
    connect_network_folder, default_backup_name_for_sources, extract_unc_share_root,
    query_available_space, resolve_backup_target_path, resolve_backup_target_path_for_kind,
    BackupMode, BackupRequest, BackupSourceItem, NetworkConnectResult, SmbSessionRegistry,
    TaskKindSummary, TaskQueueSnapshot, TaskStatus, ZipCompressionLevel,
};
use troy_state::AppState;

use crate::host::{
    mask_path_for_streamer, DestinationPickerProvider, HostSourceInfo, RemoteBrowseOutcome,
    RemoteDestinationSelection, RemoteDirEntry, SavedDestinationProfile, TroyUiHostConfig,
};
use crate::overview::NetworkFolderConnectFn;
use crate::strings::{DefaultEnglishStrings, TroyStrings};
use crate::theme::{scale_alpha, to_color32};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerFilterAction {
    ToggleOwner(u16),
    SelectAll,
    ClearAll,
    RequestIndexOwners,
}

pub fn show_owner_filter_bar(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
) -> Vec<OwnerFilterAction> {
    show_owner_filter_bar_with_strings(ui, state, palette, &DefaultEnglishStrings)
}

pub fn show_owner_filter_bar_with_strings(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> Vec<OwnerFilterAction> {
    show_owner_filter_bar_with_options(ui, state, palette, strings, false)
}

pub fn show_owner_filter_bar_with_options(
    ui: &mut Ui,
    state: &AppState,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
    can_request_index_owners: bool,
) -> Vec<OwnerFilterAction> {
    let mut actions = Vec::new();
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let primary = to_color32(palette.text_primary);

    egui::Frame::NONE
        .fill(scale_alpha(to_color32(palette.surface), 0.92))
        .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let filter_active = state.is_owner_filter_active();
            ui.allocate_ui_with_layout(
                vec2(ui.available_width().max(1.0), 24.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                if ui
                    .add_enabled(
                        filter_active,
                        egui::Button::new(strings.show_all_button().as_ref()).small(),
                    )
                    .on_hover_text(strings.show_all_owners_tooltip().as_ref())
                    .clicked()
                {
                    actions.push(OwnerFilterAction::SelectAll);
                }
                let title_w = ui.available_width().max(32.0);
                ui.allocate_ui_with_layout(
                    vec2(title_w, 20.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_max_width(title_w);
                        ui.add(
                            egui::Label::new(
                                RichText::new(strings.owners_header().as_ref())
                                    .strong()
                                    .color(primary),
                            )
                            .truncate(),
                        );
                    },
                );
            },
            );

            if state.owner_indexing && state.owner_totals.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(strings.indexing_owners().as_ref())
                        .small()
                        .italics()
                        .color(muted),
                );
                return;
            }

            if state.owner_totals.is_empty() && can_request_index_owners {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(strings.bk_owner_index_hint().as_ref())
                        .small()
                        .color(muted),
                );
                ui.add_space(4.0);
                if ui
                    .add(egui::Button::new(strings.index_owners_button().as_ref()).small())
                    .clicked()
                {
                    actions.push(OwnerFilterAction::RequestIndexOwners);
                }
                return;
            }

            ui.label(
                RichText::new(if filter_active {
                    strings.owners_selected_count(state.selected_owners.len())
                } else {
                    strings.owners_all_shown_hint().into_owned()
                })
                .small()
                .color(if filter_active { accent } else { muted }),
            );

            ui.add_space(4.0);
            let list_max_h = ui.available_height().max(44.0);
            ScrollArea::vertical()
                .id_salt("owner_filter_scroll")
                .max_height(list_max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let row_w = ui.available_width().max(80.0);
                    for (owner_idx, name, bytes) in &state.owner_totals {
                        let checked = state.selected_owners.contains(owner_idx);
                        let size_str = format_size(*bytes, state.size_unit);
                        let fill = if checked {
                            scale_alpha(accent, 0.20)
                        } else {
                            scale_alpha(muted, 0.08)
                        };
                        let stroke = if checked {
                            Stroke::new(1.0, scale_alpha(accent, 0.75))
                        } else {
                            Stroke::new(1.0, scale_alpha(muted, 0.25))
                        };
                        let text_color = if checked || !filter_active {
                            primary
                        } else {
                            muted
                        };

                        let (row_rect, resp) =
                            ui.allocate_exact_size(vec2(row_w, 24.0), Sense::click());
                        let resp = resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(format!("{name}  ·  {size_str}"));
                        ui.painter().rect(
                            row_rect,
                            CornerRadius::same(7),
                            fill,
                            stroke,
                            egui::StrokeKind::Inside,
                        );

                        let inner_rect = row_rect.shrink2(vec2(6.0, 2.0));
                        let mut row_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(inner_rect)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        let name_w = (inner_rect.width() - 56.0).max(40.0);
                        row_ui.allocate_ui_with_layout(
                            vec2(name_w, 20.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_max_width(name_w);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "{} {name}",
                                            if checked { "[x]" } else { "[ ]" }
                                        ))
                                        .small()
                                        .color(text_color),
                                    )
                                    .truncate()
                                    .selectable(false),
                                );
                            },
                        );
                        row_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&size_str).small().monospace().color(muted),
                                )
                                .selectable(false),
                            );
                        });

                        if resp.clicked() {
                            actions.push(OwnerFilterAction::ToggleOwner(*owner_idx));
                        }
                    }
                });
        });

    actions
}

const REMOTE_POLL_MIN_INTERVAL_SECS: f64 = 0.1;
const REMOTE_POLL_MAX_PASS_GAP: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskProbeKey {
    destination_dir: PathBuf,
    target_path: PathBuf,
    check_recursion: bool,
}

#[derive(Debug, Clone)]
struct DiskProbeResult {
    key: DiskProbeKey,
    dest_is_dir: bool,
    available_bytes: Option<u64>,
    target_exists: bool,
    auth_required: Option<String>,
    connect_error: Option<String>,
    self_recursion: bool,
}

#[derive(Debug, Clone, Default)]
struct DiskProbeView {
    dest_is_dir: Option<bool>,
    available_bytes: Option<u64>,
    target_exists: bool,
    auth_required: Option<String>,
    connect_error: Option<String>,
    self_recursion: bool,
}

#[derive(Debug, Default)]
struct DiskProbeCache {
    requested: Option<DiskProbeKey>,
    result: Option<DiskProbeResult>,
}

type PendingBackupAuthSlot = Arc<Mutex<Option<NetworkConnectResult>>>;

type RemoteKey = (String, String);

#[derive(Debug, Clone, PartialEq)]
struct RemoteInFlight {
    key: RemoteKey,
    last_time: f64,
    last_pass: u64,
}

#[derive(Debug, Default)]
struct RemoteSpaceSlot {
    requested: Option<RemoteKey>,
    result: Option<(RemoteKey, Result<Option<u64>, String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NameCollision {
    entries: Vec<(PathBuf, String)>,
}

fn remote_poll_due(
    in_flight: Option<&RemoteInFlight>,
    key: &RemoteKey,
    now: f64,
    pass: u64,
) -> bool {
    match in_flight {
        Some(flight) if &flight.key == key => {
            now - flight.last_time >= REMOTE_POLL_MIN_INTERVAL_SECS
                || pass.saturating_sub(flight.last_pass) >= REMOTE_POLL_MAX_PASS_GAP
        }
        _ => true,
    }
}

fn source_root_name(src: &BackupSourceItem) -> String {
    if src.name.is_empty() {
        src.path
            .file_name()
            .map_or_else(|| "item".to_string(), |s| s.to_string_lossy().into_owned())
    } else {
        src.name.clone()
    }
}

fn preview_stored_names(sources: &[BackupSourceItem]) -> Vec<String> {
    let mut used: HashMap<String, usize> = HashMap::new();
    sources
        .iter()
        .map(|src| {
            let clean = source_root_name(src);
            let count = used.entry(clean.to_lowercase()).or_insert(0);
            *count += 1;
            let n = *count;
            if n == 1 {
                return clean;
            }
            if !src.is_dir {
                if let Some(dot) = clean.rfind('.') {
                    if dot > 0 && dot + 1 < clean.len() {
                        let stem = clean.get(..dot).unwrap_or(clean.as_str());
                        let ext = clean.get(dot + 1..).unwrap_or("");
                        return format!("{stem}_{n}.{ext}");
                    }
                }
            }
            format!("{clean}_{n}")
        })
        .collect()
}

fn compute_name_collisions(sources: &[BackupSourceItem]) -> Vec<NameCollision> {
    let stored = preview_stored_names(sources);
    let mut groups: Vec<NameCollision> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (src, stored_name) in sources.iter().zip(stored.iter()) {
        let key = source_root_name(src).to_lowercase();
        let idx = *index.entry(key).or_insert_with(|| {
            groups.push(NameCollision {
                entries: Vec::new(),
            });
            groups.len() - 1
        });
        if let Some(group) = groups.get_mut(idx) {
            group.entries.push((src.path.clone(), stored_name.clone()));
        }
    }
    groups.retain(|g| g.entries.len() > 1);
    groups
}

fn normalized_components(path: &Path) -> Vec<String> {
    let raw = path.to_string_lossy();
    let stripped =
        troy_model::strip_windows_verbatim_prefix(&raw).unwrap_or_else(|_| raw.to_string());
    let mut parts: Vec<String> = Vec::new();
    let unc_marker = "\\\\";
    if stripped.starts_with(unc_marker) {
        parts.push(unc_marker.to_string());
    }
    for seg in stripped.split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".") {
        if seg == ".." {
            if parts.last().is_some_and(|last| last != unc_marker) {
                parts.pop();
            }
            continue;
        }
        parts.push(if cfg!(windows) {
            seg.to_lowercase()
        } else {
            seg.to_string()
        });
    }
    parts
}

fn path_is_within(child: &Path, ancestor: &Path) -> bool {
    if ancestor.as_os_str().is_empty() {
        return false;
    }
    let c = normalized_components(child);
    let a = normalized_components(ancestor);
    a.len() <= c.len() && c.iter().zip(a.iter()).all(|(x, y)| x == y)
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    path_is_within(a, b) || path_is_within(b, a)
}

fn canonicalize_lenient(path: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut current = path.to_path_buf();
    loop {
        match std::fs::canonicalize(&current) {
            Ok(mut base) => {
                for part in tail.iter().rev() {
                    base.push(part);
                }
                return base;
            }
            Err(_) => {
                let name = current.file_name().map(ToOwned::to_owned);
                let parent = current.parent().map(Path::to_path_buf);
                match (name, parent) {
                    (Some(name), Some(parent)) => {
                        tail.push(name);
                        current = parent;
                    }
                    _ => return path.to_path_buf(),
                }
            }
        }
    }
}

fn canonical_self_recursion(sources: &[PathBuf], target: &Path) -> bool {
    let canon_target = canonicalize_lenient(target);
    sources
        .iter()
        .any(|src| path_is_within(&canon_target, &canonicalize_lenient(src)))
}

fn lexical_target_inside_sources(target: &Path, sources: &[BackupSourceItem]) -> bool {
    sources.iter().any(|src| path_is_within(target, &src.path))
}

fn is_device_destination(raw: &str) -> bool {
    is_blocked_windows_device_path(raw.trim().trim_matches('"').trim())
}

fn protocol_family(protocol: &str) -> String {
    let upper = protocol.trim().to_ascii_uppercase();
    if upper == "SFTP" {
        "SSH".to_string()
    } else {
        upper
    }
}

fn source_host_token(label: &str) -> String {
    let after_at = label.rsplit_once('@').map_or(label, |(_, rest)| rest);
    after_at
        .split([':', '/'])
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

fn endpoints_match(info: &HostSourceInfo, profile: &SavedDestinationProfile) -> bool {
    if protocol_family(&info.protocol) != protocol_family(&profile.protocol) {
        return false;
    }
    let host = source_host_token(&info.display_label);
    let name = profile.name.trim().to_lowercase();
    if host.is_empty() || name.is_empty() {
        return true;
    }
    name.contains(&host) || host.contains(&name)
}

fn final_target_name(req: &BackupRequest) -> String {
    let clean = req.target_name.trim();
    match req.mode {
        BackupMode::Copy => clean.to_string(),
        BackupMode::Zip(_) => {
            if clean.is_empty() || clean.to_ascii_lowercase().ends_with(".zip") {
                clean.to_string()
            } else {
                format!("{clean}.zip")
            }
        }
    }
}

fn remote_target_exists(
    entries: &[RemoteDirEntry],
    req: &BackupRequest,
    case_insensitive: bool,
) -> bool {
    let name = final_target_name(req);
    if name.is_empty() {
        return false;
    }
    entries.iter().any(|e| {
        if case_insensitive {
            e.name.eq_ignore_ascii_case(&name)
        } else {
            e.name == name
        }
    })
}

fn rollback_connection(target: &Path) {
    if let Some(share) = extract_unc_share_root(target) {
        let _ = SmbSessionRegistry::new().disconnect_share(&share);
    }
}

#[derive(Debug, Clone)]
pub struct BackupDialogState {
    pub sources: Vec<BackupSourceItem>,
    pub destination_dir: String,
    pub is_zip: bool,
    pub compression: ZipCompressionLevel,
    pub folder_name: String,
    pub archive_name: String,
    pub delete_originals_after: bool,
    pub confirming: bool,
    pub prefilled_from_saved: bool,
    pub prefilled_dir_missing: bool,
    pub use_credentials: bool,
    pub username: String,
    pub password: String,
    pub show_password: bool,
    pub auth_error: Option<String>,
    pub connect_error: Option<String>,
    pub use_saved_connection: bool,
    pub selected_profile_id: Option<String>,
    pub remote_path: String,
    pub remote_entries: Vec<RemoteDirEntry>,
    pub remote_browse_error: Option<String>,
    pub remote_auth_required: bool,
    pub remote_inline_password: String,
    pub remote_show_password: bool,
    pub remote_free_space: Option<Option<u64>>,
    pub remote_space_error: Option<String>,
    pub remote_browsing: bool,
    pub remote_oauth_pending: Option<String>,
    pub hydrate_cloud_placeholders: bool,
    pub keep_generations: Option<u16>,
    pub read_back_verify: bool,
    remote_loaded_key: Option<RemoteKey>,
    remote_in_flight: Option<RemoteInFlight>,
    remote_space: Arc<(Mutex<RemoteSpaceSlot>, Condvar)>,
    pending_auth: Option<PendingBackupAuthSlot>,
    auth_cancel: Arc<AtomicBool>,
    disk_probe: Arc<Mutex<DiskProbeCache>>,
    active_targets: Vec<PathBuf>,
    collisions: Option<(usize, Arc<Vec<NameCollision>>)>,
}

impl BackupDialogState {
    #[must_use]
    pub fn from_sources(sources: Vec<BackupSourceItem>) -> Self {
        let folder_name = default_backup_name_for_sources(BackupMode::Copy, &sources);
        let archive_name = default_backup_name_for_sources(
            BackupMode::Zip(ZipCompressionLevel::Medium),
            &sources,
        );
        Self {
            sources,
            destination_dir: String::new(),
            is_zip: false,
            compression: ZipCompressionLevel::Medium,
            folder_name,
            archive_name,
            delete_originals_after: false,
            confirming: false,
            prefilled_from_saved: false,
            prefilled_dir_missing: false,
            use_credentials: false,
            username: String::new(),
            password: String::new(),
            show_password: false,
            auth_error: None,
            connect_error: None,
            use_saved_connection: false,
            selected_profile_id: None,
            remote_path: "/".to_string(),
            remote_entries: Vec::new(),
            remote_browse_error: None,
            remote_auth_required: false,
            remote_inline_password: String::new(),
            remote_show_password: false,
            remote_free_space: None,
            remote_space_error: None,
            remote_browsing: false,
            remote_oauth_pending: None,
            hydrate_cloud_placeholders: false,
            keep_generations: None,
            read_back_verify: true,
            remote_loaded_key: None,
            remote_in_flight: None,
            remote_space: Arc::new((Mutex::new(RemoteSpaceSlot::default()), Condvar::new())),
            pending_auth: None,
            auth_cancel: Arc::new(AtomicBool::new(false)),
            disk_probe: Arc::new(Mutex::new(DiskProbeCache::default())),
            active_targets: Vec::new(),
            collisions: None,
        }
    }

    #[must_use]
    pub fn is_authenticating(&self) -> bool {
        self.pending_auth.is_some() || (self.use_saved_connection && self.remote_browsing)
    }

    #[must_use]
    pub fn to_options(&self) -> BackupOptions {
        BackupOptions {
            hydrate_cloud_placeholders: self.hydrate_cloud_placeholders,
            keep_generations: self.keep_generations,
            read_back_verify: self.read_back_verify || self.delete_originals_after,
            write_manifest: true,
        }
    }

    pub fn set_active_tasks(&mut self, snapshot: &TaskQueueSnapshot) {
        self.active_targets = snapshot
            .tasks
            .iter()
            .filter(|t| t.status.is_active_or_queued())
            .filter_map(|t| match &t.kind {
                TaskKindSummary::BackupCopy { target_path }
                | TaskKindSummary::BackupZip { target_path, .. } => Some(target_path.clone()),
                TaskKindSummary::Delete { .. } => None,
            })
            .collect();
    }

    fn active_target_conflict(&self, target: &Path) -> bool {
        !target.as_os_str().is_empty()
            && self
                .active_targets
                .iter()
                .any(|active| paths_overlap(active, target))
    }

    fn cancel_background(&mut self) {
        self.auth_cancel.store(true, Ordering::SeqCst);
        self.pending_auth = None;
    }

    fn name_collisions(&mut self) -> Arc<Vec<NameCollision>> {
        let len = self.sources.len();
        if let Some((cached_len, cached)) = &self.collisions {
            if *cached_len == len {
                return Arc::clone(cached);
            }
        }
        let fresh = Arc::new(compute_name_collisions(&self.sources));
        self.collisions = Some((len, Arc::clone(&fresh)));
        fresh
    }

    fn invalidate_probe(&self) {
        let mut cache = self.disk_probe.lock().unwrap_or_else(|e| e.into_inner());
        cache.requested = None;
        cache.result = None;
    }

    fn reset_remote_browse(&mut self) {
        self.remote_browse_error = None;
        self.remote_entries.clear();
        self.remote_free_space = None;
        self.remote_space_error = None;
        self.remote_browsing = false;
        self.remote_loaded_key = None;
        self.remote_in_flight = None;
        self.remote_oauth_pending = None;
        let mut slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
        slot.requested = None;
        slot.result = None;
    }

    fn current_remote_key(&self) -> Option<RemoteKey> {
        self.selected_profile_id
            .clone()
            .map(|id| (id, self.remote_path.clone()))
    }

    fn remote_space_pending(&self) -> bool {
        let current = self.current_remote_key();
        let slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
        current.is_some() && slot.requested == current
    }

    fn poll_remote_space(&mut self) {
        let current = self.current_remote_key();
        let taken = {
            let mut slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
            let taken = slot.result.take();
            if let Some((ref key, _)) = taken {
                if slot.requested.as_ref() == Some(key) {
                    slot.requested = None;
                }
            }
            taken
        };
        if let Some((key, res)) = taken {
            if Some(&key) == current.as_ref() {
                match res {
                    Ok(value) => {
                        self.remote_free_space = Some(value);
                        self.remote_space_error = None;
                    }
                    Err(err) => {
                        self.remote_free_space = None;
                        self.remote_space_error = Some(err);
                    }
                }
            }
        }
    }

    fn start_remote_space_probe(
        &mut self,
        ctx: &Context,
        picker: Arc<dyn DestinationPickerProvider>,
        profile_id: &str,
        path: &str,
        secret: Option<String>,
    ) -> Result<(), String> {
        let key: RemoteKey = (profile_id.to_string(), path.to_string());
        self.remote_free_space = None;
        self.remote_space_error = None;
        {
            let mut slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
            slot.requested = Some(key.clone());
            slot.result = None;
        }
        let slot_arc = Arc::clone(&self.remote_space);
        let repaint_ctx = ctx.clone();
        let profile = profile_id.to_string();
        let remote_path = path.to_string();
        let thread_key = key.clone();
        let spawn = thread::Builder::new()
            .name("troy-backup-remote-space".to_string())
            .spawn(move || {
                let res = picker.probe_free_space(&profile, &remote_path, secret.as_deref());
                {
                    let mut guard = slot_arc.0.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.requested.as_ref() == Some(&thread_key) {
                        guard.result = Some((thread_key, res));
                    }
                    slot_arc.1.notify_all();
                }
                repaint_ctx.request_repaint();
            });
        match spawn {
            Ok(_) => {
                let guard = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
                let _ = self.remote_space.1.wait_timeout_while(
                    guard,
                    Duration::from_millis(12),
                    |s| s.requested.as_ref() == Some(&key) && s.result.is_none(),
                );
                self.poll_remote_space();
                Ok(())
            }
            Err(err) => {
                let mut slot = self.remote_space.0.lock().unwrap_or_else(|e| e.into_inner());
                slot.requested = None;
                Err(err.to_string())
            }
        }
    }

    fn poll_disk_probe(
        &mut self,
        ctx: &Context,
        req: &BackupRequest,
        connector: Option<&NetworkFolderConnectFn>,
        check_recursion: bool,
        strings: &dyn TroyStrings,
    ) -> DiskProbeView {
        if req.destination_dir.as_os_str().is_empty() {
            return DiskProbeView {
                dest_is_dir: Some(false),
                ..DiskProbeView::default()
            };
        }
        let key = DiskProbeKey {
            destination_dir: req.destination_dir.clone(),
            target_path: resolve_backup_target_path(req),
            check_recursion,
        };
        let mut cache = self.disk_probe.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref res) = cache.result {
            if res.key == key {
                return DiskProbeView {
                    dest_is_dir: Some(res.dest_is_dir),
                    available_bytes: res.available_bytes,
                    target_exists: res.target_exists,
                    auth_required: res.auth_required.clone(),
                    connect_error: res.connect_error.clone(),
                    self_recursion: res.self_recursion,
                };
            }
        }
        if cache.requested.as_ref() != Some(&key) {
            cache.requested = Some(key.clone());
            let probe_arc = Arc::clone(&self.disk_probe);
            let repaint_ctx = ctx.clone();
            let conn = connector.cloned();
            let source_paths: Vec<PathBuf> = self.sources.iter().map(|s| s.path.clone()).collect();
            let thread_key = key.clone();
            let spawn = thread::Builder::new()
                .name("troy-disk-probe".to_string())
                .spawn(move || {
                    let key = thread_key;
                    let connect_res = if let Some(ref c) = conn {
                        c(&key.destination_dir, None, None)
                    } else {
                        connect_network_folder(&key.destination_dir, None, None)
                    };
                    let mut result = DiskProbeResult {
                        key: key.clone(),
                        dest_is_dir: false,
                        available_bytes: None,
                        target_exists: false,
                        auth_required: None,
                        connect_error: None,
                        self_recursion: false,
                    };
                    match connect_res {
                        NetworkConnectResult::Ready => {
                            result.dest_is_dir = true;
                            result.available_bytes = query_available_space(&key.destination_dir).ok();
                            result.target_exists = key.target_path.exists();
                            result.self_recursion = key.check_recursion
                                && canonical_self_recursion(&source_paths, &key.target_path);
                        }
                        NetworkConnectResult::AuthRequired(msg) => {
                            result.auth_required = Some(msg);
                        }
                        NetworkConnectResult::Failed(msg) => {
                            result.connect_error = Some(msg);
                        }
                    }
                    {
                        let mut guard = probe_arc.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.requested.as_ref() == Some(&key) {
                            guard.result = Some(result);
                        }
                    }
                    repaint_ctx.request_repaint();
                });
            if let Err(err) = spawn {
                cache.result = Some(DiskProbeResult {
                    key,
                    dest_is_dir: false,
                    available_bytes: None,
                    target_exists: false,
                    auth_required: None,
                    connect_error: Some(strings.bk_thread_spawn_failed(&err.to_string())),
                    self_recursion: false,
                });
            }
        }
        DiskProbeView::default()
    }

    #[must_use]
    pub fn to_request(&self) -> BackupRequest {
        let mode = if self.is_zip {
            BackupMode::Zip(self.compression)
        } else {
            BackupMode::Copy
        };
        let target_name = if self.is_zip {
            self.archive_name.clone()
        } else {
            self.folder_name.clone()
        };
        let raw_dir = self.destination_dir.trim().trim_matches('"').trim();
        let dest_dir = if raw_dir.starts_with("\\\\") || raw_dir.starts_with("//") {
            PathBuf::from(raw_dir.replace('/', "\\"))
        } else {
            PathBuf::from(raw_dir)
        };
        BackupRequest {
            destination_dir: dest_dir,
            target_name,
            mode,
            sources: self.sources.clone(),
            delete_originals_after: self.delete_originals_after,
        }
    }
}

pub enum BackupDialogOutcome {
    KeepOpen,
    Cancelled,
    Confirmed(BackupRequest),
    ConfirmedRemote {
        request: BackupRequest,
        destination: RemoteDestinationSelection,
    },
}

pub fn show_backup_dialog(
    ctx: &Context,
    dialog: &mut BackupDialogState,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
) -> BackupDialogOutcome {
    show_backup_dialog_with_connector(ctx, dialog, size_unit, palette, pick_folder, None)
}

pub fn show_backup_dialog_with_connector(
    ctx: &Context,
    dialog: &mut BackupDialogState,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    connector: Option<&NetworkFolderConnectFn>,
) -> BackupDialogOutcome {
    show_backup_dialog_with_host(
        ctx,
        dialog,
        size_unit,
        palette,
        pick_folder,
        connector,
        &TroyUiHostConfig::default(),
    )
}

fn remote_dir_display_and_parent(remote_path: &str) -> (String, Option<String>) {
    let raw = remote_path.trim();
    if raw.is_empty() || raw == "/" {
        return ("/".to_string(), None);
    }
    if raw.contains('\\') {
        let trimmed = raw.trim_end_matches(['\\', '/']);
        if let Some(unc_body) = trimmed.strip_prefix("\\\\") {
            let parts: Vec<&str> = unc_body.split('\\').filter(|s| !s.is_empty()).collect();
            if parts.len() <= 2 {
                return (trimmed.to_string(), None);
            }
            let leaf = parts.last().copied().unwrap_or(trimmed).to_string();
            let parent = format!("\\\\{}", parts[..parts.len() - 1].join("\\"));
            return (leaf, Some(parent));
        }
        if trimmed.len() == 2 && trimmed.ends_with(':') {
            return (format!("{trimmed}\\"), None);
        }
        if let Some((par, leaf)) = trimmed.rsplit_once('\\') {
            let parent = if par.len() == 2 && par.ends_with(':') {
                format!("{par}\\")
            } else {
                par.to_string()
            };
            return (leaf.to_string(), Some(parent));
        }
        return (trimmed.to_string(), None);
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        return ("/".to_string(), None);
    }
    if raw.starts_with('/') {
        match trimmed.rsplit_once('/') {
            Some(("", leaf)) => (leaf.to_string(), Some("/".to_string())),
            Some((par, leaf)) => (leaf.to_string(), Some(par.to_string())),
            None => (trimmed.to_string(), Some("/".to_string())),
        }
    } else {
        match trimmed.rsplit_once('/') {
            Some((par, leaf)) => (leaf.to_string(), Some(par.to_string())),
            None => (trimmed.to_string(), Some(String::new())),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_backup_dialog_with_host(
    ctx: &Context,
    dialog: &mut BackupDialogState,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    pick_folder: &mut Option<Box<dyn FnMut() -> Option<PathBuf>>>,
    connector: Option<&NetworkFolderConnectFn>,
    host: &TroyUiHostConfig,
) -> BackupDialogOutcome {
    let mut outcome = BackupDialogOutcome::KeepOpen;
    let esc_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let esc_owned_by_popup = esc_pressed && egui::Popup::is_any_open(ctx);
    let confirming_at_start = dialog.confirming;
    dialog.poll_remote_space();

    let s = host.strings.as_ref();
    let has_remote_picker = host.destination_picker.is_some();
    if !has_remote_picker {
        dialog.use_saved_connection = false;
    }
    let remote_profiles = host
        .destination_picker
        .as_deref()
        .map(|p| p.list_profiles())
        .unwrap_or_default();

    if let Some(slot) = &dialog.pending_auth {
        let finished = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(res) = finished {
            dialog.pending_auth = None;
            match res {
                NetworkConnectResult::Ready => {
                    dialog.password.clear();
                    dialog.auth_error = None;
                    dialog.use_credentials = false;
                    dialog.invalidate_probe();
                }
                NetworkConnectResult::AuthRequired(msg) => {
                    dialog.use_credentials = true;
                    dialog.auth_error = Some(msg);
                }
                NetworkConnectResult::Failed(msg) => {
                    dialog.use_credentials = true;
                    dialog.connect_error = Some(msg.clone());
                    dialog.auth_error = Some(msg);
                }
            }
        }
    }

    let mut is_open = true;
    let mut req = dialog.to_request();
    let source_is_remote = host
        .source_info
        .as_ref()
        .is_some_and(HostSourceInfo::is_remote);
    let device_path_blocked =
        !dialog.use_saved_connection && is_device_destination(&dialog.destination_dir);
    let probe_view = if dialog.use_saved_connection {
        DiskProbeView {
            dest_is_dir: Some(true),
            available_bytes: dialog.remote_free_space.flatten(),
            ..DiskProbeView::default()
        }
    } else if device_path_blocked {
        DiskProbeView {
            dest_is_dir: Some(false),
            ..DiskProbeView::default()
        }
    } else {
        dialog.poll_disk_probe(ctx, &req, connector, !source_is_remote, s)
    };
    let DiskProbeView {
        mut dest_is_dir,
        mut available_bytes,
        mut target_exists,
        auth_required,
        connect_error: probe_connect_error,
        self_recursion,
    } = probe_view;
    if !dialog.use_saved_connection {
        if probe_connect_error.is_some() {
            dialog.connect_error.clone_from(&probe_connect_error);
        } else if dest_is_dir == Some(true) || device_path_blocked {
            dialog.connect_error = None;
        }
    }
    let is_unc_dest = !dialog.use_saved_connection
        && !device_path_blocked
        && extract_unc_share_root(&req.destination_dir).is_some();
    if let Some(ref auth_msg) = auth_required {
        dialog.use_credentials = true;
        if dialog.auth_error.is_none() {
            dialog.auth_error = Some(auth_msg.clone());
        }
        dialog.prefilled_from_saved = false;
    } else if !dialog.use_saved_connection
        && !device_path_blocked
        && dialog.prefilled_from_saved
        && dest_is_dir == Some(false)
        && !is_unc_dest
    {
        dialog.prefilled_from_saved = false;
        dialog.prefilled_dir_missing = true;
        dialog.destination_dir.clear();
        req = dialog.to_request();
        dest_is_dir = Some(false);
        available_bytes = None;
        target_exists = false;
    } else if dest_is_dir == Some(true) {
        dialog.prefilled_from_saved = false;
        dialog.auth_error = None;
    }

    if dialog.use_saved_connection {
        let valid_current = dialog.selected_profile_id.as_deref().is_some_and(|id| {
            remote_profiles
                .iter()
                .any(|p| p.id == id && p.blocked_by_policy.is_none())
        });
        if !valid_current {
            if let Some(first) = remote_profiles
                .iter()
                .find(|p| p.blocked_by_policy.is_none())
            {
                dialog.selected_profile_id = Some(first.id.clone());
                dialog.remote_path = first.default_path.clone();
                dialog.remote_auth_required = first.requires_password_prompt;
                dialog.reset_remote_browse();
            }
        }
    }

    let mut selected_profile = dialog
        .selected_profile_id
        .as_deref()
        .and_then(|id| remote_profiles.iter().find(|p| p.id == id))
        .cloned();
    let saved_is_smb = selected_profile
        .as_ref()
        .is_some_and(|p| p.protocol.eq_ignore_ascii_case("SMB"));
    if dialog.use_saved_connection {
        let trimmed = dialog.remote_path.trim();
        req.destination_dir = if trimmed.is_empty() {
            PathBuf::from("/")
        } else if !saved_is_smb {
            PathBuf::from(trimmed.replace('\\', "/"))
        } else {
            PathBuf::from(trimmed)
        };
    }

    if dialog.delete_originals_after {
        dialog.read_back_verify = true;
    }

    let authenticating = dialog.is_authenticating();
    let remote_space_pending = dialog.use_saved_connection && dialog.remote_space_pending();
    let probe_pending = (!dialog.use_saved_connection
        && !device_path_blocked
        && dest_is_dir.is_none()
        && !req.destination_dir.as_os_str().is_empty())
        || remote_space_pending;
    let same_endpoint = if dialog.use_saved_connection {
        match (source_is_remote, host.source_info.as_ref(), selected_profile.as_ref()) {
            (true, Some(info), Some(prof)) => endpoints_match(info, prof),
            _ => false,
        }
    } else {
        !source_is_remote
    };
    let target_exists = if dialog.use_saved_connection {
        remote_target_exists(&dialog.remote_entries, &req, saved_is_smb)
    } else {
        target_exists
    };
    let backup_options = dialog.to_options();
    let remote_space_unknown = dialog.use_saved_connection && available_bytes.is_none();
    let mut validation = validate_backup_request_with_options(
        &req,
        &backup_options,
        dest_is_dir,
        if remote_space_unknown {
            Some(u64::MAX)
        } else {
            available_bytes
        },
        target_exists,
        same_endpoint,
    );
    if remote_space_unknown {
        validation.available_bytes = None;
        validation.has_enough_space = false;
        validation.deficit_bytes = 0;
    }
    if device_path_blocked {
        validation.error = Some(s.bk_err_device_path_blocked().into_owned());
    } else if !dialog.use_saved_connection
        && dest_is_dir == Some(false)
        && !req.sources.is_empty()
        && !req.destination_dir.as_os_str().is_empty()
        && validation.error.is_some()
    {
        if let Some(ref msg) = probe_connect_error {
            validation.error = Some(msg.clone());
        } else if let Some(ref msg) = dialog.connect_error {
            validation.error = Some(msg.clone());
        }
    }
    if !dialog.use_saved_connection && self_recursion {
        validation.error = Some(s.bk_err_self_recursion().into_owned());
    }
    if dialog.use_saved_connection {
        if !saved_is_smb {
            validation.resolved_target_path =
                resolve_backup_target_path_for_kind(&req, troy_model::SourceKind::CloudRemote);
        }
        let target_name = req.target_name.trim();
        let target_name_invalid = target_name == "."
            || target_name == ".."
            || target_name.chars().any(|c| {
                matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                    || c.is_control()
            });
        let remote_recursion = same_endpoint
            && lexical_target_inside_sources(&validation.resolved_target_path, &req.sources);
        if req.sources.is_empty() {
            validation.error = Some(s.bk_err_no_items().into_owned());
        } else if selected_profile.is_none() {
            validation.error = Some(s.bk_err_select_saved_connection().into_owned());
        } else if let Some(ref prof) = selected_profile {
            if let Some(ref reason) = prof.blocked_by_policy {
                validation.error = Some(reason.clone());
            } else if dialog.remote_oauth_pending.is_some() {
                validation.error = Some(s.bk_err_oauth_pending().into_owned());
            } else if (prof.requires_password_prompt || dialog.remote_auth_required)
                && dialog.remote_inline_password.is_empty()
            {
                validation.error = Some(s.bk_err_enter_remote_password().into_owned());
            } else if target_name.is_empty() {
                validation.error = Some(s.bk_err_enter_target_name().into_owned());
            } else if target_name_invalid {
                validation.error = Some(s.bk_err_invalid_target_name().into_owned());
            } else if remote_recursion {
                validation.error = Some(s.bk_err_self_recursion().into_owned());
            }
        }
    }
    if validation.error.is_none()
        && dialog.active_target_conflict(&validation.resolved_target_path)
    {
        validation.error = Some(s.bk_err_active_task_conflict().into_owned());
    }

    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let ok_color = Color32::from_rgb(52, 199, 89);
    let warn_color = to_color32(palette.warning);
    let err_color = to_color32(palette.critical);

    let show_creds_panel = !dialog.confirming
        && !dialog.use_saved_connection
        && (dialog.use_credentials || auth_required.is_some());
    let win_h: f32 = if dialog.use_saved_connection && !dialog.confirming {
        670.0
    } else if show_creds_panel {
        610.0
    } else if !dialog.confirming && is_unc_dest {
        540.0
    } else {
        510.0
    };
    let vp = ctx.input(|i| i.viewport_rect());
    let max_win_w = 560.0_f32.min((vp.width() - 24.0).max(320.0));
    let max_win_h = (vp.height() - 24.0).max(260.0);
    let target_h = win_h.min(max_win_h);
    let default_pos = egui::Pos2::new(
        (vp.center().x - max_win_w * 0.5).max(vp.left() + 12.0),
        (vp.center().y - target_h * 0.5).max(vp.top() + 12.0),
    );

    let win_title = if dialog.confirming {
        s.confirm_backup_title()
    } else {
        s.backup_dialog_title()
    };
    let collisions = dialog.name_collisions();
    Window::new(win_title.as_ref())
        .open(&mut is_open)
        .collapsible(false)
        .resizable(false)
        .movable(true)
        .order(egui::Order::Middle)
        .default_pos(default_pos)
        .default_size([max_win_w, target_h])
        .max_width(max_win_w)
        .max_height(max_win_h)
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, to_color32(palette.specular_rim)))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            let total_size = format_size(validation.required_bytes, size_unit);
            ui.label(
                RichText::new(s.backup_selected_summary(dialog.sources.len(), &total_size))
                    .strong()
                    .color(primary),
            );
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            let body_max_h = (max_win_h - 156.0).max(110.0);
            if !dialog.confirming {
                ScrollArea::vertical()
                    .id_salt("backup_setup_body_scroll")
                    .max_height(body_max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if has_remote_picker {
                            ui.horizontal(|ui| {
                                if ui
                                    .selectable_label(
                                        !dialog.use_saved_connection,
                                        s.dest_tab_local_unc().as_ref(),
                                    )
                                    .clicked()
                                {
                                    dialog.use_saved_connection = false;
                                    dialog.remote_browsing = false;
                                    dialog.remote_in_flight = None;
                                }
                                if ui
                                    .selectable_label(
                                        dialog.use_saved_connection,
                                        s.dest_tab_saved_connection().as_ref(),
                                    )
                                    .clicked()
                                {
                                    dialog.use_saved_connection = true;
                                    if dialog.selected_profile_id.is_none() {
                                        if let Some(first) = remote_profiles
                                            .iter()
                                            .find(|p| p.blocked_by_policy.is_none())
                                        {
                                            dialog.selected_profile_id = Some(first.id.clone());
                                            dialog.remote_path = first.default_path.clone();
                                            dialog.remote_auth_required =
                                                first.requires_password_prompt;
                                            dialog.reset_remote_browse();
                                            selected_profile = Some(first.clone());
                                        }
                                    }
                                }
                            });
                            ui.add_space(6.0);
                        }

                        if dialog.use_saved_connection {
                            if remote_profiles.is_empty() {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(s.saved_connection_label().as_ref())
                                            .color(muted),
                                    );
                                    ui.label(
                                        RichText::new(s.no_saved_connections().as_ref())
                                            .small()
                                            .color(muted),
                                    );
                                });
                            } else {
                                let format_profile_label =
                                    |prof: &SavedDestinationProfile| -> String {
                                        if host.streamer_mode {
                                            format!(
                                                "{} · {}",
                                                prof.protocol,
                                                s.streamer_hidden_label()
                                            )
                                        } else {
                                            format!("[{}] {}", prof.protocol, prof.name)
                                        }
                                    };
                                let selected_text = selected_profile
                                    .as_ref()
                                    .map(format_profile_label)
                                    .unwrap_or_else(|| "—".to_string());
                                let mut picked_profile: Option<SavedDestinationProfile> = None;
                                ui.horizontal(|ui| {
                                    let conn_lbl = ui.label(
                                        RichText::new(s.saved_connection_label().as_ref())
                                            .color(muted),
                                    );
                                    let combo_w = ui.available_width().max(160.0);
                                    let combo_resp = egui::ComboBox::from_id_salt(
                                        "backup_remote_profile_combo",
                                    )
                                    .width(combo_w)
                                    .height(240.0)
                                    .truncate()
                                    .selected_text(selected_text)
                                    .show_ui(ui, |ui| {
                                        for prof in &remote_profiles {
                                            let is_sel = dialog.selected_profile_id.as_deref()
                                                == Some(prof.id.as_str());
                                            let blocked = prof.blocked_by_policy.is_some();
                                            let shown_name = format_profile_label(prof);
                                            let mut resp = ui.add_enabled(
                                                !blocked,
                                                egui::Button::selectable(is_sel, shown_name),
                                            );
                                            if let Some(ref reason) = prof.blocked_by_policy {
                                                resp = resp.on_disabled_hover_text(reason);
                                            }
                                            if resp.clicked() {
                                                picked_profile = Some(prof.clone());
                                            }
                                        }
                                    });
                                    combo_resp.response.labelled_by(conn_lbl.id);
                                });
                                if let Some(prof) = picked_profile {
                                    dialog.selected_profile_id = Some(prof.id.clone());
                                    dialog.remote_path = prof.default_path.clone();
                                    dialog.remote_auth_required = prof.requires_password_prompt;
                                    dialog.remote_inline_password.clear();
                                    dialog.reset_remote_browse();
                                    selected_profile = Some(prof);
                                }
                            }

                            ui.add_space(6.0);
                            let remote_path_lbl = ui.label(
                                RichText::new(s.remote_path_label().as_ref()).color(muted),
                            );
                            let mut trigger_browse = false;
                            let mut path_edit_focused = false;
                            let (_, up_parent) =
                                remote_dir_display_and_parent(&dialog.remote_path);
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width().max(1.0), 26.0),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            !dialog.remote_browsing,
                                            egui::Button::new(s.browse_button().as_ref())
                                                .min_size(Vec2::new(76.0, 26.0)),
                                        )
                                        .clicked()
                                    {
                                        trigger_browse = true;
                                    }
                                    if ui
                                        .add_enabled(
                                            up_parent.is_some() && !dialog.remote_browsing,
                                            egui::Button::new(s.up_button().as_ref())
                                                .min_size(Vec2::new(48.0, 26.0)),
                                        )
                                        .clicked()
                                    {
                                        if let Some(parent) = up_parent.clone() {
                                            dialog.remote_path = parent;
                                            dialog.remote_in_flight = None;
                                            trigger_browse = true;
                                        }
                                    }
                                    let edit = ui
                                        .add_enabled(
                                            !dialog.remote_browsing,
                                            egui::TextEdit::singleline(&mut dialog.remote_path)
                                                .desired_width(ui.available_width().max(80.0))
                                                .hint_text("/backups"),
                                        )
                                        .labelled_by(remote_path_lbl.id);
                                    path_edit_focused = edit.has_focus();
                                    if edit.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        trigger_browse = true;
                                    }
                                },
                            );

                            let needs_inline_pw = dialog.remote_oauth_pending.is_none()
                                && (selected_profile
                                    .as_ref()
                                    .is_some_and(|p| p.requires_password_prompt)
                                    || dialog.remote_auth_required);
                            let mut pw_edit_focused = false;
                            if needs_inline_pw {
                                ui.add_space(6.0);
                                let pw_lbl = ui.label(
                                    RichText::new(s.remote_inline_password_label().as_ref())
                                        .small()
                                        .color(muted),
                                );
                                ui.allocate_ui_with_layout(
                                    vec2(ui.available_width().max(1.0), 26.0),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(s.connect_button().as_ref())
                                                    .min_size(Vec2::new(76.0, 26.0)),
                                            )
                                            .clicked()
                                        {
                                            trigger_browse = true;
                                        }
                                        let toggle = if dialog.remote_show_password {
                                            s.hide_password()
                                        } else {
                                            s.show_password()
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(toggle.as_ref())
                                                    .min_size(Vec2::new(54.0, 26.0)),
                                            )
                                            .clicked()
                                        {
                                            dialog.remote_show_password =
                                                !dialog.remote_show_password;
                                        }
                                        let pw = ui
                                            .add_sized(
                                                [ui.available_width().max(80.0), 26.0],
                                                egui::TextEdit::singleline(
                                                    &mut dialog.remote_inline_password,
                                                )
                                                .password(!dialog.remote_show_password)
                                                .hint_text(s.password_label().as_ref()),
                                            )
                                            .labelled_by(pw_lbl.id);
                                        pw_edit_focused = pw.has_focus();
                                        if pw.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        {
                                            trigger_browse = true;
                                        }
                                    },
                                );
                                ui.label(
                                    RichText::new(s.remote_inline_password_note().as_ref())
                                        .small()
                                        .color(muted),
                                );
                            }

                            let current_profile_id = dialog.selected_profile_id.clone();
                            let mut cancel_oauth = false;
                            if let Some(oauth_msg) = dialog.remote_oauth_pending.clone() {
                                ui.add_space(6.0);
                                egui::Frame::NONE
                                    .fill(scale_alpha(accent, 0.10))
                                    .stroke(Stroke::new(1.0, scale_alpha(accent, 0.45)))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(egui::Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(s.bk_oauth_heading().as_ref())
                                                .small()
                                                .strong()
                                                .color(accent),
                                        );
                                        ui.label(RichText::new(&oauth_msg).small().color(primary));
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            if let (Some(picker), Some(ref prof_id)) = (
                                                host.destination_picker.as_ref(),
                                                &current_profile_id,
                                            ) {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(
                                                                s.bk_reopen_browser_button()
                                                                    .as_ref(),
                                                            )
                                                            .small()
                                                            .strong()
                                                            .color(contrast_on(accent)),
                                                        )
                                                        .fill(accent),
                                                    )
                                                    .clicked()
                                                {
                                                    picker.reopen_oauth_browser(prof_id);
                                                }
                                            }
                                            if ui
                                                .add(
                                                    egui::Button::new(s.cancel_button().as_ref())
                                                        .small(),
                                                )
                                                .clicked()
                                            {
                                                cancel_oauth = true;
                                            }
                                        });
                                    });
                            }
                            if cancel_oauth {
                                dialog.remote_oauth_pending = None;
                                dialog.remote_browsing = false;
                                dialog.remote_in_flight = None;
                                if let Some(ref prof_id) = current_profile_id {
                                    dialog.remote_loaded_key =
                                        Some((prof_id.clone(), dialog.remote_path.clone()));
                                }
                            }

                            if let (Some(picker), Some(ref prof_id)) =
                                (host.destination_picker.as_ref(), &current_profile_id)
                            {
                                let key = (prof_id.clone(), dialog.remote_path.clone());
                                let now = ctx.input(|i| i.time);
                                let pass = ctx.cumulative_pass_nr();
                                let poll_due = remote_poll_due(
                                    dialog.remote_in_flight.as_ref(),
                                    &key,
                                    now,
                                    pass,
                                );
                                let auto_load = dialog.remote_loaded_key.as_ref() != Some(&key)
                                    && !path_edit_focused
                                    && !pw_edit_focused
                                    && (!needs_inline_pw
                                        || !dialog.remote_inline_password.is_empty())
                                    && poll_due;
                                if trigger_browse || auto_load {
                                    let secret = (!dialog.remote_inline_password.is_empty())
                                        .then_some(dialog.remote_inline_password.as_str());
                                    match picker.browse_subfolders(
                                        prof_id,
                                        &dialog.remote_path,
                                        secret,
                                    ) {
                                        RemoteBrowseOutcome::Loading => {
                                            dialog.remote_browsing = true;
                                            dialog.remote_browse_error = None;
                                            dialog.remote_oauth_pending = None;
                                            dialog.remote_in_flight = Some(RemoteInFlight {
                                                key,
                                                last_time: now,
                                                last_pass: pass,
                                            });
                                        }
                                        RemoteBrowseOutcome::OAuthPending(msg) => {
                                            dialog.remote_browsing = false;
                                            dialog.remote_auth_required = false;
                                            dialog.remote_browse_error = None;
                                            dialog.remote_oauth_pending = Some(msg);
                                            dialog.remote_in_flight = Some(RemoteInFlight {
                                                key,
                                                last_time: now,
                                                last_pass: pass,
                                            });
                                        }
                                        RemoteBrowseOutcome::Entries(entries) => {
                                            dialog.remote_browsing = false;
                                            dialog.remote_in_flight = None;
                                            dialog.remote_oauth_pending = None;
                                            dialog.remote_entries = entries;
                                            dialog.remote_browse_error = None;
                                            dialog.remote_auth_required = false;
                                            let newly_loaded =
                                                dialog.remote_loaded_key.as_ref() != Some(&key);
                                            dialog.remote_loaded_key = Some(key);
                                            if newly_loaded || trigger_browse {
                                                let path_copy = dialog.remote_path.clone();
                                                let secret_owned = secret.map(str::to_owned);
                                                if let Err(err) = dialog.start_remote_space_probe(
                                                    ctx,
                                                    Arc::clone(picker),
                                                    prof_id,
                                                    &path_copy,
                                                    secret_owned,
                                                ) {
                                                    dialog.remote_space_error = Some(
                                                        s.bk_thread_spawn_failed(&err),
                                                    );
                                                }
                                            }
                                        }
                                        RemoteBrowseOutcome::AuthRequired(msg) => {
                                            dialog.remote_browsing = false;
                                            dialog.remote_in_flight = None;
                                            dialog.remote_oauth_pending = None;
                                            dialog.remote_auth_required = true;
                                            dialog.remote_browse_error = Some(msg);
                                            dialog.remote_loaded_key = Some(key);
                                        }
                                        RemoteBrowseOutcome::Error(msg) => {
                                            dialog.remote_browsing = false;
                                            dialog.remote_in_flight = None;
                                            dialog.remote_oauth_pending = None;
                                            dialog.remote_browse_error = Some(msg);
                                            dialog.remote_loaded_key = Some(key);
                                        }
                                    }
                                }
                                if dialog.remote_browsing || dialog.remote_oauth_pending.is_some() {
                                    ctx.request_repaint_after(Duration::from_millis(66));
                                }
                            } else {
                                dialog.remote_browsing = false;
                                dialog.remote_in_flight = None;
                            }

                            if dialog.remote_browsing {
                                ui.label(
                                    RichText::new(s.connecting_label().as_ref())
                                        .small()
                                        .italics()
                                        .color(accent),
                                );
                            } else if let Some(ref berr) = dialog.remote_browse_error {
                                ui.label(RichText::new(berr).small().color(err_color));
                            }
                            let dir_entries: Vec<_> = dialog
                                .remote_entries
                                .iter()
                                .filter(|e| e.is_dir)
                                .collect();
                            let (current_dir_raw, parent_path) =
                                remote_dir_display_and_parent(&dialog.remote_path);
                            let has_parent = parent_path.is_some();
                            let current_dir_label = if host.streamer_mode && current_dir_raw != "/"
                            {
                                mask_path_for_streamer(
                                    &current_dir_raw,
                                    s.streamer_hidden_label().as_ref(),
                                )
                            } else {
                                current_dir_raw
                            };
                            if !dir_entries.is_empty() || has_parent {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(s.remote_subfolders_label().as_ref())
                                        .small()
                                        .color(muted),
                                );
                                let mut clicked_sub: Option<String> = None;
                                let folder_amber = Color32::from_rgb(232, 184, 74);
                                let guide_col = scale_alpha(muted, 0.35);
                                let hover_bg = scale_alpha(accent, 0.14);
                                let row_h = 22.0_f32;
                                egui::Frame::NONE
                                    .fill(scale_alpha(to_color32(palette.canvas), 0.72))
                                    .stroke(Stroke::new(1.0, scale_alpha(muted, 0.25)))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(egui::Margin::symmetric(6, 5))
                                    .show(ui, |ui| {
                                        ScrollArea::vertical()
                                            .id_salt("backup_remote_subfolders")
                                            .max_height(136.0)
                                            .auto_shrink([false, true])
                                            .show(ui, |ui| {
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                let row_w = ui.available_width().max(120.0);

                                                let (rect, resp) = ui.allocate_exact_size(
                                                    vec2(row_w, row_h),
                                                    if has_parent {
                                                        egui::Sense::click()
                                                    } else {
                                                        egui::Sense::hover()
                                                    },
                                                );
                                                resp.widget_info(|| {
                                                    egui::WidgetInfo::labeled(
                                                        egui::Role::Button,
                                                        has_parent,
                                                        current_dir_label.clone(),
                                                    )
                                                });
                                                if has_parent && resp.hovered() {
                                                    ui.painter().rect_filled(
                                                        rect,
                                                        CornerRadius::same(4),
                                                        hover_bg,
                                                    );
                                                }
                                                let p = ui.painter();
                                                let ic = egui::Rect::from_min_size(
                                                    egui::pos2(
                                                        rect.left() + 8.0,
                                                        rect.center().y - 6.0,
                                                    ),
                                                    vec2(14.0, 12.0),
                                                );
                                                let root_ic_col = if has_parent && resp.hovered() {
                                                    accent
                                                } else {
                                                    folder_amber
                                                };
                                                p.rect_filled(
                                                    egui::Rect::from_min_max(
                                                        ic.min,
                                                        egui::pos2(
                                                            ic.left() + 6.5,
                                                            ic.top() + 3.2,
                                                        ),
                                                    ),
                                                    CornerRadius::same(1),
                                                    root_ic_col,
                                                );
                                                p.rect_filled(
                                                    egui::Rect::from_min_max(
                                                        egui::pos2(ic.left(), ic.top() + 2.5),
                                                        ic.max,
                                                    ),
                                                    CornerRadius::same(2),
                                                    scale_alpha(root_ic_col, 0.88),
                                                );
                                                let text_left = ic.right() + 7.0;
                                                let right_pad = if has_parent { 20.0 } else { 8.0 };
                                                let text_rect = egui::Rect::from_min_max(
                                                    egui::pos2(text_left, rect.top()),
                                                    egui::pos2(
                                                        (rect.right() - right_pad)
                                                            .max(text_left + 20.0),
                                                        rect.bottom(),
                                                    ),
                                                );
                                                let clipped_painter = p.with_clip_rect(text_rect);
                                                clipped_painter.text(
                                                    egui::pos2(text_left, rect.center().y),
                                                    egui::Align2::LEFT_CENTER,
                                                    &current_dir_label,
                                                    egui::FontId::proportional(12.5),
                                                    if has_parent && resp.hovered() {
                                                        accent
                                                    } else {
                                                        primary
                                                    },
                                                );
                                                if has_parent {
                                                    crate::widgets::icon(
                                                        p,
                                                        egui::pos2(
                                                            rect.right() - 12.0,
                                                            rect.center().y,
                                                        ),
                                                        crate::widgets::Icon::Up,
                                                        if resp.hovered() {
                                                            accent
                                                        } else {
                                                            scale_alpha(muted, 0.65)
                                                        },
                                                    );
                                                    if resp.clicked() {
                                                        clicked_sub = parent_path.clone();
                                                    }
                                                }

                                                let total = dir_entries.len();
                                                for (idx, entry) in dir_entries.iter().enumerate()
                                                {
                                                    let lbl = if host.streamer_mode {
                                                        mask_path_for_streamer(
                                                            &entry.name,
                                                            s.streamer_hidden_label().as_ref(),
                                                        )
                                                    } else {
                                                        entry.name.clone()
                                                    };
                                                    let (rect, resp) = ui.allocate_exact_size(
                                                        vec2(row_w, row_h),
                                                        egui::Sense::click(),
                                                    );
                                                    resp.widget_info(|| {
                                                        egui::WidgetInfo::labeled(
                                                            egui::Role::Button,
                                                            true,
                                                            lbl.clone(),
                                                        )
                                                    });
                                                    if resp.hovered() {
                                                        ui.painter().rect_filled(
                                                            rect,
                                                            CornerRadius::same(4),
                                                            hover_bg,
                                                        );
                                                    }
                                                    let p = ui.painter();
                                                    let is_last = idx + 1 == total;
                                                    let tree_x = rect.left() + 10.0;
                                                    let mid_y = rect.center().y;
                                                    p.line_segment(
                                                        [
                                                            egui::pos2(tree_x, rect.top()),
                                                            egui::pos2(
                                                                tree_x,
                                                                if is_last {
                                                                    mid_y
                                                                } else {
                                                                    rect.bottom() + 1.0
                                                                },
                                                            ),
                                                        ],
                                                        Stroke::new(1.0, guide_col),
                                                    );
                                                    p.line_segment(
                                                        [
                                                            egui::pos2(tree_x, mid_y),
                                                            egui::pos2(tree_x + 9.0, mid_y),
                                                        ],
                                                        Stroke::new(1.0, guide_col),
                                                    );
                                                    let ic = egui::Rect::from_min_size(
                                                        egui::pos2(tree_x + 12.0, mid_y - 6.0),
                                                        vec2(14.0, 12.0),
                                                    );
                                                    let icon_col = if resp.hovered() {
                                                        accent
                                                    } else {
                                                        folder_amber
                                                    };
                                                    p.rect_filled(
                                                        egui::Rect::from_min_max(
                                                            ic.min,
                                                            egui::pos2(
                                                                ic.left() + 6.5,
                                                                ic.top() + 3.2,
                                                            ),
                                                        ),
                                                        CornerRadius::same(1),
                                                        icon_col,
                                                    );
                                                    p.rect_filled(
                                                        egui::Rect::from_min_max(
                                                            egui::pos2(ic.left(), ic.top() + 2.5),
                                                            ic.max,
                                                        ),
                                                        CornerRadius::same(2),
                                                        scale_alpha(icon_col, 0.88),
                                                    );
                                                    let text_left = ic.right() + 7.0;
                                                    let text_rect = egui::Rect::from_min_max(
                                                        egui::pos2(text_left, rect.top()),
                                                        egui::pos2(
                                                            (rect.right() - 18.0)
                                                                .max(text_left + 20.0),
                                                            rect.bottom(),
                                                        ),
                                                    );
                                                    let clipped_painter =
                                                        p.with_clip_rect(text_rect);
                                                    clipped_painter.text(
                                                        egui::pos2(text_left, mid_y),
                                                        egui::Align2::LEFT_CENTER,
                                                        &lbl,
                                                        egui::FontId::proportional(12.5),
                                                        if resp.hovered() {
                                                            primary
                                                        } else {
                                                            scale_alpha(primary, 0.92)
                                                        },
                                                    );
                                                    p.text(
                                                        egui::pos2(rect.right() - 8.0, mid_y),
                                                        egui::Align2::RIGHT_CENTER,
                                                        "›",
                                                        egui::FontId::proportional(13.0),
                                                        if resp.hovered() {
                                                            accent
                                                        } else {
                                                            scale_alpha(muted, 0.55)
                                                        },
                                                    );
                                                    if resp.clicked() {
                                                        clicked_sub = Some(entry.full_path.clone());
                                                    }
                                                }
                                            });
                                    });
                                if let Some(next_path) = clicked_sub {
                                    dialog.remote_path = next_path;
                                    dialog.remote_loaded_key = None;
                                    dialog.remote_in_flight = None;
                                }
                            }
                        } else {
                            ui.label(RichText::new(s.dest_folder_label().as_ref()).color(muted));
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width().max(1.0), 28.0),
                                Layout::right_to_left(Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            !authenticating,
                                            egui::Button::new(s.browse_button().as_ref())
                                                .min_size(Vec2::new(86.0, 28.0)),
                                        )
                                        .on_hover_text(s.browse_tooltip().as_ref())
                                        .clicked()
                                    {
                                        if let Some(picker) = pick_folder.as_mut() {
                                            if let Some(dir) = picker() {
                                                dialog.destination_dir =
                                                    dir.to_string_lossy().into_owned();
                                                dialog.auth_error = None;
                                                dialog.connect_error = None;
                                            }
                                        }
                                    }
                                    let edit = ui.add_enabled(
                                        !authenticating,
                                        egui::TextEdit::singleline(&mut dialog.destination_dir)
                                            .desired_width(ui.available_width().max(100.0))
                                            .hint_text(s.dest_folder_hint().as_ref()),
                                    );
                                    if edit.changed() {
                                        dialog.auth_error = None;
                                        dialog.connect_error = None;
                                    }
                                },
                            );

                            if is_unc_dest || dialog.use_credentials || auth_required.is_some() {
                                ui.add_space(4.0);
                                ui.add_enabled(
                                    !authenticating,
                                    egui::Checkbox::new(
                                        &mut dialog.use_credentials,
                                        RichText::new(s.network_creds_checkbox().as_ref())
                                            .small()
                                            .color(primary),
                                    ),
                                );
                            }
                            if show_creds_panel {
                                ui.add_space(4.0);
                                let mut do_connect = false;
                                egui::Frame::NONE
                                    .fill(scale_alpha(accent, 0.06))
                                    .stroke(Stroke::new(1.0, scale_alpha(accent, 0.25)))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(egui::Margin::same(8))
                                    .show(ui, |ui| {
                                        let small_font = egui::TextStyle::Small.resolve(ui.style());
                                        let u_w = ui
                                            .painter()
                                            .layout_no_wrap(
                                                s.username_label().into_owned(),
                                                small_font.clone(),
                                                muted,
                                            )
                                            .size()
                                            .x;
                                        let p_w = ui
                                            .painter()
                                            .layout_no_wrap(
                                                s.password_label().into_owned(),
                                                small_font,
                                                muted,
                                            )
                                            .size()
                                            .x;
                                        let label_w =
                                            (u_w.max(p_w) + 8.0).ceil().clamp(76.0, 150.0);

                                        ui.horizontal(|ui| {
                                            ui.allocate_ui_with_layout(
                                                vec2(label_w, 24.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(
                                                                s.username_label().as_ref(),
                                                            )
                                                            .small()
                                                            .color(muted),
                                                        )
                                                        .selectable(false)
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                            let u_edit = ui.add_enabled(
                                                !authenticating,
                                                egui::TextEdit::singleline(&mut dialog.username)
                                                    .desired_width(ui.available_width().max(80.0))
                                                    .hint_text(r"DOMAIN\user or username"),
                                            );
                                            if u_edit.lost_focus()
                                                && !authenticating
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                            {
                                                do_connect = true;
                                            }
                                        });
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            ui.allocate_ui_with_layout(
                                                vec2(label_w, 24.0),
                                                Layout::left_to_right(Align::Center),
                                                |ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(
                                                                s.password_label().as_ref(),
                                                            )
                                                            .small()
                                                            .color(muted),
                                                        )
                                                        .selectable(false)
                                                        .truncate(),
                                                    );
                                                },
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let conn_label = if authenticating {
                                                        s.connecting_label()
                                                    } else {
                                                        s.connect_button()
                                                    };
                                                    if ui
                                                        .add_enabled(
                                                            !authenticating
                                                                && !dialog
                                                                    .username
                                                                    .trim()
                                                                    .is_empty(),
                                                            egui::Button::new(
                                                                RichText::new(conn_label.as_ref())
                                                                    .small()
                                                                    .strong()
                                                                    .color(contrast_on(accent)),
                                                            )
                                                            .fill(accent)
                                                            .min_size(Vec2::new(76.0, 24.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        do_connect = true;
                                                    }
                                                    let toggle = if dialog.show_password {
                                                        s.hide_password()
                                                    } else {
                                                        s.show_password()
                                                    };
                                                    if ui
                                                        .add_enabled(
                                                            !authenticating,
                                                            egui::Button::new(toggle.as_ref())
                                                                .min_size(Vec2::new(50.0, 24.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        dialog.show_password =
                                                            !dialog.show_password;
                                                    }
                                                    let p_edit = ui.add_enabled(
                                                        !authenticating,
                                                        egui::TextEdit::singleline(
                                                            &mut dialog.password,
                                                        )
                                                        .password(!dialog.show_password)
                                                        .desired_width(
                                                            ui.available_width().max(80.0),
                                                        )
                                                        .hint_text(s.password_label().as_ref()),
                                                    );
                                                    if p_edit.lost_focus()
                                                        && !authenticating
                                                        && ui.input(|i| {
                                                            i.key_pressed(egui::Key::Enter)
                                                        })
                                                    {
                                                        do_connect = true;
                                                    }
                                                },
                                            );
                                        });
                                        if let Some(ref aerr) = dialog.auth_error {
                                            ui.add_space(4.0);
                                            ui.label(RichText::new(aerr).small().color(err_color));
                                        }
                                    });
                                if do_connect && !authenticating && !dialog.username.trim().is_empty()
                                {
                                    let slot: PendingBackupAuthSlot = Arc::new(Mutex::new(None));
                                    let cancel_flag = Arc::new(AtomicBool::new(false));
                                    dialog.auth_cancel = Arc::clone(&cancel_flag);
                                    dialog.pending_auth = Some(Arc::clone(&slot));
                                    dialog.auth_error = None;
                                    dialog.connect_error = None;
                                    let target = req.destination_dir.clone();
                                    let user = dialog.username.trim().to_string();
                                    let mut pass = dialog.password.clone();
                                    let conn = connector.cloned();
                                    let repaint_ctx = ctx.clone();
                                    let spawn = thread::Builder::new()
                                        .name("troy-backup-net-connect".to_string())
                                        .spawn(move || {
                                            let res = if let Some(ref c) = conn {
                                                c(&target, Some(&user), Some(&pass))
                                            } else {
                                                connect_network_folder(
                                                    &target,
                                                    Some(&user),
                                                    Some(&pass),
                                                )
                                            };
                                            pass.clear();
                                            if cancel_flag.load(Ordering::SeqCst) {
                                                if matches!(res, NetworkConnectResult::Ready) {
                                                    rollback_connection(&target);
                                                }
                                                return;
                                            }
                                            *slot.lock().unwrap_or_else(|e| e.into_inner()) =
                                                Some(res);
                                            repaint_ctx.request_repaint();
                                        });
                                    if let Err(err) = spawn {
                                        dialog.pending_auth = None;
                                        let msg = s.bk_thread_spawn_failed(&err.to_string());
                                        dialog.auth_error = Some(msg.clone());
                                        dialog.connect_error = Some(msg);
                                    }
                                }
                            }
                        }

                        ui.add_space(4.0);
                        if let Some(avail) = validation.available_bytes {
                            let avail_str = format_size(avail, size_unit);
                            if validation.has_enough_space {
                                let after = format_size(
                                    avail.saturating_sub(validation.required_bytes),
                                    size_unit,
                                );
                                ui.label(
                                    RichText::new(s.bk_space_ok(&avail_str, &after))
                                        .small()
                                        .color(ok_color),
                                );
                            } else {
                                let deficit = format_size(validation.deficit_bytes, size_unit);
                                ui.label(
                                    RichText::new(s.bk_space_short(
                                        &avail_str,
                                        &total_size,
                                        &deficit,
                                    ))
                                    .small()
                                    .color(
                                        if dialog.is_zip
                                            && dialog.compression != ZipCompressionLevel::None
                                        {
                                            warn_color
                                        } else {
                                            err_color
                                        },
                                    ),
                                );
                            }
                        } else if probe_pending {
                            ui.label(
                                RichText::new(s.bk_space_checking().as_ref())
                                    .small()
                                    .italics()
                                    .color(muted),
                            );
                        } else if dialog.use_saved_connection {
                            if let Some(ref rerr) = dialog.remote_space_error {
                                ui.label(
                                    RichText::new(s.bk_space_remote_error(rerr))
                                        .small()
                                        .color(warn_color),
                                );
                            } else if dialog.remote_free_space == Some(None) {
                                ui.label(
                                    RichText::new(s.bk_space_remote_unknown().as_ref())
                                        .small()
                                        .color(muted),
                                );
                            }
                        } else if auth_required.is_some() {
                            ui.label(
                                RichText::new(s.bk_space_auth_required().as_ref())
                                    .small()
                                    .color(warn_color),
                            );
                        } else if is_unc_dest && dest_is_dir == Some(true) {
                            ui.label(
                                RichText::new(s.bk_space_unc_unknown().as_ref())
                                    .small()
                                    .color(warn_color),
                            );
                        } else if !dialog.destination_dir.trim().is_empty() && !device_path_blocked
                        {
                            if let Some(ref cerr) = dialog.connect_error {
                                ui.label(RichText::new(cerr).small().color(err_color));
                            } else {
                                ui.label(
                                    RichText::new(s.bk_space_unreadable().as_ref())
                                        .small()
                                        .color(err_color),
                                );
                            }
                        }

                        ui.add_space(8.0);
                        ui.label(RichText::new(s.backup_mode_label().as_ref()).color(muted));
                        ui.horizontal(|ui| {
                            if ui
                                .radio(!dialog.is_zip, s.mode_copy_folder().as_ref())
                                .clicked()
                            {
                                dialog.is_zip = false;
                            }
                            ui.add_space(16.0);
                            if ui
                                .radio(dialog.is_zip, s.mode_zip_archive().as_ref())
                                .clicked()
                            {
                                dialog.is_zip = true;
                            }
                        });

                        if dialog.is_zip {
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(s.zip_compression_label().as_ref()).color(muted),
                            );
                            ui.horizontal_wrapped(|ui| {
                                for level in ZipCompressionLevel::ALL {
                                    let selected = dialog.compression == level;
                                    let btn = egui::Button::new(
                                        RichText::new(s.zip_level_label(level).as_ref())
                                            .small()
                                            .color(if selected { primary } else { muted }),
                                    )
                                    .fill(if selected {
                                        scale_alpha(accent, 0.22)
                                    } else {
                                        scale_alpha(muted, 0.08)
                                    })
                                    .stroke(Stroke::new(
                                        1.0,
                                        if selected {
                                            accent
                                        } else {
                                            scale_alpha(muted, 0.25)
                                        },
                                    ));
                                    if ui.add(btn).clicked() {
                                        dialog.compression = level;
                                    }
                                }
                            });
                        }

                        ui.add_space(8.0);
                        if dialog.is_zip {
                            ui.label(
                                RichText::new(s.archive_filename_label().as_ref()).color(muted),
                            );
                            ui.add_sized(
                                [ui.available_width(), 28.0],
                                egui::TextEdit::singleline(&mut dialog.archive_name)
                                    .hint_text("backup.zip"),
                            );
                        } else {
                            ui.label(
                                RichText::new(s.subfolder_name_label().as_ref()).color(muted),
                            );
                            ui.add_sized(
                                [ui.available_width(), 28.0],
                                egui::TextEdit::singleline(&mut dialog.folder_name)
                                    .hint_text("TroyBackup_folder"),
                            );
                        }

                        let show_target_line = (!dialog.use_saved_connection
                            && !dialog.destination_dir.trim().is_empty())
                            || (dialog.use_saved_connection && selected_profile.is_some());
                        if show_target_line {
                            let target_raw = validation.resolved_target_path.to_string_lossy();
                            let shown_target = if host.streamer_mode {
                                mask_path_for_streamer(
                                    &target_raw,
                                    s.streamer_hidden_label().as_ref(),
                                )
                            } else {
                                target_raw.into_owned()
                            };
                            ui.label(
                                RichText::new(s.bk_target_label(&shown_target))
                                    .small()
                                    .color(muted),
                            );
                        }

                        ui.add_space(8.0);
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 24.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                if dialog.delete_originals_after {
                                    let job = red_sheen_text_job(
                                        ctx,
                                        ui,
                                        s.delete_originals_checkbox().as_ref(),
                                        err_color,
                                    );
                                    ui.checkbox(&mut dialog.delete_originals_after, job);
                                } else {
                                    ui.checkbox(
                                        &mut dialog.delete_originals_after,
                                        RichText::new(s.delete_originals_checkbox().as_ref())
                                            .color(primary),
                                    );
                                }
                            },
                        );
                        if dialog.delete_originals_after {
                            dialog.read_back_verify = true;
                            ui.label(
                                RichText::new(s.delete_originals_note().as_ref())
                                    .small()
                                    .color(err_color),
                            );
                        }

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if dialog.delete_originals_after {
                                let mut locked_verify = true;
                                ui.add_enabled(
                                    false,
                                    egui::Checkbox::new(
                                        &mut locked_verify,
                                        RichText::new(s.bk_read_back_verify_checkbox().as_ref())
                                            .small()
                                            .color(primary),
                                    ),
                                )
                                .on_disabled_hover_text(
                                    s.bk_read_back_verify_locked_note().as_ref(),
                                );
                            } else {
                                ui.checkbox(
                                    &mut dialog.read_back_verify,
                                    RichText::new(s.bk_read_back_verify_checkbox().as_ref())
                                        .small()
                                        .color(primary),
                                );
                            }

                            let mut keep_enabled = dialog.keep_generations.is_some();
                            if ui
                                .checkbox(
                                    &mut keep_enabled,
                                    RichText::new(s.bk_keep_generations_checkbox().as_ref())
                                        .small()
                                        .color(primary),
                                )
                                .changed()
                            {
                                dialog.keep_generations = if keep_enabled { Some(3) } else { None };
                            }
                            if let Some(ref mut count) = dialog.keep_generations {
                                let gen_lbl = ui.label(
                                    RichText::new(s.bk_keep_generations_count_label().as_ref())
                                        .small()
                                        .color(muted),
                                );
                                ui.add(egui::DragValue::new(count).range(1..=99).speed(0.1))
                                    .labelled_by(gen_lbl.id);
                            }
                        });

                        ui.checkbox(
                            &mut dialog.hydrate_cloud_placeholders,
                            RichText::new(s.bk_hydrate_placeholders_checkbox().as_ref())
                                .small()
                                .color(primary),
                        );
                        if dialog.hydrate_cloud_placeholders {
                            ui.label(
                                RichText::new(s.bk_hydrate_placeholders_warning().as_ref())
                                    .small()
                                    .color(warn_color),
                            );
                        }

                        if !collisions.is_empty() {
                            ui.add_space(6.0);
                            egui::Frame::NONE
                                .fill(scale_alpha(warn_color, 0.10))
                                .stroke(Stroke::new(1.0, scale_alpha(warn_color, 0.45)))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(
                                            s.bk_name_collisions_heading(collisions.len()),
                                        )
                                        .small()
                                        .strong()
                                        .color(warn_color),
                                    );
                                    ui.add_space(4.0);
                                    ScrollArea::vertical()
                                        .id_salt("backup_name_collisions_scroll")
                                        .max_height(88.0)
                                        .auto_shrink([false, true])
                                        .show(ui, |ui| {
                                            egui::Grid::new("backup_name_collisions_grid")
                                                .num_columns(2)
                                                .spacing([10.0, 2.0])
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(
                                                            s.bk_collision_source_col().as_ref(),
                                                        )
                                                        .small()
                                                        .strong()
                                                        .color(muted),
                                                    );
                                                    ui.label(
                                                        RichText::new(
                                                            s.bk_collision_stored_col().as_ref(),
                                                        )
                                                        .small()
                                                        .strong()
                                                        .color(muted),
                                                    );
                                                    ui.end_row();
                                                    for group in collisions.iter() {
                                                        for (src_path, stored_name) in
                                                            &group.entries
                                                        {
                                                            let raw_src =
                                                                src_path.to_string_lossy();
                                                            let shown_src = if host.streamer_mode {
                                                                mask_path_for_streamer(
                                                                    &raw_src,
                                                                    s.streamer_hidden_label()
                                                                        .as_ref(),
                                                                )
                                                            } else {
                                                                middle_truncate_keep_filename(
                                                                    &raw_src, 38,
                                                                )
                                                            };
                                                            ui.label(
                                                                RichText::new(shown_src)
                                                                    .small()
                                                                    .color(muted),
                                                            );
                                                            ui.label(
                                                                RichText::new(stored_name)
                                                                    .small()
                                                                    .monospace()
                                                                    .color(primary),
                                                            );
                                                            ui.end_row();
                                                        }
                                                    }
                                                });
                                        });
                                });
                        }

                        ui.add_space(6.0);
                        if let Some(err) = &validation.error {
                            ui.label(RichText::new(s.error_banner(err)).small().color(err_color));
                        } else if let Some(warn) = &validation.warning {
                            ui.label(
                                RichText::new(s.bk_warning_banner(warn))
                                    .small()
                                    .color(warn_color),
                            );
                        }
                    });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(s.cancel_button().as_ref()).clicked() {
                        outcome = BackupDialogOutcome::Cancelled;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_continue =
                            validation.error.is_none() && !probe_pending && !authenticating;
                        if ui
                            .add_enabled(
                                can_continue,
                                egui::Button::new(
                                    RichText::new(s.continue_button().as_ref()).strong(),
                                )
                                .min_size(Vec2::new(110.0, 30.0)),
                            )
                            .clicked()
                        {
                            dialog.confirming = true;
                        }
                    });
                });
            } else {
                ScrollArea::vertical()
                    .id_salt("backup_confirm_body_scroll")
                    .max_height(body_max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label(RichText::new(s.review_confirm_heading().as_ref()).strong());
                        ui.add_space(8.0);
                        egui::Frame::NONE
                            .fill(scale_alpha(accent, 0.08))
                            .stroke(Stroke::new(1.0, scale_alpha(accent, 0.3)))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(egui::Margin::same(12))
                            .show(ui, |ui| {
                                let mode_desc = match req.mode {
                                    BackupMode::Copy => s.mode_copy_folder().into_owned(),
                                    BackupMode::Zip(lvl) => {
                                        format!(
                                            "{} — {}",
                                            s.mode_zip_archive(),
                                            s.zip_level_label(lvl)
                                        )
                                    }
                                };
                                let dest_raw = validation.resolved_target_path.to_string_lossy();
                                let shown_dest = if host.streamer_mode {
                                    mask_path_for_streamer(
                                        &dest_raw,
                                        s.streamer_hidden_label().as_ref(),
                                    )
                                } else {
                                    dest_raw.into_owned()
                                };
                                ui.label(s.bk_confirm_items(req.sources.len(), &total_size));
                                ui.label(s.bk_confirm_mode(&mode_desc));
                                ui.label(s.bk_confirm_destination(&shown_dest));
                                if let Some(avail) = validation.available_bytes {
                                    let avail_str = format_size(avail, size_unit);
                                    ui.label(s.bk_confirm_free_space(&avail_str));
                                }
                            });

                        ui.add_space(8.0);
                        if req.delete_originals_after {
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width(), 24.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    let job = red_sheen_text_job(
                                        ctx,
                                        ui,
                                        s.confirm_move_warning().as_ref(),
                                        err_color,
                                    );
                                    ui.label(job);
                                },
                            );
                            ui.label(
                                RichText::new(s.delete_originals_note().as_ref())
                                    .small()
                                    .color(muted),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(s.bk_confirm_delete_list_heading(req.sources.len()))
                                    .small()
                                    .strong()
                                    .color(err_color),
                            );
                            egui::Frame::NONE
                                .fill(scale_alpha(err_color, 0.08))
                                .stroke(Stroke::new(1.0, scale_alpha(err_color, 0.35)))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ScrollArea::vertical()
                                        .id_salt("backup_confirm_delete_paths")
                                        .max_height(110.0)
                                        .auto_shrink([false, true])
                                        .show(ui, |ui| {
                                            for src in &req.sources {
                                                let raw = src.path.to_string_lossy();
                                                let shown = if host.streamer_mode {
                                                    mask_path_for_streamer(
                                                        &raw,
                                                        s.streamer_hidden_label().as_ref(),
                                                    )
                                                } else {
                                                    raw.into_owned()
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(shown)
                                                            .small()
                                                            .monospace()
                                                            .color(primary),
                                                    )
                                                    .selectable(true),
                                                );
                                            }
                                        });
                                });
                        } else {
                            ui.label(
                                RichText::new(s.bk_confirm_async_note().as_ref())
                                    .small()
                                    .color(muted),
                            );
                        }
                        if let Some(err) = &validation.error {
                            ui.add_space(4.0);
                            ui.label(RichText::new(s.error_banner(err)).small().color(err_color));
                        } else if let Some(warn) = &validation.warning {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(s.bk_warning_banner(warn))
                                    .small()
                                    .color(warn_color),
                            );
                        }
                    });

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(s.back_step_button().as_ref()).clicked() {
                        dialog.confirming = false;
                    }
                    if ui.button(s.cancel_button().as_ref()).clicked() {
                        outcome = BackupDialogOutcome::Cancelled;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let start_label = if req.delete_originals_after {
                            s.confirm_and_move_button()
                        } else {
                            s.confirm_and_start_button()
                        };
                        let start_bg = if req.delete_originals_after {
                            err_color
                        } else {
                            accent
                        };
                        let start_text_color = contrast_on(start_bg);
                        let start_btn = egui::Button::new(
                            RichText::new(start_label.as_ref())
                                .strong()
                                .color(start_text_color),
                        )
                        .fill(start_bg)
                        .min_size(Vec2::new(136.0, 32.0));
                        let can_confirm =
                            validation.error.is_none() && !probe_pending && !authenticating;
                        if ui.add_enabled(can_confirm, start_btn).clicked() {
                            if dialog.use_saved_connection {
                                if let Some(ref prof) = selected_profile {
                                    let secret = (!dialog.remote_inline_password.is_empty())
                                        .then(|| std::mem::take(&mut dialog.remote_inline_password));
                                    outcome = BackupDialogOutcome::ConfirmedRemote {
                                        request: req.clone(),
                                        destination: RemoteDestinationSelection {
                                            profile_id: prof.id.clone(),
                                            profile_name: prof.name.clone(),
                                            protocol: prof.protocol.clone(),
                                            remote_path: dialog.remote_path.clone(),
                                            inline_secret: secret,
                                        },
                                    };
                                }
                            } else {
                                outcome = BackupDialogOutcome::Confirmed(req);
                            }
                        }
                    });
                });
            }
        });

    if esc_pressed && !esc_owned_by_popup && matches!(outcome, BackupDialogOutcome::KeepOpen) {
        if confirming_at_start {
            dialog.confirming = false;
        } else {
            outcome = BackupDialogOutcome::Cancelled;
        }
    }

    if !is_open || matches!(outcome, BackupDialogOutcome::Cancelled) {
        dialog.cancel_background();
        dialog.password.clear();
        dialog.remote_inline_password.clear();
        return BackupDialogOutcome::Cancelled;
    }
    if matches!(
        outcome,
        BackupDialogOutcome::Confirmed(_) | BackupDialogOutcome::ConfirmedRemote { .. }
    ) {
        dialog.password.clear();
        dialog.remote_inline_password.clear();
    }
    outcome
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskQueueAction {
    Pause(u64),
    Resume(u64),
    Retry(u64),
    SkipFile(u64),
    Cancel(u64),
    RequestCancelAll,
    Dismiss(u64),
    DismissCompleted,
    RestoreFromTask(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelAllConfirmOutcome {
    KeepOpen,
    ContinueTasks,
    ConfirmCancelAll,
}

pub fn show_cancel_all_confirm_dialog(
    ctx: &Context,
    active_count: usize,
    palette: &ThemePalette,
) -> CancelAllConfirmOutcome {
    show_cancel_all_confirm_dialog_with_strings(ctx, active_count, palette, &DefaultEnglishStrings)
}

pub fn show_cancel_all_confirm_dialog_with_strings(
    ctx: &Context,
    active_count: usize,
    palette: &ThemePalette,
    strings: &dyn TroyStrings,
) -> CancelAllConfirmOutcome {
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return CancelAllConfirmOutcome::ContinueTasks;
    }

    let mut outcome = CancelAllConfirmOutcome::KeepOpen;
    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let err_color = to_color32(palette.critical);

    let vp = ctx.input(|i| i.viewport_rect());
    let max_w = 440.0_f32.min((vp.width() - 24.0).max(280.0));
    let max_h = (vp.height() - 24.0).max(180.0);

    Window::new(strings.cancel_all_tasks_title().as_ref())
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .default_size([max_w, 200.0_f32.min(max_h)])
        .max_width(max_w)
        .max_height(max_h)
        .frame(
            egui::Frame::NONE
                .fill(to_color32(palette.surface))
                .stroke(Stroke::new(1.0, err_color))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            ScrollArea::vertical()
                .id_salt("cancel_all_body_scroll")
                .max_height((max_h - 104.0).max(60.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(strings.cancel_all_tasks_prompt(active_count))
                            .strong()
                            .color(primary),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(strings.cancel_all_tasks_body().as_ref())
                            .small()
                            .color(muted),
                    );
                });
            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(strings.continue_tasks_button().as_ref())
                            .min_size(Vec2::new(104.0, 32.0)),
                    )
                    .clicked()
                {
                    outcome = CancelAllConfirmOutcome::ContinueTasks;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let cancel_btn = egui::Button::new(
                        RichText::new(strings.cancel_all_button().as_ref())
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(err_color)
                    .min_size(Vec2::new(124.0, 32.0));
                    if ui.add(cancel_btn).clicked() {
                        outcome = CancelAllConfirmOutcome::ConfirmCancelAll;
                    }
                });
            });
        });

    outcome
}

#[must_use]
fn format_progress_size(bytes: u64, unit: SizeUnit) -> String {
    let base = unit.base();
    let suffixes = unit.suffixes();
    if (bytes as f64) < base {
        return format!("{bytes} {}", suffixes[0]);
    }
    let mut value = bytes as f64;
    let mut idx = 0usize;
    while value >= base && idx < suffixes.len() - 1 {
        value /= base;
        idx += 1;
    }
    if idx >= 3 {
        format!("{value:.2} {}", suffixes[idx])
    } else if idx == 2 {
        format!("{value:.1} {}", suffixes[idx])
    } else if value < 10.0 {
        format!("{value:.2} {}", suffixes[idx])
    } else {
        format!("{value:.1} {}", suffixes[idx])
    }
}

#[must_use]
pub fn format_eta(eta_secs: Option<f64>) -> String {
    let Some(secs) = eta_secs else {
        return "calculating…".to_string();
    };
    if !secs.is_finite() || secs < 0.0 {
        return "calculating…".to_string();
    }
    let total = secs.round() as u64;
    if total == 0 {
        return "done".to_string();
    }
    if total < 60 {
        return format!("~{total}s");
    }
    let mins = total / 60;
    let rem_s = total % 60;
    if mins < 60 {
        return format!("~{mins}m {rem_s:02}s");
    }
    let hrs = mins / 60;
    let rem_m = mins % 60;
    format!("~{hrs}h {rem_m:02}m")
}

pub fn show_task_queue_overlay(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    _expanded: &mut bool,
) -> Vec<TaskQueueAction> {
    let mut dummy_pos = None;
    let mut dummy_changed = false;
    show_task_queue_overlay_positioned(
        ctx,
        snapshot,
        size_unit,
        palette,
        &mut dummy_pos,
        &mut dummy_changed,
    )
}

pub fn show_task_queue_overlay_positioned(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    saved_pos: &mut Option<[f32; 2]>,
    pos_changed: &mut bool,
) -> Vec<TaskQueueAction> {
    show_task_queue_overlay_positioned_with_strings(
        ctx,
        snapshot,
        size_unit,
        palette,
        saved_pos,
        pos_changed,
        &DefaultEnglishStrings,
    )
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TaskOverlayContext<'a> {
    pub streamer_mode: bool,
    pub skipped_items: Option<&'a HashMap<u64, Vec<SkippedItemRecord>>>,
    pub hide_pause: bool,
    pub hide_restore: bool,
}

fn srgb_channel_linear(c: u8) -> f32 {
    let v = f32::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(c: Color32) -> f32 {
    0.2126 * srgb_channel_linear(c.r())
        + 0.7152 * srgb_channel_linear(c.g())
        + 0.0722 * srgb_channel_linear(c.b())
}

fn contrast_on(bg: Color32) -> Color32 {
    let dark = Color32::from_rgb(16, 18, 22);
    let bg_l = relative_luminance(bg);
    let white_ratio = (1.0 + 0.05) / (bg_l + 0.05);
    let dark_l = relative_luminance(dark);
    let dark_ratio = (bg_l + 0.05) / (dark_l + 0.05);
    if white_ratio >= dark_ratio {
        Color32::WHITE
    } else {
        dark
    }
}

fn middle_truncate_keep_filename(raw: &str, max_chars: usize) -> String {
    let total = raw.chars().count();
    if total <= max_chars || max_chars < 6 {
        return raw.to_string();
    }
    let sep_pos = raw.rfind(['/', '\\']);
    let Some(pos) = sep_pos else {
        let keep = max_chars.saturating_sub(1);
        let tail: String = raw
            .chars()
            .skip(total.saturating_sub(keep))
            .collect();
        return format!("…{tail}");
    };
    let sep = &raw[pos..=pos];
    let dir_part = &raw[..pos];
    let file_part = &raw[pos + 1..];
    let file_len = file_part.chars().count();
    let needed_for_file = file_len + 2;
    if needed_for_file >= max_chars {
        let keep = max_chars.saturating_sub(1);
        let tail: String = file_part
            .chars()
            .skip(file_len.saturating_sub(keep))
            .collect();
        return format!("…{tail}");
    }
    let budget = max_chars.saturating_sub(needed_for_file);
    let prefix: String = dir_part.chars().take(budget).collect();
    format!("{prefix}…{sep}{file_part}")
}

fn mask_task_title_for_streamer(title: &str, hidden_token: &str) -> String {
    if let Some((left, right)) = title.split_once(" -> ") {
        format!("{left} -> {}", mask_path_for_streamer(right, hidden_token))
    } else {
        title.to_string()
    }
}

fn mask_current_file_for_streamer(raw: &str, hidden_token: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    if let Some((prefix, rhs)) = raw.split_once(": ") {
        let masked_rhs = if rhs.contains(['/', '\\', ':']) {
            mask_path_for_streamer(rhs, hidden_token)
        } else {
            hidden_token.to_string()
        };
        return format!("{prefix}: {masked_rhs}");
    }
    if raw.contains(['/', '\\']) || (raw.len() >= 2 && raw.as_bytes().get(1) == Some(&b':')) {
        return mask_path_for_streamer(raw, hidden_token);
    }
    raw.to_string()
}

fn format_rich_error_summary(rich: &RichError, streamer_mode: bool) -> String {
    let safe = rich.redacted(streamer_mode);
    if !safe.technical_detail.is_empty() {
        format!("{:?}: {}", safe.code, safe.technical_detail)
    } else if !safe.summary_i18n_key.is_empty() {
        format!("{:?} ({})", safe.code, safe.summary_i18n_key)
    } else {
        format!("{:?}", safe.code)
    }
}

fn is_backup_task_kind(kind: &TaskKindSummary) -> bool {
    matches!(
        kind,
        TaskKindSummary::BackupCopy { .. } | TaskKindSummary::BackupZip { .. }
    )
}

pub fn show_task_queue_overlay_positioned_with_strings(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    saved_pos: &mut Option<[f32; 2]>,
    pos_changed: &mut bool,
    strings: &dyn TroyStrings,
) -> Vec<TaskQueueAction> {
    show_task_queue_overlay_with_context(
        ctx,
        snapshot,
        size_unit,
        palette,
        saved_pos,
        pos_changed,
        strings,
        &TaskOverlayContext::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn show_task_queue_overlay_with_context(
    ctx: &Context,
    snapshot: &TaskQueueSnapshot,
    size_unit: SizeUnit,
    palette: &ThemePalette,
    saved_pos: &mut Option<[f32; 2]>,
    pos_changed: &mut bool,
    strings: &dyn TroyStrings,
    overlay_ctx: &TaskOverlayContext<'_>,
) -> Vec<TaskQueueAction> {
    let mut actions = Vec::new();
    if !snapshot.has_any() {
        return actions;
    }

    let primary = to_color32(palette.text_primary);
    let muted = to_color32(palette.text_secondary);
    let accent = to_color32(palette.accent_primary);
    let warn = to_color32(palette.warning);
    let err_col = to_color32(palette.critical);
    let ok_col = Color32::from_rgb(52, 199, 89);
    let streamer_mode = overlay_ctx.streamer_mode;
    let hidden_token = strings.streamer_hidden_label();
    let now_time = ctx.input(|i| i.time);

    let panel_width = 480.0;
    let vp = ctx.input(|i| i.viewport_rect());
    let est_h = (110.0 + (snapshot.tasks.len().min(3) as f32) * 116.0)
        .min((vp.height() - 96.0).max(160.0));
    let default_pos = egui::Pos2::new(
        (vp.right() - (panel_width + 24.0) - 16.0).max(vp.left() + 12.0),
        (vp.bottom() - est_h - 76.0).max(vp.top() + 12.0),
    );

    let is_on_screen = |p: [f32; 2]| {
        p[0].is_finite()
            && p[1].is_finite()
            && p[0] >= vp.left() - 20.0
            && p[1] >= vp.top()
            && p[0] + 160.0 <= vp.right()
            && p[1] + 80.0 <= vp.bottom()
    };

    let mut reset_to_default = false;
    let initial_pos = match *saved_pos {
        Some(p) if is_on_screen(p) => egui::Pos2::new(p[0], p[1]),
        Some(_) => {
            *saved_pos = None;
            *pos_changed = true;
            reset_to_default = true;
            default_pos
        }
        None => default_pos,
    };

    let mut area = egui::Area::new(egui::Id::NULL.with("troy_task_queue_overlay"))
        .order(egui::Order::Middle)
        .movable(true)
        .constrain(true)
        .default_pos(initial_pos);
    if reset_to_default {
        area = area.current_pos(default_pos);
    }

    let area_resp = area.show(ctx, |ui| {
        egui::Frame::NONE
            .fill(to_color32(palette.surface))
            .stroke(Stroke::new(1.2, to_color32(palette.specular_rim)))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(panel_width);
                ui.set_max_width(panel_width);

                let agg = &snapshot.aggregate;
                ui.horizontal(|ui| {
                    let status_text = if agg.errored_count > 0 {
                        strings.tasks_attention_header(agg.errored_count)
                    } else if agg.active_count > 0 || agg.queued_count > 0 {
                        strings.tasks_active_header(agg.active_count, agg.queued_count)
                    } else {
                        strings.tasks_completed_header(snapshot.tasks.len())
                    };
                    ui.label(
                        RichText::new(status_text)
                            .strong()
                            .color(if agg.errored_count > 0 {
                                err_col
                            } else {
                                primary
                            }),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let has_active = snapshot
                            .tasks
                            .iter()
                            .any(|t| t.status.is_active_or_queued());
                        if has_active
                            && ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(strings.cancel_all_button().as_ref())
                                            .small()
                                            .color(err_col),
                                    )
                                    .fill(scale_alpha(err_col, 0.14)),
                                )
                                .clicked()
                        {
                            actions.push(TaskQueueAction::RequestCancelAll);
                        }
                        let all_completed_ok = !has_active
                            && agg.errored_count == 0
                            && !snapshot.tasks.is_empty()
                            && snapshot
                                .tasks
                                .iter()
                                .all(|t| matches!(t.status, TaskStatus::Completed));
                        if all_completed_ok {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(strings.done_close_button().as_ref())
                                            .small()
                                            .strong()
                                            .color(ok_col),
                                    )
                                    .fill(scale_alpha(ok_col, 0.18))
                                    .stroke(Stroke::new(1.0, scale_alpha(ok_col, 0.7))),
                                )
                                .clicked()
                            {
                                actions.push(TaskQueueAction::DismissCompleted);
                            }
                        } else if snapshot.tasks.iter().any(|t| t.status.is_terminal())
                            && ui
                                .small_button(strings.clear_done_button().as_ref())
                                .clicked()
                        {
                            actions.push(TaskQueueAction::DismissCompleted);
                        }
                    });
                });

                if agg.total_bytes > 0 {
                    let agg_pct = agg.overall_fraction() * 100.0;
                    let speed_str = if agg.speed_bytes_per_sec.is_finite()
                        && agg.speed_bytes_per_sec > 1.0
                    {
                        format!(
                            "  ·  {}/s",
                            format_size(agg.speed_bytes_per_sec as u64, size_unit)
                        )
                    } else {
                        String::new()
                    };
                    let done_s = format_progress_size(agg.completed_bytes, size_unit);
                    let tot_s = format_progress_size(agg.total_bytes, size_unit);
                    let eta_s = format_eta(agg.eta_secs);
                    ui.add(
                        egui::Label::new(
                            RichText::new(strings.bk_task_total_summary(
                                &done_s, &tot_s, agg_pct, &speed_str, &eta_s,
                            ))
                            .small()
                            .color(muted),
                        )
                        .truncate(),
                    );
                    paint_dual_progress_bar(
                        ui,
                        panel_width,
                        10.0,
                        agg.overall_fraction(),
                        0.0,
                        accent,
                        palette,
                        false,
                    );
                }

                ui.add_space(6.0);
                ui.separator();

                let card_inner_w = panel_width - 16.0;
                let mut render_tasks = |ui: &mut Ui| {
                    for task in &snapshot.tasks {
                        ui.add_space(4.0);
                        let card_stroke = match &task.status {
                            TaskStatus::PausedWithError(_) | TaskStatus::Failed(_) => {
                                Stroke::new(1.2, err_col)
                            }
                            TaskStatus::Reconnecting { .. }
                            | TaskStatus::CompletedWithSkipped { .. } => Stroke::new(1.2, warn),
                            TaskStatus::Completed => Stroke::new(1.0, scale_alpha(ok_col, 0.55)),
                            TaskStatus::Cancelled => Stroke::new(1.0, scale_alpha(muted, 0.45)),
                            _ => Stroke::new(1.0, scale_alpha(muted, 0.2)),
                        };
                        egui::Frame::NONE
                            .fill(scale_alpha(to_color32(palette.canvas), 0.55))
                            .stroke(card_stroke)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                ui.set_min_width(card_inner_w);
                                ui.set_max_width(card_inner_w);
                                ui.allocate_ui_with_layout(
                                    vec2(card_inner_w, 22.0),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        let is_completed_clean =
                                            matches!(task.status, TaskStatus::Completed);
                                        let is_completed_skipped = matches!(
                                            task.status,
                                            TaskStatus::CompletedWithSkipped { .. }
                                        );
                                        let can_restore = !overlay_ctx.hide_restore
                                            && (is_completed_clean || is_completed_skipped)
                                            && is_backup_task_kind(&task.kind);
                                        if task.status.is_terminal() {
                                            if !is_completed_clean
                                                && ui.small_button("×").clicked()
                                            {
                                                actions.push(TaskQueueAction::Dismiss(task.id));
                                            }
                                            if can_restore
                                                && ui
                                                    .small_button(
                                                        strings.bk_task_restore_button().as_ref(),
                                                    )
                                                    .clicked()
                                            {
                                                actions.push(TaskQueueAction::RestoreFromTask(
                                                    task.id,
                                                ));
                                            }
                                        } else {
                                            if ui
                                                .small_button(strings.cancel_button().as_ref())
                                                .clicked()
                                            {
                                                actions.push(TaskQueueAction::Cancel(task.id));
                                            }
                                            if !overlay_ctx.hide_pause {
                                                match &task.status {
                                                    TaskStatus::Running | TaskStatus::Preparing
                                                        if ui
                                                            .small_button(
                                                                strings
                                                                    .bk_task_pause_button()
                                                                    .as_ref(),
                                                            )
                                                            .clicked() =>
                                                    {
                                                        actions.push(TaskQueueAction::Pause(
                                                            task.id,
                                                        ));
                                                    }
                                                    TaskStatus::Paused
                                                        if ui
                                                            .small_button(
                                                                strings
                                                                    .bk_task_resume_button()
                                                                    .as_ref(),
                                                            )
                                                            .clicked() =>
                                                    {
                                                        actions.push(TaskQueueAction::Resume(
                                                            task.id,
                                                        ));
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }
                                        let title_w = ui.available_width().max(80.0);
                                        ui.allocate_ui_with_layout(
                                            vec2(title_w, 20.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.set_max_width(title_w);
                                                match &task.status {
                                                    TaskStatus::Completed => {
                                                        ui.label(
                                                            RichText::new(
                                                                strings.task_done_badge().as_ref(),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(ok_col),
                                                        );
                                                    }
                                                    TaskStatus::CompletedWithSkipped { skipped } => {
                                                        ui.label(
                                                            RichText::new(
                                                                strings.bk_task_done_skipped_badge(
                                                                    *skipped,
                                                                ),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(warn),
                                                        );
                                                    }
                                                    TaskStatus::Failed(_) => {
                                                        ui.label(
                                                            RichText::new(
                                                                strings
                                                                    .bk_task_failed_badge()
                                                                    .as_ref(),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(err_col),
                                                        );
                                                    }
                                                    TaskStatus::Cancelled => {
                                                        ui.label(
                                                            RichText::new(
                                                                strings
                                                                    .bk_task_cancelled_badge()
                                                                    .as_ref(),
                                                            )
                                                            .strong()
                                                            .small()
                                                            .color(muted),
                                                        );
                                                    }
                                                    _ => {}
                                                }
                                                let shown_title = if streamer_mode {
                                                    mask_task_title_for_streamer(
                                                        &task.title,
                                                        hidden_token.as_ref(),
                                                    )
                                                } else {
                                                    task.title.clone()
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(shown_title)
                                                            .strong()
                                                            .small()
                                                            .color(primary),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );
                                    },
                                );

                                let shown_current_file = if streamer_mode {
                                    mask_current_file_for_streamer(
                                        &task.current_file_name,
                                        hidden_token.as_ref(),
                                    )
                                } else {
                                    task.current_file_name.clone()
                                };
                                if !shown_current_file.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(middle_truncate_keep_filename(
                                                &shown_current_file,
                                                64,
                                            ))
                                            .small()
                                            .color(muted),
                                        )
                                        .truncate(),
                                    );
                                }

                                let bar_color = match &task.status {
                                    TaskStatus::Completed => ok_col,
                                    TaskStatus::Cancelled => muted,
                                    TaskStatus::CompletedWithSkipped { .. }
                                    | TaskStatus::Paused
                                    | TaskStatus::Reconnecting { .. } => warn,
                                    TaskStatus::PausedWithError(_) | TaskStatus::Failed(_) => {
                                        err_col
                                    }
                                    _ => accent,
                                };
                                if task.ram_batch_active
                                    && matches!(task.status, TaskStatus::Running)
                                {
                                    paint_dual_progress_bar(
                                        ui,
                                        card_inner_w,
                                        16.0,
                                        task.buffered_fraction(),
                                        task.overall_fraction(),
                                        bar_color,
                                        palette,
                                        true,
                                    );
                                } else {
                                    paint_dual_progress_bar(
                                        ui,
                                        card_inner_w,
                                        16.0,
                                        task.overall_fraction(),
                                        if matches!(task.status, TaskStatus::Running) {
                                            task.current_file_fraction()
                                        } else {
                                            0.0
                                        },
                                        bar_color,
                                        palette,
                                        false,
                                    );
                                }

                                let file_part = if task.ram_batch_active
                                    && matches!(task.status, TaskStatus::Running)
                                {
                                    let buf_s = format_progress_size(
                                        task.buffered_bytes.max(task.completed_bytes),
                                        size_unit,
                                    );
                                    strings.bk_task_ram_read_prefix(&buf_s)
                                } else if task.current_file_total > 0
                                    && matches!(task.status, TaskStatus::Running)
                                {
                                    let done_s =
                                        format_progress_size(task.current_file_bytes, size_unit);
                                    let tot_s =
                                        format_progress_size(task.current_file_total, size_unit);
                                    strings.bk_task_file_progress_prefix(&done_s, &tot_s)
                                } else {
                                    String::new()
                                };
                                let pct_part = if matches!(task.status, TaskStatus::Running)
                                    && task.total_bytes > 0
                                {
                                    format!(" ({:.1}%)", task.overall_fraction() * 100.0)
                                } else {
                                    String::new()
                                };
                                let speed_part = if task.speed_bytes_per_sec.is_finite()
                                    && task.speed_bytes_per_sec > 1.0
                                {
                                    format!(
                                        "  ·  {}/s  ·  ETA: {}",
                                        format_size(task.speed_bytes_per_sec as u64, size_unit),
                                        format_eta(task.eta_secs)
                                    )
                                } else if matches!(task.status, TaskStatus::Queued) {
                                    format!("  ·  {}", strings.bk_task_queued_label())
                                } else {
                                    String::new()
                                };
                                let overall_label = if task.ram_batch_active
                                    && matches!(task.status, TaskStatus::Running)
                                {
                                    strings.bk_task_written_label()
                                } else {
                                    strings.bk_task_overall_label()
                                };
                                let files_suffix = strings
                                    .bk_task_files_suffix(task.completed_files, task.total_files);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(
                                            "{file_part}{overall_label}: {} / {}{pct_part} {files_suffix}{speed_part}",
                                            format_progress_size(task.completed_bytes, size_unit),
                                            format_progress_size(task.total_bytes, size_unit),
                                        ))
                                        .small()
                                        .monospace()
                                        .color(muted),
                                    )
                                    .truncate(),
                                );

                                if let TaskStatus::Reconnecting {
                                    attempt,
                                    max_attempts,
                                    reason,
                                } = &task.status
                                {
                                    let timer_id = egui::Id::NULL
                                        .with(("troy_reconn_start", task.id, *attempt));
                                    let started = ui.data_mut(|d| {
                                        *d.get_temp_mut_or_insert_with(timer_id, || now_time)
                                    });
                                    let elapsed_secs =
                                        (now_time - started).max(0.0).floor() as u64;
                                    ctx.request_repaint_after(Duration::from_millis(250));
                                    ui.add_space(4.0);
                                    egui::Frame::NONE
                                        .fill(scale_alpha(warn, 0.14))
                                        .stroke(Stroke::new(1.0, warn))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(
                                                    strings.bk_task_reconnecting_badge(
                                                        *attempt,
                                                        *max_attempts,
                                                        elapsed_secs,
                                                    ),
                                                )
                                                .small()
                                                .strong()
                                                .color(warn),
                                            );
                                            let shown_reason = if streamer_mode {
                                                troy_model::redact_secrets(reason)
                                            } else {
                                                reason.clone()
                                            };
                                            ui.label(
                                                RichText::new(shown_reason).small().color(primary),
                                            );
                                        });
                                }

                                if let TaskStatus::PausedWithError(detail) = &task.status {
                                    ui.add_space(4.0);
                                    egui::Frame::NONE
                                        .fill(scale_alpha(err_col, 0.12))
                                        .stroke(Stroke::new(1.0, err_col))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            let shown_summary = if streamer_mode {
                                                troy_model::redact_secrets(&detail.summary)
                                            } else {
                                                detail.summary.clone()
                                            };
                                            ui.label(
                                                RichText::new(shown_summary)
                                                    .small()
                                                    .strong()
                                                    .color(err_col),
                                            );
                                            let raw_path = detail.path.to_string_lossy();
                                            let safe_path = if streamer_mode {
                                                mask_path_for_streamer(
                                                    &raw_path,
                                                    hidden_token.as_ref(),
                                                )
                                            } else {
                                                raw_path.into_owned()
                                            };
                                            let display_path =
                                                middle_truncate_keep_filename(&safe_path, 56);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(
                                                        strings.bk_task_path_label(&display_path),
                                                    )
                                                    .small()
                                                    .color(primary),
                                                )
                                                .selectable(true),
                                            )
                                            .on_hover_text(safe_path);
                                            ui.label(
                                                RichText::new(
                                                    strings.bk_task_fix_label(&detail.remediation),
                                                )
                                                .small()
                                                .color(muted),
                                            );
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(
                                                                strings
                                                                    .bk_task_retry_button()
                                                                    .as_ref(),
                                                            )
                                                            .strong()
                                                            .color(contrast_on(accent)),
                                                        )
                                                        .fill(accent),
                                                    )
                                                    .clicked()
                                                {
                                                    actions.push(TaskQueueAction::Retry(task.id));
                                                }
                                                if ui
                                                    .button(
                                                        strings.bk_task_skip_file_button().as_ref(),
                                                    )
                                                    .clicked()
                                                {
                                                    actions
                                                        .push(TaskQueueAction::SkipFile(task.id));
                                                }
                                                if ui
                                                    .button(
                                                        strings
                                                            .bk_task_cancel_job_button()
                                                            .as_ref(),
                                                    )
                                                    .clicked()
                                                {
                                                    actions.push(TaskQueueAction::Cancel(task.id));
                                                }
                                            });
                                        });
                                }

                                if let TaskStatus::Failed(rich) = &task.status {
                                    ui.add_space(4.0);
                                    egui::Frame::NONE
                                        .fill(scale_alpha(err_col, 0.12))
                                        .stroke(Stroke::new(1.0, err_col))
                                        .corner_radius(CornerRadius::same(6))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format_rich_error_summary(
                                                    rich,
                                                    streamer_mode,
                                                ))
                                                .small()
                                                .strong()
                                                .color(err_col),
                                            );
                                            if let Some(ref affected) = rich.affected_path_or_uri {
                                                let raw_path = affected.to_string_lossy();
                                                let safe_path = if streamer_mode {
                                                    mask_path_for_streamer(
                                                        &raw_path,
                                                        hidden_token.as_ref(),
                                                    )
                                                } else {
                                                    raw_path.into_owned()
                                                };
                                                let display_path =
                                                    middle_truncate_keep_filename(&safe_path, 56);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(
                                                            strings
                                                                .bk_task_path_label(&display_path),
                                                        )
                                                        .small()
                                                        .color(primary),
                                                    )
                                                    .selectable(true),
                                                )
                                                .on_hover_text(safe_path);
                                            }
                                            ui.add_space(3.0);
                                            ui.horizontal_wrapped(|ui| {
                                                let (orig_txt, orig_col) =
                                                    if rich.integrity.originals_intact {
                                                        (
                                                            strings.bk_task_integrity_originals_ok(),
                                                            ok_col,
                                                        )
                                                    } else {
                                                        (
                                                            strings
                                                                .bk_task_integrity_originals_modified(),
                                                            warn,
                                                        )
                                                    };
                                                ui.label(
                                                    RichText::new(orig_txt.as_ref())
                                                        .small()
                                                        .strong()
                                                        .color(orig_col),
                                                );
                                                ui.label(RichText::new("·").small().color(muted));
                                                let (prev_txt, prev_col) =
                                                    if rich.integrity.previous_artifact_intact {
                                                        (
                                                            strings.bk_task_integrity_prev_ok(),
                                                            ok_col,
                                                        )
                                                    } else {
                                                        (
                                                            strings
                                                                .bk_task_integrity_prev_modified(),
                                                            warn,
                                                        )
                                                    };
                                                ui.label(
                                                    RichText::new(prev_txt.as_ref())
                                                        .small()
                                                        .color(prev_col),
                                                );
                                                match &rich.cleanup {
                                                    CleanupStatus::NotApplicable => {}
                                                    CleanupStatus::Clean => {
                                                        ui.label(
                                                            RichText::new("·").small().color(muted),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                strings
                                                                    .bk_task_cleanup_clean()
                                                                    .as_ref(),
                                                            )
                                                            .small()
                                                            .color(ok_col),
                                                        );
                                                    }
                                                    CleanupStatus::RestoredFromStaging {
                                                        restored_count,
                                                    } => {
                                                        ui.label(
                                                            RichText::new("·").small().color(muted),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                strings.bk_task_cleanup_restored(
                                                                    *restored_count,
                                                                ),
                                                            )
                                                            .small()
                                                            .color(ok_col),
                                                        );
                                                    }
                                                    CleanupStatus::PartialLeftovers {
                                                        remaining_paths,
                                                        ..
                                                    } => {
                                                        ui.label(
                                                            RichText::new("·").small().color(muted),
                                                        );
                                                        ui.label(
                                                            RichText::new(
                                                                strings.bk_task_cleanup_leftovers(
                                                                    remaining_paths.len(),
                                                                ),
                                                            )
                                                            .small()
                                                            .color(warn),
                                                        );
                                                    }
                                                }
                                            });
                                            ui.add_space(4.0);
                                            let copied_id = egui::Id::NULL
                                                .with(("troy_copied_report", task.id));
                                            let copied_until: f64 = ui
                                                .data(|d| d.get_temp(copied_id).unwrap_or(0.0));
                                            let just_copied = now_time < copied_until;
                                            ui.horizontal(|ui| {
                                                let btn_lbl = if just_copied {
                                                    strings.bk_task_copied_badge()
                                                } else {
                                                    strings.bk_task_copy_report_button()
                                                };
                                                if ui.small_button(btn_lbl.as_ref()).clicked() {
                                                    ctx.copy_text(
                                                        rich.format_text_report(streamer_mode),
                                                    );
                                                    ui.data_mut(|d| {
                                                        d.insert_temp(copied_id, now_time + 2.0);
                                                    });
                                                }
                                            });
                                        });
                                }

                                if let TaskStatus::CompletedWithSkipped { skipped } = &task.status {
                                    if let Some(items) = overlay_ctx
                                        .skipped_items
                                        .and_then(|map| map.get(&task.id))
                                    {
                                        if !items.is_empty() {
                                            ui.add_space(4.0);
                                            egui::CollapsingHeader::new(
                                                RichText::new(strings.bk_task_skipped_toggle(
                                                    items.len().max(*skipped),
                                                ))
                                                .small()
                                                .color(warn),
                                            )
                                            .id_salt(("troy_skipped_items", task.id))
                                            .show(ui, |ui| {
                                                ScrollArea::vertical()
                                                    .id_salt(("troy_skipped_scroll", task.id))
                                                    .max_height(110.0)
                                                    .auto_shrink([false, true])
                                                    .show(ui, |ui| {
                                                        for (idx, item) in items.iter().enumerate()
                                                        {
                                                            let raw_path =
                                                                item.path.to_string_lossy();
                                                            let safe_path = if streamer_mode {
                                                                mask_path_for_streamer(
                                                                    &raw_path,
                                                                    hidden_token.as_ref(),
                                                                )
                                                            } else {
                                                                raw_path.into_owned()
                                                            };
                                                            let disp =
                                                                middle_truncate_keep_filename(
                                                                    &safe_path, 48,
                                                                );
                                                            let shown_reason = if streamer_mode {
                                                                troy_model::redact_secrets(
                                                                    &item.reason,
                                                                )
                                                            } else {
                                                                item.reason.clone()
                                                            };
                                                            ui.horizontal(|ui| {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(format!(
                                                                            "{disp} — {shown_reason}"
                                                                        ))
                                                                        .small()
                                                                        .color(muted),
                                                                    )
                                                                    .selectable(true),
                                                                )
                                                                .on_hover_text(safe_path);
                                                                if let Some(ref rich) =
                                                                    item.rich_error
                                                                {
                                                                    ui.push_id(idx, |ui| {
                                                                        if ui
                                                                            .small_button(
                                                                                strings
                                                                                    .bk_task_copy_report_button(
                                                                                    )
                                                                                    .as_ref(),
                                                                            )
                                                                            .clicked()
                                                                        {
                                                                            ctx.copy_text(
                                                                                rich.format_text_report(
                                                                                    streamer_mode,
                                                                                ),
                                                                            );
                                                                        }
                                                                    });
                                                                }
                                                            });
                                                        }
                                                    });
                                            });
                                        }
                                    }
                                }
                            });
                    }
                };

                if snapshot.tasks.len() <= 3 {
                    render_tasks(ui);
                } else {
                    ScrollArea::vertical()
                        .id_salt("troy_task_queue_scroll")
                        .min_scrolled_height(360.0)
                        .max_height(360.0)
                        .auto_shrink([false, false])
                        .show(ui, render_tasks);
                }
            });
    });

    if area_resp.response.drag_stopped() {
        let pos = area_resp.response.rect.min;
        let new_pos = [pos.x.round(), pos.y.round()];
        if *saved_pos != Some(new_pos) {
            *saved_pos = Some(new_pos);
            *pos_changed = true;
        }
    }

    actions
}

fn red_sheen_text_job(
    ctx: &Context,
    ui: &Ui,
    text: &str,
    base_red: Color32,
) -> egui::text::LayoutJob {
    const CYCLE_SECS: f32 = 2.0;
    const SWEEP_SECS: f32 = 0.72;
    const BAND_HALF_WIDTH: f32 = 0.16;

    let t = ctx.input(|i| i.time) as f32;
    let phase_t = t.rem_euclid(CYCLE_SECS);
    let sweeping = phase_t < SWEEP_SECS;

    if sweeping {
        ctx.request_repaint();
    } else {
        let wait = (CYCLE_SECS - phase_t).max(0.016);
        ctx.request_repaint_after(std::time::Duration::from_secs_f32(wait));
    }

    let font_id = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    if text.is_empty() {
        return job;
    }

    let center = if sweeping {
        let progress = phase_t / SWEEP_SECS;
        -BAND_HALF_WIDTH + progress * (1.0 + 2.0 * BAND_HALF_WIDTH)
    } else {
        -10.0
    };
    let glint = Color32::from_rgb(255, 235, 235);
    let char_count = text.chars().count();
    let denom = (char_count.saturating_sub(1)).max(1) as f32;

    for (idx, (byte_idx, ch)) in text.char_indices().enumerate() {
        let color = if sweeping {
            let u = idx as f32 / denom;
            let dist = (u - center).abs() / BAND_HALF_WIDTH;
            if dist < 1.0 {
                let intensity = 0.5 * (1.0 + (dist * std::f32::consts::PI).cos());
                base_red.lerp_to_gamma(glint, 0.85 * intensity)
            } else {
                base_red
            }
        } else {
            base_red
        };
        let end = byte_idx + ch.len_utf8();
        job.append(
            &text[byte_idx..end],
            0.0,
            egui::TextFormat::simple(font_id.clone(), color),
        );
    }

    job
}

#[allow(clippy::too_many_arguments)]
fn paint_dual_progress_bar(
    ui: &mut Ui,
    width: f32,
    height: f32,
    wide_frac: f32,
    chase_frac: f32,
    accent: Color32,
    palette: &ThemePalette,
    ram_batch: bool,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(40.0), height), Sense::hover());
    let p = ui.painter();
    let rounding = (height * 0.35).min(5.0);

    p.rect_filled(
        rect,
        rounding,
        scale_alpha(to_color32(palette.text_primary), 0.08),
    );

    let wide_w = (rect.width() * wide_frac.clamp(0.0, 1.0)).max(0.0);
    if wide_w > 0.5 {
        let wide_rect = Rect::from_min_size(rect.min, vec2(wide_w, rect.height()));
        p.rect_filled(wide_rect, rounding, scale_alpha(accent, if ram_batch { 0.28 } else { 0.32 }));
    }

    let chase_w = (rect.width() * chase_frac.clamp(0.0, 1.0)).max(0.0);
    if chase_w > 0.5 {
        let strip_h = if ram_batch {
            (height * 0.56).clamp(6.0, 10.0)
        } else {
            (height * 0.28).clamp(3.0, 4.5)
        };
        let strip_rect = Rect::from_min_size(
            egui::pos2(rect.left(), rect.bottom() - strip_h),
            vec2(chase_w, strip_h),
        );
        p.rect_filled(strip_rect, strip_h * 0.5, accent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_progress_size_keeps_high_resolution_across_units() {
        assert_eq!(format_progress_size(512, SizeUnit::Si), "512 B");
        assert_eq!(format_progress_size(2_500, SizeUnit::Si), "2.50 KB");
        assert_eq!(format_progress_size(45_600, SizeUnit::Si), "45.6 KB");
        assert_eq!(format_progress_size(142_500_000, SizeUnit::Si), "142.5 MB");
        assert_eq!(format_progress_size(2_500_000_000, SizeUnit::Si), "2.50 GB");
        assert_eq!(
            format_progress_size(128_450_000_000, SizeUnit::Si),
            "128.45 GB"
        );
        assert_eq!(
            format_progress_size(2 * 1024 * 1024 * 1024, SizeUnit::Iec),
            "2.00 GiB"
        );
    }

    #[test]
    fn task_queue_overlay_renders_ram_batch_wide_read_and_blue_write_bars() {
        use troy_platform::{AggregateTaskProgress, TaskKindSummary, TaskProgressSnapshot};

        let ctx = Context::default();
        let palette = troy_model::ThemePalette::obsidian_dark();
        let snap = TaskQueueSnapshot {
            tasks: vec![TaskProgressSnapshot {
                id: 1,
                title: "Copy -> E:\\backtest\\batch".to_string(),
                source_scope: None,
                kind: TaskKindSummary::BackupCopy {
                    target_path: PathBuf::from("E:\\backtest\\batch"),
                },
                status: TaskStatus::Running,
                total_bytes: 500_000_000,
                completed_bytes: 180_000_000,
                buffered_bytes: 400_000_000,
                ram_batch_active: true,
                total_files: 400,
                completed_files: 145,
                skipped_files: 0,
                current_file_name: "Writing from RAM: photos/img_145.jpg".to_string(),
                current_file_bytes: 0,
                current_file_total: 0,
                speed_bytes_per_sec: 165_000_000.0,
                eta_secs: Some(2.0),
            }],
            aggregate: AggregateTaskProgress {
                active_count: 1,
                queued_count: 0,
                errored_count: 0,
                total_bytes: 500_000_000,
                completed_bytes: 180_000_000,
                remaining_bytes: 320_000_000,
                speed_bytes_per_sec: 165_000_000.0,
                eta_secs: Some(2.0),
            },
        };
        assert!((snap.tasks[0].buffered_fraction() - 0.8).abs() < 1e-4);
        assert!((snap.tasks[0].overall_fraction() - 0.36).abs() < 1e-4);

        let mut expanded = true;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let actions =
                show_task_queue_overlay(ui.ctx(), &snap, SizeUnit::Si, &palette, &mut expanded);
            assert!(actions.is_empty());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn red_sheen_text_job_keeps_constant_size_and_sweeps_left_to_right() {
        let ctx = Context::default();
        let base_red = Color32::from_rgb(220, 40, 40);
        let sample = "Удалить исходные файлы";

        let run_at = |time_secs: f64| {
            let mut spans = Vec::new();
            let raw = egui::RawInput {
                time: Some(time_secs),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                let job = red_sheen_text_job(ui.ctx(), ui, sample, base_red);
                for sec in &job.sections {
                    spans.push((
                        sec.byte_range.start,
                        sec.format.font_id.size,
                        sec.format.color,
                    ));
                }
            });
            out.textures_delta.clear();
            spans
        };

        let early = run_at(0.18);
        let late = run_at(0.54);
        let idle = run_at(1.20);

        let expected_size = idle[0].1;
        assert!(early.iter().all(|&(_, sz, _)| sz == expected_size));
        assert!(late.iter().all(|&(_, sz, _)| sz == expected_size));
        assert!(idle.iter().all(|&(_, sz, _)| sz == expected_size));

        let brightest_byte_start = |spans: &[(_, f32, Color32)]| {
            spans
                .iter()
                .max_by_key(|&&(_, _, c)| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b()))
                .map(|&(start, _, _)| start)
                .unwrap()
        };
        assert!(brightest_byte_start(&early) < brightest_byte_start(&late));

        assert!(idle.iter().all(|&(_, _, c)| c == base_red));
    }

    #[test]
    fn backup_options_defaults_and_delete_originals_locks_read_back_verify() {
        let mut dlg = BackupDialogState::from_sources(vec![BackupSourceItem {
            path: PathBuf::from(r"C:\data\report.xlsx"),
            name: "report.xlsx".to_string(),
            allocated_bytes: 4096,
            is_dir: false,
        }]);
        let opts = dlg.to_options();
        assert!(!opts.hydrate_cloud_placeholders);
        assert_eq!(opts.keep_generations, None);
        assert!(opts.read_back_verify);
        assert!(opts.write_manifest);

        dlg.read_back_verify = false;
        dlg.hydrate_cloud_placeholders = true;
        dlg.keep_generations = Some(5);
        assert!(!dlg.to_options().read_back_verify);
        assert!(dlg.to_options().hydrate_cloud_placeholders);
        assert_eq!(dlg.to_options().keep_generations, Some(5));

        dlg.delete_originals_after = true;
        assert!(dlg.to_options().read_back_verify);
    }

    #[test]
    fn device_paths_and_active_task_collisions_are_blocked() {
        use troy_platform::{AggregateTaskProgress, TaskProgressSnapshot};

        assert!(is_device_destination(r"\\.\PhysicalDrive0"));
        assert!(is_device_destination(r"\\?\GLOBALROOT\Device\Harddisk0"));
        assert!(is_device_destination(r"\\?\"));
        assert!(is_device_destination(r"\\?\pipe\test"));
        assert!(!is_device_destination(r"C:\Backups"));
        assert!(!is_device_destination(r"\\nas\share\backups"));
        assert!(!is_device_destination(r"\\?\C:\Backups"));

        let mut dlg = BackupDialogState::from_sources(vec![BackupSourceItem {
            path: PathBuf::from(r"C:\data\file.bin"),
            name: "file.bin".to_string(),
            allocated_bytes: 1024,
            is_dir: false,
        }]);
        let snap = TaskQueueSnapshot {
            tasks: vec![
                TaskProgressSnapshot {
                    id: 1,
                    title: "Copy".to_string(),
                    source_scope: None,
                    kind: TaskKindSummary::BackupCopy {
                        target_path: PathBuf::from(r"D:\Backups\Run1"),
                    },
                    status: TaskStatus::Running,
                    total_bytes: 100,
                    completed_bytes: 50,
                    buffered_bytes: 0,
                    ram_batch_active: false,
                    total_files: 1,
                    completed_files: 0,
                    skipped_files: 0,
                    current_file_name: String::new(),
                    current_file_bytes: 0,
                    current_file_total: 0,
                    speed_bytes_per_sec: 10.0,
                    eta_secs: Some(5.0),
                },
                TaskProgressSnapshot {
                    id: 2,
                    title: "Done".to_string(),
                    source_scope: None,
                    kind: TaskKindSummary::BackupZip {
                        target_path: PathBuf::from(r"D:\Backups\Finished.zip"),
                        compression: ZipCompressionLevel::Medium,
                    },
                    status: TaskStatus::Completed,
                    total_bytes: 100,
                    completed_bytes: 100,
                    buffered_bytes: 0,
                    ram_batch_active: false,
                    total_files: 1,
                    completed_files: 1,
                    skipped_files: 0,
                    current_file_name: String::new(),
                    current_file_bytes: 0,
                    current_file_total: 0,
                    speed_bytes_per_sec: 0.0,
                    eta_secs: None,
                },
            ],
            aggregate: AggregateTaskProgress::default(),
        };
        dlg.set_active_tasks(&snap);
        assert!(dlg.active_target_conflict(Path::new(r"D:\Backups\Run1")));
        assert!(dlg.active_target_conflict(Path::new(r"D:\Backups\Run1\nested")));
        assert!(!dlg.active_target_conflict(Path::new(r"D:\Backups\Run2")));
        assert!(!dlg.active_target_conflict(Path::new(r"D:\Backups\Finished.zip")));
    }

    #[test]
    fn canonical_self_recursion_and_remote_endpoint_matching_work() {
        let base = std::env::temp_dir().join(format!(
            "troy-backup-ui-canon-test-{}",
            std::process::id()
        ));
        let nested = base.join("sub").join("dest");
        let _ = std::fs::create_dir_all(&base);
        assert!(canonical_self_recursion(std::slice::from_ref(&base), &nested));
        assert!(!canonical_self_recursion(
            &[base.join("only_a")],
            &base.join("only_b")
        ));
        let _ = std::fs::remove_dir_all(&base);

        let src_info = HostSourceInfo {
            protocol: "SSH".to_string(),
            display_label: "admin@nas01.corp:/srv/data".to_string(),
            masked_label: None,
            can_navigate_parent: true,
            can_navigate_root: true,
        };
        let same_prof = SavedDestinationProfile {
            id: "p1".to_string(),
            name: "nas01.corp".to_string(),
            protocol: "SFTP".to_string(),
            default_path: "/srv".to_string(),
            requires_password_prompt: false,
            blocked_by_policy: None,
        };
        let diff_prof = SavedDestinationProfile {
            id: "p2".to_string(),
            name: "backup02.corp".to_string(),
            protocol: "SSH".to_string(),
            default_path: "/srv".to_string(),
            requires_password_prompt: false,
            blocked_by_policy: None,
        };
        assert!(endpoints_match(&src_info, &same_prof));
        assert!(!endpoints_match(&src_info, &diff_prof));

        let entries = vec![RemoteDirEntry {
            name: "daily.zip".to_string(),
            full_path: "/backups/daily.zip".to_string(),
            is_dir: false,
        }];
        let req = BackupRequest {
            destination_dir: PathBuf::from("/backups"),
            target_name: "daily".to_string(),
            mode: BackupMode::Zip(ZipCompressionLevel::Medium),
            sources: Vec::new(),
            delete_originals_after: false,
        };
        assert!(remote_target_exists(&entries, &req, false));
    }

    #[test]
    fn remote_dir_display_and_parent_handles_unc_windows_and_posix() {
        assert_eq!(
            remote_dir_display_and_parent(r"\\nas01\backups\daily"),
            ("daily".to_string(), Some(r"\\nas01\backups".to_string()))
        );
        assert_eq!(
            remote_dir_display_and_parent(r"\\nas01\backups"),
            (r"\\nas01\backups".to_string(), None)
        );
        assert_eq!(
            remote_dir_display_and_parent(r"C:\Backups\Daily"),
            ("Daily".to_string(), Some(r"C:\Backups".to_string()))
        );
        assert_eq!(
            remote_dir_display_and_parent("/backups/daily"),
            ("daily".to_string(), Some("/backups".to_string()))
        );
        assert_eq!(
            remote_dir_display_and_parent("/"),
            ("/".to_string(), None)
        );
    }

    #[test]
    fn name_collision_preview_and_truncation_and_streamer_masking() {
        let sources = vec![
            BackupSourceItem {
                path: PathBuf::from(r"C:\Projects\Q1\report.xlsx"),
                name: "report.xlsx".to_string(),
                allocated_bytes: 100,
                is_dir: false,
            },
            BackupSourceItem {
                path: PathBuf::from(r"C:\Projects\Q2\report.xlsx"),
                name: "report.xlsx".to_string(),
                allocated_bytes: 200,
                is_dir: false,
            },
            BackupSourceItem {
                path: PathBuf::from(r"C:\Projects\unique.txt"),
                name: "unique.txt".to_string(),
                allocated_bytes: 50,
                is_dir: false,
            },
        ];
        let cols = compute_name_collisions(&sources);
        assert_eq!(cols.len(), 1);
        assert_eq!(cols[0].entries.len(), 2);
        assert_eq!(cols[0].entries[0].1, "report.xlsx");
        assert_eq!(cols[0].entries[1].1, "report_2.xlsx");

        let long_path = r"C:\Users\Administrator\Documents\Corporate\Confidential\2026\quarterly_financial_report.xlsx";
        let truncated = middle_truncate_keep_filename(long_path, 44);
        assert!(truncated.ends_with("quarterly_financial_report.xlsx"));
        assert!(truncated.contains('…'));
        assert!(truncated.chars().count() <= 44);

        assert_eq!(
            mask_task_title_for_streamer(r"Copy -> \\nas.corp\finance\q4", "[hidden]"),
            "Copy -> [hidden]/q4"
        );
        assert_eq!(
            mask_current_file_for_streamer(r"Writing from RAM: C:\Users\alice\secret.pdf", "[hidden]"),
            "Writing from RAM: [hidden]/secret.pdf"
        );

        let light = ThemePalette::daylight_light();
        let dark = ThemePalette::obsidian_dark();
        let light_fg = contrast_on(to_color32(light.accent_primary));
        let dark_fg = contrast_on(to_color32(dark.accent_primary));
        let contrast_ratio = |a: Color32, b: Color32| {
            let la = relative_luminance(a);
            let lb = relative_luminance(b);
            (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
        };
        assert!(contrast_ratio(light_fg, to_color32(light.accent_primary)) >= 4.5);
        assert!(contrast_ratio(dark_fg, to_color32(dark.accent_primary)) >= 4.5);
    }

    #[test]
    fn saved_connection_space_deficit_and_oauth_and_poll_dedupe_and_esc_hierarchy() {
        use std::sync::atomic::AtomicUsize;

        struct OAuthAndSpacePicker {
            browse_calls: Arc<AtomicUsize>,
            reopen_calls: Arc<AtomicUsize>,
            oauth_mode: Arc<AtomicBool>,
            loading_mode: Arc<AtomicBool>,
            space_result: Arc<Mutex<Result<Option<u64>, String>>>,
        }

        impl DestinationPickerProvider for OAuthAndSpacePicker {
            fn list_profiles(&self) -> Vec<SavedDestinationProfile> {
                vec![SavedDestinationProfile {
                    id: "cloud-1".to_string(),
                    name: "Cloud Drive".to_string(),
                    protocol: "GDRIVE".to_string(),
                    default_path: "/backups".to_string(),
                    requires_password_prompt: false,
                    blocked_by_policy: None,
                }]
            }

            fn browse_subfolders(
                &self,
                _profile_id: &str,
                _path: &str,
                _inline_secret: Option<&str>,
            ) -> RemoteBrowseOutcome {
                self.browse_calls.fetch_add(1, Ordering::SeqCst);
                if self.oauth_mode.load(Ordering::SeqCst) {
                    return RemoteBrowseOutcome::OAuthPending(
                        "Finish OAuth sign-in in your browser".to_string(),
                    );
                }
                if self.loading_mode.load(Ordering::SeqCst) {
                    return RemoteBrowseOutcome::Loading;
                }
                RemoteBrowseOutcome::Entries(Vec::new())
            }

            fn probe_free_space(
                &self,
                _profile_id: &str,
                _path: &str,
                _inline_secret: Option<&str>,
            ) -> Result<Option<u64>, String> {
                self.space_result.lock().unwrap().clone()
            }

            fn reopen_oauth_browser(&self, _profile_id: &str) {
                self.reopen_calls.fetch_add(1, Ordering::SeqCst);
            }
        }

        let browse_calls = Arc::new(AtomicUsize::new(0));
        let reopen_calls = Arc::new(AtomicUsize::new(0));
        let oauth_mode = Arc::new(AtomicBool::new(false));
        let loading_mode = Arc::new(AtomicBool::new(true));
        let space_result = Arc::new(Mutex::new(Ok(Some(100u64))));

        let host = TroyUiHostConfig {
            destination_picker: Some(Arc::new(OAuthAndSpacePicker {
                browse_calls: Arc::clone(&browse_calls),
                reopen_calls: Arc::clone(&reopen_calls),
                oauth_mode: Arc::clone(&oauth_mode),
                loading_mode: Arc::clone(&loading_mode),
                space_result: Arc::clone(&space_result),
            })),
            ..TroyUiHostConfig::default()
        };
        let palette = ThemePalette::obsidian_dark();
        let ctx = Context::default();

        let mut dlg = BackupDialogState::from_sources(vec![BackupSourceItem {
            path: PathBuf::from(r"C:\big\archive.iso"),
            name: "archive.iso".to_string(),
            allocated_bytes: 50_000_000_000,
            is_dir: false,
        }]);
        dlg.use_saved_connection = true;

        let mut pick_none = None;
        for step in 0..3 {
            let raw = egui::RawInput {
                time: Some(step as f64 * 0.016),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                let _ = show_backup_dialog_with_host(
                    ui.ctx(),
                    &mut dlg,
                    SizeUnit::Si,
                    &palette,
                    &mut pick_none,
                    None,
                    &host,
                );
            });
            out.textures_delta.clear();
        }
        assert_eq!(browse_calls.load(Ordering::SeqCst), 1);
        assert!(dlg.is_authenticating());

        dlg.use_saved_connection = false;
        assert!(!dlg.is_authenticating());
        dlg.use_saved_connection = true;

        oauth_mode.store(true, Ordering::SeqCst);
        dlg.remote_in_flight = None;
        let mut out = ctx.run_ui(
            egui::RawInput {
                time: Some(1.0),
                ..Default::default()
            },
            |ui| {
                let _ = show_backup_dialog_with_host(
                    ui.ctx(),
                    &mut dlg,
                    SizeUnit::Si,
                    &palette,
                    &mut pick_none,
                    None,
                    &host,
                );
            },
        );
        out.textures_delta.clear();
        assert!(dlg.remote_oauth_pending.is_some());
        assert!(!dlg.remote_auth_required);

        oauth_mode.store(false, Ordering::SeqCst);
        loading_mode.store(false, Ordering::SeqCst);
        dlg.remote_in_flight = None;
        for step_idx in 0..60 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    time: Some(2.0 + step_idx as f64 * 0.01),
                    ..Default::default()
                },
                |ui| {
                    let _ = show_backup_dialog_with_host(
                        ui.ctx(),
                        &mut dlg,
                        SizeUnit::Si,
                        &palette,
                        &mut pick_none,
                        None,
                        &host,
                    );
                },
            );
            out.textures_delta.clear();
            if dlg.remote_free_space.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(dlg.remote_free_space, Some(Some(100)));

        *space_result.lock().unwrap() = Err("quota endpoint 503".to_string());
        dlg.remote_loaded_key = None;
        dlg.remote_in_flight = None;
        dlg.remote_space_error = None;
        for step_idx in 0..60 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    time: Some(3.0 + step_idx as f64 * 0.01),
                    ..Default::default()
                },
                |ui| {
                    let _ = show_backup_dialog_with_host(
                        ui.ctx(),
                        &mut dlg,
                        SizeUnit::Si,
                        &palette,
                        &mut pick_none,
                        None,
                        &host,
                    );
                },
            );
            out.textures_delta.clear();
            if dlg.remote_space_error.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            dlg.remote_space_error.as_deref(),
            Some("quota endpoint 503")
        );

        dlg.confirming = true;
        let esc_event = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut out_step2 = BackupDialogOutcome::KeepOpen;
        let mut out = ctx.run_ui(
            egui::RawInput {
                time: Some(4.0),
                events: vec![esc_event.clone()],
                ..Default::default()
            },
            |ui| {
                out_step2 = show_backup_dialog_with_host(
                    ui.ctx(),
                    &mut dlg,
                    SizeUnit::Si,
                    &palette,
                    &mut pick_none,
                    None,
                    &host,
                );
            },
        );
        out.textures_delta.clear();
        assert!(matches!(out_step2, BackupDialogOutcome::KeepOpen));
        assert!(!dlg.confirming);

        let mut out_step1 = BackupDialogOutcome::KeepOpen;
        let mut out = ctx.run_ui(
            egui::RawInput {
                time: Some(5.0),
                events: vec![esc_event],
                ..Default::default()
            },
            |ui| {
                out_step1 = show_backup_dialog_with_host(
                    ui.ctx(),
                    &mut dlg,
                    SizeUnit::Si,
                    &palette,
                    &mut pick_none,
                    None,
                    &host,
                );
            },
        );
        out.textures_delta.clear();
        assert!(matches!(out_step1, BackupDialogOutcome::Cancelled));
    }

    #[test]
    fn task_queue_overlay_with_context_renders_all_new_states_and_owner_index_button() {
        use egui_kittest::kittest::Queryable;
        use troy_model::{
            DataIntegrityGuarantee, ErrorSubsystem, FailureSide, OperationStage, RichErrorCode,
        };
        use troy_platform::{AggregateTaskProgress, BackupErrorDetail, TaskProgressSnapshot};

        let rich = RichError::new(
            RichErrorCode::DiskFullEnospc,
            ErrorSubsystem::BackupZip64,
            OperationStage::WriteStagingStream,
            FailureSide::Destination,
            "err.io.disk_full",
            "remediation.io.free_destination_space_and_retry",
        )
        .with_path(r"D:\SecretCorp\Finance\2026\ledger.zip")
        .with_technical_detail("No space left on device")
        .with_integrity(DataIntegrityGuarantee::all_intact())
        .with_cleanup(CleanupStatus::RestoredFromStaging { restored_count: 2 });

        let snap = TaskQueueSnapshot {
            tasks: vec![
                TaskProgressSnapshot {
                    id: 12,
                    title: r"Copy -> D:\SecretCorp\partial".to_string(),
                    source_scope: None,
                    kind: TaskKindSummary::BackupCopy {
                        target_path: PathBuf::from(r"D:\SecretCorp\partial"),
                    },
                    status: TaskStatus::CompletedWithSkipped { skipped: 1 },
                    total_bytes: 1000,
                    completed_bytes: 900,
                    buffered_bytes: 0,
                    ram_batch_active: false,
                    total_files: 4,
                    completed_files: 3,
                    skipped_files: 1,
                    current_file_name: String::new(),
                    current_file_bytes: 0,
                    current_file_total: 0,
                    speed_bytes_per_sec: 0.0,
                    eta_secs: None,
                },
                TaskProgressSnapshot {
                    id: 10,
                    title: r"Copy -> D:\SecretCorp\Archive".to_string(),
                    source_scope: None,
                    kind: TaskKindSummary::BackupCopy {
                        target_path: PathBuf::from(r"D:\SecretCorp\Archive"),
                    },
                    status: TaskStatus::Reconnecting {
                        attempt: 2,
                        max_attempts: 5,
                        reason: "SMB pipe reset".to_string(),
                    },
                    total_bytes: 1000,
                    completed_bytes: 400,
                    buffered_bytes: 0,
                    ram_batch_active: false,
                    total_files: 4,
                    completed_files: 1,
                    skipped_files: 0,
                    current_file_name: r"D:\SecretCorp\file.bin".to_string(),
                    current_file_bytes: 0,
                    current_file_total: 0,
                    speed_bytes_per_sec: f64::NAN,
                    eta_secs: Some(f64::INFINITY),
                },
                TaskProgressSnapshot {
                    id: 11,
                    title: r"ZIP (Medium) -> D:\SecretCorp\out.zip".to_string(),
                    source_scope: None,
                    kind: TaskKindSummary::BackupZip {
                        target_path: PathBuf::from(r"D:\SecretCorp\out.zip"),
                        compression: ZipCompressionLevel::Medium,
                    },
                    status: TaskStatus::Failed(Box::new(rich)),
                    total_bytes: 1000,
                    completed_bytes: 200,
                    buffered_bytes: 0,
                    ram_batch_active: false,
                    total_files: 4,
                    completed_files: 1,
                    skipped_files: 0,
                    current_file_name: String::new(),
                    current_file_bytes: 0,
                    current_file_total: 0,
                    speed_bytes_per_sec: f64::INFINITY,
                    eta_secs: None,
                },
                TaskProgressSnapshot {
                    id: 13,
                    title: "Delete (2 item(s))".to_string(),
                    source_scope: None,
                    kind: TaskKindSummary::Delete { item_count: 2 },
                    status: TaskStatus::Cancelled,
                    total_bytes: 100,
                    completed_bytes: 0,
                    buffered_bytes: 0,
                    ram_batch_active: false,
                    total_files: 2,
                    completed_files: 0,
                    skipped_files: 0,
                    current_file_name: String::new(),
                    current_file_bytes: 0,
                    current_file_total: 0,
                    speed_bytes_per_sec: 0.0,
                    eta_secs: None,
                },
                TaskProgressSnapshot {
                    id: 14,
                    title: r"Copy -> D:\SecretCorp\paused".to_string(),
                    source_scope: None,
                    kind: TaskKindSummary::BackupCopy {
                        target_path: PathBuf::from(r"D:\SecretCorp\paused"),
                    },
                    status: TaskStatus::PausedWithError(BackupErrorDetail {
                        path: PathBuf::from(r"C:\Users\bob\Documents\locked.docx"),
                        os_code: Some(32),
                        summary: "Sharing violation".to_string(),
                        remediation: "Close Word and retry".to_string(),
                    }),
                    total_bytes: 1000,
                    completed_bytes: 100,
                    buffered_bytes: 0,
                    ram_batch_active: false,
                    total_files: 2,
                    completed_files: 0,
                    skipped_files: 0,
                    current_file_name: String::new(),
                    current_file_bytes: 0,
                    current_file_total: 0,
                    speed_bytes_per_sec: 0.0,
                    eta_secs: None,
                },
            ],
            aggregate: AggregateTaskProgress {
                active_count: 1,
                queued_count: 0,
                errored_count: 2,
                total_bytes: 4100,
                completed_bytes: 1600,
                remaining_bytes: 2500,
                speed_bytes_per_sec: f64::NAN,
                eta_secs: None,
            },
        };

        let mut skipped_map = HashMap::new();
        skipped_map.insert(
            12u64,
            vec![SkippedItemRecord {
                path: PathBuf::from(r"C:\Users\bob\OneDrive\stub.bin"),
                reason: "Cloud placeholder skipped".to_string(),
                stage: OperationStage::SourceDiscoveryWalk,
                rich_error: None,
            }],
        );
        let overlay_ctx = TaskOverlayContext {
            streamer_mode: true,
            skipped_items: Some(&skipped_map),
            ..Default::default()
        };
        let palette = ThemePalette::daylight_light();
        let captured = Arc::new(Mutex::new(Vec::<TaskQueueAction>::new()));
        let captured_clone = Arc::clone(&captured);

        let mut harness = egui_kittest::Harness::builder()
            .with_size(vec2(900.0, 720.0))
            .build_ui(move |ui| {
                let mut pos = None;
                let mut changed = false;
                let acts = show_task_queue_overlay_with_context(
                    ui.ctx(),
                    &snap,
                    SizeUnit::Si,
                    &palette,
                    &mut pos,
                    &mut changed,
                    &DefaultEnglishStrings,
                    &overlay_ctx,
                );
                captured_clone.lock().unwrap().extend(acts);
            });
        harness.run_steps(2);
        harness.get_by_label("Restore...").click();
        harness.run_steps(2);
        assert!(captured
            .lock()
            .unwrap()
            .contains(&TaskQueueAction::RestoreFromTask(12)));

        let owner_state = AppState::default();
        let owner_actions = Arc::new(Mutex::new(Vec::<OwnerFilterAction>::new()));
        let owner_actions_clone = Arc::clone(&owner_actions);
        let mut owner_harness = egui_kittest::Harness::builder()
            .with_size(vec2(400.0, 300.0))
            .build_ui(move |ui| {
                let acts = show_owner_filter_bar_with_options(
                    ui,
                    &owner_state,
                    &palette,
                    &DefaultEnglishStrings,
                    true,
                );
                owner_actions_clone.lock().unwrap().extend(acts);
            });
        owner_harness.run();
        owner_harness.get_by_label("Index Owners").click();
        owner_harness.run();
        assert!(owner_actions
            .lock()
            .unwrap()
            .contains(&OwnerFilterAction::RequestIndexOwners));
    }

    #[test]
    fn backup_ui_deep_coverage_dialogs_options_cancel_all_and_task_actions() {
        use egui_kittest::kittest::Queryable;
        use troy_model::{
            CleanupStatus, DataIntegrityGuarantee, ErrorSubsystem, FailureSide, OperationStage,
            RichError, RichErrorCode,
        };
        use troy_platform::{BackupErrorDetail, TaskKindSummary, TaskProgressSnapshot};

        assert_eq!(format_eta(None), "calculating…");
        assert_eq!(format_eta(Some(f64::NAN)), "calculating…");
        assert_eq!(format_eta(Some(-5.0)), "calculating…");
        assert_eq!(format_eta(Some(0.0)), "done");
        assert_eq!(format_eta(Some(42.0)), "~42s");
        assert_eq!(format_eta(Some(125.0)), "~2m 05s");
        assert_eq!(format_eta(Some(3665.0)), "~1h 01m");
        assert_eq!(
            contrast_on(Color32::from_rgb(245, 245, 245)),
            Color32::from_rgb(16, 18, 22)
        );
        assert_eq!(contrast_on(Color32::from_rgb(10, 12, 16)), Color32::WHITE);
        assert_eq!(middle_truncate_keep_filename("short.txt", 20), "short.txt");
        assert!(middle_truncate_keep_filename("a/b/c/very_long_filename_here.bin", 12).contains("…"));
        assert!(mask_current_file_for_streamer(r"C:\Users\secret\file.txt", "[hidden]").contains("[hidden]"));
        assert_eq!(mask_current_file_for_streamer("   ", "[hidden]"), "");

        let ctx = Context::default();
        let pal_dark = ThemePalette::obsidian_dark();
        let pal_light = ThemePalette::daylight_light();

        {
            let mut out_esc = CancelAllConfirmOutcome::KeepOpen;
            let mut full = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 600.0))),
                    events: vec![egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    ..Default::default()
                },
                |ui| {
                    out_esc = show_cancel_all_confirm_dialog(ui.ctx(), 3, &pal_dark);
                },
            );
            full.textures_delta.clear();
            assert_eq!(out_esc, CancelAllConfirmOutcome::ContinueTasks);

            let last = Arc::new(Mutex::new(CancelAllConfirmOutcome::KeepOpen));
            let lc = Arc::clone(&last);
            let mut h = egui_kittest::Harness::builder()
                .with_size(vec2(800.0, 500.0))
                .build_ui(move |ui| {
                    let res = show_cancel_all_confirm_dialog(ui.ctx(), 2, &pal_light);
                    if res != CancelAllConfirmOutcome::KeepOpen {
                        *lc.lock().unwrap() = res;
                    }
                });
            h.run();
            h.get_by_label("Continue").click();
            h.run();
            assert_eq!(*last.lock().unwrap(), CancelAllConfirmOutcome::ContinueTasks);

            let last2 = Arc::new(Mutex::new(CancelAllConfirmOutcome::KeepOpen));
            let lc2 = Arc::clone(&last2);
            let mut h2 = egui_kittest::Harness::builder()
                .with_size(vec2(800.0, 500.0))
                .build_ui(move |ui| {
                    let res = show_cancel_all_confirm_dialog(ui.ctx(), 2, &pal_dark);
                    if res != CancelAllConfirmOutcome::KeepOpen {
                        *lc2.lock().unwrap() = res;
                    }
                });
            h2.run();
            h2.get_by_label("Cancel All").click();
            h2.run();
            assert_eq!(
                *last2.lock().unwrap(),
                CancelAllConfirmOutcome::ConfirmCancelAll
            );
        }

        {
            let mut state = AppState::default();
            state.owner_indexing = true;
            let mut full = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0))),
                    ..Default::default()
                },
                |ui| {
                    let _ = show_owner_filter_bar(ui, &state, &pal_dark);
                },
            );
            full.textures_delta.clear();
        }

        {
            let tmp_dir = std::env::temp_dir().join(format!(
                "troy_bk_cov_{}",
                std::process::id()
            ));
            let _ = std::fs::create_dir_all(&tmp_dir);
            let mut dlg = BackupDialogState::from_sources(vec![
                BackupSourceItem {
                    path: PathBuf::from(r"C:\Alpha\report.xlsx"),
                    name: "report.xlsx".to_string(),
                    allocated_bytes: 1024,
                    is_dir: false,
                },
                BackupSourceItem {
                    path: PathBuf::from(r"C:\Beta\report.xlsx"),
                    name: "report.xlsx".to_string(),
                    allocated_bytes: 2048,
                    is_dir: false,
                },
            ]);
            dlg.destination_dir = tmp_dir.to_string_lossy().into_owned();
            dlg.is_zip = true;
            dlg.compression = ZipCompressionLevel::Strong;
            dlg.delete_originals_after = true;
            dlg.hydrate_cloud_placeholders = true;
            dlg.keep_generations = Some(3);
            let mut pick_none: Option<Box<dyn FnMut() -> Option<PathBuf>>> = None;
            let conn: NetworkFolderConnectFn = Arc::new(|_, _, _| NetworkConnectResult::Ready);

            for step_idx in 0..40 {
                let mut full = ctx.run_ui(
                    egui::RawInput {
                        time: Some(10.0 + step_idx as f64 * 0.02),
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(900.0, 820.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let _ = show_backup_dialog(
                            ui.ctx(),
                            &mut dlg,
                            SizeUnit::Si,
                            &pal_light,
                            &mut pick_none,
                        );
                    },
                );
                full.textures_delta.clear();
                if step_idx > 4 {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }

            dlg.confirming = true;
            let mut full_c = ctx.run_ui(
                egui::RawInput {
                    time: Some(12.0),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 820.0))),
                    ..Default::default()
                },
                |ui| {
                    let _ = show_backup_dialog_with_connector(
                        ui.ctx(),
                        &mut dlg,
                        SizeUnit::Si,
                        &pal_light,
                        &mut pick_none,
                        Some(&conn),
                    );
                },
            );
            full_c.textures_delta.clear();

            let host_s = TroyUiHostConfig {
                streamer_mode: true,
                ..Default::default()
            };
            dlg.confirming = false;
            dlg.use_credentials = true;
            dlg.username = "alice".to_string();
            dlg.password = "secret".to_string();
            dlg.connect_error = Some("SMB error 53".to_string());
            let mut full_s = ctx.run_ui(
                egui::RawInput {
                    time: Some(13.0),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 820.0))),
                    ..Default::default()
                },
                |ui| {
                    let _ = show_backup_dialog_with_host(
                        ui.ctx(),
                        &mut dlg,
                        SizeUnit::Iec,
                        &pal_dark,
                        &mut pick_none,
                        Some(&conn),
                        &host_s,
                    );
                },
            );
            full_s.textures_delta.clear();

            dlg.confirming = true;
            let mut full_sc = ctx.run_ui(
                egui::RawInput {
                    time: Some(14.0),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(900.0, 820.0))),
                    ..Default::default()
                },
                |ui| {
                    let _ = show_backup_dialog_with_host(
                        ui.ctx(),
                        &mut dlg,
                        SizeUnit::Iec,
                        &pal_dark,
                        &mut pick_none,
                        Some(&conn),
                        &host_s,
                    );
                },
            );
            full_sc.textures_delta.clear();

            let mut dlg_opt = BackupDialogState::from_sources(vec![BackupSourceItem {
                path: PathBuf::from(r"C:\Alpha\a.txt"),
                name: "a.txt".to_string(),
                allocated_bytes: 512,
                is_dir: false,
            }]);
            dlg_opt.destination_dir = tmp_dir.to_string_lossy().into_owned();
            let mut h_opt = egui_kittest::Harness::builder()
                .with_size(vec2(900.0, 850.0))
                .build_ui_state(
                    move |ui, d: &mut BackupDialogState| {
                        let mut p: Option<Box<dyn FnMut() -> Option<PathBuf>>> = None;
                        let _ = show_backup_dialog_with_connector(
                            ui.ctx(),
                            d,
                            SizeUnit::Si,
                            &pal_light,
                            &mut p,
                            Some(&conn),
                        );
                    },
                    dlg_opt,
                );
            for _ in 0..10 {
                h_opt.step();
                thread::sleep(Duration::from_millis(5));
            }
            h_opt.run();
            if h_opt
                .query_by_label("ZIP Archive")
                .inspect(|el| el.click())
                .is_some()
            {
                h_opt.run();
            }
            if h_opt
                .query_by_label("Full verification after write")
                .inspect(|el| el.click())
                .is_some()
            {
                h_opt.run();
            }
            if h_opt
                .query_by_label("Keep previous backup generations")
                .inspect(|el| el.click())
                .is_some()
            {
                h_opt.run();
            }
            if h_opt
                .query_by_label("Hydrate cloud placeholders (OneDrive / Cloud Filter)")
                .inspect(|el| el.click())
                .is_some()
            {
                h_opt.run();
            }
            if h_opt
                .query_by_label("Continue ->")
                .inspect(|el| el.click())
                .is_some()
            {
                h_opt.run();
            }
            if h_opt
                .query_by_label("← Back")
                .inspect(|el| el.click())
                .is_some()
            {
                h_opt.run();
            }
            let _ = std::fs::remove_dir_all(&tmp_dir);
        }

        {
            let rich_restored = RichError::new(
                RichErrorCode::DiskFullEnospc,
                ErrorSubsystem::BackupZip64,
                OperationStage::WriteStagingStream,
                FailureSide::Destination,
                "Disk full",
                "Free disk space",
            )
            .with_integrity(DataIntegrityGuarantee {
                originals_intact: false,
                previous_artifact_intact: false,
                checkpoint_saved_resumable: false,
                verified_committed_files: 0,
                verified_committed_bytes: 0,
            })
            .with_cleanup(CleanupStatus::RestoredFromStaging { restored_count: 2 });

            let rich_leftovers = RichError::new(
                RichErrorCode::AccessDenied,
                ErrorSubsystem::BackupCopy,
                OperationStage::ThreePhaseAtomicSwap,
                FailureSide::Destination,
                "Locked",
                "Close open handles",
            )
            .with_cleanup(CleanupStatus::PartialLeftovers {
                remaining_paths: vec![PathBuf::from(r"D:\bk\tmp.part")],
                first_platform_code: None,
                manual_action_hint_key: "cleanup.manual".to_string(),
            });

            let snap = TaskQueueSnapshot {
                tasks: vec![
                    TaskProgressSnapshot {
                        id: 1,
                        title: "Running Copy".to_string(),
                        source_scope: Some(r"C:\Work".to_string()),
                        kind: TaskKindSummary::BackupCopy {
                            target_path: PathBuf::from(r"D:\Backups\Work"),
                        },
                        status: TaskStatus::Running,
                        total_bytes: 1000,
                        completed_bytes: 400,
                        buffered_bytes: 500,
                        ram_batch_active: false,
                        total_files: 10,
                        completed_files: 4,
                        skipped_files: 0,
                        current_file_name: r"C:\Work\big.bin".to_string(),
                        current_file_bytes: 200,
                        current_file_total: 400,
                        speed_bytes_per_sec: f64::INFINITY,
                        eta_secs: Some(12.0),
                    },
                    TaskProgressSnapshot {
                        id: 2,
                        title: "Paused Job".to_string(),
                        source_scope: None,
                        kind: TaskKindSummary::BackupZip {
                            target_path: PathBuf::from(r"D:\Backups\z.zip"),
                            compression: ZipCompressionLevel::Medium,
                        },
                        status: TaskStatus::Paused,
                        total_bytes: 500,
                        completed_bytes: 250,
                        buffered_bytes: 250,
                        ram_batch_active: false,
                        total_files: 2,
                        completed_files: 1,
                        skipped_files: 0,
                        current_file_name: "a.bin".to_string(),
                        current_file_bytes: 0,
                        current_file_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_secs: None,
                    },
                    TaskProgressSnapshot {
                        id: 3,
                        title: "Err Job".to_string(),
                        source_scope: None,
                        kind: TaskKindSummary::Delete { item_count: 3 },
                        status: TaskStatus::PausedWithError(BackupErrorDetail {
                            path: PathBuf::from(r"C:\Locked\file.db"),
                            os_code: Some(32),
                            summary: "Sharing violation".to_string(),
                            remediation: "Close database".to_string(),
                        }),
                        total_bytes: 500,
                        completed_bytes: 100,
                        buffered_bytes: 100,
                        ram_batch_active: false,
                        total_files: 3,
                        completed_files: 1,
                        skipped_files: 0,
                        current_file_name: "file.db".to_string(),
                        current_file_bytes: 0,
                        current_file_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_secs: None,
                    },
                    TaskProgressSnapshot {
                        id: 4,
                        title: "Queued Job".to_string(),
                        source_scope: None,
                        kind: TaskKindSummary::BackupCopy {
                            target_path: PathBuf::from(r"D:\Backups\q"),
                        },
                        status: TaskStatus::Queued,
                        total_bytes: 100,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 1,
                        completed_files: 0,
                        skipped_files: 0,
                        current_file_name: String::new(),
                        current_file_bytes: 0,
                        current_file_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_secs: None,
                    },
                    TaskProgressSnapshot {
                        id: 5,
                        title: "Failed Restored".to_string(),
                        source_scope: None,
                        kind: TaskKindSummary::BackupZip {
                            target_path: PathBuf::from(r"D:\Backups\f1.zip"),
                            compression: ZipCompressionLevel::Weak,
                        },
                        status: TaskStatus::Failed(Box::new(rich_restored)),
                        total_bytes: 100,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 1,
                        completed_files: 0,
                        skipped_files: 0,
                        current_file_name: String::new(),
                        current_file_bytes: 0,
                        current_file_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_secs: None,
                    },
                    TaskProgressSnapshot {
                        id: 6,
                        title: "Failed Leftovers".to_string(),
                        source_scope: None,
                        kind: TaskKindSummary::BackupCopy {
                            target_path: PathBuf::from(r"D:\Backups\f2"),
                        },
                        status: TaskStatus::Failed(Box::new(rich_leftovers)),
                        total_bytes: 100,
                        completed_bytes: 0,
                        buffered_bytes: 0,
                        ram_batch_active: false,
                        total_files: 1,
                        completed_files: 0,
                        skipped_files: 0,
                        current_file_name: String::new(),
                        current_file_bytes: 0,
                        current_file_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_secs: None,
                    },
                    TaskProgressSnapshot {
                        id: 7,
                        title: "Skipped Job".to_string(),
                        source_scope: None,
                        kind: TaskKindSummary::BackupCopy {
                            target_path: PathBuf::from(r"D:\Backups\sk"),
                        },
                        status: TaskStatus::CompletedWithSkipped { skipped: 1 },
                        total_bytes: 100,
                        completed_bytes: 100,
                        buffered_bytes: 100,
                        ram_batch_active: false,
                        total_files: 2,
                        completed_files: 1,
                        skipped_files: 1,
                        current_file_name: String::new(),
                        current_file_bytes: 0,
                        current_file_total: 0,
                        speed_bytes_per_sec: 0.0,
                        eta_secs: None,
                    },
                ],
                aggregate: troy_platform::AggregateTaskProgress {
                    active_count: 2,
                    queued_count: 1,
                    errored_count: 1,
                    total_bytes: 2300,
                    completed_bytes: 850,
                    remaining_bytes: 1450,
                    speed_bytes_per_sec: 1_000_000.0,
                    eta_secs: Some(30.0),
                },
            };

            let mut skipped_map = HashMap::new();
            skipped_map.insert(
                7u64,
                vec![SkippedItemRecord {
                    path: PathBuf::from(r"C:\Secret\cloud.bin"),
                    reason: "cloud placeholder skipped".to_string(),
                    stage: OperationStage::SourceDiscoveryWalk,
                    rich_error: Some(RichError::new(
                        RichErrorCode::AccessDenied,
                        ErrorSubsystem::BackupCopy,
                        OperationStage::SourceDiscoveryWalk,
                        FailureSide::Source,
                        "Skipped",
                        "Enable hydration",
                    )),
                }],
            );

            let captured = Arc::new(Mutex::new(Vec::<TaskQueueAction>::new()));
            let cap_clone = Arc::clone(&captured);
            let snap_clone = snap.clone();
            let skipped_clone = skipped_map.clone();
            let mut h_tq = egui_kittest::Harness::builder()
                .with_size(vec2(900.0, 900.0))
                .build_ui(move |ui| {
                    let mut pos = Some([20.0, 20.0]);
                    let mut changed = false;
                    let octx = TaskOverlayContext {
                        streamer_mode: false,
                        skipped_items: Some(&skipped_clone),
                        ..Default::default()
                    };
                    let acts = show_task_queue_overlay_with_context(
                        ui.ctx(),
                        &snap_clone,
                        SizeUnit::Si,
                        &pal_light,
                        &mut pos,
                        &mut changed,
                        &DefaultEnglishStrings,
                        &octx,
                    );
                    cap_clone.lock().unwrap().extend(acts);
                });
            h_tq.run_steps(2);
            for lbl in [
                "Pause",
                "Resume",
                "Retry",
                "Skip File",
                "Cancel Job",
                "Cancel All",
                "Clear done",
                "Copy diagnostic report",
                "Skipped items (1)",
            ] {
                if h_tq
                    .query_all_by_label(lbl)
                    .next()
                    .inspect(|el| el.click())
                    .is_some()
                {
                    h_tq.run_steps(2);
                }
            }
            let acts = captured.lock().unwrap().clone();
            assert!(acts.contains(&TaskQueueAction::Pause(1)));
            assert!(acts.contains(&TaskQueueAction::Resume(2)));
            assert!(acts.contains(&TaskQueueAction::Retry(3)));
            assert!(acts.contains(&TaskQueueAction::SkipFile(3)));
            assert!(acts.contains(&TaskQueueAction::RequestCancelAll));
            assert!(acts.contains(&TaskQueueAction::DismissCompleted));
        }

        {
            let mut skipped_map = HashMap::new();
            skipped_map.insert(
                9u64,
                vec![SkippedItemRecord {
                    path: PathBuf::from(r"C:\Corp\secret.bin"),
                    reason: "token=abc skipped".to_string(),
                    stage: OperationStage::SourceDiscoveryWalk,
                    rich_error: Some(RichError::new(
                        RichErrorCode::AccessDenied,
                        ErrorSubsystem::BackupCopy,
                        OperationStage::SourceDiscoveryWalk,
                        FailureSide::Source,
                        "Skipped",
                        "Check permissions",
                    )),
                }],
            );
            let snap_sk = TaskQueueSnapshot {
                tasks: vec![TaskProgressSnapshot {
                    id: 9,
                    title: "Skipped Streamer".to_string(),
                    source_scope: Some(r"C:\Corp".to_string()),
                    kind: TaskKindSummary::BackupCopy {
                        target_path: PathBuf::from(r"D:\Bk\out"),
                    },
                    status: TaskStatus::CompletedWithSkipped { skipped: 1 },
                    total_bytes: 100,
                    completed_bytes: 100,
                    buffered_bytes: 100,
                    ram_batch_active: false,
                    total_files: 2,
                    completed_files: 1,
                    skipped_files: 1,
                    current_file_name: String::new(),
                    current_file_bytes: 0,
                    current_file_total: 0,
                    speed_bytes_per_sec: 0.0,
                    eta_secs: None,
                }],
                aggregate: Default::default(),
            };
            for sm in [false, true] {
                let s_clone = snap_sk.clone();
                let m_clone = skipped_map.clone();
                let mut h_sk = egui_kittest::Harness::builder()
                    .with_size(vec2(900.0, 600.0))
                    .build_ui(move |ui| {
                        let cid = ui.make_persistent_id(("troy_skipped_items", 9u64));
                        egui::collapsing_header::CollapsingState::load_with_default_open(
                            ui.ctx(),
                            cid,
                            true,
                        )
                        .set_open(true);
                        let mut pos = Some([10.0, 10.0]);
                        let mut changed = false;
                        let octx = TaskOverlayContext {
                            streamer_mode: sm,
                            skipped_items: Some(&m_clone),
                            ..Default::default()
                        };
                        let _ = show_task_queue_overlay_with_context(
                            ui.ctx(),
                            &s_clone,
                            SizeUnit::Si,
                            &pal_dark,
                            &mut pos,
                            &mut changed,
                            &DefaultEnglishStrings,
                            &octx,
                        );
                    });
                h_sk.run_steps(2);
                if h_sk
                    .query_all_by_label("Skipped items (1)")
                    .next()
                    .inspect(|el| el.click())
                    .is_some()
                {
                    h_sk.run_steps(2);
                }
                if h_sk
                    .query_all_by_label("Copy diagnostic report")
                    .next()
                    .inspect(|el| el.click())
                    .is_some()
                {
                    h_sk.run_steps(2);
                }
                if h_sk
                    .query_all_by_label("Done")
                    .next()
                    .inspect(|el| el.click())
                    .is_some()
                {
                    h_sk.run_steps(2);
                }
            }
        }

        {
            struct EmptyPicker;
            impl DestinationPickerProvider for EmptyPicker {
                fn list_profiles(&self) -> Vec<SavedDestinationProfile> {
                    Vec::new()
                }
                fn browse_subfolders(
                    &self,
                    _: &str,
                    _: &str,
                    _: Option<&str>,
                ) -> RemoteBrowseOutcome {
                    RemoteBrowseOutcome::Error("empty".to_string())
                }
                fn probe_free_space(&self, _: &str, _: &str, _: Option<&str>) -> Result<Option<u64>, String> {
                    Ok(None)
                }
            }
            let host_empty = TroyUiHostConfig {
                destination_picker: Some(Arc::new(EmptyPicker)),
                ..Default::default()
            };
            let mut dlg_e = BackupDialogState::from_sources(Vec::new());
            dlg_e.use_saved_connection = true;
            let mut pick_none: Option<Box<dyn FnMut() -> Option<PathBuf>>> = None;
            let mut full = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 700.0))),
                    ..Default::default()
                },
                |ui| {
                    let _ = show_backup_dialog_with_host(
                        ui.ctx(),
                        &mut dlg_e,
                        SizeUnit::Si,
                        &pal_dark,
                        &mut pick_none,
                        None,
                        &host_empty,
                    );
                },
            );
            full.textures_delta.clear();

            use std::sync::atomic::AtomicUsize;
            struct OAuthActionPicker {
                reopened: Arc<AtomicUsize>,
                mode: Arc<AtomicUsize>,
            }
            impl DestinationPickerProvider for OAuthActionPicker {
                fn list_profiles(&self) -> Vec<SavedDestinationProfile> {
                    vec![SavedDestinationProfile {
                        id: "gdrive".to_string(),
                        name: "Google Drive".to_string(),
                        protocol: "GDRIVE".to_string(),
                        default_path: "/MyDrive/Backups".to_string(),
                        requires_password_prompt: false,
                        blocked_by_policy: None,
                    }]
                }
                fn browse_subfolders(
                    &self,
                    _: &str,
                    path: &str,
                    _: Option<&str>,
                ) -> RemoteBrowseOutcome {
                    match self.mode.load(Ordering::SeqCst) {
                        0 => RemoteBrowseOutcome::OAuthPending("Open browser to sign in".to_string()),
                        1 => RemoteBrowseOutcome::Error("502 Bad Gateway".to_string()),
                        _ => RemoteBrowseOutcome::Entries(vec![RemoteDirEntry {
                            name: "sub2026".to_string(),
                            full_path: format!("{}/sub2026", path.trim_end_matches('/')),
                            is_dir: true,
                        }]),
                    }
                }
                fn probe_free_space(&self, _: &str, _: &str, _: Option<&str>) -> Result<Option<u64>, String> {
                    Ok(None)
                }
                fn reopen_oauth_browser(&self, _: &str) {
                    self.reopened.fetch_add(1, Ordering::SeqCst);
                }
            }
            let reopened = Arc::new(AtomicUsize::new(0));
            let mode = Arc::new(AtomicUsize::new(0));
            let host_oa = TroyUiHostConfig {
                destination_picker: Some(Arc::new(OAuthActionPicker {
                    reopened: Arc::clone(&reopened),
                    mode: Arc::clone(&mode),
                })),
                ..Default::default()
            };
            let mut dlg_oa = BackupDialogState::from_sources(vec![BackupSourceItem {
                path: PathBuf::from(r"C:\Work\f.bin"),
                name: "f.bin".to_string(),
                allocated_bytes: 1024,
                is_dir: false,
            }]);
            dlg_oa.use_saved_connection = true;
            let mut h_oa = egui_kittest::Harness::builder()
                .with_size(vec2(900.0, 820.0))
                .build_ui_state(
                    move |ui, d: &mut BackupDialogState| {
                        let mut p: Option<Box<dyn FnMut() -> Option<PathBuf>>> = None;
                        let _ = show_backup_dialog_with_host(
                            ui.ctx(),
                            d,
                            SizeUnit::Si,
                            &pal_dark,
                            &mut p,
                            None,
                            &host_oa,
                        );
                    },
                    dlg_oa,
                );
            h_oa.run_steps(3);
            if h_oa
                .query_all_by_label("Re-open Browser")
                .next()
                .inspect(|el| el.click())
                .is_some()
            {
                h_oa.run_steps(2);
            }
            assert_eq!(reopened.load(Ordering::SeqCst), 1);

            if h_oa
                .query_all_by_label("Cancel")
                .next()
                .inspect(|el| el.click())
                .is_some()
            {
                h_oa.run_steps(2);
            }
            assert!(h_oa.state().remote_oauth_pending.is_none());

            mode.store(1, Ordering::SeqCst);
            h_oa.state_mut().remote_loaded_key = None;
            h_oa.run_steps(3);
            assert!(h_oa.state().remote_browse_error.is_some());

            mode.store(2, Ordering::SeqCst);
            h_oa.state_mut().remote_loaded_key = None;
            h_oa.run_steps(3);
            for lbl in ["sub2026", "Up", "Browse"] {
                if h_oa
                    .query_all_by_label(lbl)
                    .next()
                    .inspect(|el| el.click())
                    .is_some()
                {
                    h_oa.run_steps(2);
                }
            }

            let mut dlg_cred = BackupDialogState::from_sources(vec![BackupSourceItem {
                path: PathBuf::from(r"C:\Work\f.bin"),
                name: "f.bin".to_string(),
                allocated_bytes: 1024,
                is_dir: false,
            }]);
            dlg_cred.destination_dir = r"\\nas.local\share\bk".to_string();
            dlg_cred.use_credentials = true;
            let conn_auth: NetworkFolderConnectFn = Arc::new(|_, u, _| {
                if u == Some("good") {
                    NetworkConnectResult::Ready
                } else {
                    NetworkConnectResult::Failed("Bad credentials".to_string())
                }
            });
            let mut h_cr = egui_kittest::Harness::builder()
                .with_size(vec2(900.0, 820.0))
                .build_ui_state(
                    move |ui, d: &mut BackupDialogState| {
                        let mut p: Option<Box<dyn FnMut() -> Option<PathBuf>>> =
                            Some(Box::new(|| Some(PathBuf::from(r"\\nas.local\share\picked"))));
                        let _ = show_backup_dialog_with_connector(
                            ui.ctx(),
                            d,
                            SizeUnit::Si,
                            &pal_dark,
                            &mut p,
                            Some(&conn_auth),
                        );
                    },
                    dlg_cred,
                );
            h_cr.run_steps(2);
            for lbl in ["Show", "Hide", "Connect", "Browse…"] {
                if h_cr
                    .query_all_by_label(lbl)
                    .next()
                    .inspect(|el| el.click())
                    .is_some()
                {
                    h_cr.run_steps(2);
                }
            }
            h_cr.state_mut().username = "bad".to_string();
            h_cr.state_mut().password = "pw".to_string();
            if h_cr
                .query_all_by_label("Connect")
                .next()
                .inspect(|el| el.click())
                .is_some()
            {
                for _ in 0..25 {
                    h_cr.step();
                    if !h_cr.state().is_authenticating() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            }
            h_cr.state_mut().username = "good".to_string();
            if h_cr
                .query_all_by_label("Connect")
                .next()
                .inspect(|el| el.click())
                .is_some()
            {
                for _ in 0..25 {
                    h_cr.step();
                    if !h_cr.state().is_authenticating() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            }

            assert_eq!(remote_dir_display_and_parent(""), ("/".to_string(), None));
            assert_eq!(remote_dir_display_and_parent("C:\\"), ("C:\\".to_string(), None));
            assert_eq!(
                remote_dir_display_and_parent(r"C:\Data\Sub"),
                ("Sub".to_string(), Some(r"C:\Data".to_string()))
            );
            assert_eq!(
                remote_dir_display_and_parent("rel/sub"),
                ("sub".to_string(), Some("rel".to_string()))
            );
            assert_eq!(
                remote_dir_display_and_parent("single"),
                ("single".to_string(), Some(String::new()))
            );
            assert_eq!(
                mask_task_title_for_streamer("Backup -> C:\\Secret", "[hidden]"),
                "Backup -> [hidden]/Secret"
            );
        }
    }
}
