use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
};
use zeroize::{Zeroize, Zeroizing};
#[cfg(windows)]
#[path = "network_shares_windows.rs"]
mod native;
#[cfg(target_os = "linux")]
#[path = "network_shares_linux.rs"]
mod native;

const FILE: &str = "network-shares.json";
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Protocol {
    #[default]
    Smb,
    Nfs,
}
impl Protocol {
    fn label(self) -> &'static str {
        if self == Self::Smb {
            "SMB"
        } else {
            "NFS"
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Security {
    #[default]
    Sys,
    Krb5,
    Krb5i,
    Krb5p,
}
impl Security {
    fn value(self) -> &'static str {
        match self {
            Self::Sys => "sys",
            Self::Krb5 => "krb5",
            Self::Krb5i => "krb5i",
            Self::Krb5p => "krb5p",
        }
    }
}
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Profile {
    pub(crate) name: String,
    pub(crate) group: String,
    protocol: Protocol,
    pub(crate) host: String,
    share: String,
    pub(crate) user: String,
    domain: String,
    drive: String,
    anonymous: bool,
    security: Security,
    hard: bool,
    timeout: u16,
    retry: u8,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            protocol: Protocol::Smb,
            host: String::new(),
            share: String::new(),
            user: String::new(),
            domain: String::new(),
            drive: String::new(),
            anonymous: false,
            security: Security::Sys,
            hard: false,
            timeout: 10,
            retry: 1,
        }
    }
}
impl Profile {
    fn canonical_host(&self) -> Option<&str> {
        if self.host.is_empty()
            || self
                .host
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return None;
        }
        let inner = if let Some(rest) = self.host.strip_prefix('[') {
            let inner = rest.strip_suffix(']')?;
            inner.parse::<std::net::Ipv6Addr>().ok()?;
            return Some(inner);
        } else if self.host.contains('[') || self.host.contains(']') {
            return None;
        } else {
            self.host.as_str()
        };
        if inner.parse::<std::net::Ipv6Addr>().is_ok() {
            return Some(inner);
        }
        if !inner.starts_with('-')
            && inner != "."
            && inner != ".."
            && !inner.chars().any(|c| "\\/:@<>\"|?*".contains(c))
        {
            Some(inner)
        } else {
            None
        }
    }
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.trim().is_empty(),
            ShareText("msg.be6e502c9ef15a0d")
        );
        ensure!(
            self.canonical_host().is_some(),
            ShareText("msg.552a7333152a4482")
        );
        let parts = self
            .share
            .trim_matches(['/', '\\'])
            .split(['/', '\\'])
            .collect::<Vec<_>>();
        ensure!(
            (self.protocol == Protocol::Nfs && self.share == "/")
                || (!self.share.is_empty()
                    && parts.iter().all(|part| !part.is_empty()
                        && *part != "."
                        && *part != ".."
                        && !part
                            .chars()
                            .any(|c| c.is_control() || ":<>\"|?*".contains(c)))),
            ShareText("msg.07122c8f87ec9afd")
        );
        ensure!(
            !self
                .user
                .chars()
                .chain(self.domain.chars())
                .any(char::is_control),
            ShareText("msg.3225b341eaa47ea9")
        );
        if self.protocol == Protocol::Smb {
            ensure!(
                !self.share.starts_with("\\\\") && !self.share.starts_with("//"),
                ShareText("msg.36a9a62a963c7d7b")
            );
            ensure!(
                self.domain.is_empty() || !self.user.is_empty(),
                ShareText("msg.5c0fa91a0cd03e2d")
            );
        }
        if self.protocol == Protocol::Nfs {
            ensure!(
                self.share.starts_with('/') && !self.share.contains('\\'),
                ShareText("msg.3c7e36780ddf363a")
            );
            ensure!(
                (1..=60).contains(&self.timeout) && (1..=10).contains(&self.retry),
                ShareText("msg.e204d84eebe8b87e")
            );
            ensure!(
                !self.anonymous || self.security == Security::Sys,
                ShareText("msg.12fc496872e1c3d6")
            );
            if !self.drive.is_empty() {
                ensure!(
                    parse_drive(&self.drive).is_some(),
                    ShareText("msg.abf05b6b9c8215c0")
                );
            }
        }
        Ok(())
    }
    fn account(&self) -> String {
        if self.user.is_empty() || self.domain.is_empty() || self.user.contains(['\\', '@']) {
            self.user.clone()
        } else {
            format!("{}\\{}", self.domain, self.user)
        }
    }
    fn smb_host(&self) -> String {
        let host = self
            .canonical_host()
            .unwrap_or_else(|| self.host.trim().trim_matches(['[', ']']));
        if host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("{}.ipv6-literal.net", host.replace(':', "-"))
        } else {
            host.to_owned()
        }
    }
    fn nfs_target(&self) -> String {
        let host = self
            .canonical_host()
            .unwrap_or_else(|| self.host.trim().trim_matches(['[', ']']));
        let nfs_host = if host.contains(':') {
            format!("[{host}]")
        } else {
            host.to_owned()
        };
        format!("{nfs_host}:{}", self.share)
    }
    fn unc(&self) -> String {
        format!(
            r"\\{}\{}",
            self.smb_host(),
            self.share.trim_matches(['/', '\\']).replace('/', "\\")
        )
    }
    fn smb_root(&self) -> String {
        format!(
            r"\\{}\{}",
            self.smb_host(),
            self.share
                .trim_matches(['/', '\\'])
                .split(['/', '\\'])
                .next()
                .unwrap_or("")
        )
    }
    fn mount_args(&self, drive: char) -> Result<Vec<String>> {
        self.validate()?;
        ensure!(
            self.protocol == Protocol::Nfs,
            ShareText("msg.974d4465ebf6425e")
        );
        ensure!(
            ('D'..='Z').contains(&drive),
            ShareText("msg.e7d22f4f603a2be9")
        );
        let mut args = vec![
            "-o".into(),
            format!("mtype={}", if self.hard { "hard" } else { "soft" }),
            "-o".into(),
            format!("timeout={}", self.timeout),
            "-o".into(),
            format!("retry={}", self.retry),
            "-o".into(),
            format!("sec={}", self.security.value()),
        ];
        if self.anonymous {
            args.extend(["-o".into(), "anon".into()]);
        }
        args.extend([self.nfs_target(), format!("{drive}:")]);
        Ok(args)
    }
}
fn parse_drive(value: &str) -> Option<char> {
    let value = value.strip_suffix(':').unwrap_or(value);
    let [letter] = value.as_bytes() else {
        return None;
    };
    let letter = letter.to_ascii_uppercase() as char;
    ('D'..='Z').contains(&letter).then_some(letter)
}
fn choose_drive(value: &str, used: u32) -> Result<char> {
    if !value.is_empty() {
        let letter = parse_drive(value).context(ShareText("msg.de2343ab2a5c57fa"))?;
        ensure!(
            used & (1 << (letter as u8 - b'A')) == 0,
            ShareText("msg.e878a51d5121d531")
        );
        return Ok(letter);
    }
    ('D'..='Z')
        .rev()
        .find(|letter| used & (1 << (*letter as u8 - b'A')) == 0)
        .context(ShareText("msg.897151defd1dee6b"))
}
fn nfs_tools() -> Option<(PathBuf, PathBuf)> {
    static CACHED: std::sync::OnceLock<Option<(PathBuf, PathBuf)>> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            #[cfg(windows)]
            {
                let mut buffer = vec![0u16; 32768];
                let length = unsafe {
                    windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                        buffer.as_mut_ptr(),
                        buffer.len() as u32,
                    )
                } as usize;
                if length == 0 || length >= buffer.len() {
                    return None;
                }
                let root = PathBuf::from(String::from_utf16_lossy(&buffer[..length]));
                let mount = root.join("mount.exe");
                let umount = root.join("umount.exe");
                (mount.is_file() && umount.is_file()).then_some((mount, umount))
            }
            #[cfg(target_os = "linux")]
            {
                let mount = ["/usr/bin/mount", "/bin/mount"]
                    .into_iter()
                    .map(PathBuf::from)
                    .find(|p| p.is_file());
                let umount = ["/usr/bin/umount", "/bin/umount"]
                    .into_iter()
                    .map(PathBuf::from)
                    .find(|p| p.is_file());
                mount.zip(umount)
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            {
                None
            }
        })
        .clone()
}

