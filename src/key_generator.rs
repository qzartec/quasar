use anyhow::{Context, Result};
use eframe::egui;
use rand_core::OsRng;
use ssh_key::{private::RsaKeypair, Algorithm, EcdsaCurve, HashAlg, LineEnding, PrivateKey};
use std::{
    collections::HashMap,
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeployKeyRequest {
    pub private_path: PathBuf,
    pub public_path: PathBuf,
    pub public_key: String,
    pub fingerprint: String,
}

struct Generated {
    algorithm: KeyType,
    private_path: PathBuf,
    public_path: PathBuf,
    public_key: String,
    fingerprint: String,
}

enum KeygenEvent {
    Confirm(PathBuf, mpsc::Sender<bool>),
    Finished(Result<Option<Generated>>),
}

struct KeygenDraft {
    comment: String,
    password: Zeroizing<String>,
    encrypted: bool,
    key_type: KeyType,
}

fn write_selected(
    path: &Path,
    bytes: &[u8],
    overwrite_confirmed: bool,
    restrict_owner: bool,
) -> Result<()> {
    crate::export_file::validate(path)?;
    if overwrite_confirmed {
        crate::export_file::write_silent(path, bytes)?;
        if restrict_owner {
            crate::network_proxy::restrict_file_to_current_user(path)?;
        }
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(
        path.parent()
            .context(crate::i18n::text("msg.08764e56e36ec9aa"))?,
    )?;
    if restrict_owner {
        crate::network_proxy::restrict_file_to_current_user(file.path())?;
    }
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    if restrict_owner {
        crate::network_proxy::restrict_file_to_current_user(path)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum KeyType {
    #[default]
    Ed25519,
    Ecdsa(EcdsaCurve),
    Rsa(u16),
}

impl KeyType {
    const ALL: [Self; 7] = [
        Self::Ed25519,
        Self::Ecdsa(EcdsaCurve::NistP256),
        Self::Ecdsa(EcdsaCurve::NistP384),
        Self::Ecdsa(EcdsaCurve::NistP521),
        Self::Rsa(2048),
        Self::Rsa(3072),
        Self::Rsa(4096),
    ];

    fn label(self) -> String {
        match self {
            Self::Ed25519 => "Ed25519".into(),
            Self::Ecdsa(curve) => format!("ECDSA · {}", curve.as_str()),
            Self::Rsa(bits) => crate::tr_format!("msg.c21b8b0530bef37a", bits = bits),
        }
    }

    fn filename(self) -> &'static str {
        match self {
            Self::Ed25519 => "id_ed25519",
            Self::Ecdsa(_) => "id_ecdsa",
            Self::Rsa(_) => "id_rsa",
        }
    }

    fn generate(self, comment: String) -> Result<PrivateKey> {
        let mut key = match self {
            Self::Ed25519 => PrivateKey::random(&mut OsRng, Algorithm::Ed25519)?,
            Self::Ecdsa(curve) => PrivateKey::random(&mut OsRng, Algorithm::Ecdsa { curve })?,
            Self::Rsa(bits) => {
                return Ok(PrivateKey::new(
                    RsaKeypair::random(&mut OsRng, usize::from(bits))?.into(),
                    comment,
                )?)
            }
        };
        key.set_comment(comment);
        Ok(key)
    }
}

#[derive(Default)]
enum KeygenFeedback {
    #[default]
    None,
    Raw(String),
    Spawn(String),
    Picker(String),
}
impl KeygenFeedback {
    fn display(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Raw(error) => error.clone(),
            Self::Spawn(error) => crate::tr_format!("msg.96b679a549faa029", error = error),
            Self::Picker(error) => {
                crate::i18n::phrase("msg.c6b9df78c0d73c03", &[("error", error.clone())])
            }
        }
    }
}

pub struct Manager {
    pub visible: bool,
    comment: String,
    key_type: KeyType,
    encrypted: bool,
    password: Zeroizing<String>,
    confirmation: Zeroizing<String>,
    pending: Option<Receiver<KeygenEvent>>,
    confirm: Option<(PathBuf, mpsc::Sender<bool>)>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        KeygenDraft,
    )>,
    worker_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    worker_owner: Option<crate::ui_dialogs::OwnerIdentity>,
    generated: Option<Generated>,
    deploy_request: Option<DeployKeyRequest>,
    deploy_modal: Option<DeployModalState>,
    deploy_pub_picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
    )>,
    deploy_pub_picker_request: Option<egui::ViewportId>,
    deploy_rejected_credential_id: Option<String>,
    error: KeygenFeedback,
    error_key: Option<&'static str>,
    
}

