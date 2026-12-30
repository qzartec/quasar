use anyhow::{Context, Result};
use aws_sdk_s3::{
    config::{BehaviorVersion, Credentials, Region},
    Client,
};
use eframe::egui;
use std::{
    collections::VecDeque,
    io::{Seek, SeekFrom, Write},
    ops::Range,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[path = "s3_upload.rs"]
mod upload;

const S3_WINDOW_TITLE: &str = "msg.1b651a3d59685c51";
const S3_SECRET_FIELD_ID: &str = "s3-secret-key-field";
const S3_TOKEN_FIELD_ID: &str = "s3-session-token-field";
const S3_REFRESH_SECRET_FIELD_ID: &str = "s3-refresh-secret-key-field";
const S3_REFRESH_TOKEN_FIELD_ID: &str = "s3-refresh-session-token-field";

#[derive(Clone, PartialEq, Eq)]
enum Location {
    Buckets {
        region: String,
    },
    Objects {
        bucket: String,
        region: String,
        prefix: String,
    },
}

impl Location {
    fn region(&self) -> &str {
        match self {
            Self::Buckets { region } | Self::Objects { region, .. } => region,
        }
    }
}

enum Row {
    Bucket {
        name: String,
        region: Option<String>,
    },
    Prefix(String),
    Object {
        key: String,
        size: Option<i64>,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum RowKey {
    Bucket(String),
    Prefix(String),
    Object(String),
}

fn row_key(row: &Row) -> RowKey {
    match row {
        Row::Bucket { name, .. } => RowKey::Bucket(name.clone()),
        Row::Prefix(path) => RowKey::Prefix(path.clone()),
        Row::Object { key, .. } => RowKey::Object(key.clone()),
    }
}

struct Request {
    location: Location,
    token: Option<String>,
}

struct Page {
    rows: Vec<Row>,
    next: Option<String>,
}

enum Work {
    Page(Request),
    Download {
        bucket: String,
        region: String,
        key: String,
        path: PathBuf,
        overwrite_confirmed: bool,
        progress: Arc<Transfer>,
    },
    Upload {
        bucket: String,
        region: String,
        prefix: String,
        path: PathBuf,
        overwrite_confirmed: bool,
        progress: Arc<Transfer>,
    },
    CreatePrefix {
        bucket: String,
        region: String,
        prefix: String,
        name: String,
    },
    DeleteObject {
        bucket: String,
        region: String,
        key: String,
    },
    RefreshCredentials {
        access_key: String,
        secret: Zeroizing<String>,
        token: Zeroizing<String>,
    },
}

impl Work {
    fn region(&self) -> &str {
        match self {
            Self::Page(request) => request.location.region(),
            Self::Download { region, .. }
            | Self::Upload { region, .. }
            | Self::CreatePrefix { region, .. }
            | Self::DeleteObject { region, .. } => region,
            Self::RefreshCredentials { .. } => "",
        }
    }

    fn bucket(&self) -> &str {
        match self {
            Self::Page(Request {
                location: Location::Buckets { .. },
                ..
            })
            | Self::RefreshCredentials { .. } => "",
            Self::Page(Request {
                location: Location::Objects { bucket, .. },
                ..
            })
            | Self::Download { bucket, .. }
            | Self::Upload { bucket, .. }
            | Self::CreatePrefix { bucket, .. }
            | Self::DeleteObject { bucket, .. } => bucket,
        }
    }
}

enum Update {
    RegionResolved {
        bucket: String,
        region: String,
        inner: Box<Update>,
    },
    Page {
        page: Page,
        resolved_region: Option<String>,
    },
    Downloaded(Option<PathBuf>),
    Uploaded(Option<String>),
    ConfirmOverwrite {
        bucket: String,
        region: String,
        prefix: String,
        path: PathBuf,
        key: String,
    },
    PrefixCreated(String),
    PrefixAlreadyExists {
        bucket: String,
        region: String,
        name: String,
        key: String,
    },
    ObjectDeleted(String),
    CredentialsRefreshed,
}

#[derive(Clone, Copy)]
enum TransferKind {
    Download,
    Upload,
}

struct Transfer {
    kind: TransferKind,
    cancel: AtomicBool,
    upload_start: AtomicU8,
    bytes: AtomicU64,
    total: AtomicU64,
}

impl Transfer {
    fn new(kind: TransferKind) -> Self {
        Self {
            kind,
            cancel: AtomicBool::new(false),
            upload_start: AtomicU8::new(0),
            bytes: AtomicU64::new(0),
            total: AtomicU64::new(u64::MAX),
        }
    }
}

struct Connection {
    requests: SyncSender<Work>,
    results: Receiver<Result<Update>>,
}

enum PickerAction {
    Download { location: Location, key: String },
    Upload { location: Location },
}

struct PendingPicker {
    ticket: crate::file_picker_broker::Ticket,
    owner: crate::ui_dialogs::OwnerIdentity,
    generation: u64,
    action: PickerAction,
}

struct PendingOverwrite {
    bucket: String,
    region: String,
    prefix: String,
    path: PathBuf,
    key: String,
}

struct PendingDelete {
    bucket: String,
    region: String,
    key: String,
}

struct PendingPrefixExists {
    bucket: String,
    region: String,
    name: String,
    key: String,
}

struct UploadBatch {
    location: Location,
    total: usize,
    index: usize,
    succeeded: usize,
    skipped: usize,
    cancelled: usize,
}

struct S3TestReply {
    generation: u64,
    outcome: Result<()>,
}

struct PendingS3Test {
    generation: u64,
    profile_id: String,
    endpoint_context: String,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<S3TestReply>,
}

struct LoggedS3Error {
    profile: String,
    endpoint: String,
    details: String,
}

#[derive(Default)]
enum S3Text {
    #[default]
    Empty,
    Phrase(&'static str),
    Downloaded(PathBuf),
    Uploaded(String),
    UploadSummary {
        succeeded: usize,
        skipped: usize,
        cancelled: usize,
    },
    UploadSummaryWithFailures {
        succeeded: usize,
        skipped: usize,
        cancelled: usize,
        failed: usize,
        failed_items: Vec<String>,
    },
    PrefixCreated(String),
    ObjectDeleted(String),
    Spawn(String),
    Picker(String),
    Error(anyhow::Error),
}

impl S3Text {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Phrase(key) => crate::i18n::text(key).to_owned(),
            Self::Downloaded(path) => crate::tr_format!("msg.523b79b35865516b", path.display()),
            Self::Uploaded(key) => crate::tr_format!("msg.923d9034c551119f", key = key),
            Self::UploadSummary {
                succeeded,
                skipped,
                cancelled,
            } => crate::tr_format!(
                "msg.f76e464b1b473a9b",
                succeeded = succeeded,
                skipped = skipped,
                cancelled = cancelled
            ),
            Self::UploadSummaryWithFailures {
                succeeded,
                skipped,
                cancelled,
                failed,
                failed_items,
            } => {
                let base = crate::tr_format!(
                    "msg.f76e464b1b473a9b",
                    succeeded = succeeded,
                    skipped = skipped,
                    cancelled = cancelled
                );
                if failed_items.is_empty() {
                    crate::tr_format!("msg.00bdde524aea68c2", base = base, failed = failed)
                } else {
                    let preview: Vec<&str> = failed_items.iter().take(3).map(String::as_str).collect();
                    let suffix = if failed_items.len() > 3 { ", …" } else { "" };
                    let items = format!("{}{suffix}", preview.join(", "));
                    crate::tr_format!(
                        "msg.cee6b45c485a8dda",
                        base = base,
                        failed = failed,
                        items = items
                    )
                }
            }
            Self::PrefixCreated(name) => crate::tr_format!("msg.6e38185517a004b5", name = name),
            Self::ObjectDeleted(key) => crate::tr_format!("msg.d910abfb9e5f02b2", key = key),
            Self::Spawn(error) => crate::tr_format!("msg.946028a057e39550", error = error),
            Self::Picker(error) => crate::tr_format!("msg.c6b9df78c0d73c03", error = error),
            Self::Error(error) => format!("{error:#}"),
        }
    }
}

#[derive(Default)]
pub struct Browser {
    vault_state: crate::saved_connections::PasswordState,
    vault_autofilled: bool,
    vault_can_supply_keys: bool,
    pending_proxy_vault: Option<(String, u64)>,
    pending_test: bool,
    pub visible: bool,
    pending_focus: bool,
    saved: SavedProfiles,
    pending_peer_reload: bool,
    editing_index: Option<usize>,
    editing_original: Option<Profile>,
    pending_key_migration: Option<(String, String, String, bool)>,
    profile_name: String,
    profile_group: String,
    region: String,
    access_key: String,
    secret: Zeroizing<String>,
    token: Zeroizing<String>,
    direct_bucket: String,
    endpoint_url: String,
    force_path_style: bool,
    connection: Option<Connection>,
    connecting: bool,
    active_test: Option<PendingS3Test>,
    test_generation: u64,
    testing: bool,
    loading: bool,
    last_requested: Option<Location>,
    pending: Option<Request>,
    location: Option<Location>,
    rows: Vec<Row>,
    next: Option<String>,
    filter_query: String,
    last_filter_query: String,
    cursor: crate::ui_widgets::ListCursorState,
    selected_row_key: Option<RowKey>,
    list_scroll_offset: f32,
    list_viewport_height: f32,
    list_row_ids: Vec<egui::Id>,
    last_focused_list_row_id: Option<egui::Id>,
    context_menu_open: bool,
    last_rendered_range: Range<usize>,
    transfer: Option<Arc<Transfer>>,
    upload_queue: VecDeque<PathBuf>,
    upload_batch: Option<UploadBatch>,
    upload_batch_failed: usize,
    upload_batch_failed_items: Vec<String>,
    upload_batch_current_file: Option<String>,
    last_local_dir: Option<PathBuf>,
    confirm_close: bool,
    confirm_overwrite: Option<PendingOverwrite>,
    confirm_delete: Option<PendingDelete>,
    confirm_prefix_exists: Option<PendingPrefixExists>,
    confirm_reset_snapshot: bool,
    create_folder_open: bool,
    create_folder_name: String,
    refresh_token_modal_open: bool,
    refresh_access_key: String,
    refresh_secret: Zeroizing<String>,
    refresh_token: Zeroizing<String>,
    refresh_retry_location: Option<Location>,
    status: S3Text,
    error: S3Text,
    error_is_local: bool,
    pending_logged_errors: VecDeque<LoggedS3Error>,
    pending_lifecycle_logs: VecDeque<LoggedS3Error>,
    picker: Option<PendingPicker>,
    connection_generation: u64,
    pending_troy_audit: Option<crate::troy_audit::types::AuditTarget>,
}

fn normalize_s3_region(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

fn validate_s3_region(raw: &str, has_custom_endpoint: bool) -> Result<String> {
    let normalized = normalize_s3_region(raw);
    if normalized.is_empty() {
        if has_custom_endpoint {
            return Ok("us-east-1".to_owned());
        }
        anyhow::bail!(upload::UploadPhrase("msg.ebae9a0045c1676c"));
    }
    anyhow::ensure!(
        normalized.len() <= 64
            && normalized
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')),
        upload::UploadPhrase("msg.e0c856039cb798eb")
    );
    Ok(normalized)
}

fn normalize_endpoint_for_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    url::Url::parse(trimmed)
        .map(|parsed| parsed.as_str().trim_end_matches('/').to_owned())
        .unwrap_or_else(|_| trimmed.trim_end_matches('/').to_owned())
}

fn s3_credential_key(
    region: &str,
    bucket: &str,
    group: &str,
    credential_name: Option<&str>,
    profile_name: &str,
    endpoint_url: &str,
) -> String {
    let effective_name = credential_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| profile_name.trim());
    let region = normalize_s3_region(region);
    let bucket = bucket.trim();
    let group = group.trim();
    let endpoint = normalize_endpoint_for_key(endpoint_url);
    if endpoint.is_empty() {
        crate::saved_connections::credential_key(
            "s3",
            (region.as_str(), bucket, group, effective_name),
        )
    } else {
        crate::saved_connections::credential_key(
            "s3",
            (
                region.as_str(),
                bucket,
                group,
                effective_name,
                endpoint.as_str(),
            ),
        )
    }
}

pub fn validate_custom_s3_endpoint(url: &str, airgapped: bool) -> anyhow::Result<Option<String>> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(
        trimmed.len() <= 2048 && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace()),
        crate::i18n::text("msg.9f24cb8e8274eea1")
    );
    let parsed = url::Url::parse(trimmed).context(crate::i18n::text("msg.9f24cb8e8274eea1"))?;
    anyhow::ensure!(
        parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        crate::i18n::text("msg.c8fad4f15354b832")
    );
    let loopback = match parsed.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(addr)) => addr.is_loopback(),
        Some(url::Host::Ipv6(addr)) => addr.is_loopback(),
        None => anyhow::bail!(crate::i18n::text("msg.899605772417d24a")),
    };
    match parsed.scheme() {
        "https" => {}
        "http" => {
            anyhow::ensure!(loopback, crate::i18n::text("msg.4fbb92b908677432"));
        }
        _ => anyhow::bail!(crate::i18n::text("msg.13c5073edc183b6f")),
    }
    let effective_airgapped = airgapped
        || crate::enterprise_policy::current().preset == crate::enterprise_policy::Preset::Airgapped;
    anyhow::ensure!(
        !effective_airgapped || loopback,
        crate::i18n::text("msg.a5d66d2ca2cd5ea4")
    );
    Ok(Some(parsed.as_str().trim_end_matches('/').to_owned()))
}

#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Profile {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) group: String,
    pub(crate) region: String,
    pub(crate) bucket: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) credential_name: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub endpoint_url: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force_path_style: bool,
}

impl Profile {
    pub(crate) fn credential_key(&self) -> String {
        s3_credential_key(
            &self.region,
            &self.bucket,
            &self.group,
            self.credential_name.as_deref(),
            &self.name,
            &self.endpoint_url,
        )
    }
}

#[derive(Clone, Debug)]
struct ProfilesLoadError(Arc<anyhow::Error>);
impl std::fmt::Display for ProfilesLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let error = &self.0;
        f.write_str(&crate::tr_format!("msg.36cd9dddc2e6696b", error = error))
    }
}
impl std::error::Error for ProfilesLoadError {}

struct SavedProfiles {
    snapshot: crate::storage::JsonSnapshot,
    profiles: Vec<Profile>,
    error: Option<ProfilesLoadError>,
    startup_error_reported: bool,
}

impl Default for SavedProfiles {
    fn default() -> Self {
        let (snapshot, result) =
            crate::storage::JsonSnapshot::load::<Vec<Profile>>("s3-profiles.json");
        match result {
            Ok(profiles) => Self {
                snapshot,
                profiles,
                error: None,
                startup_error_reported: false,
            },
            Err(error) => Self {
                snapshot,
                profiles: Vec::new(),
                error: Some(ProfilesLoadError(Arc::new(error))),
                startup_error_reported: false,
            },
        }
    }
}

impl SavedProfiles {
    fn reload(&mut self) -> bool {
        let (snapshot, result) =
            crate::storage::JsonSnapshot::load::<Vec<Profile>>("s3-profiles.json");
        self.snapshot = snapshot;
        match result {
            Ok(profiles) => {
                self.profiles = profiles;
                self.error = None;
                true
            }
            Err(error) => {
                self.error = Some(ProfilesLoadError(Arc::new(error)));
                false
            }
        }
    }
}

fn format_human_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        crate::tr_format!("msg.7f900d9591bee1ff", value / GIB)
    } else if value >= MIB {
        crate::tr_format!("msg.8a0ee8f8085f436b", value / MIB)
    } else if value >= KIB {
        crate::tr_format!("msg.8d45ba26f03d1079", value / KIB)
    } else {
        crate::tr_format!("msg.42fbc0ec920c07db", value = bytes)
    }
}

fn row_display_label(row: &Row, location: &Location) -> String {
    match row {
        Row::Bucket { name, .. } => name.clone(),
        Row::Prefix(path) => {
            let prefix = match location {
                Location::Objects { prefix, .. } => prefix.as_str(),
                _ => "",
            };
            path.strip_prefix(prefix).unwrap_or(path).to_owned()
        }
        Row::Object { key, .. } => {
            let prefix = match location {
                Location::Objects { prefix, .. } => prefix.as_str(),
                _ => "",
            };
            key.strip_prefix(prefix).unwrap_or(key).to_owned()
        }
    }
}

fn show_error_banner(ui: &mut egui::Ui, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    let color = ui.visuals().error_fg_color;
    egui::Frame::NONE
        .fill(color.linear_multiply(0.14))
        .stroke(egui::Stroke::new(1.0_f32, color.linear_multiply(0.65)))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(egui::RichText::new(text).color(color))
                    .wrap()
                    .selectable(true),
            );
        });
}

fn sanitize_folder_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
        || trimmed.chars().any(|c| c.is_control())
    {
        return None;
    }
    Some(trimmed.to_owned())
}

impl Browser {
    pub(crate) fn has_active_connection(&self) -> bool {
        self.connection.is_some()
            || self.pending.is_some()
            || self.connecting
            || self.transfer.is_some()
    }

    fn is_browser_active(&self) -> bool {
        self.connection.is_some() && !self.connecting
    }

    pub fn load_error(&self) -> Option<String> {
        self.saved.error.as_ref().map(ToString::to_string)
    }

    pub fn take_startup_load_error(&mut self) -> Option<String> {
        if self.saved.startup_error_reported {
            return None;
        }
        self.saved.startup_error_reported = true;
        self.load_error()
    }

