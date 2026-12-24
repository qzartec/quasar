use crate::session::{self, Session};
use anyhow::{bail, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
};

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PROFILES: usize = 4096;

#[derive(Serialize, Deserialize)]
struct Catalog {
    version: u32,
    profiles: Vec<Session>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Input {
    Catalog(Catalog),
    Existing(Vec<Session>),
}

enum Outcome {
    Imported(Vec<Session>),
    Exported(PathBuf),
    Cancelled,
}

enum Message {
    Exported(PathBuf),
    Added(usize),
}

#[derive(Debug)]
enum CatalogError {
    Text(&'static str),
    Profile(usize),
    CatalogLimit,
    ListLimit,
    Spawn(String),
    Picker(String),
}
impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(key) => f.write_str(crate::i18n::text(key)),
            Self::Profile(index) => f.write_str(&crate::tr_format!("msg.944264aa7e4d5168", index)),
            Self::CatalogLimit => f.write_str(&crate::tr_format!(
                "msg.c8da613236e73a82",
                MAX_PROFILES = MAX_PROFILES
            )),
            Self::ListLimit => f.write_str(&crate::tr_format!(
                "msg.5cf141d7b8a2964e",
                MAX_PROFILES = MAX_PROFILES
            )),
            Self::Spawn(error) => {
                f.write_str(&crate::tr_format!("msg.2e98a286cd4a8db0", error = error))
            }
            Self::Picker(error) => {
                f.write_str(&crate::tr_format!("msg.c6b9df78c0d73c03", error = error))
            }
        }
    }
}
impl std::error::Error for CatalogError {}

#[derive(Default)]
pub struct Manager {
    pub visible: bool,
    pending: Option<Receiver<Result<Outcome>>>,
    pending_owner: Option<crate::ui_dialogs::OwnerIdentity>,
    cancel: Option<Arc<AtomicBool>>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        Option<Vec<Session>>,
    )>,
    imported: Option<Vec<Session>>,
    message: Option<Message>,
    error: Option<anyhow::Error>,
}