pub fn release_all_leases_with_timeout(timeout: std::time::Duration) {
    #[cfg(any(windows, target_os = "linux"))]
    native::release_all_leases_with_timeout(timeout);
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = timeout;
}
fn nfs_button(ui: &mut egui::Ui, available: bool) -> egui::Response {
    crate::ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.faac003e19c039cd"), available)
        .on_disabled_hover_text(crate::i18n::text("msg.3fb683f36513dd99"))
}
struct Connected {
    profile: Profile,
    path: PathBuf,
    #[cfg(any(windows, target_os = "linux"))]
    _lease: native::Lease,
}
enum Ready {
    New(Connected),
    Existing(PathBuf),
}
impl Ready {
    fn path(&self) -> &Path {
        match self {
            Self::New(connection) => &connection.path,
            Self::Existing(path) => path,
        }
    }
}
#[derive(Debug)]
struct ShareText(&'static str);
impl std::fmt::Display for ShareText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}
impl std::error::Error for ShareText {}
enum ShareError {
    Empty,
    Load(anyhow::Error),
    Detailed(anyhow::Error),
    External(String),
}
fn validate_smb_password(password: &str) -> Result<()> {
    ensure!(
        !password.chars().any(|c| matches!(c, '\0' | '\r' | '\n')),
        ShareText("msg.3225b341eaa47ea9")
    );
    Ok(())
}