    pub(crate) fn reload_external_profiles(&mut self) {
        self.pending_peer_reload = true;
        self.apply_pending_peer_reload();
    }

    fn apply_pending_peer_reload(&mut self) {
        if !self.pending_peer_reload {
            return;
        }
        let anchor = self.editing_original.clone().or_else(|| {
            self.editing_index
                .and_then(|idx| self.saved.profiles.get(idx).cloned())
        });
        if self.saved.reload() {
            self.pending_peer_reload = false;
            if self.editing_index.is_some() {
                if let Some(target) = anchor {
                    let rebound = self
                        .saved
                        .profiles
                        .iter()
                        .position(|p| p == &target)
                        .or_else(|| {
                            self.saved.profiles.iter().position(|p| {
                                p.name.trim() == target.name.trim()
                                    && p.group.trim() == target.group.trim()
                            })
                        });
                    self.editing_index = rebound;
                    self.editing_original =
                        rebound.and_then(|idx| self.saved.profiles.get(idx).cloned());
                } else {
                    self.editing_index = None;
                    self.editing_original = None;
                }
            }
        }
    }

    fn current_error_context(&self) -> (String, String) {
        let profile = if !self.profile_name.trim().is_empty() {
            self.profile_name.trim().to_owned()
        } else {
            "AWS S3".to_owned()
        };
        let endpoint = match self.location.as_ref().or(self.last_requested.as_ref()) {
            Some(Location::Objects { bucket, prefix, .. }) => format!("s3://{bucket}/{prefix}"),
            Some(Location::Buckets { region }) => {
                if !self.endpoint_url.trim().is_empty() {
                    self.endpoint_url.trim().to_owned()
                } else if !region.trim().is_empty() {
                    region.trim().to_owned()
                } else {
                    "AWS".to_owned()
                }
            }
            None => {
                if !self.direct_bucket.trim().is_empty() {
                    format!("s3://{}/", self.direct_bucket.trim())
                } else if !self.endpoint_url.trim().is_empty() {
                    self.endpoint_url.trim().to_owned()
                } else if !self.region.trim().is_empty() {
                    self.region.trim().to_owned()
                } else {
                    "AWS".to_owned()
                }
            }
        };
        (profile, endpoint)
    }

    fn record_network_error(&mut self, details: String) {
        let (profile, endpoint) = self.current_error_context();
        self.record_network_error_with_context(profile, endpoint, details);
    }

    fn record_network_error_with_context(
        &mut self,
        profile: String,
        endpoint: String,
        details: String,
    ) {
        if details.trim().is_empty() {
            return;
        }
        self.pending_logged_errors.push_back(LoggedS3Error {
            profile,
            endpoint,
            details,
        });
        while self.pending_logged_errors.len() > 32 {
            self.pending_logged_errors.pop_front();
        }
    }

    fn cancel_active_test(&mut self) {
        self.test_generation = self.test_generation.wrapping_add(1);
        if let Some(test) = self.active_test.take() {
            test.cancel.store(true, Ordering::Release);
        }
        self.testing = false;
        self.pending_test = false;
    }

    fn clear_stale_test_status(&mut self) {
        if matches!(self.status, S3Text::Phrase("msg.4260da7964c44af2")) {
            self.status.clear();
        }
    }

    fn record_lifecycle(&mut self, details: String) {
        if details.trim().is_empty() {
            return;
        }
        let (profile, endpoint) = self.current_error_context();
        self.pending_lifecycle_logs.push_back(LoggedS3Error {
            profile,
            endpoint,
            details,
        });
        while self.pending_lifecycle_logs.len() > 64 {
            self.pending_lifecycle_logs.pop_front();
        }
    }

    pub(crate) fn collect_errors(&mut self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::Protocol::S3;
        while let Some(item) = self.pending_lifecycle_logs.pop_front() {
            journal.record_raw(S3, &item.profile, &item.endpoint, &item.details);
        }
        while let Some(item) = self.pending_logged_errors.pop_front() {
            journal.record(S3, &item.profile, &item.endpoint, &item.details);
        }
    }

    fn credential_key(&self) -> String {
        let name = self.profile_name.trim();
        let group = self.profile_group.trim();
        let region = normalize_s3_region(&self.region);
        let bucket = self.direct_bucket.trim();
        let endpoint = normalize_endpoint_for_key(&self.endpoint_url);
        let matches_profile = |profile: &Profile| {
            profile.name.trim() == name
                && profile.group.trim() == group
                && normalize_s3_region(&profile.region) == region
                && profile.bucket.trim() == bucket
                && normalize_endpoint_for_key(&profile.endpoint_url) == endpoint
        };
        let credential_name = self
            .editing_index
            .and_then(|idx| self.saved.profiles.get(idx))
            .filter(|profile| matches_profile(profile))
            .or_else(|| {
                self.saved
                    .profiles
                    .iter()
                    .find(|profile| matches_profile(profile))
            })
            .and_then(|profile| profile.credential_name.as_deref());
        s3_credential_key(&region, bucket, group, credential_name, name, &endpoint)
    }

    pub(crate) fn saved_launch_pending(&self) -> bool {
        self.vault_state.connect || self.pending_proxy_vault.is_some()
    }

    pub(crate) fn connect_saved(&mut self) {
        if !crate::enterprise_policy::current().allow_s3 {
            self.vault_state.connect = false;
            self.error = S3Text::Phrase("msg.596ebff47c93b467");
            self.error_is_local = true;
            return;
        }
        self.pending_test = false;
        self.vault_state.arm_connect();
    }

    pub(crate) fn fill_saved(&mut self, key: &str, credentials: &crate::vault::Credentials) {
        if let Some((proxy_key, _)) = &self.pending_proxy_vault {
            if proxy_key == key {
                self.pending_proxy_vault = None;
            }
        }
        if self.visible && self.credential_key() == key {
            if !self.vault_state.fill(key, credentials, &mut self.secret) {
                return;
            }
            self.access_key = credentials.passphrase.clone();
            *self.token = credentials.gateway_password.clone();
            self.vault_autofilled = !self.secret.is_empty() || !self.access_key.is_empty();
        }
    }

    fn effective_region_for_proxy(&self) -> String {
        let normalized = normalize_s3_region(&self.region);
        if normalized.is_empty() && !self.endpoint_url.trim().is_empty() {
            "us-east-1".to_owned()
        } else {
            normalized
        }
    }

    pub(crate) fn process_vault(&mut self, vault: &mut crate::vault::Manager) {
        if let Some((old_key, new_key, label, clone_source)) = self.pending_key_migration.take() {
            vault.offer_key_migration(old_key, new_key, label, clone_source);
        }
        let key = self.credential_key();
        self.vault_can_supply_keys = (vault.is_unlocked() && vault.has_key(&key))
            || (!vault.is_unlocked() && vault.may_have_vault());
        if self.vault_state.load {
            self.access_key.zeroize();
            self.secret.zeroize();
            self.token.zeroize();
            self.vault_autofilled = false;
        }
        if !self.vault_autofilled {
            self.vault_state.mark_manual();
        }
        if self.vault_autofilled && self.vault_state.identity_changed(&key) {
            self.access_key.zeroize();
            self.token.zeroize();
            self.vault_autofilled = false;
        }
        let saving = self.vault_state.save;
        let requested = self.vault_state.prepare_without_store(
            vault,
            self.visible,
            key.clone(),
            &mut self.secret,
        );
        if saving && !self.access_key.trim().is_empty() && !self.secret.is_empty() {
            vault.store_exact(
                key.clone(),
                format!("S3 · {}", self.profile_name.trim()),
                crate::vault::Credentials {
                    password: self.secret.to_string(),
                    passphrase: self.access_key.trim().to_owned(),
                    gateway_password: self.token.to_string(),
                },
            );
        }
        let mut launch_ready = requested;
        if let Some((_, epoch)) = &self.pending_proxy_vault {
            if !self.visible || vault.cancellation_epoch() != *epoch {
                self.pending_proxy_vault = None;
                self.pending_test = false;
            } else if crate::network_proxy::credentials_ready() {
                self.pending_proxy_vault = None;
                launch_ready = true;
            }
        }
        if launch_ready {
            let effective_region = self.effective_region_for_proxy();
            let uses_proxy = crate::network_proxy::connection_uses_proxy_for_s3(
                &self.endpoint_url,
                &effective_region,
                &self.direct_bucket,
            );
            if uses_proxy && !crate::network_proxy::credentials_ready() {
                if !vault.is_unlocked() && vault.may_have_vault() {
                    if let Some(proxy_key) = crate::network_proxy::connection_vault_key() {
                        vault.request_key(proxy_key.clone());
                        self.pending_proxy_vault = Some((proxy_key, vault.cancellation_epoch()));
                        return;
                    }
                } else if crate::network_proxy::connection_vault_load_pending(vault) {
                    if let Some(proxy_key) = crate::network_proxy::connection_vault_key() {
                        self.pending_proxy_vault = Some((proxy_key, vault.cancellation_epoch()));
                        return;
                    }
                }
                self.pending_test = false;
                self.error = S3Text::Phrase("msg.7f059ac080457cf7");
                self.error_is_local = true;
                return;
            }
            if self.pending_test {
                self.pending_test = false;
                self.start_test_connection();
            } else {
                self.connect();
            }
        }
    }

    pub(crate) fn transfer_profiles(&self) -> &[Profile] {
        &self.saved.profiles
    }

    pub(crate) fn append_transferred_profiles(&mut self, profiles: Vec<Profile>) {
        self.saved.profiles.extend(profiles);
        let (snapshot, result) =
            crate::storage::JsonSnapshot::load::<Vec<Profile>>("s3-profiles.json");
        if result.is_ok() {
            self.saved.snapshot = snapshot;
        }
        self.saved.error = None;
    }

    pub fn saved_entries(&self) -> Vec<crate::saved_connections::Entry> {
        self.saved
            .profiles
            .iter()
            .enumerate()
            .map(|(index, p)| {
                crate::saved_connections::entry(
                    crate::saved_connections::Kind::S3,
                    index,
                    p,
                    format!("{} · {}", p.region, p.bucket),
                )
            })
            .collect()
    }

