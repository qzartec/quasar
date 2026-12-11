use anyhow::{Context, Result};
use eframe::egui;
use rand_core::OsRng;
use ssh_key::{private::RsaKeypair, Algorithm, EcdsaCurve, HashAlg, LineEnding, PrivateKey};
use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
use zeroize::{Zeroize, Zeroizing};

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
    error: KeygenFeedback,
    error_key: Option<&'static str>,
    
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
            error: KeygenFeedback::None,
            error_key: None,
            
        }
    }
}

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
            id: egui::Id::new("key-generator-private-picker"),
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

    pub fn poll(&mut self) {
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

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.set_width(ui.available_width());
            ui.strong(crate::i18n::text("msg.74c57e57013b2144"));
            egui::ComboBox::from_label(crate::i18n::text("msg.2b725478451ac5de"))
                .width((ui.available_width() - 100.).max(40.))
                .selected_text(self.key_type.label())
                .show_ui(ui, |ui| {
                    for key_type in KeyType::ALL {
                        ui.selectable_value(&mut self.key_type, key_type, key_type.label());
                    }
                });
            ui.add(
                egui::TextEdit::singleline(&mut self.comment)
                    .desired_width(f32::INFINITY)
                    .hint_text(crate::i18n::text("msg.a22d1b8f81fffa7d"))
                    .char_limit(160),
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
                ui.add(
                    egui::TextEdit::singleline(&mut *self.password)
                        .desired_width(f32::INFINITY)
                        .password(true)
                        .hint_text(crate::i18n::text("msg.cb1a2074b3a027ff"))
                        .char_limit(256),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut *self.confirmation)
                        .desired_width(f32::INFINITY)
                        .password(true)
                        .hint_text(crate::i18n::text("msg.65af96d11b734760"))
                        .char_limit(256),
                );
            }
        });
    }
    fn generated_ui(&self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
                ui.add(
                    egui::Label::new(egui::RichText::new(&generated.fingerprint).monospace())
                        .wrap(),
                );
                crate::ui_widgets::right_actions(ui, |ui| {
                    let response = ui.button(crate::i18n::text("msg.747097c4d9af74c3"));
                    
                    if response.clicked() {
                        ctx.copy_text(generated.public_key.clone());
                    }
                    let response = ui.button(crate::i18n::text("msg.4e9145e8a1113e2f"));
                    
                    if response.clicked() {
                        ctx.copy_text(generated.fingerprint.clone());
                    }
                });
            } else {
                ui.label(crate::i18n::text("msg.086f6bc5218b5858"));
                ui.small(crate::i18n::text("msg.36a02dc9a6ac41c6"));
            }
        });
    }
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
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
                .id(egui::Id::new("key-generator-public-overwrite"))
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
                    let create = crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.6fc8ddd05514b4f1"),
                        valid,
                    );
                    
                    if create.clicked() {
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


