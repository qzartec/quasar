use anyhow::{Context, Result};
use aws_sdk_s3::{
    config::{BehaviorVersion, Credentials, Region},
    Client,
};
use eframe::egui;
use std::{
    io::Write,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc,
    },
    thread,
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

#[path = "s3_upload.rs"]
mod upload;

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
        progress: Arc<Transfer>,
    },
}

impl Work {
    fn region(&self) -> &str {
        match self {
            Self::Page(request) => request.location.region(),
            Self::Download { region, .. } | Self::Upload { region, .. } => region,
        }
    }
}

enum Update {
    Page(Page),
    Downloaded(Option<PathBuf>),
    Uploaded(Option<String>),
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

#[derive(Default)]
enum S3Text {
    #[default]
    Empty,
    Phrase(&'static str),
    Downloaded(std::path::PathBuf),
    Uploaded(String),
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
            Self::Spawn(error) => crate::tr_format!("msg.946028a057e39550", error = error),
            Self::Picker(error) => crate::tr_format!("msg.c6b9df78c0d73c03", error = error),
            Self::Error(error) => format!("{error:#}"),
        }
    }
}

#[derive(Default)]
pub struct Browser {
    vault_state: crate::saved_connections::PasswordState,
    pub visible: bool,
    saved: SavedProfiles,
    editing_index: Option<usize>,
    pending_key_migration: Option<(String, String, String, bool)>,
    profile_name: String,
    profile_group: String,
    region: String,
    access_key: String,
    secret: Zeroizing<String>,
    token: Zeroizing<String>,
    direct_bucket: String,
    connection: Option<Connection>,
    loading: bool,
    last_requested: Option<Location>,
    pending: Option<Request>,
    location: Option<Location>,
    rows: Vec<Row>,
    next: Option<String>,
    transfer: Option<Arc<Transfer>>,
    status: S3Text,
    error: S3Text,
    picker: Option<PendingPicker>,
    connection_generation: u64,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Profile {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) group: String,
    pub(crate) region: String,
    pub(crate) bucket: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) credential_name: Option<String>,
}
impl Profile {
    pub(crate) fn credential_key(&self) -> String {
        crate::saved_connections::credential_key(
            "s3",
            (
                self.region.trim(),
                self.bucket.trim(),
                self.group.trim(),
                self.credential_name
                    .as_deref()
                    .unwrap_or(self.name.as_str())
                    .trim(),
            ),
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
    profiles: Vec<Profile>,
    error: Option<ProfilesLoadError>,
}
impl Default for SavedProfiles {
    fn default() -> Self {
        match crate::storage::load("s3-profiles.json") {
            Ok(profiles) => Self {
                profiles,
                error: None,
            },
            Err(error) => Self {
                profiles: Vec::new(),
                error: Some(ProfilesLoadError(Arc::new(error))),
            },
        }
    }
}

impl Browser {
    pub(crate) fn has_active_connection(&self) -> bool {
        self.connection.is_some() || self.pending.is_some()
    }

    pub(crate) fn reload_external_profiles(&mut self) {
        if self.visible {
            return;
        }
        if let Ok(profiles) = crate::storage::load::<Vec<Profile>>("s3-profiles.json") {
            self.saved.profiles = profiles;
            self.saved.error = None;
        }
    }

    pub(crate) fn collect_errors(&self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::Protocol::S3;
        let error = match self.error {
            S3Text::Error(_) | S3Text::Spawn(_) => self.error.display(),
            _ => String::new(),
        };
        let endpoint = if !self.direct_bucket.is_empty() {
            &self.direct_bucket
        } else if !self.region.is_empty() {
            &self.region
        } else {
            "AWS"
        };
        journal.observe(S3, 0, &self.profile_name, endpoint, &error);
    }

    fn credential_key(&self) -> String {
        let name = self.profile_name.trim();
        let group = self.profile_group.trim();
        let region = self.region.trim();
        let bucket = self.direct_bucket.trim();
        let credential_name = self
            .editing_index
            .and_then(|idx| self.saved.profiles.get(idx))
            .filter(|profile| {
                profile.name.trim() == name
                    && profile.group.trim() == group
                    && profile.region.trim() == region
                    && profile.bucket.trim() == bucket
            })
            .or_else(|| {
                self.saved.profiles.iter().find(|profile| {
                    profile.name.trim() == name
                        && profile.group.trim() == group
                        && profile.region.trim() == region
                        && profile.bucket.trim() == bucket
                })
            })
            .and_then(|profile| profile.credential_name.as_deref());
        crate::saved_connections::credential_key(
            "s3",
            (
                region,
                bucket,
                group,
                credential_name.unwrap_or(name).trim(),
            ),
        )
    }
    pub(crate) fn saved_launch_pending(&self) -> bool {
        self.vault_state.connect
    }

    pub(crate) fn connect_saved(&mut self) {
        self.vault_state.arm_connect();
    }
    pub(crate) fn fill_saved(&mut self, key: &str, credentials: &crate::vault::Credentials) {
        if self.visible && self.credential_key() == key {
            if !self.vault_state.fill(key, credentials, &mut self.secret) {
                return;
            }
            if self.access_key.is_empty() {
                self.access_key = credentials.passphrase.clone();
            }
            if self.token.is_empty() {
                *self.token = credentials.gateway_password.clone();
            }
        }
    }
    pub(crate) fn process_vault(&mut self, vault: &mut crate::vault::Manager) {
        if let Some((old_key, new_key, label, clone_source)) = self.pending_key_migration.take() {
            vault.offer_key_migration(old_key, new_key, label, clone_source);
        }
        let key = self.credential_key();
        if self.vault_state.identity_changed(&key) {
            self.access_key.zeroize();
            self.token.zeroize();
        }
        let saving = self.vault_state.save;
        let requested = self.vault_state.prepare_without_store(
            vault,
            self.visible,
            key.clone(),
            &mut self.secret,
        );
        if saving {
            vault.store_deferred(
                key,
                format!("S3 · {}", self.profile_name),
                crate::vault::Credentials {
                    password: self.secret.to_string(),
                    passphrase: self.access_key.clone(),
                    gateway_password: self.token.to_string(),
                },
            );
        }
        if requested {
            self.connect();
        }
    }
    pub(crate) fn transfer_profiles(&self) -> &[Profile] {
        &self.saved.profiles
    }

    pub(crate) fn append_transferred_profiles(&mut self, profiles: Vec<Profile>) {
        self.saved.profiles.extend(profiles);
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
    pub fn edit_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<()> {
        anyhow::ensure!(
            self.connection.is_none(),
            upload::UploadPhrase("msg.31faa2b2e0e44dd0")
        );
        let p = crate::saved_connections::checked(&self.saved.profiles, entry)?;
        self.editing_index = Some(entry.index);
        self.profile_name = p.name;
        self.profile_group = p.group;
        self.region = p.region;
        self.direct_bucket = p.bucket;
        self.vault_state = Default::default();
        self.access_key.clear();
        self.secret.zeroize();
        self.token.zeroize();
        self.visible = true;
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
        crate::saved_connections::save("s3-profiles.json", &self.saved.profiles, &profiles)?;
        self.saved.profiles = profiles;
        Ok(duplicate)
    }
    pub fn remove_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<()> {
        self.saved.profiles =
            crate::saved_connections::remove("s3-profiles.json", &self.saved.profiles, entry)?;
        self.editing_index = match self.editing_index {
            Some(idx) if idx == entry.index => None,
            Some(idx) if idx > entry.index => Some(idx - 1),
            other => other,
        };
        Ok(())
    }
    fn save_profile(&mut self) -> Result<()> {
        if let Some(error) = &self.saved.error {
            return Err(anyhow::Error::new(error.clone()));
        }
        let name = self.profile_name.trim().to_owned();
        let group = self.profile_group.trim().to_owned();
        let region = self.region.trim().to_owned();
        let bucket = self.direct_bucket.trim().to_owned();
        anyhow::ensure!(
            !name.is_empty(),
            upload::UploadPhrase("msg.be6e502c9ef15a0d")
        );
        anyhow::ensure!(
            !region.is_empty()
                && region
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            upload::UploadPhrase("msg.c0d63ae6f6af24a3")
        );
        let mut profile = Profile {
            name: name.clone(),
            group: group.clone(),
            region: region.clone(),
            bucket: bucket.clone(),
            credential_name: None,
        };
        let mut profiles = self.saved.profiles.clone();
        let target_index = self
            .editing_index
            .filter(|&idx| idx < profiles.len())
            .or_else(|| {
                profiles
                    .iter()
                    .position(|p| p.name == profile.name && p.group == profile.group)
            });
        let old_profile = target_index.map(|idx| profiles[idx].clone());
        let saved_index = if let Some(idx) = target_index {
            let existing = &mut profiles[idx];
            if existing.name == profile.name
                && existing.group == profile.group
                && existing.region == profile.region
                && existing.bucket == profile.bucket
            {
                profile.credential_name.clone_from(&existing.credential_name);
            }
            *existing = profile.clone();
            idx
        } else {
            profiles.push(profile.clone());
            profiles.len() - 1
        };
        crate::saved_connections::save("s3-profiles.json", &self.saved.profiles, &profiles)?;
        self.saved.profiles = profiles;
        self.editing_index = Some(saved_index);
        self.profile_name = name;
        self.profile_group = group;
        self.region = region;
        self.direct_bucket = bucket;
        if let Some(old) = old_profile {
            let old_key = old.credential_key();
            let new_key = profile.credential_key();
            if old_key != new_key
                && self.secret.is_empty()
                && self.access_key.is_empty()
                && self.token.is_empty()
            {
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
    fn connect(&mut self) {
        self.connection_generation = self.connection_generation.wrapping_add(1);
        self.picker = None;
        self.error.clear();
        let region = self.region.trim();
        if region.is_empty()
            || !region
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            self.error = S3Text::Phrase("msg.3f5a40246c36fee6");
            return;
        }
        if self.access_key.trim().is_empty() || self.secret.is_empty() {
            self.error = S3Text::Phrase("msg.5f208d2e1d2a29cf");
            return;
        }
        let region = region.to_owned();
        self.region = region.clone();
        let access_key = self.access_key.trim().to_owned();
        let secret = std::mem::take(&mut self.secret);
        let token = std::mem::take(&mut self.token);
        let (requests, receive) = mpsc::sync_channel::<Work>(1);
        let (send, results) = mpsc::channel();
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
                let credentials = Credentials::new(
                    access_key,
                    secret.as_str().to_owned(),
                    (!token.is_empty()).then(|| token.as_str().to_owned()),
                    None,
                    "QUASAR",
                );
                drop(secret);
                drop(token);
                let mut active: Option<(String, String, Client, Option<crate::network_proxy::HttpBridge>)> = None;
                for request in receive {
                    let _runtime = runtime.enter();
                    let region = request.region();
                    let proxy_binding=crate::network_proxy::ai_binding();
                    if active.as_ref().is_none_or(|(current,binding,_,_)| current != region || binding != &proxy_binding) {
                        let bridge=if crate::network_proxy::connection_enabled() {match crate::network_proxy::HttpBridge::start(){Ok(bridge)=>Some(bridge),Err(error)=>{let _=send.send(Err(error));continue;}}}else{None};
                        let proxy=match &bridge {Some(bridge)=>match aws_smithy_http_client::proxy::ProxyConfig::all(bridge.url()){Ok(proxy)=>proxy,Err(_)=>{let _=send.send(Err(anyhow::anyhow!(upload::UploadPhrase("msg.77993bb8e9fb3063"))));continue;}},None=>aws_smithy_http_client::proxy::ProxyConfig::disabled()};
                        let http=aws_smithy_http_client::Builder::new().build_with_connector_fn(move |settings,_runtime| {
                            let mut connector=aws_smithy_http_client::Connector::builder().proxy_config(proxy.clone());
                            if let Some(settings)=settings{connector=connector.connector_settings(settings.clone());}
                            connector.tls_provider(aws_smithy_http_client::tls::Provider::Rustls(aws_smithy_http_client::tls::rustls_provider::CryptoMode::AwsLc)).build()
                        });
                        let config = aws_sdk_s3::Config::builder()
                            .http_client(http)
                            .behavior_version(BehaviorVersion::latest())
                            .region(Region::new(region.to_owned()))
                            .credentials_provider(credentials.clone())
                            .build();
                        active = Some((region.to_owned(),proxy_binding,Client::from_conf(config),bridge));
                    }
                    let client = &active.as_ref().expect("S3 client").2;
                    let result = runtime.block_on(async {
                        match request {
                            Work::Page(request) => {
                                tokio::time::timeout(Duration::from_secs(25), page(client, request))
                                    .await
                                    .context(upload::UploadPhrase("msg.8dea275e065d486b"))?
                                    .map(Update::Page)
                            }
                            Work::Download {
                                bucket,
                                key,
                                path,
                                overwrite_confirmed,
                                progress,
                                ..
                            } => download(client, &bucket, &key, &progress, path, overwrite_confirmed)
                                .await
                                .map(Update::Downloaded),
                            Work::Upload {
                                bucket,
                                prefix,
                                path,
                                progress,
                                ..
                            } => {
                                if progress.upload_start.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
                                    Ok(Update::Uploaded(None))
                                } else {
                                    upload::file(client, &bucket, &prefix, &progress, path)
                                        .await
                                        .map(Update::Uploaded)
                                }
                            },
                        }
                    });
                    if send.send(result).is_err() {
                        break;
                    }
                }
            }) {
            Ok(_) => {
                self.connection = Some(Connection { requests, results });
                let bucket = self.direct_bucket.trim().to_owned();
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
            Err(error) => self.error = S3Text::Spawn(error.to_string()),
        }
    }

    fn request(&mut self, location: Location, token: Option<String>) {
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
                self.error.clear();
            }
            Err(_) => self.error = S3Text::Phrase("msg.5dc265b839104c82"),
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
                self.error.clear();
                self.status.clear();
            }
            Err(_) => self.error = S3Text::Phrase("msg.5dc265b839104c82"),
        }
    }