    fn parse_endpoint_host_port(endpoint_url: &str) -> Option<(String, u16)> {
        let raw = endpoint_url.trim();
        if raw.is_empty() {
            return None;
        }
        let (default_port, rest) = if let Some(after) = raw.strip_prefix("http://") {
            (80_u16, after)
        } else if let Some(after) = raw.strip_prefix("https://") {
            (443_u16, after)
        } else if let Some(idx) = raw.find("://") {
            let scheme = &raw[..idx];
            let default = if scheme.eq_ignore_ascii_case("http") {
                80
            } else {
                443
            };
            (default, &raw[idx + 3..])
        } else {
            (443_u16, raw)
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("").trim();
        let host_port = authority
            .rsplit_once('@')
            .map(|(_, right)| right)
            .unwrap_or(authority)
            .trim();
        if host_port.is_empty() {
            return None;
        }
        if let Some(after_bracket) = host_port.strip_prefix('[') {
            let (host, tail) = after_bracket.split_once(']')?;
            let host = host.trim();
            if host.is_empty() {
                return None;
            }
            let port = tail
                .strip_prefix(':')
                .and_then(|p| p.trim().parse::<u16>().ok())
                .filter(|&p| p != 0)
                .unwrap_or(default_port);
            return Some((host.to_owned(), port));
        }
        if host_port.bytes().filter(|&b| b == b':').count() == 1 {
            if let Some((host, port_str)) = host_port.rsplit_once(':') {
                let host = host.trim();
                if !host.is_empty() {
                    if let Ok(port) = port_str.trim().parse::<u16>() {
                        return Some((
                            host.to_owned(),
                            if port != 0 { port } else { default_port },
                        ));
                    }
                }
            }
        }
        Some((host_port.to_owned(), default_port))
    }

    fn profile_reachability_endpoint(profile: &Profile) -> Option<(String, u16)> {
        if let Some(endpoint) = Self::parse_endpoint_host_port(&profile.endpoint_url) {
            return Some(endpoint);
        }
        let region = profile.region.trim();
        if region.is_empty() {
            return None;
        }
        Some((format!("s3.{region}.amazonaws.com"), 443))
    }

    pub(crate) fn saved_endpoint(&self, index: usize) -> Option<(String, u16)> {
        self.saved
            .profiles
            .get(index)
            .and_then(Self::profile_reachability_endpoint)
    }

    pub(crate) fn reachability_endpoints(&self) -> Vec<(String, u16)> {
        self.saved
            .profiles
            .iter()
            .filter_map(Self::profile_reachability_endpoint)
            .collect()
    }

    pub fn open_new_connection_form(&mut self, ctx: &egui::Context) {
        self.visible = true;
        self.pending_focus = true;
        crate::ui_dialogs::Window::new(S3_WINDOW_TITLE).focus_existing(ctx);
        if self.connection.is_none() && !self.connecting {
            self.cancel_active_test();
            self.apply_pending_peer_reload();
            self.editing_index = None;
            self.editing_original = None;
            self.profile_name.clear();
            self.profile_group.clear();
            self.region.clear();
            self.direct_bucket.clear();
            self.endpoint_url.clear();
            self.force_path_style = false;
            self.access_key.zeroize();
            self.secret.zeroize();
            self.token.zeroize();
            self.vault_autofilled = false;
            self.vault_state = Default::default();
            self.pending_proxy_vault = None;
            self.pending_test = false;
            self.error.clear();
            self.error_is_local = false;
            self.status.clear();
            Self::clear_secret_inputs(ctx);
        }
    }

    pub(crate) fn set_draft_group(&mut self, group: &str) {
        self.profile_group = group.to_owned();
    }

    pub fn edit_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<()> {
        anyhow::ensure!(
            crate::enterprise_policy::current().allow_s3,
            upload::UploadPhrase("msg.596ebff47c93b467")
        );
        self.visible = true;
        self.pending_focus = true;
        anyhow::ensure!(
            self.connection.is_none() && !self.connecting,
            upload::UploadPhrase("msg.31faa2b2e0e44dd0")
        );
        self.apply_pending_peer_reload();
        let p = crate::saved_connections::checked(&self.saved.profiles, entry)?;
        self.cancel_active_test();
        self.editing_index = Some(entry.index);
        self.editing_original = Some(p.clone());
        self.profile_name = p.name;
        self.profile_group = p.group;
        self.region = p.region;
        self.direct_bucket = p.bucket;
        self.endpoint_url = p.endpoint_url;
        self.force_path_style = p.force_path_style;
        self.vault_state = Default::default();
        self.vault_autofilled = false;
        self.pending_proxy_vault = None;
        self.pending_test = false;
        self.access_key.zeroize();
        self.secret.zeroize();
        self.token.zeroize();
        self.error.clear();
        self.error_is_local = false;
        self.status.clear();
        Ok(())
    }

    pub(crate) fn duplicate_saved(
        &mut self,
        entry: &crate::saved_connections::Entry,
    ) -> Result<crate::saved_connections::Entry> {
        let (mut profiles, duplicate) =
            crate::saved_connections::duplicate_profiles(&self.saved.profiles, entry)?;
        let profile = &mut profiles[duplicate.index];
        if profile.credential_name.is_none() {
            profile.credential_name = Some(entry.name.clone());
        }
        let duplicate = crate::saved_connections::entry(
            duplicate.kind,
            duplicate.index,
            profile,
            duplicate.detail,
        );
        self.saved.snapshot.save("s3-profiles.json", &profiles)?;
        self.saved.profiles = profiles;
        self.saved.error = None;
        Ok(duplicate)
    }

    pub fn remove_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<()> {
        let _ = crate::saved_connections::checked(&self.saved.profiles, entry)?;
        let mut profiles = self.saved.profiles.clone();
        profiles.remove(entry.index);
        self.saved.snapshot.save("s3-profiles.json", &profiles)?;
        self.saved.profiles = profiles;
        self.saved.error = None;
        self.editing_index = match self.editing_index {
            Some(idx) if idx == entry.index => {
                self.editing_original = None;
                None
            }
            Some(idx) if idx > entry.index => Some(idx - 1),
            other => other,
        };
        Ok(())
    }

    fn is_dirty(&self) -> bool {
        let manual_secret_entered = !self.vault_autofilled
            && (!self.access_key.trim().is_empty()
                || !self.secret.is_empty()
                || !self.token.is_empty());
        if let Some(existing) = self
            .editing_index
            .and_then(|idx| self.saved.profiles.get(idx))
        {
            existing.name.trim() != self.profile_name.trim()
                || existing.group.trim() != self.profile_group.trim()
                || normalize_s3_region(&existing.region) != normalize_s3_region(&self.region)
                || existing.bucket.trim() != self.direct_bucket.trim()
                || normalize_endpoint_for_key(&existing.endpoint_url)
                    != normalize_endpoint_for_key(&self.endpoint_url)
                || existing.force_path_style != self.force_path_style
                || manual_secret_entered
        } else {
            !self.profile_name.trim().is_empty()
        }
    }

    fn draft_is_valid_for_save(&self) -> bool {
        !self.saved.snapshot.is_blocked()
            && !self.profile_name.trim().is_empty()
            && (!self.region.trim().is_empty() || !self.endpoint_url.trim().is_empty())
    }

    fn save_profile(&mut self) -> Result<()> {
        if self.saved.snapshot.is_blocked() {
            if let Some(error) = &self.saved.error {
                return Err(anyhow::Error::new(error.clone()));
            }
            anyhow::bail!(crate::i18n::text("msg.ff608b8147525391"));
        }
        let name = self.profile_name.trim().to_owned();
        let group = self.profile_group.trim().to_owned();
        let bucket = self.direct_bucket.trim().to_owned();
        let airgapped = crate::enterprise_policy::current().is_airgapped();
        let endpoint_url =
            validate_custom_s3_endpoint(&self.endpoint_url, airgapped)?.unwrap_or_default();
        let region = validate_s3_region(&self.region, !endpoint_url.is_empty())?;
        let force_path_style = self.force_path_style;
        anyhow::ensure!(!name.is_empty(), upload::UploadPhrase("msg.be6e502c9ef15a0d"));
        let mut profile = Profile {
            name: name.clone(),
            group: group.clone(),
            region: region.clone(),
            bucket: bucket.clone(),
            credential_name: None,
            endpoint_url: endpoint_url.clone(),
            force_path_style,
        };
        let mut profiles = self.saved.profiles.clone();
        let target_index = self.editing_index.filter(|&idx| idx < profiles.len());
        if let Some(conflict_idx) = profiles
            .iter()
            .position(|p| p.name.trim() == profile.name && p.group.trim() == profile.group)
        {
            if target_index != Some(conflict_idx) {
                anyhow::bail!(upload::UploadPhrase("msg.484c8effa11f0725"));
            }
        }
        let old_profile = target_index.map(|idx| profiles[idx].clone());
        let saved_index = if let Some(idx) = target_index {
            let existing = &mut profiles[idx];
            let scope_matches = existing.group.trim() == profile.group
                && normalize_s3_region(&existing.region) == profile.region
                && existing.bucket.trim() == profile.bucket
                && normalize_endpoint_for_key(&existing.endpoint_url)
                    == normalize_endpoint_for_key(&profile.endpoint_url);
            if scope_matches && (self.secret.is_empty() || self.vault_autofilled) {
                profile.credential_name.clone_from(&existing.credential_name);
            }
            *existing = profile.clone();
            idx
        } else {
            profiles.push(profile.clone());
            profiles.len() - 1
        };
        self.saved.snapshot.save("s3-profiles.json", &profiles)?;
        self.saved.profiles = profiles;
        self.saved.error = None;
        self.editing_index = Some(saved_index);
        self.editing_original = Some(profile.clone());
        self.profile_name = name;
        self.profile_group = group;
        self.region = region;
        self.direct_bucket = bucket;
        self.endpoint_url = endpoint_url;
        self.force_path_style = force_path_style;
        if let Some(old) = old_profile {
            let old_key = old.credential_key();
            let new_key = profile.credential_key();
            if old_key != new_key && self.secret.is_empty() {
                let clone_source = self
                    .saved
                    .profiles
                    .iter()
                    .enumerate()
                    .any(|(i, p)| i != saved_index && p.credential_key() == old_key);
                self.pending_key_migration = Some((
                    old_key,
                    new_key,
                    format!("S3 · {}", self.profile_name),
                    clone_source,
                ));
            }
        }
        Ok(())
    }

    fn validated_connect_params(
        &mut self,
    ) -> Result<(String, Option<String>, bool, String, Zeroizing<String>, Zeroizing<String>)> {
        anyhow::ensure!(
            crate::enterprise_policy::current().allow_s3,
            upload::UploadPhrase("msg.596ebff47c93b467")
        );
        let airgapped = crate::enterprise_policy::current().is_airgapped();
        let custom_endpoint = validate_custom_s3_endpoint(&self.endpoint_url, airgapped)?;
        let region = validate_s3_region(&self.region, custom_endpoint.is_some())?;
        anyhow::ensure!(
            !self.access_key.trim().is_empty() && !self.secret.is_empty(),
            upload::UploadPhrase("msg.5f208d2e1d2a29cf")
        );
        let access_key = self.access_key.trim().to_owned();
        let secret = Zeroizing::new(self.secret.as_str().to_owned());
        let token = Zeroizing::new(self.token.as_str().to_owned());
        Ok((
            region,
            custom_endpoint,
            self.force_path_style,
            access_key,
            secret,
            token,
        ))
    }

    fn start_test_connection(&mut self) {
        self.cancel_active_test();
        self.error.clear();
        self.error_is_local = false;
        self.status.clear();
        let (region, custom_endpoint, force_path_style, access_key, secret, token) =
            match self.validated_connect_params() {
                Ok(params) => params,
                Err(error) => {
                    self.error = S3Text::Error(error);
                    self.error_is_local = true;
                    return;
                }
            };
        let bucket = self.direct_bucket.trim().to_owned();
        let (profile_id, endpoint_context) = self.current_error_context();
        let generation = self.test_generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::channel();
        let send = crate::ui_widgets::WakeSender::new(tx);
        match thread::Builder::new()
            .name("codebase-s3-test".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = send.send(S3TestReply {
                            generation,
                            outcome: Err(error.into()),
                        });
                        return;
                    }
                };
                let credentials = Credentials::new(
                    access_key,
                    secret.as_str().to_owned(),
                    (!token.is_empty()).then(|| token.as_str().to_owned()),
                    None,
                    "QUASAR",
                );
                drop(secret);
                drop(token);
                let _guard = runtime.enter();
                let outcome = runtime.block_on(async {
                    let probe_fut = async {
                        let mut active = None;
                        let allow_redirect = custom_endpoint.is_none();
                        let run_probe = |client: &Client, allow_redirect: bool| {
                            let client = client.clone();
                            let bucket = bucket.clone();
                            async move {
                                if bucket.is_empty() {
                                    tokio::time::timeout(
                                        Duration::from_secs(20),
                                        client.list_buckets().max_buckets(1).send(),
                                    )
                                    .await
                                    .context(upload::UploadPhrase("msg.8dea275e065d486b"))?
                                    .map_err(|err| {
                                        upload::sdk_error_to_anyhow(
                                            err,
                                            "msg.e87e11e5b93da9a9",
                                            false,
                                        )
                                    })?;
                                } else {
                                    tokio::time::timeout(
                                        Duration::from_secs(20),
                                        client.head_bucket().bucket(&bucket).send(),
                                    )
                                    .await
                                    .context(upload::UploadPhrase("msg.8dea275e065d486b"))?
                                    .map_err(|err| {
                                        upload::sdk_error_to_anyhow(
                                            err,
                                            "msg.446735b44ef67b82",
                                            allow_redirect,
                                        )
                                    })?;
                                }
                                Ok::<(), anyhow::Error>(())
                            }
                        };
                        let (client, bridge) = ensure_active_client(
                            &mut active,
                            &region,
                            &bucket,
                            &credentials,
                            custom_endpoint.as_deref(),
                            force_path_style,
                        )?;
                        if let Some(bridge) = bridge {
                            let _ = bridge.take_last_error();
                        }
                        match run_probe(client, allow_redirect).await {
                            Ok(()) => Ok(()),
                            Err(error) => {
                                if allow_redirect {
                                    if let Some(redirect) =
                                        error.downcast_ref::<upload::BucketRegionRedirect>()
                                    {
                                        if !redirect.region.eq_ignore_ascii_case(&region) {
                                            let next_region = redirect.region.clone();
                                            let (client, bridge) = ensure_active_client(
                                                &mut active,
                                                &next_region,
                                                &bucket,
                                                &credentials,
                                                None,
                                                force_path_style,
                                            )?;
                                            if let Some(bridge) = bridge {
                                                let _ = bridge.take_last_error();
                                            }
                                            return run_probe(client, false)
                                                .await
                                                .map_err(|err| attach_proxy_error(err, bridge));
                                        }
                                    }
                                }
                                Err(attach_proxy_error(error, bridge))
                            }
                        }
                    };
                    tokio::select! {
                        biased;
                        _ = wait_cancel_flag(&worker_cancel) => None,
                        res = probe_fut => Some(res),
                    }
                });
                if let Some(outcome) = outcome {
                    if !worker_cancel.load(Ordering::Acquire) {
                        let _ = send.send(S3TestReply {
                            generation,
                            outcome,
                        });
                    }
                }
            }) {
            Ok(_) => {
                self.active_test = Some(PendingS3Test {
                    generation,
                    profile_id,
                    endpoint_context,
                    cancel,
                    receiver: rx,
                });
                self.testing = true;
            }
            Err(error) => {
                let text = error.to_string();
                self.record_network_error_with_context(profile_id, endpoint_context, text.clone());
                self.error = S3Text::Spawn(text);
                self.error_is_local = false;
            }
        }
    }

    fn connect(&mut self) {
        self.connection_generation = self.connection_generation.wrapping_add(1);
        self.picker = None;
        self.cancel_active_test();
        self.error.clear();
        self.error_is_local = false;
        self.status.clear();
        let (region, custom_endpoint, force_path_style, access_key, secret, token) =
            match self.validated_connect_params() {
                Ok(params) => params,
                Err(error) => {
                    self.error = S3Text::Error(error);
                    self.error_is_local = true;
                    return;
                }
            };
        self.region = region.clone();
        let (requests, receive) = mpsc::sync_channel::<Work>(1);
        let (tx, results) = mpsc::channel();
        let send = crate::ui_widgets::WakeSender::new(tx);
        match thread::Builder::new()
            .name("codebase-s3".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let runtime = match runtime {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = send.send(Err(error.into()));
                        return;
                    }
                };
                let mut credentials = Credentials::new(
                    access_key,
                    secret.as_str().to_owned(),
                    (!token.is_empty()).then(|| token.as_str().to_owned()),
                    None,
                    "QUASAR",
                );
                drop(secret);
                drop(token);
                let mut active: Option<(
                    String,
                    String,
                    Client,
                    Option<crate::network_proxy::HttpBridge>,
                )> = None;
                let allow_redirect = custom_endpoint.is_none();
                for request in receive {
                    if let Work::RefreshCredentials {
                        access_key,
                        secret,
                        token,
                    } = request
                    {
                        credentials = Credentials::new(
                            access_key,
                            secret.as_str().to_owned(),
                            (!token.is_empty()).then(|| token.as_str().to_owned()),
                            None,
                            "QUASAR",
                        );
                        active = None;
                        if send.send(Ok(Update::CredentialsRefreshed)).is_err() {
                            break;
                        }
                        continue;
                    }
                    let _runtime = runtime.enter();
                    if let Work::Upload { progress, .. } = &request {
                        if progress
                            .upload_start
                            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                            .is_err()
                        {
                            if send.send(Ok(Update::Uploaded(None))).is_err() {
                                break;
                            }
                            continue;
                        }
                    }
                    let req_region = request.region().to_owned();
                    let req_bucket = request.bucket().to_owned();
                    let result = runtime.block_on(async {
                        let (client, bridge) = ensure_active_client(
                            &mut active,
                            &req_region,
                            &req_bucket,
                            &credentials,
                            custom_endpoint.as_deref(),
                            force_path_style,
                        )?;
                        if let Some(bridge) = bridge {
                            let _ = bridge.take_last_error();
                        }
                        match execute_work(
                            client,
                            &request,
                            custom_endpoint.is_some(),
                            allow_redirect,
                        )
                        .await
                        {
                            Ok(update) => Ok(update),
                            Err(error) => {
                                if allow_redirect {
                                    if let Some(redirect) =
                                        error.downcast_ref::<upload::BucketRegionRedirect>()
                                    {
                                        if !redirect.region.eq_ignore_ascii_case(&req_region) {
                                            let next_region = redirect.region.clone();
                                            let (client, bridge) = ensure_active_client(
                                                &mut active,
                                                &next_region,
                                                &req_bucket,
                                                &credentials,
                                                None,
                                                force_path_style,
                                            )?;
                                            if let Some(bridge) = bridge {
                                                let _ = bridge.take_last_error();
                                            }
                                            return match execute_work(client, &request, false, false)
                                                .await
                                            {
                                                Ok(inner) => {
                                                    let updated = match inner {
                                                        Update::Page { page, .. } => Update::Page {
                                                            page,
                                                            resolved_region: Some(
                                                                next_region.clone(),
                                                            ),
                                                        },
                                                        Update::ConfirmOverwrite {
                                                            bucket,
                                                            prefix,
                                                            path,
                                                            key,
                                                            ..
                                                        } => Update::ConfirmOverwrite {
                                                            bucket,
                                                            region: next_region.clone(),
                                                            prefix,
                                                            path,
                                                            key,
                                                        },
                                                        Update::PrefixAlreadyExists {
                                                            bucket,
                                                            name,
                                                            key,
                                                            ..
                                                        } => Update::PrefixAlreadyExists {
                                                            bucket,
                                                            region: next_region.clone(),
                                                            name,
                                                            key,
                                                        },
                                                        other => other,
                                                    };
                                                    Ok(Update::RegionResolved {
                                                        bucket: req_bucket.clone(),
                                                        region: next_region,
                                                        inner: Box::new(updated),
                                                    })
                                                }
                                                Err(retry_err) => {
                                                    Err(attach_proxy_error(retry_err, bridge))
                                                }
                                            };
                                        }
                                    }
                                }
                                Err(attach_proxy_error(error, bridge))
                            }
                        }
                    });
                    if send.send(result).is_err() {
                        break;
                    }
                }
            }) {
            Ok(_) => {
                self.connection = Some(Connection { requests, results });
                self.connecting = true;
                let bucket = self.direct_bucket.trim().to_owned();
                let target_desc = if bucket.is_empty() {
                    format!("Connecting S3 (region={region})")
                } else {
                    format!("Connecting S3 bucket={bucket} (region={region})")
                };
                self.record_lifecycle(target_desc);
                let location = if bucket.is_empty() {
                    Location::Buckets { region }
                } else {
                    Location::Objects {
                        bucket,
                        region,
                        prefix: String::new(),
                    }
                };
                self.request(location, None);
            }
            Err(error) => {
                let text = error.to_string();
                self.record_network_error(text.clone());
                self.error = S3Text::Spawn(text);
                self.error_is_local = false;
            }
        }
    }

    fn request(&mut self, location: Location, token: Option<String>) {
        self.request_with_error_policy(location, token, false);
    }

    fn request_with_error_policy(
        &mut self,
        location: Location,
        token: Option<String>,
        preserve_error: bool,
    ) {
        if self.loading {
            return;
        }
        let Some(connection) = &self.connection else {
            return;
        };
        match connection.requests.try_send(Work::Page(Request {
            location: location.clone(),
            token: token.clone(),
        })) {
            Ok(()) => {
                self.last_requested = Some(location.clone());
                self.pending = Some(Request { location, token });
                self.loading = true;
                if !preserve_error {
                    self.error.clear();
                    self.error_is_local = false;
                }
            }
            Err(_) => {
                if !preserve_error {
                    self.error = S3Text::Phrase("msg.5dc265b839104c82");
                    self.error_is_local = false;
                }
            }
        }
    }

    fn dispatch_simple_work(&mut self, work: Work) {
        if self.loading {
            return;
        }
        let Some(connection) = &self.connection else {
            return;
        };
        match connection.requests.try_send(work) {
            Ok(()) => {
                self.loading = true;
                self.error.clear();
                self.error_is_local = false;
                self.status.clear();
            }
            Err(_) => {
                self.error = S3Text::Phrase("msg.5dc265b839104c82");
                self.error_is_local = false;
            }
        }
    }

    fn can_load_more(&self) -> bool {
        !self.loading && self.picker.is_none()
    }

    fn start_transfer(
        &mut self,
        kind: TransferKind,
        operation: impl FnOnce(Arc<Transfer>) -> Work,
    ) {
        self.start_transfer_with_error_policy(kind, false, operation);
    }

    fn start_transfer_with_error_policy(
        &mut self,
        kind: TransferKind,
        preserve_error: bool,
        operation: impl FnOnce(Arc<Transfer>) -> Work,
    ) {
        if self.loading {
            return;
        }
        let Some(connection) = &self.connection else {
            return;
        };
        let progress = Arc::new(Transfer::new(kind));
        match connection.requests.try_send(operation(progress.clone())) {
            Ok(()) => {
                self.transfer = Some(progress);
                self.loading = true;
                if !preserve_error {
                    self.error.clear();
                    self.error_is_local = false;
                }
                self.status.clear();
            }
            Err(_) => {
                if !preserve_error {
                    self.error = S3Text::Phrase("msg.5dc265b839104c82");
                    self.error_is_local = false;
                }
            }
        }
    }

    fn start_next_queued_upload(&mut self) -> bool {
        self.start_next_queued_upload_with_error_policy(false)
    }

    fn start_next_queued_upload_with_error_policy(&mut self, preserve_error: bool) -> bool {
        let Some(path) = self.upload_queue.pop_front() else {
            self.upload_batch_current_file = None;
            return false;
        };
        let Some(Location::Objects {
            bucket,
            region,
            prefix,
        }) = self
            .upload_batch
            .as_ref()
            .map(|batch| batch.location.clone())
            .or_else(|| self.location.clone())
        else {
            self.upload_queue.clear();
            self.upload_batch = None;
            self.upload_batch_current_file = None;
            return false;
        };
        self.upload_batch_current_file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| Some(path.display().to_string()));
        if let Some(batch) = &mut self.upload_batch {
            batch.index = batch.index.saturating_add(1);
        }
        self.start_transfer_with_error_policy(
            TransferKind::Upload,
            preserve_error,
            move |progress| Work::Upload {
                bucket,
                region,
                prefix,
                path,
                overwrite_confirmed: false,
                progress,
            },
        );
        true
    }

    fn finish_upload_batch(&mut self, single_success_key: Option<String>, preserve_error: bool) {
        let failed = std::mem::take(&mut self.upload_batch_failed);
        let failed_items = std::mem::take(&mut self.upload_batch_failed_items);
        self.upload_batch_current_file = None;
        let Some(batch) = self.upload_batch.take() else {
            if let Some(key) = single_success_key {
                self.status = S3Text::Uploaded(key);
                if let Some(location) = self.location.clone() {
                    self.request_with_error_policy(location, None, preserve_error);
                }
            } else {
                self.status = S3Text::Phrase("msg.588c29cbe7b88ba2");
            }
            return;
        };
        if failed > 0 {
            self.status = S3Text::UploadSummaryWithFailures {
                succeeded: batch.succeeded,
                skipped: batch.skipped,
                cancelled: batch.cancelled,
                failed,
                failed_items,
            };
        } else if batch.total <= 1
            && batch.succeeded == 1
            && batch.skipped == 0
            && batch.cancelled == 0
        {
            if let Some(key) = single_success_key {
                self.status = S3Text::Uploaded(key);
            } else {
                self.status = S3Text::UploadSummary {
                    succeeded: batch.succeeded,
                    skipped: batch.skipped,
                    cancelled: batch.cancelled,
                };
            }
        } else if batch.total <= 1
            && batch.succeeded == 0
            && batch.skipped == 0
            && batch.cancelled > 0
        {
            self.status = S3Text::Phrase("msg.588c29cbe7b88ba2");
        } else {
            self.status = S3Text::UploadSummary {
                succeeded: batch.succeeded,
                skipped: batch.skipped,
                cancelled: batch.cancelled,
            };
        }
        if self.location.as_ref() == Some(&batch.location) {
            self.request_with_error_policy(batch.location, None, preserve_error);
        }
    }

    fn apply_resolved_region(&mut self, target_bucket: &str, actual_region: &str) {
        if target_bucket.is_empty() || actual_region.is_empty() {
            return;
        }
        if let Some(Location::Objects { bucket, region, .. }) = &mut self.location {
            if bucket == target_bucket {
                *region = actual_region.to_owned();
            }
        }
        if let Some(Location::Objects { bucket, region, .. }) = &mut self.last_requested {
            if bucket == target_bucket {
                *region = actual_region.to_owned();
            }
        }
        if let Some(Request {
            location: Location::Objects { bucket, region, .. },
            ..
        }) = &mut self.pending
        {
            if bucket == target_bucket {
                *region = actual_region.to_owned();
            }
        }
        if let Some(batch) = &mut self.upload_batch {
            if let Location::Objects { bucket, region, .. } = &mut batch.location {
                if bucket == target_bucket {
                    *region = actual_region.to_owned();
                }
            }
        }
        for row in &mut self.rows {
            if let Row::Bucket { name, region } = row {
                if name == target_bucket {
                    *region = Some(actual_region.to_owned());
                }
            }
        }
    }

    fn open_refresh_token_modal(&mut self) {
        self.refresh_token_modal_open = true;
        self.refresh_access_key = self.access_key.clone();
        self.refresh_secret.zeroize();
        self.refresh_token.zeroize();
        self.refresh_retry_location = self.location.clone().or_else(|| self.last_requested.clone());
    }

    fn handle_update(&mut self, update: Update) {
        match update {
            Update::RegionResolved {
                bucket,
                region,
                inner,
            } => {
                self.apply_resolved_region(&bucket, &region);
                self.handle_update(*inner);
            }
            Update::Page {
                page,
                resolved_region,
            } => {
                let was_connecting = self.connecting;
                self.connecting = false;
                if was_connecting {
                    self.record_lifecycle("Connected to S3".into());
                }
                if let Some(mut request) = self.pending.take() {
                    if let Some(actual_region) = resolved_region {
                        if let Location::Objects { bucket, region, .. } = &mut request.location {
                            let bucket_name = bucket.clone();
                            *region = actual_region.clone();
                            self.apply_resolved_region(&bucket_name, &actual_region);
                        }
                    }
                    if request.token.is_none() {
                        self.rows.clear();
                        self.cursor = Default::default();
                        self.selected_row_key = None;
                        self.filter_query.clear();
                        self.last_filter_query.clear();
                        self.list_scroll_offset = 0.0;
                        self.last_rendered_range = 0..0;
                    }
                    self.location = Some(request.location);
                }
                self.rows.extend(page.rows);
                self.next = page.next;
                self.loading = false;
            }
            Update::Downloaded(path) => {
                self.transfer = None;
                self.loading = false;
                self.status =
                    path.map_or(S3Text::Phrase("msg.550e2328356a8e3c"), S3Text::Downloaded);
            }
            Update::Uploaded(key) => {
                self.transfer = None;
                self.loading = false;
                let preserve_error = self.upload_batch_failed > 0;
                if let Some(key) = key {
                    if let Some(batch) = &mut self.upload_batch {
                        batch.succeeded = batch.succeeded.saturating_add(1);
                    }
                    if !self.start_next_queued_upload_with_error_policy(preserve_error) {
                        self.finish_upload_batch(Some(key), preserve_error);
                    } else {
                        self.status = S3Text::Uploaded(key);
                    }
                } else {
                    let remaining = self.upload_queue.len().saturating_add(1);
                    self.upload_queue.clear();
                    if let Some(batch) = &mut self.upload_batch {
                        batch.cancelled = batch.cancelled.saturating_add(remaining);
                    }
                    self.finish_upload_batch(None, preserve_error);
                }
            }
            Update::ConfirmOverwrite {
                bucket,
                region,
                prefix,
                path,
                key,
            } => {
                self.transfer = None;
                self.loading = false;
                self.confirm_overwrite = Some(PendingOverwrite {
                    bucket,
                    region,
                    prefix,
                    path,
                    key,
                });
            }
            Update::PrefixCreated(name) => {
                self.loading = false;
                self.status = S3Text::PrefixCreated(name);
                if let Some(location) = self.location.clone() {
                    self.request(location, None);
                }
            }
            Update::PrefixAlreadyExists {
                bucket,
                region,
                name,
                key,
            } => {
                self.loading = false;
                self.confirm_prefix_exists = Some(PendingPrefixExists {
                    bucket,
                    region,
                    name,
                    key,
                });
            }
            Update::ObjectDeleted(key) => {
                self.loading = false;
                self.status = S3Text::ObjectDeleted(key);
                if let Some(location) = self.location.clone() {
                    self.request(location, None);
                }
            }
            Update::CredentialsRefreshed => {
                self.loading = false;
                self.error.clear();
                self.error_is_local = false;
                self.record_lifecycle("Refreshed S3 STS credentials".into());
                if let Some(location) = self.refresh_retry_location.take() {
                    self.request(location, None);
                }
            }
        }
    }

    fn poll(&mut self) {
        if let Some(test) = &self.active_test {
            match test.receiver.try_recv() {
                Ok(reply) => {
                    let expected_gen = self.test_generation;
                    let Some(test) = self.active_test.take() else {
                        return;
                    };
                    self.testing = false;
                    if !test.cancel.load(Ordering::Acquire)
                        && test.generation == expected_gen
                        && reply.generation == expected_gen
                    {
                        match reply.outcome {
                            Ok(()) => {
                                self.error.clear();
                                self.error_is_local = false;
                                self.status = S3Text::Phrase("msg.4260da7964c44af2");
                            }
                            Err(error) => {
                                let text = format!("{error:#}");
                                self.record_network_error_with_context(
                                    test.profile_id,
                                    test.endpoint_context,
                                    text,
                                );
                                self.error = S3Text::Error(error);
                                self.error_is_local = false;
                            }
                        }
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    let expected_gen = self.test_generation;
                    let Some(test) = self.active_test.take() else {
                        return;
                    };
                    self.testing = false;
                    if !test.cancel.load(Ordering::Acquire) && test.generation == expected_gen {
                        let msg = crate::i18n::text("msg.054f295eccb5bf2c").to_owned();
                        self.record_network_error_with_context(
                            test.profile_id,
                            test.endpoint_context,
                            msg,
                        );
                        self.error = S3Text::Phrase("msg.054f295eccb5bf2c");
                        self.error_is_local = false;
                    }
                }
            }
        }
        let received = match &self.connection {
            Some(connection) => connection.results.try_recv(),
            None => return,
        };
        match received {
            Ok(Ok(update)) => {
                self.handle_update(update);
            }
            Ok(Err(error)) => {
                self.pending = None;
                self.transfer = None;
                self.loading = false;
                let text = format!("{error:#}");
                self.record_network_error(text);
                let is_expired = upload::is_expired_token_error(&error);
                if self.connecting {
                    self.connection = None;
                    self.connecting = false;
                    self.last_requested = None;
                    self.upload_queue.clear();
                    self.upload_batch = None;
                    self.upload_batch_failed = 0;
                    self.upload_batch_failed_items.clear();
                    self.upload_batch_current_file = None;
                    self.error = S3Text::Error(error);
                    self.error_is_local = false;
                } else if is_expired && self.is_browser_active() {
                    self.error = S3Text::Error(error);
                    self.error_is_local = false;
                    self.open_refresh_token_modal();
                } else if self.upload_batch.is_some() {
                    self.upload_batch_failed = self.upload_batch_failed.saturating_add(1);
                    if let Some(name) = self.upload_batch_current_file.take() {
                        if self.upload_batch_failed_items.len() < 50 {
                            self.upload_batch_failed_items.push(name);
                        }
                    }
                    self.error = S3Text::Error(error);
                    self.error_is_local = false;
                    if !self.start_next_queued_upload_with_error_policy(true) {
                        self.finish_upload_batch(None, true);
                    }
                } else {
                    self.error = S3Text::Error(error);
                    self.error_is_local = false;
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                let msg = crate::i18n::text("msg.054f295eccb5bf2c").to_owned();
                self.record_network_error(msg);
                self.disconnect();
                self.error = S3Text::Phrase("msg.054f295eccb5bf2c");
                self.error_is_local = false;
            }
        }
    }

    pub fn disconnect(&mut self) {
        let was_connected = self.connection.is_some();
        self.picker = None;
        self.connection_generation = self.connection_generation.wrapping_add(1);
        if let Some(progress) = self.transfer.take() {
            progress.cancel.store(true, Ordering::Release);
        }
        self.connection = None;
        self.connecting = false;
        self.cancel_active_test();
        if was_connected {
            self.record_lifecycle("Disconnected from S3".into());
        }
        self.loading = false;
        self.last_requested = None;
        self.pending = None;
        self.location = None;
        self.rows.clear();
        self.next = None;
        self.filter_query.clear();
        self.last_filter_query.clear();
        self.cursor = Default::default();
        self.selected_row_key = None;
        self.list_scroll_offset = 0.0;
        self.list_viewport_height = 0.0;
        self.list_row_ids.clear();
        self.last_focused_list_row_id = None;
        self.context_menu_open = false;
        self.last_rendered_range = 0..0;
        self.upload_queue.clear();
        self.upload_batch = None;
        self.upload_batch_failed = 0;
        self.upload_batch_failed_items.clear();
        self.upload_batch_current_file = None;
        self.confirm_close = false;
        self.confirm_overwrite = None;
        self.confirm_delete = None;
        self.confirm_prefix_exists = None;
        self.create_folder_open = false;
        self.create_folder_name.clear();
        self.refresh_token_modal_open = false;
        self.refresh_access_key.zeroize();
        self.refresh_secret.zeroize();
        self.refresh_token.zeroize();
        self.refresh_retry_location = None;
        self.pending_proxy_vault = None;
        self.pending_test = false;
        self.pending_troy_audit = None;
        self.status.clear();
        self.error.clear();
        self.error_is_local = false;
        if self.vault_autofilled || self.secret.is_empty() {
            self.access_key.zeroize();
            self.secret.zeroize();
            self.token.zeroize();
            self.vault_autofilled = false;
            self.vault_state = Default::default();
        }
    }

    fn clear_secret_inputs(ctx: &egui::Context) {
        crate::ui_widgets::clear_secret_text_edit_state(ctx, egui::Id::unique(S3_SECRET_FIELD_ID));
        crate::ui_widgets::clear_secret_text_edit_state(ctx, egui::Id::unique(S3_TOKEN_FIELD_ID));
        crate::ui_widgets::clear_secret_text_edit_state(
            ctx,
            egui::Id::unique(S3_REFRESH_SECRET_FIELD_ID),
        );
        crate::ui_widgets::clear_secret_text_edit_state(
            ctx,
            egui::Id::unique(S3_REFRESH_TOKEN_FIELD_ID),
        );
    }

    fn close_and_cleanup(&mut self, ctx: &egui::Context) {
        self.disconnect();
        self.access_key.zeroize();
        self.secret.zeroize();
        self.token.zeroize();
        self.vault_autofilled = false;
        self.vault_state = Default::default();
        self.editing_index = None;
        self.editing_original = None;
        self.confirm_reset_snapshot = false;
        Self::clear_secret_inputs(ctx);
        self.apply_pending_peer_reload();
        self.visible = false;
    }

    fn connection_fields(&mut self, ui: &mut egui::Ui) {
        let labels = [
            crate::i18n::text("msg.907efbd4ce48253b"),
            crate::i18n::text("msg.1da7e9372e2f45a2"),
            crate::i18n::text("msg.6c72eaac4d284f3f"),
            crate::i18n::text("msg.ec1808413ddcb0bf"),
            crate::i18n::text("msg.c89b17004def0577"),
            crate::i18n::text("msg.96e55503b3f28bf0"),
            crate::i18n::text("msg.d172b2fce8a28eb9"),
            crate::i18n::text("msg.2a373c6b850cefcf"),
        ];
        let caption_width = crate::ui_widgets::measure_caption_width(ui, &labels);
        let name_width = crate::ui_widgets::measure_caption_width(
            ui,
            &[crate::i18n::text("msg.1da7e9372e2f45a2")],
        );
        let stacked_pair = ui.available_width() < 560.0;
        let right_caption = if stacked_pair {
            caption_width
        } else {
            name_width
        };
        let profile_group = &mut self.profile_group;
        let profile_name = &mut self.profile_name;
        crate::ui_widgets::connection_pair(
            ui,
            |ui| {
                crate::ui_widgets::connection_field_with_width(
                    ui,
                    crate::i18n::text("msg.907efbd4ce48253b"),
                    caption_width,
                    |ui| {
                        crate::saved_connections::group_selector(ui, profile_group);
                    },
                );
            },
            |ui| {
                crate::ui_widgets::connection_field_with_width(
                    ui,
                    crate::i18n::text("msg.1da7e9372e2f45a2"),
                    right_caption,
                    |ui| {
                        let response = crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(profile_name).desired_width(f32::INFINITY),
                        );
                        crate::ui_dialogs::focus_first_field_if_new(ui, &response);
                    },
                );
            },
        );
        let mut fields_changed = false;
        crate::ui_widgets::connection_field_with_width(
            ui,
            crate::i18n::text("msg.6c72eaac4d284f3f"),
            caption_width,
            |ui| {
                fields_changed |= crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut self.region).desired_width(f32::INFINITY),
                )
                .changed();
            },
        );
        crate::ui_widgets::connection_field_with_width(
            ui,
            crate::i18n::text("msg.ec1808413ddcb0bf"),
            caption_width,
            |ui| {
                fields_changed |= crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut self.direct_bucket)
                        .desired_width(f32::INFINITY),
                )
                .changed();
            },
        );
        crate::ui_widgets::connection_field_with_width(
            ui,
            crate::i18n::text("msg.c89b17004def0577"),
            caption_width,
            |ui| {
                fields_changed |= crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut self.endpoint_url)
                        .hint_text("https://s3.example.com")
                        .desired_width(f32::INFINITY),
                )
                .changed();
            },
        );
        fields_changed |= ui
            .checkbox(
                &mut self.force_path_style,
                crate::i18n::text("msg.1b905880940c0ed4"),
            )
            .changed();
        crate::ui_widgets::connection_field_with_width(
            ui,
            crate::i18n::text("msg.96e55503b3f28bf0"),
            caption_width,
            |ui| {
                if crate::ui_widgets::pasteable_singleline(
                    ui,
                    egui::TextEdit::singleline(&mut self.access_key).desired_width(f32::INFINITY),
                )
                .changed()
                {
                    fields_changed = true;
                    self.vault_autofilled = false;
                    self.vault_state.mark_manual();
                }
            },
        );
        crate::ui_widgets::connection_field_with_width(
            ui,
            crate::i18n::text("msg.d172b2fce8a28eb9"),
            caption_width,
            |ui| {
                ui.horizontal(|ui| {
                    let field_width = (ui.available_width()
                        - crate::ui_widgets::CONTROL
                        - ui.spacing().item_spacing.x)
                        .max(48.0);
                    if crate::ui_widgets::secret_text_edit_enabled(
                        ui,
                        true,
                        egui::Id::unique(S3_SECRET_FIELD_ID),
                        Some(egui::vec2(field_width, ui.spacing().interact_size.y)),
                        &mut *self.secret,
                    )
                    .changed()
                    {
                        fields_changed = true;
                        self.vault_autofilled = false;
                        self.vault_state.mark_manual();
                    }
                    if crate::ui_widgets::icon_button(
                        ui,
                        crate::ui_widgets::Icon::Vault,
                        crate::i18n::text("msg.df36126eb5040733"),
                        false,
                        true,
                    )
                    .clicked()
                    {
                        self.vault_state.load = true;
                    }
                });
            },
        );
        crate::ui_widgets::connection_field_with_width(
            ui,
            crate::i18n::text("msg.2a373c6b850cefcf"),
            caption_width,
            |ui| {
                if crate::ui_widgets::secret_text_edit_enabled(
                    ui,
                    true,
                    egui::Id::unique(S3_TOKEN_FIELD_ID),
                    None,
                    &mut *self.token,
                )
                .changed()
                {
                    fields_changed = true;
                    self.vault_autofilled = false;
                    self.vault_state.mark_manual();
                }
            },
        );
        if fields_changed {
            self.clear_stale_test_status();
        }
        crate::ui_widgets::reveal_focused_child(ui);
    }

    fn show_modals(&mut self, ctx: &egui::Context, owner_viewport: egui::ViewportId) {
        if self.confirm_close {
            let mut modal_open = true;
            let mut confirm_abort = false;
            let mut keep_open = false;
            crate::ui_dialogs::Window::new("msg.6256a66f72eaac9a")
                .id(egui::Id::unique("s3-confirm-close-transfer"))
                .open(&mut modal_open)
                .owner(owner_viewport)
                .owner_modal(true)
                .resizable(false)
                .default_width(420.0)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.d97c83495fb1e320"));
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            keep_open = true;
                        }
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.5609b6bc91fe424b"),
                            true,
                        )
                        .clicked()
                        {
                            confirm_abort = true;
                        }
                    });
                });
            if confirm_abort {
                self.confirm_close = false;
                self.close_and_cleanup(ctx);
            } else if keep_open || !modal_open {
                self.confirm_close = false;
            }
        }

        if let Some(pending) = &self.confirm_overwrite {
            let key_display = pending.key.clone();
            let has_batch = self.upload_batch.as_ref().is_some_and(|b| b.total > 1)
                || !self.upload_queue.is_empty();
            let mut modal_open = true;
            let mut confirmed = false;
            let mut skip_file = false;
            let mut cancel_remaining = false;
            crate::ui_dialogs::Window::new("msg.3d38a62713eed495")
                .id(egui::Id::unique("s3-confirm-overwrite-object"))
                .open(&mut modal_open)
                .owner(owner_viewport)
                .owner_modal(true)
                .resizable(false)
                .default_width(480.0)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.d1da502a2c483442", key = key_display));
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        let cancel_label = if has_batch {
                            crate::i18n::text("msg.acc60d566664d034")
                        } else {
                            crate::i18n::text("msg.8fbe9b75cbdfbfa6")
                        };
                        if ui.button(cancel_label).clicked() {
                            cancel_remaining = true;
                        }
                        if has_batch
                            && ui
                                .button(crate::i18n::text("msg.d7bcf8323ebcbd11"))
                                .clicked()
                        {
                            skip_file = true;
                        }
                        if crate::ui_widgets::destructive_enabled(
                            ui,
                            true,
                            crate::i18n::text("msg.3a988f18a490dccb"),
                        )
                        .clicked()
                        {
                            confirmed = true;
                        }
                    });
                });
            if confirmed {
                if let Some(pending) = self.confirm_overwrite.take() {
                    self.start_transfer(TransferKind::Upload, move |progress| Work::Upload {
                        bucket: pending.bucket,
                        region: pending.region,
                        prefix: pending.prefix,
                        path: pending.path,
                        overwrite_confirmed: true,
                        progress,
                    });
                }
            } else if skip_file {
                self.confirm_overwrite = None;
                if let Some(batch) = &mut self.upload_batch {
                    batch.skipped = batch.skipped.saturating_add(1);
                }
                if !self.start_next_queued_upload() {
                    self.finish_upload_batch(None, false);
                }
            } else if cancel_remaining || !modal_open {
                self.confirm_overwrite = None;
                let remaining = self.upload_queue.len().saturating_add(1);
                self.upload_queue.clear();
                if let Some(batch) = &mut self.upload_batch {
                    batch.cancelled = batch.cancelled.saturating_add(remaining);
                }
                self.finish_upload_batch(None, false);
            }
        }

        if let Some(pending) = &self.confirm_prefix_exists {
            let key_display = pending.key.clone();
            let mut modal_open = true;
            let mut open_folder = false;
            let mut rename_folder = false;
            let mut cancelled = false;
            crate::ui_dialogs::Window::new("msg.74c516111237e547")
                .id(egui::Id::unique("s3-confirm-prefix-exists"))
                .open(&mut modal_open)
                .owner(owner_viewport)
                .owner_modal(true)
                .resizable(false)
                .default_width(480.0)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!(
                        "msg.a23efeab2bd8f53d",
                        key = key_display
                    ));
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            cancelled = true;
                        }
                        if ui
                            .button(crate::i18n::text("msg.02e4f11754bcebce"))
                            .clicked()
                        {
                            rename_folder = true;
                        }
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.9a006c6b16084118"),
                            true,
                        )
                        .clicked()
                        {
                            open_folder = true;
                        }
                    });
                });
            if open_folder {
                if let Some(pending) = self.confirm_prefix_exists.take() {
                    self.request(
                        Location::Objects {
                            bucket: pending.bucket,
                            region: pending.region,
                            prefix: pending.key,
                        },
                        None,
                    );
                }
            } else if rename_folder {
                if let Some(pending) = self.confirm_prefix_exists.take() {
                    self.create_folder_name = pending.name;
                    self.create_folder_open = true;
                }
            } else if cancelled || !modal_open {
                self.confirm_prefix_exists = None;
            }
        }

        if let Some(pending) = &self.confirm_delete {
            let key_display = pending.key.clone();
            let mut modal_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            crate::ui_dialogs::Window::new("msg.1a1b90ac5ddfc229")
                .id(egui::Id::unique("s3-confirm-delete-object"))
                .open(&mut modal_open)
                .owner(owner_viewport)
                .owner_modal(true)
                .compact_modal()
                .resizable(false)
                .default_width(440.0)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.1f2237c8ac7ba173", key = key_display));
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            cancelled = true;
                        }
                        if crate::ui_widgets::destructive_enabled(
                            ui,
                            true,
                            crate::i18n::text("msg.be99b13612015a48"),
                        )
                        .clicked()
                        {
                            confirmed = true;
                        }
                    });
                });
            if confirmed {
                if let Some(pending) = self.confirm_delete.take() {
                    self.dispatch_simple_work(Work::DeleteObject {
                        bucket: pending.bucket,
                        region: pending.region,
                        key: pending.key,
                    });
                }
            } else if cancelled || !modal_open {
                self.confirm_delete = None;
            }
        }

        if self.create_folder_open {
            let mut modal_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            let sanitized = sanitize_folder_name(&self.create_folder_name);
            crate::ui_dialogs::Window::new("msg.8d9966bdda5caa09")
                .id(egui::Id::unique("s3-create-prefix-dialog"))
                .open(&mut modal_open)
                .owner(owner_viewport)
                .owner_modal(true)
                .resizable(false)
                .default_width(420.0)
                .show(ctx, |ui| {
                    let label = crate::i18n::text("msg.b2be7adaf12eab8c");
                    let width = crate::ui_widgets::measure_caption_width(ui, &[label]);
                    crate::ui_widgets::connection_field_with_width(ui, label, width, |ui| {
                        let response = crate::ui_widgets::pasteable_singleline(
                            ui,
                            egui::TextEdit::singleline(&mut self.create_folder_name)
                                .desired_width(f32::INFINITY),
                        );
                        crate::ui_dialogs::focus_first_field_if_new(ui, &response);
                    });
                    if sanitized.is_some() && crate::ui_widgets::modal_enter_pressed(ui) {
                        confirmed = true;
                    }
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            cancelled = true;
                        }
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.e2be34974ae4f610"),
                            sanitized.is_some(),
                        )
                        .clicked()
                        {
                            confirmed = true;
                        }
                    });
                });
            if confirmed {
                if let (
                    Some(name),
                    Some(Location::Objects {
                        bucket,
                        region,
                        prefix,
                    }),
                ) = (sanitized, self.location.clone())
                {
                    self.create_folder_open = false;
                    self.create_folder_name.clear();
                    self.dispatch_simple_work(Work::CreatePrefix {
                        bucket,
                        region,
                        prefix,
                        name,
                    });
                }
            } else if cancelled || !modal_open {
                self.create_folder_open = false;
                self.create_folder_name.clear();
            }
        }

        if self.confirm_reset_snapshot {
            let mut modal_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            crate::ui_dialogs::Window::new("msg.7437b585cbcc1a7c")
                .id(egui::Id::unique("s3-confirm-reset-snapshot"))
                .open(&mut modal_open)
                .owner(owner_viewport)
                .owner_modal(true)
                .resizable(false)
                .default_width(440.0)
                .show(ctx, |ui| {
                    if let Some(error) = &self.saved.error {
                        ui.label(error.to_string());
                        ui.add_space(6.0);
                    }
                    ui.label(crate::i18n::text("msg.ad9a55c3de21fc4d"));
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            cancelled = true;
                        }
                        if crate::ui_widgets::destructive_enabled(
                            ui,
                            true,
                            crate::i18n::text("msg.ad9a55c3de21fc4d"),
                        )
                        .clicked()
                        {
                            confirmed = true;
                        }
                    });
                });
            if confirmed {
                self.confirm_reset_snapshot = false;
                let empty: Vec<Profile> = Vec::new();
                match self
                    .saved
                    .snapshot
                    .replace_with_backup("s3-profiles.json", &empty)
                {
                    Ok(_) => {
                        self.saved.profiles.clear();
                        self.saved.error = None;
                        self.editing_index = None;
                        self.editing_original = None;
                    }
                    Err(error) => {
                        self.error = S3Text::Error(error);
                        self.error_is_local = true;
                    }
                }
            } else if cancelled || !modal_open {
                self.confirm_reset_snapshot = false;
            }
        }

        if self.refresh_token_modal_open {
            let mut modal_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            let can_apply = !self.refresh_access_key.trim().is_empty()
                && (!self.refresh_secret.is_empty() || !self.secret.is_empty())
                && !self.refresh_token.trim().is_empty();
            crate::ui_dialogs::Window::new("msg.dcf1d675c4a78c77")
                .id(egui::Id::unique("s3-refresh-sts-token"))
                .open(&mut modal_open)
                .owner(owner_viewport)
                .owner_modal(true)
                .resizable(false)
                .default_width(480.0)
                .show(ctx, |ui| {
                    ui.label(crate::i18n::text("msg.ec333a3fdc433eb5"));
                    ui.add_space(6.0);
                    let labels = [
                        crate::i18n::text("msg.96e55503b3f28bf0"),
                        crate::i18n::text("msg.d172b2fce8a28eb9"),
                        crate::i18n::text("msg.2a373c6b850cefcf"),
                    ];
                    let caption_width = crate::ui_widgets::measure_caption_width(ui, &labels);
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        crate::i18n::text("msg.96e55503b3f28bf0"),
                        caption_width,
                        |ui| {
                            crate::ui_widgets::pasteable_singleline(
                                ui,
                                egui::TextEdit::singleline(&mut self.refresh_access_key)
                                    .desired_width(f32::INFINITY),
                            );
                        },
                    );
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        crate::i18n::text("msg.d172b2fce8a28eb9"),
                        caption_width,
                        |ui| {
                            crate::ui_widgets::secret_text_edit_enabled(
                                ui,
                                true,
                                egui::Id::unique(S3_REFRESH_SECRET_FIELD_ID),
                                None,
                                &mut *self.refresh_secret,
                            );
                        },
                    );
                    crate::ui_widgets::connection_field_with_width(
                        ui,
                        crate::i18n::text("msg.2a373c6b850cefcf"),
                        caption_width,
                        |ui| {
                            let response = crate::ui_widgets::secret_text_edit_enabled(
                                ui,
                                true,
                                egui::Id::unique(S3_REFRESH_TOKEN_FIELD_ID),
                                None,
                                &mut *self.refresh_token,
                            );
                            crate::ui_dialogs::focus_first_field_if_new(ui, &response);
                        },
                    );
                    if can_apply && crate::ui_widgets::modal_enter_pressed(ui) {
                        confirmed = true;
                    }
                    ui.add_space(8.0);
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            cancelled = true;
                        }
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.1927ce1a7315071f"),
                            can_apply,
                        )
                        .clicked()
                        {
                            confirmed = true;
                        }
                    });
                });
            if confirmed && can_apply {
                let next_access = self.refresh_access_key.trim().to_owned();
                let next_secret = if self.refresh_secret.is_empty() {
                    self.secret.clone()
                } else {
                    self.refresh_secret.clone()
                };
                let next_token = Zeroizing::new(self.refresh_token.trim().to_owned());
                self.access_key = next_access.clone();
                self.secret = next_secret.clone();
                self.token = next_token.clone();
                self.refresh_token_modal_open = false;
                self.refresh_access_key.zeroize();
                self.refresh_secret.zeroize();
                self.refresh_token.zeroize();
                crate::ui_widgets::clear_secret_text_edit_state(
                    ctx,
                    egui::Id::unique(S3_REFRESH_SECRET_FIELD_ID),
                );
                crate::ui_widgets::clear_secret_text_edit_state(
                    ctx,
                    egui::Id::unique(S3_REFRESH_TOKEN_FIELD_ID),
                );
                self.dispatch_simple_work(Work::RefreshCredentials {
                    access_key: next_access,
                    secret: next_secret,
                    token: next_token,
                });
            } else if cancelled || !modal_open {
                self.refresh_token_modal_open = false;
                self.refresh_access_key.zeroize();
                self.refresh_secret.zeroize();
                self.refresh_token.zeroize();
                self.refresh_retry_location = None;
                crate::ui_widgets::clear_secret_text_edit_state(
                    ctx,
                    egui::Id::unique(S3_REFRESH_SECRET_FIELD_ID),
                );
                crate::ui_widgets::clear_secret_text_edit_state(
                    ctx,
                    egui::Id::unique(S3_REFRESH_TOKEN_FIELD_ID),
                );
            }
        }
    }

    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        self.poll();
        if !self.visible {
            self.picker = None;
            self.cancel_unstarted_upload();
            return;
        }
        if self.pending_focus {
            self.pending_focus = false;
            crate::ui_dialogs::Window::new(S3_WINDOW_TITLE).focus_existing(ctx);
        }
        if let Some(pending) = &self.picker {
            if let Some(reply) = pending.ticket.try_take() {
                let pending = self.picker.take().expect("picker exists");
                if pending.generation == self.connection_generation
                    && self.connection.is_some()
                    && crate::ui_dialogs::owner_identity_live(ctx, pending.owner)
                {
                    match reply {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            if let Some(first) = selection.paths.first() {
                                if let Some(parent) = first.parent() {
                                    if !parent.as_os_str().is_empty() {
                                        self.last_local_dir = Some(parent.to_path_buf());
                                    }
                                }
                            }
                            match pending.action {
                                PickerAction::Download {
                                    location:
                                        Location::Objects {
                                            bucket,
                                            region,
                                            prefix,
                                        },
                                    key,
                                } if self.location.as_ref()
                                    == Some(&Location::Objects {
                                        bucket: bucket.clone(),
                                        region: region.clone(),
                                        prefix: prefix.clone(),
                                    }) =>
                                {
                                    if let Some(path) = selection.paths.into_iter().next() {
                                        let overwrite_confirmed = selection.overwrite_confirmed;
                                        self.start_transfer(
                                            TransferKind::Download,
                                            move |progress| Work::Download {
                                                bucket,
                                                region,
                                                key,
                                                path,
                                                overwrite_confirmed,
                                                progress,
                                            },
                                        );
                                    }
                                }
                                PickerAction::Upload {
                                    location:
                                        Location::Objects {
                                            bucket,
                                            region,
                                            prefix,
                                        },
                                } if self.location.as_ref()
                                    == Some(&Location::Objects {
                                        bucket: bucket.clone(),
                                        region: region.clone(),
                                        prefix: prefix.clone(),
                                    }) =>
                                {
                                    if !selection.paths.is_empty() {
                                        let total = selection.paths.len();
                                        self.upload_queue = selection.paths.into_iter().collect();
                                        self.upload_batch_failed = 0;
                                        self.upload_batch_failed_items.clear();
                                        self.upload_batch_current_file = None;
                                        self.upload_batch = Some(UploadBatch {
                                            location: Location::Objects {
                                                bucket,
                                                region,
                                                prefix,
                                            },
                                            total,
                                            index: 0,
                                            succeeded: 0,
                                            skipped: 0,
                                            cancelled: 0,
                                        });
                                        self.start_next_queued_upload();
                                    }
                                }
                                _ => {}
                            }
                        }
                        crate::file_picker_broker::Reply::Cancelled => {}
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = S3Text::Picker(error.to_string());
                            self.error_is_local = true;
                        }
                    }
                }
            }
        }
        let mut open = true;
        let mut cancel_close = false;
        let browser_active = self.is_browser_active();
        let s3_window = crate::ui_dialogs::Window::new(S3_WINDOW_TITLE).independent(true);
        let s3_viewport = s3_window.viewport_id();
        let has_modal_child = self.confirm_close
            || self.confirm_overwrite.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_prefix_exists.is_some()
            || self.confirm_reset_snapshot
            || self.create_folder_open
            || self.refresh_token_modal_open;
        s3_window
            .open(&mut open)
            .owner_modal(!browser_active)
            .body_scroll(!browser_active)
            .close_on_escape(!has_modal_child)
            .default_width(690.0)
            .show(ctx, |ui| {
                if !browser_active {
                    if self.saved.snapshot.is_blocked() || self.saved.error.is_some() {
                        if let Some(error) = &self.saved.error {
                            show_error_banner(ui, &error.to_string());
                        }
                        let recovery = crate::ui_widgets::snapshot_recovery_actions_with_label(
                            ui,
                            crate::i18n::text("msg.f9e6ac1b8a435aaf"),
                        );
                        if recovery.reload {
                            self.pending_peer_reload = true;
                            self.apply_pending_peer_reload();
                        }
                        if recovery.reset {
                            self.confirm_reset_snapshot = true;
                        }
                        ui.add_space(6.0);
                    }
                    let busy = self.connecting || self.testing;
                    ui.add_enabled_ui(!busy, |ui| {
                        self.connection_fields(ui);
                    });
                    if !self.status.is_empty() {
                        ui.add_space(4.0);
                        ui.label(self.status.display());
                    }
                    if !self.error.is_empty() {
                        ui.add_space(4.0);
                        let displayed = if self.error_is_local {
                            self.error.display()
                        } else {
                            crate::connection_errors::describe("S3", &self.error.display())
                        };
                        show_error_banner(ui, &displayed);
                    }
                    let has_region_or_endpoint =
                        !self.region.trim().is_empty() || !self.endpoint_url.trim().is_empty();
                    let has_credentials = (!self.access_key.trim().is_empty()
                        && !self.secret.is_empty())
                        || self.vault_can_supply_keys;
                    let can_connect = crate::enterprise_policy::current().allow_s3
                        && has_region_or_endpoint
                        && has_credentials
                        && !busy;
                    if can_connect && !has_modal_child && crate::ui_widgets::modal_enter_pressed(ui)
                    {
                        self.pending_test = false;
                        self.vault_state.arm_connect();
                    }
                    let save_enabled =
                        !busy && self.draft_is_valid_for_save() && self.is_dirty();
                    let is_existing = self.editing_index.is_some()
                        || self.saved.profiles.iter().any(|p| {
                            p.name.trim() == self.profile_name.trim()
                                && p.group.trim() == self.profile_group.trim()
                        });
                    crate::ui_widgets::dialog_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            if busy {
                                self.connection = None;
                                self.connecting = false;
                                self.cancel_active_test();
                                self.loading = false;
                                self.pending = None;
                                self.last_requested = None;
                                self.status = S3Text::Phrase("msg.efdfb28539c04e04");
                            } else {
                                cancel_close = true;
                            }
                        }
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.36b4c0b07f08c596"),
                            can_connect,
                        )
                        .clicked()
                        {
                            self.pending_test = false;
                            self.vault_state.arm_connect();
                        }
                        if crate::ui_widgets::profile_save_button(
                            ui,
                            is_existing,
                            crate::i18n::text("msg.1e62f28f434d7625"),
                            save_enabled,
                        ) {
                            match self.save_profile() {
                                Ok(()) => {
                                    self.error.clear();
                                    self.error_is_local = false;
                                    self.vault_state.save = true;
                                }
                                Err(error) => {
                                    self.error = S3Text::Error(error);
                                    self.error_is_local = true;
                                }
                            }
                        }
                        if ui
                            .add_enabled(
                                can_connect,
                                egui::Button::new(crate::i18n::text("msg.f938a731f61dc215")),
                            )
                            .on_hover_text(crate::i18n::text("msg.2913c950e29e1547"))
                            .clicked()
                        {
                            self.pending_test = true;
                            self.vault_state.arm_connect();
                        }
                    });
                } else {
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.396b1abe59ed4bc8"))
                            .clicked()
                        {
                            self.disconnect();
                        }
                        let minimized = ui
                            .ctx()
                            .input(|i| i.viewport().minimized.unwrap_or(false));
                        if self.loading && self.transfer.is_none() && !minimized {
                            ui.spinner();
                        }
                    });
                    if let Some(transfer) = &self.transfer {
                        if let Some(batch) = &self.upload_batch {
                            if batch.total > 1 && matches!(transfer.kind, TransferKind::Upload) {
                                ui.small(crate::tr_format!(
                                    "msg.26d95991c1a65302",
                                    index = batch.index,
                                    count = batch.total
                                ));
                            }
                        }
                        let bytes = transfer.bytes.load(Ordering::Relaxed);
                        let total = transfer.total.load(Ordering::Relaxed);
                        if total != u64::MAX {
                            let fraction =
                                (bytes as f64 / total.max(1) as f64).clamp(0.0, 1.0) as f32;
                            let done_label = format_human_bytes(bytes);
                            let total_label = format_human_bytes(total);
                            ui.add(
                                egui::ProgressBar::new(fraction).text(crate::tr_format!(
                                    "msg.62d612777310fb69",
                                    done = done_label,
                                    total = total_label
                                )),
                            );
                        } else {
                            let done_label = format_human_bytes(bytes);
                            let status = match transfer.kind {
                                TransferKind::Download => crate::tr_format!(
                                    "msg.2b9ef1ae9f8a58e7",
                                    done = done_label
                                ),
                                TransferKind::Upload => crate::tr_format!(
                                    "msg.87364163d3722d1d",
                                    done = done_label
                                ),
                            };
                            ui.small(status);
                        }
                        if ui
                            .add_enabled(
                                !transfer.cancel.load(Ordering::Relaxed),
                                egui::Button::new(crate::i18n::text("msg.178af1e3448b4721")),
                            )
                            .clicked()
                        {
                            transfer.cancel.store(true, Ordering::Release);
                            let dropped = self.upload_queue.len();
                            self.upload_queue.clear();
                            if let Some(batch) = &mut self.upload_batch {
                                batch.cancelled = batch.cancelled.saturating_add(dropped);
                            }
                        }
                    }
                    self.show_page(ui, &mut broker);
                    if !self.status.is_empty() {
                        ui.label(self.status.display());
                    }
                    if !self.error.is_empty() {
                        let displayed = if self.error_is_local {
                            self.error.display()
                        } else {
                            crate::connection_errors::describe("S3", &self.error.display())
                        };
                        show_error_banner(ui, &displayed);
                    }
                }
            });
        if cancel_close {
            open = false;
        }
        if !open {
            if self.transfer.is_some() {
                self.visible = true;
                self.confirm_close = true;
            } else {
                self.close_and_cleanup(ctx);
            }
        }
        self.show_modals(ctx, s3_viewport);
    }

    fn cancel_unstarted_upload(&self) {
        if let Some(transfer) = &self.transfer {
            if matches!(transfer.kind, TransferKind::Upload) {
                let _ = transfer.upload_start.compare_exchange(
                    0,
                    2,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
        }
    }

    fn start_picker(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        action: PickerAction,
    ) {
        let viewport = ctx.viewport_id();
        if let (Some(owner), Some(broker)) =
            (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
        {
            broker.activate_owner(owner);
            let (title, mode, suggested_name) = match &action {
                PickerAction::Upload { .. } => (
                    "msg.86c4672fb64b051a",
                    crate::file_picker::Mode::OpenFiles,
                    Default::default(),
                ),
                PickerAction::Download { key, .. } => {
                    let name: String = key
                        .rsplit('/')
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(150)
                        .map(|ch| {
                            if ch.is_control() || "<>:\"/\\|?*".contains(ch) {
                                '_'
                            } else {
                                ch
                            }
                        })
                        .collect();
                    let name = name.trim_matches(['.', ' ']);
                    (
                        "msg.95cd21092997964a",
                        crate::file_picker::Mode::SaveFile,
                        if name.is_empty() {
                            "s3-object".into()
                        } else {
                            name.into()
                        },
                    )
                }
            };
            let directory = self.last_local_dir.clone().unwrap_or_else(|| {
                directories::BaseDirs::new()
                    .map(|dirs| dirs.home_dir().to_path_buf())
                    .unwrap_or_default()
            });
            let request = crate::file_picker::Request {
                id: egui::Id::unique("s3-transfer-picker"),
                owner: viewport,
                title: Some(title),
                mode,
                directory,
                suggested_name,
                filters: Vec::new(),
            };
            match broker.client().submit(request, owner) {
                Ok(ticket) => {
                    self.error.clear();
                    self.error_is_local = false;
                    self.picker = Some(PendingPicker {
                        ticket,
                        owner,
                        generation: self.connection_generation,
                        action,
                    });
                }
                Err(_) => {
                    self.error = S3Text::Phrase("msg.cc993a7d4be5ccd4");
                    self.error_is_local = true;
                }
            }
        } else {
            self.error = S3Text::Phrase("msg.cc993a7d4be5ccd4");
            self.error_is_local = true;
        }
    }

    /// Drains any pending Troy Disk Auditor launch request triggered from the S3 Browser toolbar.
    pub fn take_pending_troy_audit(&mut self) -> Option<crate::troy_audit::types::AuditTarget> {
        self.pending_troy_audit.take()
    }

    /// Returns active in-memory S3 credentials for `(endpoint_url, region, bucket)` (if connected
    /// to the same normalized endpoint and region) so `QuasarDestinationPicker` can reuse live
    /// session auth without leaking credentials across S3 accounts.
    #[allow(dead_code)]
    pub(crate) fn active_s3_auth_for_endpoint(
        &self,
        endpoint_url: Option<&str>,
        region: &str,
        bucket: &str,
    ) -> Option<crate::troy_audit::types::AuditAuthInput> {
        if self.connection.is_none() || self.access_key.trim().is_empty() || self.secret.is_empty()
        {
            return None;
        }
        let active_ep = normalize_s3_endpoint_for_match(
            (!self.endpoint_url.trim().is_empty()).then_some(self.endpoint_url.as_str()),
        );
        let target_ep = normalize_s3_endpoint_for_match(endpoint_url);
        if active_ep != target_ep {
            return None;
        }
        let active_region = match &self.location {
            Some(Location::Objects { region, .. }) | Some(Location::Buckets { region })
                if !region.trim().is_empty() =>
            {
                region.as_str()
            }
            _ => self.region.as_str(),
        };
        if normalize_s3_region_for_match(active_region) != normalize_s3_region_for_match(region) {
            return None;
        }
        let matches_bucket = match &self.location {
            Some(Location::Objects { bucket: cur, .. }) => cur == bucket,
            Some(Location::Buckets { .. }) => !bucket.trim().is_empty(),
            None => self.direct_bucket == bucket,
        };
        if !matches_bucket {
            return None;
        }
        Some(crate::troy_audit::types::AuditAuthInput::S3Keys {
            access_key_id: self.access_key.trim().to_owned(),
            secret_access_key: self.secret.clone(),
            session_token: (!self.token.is_empty()).then(|| self.token.clone()),
        })
    }

    /// Legacy single-argument lookup retained for compatibility; never wildcards across
    /// `Location::Buckets` so cross-account credentials cannot leak.
    #[allow(dead_code)]
    pub(crate) fn active_s3_auth_for(
        &self,
        bucket: &str,
    ) -> Option<crate::troy_audit::types::AuditAuthInput> {
        if self.connection.is_none() || self.access_key.trim().is_empty() || self.secret.is_empty()
        {
            return None;
        }
        let matches_bucket = match &self.location {
            Some(Location::Objects { bucket: cur, .. }) => cur == bucket,
            Some(Location::Buckets { .. }) => false,
            None => self.direct_bucket == bucket,
        };
        if !matches_bucket {
            return None;
        }
        Some(crate::troy_audit::types::AuditAuthInput::S3Keys {
            access_key_id: self.access_key.trim().to_owned(),
            secret_access_key: self.secret.clone(),
            session_token: (!self.token.is_empty()).then(|| self.token.clone()),
        })
    }

    /// Reveals an S3 object/prefix inside the S3 Browser window.
    pub fn reveal_troy_s3_path(
        &mut self,
        ctx: &egui::Context,
        bucket: &str,
        remote_key: &str,
    ) -> bool {
        if !crate::enterprise_policy::current().allow_s3 {
            return false;
        }
        self.visible = true;
        self.pending_focus = true;
        crate::ui_dialogs::Window::new(S3_WINDOW_TITLE).focus_existing(ctx);
        let trimmed = remote_key.trim_start_matches('/');
        let prefix = if trimmed.ends_with('/') {
            trimmed.to_owned()
        } else if let Some((dir, _)) = trimmed.rsplit_once('/') {
            format!("{dir}/")
        } else {
            String::new()
        };
        let region = match &self.location {
            Some(Location::Objects { region, .. }) | Some(Location::Buckets { region })
                if !region.is_empty() =>
            {
                region.clone()
            }
            _ => self.region.clone(),
        };
        if self.connection.is_some() {
            self.request(
                Location::Objects {
                    bucket: bucket.to_owned(),
                    region,
                    prefix,
                },
                None,
            );
            true
        } else {
            false
        }
    }

    fn build_troy_audit_target_for_location(
        &self,
        location: &Location,
    ) -> Option<crate::troy_audit::types::AuditTarget> {
        use crate::troy_audit::types::{AuditAuthInput, AuditTarget, QuasarEndpoint};

        if !crate::enterprise_policy::current().allow_s3 {
            return None;
        }
        let Location::Objects {
            bucket,
            region,
            prefix,
        } = location
        else {
            return None;
        };
        let endpoint_url = (!self.endpoint_url.trim().is_empty())
            .then(|| self.endpoint_url.trim().to_owned());
        let profile_name = if !self.profile_name.trim().is_empty() {
            self.profile_name.trim().to_owned()
        } else {
            bucket.clone()
        };
        let ep = QuasarEndpoint::S3 {
            profile_name,
            endpoint_url,
            region: region.clone(),
            bucket: bucket.clone(),
            prefix: prefix.clone(),
            force_path_style: self.force_path_style,
        };
        let mut target = AuditTarget::new(ep, prefix.clone(), false);
        if !self.access_key.trim().is_empty() && !self.secret.is_empty() {
            target.auth = AuditAuthInput::S3Keys {
                access_key_id: self.access_key.trim().to_owned(),
                secret_access_key: self.secret.clone(),
                session_token: (!self.token.is_empty()).then(|| self.token.clone()),
            };
        }
        Some(target)
    }

    fn show_page(
        &mut self,
        ui: &mut egui::Ui,
        broker: &mut Option<&mut crate::file_picker_broker::Broker>,
    ) {
        let Some(location) = self.location.clone() else {
            if self.connection.is_some() {
                if let Some(retry_location) = self.last_requested.clone() {
                    ui.add_enabled_ui(!self.loading && self.picker.is_none(), |ui| {
                        if ui
                            .button(crate::i18n::text("msg.603e460bf59cac0f"))
                            .clicked()
                        {
                            self.request(retry_location, None);
                        }
                    });
                }
            }
            return;
        };
        let mut navigate = None;
        let mut download_key = None;
        let mut delete_target = None;
        let mut upload_file = false;
        let mut load_more_token = None;
        ui.add_enabled_ui(!self.loading && self.picker.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                match &location {
                    Location::Buckets { .. } => {
                        ui.strong(crate::i18n::text("msg.7324d18bb32d2143"));
                    }
                    Location::Objects {
                        bucket,
                        region,
                        prefix,
                    } => {
                        if ui
                            .button(crate::i18n::text("msg.7324d18bb32d2143"))
                            .clicked()
                        {
                            navigate = Some(Location::Buckets {
                                region: self.region.clone(),
                            });
                        }
                        if !prefix.is_empty()
                            && ui
                                .button(crate::i18n::text("msg.1478970270d1cf47"))
                                .clicked()
                        {
                            let parent = prefix
                                .trim_end_matches('/')
                                .rfind('/')
                                .map_or("", |index| &prefix[..=index]);
                            navigate = Some(Location::Objects {
                                bucket: bucket.clone(),
                                region: region.clone(),
                                prefix: parent.into(),
                            });
                        }
                        crate::ui_widgets::copyable_monospace(ui, &format!("s3://{bucket}/{prefix}"));
                        upload_file = ui
                            .button(crate::i18n::text("msg.0fb52ccfb8420bbf"))
                            .clicked();
                        if ui
                            .button(crate::i18n::text("msg.4a2311725e68ff8a"))
                            .clicked()
                        {
                            self.create_folder_name.clear();
                            self.create_folder_open = true;
                        }
                    }
                }
                if ui
                    .small_button(crate::i18n::text("msg.603e460bf59cac0f"))
                    .clicked()
                {
                    navigate = Some(location.clone());
                }
                let audit_enabled = matches!(&location, Location::Objects { .. })
                    && crate::enterprise_policy::current().allow_s3;
                if crate::ui_widgets::icon_button(
                    ui,
                    crate::ui_widgets::Icon::DiskAuditor,
                    crate::troy_audit::strings::toolbar_tooltip(),
                    false,
                    audit_enabled,
                )
                .clicked()
                {
                    self.pending_troy_audit = self.build_troy_audit_target_for_location(&location);
                }
            });
            ui.add_space(4.0);
            crate::ui_widgets::pasteable_singleline(
                ui,
                egui::TextEdit::singleline(&mut self.filter_query)
                    .hint_text(crate::i18n::text("msg.172c478db1258c15"))
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(4.0);
        });
        let filter_changed = self.filter_query != self.last_filter_query;
        if filter_changed {
            self.last_filter_query = self.filter_query.clone();
        }
        let query = self.filter_query.trim().to_lowercase();
        let filtered: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| {
                query.is_empty()
                    || row_display_label(row, &location)
                        .to_lowercase()
                        .contains(&query)
            })
            .map(|(index, _)| index)
            .collect();
        let row_height = (ui.text_style_height(&egui::TextStyle::Body) + 10.0).max(26.0);
        let footer_reserve = if self.next.is_some() { 42.0 } else { 12.0 }
            + if !self.status.is_empty() { 24.0 } else { 0.0 }
            + if !self.error.is_empty() { 54.0 } else { 0.0 };
        let list_height = (ui.available_height() - footer_reserve).max(220.0);
        let view_height = if self.list_viewport_height > 1.0 {
            self.list_viewport_height.min(list_height)
        } else {
            list_height
        };
        let page_size = (view_height / row_height).floor().max(1.0) as usize;
        let mut scroll_to_row = None;
        if let Some(selected_key) = self.selected_row_key.clone() {
            if let Some(pos) = filtered
                .iter()
                .position(|&row_idx| row_key(&self.rows[row_idx]) == selected_key)
            {
                let moved = self.cursor.index != Some(pos);
                self.cursor.index = Some(pos);
                if filter_changed || moved {
                    scroll_to_row = Some(pos);
                }
            } else {
                self.cursor.index = None;
                self.selected_row_key = None;
            }
        } else {
            self.cursor.index = None;
        }
        let popup_open = egui::Popup::is_any_open(ui.ctx()) || self.context_menu_open;
        let focused_other = ui.memory(|m| m.focused()).is_some_and(|id| {
            self.last_focused_list_row_id != Some(id) && !self.list_row_ids.contains(&id)
        });
        let mut moved_by_keyboard = false;
        if !self.loading
            && self.picker.is_none()
            && !self.create_folder_open
            && !self.refresh_token_modal_open
            && self.confirm_delete.is_none()
            && self.confirm_overwrite.is_none()
            && self.confirm_prefix_exists.is_none()
            && !self.confirm_close
            && !popup_open
            && !focused_other
        {
            match self.cursor.handle_keys(ui, filtered.len(), page_size, |i| {
                row_display_label(&self.rows[filtered[i]], &location)
            }) {
                crate::ui_widgets::ListKeyAction::Moved(idx) => {
                    self.selected_row_key = filtered
                        .get(idx)
                        .map(|&row_idx| row_key(&self.rows[row_idx]));
                    scroll_to_row = Some(idx);
                    moved_by_keyboard = true;
                }
                crate::ui_widgets::ListKeyAction::Activate(idx) => {
                    if let Some(&row_idx) = filtered.get(idx) {
                        if self.selected_row_key.as_ref() == Some(&row_key(&self.rows[row_idx])) {
                            if !self.last_rendered_range.contains(&idx) {
                                scroll_to_row = Some(idx);
                            } else {
                                match &self.rows[row_idx] {
                                    Row::Bucket { name, region } => {
                                        navigate = Some(Location::Objects {
                                            bucket: name.clone(),
                                            region: region
                                                .clone()
                                                .unwrap_or_else(|| location.region().to_owned()),
                                            prefix: String::new(),
                                        });
                                    }
                                    Row::Prefix(path) => {
                                        if let Location::Objects { bucket, region, .. } = &location
                                        {
                                            navigate = Some(Location::Objects {
                                                bucket: bucket.clone(),
                                                region: region.clone(),
                                                prefix: path.clone(),
                                            });
                                        }
                                    }
                                    Row::Object { key, .. } => {
                                        download_key = Some(key.clone());
                                    }
                                }
                            }
                        }
                    }
                }
                crate::ui_widgets::ListKeyAction::None => {}
            }
        }
        ui.add_enabled_ui(!self.loading && self.picker.is_none(), |ui| {
            if filtered.is_empty() {
                self.list_row_ids.clear();
                self.context_menu_open = false;
                self.last_rendered_range = 0..0;
                self.list_scroll_offset = 0.0;
                ui.label(crate::i18n::text("msg.d7315ed78d852a3a"));
            } else {
                let prev_spacing_y = ui.spacing().item_spacing.y;
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt("s3-browser-rows")
                    .max_height(list_height)
                    .min_scrolled_height(list_height)
                    .auto_shrink([false, false]);
                if let Some(target_idx) = scroll_to_row {
                    if let Some(offset) = compute_virtual_scroll_offset(
                        target_idx,
                        filtered.len(),
                        row_height,
                        view_height,
                        self.list_scroll_offset,
                    ) {
                        scroll = scroll.vertical_scroll_offset(offset);
                    }
                }
                let scroll_out =
                    scroll.show_rows(ui, row_height, filtered.len(), |ui, row_range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.list_row_ids.clear();
                        self.context_menu_open = false;
                        self.last_rendered_range = row_range.clone();
                        for vis_idx in row_range {
                            let row = &self.rows[filtered[vis_idx]];
                            let selected = self.cursor.index == Some(vis_idx);
                            let row_width = ui.available_width();
                            let response = ui
                                .allocate_ui_with_layout(
                                    egui::vec2(row_width, row_height),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| match row {
                                        Row::Bucket { name, region } => {
                                            let resp = ui.selectable_label(selected, name);
                                            if resp.clicked() {
                                                self.cursor.index = Some(vis_idx);
                                                self.selected_row_key = Some(row_key(row));
                                                self.last_focused_list_row_id = Some(resp.id);
                                                resp.request_focus();
                                                navigate = Some(Location::Objects {
                                                    bucket: name.clone(),
                                                    region: region.clone().unwrap_or_else(|| {
                                                        location.region().to_owned()
                                                    }),
                                                    prefix: String::new(),
                                                });
                                            }
                                            resp
                                        }
                                        Row::Prefix(path) => {
                                            let label = row_display_label(row, &location);
                                            let resp = ui.selectable_label(selected, label);
                                            if resp.clicked() {
                                                self.cursor.index = Some(vis_idx);
                                                self.selected_row_key = Some(row_key(row));
                                                self.last_focused_list_row_id = Some(resp.id);
                                                resp.request_focus();
                                                if let Location::Objects {
                                                    bucket, region, ..
                                                } = &location
                                                {
                                                    navigate = Some(Location::Objects {
                                                        bucket: bucket.clone(),
                                                        region: region.clone(),
                                                        prefix: path.clone(),
                                                    });
                                                }
                                            }
                                            resp
                                        }
                                        Row::Object { key, size } => {
                                            let display_name = row_display_label(row, &location);
                                            let size_text = size
                                                .and_then(|s| u64::try_from(s).ok())
                                                .map(format_human_bytes)
                                                .unwrap_or_default();
                                            let item = ui
                                                .with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if let Location::Objects {
                                                            bucket, region, ..
                                                        } = &location
                                                        {
                                                            if ui
                                                                .small_button(crate::i18n::text(
                                                                    "msg.be99b13612015a48",
                                                                ))
                                                                .clicked()
                                                            {
                                                                delete_target =
                                                                    Some(PendingDelete {
                                                                        bucket: bucket.clone(),
                                                                        region: region.clone(),
                                                                        key: key.clone(),
                                                                    });
                                                            }
                                                        }
                                                        if ui
                                                            .small_button(crate::i18n::text(
                                                                "msg.535119bf3cc5bb0f",
                                                            ))
                                                            .clicked()
                                                        {
                                                            download_key = Some(key.clone());
                                                        }
                                                        if !size_text.is_empty() {
                                                            ui.small(&size_text);
                                                        }
                                                        let name_w = ui.available_width().max(40.0);
                                                        ui.allocate_ui_with_layout(
                                                            egui::vec2(
                                                                name_w,
                                                                ui.spacing().interact_size.y,
                                                            ),
                                                            egui::Layout::left_to_right(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                ui.add(
                                                                    egui::Button::selectable(
                                                                        selected,
                                                                        egui::RichText::new(
                                                                            &display_name,
                                                                        )
                                                                        .monospace(),
                                                                    )
                                                                    .truncate(),
                                                                )
                                                                .on_hover_text(&display_name)
                                                            },
                                                        )
                                                        .inner
                                                    },
                                                )
                                                .inner;
                                            if item.clicked() {
                                                self.cursor.index = Some(vis_idx);
                                                self.selected_row_key = Some(row_key(row));
                                                self.last_focused_list_row_id = Some(item.id);
                                                item.request_focus();
                                            }
                                            if item.double_clicked() {
                                                self.cursor.index = Some(vis_idx);
                                                self.selected_row_key = Some(row_key(row));
                                                download_key = Some(key.clone());
                                            }
                                            if let Location::Objects { bucket, region, .. } =
                                                &location
                                            {
                                                let s3_uri = format!("s3://{bucket}/{key}");
                                                let key_for_menu = key.clone();
                                                let bucket_for_menu = bucket.clone();
                                                let region_for_menu = region.clone();
                                                item.context_menu(|ui| {
                                                    crate::ui_widgets::configure_singleline_menu(ui);
                                                    self.context_menu_open = true;
                                                    if crate::ui_widgets::tree_menu_item(
                                                        ui,
                                                        crate::i18n::text("msg.535119bf3cc5bb0f"),
                                                        true,
                                                    )
                                                    .clicked()
                                                    {
                                                        download_key = Some(key_for_menu.clone());
                                                        ui.close();
                                                    }
                                                    ui.separator();
                                                    if crate::ui_widgets::tree_menu_item(
                                                        ui,
                                                        crate::i18n::text("msg.878372dde8335c06"),
                                                        true,
                                                    )
                                                    .clicked()
                                                    {
                                                        crate::ui_widgets::copy_text_with_toast(
                                                            ui.ctx(),
                                                            s3_uri.clone(),
                                                        );
                                                        ui.close();
                                                    }
                                                    if crate::ui_widgets::tree_menu_item(
                                                        ui,
                                                        crate::i18n::text("msg.186810cc2d94a84d"),
                                                        true,
                                                    )
                                                    .clicked()
                                                    {
                                                        crate::ui_widgets::copy_text_with_toast(
                                                            ui.ctx(),
                                                            key_for_menu.clone(),
                                                        );
                                                        ui.close();
                                                    }
                                                    ui.separator();
                                                    if crate::ui_widgets::tree_menu_item(
                                                        ui,
                                                        crate::i18n::text("msg.be99b13612015a48"),
                                                        true,
                                                    )
                                                    .clicked()
                                                    {
                                                        delete_target = Some(PendingDelete {
                                                            bucket: bucket_for_menu.clone(),
                                                            region: region_for_menu.clone(),
                                                            key: key_for_menu.clone(),
                                                        });
                                                        ui.close();
                                                    }
                                                });
                                            }
                                            item
                                        }
                                    },
                                )
                                .inner;
                            self.list_row_ids.push(response.id);
                            if scroll_to_row == Some(vis_idx) {
                                response.scroll_to_me(Some(egui::Align::Center));
                                if moved_by_keyboard {
                                    self.last_focused_list_row_id = Some(response.id);
                                    response.request_focus();
                                }
                            }
                        }
                    });
                ui.spacing_mut().item_spacing.y = prev_spacing_y;
                self.list_scroll_offset = scroll_out.state.clamped_offset().y;
                self.list_viewport_height = scroll_out.inner_rect.height();
            }
        });
        if let Some(token) = self.next.clone() {
            if ui
                .add_enabled(
                    self.can_load_more(),
                    egui::Button::new(crate::i18n::text("msg.a137dd0ef761bcd1")),
                )
                .clicked()
            {
                load_more_token = Some(token);
            }
        }
        if let Some(target) = delete_target {
            self.confirm_delete = Some(target);
        } else if let (Some(key), Location::Objects { .. }) = (download_key, &location) {
            self.start_picker(
                ui.ctx(),
                broker.as_deref_mut(),
                PickerAction::Download {
                    location: location.clone(),
                    key,
                },
            );
        } else if let (true, Location::Objects { .. }) = (upload_file, &location) {
            self.start_picker(
                ui.ctx(),
                broker.as_deref_mut(),
                PickerAction::Upload {
                    location: location.clone(),
                },
            );
        } else if let Some(location) = navigate {
            self.request(location, None);
        } else if let Some(token) = load_more_token {
            self.request(location, Some(token));
        }
    }
}