impl Manager {
    fn background(
        &mut self,
        ctx: &egui::Context,
        owner: crate::ui_dialogs::OwnerIdentity,
        work: impl FnOnce(Arc<AtomicBool>) -> Result<Outcome> + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        self.error = None;
        self.message = None;
        let (send, receive) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let repaint = ctx.clone();
        match thread::Builder::new()
            .name("codebase-session-catalog".into())
            .spawn(move || {
                let _ = send.send(work(worker_cancel));
                repaint.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(receive);
                self.pending_owner = Some(owner);
                self.cancel = Some(cancel);
            }
            Err(error) => self.error = Some(CatalogError::Spawn(error.to_string()).into()),
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if !self.visible
            || self
                .pending_owner
                .is_some_and(|owner| !crate::ui_dialogs::owner_identity_live(ctx, owner))
        {
            self.picker = None;
            self.pending = None;
            self.pending_owner = None;
            if let Some(cancel) = self.cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            return;
        }
        if let Some((ticket, owner, snapshot)) = &self.picker {
            if let Some(reply) = ticket.try_take() {
                let owner = *owner;
                let snapshot = snapshot.clone();
                self.picker = None;
                if crate::ui_dialogs::owner_identity_live(ctx, owner) {
                    match reply {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            if let Some(path) = selection.paths.into_iter().next() {
                                let confirmed = selection.overwrite_confirmed;
                                self.background(ctx, owner, move |cancel| {
                                    if cancel.load(Ordering::Acquire) {
                                        return Ok(Outcome::Cancelled);
                                    }
                                    if let Some(snapshot) = snapshot {
                                        let dir = tempfile::tempdir_in(path.parent().context(
                                            CatalogError::Text("msg.08764e56e36ec9aa"),
                                        )?)?;
                                        let staged = dir.path().join("catalog.json");
                                        write_catalog(&staged, snapshot)?;
                                        if cancel.load(Ordering::Acquire) {
                                            return Ok(Outcome::Cancelled);
                                        }
                                        if confirmed {
                                            crate::export_file::write(
                                                &path,
                                                &std::fs::read(staged)?,
                                            )?;
                                        } else {
                                            let mut output = tempfile::NamedTempFile::new_in(
                                                path.parent().context(CatalogError::Text(
                                                    "msg.08764e56e36ec9aa",
                                                ))?,
                                            )?;
                                            std::io::copy(&mut File::open(staged)?, &mut output)?;
                                            output.as_file().sync_all()?;
                                            if cancel.load(Ordering::Acquire) {
                                                return Ok(Outcome::Cancelled);
                                            }
                                            output
                                                .persist_noclobber(&path)
                                                .map_err(|error| error.error)?;
                                            crate::export_file::success();
                                        }
                                        Ok(Outcome::Exported(path))
                                    } else {
                                        Ok(Outcome::Imported(read_catalog(&path)?))
                                    }
                                });
                            }
                        }
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = Some(CatalogError::Picker(error.to_string()).into())
                        }
                        crate::file_picker_broker::Reply::Cancelled => {}
                    }
                }
            }
        }
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!(CatalogError::Text("msg.fb0133b93d4536cd")))
            }
        };
        self.pending = None;
        self.pending_owner = None;
        self.cancel = None;
        match result {
            Ok(Outcome::Imported(profiles)) => self.imported = Some(profiles),
            Ok(Outcome::Exported(path)) => self.message = Some(Message::Exported(path)),
            Ok(Outcome::Cancelled) => {}
            Err(error) => self.error = Some(error),
        }
    }

    pub fn show_with_broker(
        &mut self,
        ctx: &egui::Context,
        profiles: &mut Vec<Session>,
        mut broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if !self.visible {
            return;
        }
        let mut visible = self.visible;
        crate::ui_dialogs::Window::new("msg.c62537face52defe")
            .open(&mut visible)
            .default_width(500.0)
            .show(ctx, |ui| {
                ui.small(crate::i18n::text("msg.4bb28860efbad1b5"));
                ui.add_enabled_ui(
                    self.pending.is_none() && self.picker.is_none() && self.imported.is_none(),
                    |ui| {
                        crate::ui_widgets::right_actions(ui, |ui| {
                            if ui
                                .button(crate::i18n::text("msg.cefa01e832d5bb1f"))
                                .clicked()
                            {
                                self.start_picker(ui.ctx(), broker.as_deref_mut(), None);
                            }
                            let policy = crate::enterprise_policy::current();
                            if policy.allow_connection_export || !policy.hide_disabled_ui {
                                let export_btn = ui.add_enabled(
                                    policy.allow_connection_export && !profiles.is_empty(),
                                    egui::Button::new(crate::i18n::text("msg.6abb8a3f6e87fae0")),
                                );
                                let export_btn = if !policy.allow_connection_export {
                                    export_btn
                                        .on_disabled_hover_text(crate::i18n::text("msg.69c467057d1cf17c"))
                                } else {
                                    export_btn
                                };
                                if export_btn.clicked() {
                                    self.start_picker(
                                        ui.ctx(),
                                        broker.as_deref_mut(),
                                        Some(profiles.clone()),
                                    );
                                }
                            }
                        });
                    },
                );
                if self.pending.is_some() || self.picker.is_some() {
                    ui.spinner();
                }
                if let Some(imported) = &self.imported {
                    let additions = new_profiles(profiles, imported);
                    let added = additions.len();
                    let skipped = imported.len() - added;
                    ui.label(crate::tr_format!(
                        "msg.dfa71233651883f1",
                        added = added,
                        skipped = skipped
                    ));
                    egui::ScrollArea::vertical()
                        .id_salt("ssh-import-preview")
                        .max_height(170.0)
                        .show(ui, |ui| {
                            for profile in additions.iter().take(100) {
                                ui.label(format!(
                                    "{} · {}",
                                    profile.name,
                                    crate::terminal_directory::format_host_port(
                                        &profile.host,
                                        profile.port
                                    )
                                ));
                            }
                            if added > 100 {
                                ui.small(crate::tr_format!("msg.a1575e90e8e50e3b", added - 100));
                            }
                        });
                    let (apply, cancel) = crate::ui_widgets::dialog_actions(ui, |ui| {
                        let cancel = ui
                            .button(crate::i18n::text("msg.5754b268744ae6c5"))
                            .clicked();
                        let apply = ui
                            .add_enabled(
                                added > 0,
                                egui::Button::new(crate::i18n::text("msg.8033ece2aea8f9ae")),
                            )
                            .clicked();
                        (apply, cancel)
                    })
                    .inner;
                    if apply {
                        let mut merged = profiles.clone();
                        merged.extend(additions.into_iter().cloned());
                        match save_merge(profiles, &merged) {
                            Ok(()) => {
                                *profiles = merged;
                                self.imported = None;
                                self.error = None;
                                self.message = Some(Message::Added(added));
                            }
                            Err(error) => self.error = Some(error),
                        }
                    } else if cancel {
                        self.imported = None;
                    }
                }
                if let Some(message) = &self.message {
                    ui.label(match message {
                        Message::Exported(path) => {
                            crate::tr_format!("msg.d57ba56f708152ab", path.display())
                        }
                        Message::Added(added) => {
                            crate::tr_format!("msg.ecd93b6e2783880b", added = added)
                        }
                    });
                }
                if let Some(error) = &self.error {
                    crate::ui_widgets::error_notification(ui, &format!("{error:#}"));
                }
            });
        self.visible = visible;
        if !visible {
            self.picker = None;
            self.pending = None;
            self.pending_owner = None;
            if let Some(cancel) = self.cancel.take() {
                cancel.store(true, Ordering::Release);
            }
        }
    }

    fn start_picker(
        &mut self,
        ctx: &egui::Context,
        broker: Option<&mut crate::file_picker_broker::Broker>,
        snapshot: Option<Vec<Session>>,
    ) {
        if snapshot.is_some() && !crate::enterprise_policy::current().allow_connection_export {
            self.error = Some(anyhow::Error::new(CatalogError::Text(
                "msg.69c467057d1cf17c",
            )));
            return;
        }
        let viewport = ctx.viewport_id();
        if let (Some(owner), Some(broker)) =
            (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
        {
            broker.activate_owner(owner);
            let exporting = snapshot.is_some();
            let request = crate::file_picker::Request {
                id: egui::Id::unique("session-catalog-picker"),
                owner: viewport,
                title: Some(if exporting {
                    "msg.b663420f30cb7f1d"
                } else {
                    "msg.794311816e193998"
                }),
                mode: if exporting {
                    crate::file_picker::Mode::SaveFile
                } else {
                    crate::file_picker::Mode::OpenFile
                },
                directory: directories::BaseDirs::new()
                    .map(|dirs| dirs.home_dir().to_path_buf())
                    .unwrap_or_default(),
                suggested_name: if exporting {
                    "codebase-ssh.json".into()
                } else {
                    Default::default()
                },
                filters: vec![crate::file_picker::Filter {
                    label: "JSON",
                    extensions: vec!["json".into()],
                }],
            };
            match broker.client().submit(request, owner) {
                Ok(ticket) => {
                    self.error = None;
                    self.message = None;
                    self.picker = Some((ticket, owner, snapshot));
                }
                Err(_) => {
                    self.error = Some(anyhow::Error::new(CatalogError::Text(
                        "msg.cc993a7d4be5ccd4",
                    )))
                }
            }
        } else {
            self.error = Some(anyhow::Error::new(CatalogError::Text(
                "msg.cc993a7d4be5ccd4",
            )));
        }
    }
}