struct DeployModalState {
    request: DeployKeyRequest,
    selected_index: usize,
    ad_hoc_session: Option<crate::session::Session>,
    user_edited_key: bool,
    hydrated_profile_index: Option<usize>,
    password: Zeroizing<String>,
    passphrase: Zeroizing<String>,
    editable_public_key: bool,
    pending: Option<Receiver<Result<crate::ssh_key_deploy::DeployOutcome>>>,
    pending_credential_id: Option<String>,
    outcome: Option<crate::ssh_key_deploy::DeployOutcome>,
    error: String,
    applied: bool,
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            visible: false,
            comment: String::new(),
            key_type: KeyType::default(),
            encrypted: true,
            password: Zeroizing::new(String::new()),
            confirmation: Zeroizing::new(String::new()),
            pending: None,
            confirm: None,
            picker: None,
            worker_cancel: None,
            worker_owner: None,
            generated: None,
            deploy_request: None,
            deploy_modal: None,
            deploy_pub_picker: None,
            deploy_pub_picker_request: None,
            deploy_rejected_credential_id: None,
            error: KeygenFeedback::None,
            error_key: None,
            
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl Manager {
    
    
    
    
    
    fn start(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::ViewportId,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        self.error = KeygenFeedback::None;
        self.error_key = None;
        if self.comment.chars().any(char::is_control) {
            self.error_key = Some("msg.1383082b0f2f42a5");
            return;
        }
        if self.encrypted
            && (self.password.is_empty() || self.password.as_str() != self.confirmation.as_str())
        {
            self.error_key = Some("msg.9dd9f0cf14549ff3");
            return;
        }
        let comment = self.comment.trim().to_owned();
        let password = std::mem::replace(&mut self.password, Zeroizing::new(String::new()));
        self.confirmation.zeroize();
        let encrypted = self.encrypted;
        let key_type = self.key_type;
        
        #[cfg(not(test))]
        let owned_directory: Option<PathBuf> = None;
        let directory = if let Some(directory) = owned_directory {
            directory
        } else if let Some(home) = directories::BaseDirs::new() {
            let ssh = home.home_dir().join(".ssh");
            if ssh.is_dir() {
                ssh
            } else {
                home.home_dir().to_path_buf()
            }
        } else {
            PathBuf::new()
        };
        let (Some(owner), Some(broker)) =
            (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
        else {
            self.error_key = Some("msg.cc993a7d4be5ccd4");
            return;
        };
        broker.activate_owner(owner);
        let request = crate::file_picker::Request {
            id: egui::Id::unique("key-generator-private-picker"),
            owner: viewport,
            title: Some("msg.eb124799ea759ae6"),
            mode: crate::file_picker::Mode::SaveFile,
            directory,
            suggested_name: key_type.filename().into(),
            filters: Vec::new(),
        };
        match broker.client().submit(request, owner) {
            Ok(ticket) => {
                self.picker = Some((
                    ticket,
                    owner,
                    KeygenDraft {
                        comment,
                        password,
                        encrypted,
                        key_type,
                    },
                ))
            }
            Err(_) => self.error_key = Some("msg.cc993a7d4be5ccd4"),
        }
    }

    fn start_worker(
        &mut self,
        ctx: &egui::Context,
        owner: crate::ui_dialogs::OwnerIdentity,
        path: PathBuf,
        private_overwrite: bool,
        draft: KeygenDraft,
    ) {
        let KeygenDraft {
            comment,
            password,
            encrypted,
            key_type,
        } = draft;
        let (send, receive) = mpsc::channel();
        let cancellation = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_cancel = cancellation.clone();
        let repaint = ctx.clone();
        match thread::Builder::new()
            .name("codebase-keygen".into())
            .spawn(move || {
                let result = (|| -> Result<Option<Generated>> {
                    let public_path = path.with_file_name({
                        let mut n = path
                            .file_name()
                            .context(crate::i18n::text("msg.97e6332bf4d3b000"))?
                            .to_os_string();
                        n.push(".pub");
                        n
                    });
                    let public_overwrite = public_path.exists();
                    if public_overwrite {
                        let (answer, wait) = mpsc::channel();
                        if send
                            .send(KeygenEvent::Confirm(public_path.clone(), answer))
                            .is_err()
                        {
                            return Ok(None);
                        }
                        repaint.request_repaint();
                        if !wait.recv().unwrap_or(false) {
                            return Ok(None);
                        }
                    }
                    crate::export_file::validate(&path)?;
                    crate::export_file::validate(&public_path)?;
                    let staging = tempfile::tempdir_in(
                        path.parent()
                            .context(crate::i18n::text("msg.08764e56e36ec9aa"))?,
                    )?;
                    let mut generated = generate(
                        &staging.path().join("key"),
                        key_type,
                        comment,
                        encrypted.then_some(password.as_bytes()),
                    )?;
                    if worker_cancel.load(std::sync::atomic::Ordering::Acquire) {
                        return Ok(None);
                    }
                    let public = std::fs::read(&generated.public_path)?;
                    let secret = Zeroizing::new(std::fs::read(&generated.private_path)?);
                    if worker_cancel.load(std::sync::atomic::Ordering::Acquire) {
                        return Ok(None);
                    }
                    if worker_cancel.load(std::sync::atomic::Ordering::Acquire) {
                        return Ok(None);
                    }
                    write_selected(&path, &secret, private_overwrite, true)?;
                    let public_result = if worker_cancel.load(std::sync::atomic::Ordering::Acquire)
                    {
                        Err(anyhow::anyhow!(crate::i18n::text("msg.00cbde2e74dd1cfc")))
                    } else {
                        write_selected(&public_path, &public, public_overwrite, false)
                    };
                    public_result.with_context(|| {
                        crate::tr_format!("msg.2494341c0b58e664", path.display())
                    })?;
                    crate::export_file::success();
                    generated.private_path = path;
                    generated.public_path = public_path;
                    Ok(Some(generated))
                })();
                let _ = send.send(KeygenEvent::Finished(result));
                repaint.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(receive);
                self.worker_cancel = Some(cancellation);
                self.worker_owner = Some(owner);
            }
            Err(error) => self.error = KeygenFeedback::Spawn(error.to_string()),
        }
    }

    pub fn take_deploy_request(&mut self) -> Option<DeployKeyRequest> {
        self.deploy_request.take()
    }

    pub fn apply_private_key_to_session(profile: &mut crate::session::Session, private_path: &Path) {
        crate::ssh_key_deploy::apply_private_key_to_profile(profile, private_path);
    }

    pub fn derive_sibling_private_key_path(public_path: &Path) -> PathBuf {
        let is_pub = public_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pub"));
        if !is_pub {
            return PathBuf::new();
        }
        let sibling = public_path.with_extension("");
        if !sibling.as_os_str().is_empty() && sibling.is_file() {
            sibling
        } else {
            PathBuf::new()
        }
    }

    pub fn load_public_key_file(public_path: &Path) -> Result<DeployKeyRequest> {
        let meta = std::fs::metadata(public_path)
            .with_context(|| crate::i18n::text("msg.227e7cdf3d2eb95a").to_owned())?;
        anyhow::ensure!(
            meta.is_file() && meta.len() <= 64 * 1024,
            crate::i18n::text("msg.227e7cdf3d2eb95a")
        );
        let raw = std::fs::read_to_string(public_path)
            .with_context(|| crate::i18n::text("msg.227e7cdf3d2eb95a").to_owned())?;
        let validated = crate::ssh_key_deploy::validate_public_key(&raw)?;
        let private_path = Self::derive_sibling_private_key_path(public_path);
        Ok(DeployKeyRequest {
            private_path,
            public_path: public_path.to_path_buf(),
            public_key: validated.openssh_line,
            fingerprint: validated.fingerprint,
        })
    }

    pub fn read_public_key_bundle_for_session(
        profile: &crate::session::Session,
    ) -> DeployKeyRequest {
        let key_raw = profile.key.trim();
        if key_raw.is_empty() {
            return DeployKeyRequest {
                private_path: PathBuf::new(),
                public_path: PathBuf::new(),
                public_key: String::new(),
                fingerprint: String::new(),
            };
        }
        let expanded = crate::ssh_session_info::expand_user_path(key_raw);
        let (private_candidate, public_candidate) = if expanded
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pub"))
        {
            let sibling = Self::derive_sibling_private_key_path(&expanded);
            (sibling, expanded)
        } else {
            let mut pub_os = expanded.as_os_str().to_os_string();
            pub_os.push(".pub");
            let pub_path = PathBuf::from(pub_os);
            let priv_path = if expanded.is_file() {
                expanded
            } else {
                PathBuf::new()
            };
            (priv_path, pub_path)
        };
        match Self::load_public_key_file(&public_candidate) {
            Ok(mut req) => {
                if req.private_path.as_os_str().is_empty() && !private_candidate.as_os_str().is_empty()
                {
                    req.private_path = private_candidate;
                }
                req
            }
            Err(_) => DeployKeyRequest {
                private_path: PathBuf::new(),
                public_path: PathBuf::new(),
                public_key: String::new(),
                fingerprint: String::new(),
            },
        }
    }

    pub fn open_deploy_modal(&mut self, request: DeployKeyRequest) {
        self.open_deploy_modal_with_secrets(request, None, None);
    }

    pub fn open_deploy_modal_with_secrets(
        &mut self,
        request: DeployKeyRequest,
        password: Option<Zeroizing<String>>,
        passphrase: Option<Zeroizing<String>>,
    ) {
        self.open_deploy_for_profile_with_paths(0, request, password, passphrase);
    }

    pub fn open_deploy_for_profile_with_paths(
        &mut self,
        profile_index: usize,
        mut request: DeployKeyRequest,
        password: Option<Zeroizing<String>>,
        passphrase: Option<Zeroizing<String>>,
    ) {
        if request.private_path.as_os_str().is_empty() && !request.public_path.as_os_str().is_empty()
        {
            request.private_path = Self::derive_sibling_private_key_path(&request.public_path);
        }
        let has_explicit_key = !request.public_key.trim().is_empty();
        self.deploy_pub_picker = None;
        self.deploy_pub_picker_request = None;
        self.deploy_modal = Some(DeployModalState {
            request,
            selected_index: profile_index,
            ad_hoc_session: None,
            user_edited_key: has_explicit_key,
            hydrated_profile_index: None,
            password: password.unwrap_or_else(|| Zeroizing::new(String::new())),
            passphrase: passphrase.unwrap_or_else(|| Zeroizing::new(String::new())),
            editable_public_key: true,
            pending: None,
            pending_credential_id: None,
            outcome: None,
            error: String::new(),
            applied: false,
        });
    }

    fn parse_initial_public_key_text(public_key_text: String) -> (DeployKeyRequest, String) {
        let trimmed = public_key_text.trim();
        if trimmed.is_empty() {
            (
                DeployKeyRequest {
                    private_path: PathBuf::new(),
                    public_path: PathBuf::new(),
                    public_key: String::new(),
                    fingerprint: String::new(),
                },
                String::new(),
            )
        } else {
            match crate::ssh_key_deploy::validate_public_key(trimmed) {
                Ok(validated) => (
                    DeployKeyRequest {
                        private_path: PathBuf::new(),
                        public_path: PathBuf::new(),
                        public_key: validated.openssh_line,
                        fingerprint: validated.fingerprint,
                    },
                    String::new(),
                ),
                Err(err) => (
                    DeployKeyRequest {
                        private_path: PathBuf::new(),
                        public_path: PathBuf::new(),
                        public_key: public_key_text,
                        fingerprint: String::new(),
                    },
                    format!("{err:#}"),
                ),
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn open_deploy_for_profile(&mut self, profile_index: usize, public_key_text: String) {
        let (request, error) = Self::parse_initial_public_key_text(public_key_text);
        self.deploy_pub_picker = None;
        self.deploy_pub_picker_request = None;
        self.deploy_modal = Some(DeployModalState {
            request,
            selected_index: profile_index,
            ad_hoc_session: None,
            user_edited_key: false,
            hydrated_profile_index: None,
            password: Zeroizing::new(String::new()),
            passphrase: Zeroizing::new(String::new()),
            editable_public_key: true,
            pending: None,
            pending_credential_id: None,
            outcome: None,
            error,
            applied: false,
        });
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn open_deploy_for_ad_hoc_session(
        &mut self,
        session: crate::session::Session,
        public_key_text: String,
    ) {
        let (mut request, error) = if public_key_text.trim().is_empty() {
            (
                Self::read_public_key_bundle_for_session(&session),
                String::new(),
            )
        } else {
            let (mut parsed, err) = Self::parse_initial_public_key_text(public_key_text);
            let bundle = Self::read_public_key_bundle_for_session(&session);
            if !bundle.public_key.is_empty() && bundle.public_key == parsed.public_key {
                parsed.private_path = bundle.private_path;
                parsed.public_path = bundle.public_path;
            }
            (parsed, err)
        };
        if request.public_key.is_empty() {
            if let Some(generated) = &self.generated {
                request = DeployKeyRequest {
                    private_path: generated.private_path.clone(),
                    public_path: generated.public_path.clone(),
                    public_key: generated.public_key.clone(),
                    fingerprint: generated.fingerprint.clone(),
                };
            }
        }
        self.deploy_pub_picker = None;
        self.deploy_pub_picker_request = None;
        self.deploy_modal = Some(DeployModalState {
            request,
            selected_index: 0,
            ad_hoc_session: Some(session),
            user_edited_key: false,
            hydrated_profile_index: None,
            password: Zeroizing::new(String::new()),
            passphrase: Zeroizing::new(String::new()),
            editable_public_key: true,
            pending: None,
            pending_credential_id: None,
            outcome: None,
            error,
            applied: false,
        });
    }

    pub fn deploy_modal_open(&self) -> bool {
        self.deploy_modal.is_some()
    }

    pub fn deploy_modal_selected_profile<'a>(
        &'a self,
        profiles: &'a [crate::session::Session],
    ) -> Option<&'a crate::session::Session> {
        let modal = self.deploy_modal.as_ref()?;
        if let Some(ad_hoc) = modal.ad_hoc_session.as_ref() {
            return Some(ad_hoc);
        }
        profiles
            .get(modal.selected_index)
            .or_else(|| profiles.first())
    }

    pub fn take_deploy_rejected_credential_id(&mut self) -> Option<String> {
        self.deploy_rejected_credential_id.take()
    }

    pub fn poll(&mut self) {
        if let Some(modal) = &mut self.deploy_modal {
            if let Some(rx) = &modal.pending {
                match rx.try_recv() {
                    Ok(Ok(outcome)) => {
                        modal.pending = None;
                        modal.pending_credential_id = None;
                        modal.outcome = Some(outcome);
                        modal.error.clear();
                    }
                    Ok(Err(error)) => {
                        modal.pending = None;
                        if error
                            .downcast_ref::<crate::ssh_key_deploy::DeployAuthFailed>()
                            .is_some()
                        {
                            if let Some(cid) = modal.pending_credential_id.take() {
                                self.deploy_rejected_credential_id = Some(cid);
                            }
                        } else {
                            modal.pending_credential_id = None;
                        }
                        modal.error = format!("{error:#}");
                    }
                    Err(TryRecvError::Disconnected) => {
                        modal.pending = None;
                        modal.pending_credential_id = None;
                        modal.error = crate::i18n::text("msg.4d2da4db8f69a1b9").into();
                    }
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(KeygenEvent::Confirm(path, answer)) => {
                self.confirm = Some((path, answer));
                return;
            }
            Ok(KeygenEvent::Finished(result)) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!(crate::i18n::text("msg.4d2da4db8f69a1b9")))
            }
        };
        let cancelled = self
            .worker_cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::Acquire));
        self.pending = None;
        self.worker_cancel = None;
        self.worker_owner = None;
        if cancelled {
            return;
        }
        match result {
            Ok(Some(generated)) => self.generated = Some(generated),
            Ok(None) => {}
            Err(error) => self.error = KeygenFeedback::Raw(format!("{error:#}")),
        }
    }

    fn passphrase_too_short(&self) -> bool {
        self.encrypted && !self.password.is_empty() && self.password.len() < 8
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.strong(crate::i18n::text("msg.74c57e57013b2144"));
            let type_label = crate::i18n::text("msg.2b725478451ac5de");
            let comment_label = crate::i18n::text("msg.a22d1b8f81fffa7d");
            let password_label = crate::i18n::text("msg.cb1a2074b3a027ff");
            let confirm_label = crate::i18n::text("msg.65af96d11b734760");
            let caption_width = if self.encrypted {
                crate::ui_widgets::measure_caption_width(
                    ui,
                    &[type_label, comment_label, password_label, confirm_label],
                )
            } else {
                crate::ui_widgets::measure_caption_width(ui, &[type_label, comment_label])
            };
            crate::ui_widgets::connection_field_with_width(ui, type_label, caption_width, |ui| {
                egui::ComboBox::from_id_salt("key-generator-key-type")
                    .width(ui.available_width())
                    .selected_text(self.key_type.label())
                    .show_ui(ui, |ui| {
                        for key_type in KeyType::ALL {
                            ui.selectable_value(&mut self.key_type, key_type, key_type.label());
                        }
                    });
            });
            crate::ui_widgets::connection_field_with_width(
                ui,
                comment_label,
                caption_width,
                |ui| {
                    let resp = crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut self.comment).char_limit(160),
                    );
                    crate::ui_dialogs::focus_first_field_if_new(ui, &resp);
                },
            );
            let protect = ui.checkbox(
                &mut self.encrypted,
                crate::i18n::text("msg.92ce375482f36c1f"),
            );
            
            if protect.changed() && !self.encrypted {
                self.password.zeroize();
                self.confirmation.zeroize();
            }
            if self.encrypted {
                crate::ui_widgets::connection_field_with_width(
                    ui,
                    password_label,
                    caption_width,
                    |ui| {
                        crate::ui_widgets::secret_text_edit_enabled(
                            ui,
                            ui.is_enabled(),
                            egui::Id::unique("key-generator-passphrase"),
                            None,
                            &mut *self.password,
                        );
                    },
                );
                crate::ui_widgets::connection_field_with_width(
                    ui,
                    confirm_label,
                    caption_width,
                    |ui| {
                        crate::ui_widgets::secret_text_edit_enabled(
                            ui,
                            ui.is_enabled(),
                            egui::Id::unique("key-generator-passphrase-confirm"),
                            None,
                            &mut *self.confirmation,
                        );
                    },
                );
                if self.passphrase_too_short() {
                    ui.colored_label(
                        egui::Color32::from_rgb(235, 185, 75),
                        crate::i18n::text("msg.9b00a75b28caedf8"),
                    );
                }
            }
        });
    }
    fn generated_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut clicked_deploy: Option<DeployKeyRequest> = None;
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.strong(crate::i18n::text("msg.de692c69c17eec75"));
            if let Some(generated) = &self.generated {
                ui.strong(generated.algorithm.label());
                ui.add(
                    egui::Label::new(crate::tr_format!(
                        "msg.939314c95612bbc8",
                        generated.private_path.display()
                    ))
                    .wrap(),
                );
                ui.add(
                    egui::Label::new(crate::tr_format!(
                        "msg.916cbaff2007044a",
                        generated.public_path.display()
                    ))
                    .wrap(),
                );
                crate::ui_widgets::copyable_monospace(ui, &generated.fingerprint);
                crate::ui_widgets::copyable_monospace(ui, &generated.public_key);
                crate::ui_widgets::right_actions(ui, |ui| {
                    let response = ui.button(crate::i18n::text("msg.747097c4d9af74c3"));
                    
                    if response.clicked() {
                        crate::ui_widgets::copy_text_with_toast(ctx, generated.public_key.clone());
                    }
                    let response = ui.button(crate::i18n::text("msg.4e9145e8a1113e2f"));
                    
                    if response.clicked() {
                        crate::ui_widgets::copy_text_with_toast(
                            ctx,
                            generated.fingerprint.clone(),
                        );
                    }
                });
                let allow_ssh = crate::enterprise_policy::current().allow_ssh;
                crate::ui_widgets::right_actions(ui, |ui| {
                    let deploy_btn = ui.add_enabled(
                        allow_ssh,
                        egui::Button::new(crate::i18n::text(
                            "msg.405203f2169d9221",
                        )),
                    );
                    if deploy_btn.clicked() {
                        clicked_deploy = Some(DeployKeyRequest {
                            private_path: generated.private_path.clone(),
                            public_path: generated.public_path.clone(),
                            public_key: generated.public_key.clone(),
                            fingerprint: generated.fingerprint.clone(),
                        });
                    }
                });
            } else {
                ui.label(crate::i18n::text("msg.086f6bc5218b5858"));
                ui.small(crate::i18n::text("msg.36a02dc9a6ac41c6"));
            }
        });
        if let Some(request) = clicked_deploy {
            self.deploy_request = Some(request);
        }
    }

    fn process_deploy_pub_picker(
        &mut self,
        ctx: &egui::Context,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if self.deploy_modal.is_none() {
            self.deploy_pub_picker = None;
            self.deploy_pub_picker_request = None;
            return;
        }
        if let Some((ticket, owner)) = &self.deploy_pub_picker {
            if let Some(reply) = ticket.try_take() {
                let owner_live = crate::ui_dialogs::owner_identity_live(ctx, *owner);
                self.deploy_pub_picker = None;
                if owner_live {
                    if let Some(modal) = &mut self.deploy_modal {
                        match reply {
                            crate::file_picker_broker::Reply::Selected(selection) => {
                                if let Some(path) = selection.paths.into_iter().next() {
                                    match Self::load_public_key_file(&path) {
                                        Ok(loaded) => {
                                            modal.request = loaded;
                                            modal.user_edited_key = true;
                                            modal.outcome = None;
                                            modal.applied = false;
                                            modal.error.clear();
                                        }
                                        Err(err) => {
                                            modal.error = format!("{err:#}");
                                        }
                                    }
                                }
                            }
                            crate::file_picker_broker::Reply::Failed(error) => {
                                modal.error = crate::i18n::phrase(
                                    "msg.c6b9df78c0d73c03",
                                    &[("error", error.to_string())],
                                );
                            }
                            crate::file_picker_broker::Reply::Cancelled => {}
                        }
                    }
                }
            }
        }
        if let (Some(viewport), Some(broker_ref)) =
            (self.deploy_pub_picker_request, broker.as_deref_mut())
        {
            self.deploy_pub_picker_request = None;
            if self.deploy_pub_picker.is_none() {
                if let Some(owner) = crate::ui_dialogs::owner_identity(ctx, viewport) {
                    broker_ref.activate_owner(owner);
                    let directory = self
                        .deploy_modal
                        .as_ref()
                        .and_then(|m| m.request.public_path.parent())
                        .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
                        .map(Path::to_path_buf)
                        .or_else(|| {
                            directories::BaseDirs::new().map(|dirs| {
                                let ssh = dirs.home_dir().join(".ssh");
                                if ssh.is_dir() {
                                    ssh
                                } else {
                                    dirs.home_dir().to_path_buf()
                                }
                            })
                        })
                        .unwrap_or_default();
                    let req = crate::file_picker::Request {
                        id: egui::Id::unique("ssh-key-deploy-pub-picker"),
                        owner: viewport,
                        title: Some("msg.cf7f568bb37d5fa5"),
                        mode: crate::file_picker::Mode::OpenFile,
                        directory,
                        suggested_name: String::new().into(),
                        filters: vec![crate::file_picker::Filter {
                            label: "OpenSSH (.pub)",
                            extensions: vec!["pub".into()],
                        }],
                    };
                    match broker_ref.client().submit(req, owner) {
                        Ok(ticket) => self.deploy_pub_picker = Some((ticket, owner)),
                        Err(_) => {
                            if let Some(modal) = &mut self.deploy_modal {
                                modal.error = crate::i18n::text("msg.cc993a7d4be5ccd4").into();
                            }
                        }
                    }
                }
            }
        }
    }

    

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn show_deploy_modal_with_secrets(
        &mut self,
        ctx: &egui::Context,
        profiles: &[crate::session::Session],
        passwords: &HashMap<String, Zeroizing<String>>,
        passphrases: &HashMap<String, Zeroizing<String>>,
        on_apply_key: impl FnMut(usize, &Path),
    ) {
        let default_transport = crate::run_on_hosts::TransportContext::default();
        self.show_deploy_modal_with_context(
            ctx,
            profiles,
            passwords,
            passphrases,
            &default_transport,
            None,
            on_apply_key,
        );
    }

    pub fn show_deploy_modal_with_context(
        &mut self,
        ctx: &egui::Context,
        profiles: &[crate::session::Session],
        passwords: &HashMap<String, Zeroizing<String>>,
        passphrases: &HashMap<String, Zeroizing<String>>,
        transport: &crate::run_on_hosts::TransportContext,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
        mut on_apply_key: impl FnMut(usize, &Path),
    ) {
        self.process_deploy_pub_picker(ctx, broker.as_deref_mut());
        let generated_snapshot = self.generated.as_ref().map(|g| DeployKeyRequest {
            private_path: g.private_path.clone(),
            public_path: g.public_path.clone(),
            public_key: g.public_key.clone(),
            fingerprint: g.fingerprint.clone(),
        });
        let picker_busy = self.deploy_pub_picker.is_some();
        let mut trigger_pub_picker: Option<egui::ViewportId> = None;

        let Some(modal) = &mut self.deploy_modal else {
            return;
        };
        let mut open = true;
        let mut close_clicked = false;
        let busy = modal.pending.is_some();
        let is_ad_hoc = modal.ad_hoc_session.is_some();
        if !is_ad_hoc && modal.selected_index >= profiles.len() {
            modal.selected_index = 0;
            modal.hydrated_profile_index = None;
            modal.outcome = None;
            modal.applied = false;
        }
        if !is_ad_hoc
            && !modal.user_edited_key
            && modal.hydrated_profile_index != Some(modal.selected_index)
        {
            if let Some(selected) = profiles.get(modal.selected_index) {
                let bundle = Self::read_public_key_bundle_for_session(selected);
                if !bundle.public_key.is_empty()
                    && (modal.request.public_key.trim().is_empty()
                        || modal.request.public_key.trim() == bundle.public_key.trim())
                {
                    modal.request = bundle;
                    modal.error.clear();
                } else if modal.request.public_key.trim().is_empty() {
                    if let Some(gen_req) = &generated_snapshot {
                        modal.request = gen_req.clone();
                        modal.error.clear();
                    }
                }
            }
            modal.hydrated_profile_index = Some(modal.selected_index);
        }

        crate::ui_dialogs::Window::new("msg.ecb0d4a6fb6a8e53")
            .id(egui::Id::unique("ssh-key-deploy-modal"))
            .modal(true)
            .collapsible(false)
            .open(&mut open)
            .default_size([560.0_f32, 360.0_f32])
            .show(ctx, |ui| {
                let pub_key_label = crate::i18n::text("msg.3676c5f09b6747d2");
                let target_label = crate::i18n::text("msg.e75c972b2dd2415e");
                let password_label = crate::i18n::text("msg.61e04370beba8033");
                let passphrase_label = crate::i18n::text("msg.3e315e887c83ff8a");
                let caption_width = crate::ui_widgets::measure_caption_width(
                    ui,
                    &[pub_key_label, target_label, password_label, passphrase_label],
                );

                if modal.editable_public_key {
                    ui.add_enabled_ui(!busy && !picker_busy, |ui| {
                        crate::ui_widgets::connection_field_with_width(
                            ui,
                            pub_key_label,
                            caption_width,
                            |ui| {
                                ui.vertical(|ui| {
                                    let key_field = crate::ui_widgets::pasteable_multiline(
                                        ui,
                                        egui::TextEdit::multiline(&mut modal.request.public_key)
                                            .desired_rows(3)
                                            .code_editor(),
                                    );
                                    if key_field.changed() {
                                        modal.user_edited_key = true;
                                        modal.request.private_path.clear();
                                        modal.request.public_path.clear();
                                        modal.outcome = None;
                                        modal.applied = false;
                                        match crate::ssh_key_deploy::validate_public_key(
                                            &modal.request.public_key,
                                        ) {
                                            Ok(validated) => {
                                                modal.request.fingerprint = validated.fingerprint;
                                                modal.error.clear();
                                            }
                                            Err(err) => {
                                                modal.request.fingerprint.clear();
                                                if modal.request.public_key.trim().is_empty() {
                                                    modal.error.clear();
                                                } else {
                                                    modal.error = format!("{err:#}");
                                                }
                                            }
                                        }
                                    }
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .button(crate::i18n::text("msg.b47314f4829a0e43"))
                                            .clicked()
                                        {
                                            trigger_pub_picker = Some(ui.ctx().viewport_id());
                                        }
                                        if let Some(gen_req) = &generated_snapshot {
                                            if ui
                                                .button(crate::i18n::text("msg.de692c69c17eec75"))
                                                .clicked()
                                            {
                                                modal.request = gen_req.clone();
                                                modal.user_edited_key = true;
                                                modal.outcome = None;
                                                modal.applied = false;
                                                modal.error.clear();
                                            }
                                        }
                                    });
                                });
                            },
                        );
                    });
                }
                if !modal.request.fingerprint.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.small(crate::i18n::text("msg.348cbe0732e137c7"));
                        crate::ui_widgets::copyable_monospace(ui, &modal.request.fingerprint);
                    });
                }
                ui.separator();

                let target_available = is_ad_hoc || !profiles.is_empty();
                if !target_available {
                    ui.weak(crate::i18n::text("msg.935e4225ce35e331"));
                } else {
                    ui.add_enabled_ui(!busy, |ui| {
                        if let Some(ad_hoc) = &modal.ad_hoc_session {
                            let port = if ad_hoc.port == 0 { 22 } else { ad_hoc.port };
                            let host_text = if ad_hoc.name.trim().is_empty() {
                                format!("{}@{}:{}", ad_hoc.user, ad_hoc.host, port)
                            } else {
                                format!("{} ({}@{}:{})", ad_hoc.name, ad_hoc.user, ad_hoc.host, port)
                            };
                            crate::ui_widgets::connection_field_with_width(
                                ui,
                                target_label,
                                caption_width,
                                |ui| {
                                    ui.monospace(host_text);
                                },
                            );
                        } else {
                            let previous_index = modal.selected_index;
                            let selected = &profiles[modal.selected_index];
                            let selected_label = format!(
                                "{} ({}@{}:{})",
                                selected.name, selected.user, selected.host, selected.port
                            );
                            crate::ui_widgets::connection_field_with_width(
                                ui,
                                target_label,
                                caption_width,
                                |ui| {
                                    egui::ComboBox::from_id_salt("ssh-key-deploy-target")
                                        .width(ui.available_width())
                                        .selected_text(selected_label)
                                        .show_ui(ui, |ui| {
                                            for (idx, profile) in profiles.iter().enumerate() {
                                                let text = format!(
                                                    "{} ({}@{}:{})",
                                                    profile.name,
                                                    profile.user,
                                                    profile.host,
                                                    profile.port
                                                );
                                                ui.selectable_value(
                                                    &mut modal.selected_index,
                                                    idx,
                                                    text,
                                                );
                                            }
                                        });
                                },
                            );
                            if modal.selected_index != previous_index {
                                modal.outcome = None;
                                modal.applied = false;
                                modal.error.clear();
                                if !modal.user_edited_key {
                                    modal.request.public_key.clear();
                                    modal.request.fingerprint.clear();
                                    modal.request.private_path.clear();
                                    modal.request.public_path.clear();
                                    modal.hydrated_profile_index = None;
                                }
                            }
                        }
                        crate::ui_widgets::connection_field_with_width(
                            ui,
                            password_label,
                            caption_width,
                            |ui| {
                                crate::ui_widgets::secret_text_edit_enabled(
                                    ui,
                                    ui.is_enabled(),
                                    egui::Id::unique("ssh-key-deploy-password"),
                                    None,
                                    &mut *modal.password,
                                );
                            },
                        );
                        crate::ui_widgets::connection_field_with_width(
                            ui,
                            passphrase_label,
                            caption_width,
                            |ui| {
                                crate::ui_widgets::secret_text_edit_enabled(
                                    ui,
                                    ui.is_enabled(),
                                    egui::Id::unique("ssh-key-deploy-passphrase"),
                                    None,
                                    &mut *modal.passphrase,
                                );
                            },
                        );
                    });
                }
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(crate::i18n::text("msg.38723e103c182a0d"));
                    });
                }
                if let Some(outcome) = &modal.outcome {
                    let msg = match outcome {
                        crate::ssh_key_deploy::DeployOutcome::Installed { .. } => {
                            crate::i18n::text("msg.3fe41010f382f587")
                        }
                        crate::ssh_key_deploy::DeployOutcome::AlreadyInstalled { .. } => {
                            crate::i18n::text("msg.4e6825d343056d78")
                        }
                    };
                    ui.colored_label(egui::Color32::from_rgb(100, 210, 130), msg);
                    if !is_ad_hoc
                        && !modal.applied
                        && !profiles.is_empty()
                        && !modal.request.private_path.as_os_str().is_empty()
                    {
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.d4def229e346331a"),
                        )
                        .clicked()
                        {
                            on_apply_key(modal.selected_index, &modal.request.private_path);
                            modal.applied = true;
                        }
                    } else if !is_ad_hoc && modal.applied {
                        ui.small(crate::i18n::text("msg.9946f90564b334c8"));
                    }
                }
                crate::ui_widgets::error_notification(ui, &modal.error);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    close_clicked = ui
                        .button(crate::i18n::text("msg.a7a4033657e89fc9"))
                        .clicked();
                    let public_key_valid = !modal.request.public_key.trim().is_empty()
                        && crate::ssh_key_deploy::validate_public_key(&modal.request.public_key)
                            .is_ok();
                    let can_start = !busy
                        && target_available
                        && public_key_valid
                        && crate::enterprise_policy::current().allow_ssh;
                    if crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.e5f0fd0b87c3527b"),
                        can_start,
                    )
                    .clicked()
                    {
                        let profile = if let Some(ad_hoc) = &modal.ad_hoc_session {
                            ad_hoc.clone()
                        } else {
                            profiles[modal.selected_index].clone()
                        };
                        let named_id = profile
                            .credential_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|id| !id.is_empty())
                            .map(str::to_owned);
                        let named_key = named_id
                            .as_deref()
                            .map(crate::vault::named_credential_key);
                        let pkey = crate::vault::profile_key(&profile);
                        let manual_password = !modal.password.is_empty();
                        let password = if manual_password {
                            Some(modal.password.clone())
                        } else {
                            named_key
                                .as_ref()
                                .and_then(|key| passwords.get(key))
                                .or_else(|| passwords.get(&pkey))
                                .cloned()
                        };
                        let passphrase = if !modal.passphrase.is_empty() {
                            Some(modal.passphrase.clone())
                        } else {
                            named_key
                                .as_ref()
                                .and_then(|key| passphrases.get(key))
                                .or_else(|| passphrases.get(&pkey))
                                .cloned()
                        };
                        let mut worker_transport = transport.clone();
                        for (k, v) in passwords {
                            worker_transport
                                .hop_passwords
                                .entry(k.clone())
                                .or_insert_with(|| v.clone());
                        }
                        for (k, v) in passphrases {
                            worker_transport
                                .hop_passphrases
                                .entry(k.clone())
                                .or_insert_with(|| v.clone());
                        }
                        let public_key = modal.request.public_key.clone();
                        let (tx, rx) = mpsc::channel();
                        let repaint = ctx.clone();
                        modal.outcome = None;
                        modal.error.clear();
                        modal.applied = false;
                        modal.pending_credential_id = if !manual_password {
                            named_id
                        } else {
                            None
                        };
                        match thread::Builder::new()
                            .name("quasar-ssh-key-deploy".into())
                            .spawn(move || {
                                let res = crate::ssh_key_deploy::deploy_to_profile_with_context(
                                    &profile,
                                    password.as_deref().map(String::as_str),
                                    passphrase.as_deref().map(String::as_str),
                                    &public_key,
                                    std::time::Duration::from_secs(20),
                                    &worker_transport,
                                );
                                let _ = tx.send(res);
                                repaint.request_repaint();
                            }) {
                            Ok(_) => modal.pending = Some(rx),
                            Err(error) => {
                                modal.pending_credential_id = None;
                                modal.error = error.to_string();
                            }
                        }
                    }
                });
            });
        if !open || close_clicked {
            self.deploy_modal = None;
            self.deploy_pub_picker = None;
            self.deploy_pub_picker_request = None;
        } else if let Some(viewport) = trigger_pub_picker {
            self.deploy_pub_picker_request = Some(viewport);
            self.process_deploy_pub_picker(ctx, broker);
            ctx.request_repaint();
        }
    }
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        self.process_deploy_pub_picker(ctx, broker.as_deref_mut());
        if !self.visible {
            self.picker = None;
            if let Some(cancel) = &self.worker_cancel {
                cancel.store(true, std::sync::atomic::Ordering::Release);
            }
            if let Some((_, answer)) = self.confirm.take() {
                let _ = answer.send(false);
            }
        }
        if let Some((ticket, _, _)) = &self.picker {
            if let Some(result) = ticket.try_take() {
                if let Some((_, owner, draft)) = self.picker.take() {
                    if self.visible && crate::ui_dialogs::owner_identity_live(ctx, owner) {
                        match result {
                            crate::file_picker_broker::Reply::Selected(selection) => {
                                if let Some(path) = selection.paths.into_iter().next() {
                                    self.start_worker(
                                        ctx,
                                        owner,
                                        path,
                                        selection.overwrite_confirmed,
                                        draft,
                                    );
                                }
                            }
                            crate::file_picker_broker::Reply::Failed(error) => {
                                self.error = KeygenFeedback::Picker(error.to_string())
                            }
                            crate::file_picker_broker::Reply::Cancelled => {}
                        }
                    }
                }
            }
        }
        if self
            .worker_owner
            .is_some_and(|owner| !crate::ui_dialogs::owner_identity_live(ctx, owner))
        {
            if let Some(cancel) = &self.worker_cancel {
                cancel.store(true, std::sync::atomic::Ordering::Release);
            }
            if let Some((_, answer)) = self.confirm.take() {
                let _ = answer.send(false);
            }
        }
        if let Some((path, _)) = self.confirm.as_ref() {
            let path = path.clone();
            let mut open = true;
            let mut decision = None;
            crate::ui_dialogs::Window::new("msg.ddd2774d22c5adc6")
                .id(egui::Id::unique("key-generator-public-overwrite"))
                .owner(
                    self.worker_owner
                        .map_or(egui::ViewportId::ROOT, |owner| owner.viewport),
                )
                .open(&mut open)
                .modal(true)
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(crate::tr_format!("msg.7f95b8a9a449b287", path.display()));
                    crate::ui_widgets::right_actions(ui, |ui| {
                        if ui
                            .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                            .clicked()
                        {
                            decision = Some(false);
                        }
                        if crate::ui_widgets::primary_action(
                            ui,
                            crate::i18n::text("msg.c20163fda1931290"),
                        )
                        .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                        decision = Some(false);
                    }
                });
            if !open {
                decision = Some(false);
            }
            if let Some(decision) = decision {
                if let Some((_, answer)) = self.confirm.take() {
                    let _ = answer.send(decision);
                }
            }
        }
        if !self.visible {
            return;
        }
        let mut visible = self.visible;
        let mut close = false;
        crate::ui_dialogs::Window::new("msg.73517405b2d07909")
            .open(&mut visible)
            .default_width(780.0)
            .show(ctx, |ui| {
                let idle = self.pending.is_none() && self.picker.is_none();
                ui.add_enabled_ui(idle, |ui| {
                    if ui.available_width() >= 690.0 {
                        crate::ui_widgets::resizable_columns(ui, "key-generator", 2, |columns| {
                            self.settings_ui(&mut columns[0]);
                            self.generated_ui(&mut columns[1], ctx);
                        });
                    } else {
                        self.settings_ui(ui);
                        self.generated_ui(ui, ctx);
                    }
                });
                if !idle {
                    ui.spinner();
                }
                let error = self
                    .error_key
                    .map(|key| crate::i18n::text(key).to_owned())
                    .unwrap_or_else(|| self.error.display());
                crate::ui_widgets::error_notification(ui, &error);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    let response = ui.button(crate::i18n::text("msg.a7a4033657e89fc9"));
                    
                    close = response.clicked();
                    let valid = idle
                        && !self.comment.chars().any(char::is_control)
                        && (!self.encrypted
                            || self.password.len() >= 8 && self.password == self.confirmation);
                    let mut create = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.6fc8ddd05514b4f1"),
                        valid,
                    );
                    if self.passphrase_too_short() {
                        create = create.on_disabled_hover_text(crate::i18n::text(
                            "msg.9b00a75b28caedf8",
                        ));
                    }
                    
                    if create.clicked() || (valid && crate::ui_widgets::modal_enter_pressed(ui)) {
                        self.start(ui.ctx(), ui.ctx().viewport_id(), broker.as_deref_mut());
                    }
                });
            });
        if !visible || close {
            self.picker = None;
            if let Some(cancel) = &self.worker_cancel {
                cancel.store(true, std::sync::atomic::Ordering::Release);
            }
            if let Some((_, answer)) = self.confirm.take() {
                let _ = answer.send(false);
            }
            self.password.zeroize();
            self.confirmation.zeroize();
        }
        self.visible = visible && !close;
    }
}