fn compute_virtual_scroll_offset(
    target_index: usize,
    total_rows: usize,
    row_height: f32,
    viewport_height: f32,
    current_offset: f32,
) -> Option<f32> {
    if total_rows == 0 || row_height <= 0.0 || viewport_height <= 0.0 {
        return None;
    }
    let idx = target_index.min(total_rows - 1);
    let row_top = idx as f32 * row_height;
    let row_bottom = row_top + row_height;
    let max_offset = (total_rows as f32 * row_height - viewport_height).max(0.0);
    let clamped = current_offset.clamp(0.0, max_offset);
    if row_top < clamped {
        Some(row_top.clamp(0.0, max_offset))
    } else if row_bottom > clamped + viewport_height {
        Some((row_bottom - viewport_height).clamp(0.0, max_offset))
    } else {
        None
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.cancel_active_test();
        if let Some(transfer) = &self.transfer {
            transfer.cancel.store(true, Ordering::Release);
        }
    }
}

fn build_s3_client(
    region: &str,
    credentials: &Credentials,
    custom_endpoint: Option<&str>,
    force_path_style: bool,
    uses_proxy: bool,
) -> Result<(Client, Option<crate::network_proxy::HttpBridge>)> {
    let bridge = if uses_proxy {
        Some(crate::network_proxy::HttpBridge::start()?)
    } else {
        None
    };
    let proxy = match &bridge {
        Some(bridge) => aws_smithy_http_client::proxy::ProxyConfig::all(bridge.url())
            .map_err(|_| anyhow::anyhow!(upload::UploadPhrase("msg.77993bb8e9fb3063")))?,
        None => aws_smithy_http_client::proxy::ProxyConfig::disabled(),
    };
    let http = aws_smithy_http_client::Builder::new().build_with_connector_fn(
        move |settings, _runtime| {
            let mut connector =
                aws_smithy_http_client::Connector::builder().proxy_config(proxy.clone());
            if let Some(settings) = settings {
                connector = connector.connector_settings(settings.clone());
            }
            connector
                .tls_provider(aws_smithy_http_client::tls::Provider::Rustls(
                    aws_smithy_http_client::tls::rustls_provider::CryptoMode::AwsLc,
                ))
                .build()
        },
    );
    let mut config_builder = aws_sdk_s3::Config::builder()
        .http_client(http)
        .behavior_version(BehaviorVersion::latest())
        .region(Region::new(region.to_owned()))
        .credentials_provider(credentials.clone())
        .force_path_style(force_path_style);
    if let Some(endpoint) = custom_endpoint {
        config_builder = config_builder.endpoint_url(endpoint.to_owned());
    }
    Ok((Client::from_conf(config_builder.build()), bridge))
}