pub(crate) fn read_catalog(path: &Path) -> Result<Vec<Session>> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        bail!(CatalogError::Text("msg.76b2b6d1a4f58d3a"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        bail!(CatalogError::Text("msg.0c9d80ba851639cf"));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let mut profiles = match serde_json::from_slice::<Input>(bytes)
        .context(CatalogError::Text("msg.6d26a5e9523dbc2e"))?
    {
        Input::Catalog(catalog) if catalog.version == 1 => catalog.profiles,
        Input::Catalog(_) => bail!(CatalogError::Text("msg.023eabf0378b495c")),
        Input::Existing(profiles) => profiles,
    };
    if profiles.len() > MAX_PROFILES {
        bail!(CatalogError::CatalogLimit);
    }
    for (index, profile) in profiles.iter_mut().enumerate() {
        validate(profile).with_context(|| CatalogError::Profile(index + 1))?;
    }
    Ok(profiles)
}

pub(crate) fn sanitize_external_import_profile(profile: &mut Session) {
    profile.certificate.clear();
    profile.vault_certificate = None;
    profile.credential_id = None;
    profile.shortcut_id = None;
    profile.startup_macro = None;
    profile.options.log_path.clear();
    if let Some(proxy) = &mut profile.file_proxy {
        proxy.ssh_key.clear();
        proxy.program.clear();
        proxy.arguments.clear();
        proxy.ssh_command.clear();
        proxy.telnet_command.clear();
        if matches!(
            proxy.kind,
            crate::ssh_proxy::Kind::LocalCommand
                | crate::ssh_proxy::Kind::SshCommand
                | crate::ssh_proxy::Kind::Telnet
        ) {
            profile.file_proxy = None;
            profile.terminal_proxy = false;
        }
    }
}

pub(crate) fn sanitize_profile(profile: &mut Session) {
    profile.key.clear();
    profile.certificate.clear();
    profile.vault_certificate = None;
    profile.credential_id = None;
    profile.shortcut_id = None;
    profile.startup_macro = None;
    profile.remote_command.clear();
    profile.remote_command_pty = false;
    profile.keep_remote_shell = false;
    profile.options.log_path.clear();
    if let Some(proxy) = &mut profile.file_proxy {
        proxy.ssh_key.clear();
        proxy.program.clear();
        proxy.arguments.clear();
        proxy.ssh_command.clear();
        proxy.telnet_command.clear();
        if matches!(
            proxy.kind,
            crate::ssh_proxy::Kind::LocalCommand
                | crate::ssh_proxy::Kind::SshCommand
                | crate::ssh_proxy::Kind::Telnet
        ) {
            profile.file_proxy = None;
            profile.terminal_proxy = false;
        }
    }
}

pub(crate) fn validate_host_endpoint(host: &str) -> Result<()> {
    let trimmed = host.trim();
    if trimmed.is_empty() || host.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        bail!(crate::i18n::text("msg.d3965a29ac061db4"));
    }
    let bracketed = trimmed.starts_with('[') || trimmed.ends_with(']');
    let bare = trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(trimmed);
    if bare.is_empty()
        || bare.starts_with('-')
        || bare.contains(['[', ']'])
        || !bare
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-:".contains(&byte))
    {
        bail!(crate::i18n::text("msg.d3965a29ac061db4"));
    }
    if (bracketed || bare.contains(':')) && bare.parse::<std::net::Ipv6Addr>().is_err() {
        bail!(crate::i18n::text("msg.d3965a29ac061db4"));
    }
    Ok(())
}