impl ShareError {
    fn clear(&mut self) {
        *self = Self::Empty;
    }
    fn display(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Load(error) => crate::tr_format!("msg.8dd6e13256606bb2", error = error),
            Self::Detailed(error) => format!("{error:#}"),
            Self::External(error) => error.clone(),
        }
    }
}
pub(crate) struct Manager {
    credentials: crate::saved_connections::PasswordState,
    pub visible: bool,
    pub(crate) profiles: Vec<Profile>,
    draft: Profile,
    editing: Option<crate::saved_connections::Entry>,
    password: Zeroizing<String>,
    pending: Option<mpsc::Receiver<Result<Connected>>>,
    cancel: Arc<AtomicBool>,
    ready: Option<Ready>,
    open_requested: bool,
    connections: Vec<Connected>,
    error: ShareError,
    status: Option<&'static str>,
    nfs_available: bool,
    pending_key_migration: Option<(String, String, String, bool)>,
}
impl Manager {
    pub(crate) fn has_active_connection(&self) -> bool {
        !self.connections.is_empty() || self.pending.is_some() || self.ready.is_some()
    }

    const WINDOW_ID: &'static str = "network-share-profile";

    pub(crate) fn reload_external_profiles(&mut self) {
        if self.visible {
            return;
        }
        if let Ok(profiles) = crate::storage::load::<Vec<Profile>>(FILE) {
            self.profiles = profiles;
            self.editing = None;
            if matches!(self.error, ShareError::Load(_)) {
                self.error = ShareError::Empty;
            }
        }
    }

    pub(crate) fn focus_form(ctx: &egui::Context) {
        crate::ui_dialogs::focus_existing_dialog(ctx, egui::Id::new(Self::WINDOW_ID));
    }

    pub(crate) fn collect_errors(&self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::Protocol as Log;
        let protocol = if matches!(self.draft.protocol, Protocol::Nfs) {
            Log::Nfs
        } else {
            Log::Smb
        };
        if !self.draft.host.is_empty() {
            journal.observe(
                protocol,
                0,
                &self.draft.name,
                &format!("{}/{}", self.draft.host, self.draft.share),
                &self.error.display(),
            );
        }
    }