fn ensure_active_client<'a>(
    active: &'a mut Option<(String, String, Client, Option<crate::network_proxy::HttpBridge>)>,
    region: &str,
    bucket: &str,
    credentials: &Credentials,
    custom_endpoint: Option<&str>,
    force_path_style: bool,
) -> Result<(&'a Client, Option<&'a crate::network_proxy::HttpBridge>)> {
    let uses_proxy = crate::network_proxy::connection_uses_proxy_for_s3(
        custom_endpoint.unwrap_or(""),
        region,
        bucket,
    );
    let proxy_binding = if uses_proxy {
        format!("proxy:{}", crate::network_proxy::connection_runtime_binding())
    } else {
        "direct".to_owned()
    };
    let rebuild = active
        .as_ref()
        .is_none_or(|(current, binding, _, _)| current != region || binding != &proxy_binding);
    if rebuild {
        let (client, bridge) = build_s3_client(
            region,
            credentials,
            custom_endpoint,
            force_path_style,
            uses_proxy,
        )?;
        *active = Some((region.to_owned(), proxy_binding, client, bridge));
    }
    let entry = active
        .as_ref()
        .context(upload::UploadPhrase("msg.054f295eccb5bf2c"))?;
    Ok((&entry.2, entry.3.as_ref()))
}