fn generate(
    path: &Path,
    key_type: KeyType,
    comment: String,
    password: Option<&[u8]>,
) -> Result<Generated> {
    let private_path = crate::transfer_stage::local_destination(path)?;
    let name = private_path
        .file_name()
        .context(crate::i18n::text("msg.9b4f54d451bcd0e2"))?;
    let mut public_name = OsString::from(name);
    public_name.push(".pub");
    let public_path = private_path.with_file_name(public_name);
    for path in [&private_path, &public_path] {
        crate::transfer_stage::require_new_local_destination(path, false)
            .with_context(|| crate::tr_format!("msg.400a3c62d35c4af4", path.display()))?;
    }
    let algorithm = key_type.label();
    let mut key = key_type
        .generate(comment)
        .with_context(|| crate::tr_format!("msg.259578906a2554b2", algorithm = algorithm))?;
    let public_key = key.public_key().to_openssh()?;
    let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    if let Some(password) = password {
        key = key
            .encrypt(&mut OsRng, password)
            .context(crate::i18n::text("msg.bc6967ef42a8860f"))?;
    }
    let pem = key.to_openssh(LineEnding::LF)?;
    let parent = private_path
        .parent()
        .context(crate::i18n::text("msg.d0fb5e3cc0f00865"))?;
    let mut private = tempfile::NamedTempFile::new_in(parent)?;
    let mut public = tempfile::NamedTempFile::new_in(parent)?;
    crate::network_proxy::restrict_file_to_current_user(private.path())?;
    private.write_all(pem.as_bytes())?;
    writeln!(public, "{public_key}")?;
    private.as_file().sync_all()?;
    public.as_file().sync_all()?;
    private
        .persist_noclobber(&private_path)
        .map_err(|error| error.error)
        .with_context(|| crate::tr_format!("msg.2494341c0b58e664", private_path.display()))?;
    crate::network_proxy::restrict_file_to_current_user(&private_path)?;
    public
        .persist_noclobber(&public_path)
        .map_err(|error| error.error)
        .context(crate::i18n::text("msg.a84c72b2a7751dd0"))?;
    Ok(Generated {
        algorithm: key_type,
        private_path,
        public_path,
        public_key,
        fingerprint,
    })
}