    fn poll(&mut self) {
        let Some(connection) = &self.connection else {
            return;
        };
        match connection.results.try_recv() {
            Ok(Ok(Update::Page(page))) => {
                if let Some(request) = self.pending.take() {
                    if request.token.is_none() {
                        self.rows.clear();
                    }
                    self.location = Some(request.location);
                }
                self.rows.extend(page.rows);
                self.next = page.next;
                self.loading = false;
            }
            Ok(Ok(Update::Downloaded(path))) => {
                self.transfer = None;
                self.loading = false;
                self.status =
                    path.map_or(S3Text::Phrase("msg.550e2328356a8e3c"), S3Text::Downloaded);
            }
            Ok(Ok(Update::Uploaded(key))) => {
                self.transfer = None;
                self.loading = false;
                if let Some(key) = key {
                    self.status = S3Text::Uploaded(key);
                    if let Some(location) = self.location.clone() {
                        self.request(location, None);
                    }
                } else {
                    self.status = S3Text::Phrase("msg.588c29cbe7b88ba2");
                }
            }
            Ok(Err(error)) => {
                self.pending = None;
                self.transfer = None;
                self.loading = false;
                self.error = S3Text::Error(error);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.disconnect();
                self.error = S3Text::Phrase("msg.054f295eccb5bf2c");
            }
        }
    }