fn attach_proxy_error(
    error: anyhow::Error,
    bridge: Option<&crate::network_proxy::HttpBridge>,
) -> anyhow::Error {
    if let Some(detail) = bridge.and_then(|bridge| bridge.take_last_error()) {
        if !detail.trim().is_empty() {
            return error.context(detail);
        }
    }
    error
}

async fn execute_work(
    client: &Client,
    request: &Work,
    custom_endpoint: bool,
    allow_redirect: bool,
) -> Result<Update> {
    match request {
        Work::Page(req) => tokio::time::timeout(
            Duration::from_secs(25),
            page(
                client,
                Request {
                    location: req.location.clone(),
                    token: req.token.clone(),
                },
                allow_redirect,
            ),
        )
        .await
        .context(upload::UploadPhrase("msg.8dea275e065d486b"))?
        .map(|page| Update::Page {
            page,
            resolved_region: None,
        }),
        Work::Download {
            bucket,
            key,
            path,
            overwrite_confirmed,
            progress,
            ..
        } => download(
            client,
            bucket,
            key,
            progress,
            path.clone(),
            *overwrite_confirmed,
            allow_redirect,
        )
        .await
        .map(Update::Downloaded),
        Work::Upload {
            bucket,
            region,
            prefix,
            path,
            overwrite_confirmed,
            progress,
        } => {
            match upload::file(
                client,
                bucket,
                prefix,
                progress,
                path.clone(),
                *overwrite_confirmed,
                custom_endpoint,
            )
            .await
            {
                Ok(result) => Ok(Update::Uploaded(result)),
                Err(error) => {
                    if let Some(exists) = error.downcast_ref::<upload::AlreadyExists>() {
                        return Ok(Update::ConfirmOverwrite {
                            bucket: bucket.clone(),
                            region: region.clone(),
                            prefix: prefix.clone(),
                            path: path.clone(),
                            key: exists.key.clone(),
                        });
                    }
                    Err(error)
                }
            }
        }
        Work::CreatePrefix {
            bucket,
            region,
            prefix,
            name,
        } => create_prefix(client, bucket, region, prefix, name, allow_redirect).await,
        Work::DeleteObject { bucket, key, .. } => {
            tokio::time::timeout(
                Duration::from_secs(25),
                client.delete_object().bucket(bucket).key(key).send(),
            )
            .await
            .context(upload::UploadPhrase("msg.8dea275e065d486b"))?
            .map_err(|err| upload::sdk_error_to_anyhow(err, "msg.446735b44ef67b82", allow_redirect))?;
            Ok(Update::ObjectDeleted(key.clone()))
        }
        Work::RefreshCredentials { .. } => Ok(Update::CredentialsRefreshed),
    }
}