    pub fn new() -> Self {
        let (profiles, error) = match crate::storage::load(FILE) {
            Ok(profiles) => (profiles, ShareError::Empty),
            Err(error) => (Vec::new(), ShareError::Load(error)),
        };
        Self {
            credentials: Default::default(),
            visible: false,
            profiles,
            draft: Profile::default(),
            editing: None,
            password: Zeroizing::new(String::new()),
            pending: None,
            cancel: Arc::new(AtomicBool::new(false)),
            ready: None,
            open_requested: false,
            connections: Vec::new(),
            error,
            status: None,
            nfs_available: nfs_tools().is_some(),
            pending_key_migration: None,
        }
    }
    fn profile_credential_key(profile: &Profile) -> String {
        crate::saved_connections::credential_key(
            "smb",
            (
                profile.host.trim(),
                profile.account(),
                profile.share.trim(),
            ),
        )
    }
    fn credential_key(&self) -> String {
        Self::profile_credential_key(&self.draft)
    }
    pub(crate) fn saved_launch_pending(&self) -> bool {
        self.credentials.connect
    }

    pub(crate) fn connect_saved(&mut self) {
        self.credentials.arm_connect();
    }
    pub(crate) fn process_vault(&mut self, vault: &mut crate::vault::Manager) {
        if let Some((old_key, new_key, label, clone_source)) = self.pending_key_migration.take() {
            vault.offer_key_migration(old_key, new_key, label, clone_source);
        }
        if self.credentials.connect {
            if let Err(e) = self.draft.validate() {
                self.error = ShareError::Detailed(e);
                self.credentials.connect = false;
                return;
            }
        }
        let key = self.credential_key();
        if self.credentials.prepare(
            vault,
            self.visible,
            key,
            format!("SMB · {} · {}", self.draft.name, self.draft.host),
            &mut self.password,
        ) {
            if let Err(error) = self.connect() {
                self.error = ShareError::Detailed(error);
            }
        }
    }
    pub(crate) fn fill_saved(&mut self, key: &str, credentials: &crate::vault::Credentials) {
        if self.visible && self.credential_key() == key {
            self.credentials.fill(key, credentials, &mut self.password);
        }
    }
    pub(crate) fn can_open(&self, protocol: Protocol) -> bool {
        self.pending.is_none() || self.draft.protocol == protocol
    }
    pub(crate) fn can_open_nfs(&self) -> bool {
        self.can_open(Protocol::Nfs) && self.nfs_available
    }
    pub fn open(&mut self, protocol: Protocol) {
        if !self.can_open(protocol) {
            return;
        }
        if self.pending.is_some() || (self.visible && self.draft.protocol == protocol) {
            self.visible = true;
            return;
        }
        self.ready = None;
        self.open_requested = false;
        self.editing = None;
        self.password.zeroize();
        self.draft = Profile {
            protocol,
            ..Default::default()
        };
        self.visible = true;
    }
    pub fn nfs_menu_button(&mut self, ui: &mut egui::Ui) -> egui::Response {
        self.nfs_available = nfs_tools().is_some();
        if self.nfs_available && !self.can_open(Protocol::Nfs) {
            return crate::ui_widgets::tree_menu_item(ui, crate::i18n::text("msg.faac003e19c039cd"), false);
        }
        nfs_button(ui, self.nfs_available)
    }
    fn save(&mut self) -> Result<()> {
        self.draft.name = self.draft.name.trim().into();
        self.draft.group = self.draft.group.trim().into();
        self.draft.validate()?;
        let mut profiles = self.profiles.clone();
        let index = if let Some(entry) = &self.editing {
            crate::saved_connections::checked(&profiles, entry)?;
            entry.index
        } else {
            ensure!(
                !profiles.iter().any(|p| p.protocol == self.draft.protocol
                    && p.group == self.draft.group
                    && p.name == self.draft.name),
                ShareText("msg.4915fdd3f3862449")
            );
            profiles.len()
        };
        ensure!(
            !profiles.iter().enumerate().any(|(other, p)| other != index
                && p.protocol == self.draft.protocol
                && p.group == self.draft.group
                && p.name == self.draft.name),
            ShareText("msg.484c8effa11f0725")
        );
        let old_profile = if index < profiles.len() {
            Some(profiles[index].clone())
        } else {
            None
        };
        if index == profiles.len() {
            profiles.push(self.draft.clone());
        } else {
            profiles[index] = self.draft.clone();
        }
        crate::saved_connections::save(FILE, &self.profiles, &profiles)?;
        self.profiles = profiles;
        self.editing = Some(self.entry(index));
        self.status = Some("msg.2fe8f2fd72439d26");
        if let Some(old) = old_profile {
            if old.protocol == Protocol::Smb && self.draft.protocol == Protocol::Smb {
                let old_key = Self::profile_credential_key(&old);
                let new_key = self.credential_key();
                if old_key != new_key && self.password.is_empty() {
                    let clone_source = self
                        .profiles
                        .iter()
                        .enumerate()
                        .any(|(i, p)| i != index && Self::profile_credential_key(p) == old_key);
                    self.pending_key_migration = Some((
                        old_key,
                        new_key,
                        format!("SMB · {} · {}", self.draft.name, self.draft.host),
                        clone_source,
                    ));
                }
            }
        }
        Ok(())
    }
    fn entry(&self, index: usize) -> crate::saved_connections::Entry {
        let profile = &self.profiles[index];
        crate::saved_connections::entry(
            if profile.protocol == Protocol::Smb {
                crate::saved_connections::Kind::Smb
            } else {
                crate::saved_connections::Kind::Nfs
            },
            index,
            profile,
            if profile.protocol == Protocol::Smb {
                profile.unc()
            } else {
                format!("{}:{}", profile.host, profile.share)
            },
        )
    }
    pub fn saved_entries(&self) -> Vec<crate::saved_connections::Entry> {
        (0..self.profiles.len())
            .map(|index| self.entry(index))
            .collect()
    }
    pub fn edit_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<()> {
        self.credentials = Default::default();
        ensure!(self.pending.is_none(), ShareText("msg.021fc68cb9c9fcd8"));
        self.draft = crate::saved_connections::checked(&self.profiles, entry)?;
        self.editing = Some(entry.clone());
        self.password.zeroize();
        self.ready = None;
        self.open_requested = false;
        self.nfs_available = nfs_tools().is_some();
        self.visible = true;
        Ok(())
    }
    pub(crate) fn duplicate_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<crate::saved_connections::Entry> {
        ensure!(self.pending.is_none(), ShareText("msg.021fc68cb9c9fcd8"));
        crate::saved_connections::duplicate(FILE, &mut self.profiles, entry)
    }
    pub fn remove_saved(&mut self, entry: &crate::saved_connections::Entry) -> Result<()> {
        ensure!(self.pending.is_none(), ShareText("msg.021fc68cb9c9fcd8"));
        self.profiles = crate::saved_connections::remove(FILE, &self.profiles, entry)?;
        self.editing = None;
        Ok(())
    }
    fn connect(&mut self) -> Result<()> {
        ensure!(self.pending.is_none(), ShareText("msg.e49ac61e5228c63d"));
        self.save()?;
        if self.draft.protocol == Protocol::Nfs {
            ensure!(self.nfs_available, ShareText("msg.26a3ff08e6e63d06"));
        }
        if self.password.is_empty() {
            if let Some(connection) = self.connections.iter().find(|c| c.profile == self.draft) {
                self.ready = Some(Ready::Existing(connection.path.clone()));
                self.open_requested = true;
                return Ok(());
            }
        }
        ensure!(
            self.password.is_empty() || !self.draft.user.is_empty(),
            ShareText("msg.979b9feb891a0902")
        );
        validate_smb_password(&self.password)?;
        let profile = self.draft.clone();
        let password = std::mem::replace(&mut self.password, Zeroizing::new(String::new()));
        self.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel.clone();
        let (send, receive) = mpsc::channel();
        std::thread::Builder::new()
            .name("network-share-connect".into())
            .spawn(move || {
                #[cfg(any(windows, target_os = "linux"))]
                let result = native::connect(profile, password, &cancel);
                #[cfg(not(any(windows, target_os = "linux")))]
                let result = {
                    let _ = (profile, password, cancel);
                    Err(anyhow::anyhow!(ShareText("msg.32fb748422777f72")))
                };
                let _ = send.send(result);
            })?;
        self.pending = Some(receive);
        self.status = Some("msg.e2449ea8e46ec3c3");
        Ok(())
    }
    fn poll(&mut self) {
        let Some(receive) = &self.pending else {
            return;
        };
        let result = match receive.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!(ShareText("msg.531f51a0667e6b04"))),
        };
        self.pending = None;
        if self.cancel.load(Ordering::Relaxed) {
            drop(result);
            self.status = Some("msg.23a2a9bfcf74c4a1");
            return;
        }
        match result {
            Ok(connection) => {
                self.ready = Some(Ready::New(connection));
                self.open_requested = true;
                self.status = Some("msg.105fe2f786c38e99");
            }
            Err(error) => self.error = ShareError::Detailed(error),
        }
    }
    pub fn take_open_path(&mut self) -> Option<PathBuf> {
        if !self.open_requested {
            return None;
        }
        self.open_requested = false;
        self.ready.as_ref().map(|ready| ready.path().to_owned())
    }
    pub fn opened(&mut self) {
        if let Some(Ready::New(connection)) = self.ready.take() {
            if !self
                .connections
                .iter()
                .any(|existing| existing.profile == connection.profile)
            {
                self.connections.push(connection);
            }
        }
        self.visible = false;
    }
    pub fn open_failed(&mut self, error: String) {
        self.error = ShareError::External(error);
        self.visible = true;
    }
    fn connection_fields(&mut self, ui: &mut egui::Ui) {
        ui.add_enabled_ui(self.pending.is_none() && self.ready.is_none(), |ui| {
            if self.draft.protocol == Protocol::Smb {
                use crate::ui_widgets::{
                    connection_field_with_width as field_w, connection_pair as pair,
                    measure_caption_width,
                };
                let left_w = measure_caption_width(
                    ui,
                    &[
                        crate::i18n::text("msg.907efbd4ce48253b"),
                        crate::i18n::text("msg.d4a6795c199fb461"),
                        crate::i18n::text("msg.5a03382f1926059f"),
                        crate::i18n::text("msg.2a5c42af7c00743b"),
                        crate::i18n::text("msg.6d0b5e48e0409bb4"),
                    ],
                );
                let right_w = measure_caption_width(
                    ui,
                    &[
                        crate::i18n::text("msg.1da7e9372e2f45a2"),
                        crate::i18n::text("msg.7ad4b7be8f9b03c5"),
                        crate::i18n::text("msg.cb1a2074b3a027ff"),
                    ],
                );
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.907efbd4ce48253b"), left_w, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.group)
                                    .hint_text(crate::i18n::text("msg.9ed5aecdd190af4c"))
                                    .desired_width(f32::INFINITY),
                            );
                        })
                    },
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.1da7e9372e2f45a2"), right_w, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.name)
                                    .desired_width(f32::INFINITY),
                            );
                        })
                    },
                );
                field_w(ui, crate::i18n::text("msg.d4a6795c199fb461"), left_w, |ui| {
                    ui.label("SMB");
                });
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.5a03382f1926059f"), left_w, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.host)
                                    .desired_width(f32::INFINITY),
                            );
                        })
                    },
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.7ad4b7be8f9b03c5"), right_w, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.share)
                                    .hint_text(crate::i18n::text("msg.d4358d250dc47060"))
                                    .desired_width(f32::INFINITY),
                            );
                        })
                    },
                );
                pair(
                    ui,
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.2a5c42af7c00743b"), left_w, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.draft.user)
                                    .hint_text(crate::i18n::text("msg.56140d90193c0122"))
                                    .desired_width(f32::INFINITY),
                            );
                        })
                    },
                    |ui| {
                        field_w(ui, crate::i18n::text("msg.cb1a2074b3a027ff"), right_w, |ui| {
                            self.credentials.field(ui, &mut self.password);
                        })
                    },
                );
                ui.separator();
                field_w(ui, crate::i18n::text("msg.6d0b5e48e0409bb4"), left_w, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.draft.domain)
                            .hint_text(crate::i18n::text("msg.f6d959d4c72b589e"))
                            .desired_width(f32::INFINITY),
                    );
                });
            } else {
                crate::saved_connections::metadata(ui, &mut self.draft.group, &mut self.draft.name);
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.5a03382f1926059f"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.host).desired_width(f32::INFINITY),
                );
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.0a9d626e88d256de"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.share)
                        .hint_text("/export/data")
                        .desired_width(f32::INFINITY),
                );
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.c32bb1037683f7be"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.draft.drive)
                        .hint_text(crate::i18n::text("msg.353cf589e95b3c85"))
                        .desired_width(f32::INFINITY),
                );
                crate::ui_widgets::field_label(ui, crate::i18n::text("msg.d90121745924a07f"));
                egui::ComboBox::from_id_salt("nfs-security")
                    .width(ui.available_width())
                    .selected_text(self.draft.security.value())
                    .show_ui(ui, |ui| {
                        for security in [
                            Security::Sys,
                            Security::Krb5,
                            Security::Krb5i,
                            Security::Krb5p,
                        ] {
                            ui.selectable_value(
                                &mut self.draft.security,
                                security,
                                security.value(),
                            );
                        }
                    });
                ui.checkbox(
                    &mut self.draft.anonymous,
                    crate::i18n::text("msg.62d04fc64c901e56"),
                );
                ui.checkbox(
                    &mut self.draft.hard,
                    crate::i18n::text("msg.d2009473a4e92d34"),
                );
                ui.horizontal(|ui| {
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.da774b21d828751b"));
                    ui.add(
                        egui::DragValue::new(&mut self.draft.timeout)
                            .range(1..=60)
                            .suffix(crate::i18n::text("msg.ddae8eb8bf21eb5d")),
                    );
                    crate::ui_widgets::field_label(ui, crate::i18n::text("msg.68c9613d06369b6f"));
                    ui.add(egui::DragValue::new(&mut self.draft.retry).range(1..=10));
                });
                ui.weak(crate::i18n::text("msg.6d174d6e0f02f358"));
                if !self.nfs_available {
                    ui.weak(crate::i18n::text("msg.e5e73a5bf6e9a673"));
                }
            }
        });
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        self.poll();
        if !self.visible {
            return;
        }
        let mut open = true;
        crate::ui_dialogs::Window::new_display(crate::tr_format!(
            "msg.b559ce32964ab249",
            self.draft.protocol.label()
        ))
        .id(egui::Id::new(Self::WINDOW_ID))
        .owner_modal(true)
        .open(&mut open)
        .default_width(if self.draft.protocol == Protocol::Smb {
            860.
        } else {
            720.
        })
        .show(ctx, |ui| {
            self.connection_fields(ui);
            crate::ui_widgets::error_notification(
                ui,
                &crate::connection_errors::describe("SMB / NFS", &self.error.display()),
            );
            if let Some(status) = self.status {
                ui.label(crate::i18n::text(status));
            }
            let available = self.draft.protocol == Protocol::Smb || self.nfs_available;
            crate::ui_widgets::dialog_actions(ui, |ui| {
                if ui
                    .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                    .clicked()
                {
                    self.visible = false;
                }
                if self.ready.is_some() {
                    if crate::ui_widgets::primary_action(
                        ui,
                        crate::i18n::text("msg.c3ce8af18a39b4c6"),
                    )
                    .clicked()
                    {
                        self.open_requested = true;
                    }
                } else if crate::ui_widgets::primary_enabled(
                    ui,
                    crate::i18n::text("msg.36b4c0b07f08c596"),
                    available && self.pending.is_none(),
                )
                .on_hover_text(crate::i18n::text("msg.03aca69eeb54b98b"))
                .clicked()
                {
                    self.credentials.arm_connect();
                }
                if crate::ui_widgets::profile_save_button(
                    ui,
                    self.editing.is_some(),
                    crate::i18n::text("msg.45c18dd6b9035529"),
                    self.pending.is_none() && self.ready.is_none(),
                ) {
                    self.error.clear();
                    match self.save() {
                        Ok(()) => self.credentials.save = true,
                        Err(error) => self.error = ShareError::Detailed(error),
                    }
                }
            });
        });
        self.visible &= open;
        if !self.visible {
            self.cancel.store(true, Ordering::Relaxed);
            self.ready = None;
            self.open_requested = false;
            self.password.zeroize();
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}