pub(crate) fn validate_user(user: &str) -> Result<()> {
    if user.starts_with('-')
        || user.starts_with('/')
        || user.ends_with('/')
        || user.contains("..")
        || user.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        || user
            .bytes()
            .any(|byte| !byte.is_ascii_alphanumeric() && !b"._-@\\+=/".contains(&byte))
    {
        bail!(CatalogError::Text("msg.ccda0a91822a4a55"));
    }
    Ok(())
}

pub(crate) fn validate_jump(jump: &str) -> Result<()> {
    if !jump.is_empty() {
        for hop in jump.split(',') {
            let address = hop.strip_prefix("ssh://").unwrap_or(hop);
            if address.is_empty()
                || address.starts_with('-')
                || address.chars().any(|ch| ch.is_whitespace() || ch.is_control())
            {
                bail!(CatalogError::Text("msg.efa5810c0962c6e7"));
            }
            let host_part = if let Some((hop_user, hop_host)) = address.rsplit_once('@') {
                if hop_user.is_empty() || validate_user(hop_user).is_err() {
                    bail!(CatalogError::Text("msg.efa5810c0962c6e7"));
                }
                hop_host
            } else {
                address
            };
            if !host_part.bytes().all(host_byte) {
                bail!(CatalogError::Text("msg.efa5810c0962c6e7"));
            }
            let bare_host = host_part
                .strip_prefix('[')
                .and_then(|value| value.split_once(']').map(|(h, _)| h))
                .unwrap_or_else(|| host_part.split_once(':').map(|(h, _)| h).unwrap_or(host_part));
            if bare_host.is_empty() || bare_host.starts_with('-') || bare_host.contains(['[', ']'])
            {
                bail!(CatalogError::Text("msg.efa5810c0962c6e7"));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_key(key: &str) -> Result<()> {
    if key.chars().any(char::is_control) {
        bail!(CatalogError::Text("msg.0785be38b84734cc"));
    }
    Ok(())
}

fn validate(profile: &mut Session) -> Result<()> {
    if profile.file_proxy.as_ref().is_some_and(|p| {
        matches!(
            p.kind,
            crate::ssh_proxy::Kind::LocalCommand
                | crate::ssh_proxy::Kind::SshCommand
                | crate::ssh_proxy::Kind::Telnet
        )
    }) {
        bail!(CatalogError::Text("msg.65d37567ba668f19"));
    }
    sanitize_profile(profile);
    profile.name = profile.name.trim().into();
    profile.group = profile.group.trim().into();
    profile.fixed_title = profile.fixed_title.trim().into();
    profile.host = profile.host.trim().into();
    if profile.name.is_empty() {
        profile.name.clone_from(&profile.host);
    }
    for (value, limit) in [
        (&profile.name, 256),
        (&profile.group, 256),
        (&profile.fixed_title, 384),
        (&profile.host, 512),
        (&profile.user, 256),
        (&profile.key, 4096),
        (&profile.jump, 4096),
    ] {
        if value.len() > limit || value.chars().any(char::is_control) {
            bail!(CatalogError::Text("msg.0785be38b84734cc"));
        }
    }
    validate_host_endpoint(&profile.host)?;
    validate_user(&profile.user)?;
    validate_jump(&profile.jump)?;
    validate_key(&profile.key)?;
    profile.validate_file_proxy()?;
    profile.validate_command()?;
    Ok(())
}

fn host_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"._-:[]".contains(&byte)
}

fn write_catalog(path: &Path, mut profiles: Vec<Session>) -> Result<()> {
    if !crate::enterprise_policy::current().allow_connection_export {
        bail!(CatalogError::Text("msg.69c467057d1cf17c"));
    }
    for profile in &mut profiles {
        sanitize_profile(profile);
    }
    let path = crate::transfer_stage::local_destination(path)?;
    let body = serde_json::to_vec_pretty(&Catalog {
        version: 1,
        profiles,
    })?;
    if body.len() as u64 > MAX_BYTES {
        bail!(CatalogError::Text("msg.0c9d80ba851639cf"));
    }
    let mut file = tempfile::NamedTempFile::new_in(
        path.parent()
            .context(CatalogError::Text("msg.08764e56e36ec9aa"))?,
    )?;
    file.write_all(&body)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(&path)
        .map_err(|error| error.error)
        .context(CatalogError::Text("msg.2e4db34af024964b"))?;
    Ok(())
}

fn new_profiles<'a>(current: &'a [Session], incoming: &'a [Session]) -> Vec<&'a Session> {
    let portable = |profile: &Session| {
        let mut profile = profile.clone();
        profile.startup_macro = None;
        profile.shortcut_id = None;
        profile
    };
    let mut seen: HashSet<Session> = current.iter().map(portable).collect();
    incoming
        .iter()
        .filter(|profile| seen.insert(portable(profile)))
        .collect()
}

fn save_merge(current: &[Session], merged: &[Session]) -> Result<()> {
    if merged.len() > MAX_PROFILES {
        bail!(CatalogError::ListLimit);
    }
    session::save(current, merged)
}