async fn create_prefix(
    client: &Client,
    bucket: &str,
    region: &str,
    prefix: &str,
    name: &str,
    allow_redirect: bool,
) -> Result<Update> {
    let key = format!("{prefix}{name}/");
    anyhow::ensure!(
        key.len() <= 1024,
        upload::UploadPhrase("msg.b6c02959c051c3fe")
    );
    match tokio::time::timeout(
        Duration::from_secs(25),
        client.head_object().bucket(bucket).key(&key).send(),
    )
    .await
    .context(upload::UploadPhrase("msg.8dea275e065d486b"))?
    {
        Ok(_) => {
            return Ok(Update::PrefixAlreadyExists {
                bucket: bucket.to_owned(),
                region: region.to_owned(),
                name: name.to_owned(),
                key,
            });
        }
        Err(err) if upload::is_not_found(&err) => {}
        Err(err) if upload::sdk_error_status(&err) == Some(403) => {}
        Err(err) => {
            return Err(upload::sdk_error_to_anyhow(
                err,
                "msg.446735b44ef67b82",
                allow_redirect,
            ));
        }
    }
    match tokio::time::timeout(
        Duration::from_secs(25),
        client
            .put_object()
            .bucket(bucket)
            .key(&key)
            .if_none_match("*")
            .body(aws_sdk_s3::primitives::ByteStream::from_static(b""))
            .send(),
    )
    .await
    .context(upload::UploadPhrase("msg.8dea275e065d486b"))?
    {
        Ok(_) => Ok(Update::PrefixCreated(name.to_owned())),
        Err(err) if upload::is_conditional_conflict(&err) => Ok(Update::PrefixAlreadyExists {
            bucket: bucket.to_owned(),
            region: region.to_owned(),
            name: name.to_owned(),
            key,
        }),
        Err(err) if upload::is_conditional_unsupported(&err) => Err(anyhow::anyhow!(
            "{}",
            upload::format_s3_sdk_error(&err)
        )
        .context(upload::UploadPhrase(
            "msg.99acfd56a3b5a0f6",
        ))),
        Err(err) => Err(upload::sdk_error_to_anyhow(
            err,
            "msg.446735b44ef67b82",
            allow_redirect,
        )),
    }
}