    fn disconnect(&mut self) {
        self.picker = None;
        self.connection_generation = self.connection_generation.wrapping_add(1);
        if let Some(progress) = self.transfer.take() {
            progress.cancel.store(true, Ordering::Relaxed);
        }
        self.connection = None;
        self.loading = false;
        self.last_requested = None;
        self.pending = None;
        self.location = None;
        self.rows.clear();
        self.next = None;
        self.status.clear();
        self.secret.zeroize();
        self.token.zeroize();
    }

    fn connection_fields(&mut self, ui: &mut egui::Ui) {
        let labels = [
            crate::i18n::text("msg.907efbd4ce48253b"),
            crate::i18n::text("msg.1da7e9372e2f45a2"),
            crate::i18n::text("msg.6c72eaac4d284f3f"),
            crate::i18n::text("msg.96e55503b3f28bf0"),
            crate::i18n::text("msg.d172b2fce8a28eb9"),
            crate::i18n::text("msg.2a373c6b850cefcf"),
            crate::i18n::text("msg.ec1808413ddcb0bf"),
        ];
        let caption_width = crate::ui_widgets::measure_caption_width(ui, &labels);
        let name_width = crate::ui_widgets::measure_caption_width(
            ui,
            &[crate::i18n::text("msg.1da7e9372e2f45a2")],
        );
        let min_two_fields = caption_width + name_width + 260.0 + 3.0 * ui.spacing().item_spacing.x;
        if ui.available_width() >= min_two_fields {
            crate::ui_widgets::connection_field_with_width(
                ui,
                crate::i18n::text("msg.907efbd4ce48253b"),
                caption_width,
                |ui| {
                    let field_width = ((ui.available_width()
                        - name_width
                        - 2. * ui.spacing().item_spacing.x)
                        * 0.5)
                        .max(120.);
                    ui.add_sized(
                        [field_width, 28.],
                        egui::TextEdit::singleline(&mut self.profile_group),
                    );
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.1da7e9372e2f45a2"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.profile_name)
                            .desired_width(f32::INFINITY),
                    );
                },
            );
        } else {
            crate::ui_widgets::connection_field_with_width(
                ui,
                crate::i18n::text("msg.907efbd4ce48253b"),
                caption_width,
                |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.profile_group)
                            .desired_width(f32::INFINITY),
                    );
                },
            );
            crate::ui_widgets::connection_field_with_width(
                ui,
                crate::i18n::text("msg.1da7e9372e2f45a2"),
                caption_width,
                |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.profile_name)
                            .desired_width(f32::INFINITY),
                    );
                },
            );
        }
        for (label, value, secret) in [
            (
                crate::i18n::text("msg.6c72eaac4d284f3f"),
                &mut self.region,
                false,
            ),
            (
                crate::i18n::text("msg.96e55503b3f28bf0"),
                &mut self.access_key,
                false,
            ),
            (
                crate::i18n::text("msg.d172b2fce8a28eb9"),
                &mut *self.secret,
                true,
            ),
            (
                crate::i18n::text("msg.2a373c6b850cefcf"),
                &mut *self.token,
                true,
            ),
            (
                crate::i18n::text("msg.ec1808413ddcb0bf"),
                &mut self.direct_bucket,
                false,
            ),
        ] {
            crate::ui_widgets::connection_field_with_width(ui, label, caption_width, |ui| {
                if secret {
                    self.vault_state.field(ui, value);
                } else {
                    ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
                }
            });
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
        if let Some(pending) = &self.picker {
            if let Some(reply) = pending.ticket.try_take() {
                let pending = self.picker.take().expect("picker exists");
                if pending.generation == self.connection_generation
                    && self.connection.is_some()
                    && crate::ui_dialogs::owner_identity_live(ctx, pending.owner)
                {
                    match reply {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            if let Some(path) = selection.paths.into_iter().next() {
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
                                        self.start_transfer(
                                            TransferKind::Upload,
                                            move |progress| Work::Upload {
                                                bucket,
                                                region,
                                                prefix,
                                                path,
                                                progress,
                                            },
                                        );
                                    }
                                    _ => {}
                                }
                            }
                        }
                        crate::file_picker_broker::Reply::Cancelled => {}
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = S3Text::Picker(error.to_string())
                        }
                    }
                }
            }
        }
        let mut open = true;
        crate::ui_dialogs::Window::new("msg.1b651a3d59685c51")
            .open(&mut open)
            .owner_modal(self.connection.is_none())
            .default_width(690.0)
            .show(ctx, |ui| {
                if self.connection.is_none() {
                    self.connection_fields(ui);
                    if let Some(error) = &self.saved.error {
                        crate::ui_widgets::error_notification(ui, &error.to_string());
                    }
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if crate::ui_widgets::profile_save_button(
                            ui,
                            self.saved.profiles.iter().any(|p| p.name == self.profile_name.trim() && p.group == self.profile_group.trim()),
                            crate::i18n::text("msg.1e62f28f434d7625"),
                            true,
                        ) {
                            match self.save_profile() {
                                Ok(()) => self.vault_state.save = true,
                                Err(error) => self.error = S3Text::Error(error),
                            }
                        }
                        if crate::ui_widgets::primary_enabled(
                            ui,
                            crate::i18n::text("msg.36b4c0b07f08c596"),
                            !self.region.trim().is_empty()
                                && !self.access_key.trim().is_empty()
                                && !self.secret.is_empty(),
                        )
                        .clicked()
                        {
                            self.vault_state.connect = true;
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
                        if self.loading {
                            ui.spinner();
                        }
                    });
                    if let Some(transfer) = &self.transfer {
                        let bytes = transfer.bytes.load(Ordering::Relaxed);
                        let total = transfer.total.load(Ordering::Relaxed);
                        if total != u64::MAX {
                            let fraction =
                                (bytes as f64 / total.max(1) as f64).clamp(0.0, 1.0) as f32;
                            ui.add(egui::ProgressBar::new(fraction).text(crate::tr_format!(
                                "msg.589e1285bbf8e1ce",
                                bytes = bytes,
                                total = total
                            )));
                        } else {
                            let status = match transfer.kind {
                                TransferKind::Download => crate::i18n::phrase(
                                    "msg.d368fd5a58facc94",
                                    &[("bytes", bytes.to_string())],
                                ),
                                TransferKind::Upload => crate::i18n::phrase(
                                    "msg.1b2ee9c3e1b2a66e",
                                    &[("bytes", bytes.to_string())],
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
                            transfer.cancel.store(true, Ordering::Relaxed);
                        }
                    }
                    self.show_page(ui, &mut broker);
                }
                if !self.status.is_empty() {
                    ui.label(self.status.display());
                }
                crate::ui_widgets::error_notification(
                    ui,
                    &crate::connection_errors::describe("S3", &self.error.display()),
                );
            });
        self.visible = open;
        if !open {
            self.editing_index = None;
            self.picker = None;
            self.cancel_unstarted_upload();
        }
        if !open && self.connection.is_none() {
            self.secret.zeroize();
            self.token.zeroize();
        }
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
                    crate::file_picker::Mode::OpenFile,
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
            let request = crate::file_picker::Request {
                id: egui::Id::new("s3-transfer-picker"),
                owner: viewport,
                title: Some(title),
                mode,
                directory: directories::BaseDirs::new()
                    .map(|dirs| dirs.home_dir().to_path_buf())
                    .unwrap_or_default(),
                suggested_name,
                filters: Vec::new(),
            };
            match broker.client().submit(request, owner) {
                Ok(ticket) => {
                    self.error.clear();
                    self.picker = Some(PendingPicker {
                        ticket,
                        owner,
                        generation: self.connection_generation,
                        action,
                    });
                }
                Err(_) => self.error = S3Text::Phrase("msg.cc993a7d4be5ccd4"),
            }
        } else {
            self.error = S3Text::Phrase("msg.cc993a7d4be5ccd4");
        }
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
        let mut upload_file = false;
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
                        ui.monospace(format!("s3://{bucket}/{prefix}"));
                        upload_file = ui
                            .button(crate::i18n::text("msg.67c277e591be6ed3"))
                            .clicked();
                    }
                }
                if ui
                    .small_button(crate::i18n::text("msg.603e460bf59cac0f"))
                    .clicked()
                {
                    navigate = Some(location.clone());
                }
            });
            if self.rows.is_empty() {
                ui.label(crate::i18n::text("msg.d7315ed78d852a3a"));
            }
            egui::ScrollArea::both().max_height(380.0).show(ui, |ui| {
                for row in &self.rows {
                    match row {
                        Row::Bucket { name, region } => {
                            if ui.button(name).clicked() {
                                navigate = Some(Location::Objects {
                                    bucket: name.clone(),
                                    region: region
                                        .clone()
                                        .unwrap_or_else(|| location.region().to_owned()),
                                    prefix: String::new(),
                                });
                            }
                        }
                        Row::Prefix(path) => {
                            if let Location::Objects {
                                bucket,
                                region,
                                prefix,
                            } = &location
                            {
                                if ui
                                    .button(path.strip_prefix(prefix.as_str()).unwrap_or(path))
                                    .clicked()
                                {
                                    navigate = Some(Location::Objects {
                                        bucket: bucket.clone(),
                                        region: region.clone(),
                                        prefix: path.clone(),
                                    });
                                }
                            }
                        }
                        Row::Object { key, size } => {
                            ui.horizontal(|ui| {
                                let prefix = match &location {
                                    Location::Objects { prefix, .. } => prefix.as_str(),
                                    _ => "",
                                };
                                ui.monospace(key.strip_prefix(prefix).unwrap_or(key));
                                if let Some(size) = size {
                                    ui.small(crate::tr_format!(
                                        "msg.18928a685c988e90",
                                        size = size
                                    ));
                                }
                                if ui
                                    .small_button(crate::i18n::text("msg.87d1b12d1538563c"))
                                    .clicked()
                                {
                                    download_key = Some(key.clone());
                                }
                            });
                        }
                    }
                }
            });
        });
        if let (Some(key), Location::Objects { .. }) = (download_key, &location) {
            self.start_picker(
                ui.ctx(),
                broker.as_deref_mut(),
                PickerAction::Download {
                    location: location.clone(),
                    key,
                },
            );
        } else if let (
            true,
            Location::Objects {
                bucket,
                region,
                prefix,
            },
        ) = (upload_file, &location)
        {
            let _ = (bucket, region, prefix);
            self.start_picker(
                ui.ctx(),
                broker.as_deref_mut(),
                PickerAction::Upload {
                    location: location.clone(),
                },
            );
        } else if let Some(location) = navigate {
            self.request(location, None);
        } else if let Some(token) = self.next.clone() {
            if ui
                .add_enabled(
                    self.can_load_more(),
                    egui::Button::new(crate::i18n::text("msg.a137dd0ef761bcd1")),
                )
                .clicked()
            {
                self.request(location, Some(token));
            }
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(transfer) = &self.transfer {
            transfer.cancel.store(true, Ordering::Relaxed);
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
        let mut response = tokio::time::timeout(
            Duration::from_secs(25),
            client.get_object().bucket(bucket).key(key).send(),
        )
        .await
        .context(upload::UploadPhrase("msg.879901509e2cf4d7"))?
        .context(upload::UploadPhrase("msg.e1038d0e42fbb898"))?;
        let etag = response.e_tag().map(str::to_owned);
        let expected = response
            .content_length()
            .and_then(|size| u64::try_from(size).ok());
        if let Some(size) = expected {
            progress.total.store(size, Ordering::Relaxed);
        }
        let mut bytes = 0_u64;
        let mut range_retries = 0usize;
        loop {
            match tokio::time::timeout(Duration::from_secs(25), response.body.try_next()).await {
                Ok(Ok(Some(chunk))) => {
                    if progress.cancel.load(Ordering::Relaxed) {
                        return Ok(None);
                    }
                    temporary.write_all(&chunk)?;
                    bytes += chunk.len() as u64;
                    progress.bytes.store(bytes, Ordering::Relaxed);
                }
                Ok(Ok(None)) => break,
                Ok(Err(stream_err)) => {
                    if range_retries < 3
                        && bytes > 0
                        && etag.is_some()
                        && expected.is_some_and(|size| bytes < size)
                    {
                        range_retries += 1;
                        tokio::time::sleep(Duration::from_millis(250 * range_retries as u64)).await;
                        response = tokio::time::timeout(
                            Duration::from_secs(25),
                            client
                                .get_object()
                                .bucket(bucket)
                                .key(key)
                                .range(format!("bytes={bytes}-"))
                                .if_match(etag.as_deref().unwrap_or_default())
                                .send(),
                        )
                        .await
                        .context(upload::UploadPhrase("msg.879901509e2cf4d7"))?
                        .context(upload::UploadPhrase("msg.e1038d0e42fbb898"))?;
                        continue;
                    }
                    return Err(stream_err).context(upload::UploadPhrase("msg.05559968bf9c2976"));
                }
                Err(timeout_err) => {
                    if range_retries < 3
                        && bytes > 0
                        && etag.is_some()
                        && expected.is_some_and(|size| bytes < size)
                    {
                        range_retries += 1;
                        response = tokio::time::timeout(
                            Duration::from_secs(25),
                            client
                                .get_object()
                                .bucket(bucket)
                                .key(key)
                                .range(format!("bytes={bytes}-"))
                                .if_match(etag.as_deref().unwrap_or_default())
                                .send(),
                        )
                        .await
                        .context(upload::UploadPhrase("msg.879901509e2cf4d7"))?
                        .context(upload::UploadPhrase("msg.e1038d0e42fbb898"))?;
                        continue;
                    }
                    return Err(timeout_err).context(upload::UploadPhrase("msg.82d3f30722f6c86b"));
                }
            }
        }
        anyhow::ensure!(
            expected.is_none_or(|size| size == bytes),
            upload::UploadPhrase("msg.1177e9d23236cfcb")
        );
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

async fn wait_cancel(progress: &Transfer) {
    while !progress.cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn page(client: &Client, request: Request) -> Result<Page> {
    match request.location {
        Location::Buckets { .. } => {
            let result = client
                .list_buckets()
                .max_buckets(200)
                .set_continuation_token(request.token)
                .send()
                .await
                .context(upload::UploadPhrase("msg.e87e11e5b93da9a9"))?;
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
            let result = match client
                .list_objects_v2()
                .bucket(&bucket)
                .prefix(&prefix)
                .delimiter("/")
                .max_keys(200)
                .set_continuation_token(request.token)
                .send()
                .await
            {
                Ok(result) => result,
                Err(error) => {
                    if let Some(actual_region) = extract_bucket_region(&error) {
                        return Err(anyhow::anyhow!(
                            "x-amz-bucket-region={actual_region}: {}",
                            aws_sdk_s3::error::DisplayErrorContext(&error)
                        ))
                        .context(upload::UploadPhrase("msg.446735b44ef67b82"));
                    }
                    return Err(error).context(upload::UploadPhrase("msg.446735b44ef67b82"));
                }
            };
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

fn extract_bucket_region<E>(error: &aws_sdk_s3::error::SdkError<E>) -> Option<String> {
    let raw = match error {
        aws_sdk_s3::error::SdkError::ServiceError(service) => service.raw(),
        aws_sdk_s3::error::SdkError::ResponseError(response) => response.raw(),
        _ => return None,
    };
    raw.headers()
        .get("x-amz-bucket-region")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}