#[derive(Debug)]
struct HttpStatusCapture(Arc<AtomicU16>);

impl aws_sdk_s3::config::Intercept for HttpStatusCapture {
    fn name(&self) -> &'static str {
        "HttpStatusCapture"
    }

    fn read_before_deserialization(
        &self,
        context: &aws_sdk_s3::config::interceptors::BeforeDeserializationInterceptorContextRef<'_>,
        _runtime_components: &aws_sdk_s3::config::RuntimeComponents,
        _cfg: &mut aws_sdk_s3::config::ConfigBag,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync + 'static>> {
        self.0
            .store(context.response().status().as_u16(), Ordering::Release);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParsedContentRange {
    start: u64,
    end: u64,
    total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeResumeDecision {
    Append,
    UseFullBodyFromZero,
    RetryFreshFromZero,
    AbortMismatch,
}

fn parse_content_range(header: &str) -> Option<ParsedContentRange> {
    let rest = header.trim().strip_prefix("bytes ")?;
    let (range_part, total_part) = rest.split_once('/')?;
    if total_part.contains('/') {
        return None;
    }
    let (start_str, end_str) = range_part.split_once('-')?;
    if end_str.contains('-') {
        return None;
    }
    let start = start_str.trim().parse::<u64>().ok()?;
    let end = end_str.trim().parse::<u64>().ok()?;
    let total = total_part.trim().parse::<u64>().ok()?;
    if total == 0 || start > end || end >= total {
        return None;
    }
    Some(ParsedContentRange { start, end, total })
}

#[allow(clippy::too_many_arguments)]
fn validate_range_resume(
    expected_offset: u64,
    expected_total: Option<u64>,
    expected_etag: Option<&str>,
    expected_version: Option<&str>,
    http_status: Option<u16>,
    content_range: Option<&str>,
    content_length: Option<u64>,
    response_etag: Option<&str>,
    response_version: Option<&str>,
) -> RangeResumeDecision {
    if let Some(exp_etag) = expected_etag {
        match response_etag {
            Some(got) if got.trim() == exp_etag.trim() => {}
            _ => return RangeResumeDecision::AbortMismatch,
        }
    }
    if let Some(exp_ver) = expected_version {
        if let Some(got_ver) = response_version {
            if got_ver != exp_ver {
                return RangeResumeDecision::AbortMismatch;
            }
        }
    }
    if let Some(raw_range) = content_range {
        let Some(parsed) = parse_content_range(raw_range) else {
            return RangeResumeDecision::RetryFreshFromZero;
        };
        if let Some(exp_total) = expected_total {
            if parsed.total != exp_total {
                return RangeResumeDecision::AbortMismatch;
            }
        }
        let range_len = parsed
            .end
            .checked_sub(parsed.start)
            .and_then(|diff| diff.checked_add(1));
        if let Some(cl) = content_length {
            if Some(cl) != range_len {
                return RangeResumeDecision::RetryFreshFromZero;
            }
        }
        if (http_status == Some(206) || http_status.is_none())
            && parsed.start == expected_offset
            && parsed.end + 1 == parsed.total
        {
            return RangeResumeDecision::Append;
        }
        return RangeResumeDecision::RetryFreshFromZero;
    }
    if http_status != Some(200) {
        return RangeResumeDecision::RetryFreshFromZero;
    }
    if let Some(exp_total) = expected_total {
        match content_length {
            Some(cl) if cl == exp_total => RangeResumeDecision::UseFullBodyFromZero,
            Some(_) => RangeResumeDecision::AbortMismatch,
            None => RangeResumeDecision::RetryFreshFromZero,
        }
    } else {
        RangeResumeDecision::UseFullBodyFromZero
    }
}

async fn send_get_object_with_status(
    builder: aws_sdk_s3::operation::get_object::builders::GetObjectFluentBuilder,
    allow_redirect: bool,
) -> Result<(aws_sdk_s3::operation::get_object::GetObjectOutput, Option<u16>)> {
    let status = Arc::new(AtomicU16::new(0));
    let capture = HttpStatusCapture(status.clone());
    let output = tokio::time::timeout(
        Duration::from_secs(25),
        builder.customize().interceptor(capture).send(),
    )
    .await
    .context(upload::UploadPhrase("msg.879901509e2cf4d7"))?
    .map_err(|err| upload::sdk_error_to_anyhow(err, "msg.e1038d0e42fbb898", allow_redirect))?;
    let code = status.load(Ordering::Acquire);
    Ok((output, (code != 0).then_some(code)))
}

#[allow(clippy::too_many_arguments)]
async fn resume_download_response(
    client: &Client,
    bucket: &str,
    key: &str,
    bytes: &mut u64,
    expected: Option<u64>,
    etag: Option<&str>,
    version_id: Option<&str>,
    allow_redirect: bool,
    fresh_retries: &mut usize,
    temporary: &mut tempfile::NamedTempFile,
    progress: &Transfer,
) -> Result<aws_sdk_s3::operation::get_object::GetObjectOutput> {
    let mut range_req = client
        .get_object()
        .bucket(bucket)
        .key(key)
        .range(format!("bytes={}-", *bytes));
    if let Some(e) = etag {
        range_req = range_req.if_match(e);
    }
    if let Some(ver) = version_id {
        range_req = range_req.version_id(ver);
    }
    let (response, http_status) = send_get_object_with_status(range_req, allow_redirect).await?;
    let response_len = response
        .content_length()
        .and_then(|size| u64::try_from(size).ok());
    match validate_range_resume(
        *bytes,
        expected,
        etag,
        version_id,
        http_status,
        response.content_range(),
        response_len,
        response.e_tag(),
        response.version_id(),
    ) {
        RangeResumeDecision::Append => Ok(response),
        RangeResumeDecision::UseFullBodyFromZero => {
            temporary.as_file().set_len(0)?;
            temporary.as_file_mut().seek(SeekFrom::Start(0))?;
            *bytes = 0;
            progress.bytes.store(0, Ordering::Release);
            crate::ui_widgets::wake_ui();
            Ok(response)
        }
        RangeResumeDecision::AbortMismatch => {
            anyhow::bail!(upload::UploadPhrase("msg.10f6bf4b82ce6938"))
        }
        RangeResumeDecision::RetryFreshFromZero => {
            drop(response);
            if *fresh_retries >= 1 {
                anyhow::bail!(upload::UploadPhrase("msg.1ce403f969f6fed8"));
            }
            *fresh_retries += 1;
            let mut fresh_req = client.get_object().bucket(bucket).key(key);
            if let Some(e) = etag {
                fresh_req = fresh_req.if_match(e);
            }
            if let Some(ver) = version_id {
                fresh_req = fresh_req.version_id(ver);
            }
            let (fresh_response, fresh_status) =
                send_get_object_with_status(fresh_req, allow_redirect).await?;
            let fresh_len = fresh_response
                .content_length()
                .and_then(|size| u64::try_from(size).ok());
            match validate_range_resume(
                0,
                expected,
                etag,
                version_id,
                fresh_status,
                fresh_response.content_range(),
                fresh_len,
                fresh_response.e_tag(),
                fresh_response.version_id(),
            ) {
                RangeResumeDecision::UseFullBodyFromZero => {
                    temporary.as_file().set_len(0)?;
                    temporary.as_file_mut().seek(SeekFrom::Start(0))?;
                    *bytes = 0;
                    progress.bytes.store(0, Ordering::Release);
                    crate::ui_widgets::wake_ui();
                    Ok(fresh_response)
                }
                RangeResumeDecision::AbortMismatch => {
                    anyhow::bail!(upload::UploadPhrase("msg.10f6bf4b82ce6938"))
                }
                RangeResumeDecision::Append | RangeResumeDecision::RetryFreshFromZero => {
                    anyhow::bail!(upload::UploadPhrase("msg.1ce403f969f6fed8"))
                }
            }
        }
    }
}

async fn download(
    client: &Client,
    bucket: &str,
    key: &str,
    progress: &Transfer,
    path: PathBuf,
    overwrite_confirmed: bool,
    allow_redirect: bool,
) -> Result<Option<PathBuf>> {
    use crate::transfer_stage::local_destination;

    if progress.cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let path = local_destination(&path)?;
    crate::export_file::validate(&path)?;
    let parent = path
        .parent()
        .context(upload::UploadPhrase("msg.a136ae46e88317d8"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    let transfer = async {
        let (mut response, _initial_status) = send_get_object_with_status(
            client.get_object().bucket(bucket).key(key),
            allow_redirect,
        )
        .await?;
        let etag = response.e_tag().map(str::to_owned);
        let version_id = response.version_id().map(str::to_owned);
        let expected = response
            .content_length()
            .and_then(|size| u64::try_from(size).ok());
        if let Some(size) = expected {
            progress.total.store(size, Ordering::Release);
            crate::ui_widgets::wake_ui();
        }
        let mut bytes = 0_u64;
        let mut range_retries = 0usize;
        let mut fresh_retries = 0usize;
        let mut last_wake = Instant::now();
        loop {
            match tokio::time::timeout(Duration::from_secs(25), response.body.try_next()).await {
                Ok(Ok(Some(chunk))) => {
                    if progress.cancel.load(Ordering::Relaxed) {
                        return Ok(None);
                    }
                    temporary.write_all(&chunk)?;
                    bytes += chunk.len() as u64;
                    progress.bytes.store(bytes, Ordering::Relaxed);
                    if last_wake.elapsed() >= Duration::from_millis(100) {
                        last_wake = Instant::now();
                        crate::ui_widgets::wake_ui();
                    }
                }
                Ok(Ok(None)) => break,
                Ok(Err(stream_err)) => {
                    if range_retries < 4
                        && bytes > 0
                        && etag.is_some()
                        && expected.is_none_or(|size| bytes < size)
                    {
                        let mut resumed = None;
                        while range_retries < 4 {
                            let delay = upload::backoff_delay(range_retries);
                            range_retries += 1;
                            tokio::select! {
                                biased;
                                _ = wait_cancel(progress) => return Ok(None),
                                _ = tokio::time::sleep(delay) => {}
                            }
                            match resume_download_response(
                                client,
                                bucket,
                                key,
                                &mut bytes,
                                expected,
                                etag.as_deref(),
                                version_id.as_deref(),
                                allow_redirect,
                                &mut fresh_retries,
                                &mut temporary,
                                progress,
                            )
                            .await
                            {
                                Ok(next_response) => {
                                    resumed = Some(next_response);
                                    break;
                                }
                                Err(err)
                                    if err
                                        .downcast_ref::<upload::BucketRegionRedirect>()
                                        .is_some()
                                        || range_retries >= 4 =>
                                {
                                    return Err(err);
                                }
                                Err(_) => {}
                            }
                        }
                        if let Some(next_response) = resumed {
                            response = next_response;
                            continue;
                        }
                    }
                    return Err(stream_err).context(upload::UploadPhrase("msg.05559968bf9c2976"));
                }
                Err(timeout_err) => {
                    if range_retries < 4
                        && bytes > 0
                        && etag.is_some()
                        && expected.is_none_or(|size| bytes < size)
                    {
                        let mut resumed = None;
                        while range_retries < 4 {
                            let delay = upload::backoff_delay(range_retries);
                            range_retries += 1;
                            tokio::select! {
                                biased;
                                _ = wait_cancel(progress) => return Ok(None),
                                _ = tokio::time::sleep(delay) => {}
                            }
                            match resume_download_response(
                                client,
                                bucket,
                                key,
                                &mut bytes,
                                expected,
                                etag.as_deref(),
                                version_id.as_deref(),
                                allow_redirect,
                                &mut fresh_retries,
                                &mut temporary,
                                progress,
                            )
                            .await
                            {
                                Ok(next_response) => {
                                    resumed = Some(next_response);
                                    break;
                                }
                                Err(err)
                                    if err
                                        .downcast_ref::<upload::BucketRegionRedirect>()
                                        .is_some()
                                        || range_retries >= 4 =>
                                {
                                    return Err(err);
                                }
                                Err(_) => {}
                            }
                        }
                        if let Some(next_response) = resumed {
                            response = next_response;
                            continue;
                        }
                    }
                    return Err(timeout_err).context(upload::UploadPhrase("msg.82d3f30722f6c86b"));
                }
            }
        }
        anyhow::ensure!(
            expected.is_none_or(|size| size == bytes),
            upload::UploadPhrase("msg.1177e9d23236cfcb")
        );
        progress.bytes.store(bytes, Ordering::Release);
        crate::ui_widgets::wake_ui();
        let sync_handle = temporary.as_file().try_clone()?;
        tokio::task::spawn_blocking(move || sync_handle.sync_all())
            .await
            .map_err(|err| anyhow::anyhow!("{err}"))??;
        if progress.cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if overwrite_confirmed {
            crate::export_file::publish(temporary, &path)?;
        } else {
            temporary
                .persist_noclobber(&path)
                .map_err(|error| error.error)?;
            crate::export_file::success();
        }
        Ok(Some(path))
    };
    tokio::select! {
        biased;
        _ = wait_cancel(progress) => Ok(None),
        result = transfer => result,
    }
}

async fn wait_cancel_flag(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn wait_cancel(progress: &Transfer) {
    while !progress.cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn page(client: &Client, request: Request, allow_redirect: bool) -> Result<Page> {
    match request.location {
        Location::Buckets { .. } => {
            let result = client
                .list_buckets()
                .max_buckets(200)
                .set_continuation_token(request.token)
                .send()
                .await
                .map_err(|err| upload::sdk_error_to_anyhow(err, "msg.e87e11e5b93da9a9", false))?;
            let rows = result
                .buckets()
                .iter()
                .filter_map(|bucket| {
                    Some(Row::Bucket {
                        name: bucket.name()?.to_owned(),
                        region: bucket.bucket_region().map(str::to_owned),
                    })
                })
                .collect();
            Ok(Page {
                rows,
                next: result.continuation_token().map(str::to_owned),
            })
        }
        Location::Objects { bucket, prefix, .. } => {
            let result = client
                .list_objects_v2()
                .bucket(&bucket)
                .prefix(&prefix)
                .delimiter("/")
                .max_keys(200)
                .set_continuation_token(request.token)
                .send()
                .await
                .map_err(|err| {
                    upload::sdk_error_to_anyhow(err, "msg.446735b44ef67b82", allow_redirect)
                })?;
            let rows = result
                .common_prefixes()
                .iter()
                .filter_map(|entry| entry.prefix().map(|prefix| Row::Prefix(prefix.into())))
                .chain(result.contents().iter().filter_map(|object| {
                    let key = object.key()?;
                    if is_folder_placeholder(key, &prefix, object.size()) {
                        return None;
                    }
                    Some(Row::Object {
                        key: key.to_owned(),
                        size: object.size(),
                    })
                }))
                .collect();
            Ok(Page {
                rows,
                next: result.next_continuation_token().map(str::to_owned),
            })
        }
    }
}

fn is_folder_placeholder(key: &str, prefix: &str, size: Option<i64>) -> bool {
    !prefix.is_empty() && key == prefix && size.unwrap_or(0) == 0
}







#[allow(dead_code)]
fn normalize_s3_endpoint_for_match(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let scheme = parsed.scheme().to_ascii_lowercase();
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        let port_part = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
        let path = parsed.path().trim_end_matches('/');
        return Some(format!("{scheme}://{host}{port_part}{path}"));
    }
    Some(trimmed.to_ascii_lowercase())
}

#[allow(dead_code)]
fn normalize_s3_region_for_match(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "us-east-1".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}
