use crate::ftp::{self, Security};
use eframe::egui;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const PROFILES_FILE: &str = "ftp-profiles.json";

use crate::ui_widgets::{connection_field as form_field, connection_pair as form_pair};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Protocol {
    #[default]
    Ftp,
    Sftp,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Profile {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) group: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: String,
    pub(crate) security: Security,
    #[serde(default)]
    pub(crate) active: bool,
    #[serde(default)]
    pub(crate) protocol: Protocol,
    #[serde(default)]
    pub(crate) key: String,
    #[serde(default)]
    pub(crate) keepalive: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) keepalive_disabled: bool,
    #[serde(default)]
    pub(crate) compression: bool,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            host: String::new(),
            port: 21,
            user: String::new(),
            security: Security::default(),
            active: false,
            protocol: Protocol::Ftp,
            key: String::new(),
            keepalive: 60,
            keepalive_disabled: false,
            compression: false,
        }
    }
}

fn credential_key_for(
    protocol: Protocol,
    host: &str,
    port: u16,
    user: &str,
    key: &str,
    security: Security,
) -> String {
    let normalized_host = host.trim().to_ascii_lowercase();
    let user = user.trim();
    if protocol == Protocol::Sftp {
        crate::saved_connections::credential_key("sftp", (normalized_host, port, user, key.trim()))
    } else {
        crate::saved_connections::credential_key("ftp", (normalized_host, port, user, security))
    }
}

fn legacy_credential_key_for(
    protocol: Protocol,
    host: &str,
    port: u16,
    user: &str,
    key: &str,
    security: Security,
) -> String {
    crate::saved_connections::credential_key(
        if protocol == Protocol::Sftp {
            "sftp"
        } else {
            "ftp"
        },
        (host.trim(), port, user.trim(), key.trim(), security),
    )
}

fn normalize_ftp_host(
    raw_host: &str,
    current_port: u16,
    security: Security,
) -> Result<(String, u16, Security), &'static str> {
    let trimmed = raw_host.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("msg.e8f0ff14410b62b3");
    }
    let mut next_security = security;
    let mut rest = trimmed;
    if let Some(scheme_pos) = trimmed.find("://") {
        let scheme = &trimmed[..scheme_pos];
        if scheme.eq_ignore_ascii_case("ftp") {
            rest = &trimmed[scheme_pos + 3..];
        } else if scheme.eq_ignore_ascii_case("ftps") {
            rest = &trimmed[scheme_pos + 3..];
            if next_security == Security::Plain {
                next_security = Security::Explicit;
            }
        } else {
            return Err("msg.8837c7cfcbbe259f");
        }
        rest = rest.trim_end_matches('/');
    }
    if rest.is_empty()
        || rest
            .chars()
            .any(|ch| matches!(ch, '/' | '?' | '#' | '@' | '\\'))
    {
        return Err("msg.8837c7cfcbbe259f");
    }
    let (host, port) = if let Some(after_open) = rest.strip_prefix('[') {
        let Some((ipv6, tail)) = after_open.split_once(']') else {
            return Err("msg.8837c7cfcbbe259f");
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_err() {
            return Err("msg.8837c7cfcbbe259f");
        }
        if tail.is_empty() {
            (ipv6.to_owned(), current_port)
        } else if let Some(port_str) = tail.strip_prefix(':') {
            let parsed = port_str
                .parse::<u16>()
                .ok()
                .filter(|&port| port > 0)
                .ok_or("msg.024e67a8536439c4")?;
            (ipv6.to_owned(), parsed)
        } else {
            return Err("msg.8837c7cfcbbe259f");
        }
    } else if rest.contains(':') {
        if rest.parse::<std::net::Ipv6Addr>().is_ok() {
            (rest.to_owned(), current_port)
        } else {
            let Some((h, port_str)) = rest.rsplit_once(':') else {
                return Err("msg.8837c7cfcbbe259f");
            };
            if h.is_empty() || h.contains(':') || h.contains('[') || h.contains(']') {
                return Err("msg.8837c7cfcbbe259f");
            }
            let parsed = port_str
                .parse::<u16>()
                .ok()
                .filter(|&port| port > 0)
                .ok_or("msg.024e67a8536439c4")?;
            (h.to_owned(), parsed)
        }
    } else {
        if rest.contains('[') || rest.contains(']') {
            return Err("msg.8837c7cfcbbe259f");
        }
        (rest.to_owned(), current_port)
    };
    if host.is_empty() || ftp::validate_arg(&host).is_err() {
        return Err("msg.8837c7cfcbbe259f");
    }
    Ok((host, port, next_security))
}

impl Profile {
    pub(crate) fn credential_key(&self) -> String {
        credential_key_for(
            self.protocol,
            &self.host,
            self.port,
            &self.user,
            &self.key,
            self.security,
        )
    }
    pub(crate) fn legacy_credential_key(&self) -> String {
        legacy_credential_key_for(
            self.protocol,
            &self.host,
            self.port,
            &self.user,
            &self.key,
            self.security,
        )
    }
    pub(crate) fn ssh_profile(&self) -> crate::session::Session {
        crate::session::Session {
            name: self.name.clone(),
            group: self.group.clone(),
            host: self.host.clone(),
            user: self.user.clone(),
            port: self.port,
            key: self.key.clone(),
            keepalive_seconds: self.keepalive,
            compression: self.compression,
            ..Default::default()
        }
    }
    pub(crate) fn protocol_label(&self) -> &'static str {
        if self.protocol == Protocol::Sftp {
            "SFTP"
        } else {
            security_label(self.security)
        }
    }
    pub(crate) fn effective_ftp_keepalive(&self) -> u16 {
        if self.keepalive == 0 {
            if self.keepalive_disabled {
                0
            } else {
                60
            }
        } else {
            self.keepalive
        }
    }
}

struct PendingKeyMigration {
    old_key: String,
    old_legacy_key: String,
    new_key: String,
    label: String,
    clone_source: bool,
    legacy_clone_source: bool,
}
pub(crate) struct OpenRequest {
    pub(crate) profile: Profile,
    pub(crate) password: Zeroizing<String>,
}

pub struct Manager {
    pub visible: bool,
    credentials: crate::saved_connections::PasswordState,
    host: String,
    port: u16,
    security: Security,
    active: bool,
    user: String,
    profile_name: String,
    profile_group: String,
    protocol: Protocol,
    key: String,
    keepalive: u16,
    compression: bool,
    open_request: Option<OpenRequest>,
    key_picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        Option<usize>,
        Protocol,
        String,
    )>,
    key_picker_request: Option<egui::ViewportId>,
    pub(crate) profiles: Vec<Profile>,
    selected_profile: Option<usize>,
    profile_error: String,
    password: Zeroizing<String>,
    pending_key_migration: Option<PendingKeyMigration>,
    pending_legacy_migration: Option<PendingKeyMigration>,
    error: String,
    error_phrase: Option<(&'static str, String)>,
    error_is_local: bool,
}

impl Default for Manager {
    fn default() -> Self {
        let (profiles, profile_error) = match crate::storage::load(PROFILES_FILE) {
            Ok(profiles) => (profiles, String::new()),
            Err(error) => (
                Vec::new(),
                crate::tr_format!("msg.cbe65a17ce41bb39", error = error),
            ),
        };
        Self {
            visible: false,
            credentials: Default::default(),
            host: String::new(),
            port: 21,
            security: Security::default(),
            active: false,
            user: "anonymous".into(),
            profile_name: String::new(),
            profile_group: String::new(),
            protocol: Protocol::Ftp,
            key: String::new(),
            keepalive: 60,
            compression: false,
            open_request: None,
            key_picker: None,
            key_picker_request: None,
            profiles,
            selected_profile: None,
            profile_error,
            password: Zeroizing::new(String::new()),
            pending_key_migration: None,
            pending_legacy_migration: None,
            error: String::new(),
            error_phrase: None,
            error_is_local: false,
        }
    }
}

impl Manager {
    pub(crate) fn reload_external_profiles(&mut self) {
        if self.visible {
            return;
        }
        if let Ok(profiles) = crate::storage::load::<Vec<Profile>>(PROFILES_FILE) {
            self.profiles = profiles;
            self.profile_error.clear();
            if self
                .selected_profile
                .is_some_and(|index| index >= self.profiles.len())
            {
                self.selected_profile = None;
            }
        }
    }
}

impl Manager {
    pub(crate) fn open_new_connection_form(&mut self) {
        self.select_profile(None);
        self.error.clear();
        self.error_phrase = None;
        self.error_is_local = false;
        self.visible = true;
    }

    pub(crate) fn collect_errors(&self, journal: &mut crate::connection_error_log::Journal) {
        use crate::connection_error_log::Protocol as Log;
        let protocol = if matches!(self.protocol, Protocol::Sftp) {
            Log::Sftp
        } else {
            Log::Ftp
        };
        if !self.host.is_empty() && self.error_phrase.is_none() && !self.error_is_local {
            journal.observe(
                protocol,
                0,
                &self.profile_name,
                &format!("{}:{}", self.host, self.port),
                &self.error,
            );
        }
    }

    fn set_phrase_error(&mut self, key: &'static str) {
        self.error = crate::i18n::text(key).to_owned();
        self.error_phrase = Some((key, self.error.clone()));
        self.error_is_local = true;
    }
    fn uses_key_passphrase(&self) -> bool {
        self.protocol == Protocol::Sftp && !self.key.trim().is_empty()
    }
    pub(crate) fn saved_launch_pending(&self) -> bool {
        self.credentials.connect
    }

    pub(crate) fn connect_saved(&mut self) {
        self.credentials.arm_connect();
    }
    fn credential_key(&self) -> String {
        credential_key_for(
            self.protocol,
            &self.host,
            self.port,
            &self.user,
            &self.key,
            self.security,
        )
    }
    fn legacy_credential_key(&self) -> String {
        legacy_credential_key_for(
            self.protocol,
            &self.host,
            self.port,
            &self.user,
            &self.key,
            self.security,
        )
    }
    fn flush_key_migrations(&mut self, vault: &mut crate::vault::Manager) {
        if let Some(migration) = self.pending_key_migration.take() {
            if vault.is_unlocked() {
                if migration.old_key != migration.new_key && vault.has_key(&migration.old_key) {
                    vault.offer_key_migration(
                        migration.old_key,
                        migration.new_key,
                        migration.label,
                        migration.clone_source,
                    );
                } else if migration.old_legacy_key != migration.new_key
                    && vault.has_key(&migration.old_legacy_key)
                {
                    vault.offer_key_migration(
                        migration.old_legacy_key,
                        migration.new_key,
                        migration.label,
                        migration.legacy_clone_source,
                    );
                }
            } else if vault.may_have_vault() {
                if migration.old_key != migration.new_key {
                    vault.offer_key_migration(
                        migration.old_key.clone(),
                        migration.new_key.clone(),
                        migration.label.clone(),
                        migration.clone_source,
                    );
                }
                if migration.old_legacy_key != migration.old_key
                    && migration.old_legacy_key != migration.new_key
                {
                    self.pending_legacy_migration = Some(migration);
                }
            }
        }
        if vault.is_unlocked() && !vault.is_busy() && !vault.has_pending_writes() {
            if let Some(migration) = self.pending_legacy_migration.take() {
                if !vault.has_key(&migration.new_key)
                    && !vault.has_key(&migration.old_key)
                    && vault.has_key(&migration.old_legacy_key)
                {
                    vault.offer_key_migration(
                        migration.old_legacy_key,
                        migration.new_key,
                        migration.label,
                        migration.legacy_clone_source,
                    );
                }
            }
        }
    }
    pub(crate) fn process_vault(&mut self, vault: &mut crate::vault::Manager) {
        self.flush_key_migrations(vault);
        if self.credentials.connect && !self.save_profile() {
            self.credentials.connect = false;
            return;
        }
        self.flush_key_migrations(vault);
        let new_key = self.credential_key();
        let legacy_key = self.legacy_credential_key();
        let label = format!(
            "{} · {} · {}@{}",
            if self.protocol == Protocol::Sftp {
                "SFTP"
            } else {
                "FTP"
            },
            self.profile_name,
            self.user,
            self.host
        );
        let save_clicked = self.credentials.save;
        let ready_to_open = self.credentials.prepare_without_store_with_fallback(
            vault,
            self.visible,
            new_key.clone(),
            Some(legacy_key.as_str()),
            &mut self.password,
        );
        if self.visible && (save_clicked || ready_to_open) && !self.password.is_empty() {
            let credentials = if self.uses_key_passphrase() {
                crate::vault::Credentials {
                    password: String::new(),
                    passphrase: (*self.password).clone(),
                    gateway_password: String::new(),
                }
            } else {
                crate::vault::Credentials::password_only((*self.password).clone())
            };
            vault.store(new_key, label, credentials);
        }
        if ready_to_open {
            self.request_open();
        }
    }
    pub(crate) fn fill_saved(&mut self, key: &str, credentials: &crate::vault::Credentials) {
        if self.visible && (self.credential_key() == key || self.legacy_credential_key() == key) {
            if self.uses_key_passphrase() && !credentials.passphrase.is_empty() {
                let adapted = crate::vault::Credentials::password_only(credentials.passphrase.clone());
                self.credentials.fill(key, &adapted, &mut self.password);
            } else {
                self.credentials.fill(key, credentials, &mut self.password);
            }
        }
    }
    fn select_profile(&mut self, index: Option<usize>) {
        self.key_picker = None;
        self.key_picker_request = None;
        self.credentials = Default::default();
        self.selected_profile = index;
        self.error.clear();
        self.error_phrase = None;
        self.error_is_local = false;

        self.password.zeroize();
        if let Some(profile) = index.and_then(|index| self.profiles.get(index)) {
            self.profile_name.clone_from(&profile.name);
            self.profile_group.clone_from(&profile.group);
            self.host.clone_from(&profile.host);
            self.user.clone_from(&profile.user);
            self.port = profile.port;
            self.security = profile.security;
            self.active = profile.active;
            self.protocol = profile.protocol;
            self.key = profile.key.clone();
            self.keepalive = if profile.protocol == Protocol::Ftp {
                profile.effective_ftp_keepalive()
            } else {
                profile.keepalive
            };
            self.compression = profile.compression;
        } else {
            self.profile_name.clear();
            self.profile_group.clear();
            self.host.clear();
            self.user = "anonymous".into();
            self.security = Security::default();
            self.active = false;
            self.port = self.security.port();
            self.protocol = Protocol::Ftp;
            self.key.clear();
            self.keepalive = 60;
            self.compression = false;
        }
    }

    fn save_profile(&mut self) -> bool {
        let name = self.profile_name.trim().to_owned();
        let mut host = self.host.trim().to_owned();
        let mut port = self.port;
        let mut security = self.security;
        let user = self.user.trim().to_owned();
        let key_path = self.key.trim().to_owned();
        if name.is_empty() || host.is_empty() || user.is_empty() || port == 0 {
            self.set_phrase_error("msg.5921c753abdc633f");
            return false;
        }
        if host.chars().any(|ch| ch.is_whitespace() || ch.is_control())
            || ftp::validate_arg(&user).is_err()
        {
            self.set_phrase_error("msg.e8f0ff14410b62b3");
            return false;
        }
        if self.protocol == Protocol::Ftp {
            match normalize_ftp_host(&host, port, security) {
                Ok((normalized_host, normalized_port, normalized_security)) => {
                    host = normalized_host;
                    port = normalized_port;
                    security = normalized_security;
                }
                Err(key) => {
                    self.set_phrase_error(key);
                    return false;
                }
            }
        }
        let mut profiles = self.profiles.clone();
        let profile = Profile {
            name: name.clone(),
            group: self.profile_group.trim().to_owned(),
            host: host.clone(),
            port,
            user: user.clone(),
            security,
            active: self.active,
            protocol: self.protocol,
            key: key_path.clone(),
            keepalive: self.keepalive,
            keepalive_disabled: self.protocol == Protocol::Ftp && self.keepalive == 0,
            compression: self.compression,
        };
        if self.protocol == Protocol::Sftp {
            if let Err(error) = profile.ssh_profile().validate_endpoint() {
                self.error = error.to_string();
                self.error_phrase = None;
                self.error_is_local = true;
                return false;
            }
            if key_path.contains('\0') {
                self.set_phrase_error("msg.aa9ced64635f1e34");
                return false;
            }
        }
        let old_profile = self
            .selected_profile
            .and_then(|idx| profiles.get(idx).cloned());
        if old_profile.as_ref() == Some(&profile) {
            self.profile_name = name;
            self.profile_group = profile.group;
            self.host = host;
            self.port = port;
            self.security = security;
            self.user = user;
            self.key = key_path;
            self.error.clear();
            self.error_phrase = None;
            self.error_is_local = false;
            return true;
        }
        let new_key = profile.credential_key();
        let new_legacy_key = profile.legacy_credential_key();
        let label = format!(
            "{} · {} · {}@{}",
            if profile.protocol == Protocol::Sftp {
                "SFTP"
            } else {
                "FTP"
            },
            profile.name,
            profile.user,
            profile.host
        );
        let index = if let Some(index) = self.selected_profile {
            profiles[index] = profile;
            index
        } else {
            profiles.push(profile);
            profiles.len() - 1
        };
        if self.write_profiles(profiles) {
            self.selected_profile = Some(index);
            self.profile_name = name;
            self.profile_group = self.profile_group.trim().to_owned();
            self.host = host;
            self.port = port;
            self.security = security;
            self.user = user;
            self.key = key_path;
            if let Some(old) = old_profile {
                let old_key = old.credential_key();
                let old_legacy_key = old.legacy_credential_key();
                if (old_key != new_key || old_legacy_key != new_legacy_key)
                    && self.password.is_empty()
                {
                    let clone_source = self
                        .profiles
                        .iter()
                        .enumerate()
                        .any(|(i, p)| i != index && p.credential_key() == old_key);
                    let legacy_clone_source = self
                        .profiles
                        .iter()
                        .enumerate()
                        .any(|(i, p)| i != index && p.legacy_credential_key() == old_legacy_key);
                    self.pending_key_migration = Some(PendingKeyMigration {
                        old_key,
                        old_legacy_key,
                        new_key,
                        label,
                        clone_source,
                        legacy_clone_source,
                    });
                }
            }
            true
        } else {
            false
        }
    }

    fn write_profiles(&mut self, profiles: Vec<Profile>) -> bool {
        if !self.profile_error.is_empty() {
            return false;
        }
        let result = crate::saved_connections::save_with_lock(
            PROFILES_FILE, "ftp-profiles.lock", &self.profiles, &profiles,
        );
        match result {
            Ok(()) => {
                self.profiles = profiles;
                self.error.clear();
                self.error_phrase = None;
                self.error_is_local = false;
                true
            }
            Err(error) => {
                self.error = crate::tr_format!("msg.1dc44e117c315292", error = error);
                self.error_phrase = None;
                self.error_is_local = true;
                false
            }
        }
    }

    fn change_protocol(&mut self, protocol: Protocol) {
        let old_port = if self.protocol == Protocol::Sftp {
            22
        } else {
            self.security.port()
        };
        if self.port == old_port {
            self.port = if protocol == Protocol::Sftp {
                22
            } else {
                self.security.port()
            };
        }
        let old_keepalive = if self.protocol == Protocol::Sftp { 0 } else { 60 };
        if self.keepalive == old_keepalive {
            self.keepalive = if protocol == Protocol::Sftp { 0 } else { 60 };
        }
        self.protocol = protocol;
    }
    fn request_open(&mut self) {
        if !self.save_profile() {
            return;
        }
        if let Some(profile) = self
            .selected_profile
            .and_then(|index| self.profiles.get(index))
        {
            self.open_request = Some(OpenRequest {
                profile: profile.clone(),
                password: std::mem::replace(&mut self.password, Zeroizing::new(String::new())),
            });
        }
    }
    pub(crate) fn take_open_request(&mut self) -> Option<OpenRequest> {
        self.open_request.take()
    }
    pub(crate) fn restore_open_password(&mut self, password: Zeroizing<String>, error: String) {
        self.password = password;
        self.error = error;
        self.error_phrase = None;
        self.error_is_local = false;
        self.visible = true;
    }
    fn connection_form(&mut self, ui: &mut egui::Ui) {
        form_pair(
            ui,
            |ui| {
                form_field(ui, crate::i18n::text("msg.907efbd4ce48253b"), false, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.profile_group)
                            .hint_text(crate::i18n::text("msg.9ed5aecdd190af4c"))
                            .desired_width(f32::INFINITY),
                    );
                });
            },
            |ui| {
                form_field(ui, crate::i18n::text("msg.1da7e9372e2f45a2"), true, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.profile_name)
                            .desired_width(f32::INFINITY),
                    );
                });
            },
        );
        form_field(ui, crate::i18n::text("msg.d4a6795c199fb461"), false, |ui| {
            let mut protocol = self.protocol;
            egui::ComboBox::from_id_salt("file-connection-protocol")
                .width(ui.available_width())
                .truncate()
                .selected_text(if protocol == Protocol::Sftp {
                    "SFTP"
                } else {
                    "FTP"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut protocol, Protocol::Ftp, "FTP");
                    ui.selectable_value(&mut protocol, Protocol::Sftp, "SFTP");
                });
            if protocol != self.protocol {
                self.change_protocol(protocol);
            }
        });
        form_pair(
            ui,
            |ui| {
                form_field(ui, crate::i18n::text("msg.5a03382f1926059f"), false, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.host).desired_width(f32::INFINITY));
                });
            },
            |ui| {
                form_field(ui, crate::i18n::text("msg.90947197f86bfdea"), true, |ui| {
                    ui.add_sized(
                        [ui.available_width(), 28.],
                        egui::DragValue::new(&mut self.port).range(1..=65535),
                    );
                });
            },
        );
        form_pair(
            ui,
            |ui| {
                form_field(ui, crate::i18n::text("msg.2a5c42af7c00743b"), false, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.user).desired_width(f32::INFINITY));
                });
            },
            |ui| {
                form_field(ui, crate::i18n::text("msg.cb1a2074b3a027ff"), true, |ui| {
                    self.credentials.field(ui, &mut self.password);
                });
            },
        );
        ui.separator();
        if self.protocol == Protocol::Ftp {
            form_field(ui, crate::i18n::text("msg.2dc15cfdf25f3ad1"), false, |ui| {
                let previous = self.security;
                egui::ComboBox::from_id_salt("file-connection-tls")
                    .width(ui.available_width())
                    .truncate()
                    .selected_text(security_label(self.security))
                    .show_ui(ui, |ui| {
                        for security in [Security::Explicit, Security::Implicit, Security::Plain] {
                            ui.selectable_value(
                                &mut self.security,
                                security,
                                security_label(security),
                            );
                        }
                    });
                if self.security != previous && self.port == previous.port() {
                    self.port = self.security.port();
                }
            });
            let mut passive = !self.active;
            if ui
                .checkbox(&mut passive, crate::i18n::text("msg.8136beff58182236"))
                .on_hover_text(crate::i18n::text("msg.5be825a3b52ca88c"))
                .changed()
            {
                self.active = !passive;
            }
            form_field(ui, "Keepalive", false, |ui| {
                ui.add(
                    egui::DragValue::new(&mut self.keepalive)
                        .range(0..=65535)
                        .suffix(crate::i18n::text("msg.ddae8eb8bf21eb5d")),
                )
                .on_hover_text(crate::i18n::text("msg.ee4ed869bc818643"));
            });
            if self.security == Security::Plain {
                ui.weak(crate::i18n::text("msg.4b535d923326e807"));
            }
        } else {
            form_field(ui, crate::i18n::text("msg.8e06279228e70ec2"), false, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::ui_widgets::icon_button(
                        ui,
                        crate::ui_widgets::Icon::Folder,
                        crate::i18n::text("msg.17f00b12c6c25727"),
                        false,
                        self.key_picker.is_none(),
                    )
                    .clicked()
                    {
                        self.key_picker_request = Some(ui.ctx().viewport_id());
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut self.key)
                            .hint_text(crate::i18n::text("msg.f6d959d4c72b589e"))
                            .desired_width(f32::INFINITY),
                    );
                });
            });
            form_field(ui, "Keepalive", false, |ui| {
                ui.add(
                    egui::DragValue::new(&mut self.keepalive)
                        .range(0..=65535)
                        .suffix(crate::i18n::text("msg.ddae8eb8bf21eb5d")),
                )
                .on_hover_text(crate::i18n::text("msg.d608dfed13b70687"));
            });
            ui.checkbox(
                &mut self.compression,
                crate::i18n::text("msg.fe614d23615fe460"),
            );
        }
    }
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        _motion: crate::motion::Style,
        broker: Option<&mut crate::file_picker_broker::Broker>,
    ) {
        if !self.visible {
            self.key_picker = None;
            self.key_picker_request = None;
            return;
        }
        if let Some((ticket, owner, profile, protocol, original_key)) = &self.key_picker {
            if let Some(result) = ticket.try_take() {
                if crate::ui_dialogs::owner_identity_live(ctx, *owner)
                    && *profile == self.selected_profile
                    && *protocol == self.protocol
                    && *original_key == self.key
                {
                    match result {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            if let Some(path) = selection.paths.into_iter().next() {
                                self.key = path.to_string_lossy().into_owned();
                            }
                        }
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = crate::i18n::phrase(
                                "msg.c6b9df78c0d73c03",
                                &[("error", error.to_string())],
                            );
                            self.error_phrase = None;
                            self.error_is_local = true;
                        }
                        crate::file_picker_broker::Reply::Cancelled => {}
                    }
                }
                self.key_picker = None;
            }
        }
        let mut open = true;
        crate::ui_dialogs::Window::new("msg.a4303f9e40ad0869")
            .id(egui::Id::new("file-connection-editor"))
            .owner_modal(true)
            .open(&mut open)
            .default_width(860.)
            .show(ctx, |ui| {
                self.connection_form(ui);
                crate::ui_widgets::error_notification(ui, &self.profile_error);
                let shown_error = self
                    .error_phrase
                    .as_ref()
                    .filter(|(_, original)| original == &self.error)
                    .map(|(key, _)| crate::i18n::text(key))
                    .unwrap_or(&self.error);
                let displayed_error = if self.error_phrase.is_some() || self.error_is_local {
                    shown_error.to_owned()
                } else {
                    crate::connection_errors::describe(
                        if self.protocol == Protocol::Sftp {
                            "SSH / SFTP"
                        } else {
                            "FTP"
                        },
                        shown_error,
                    )
                };
                crate::ui_widgets::error_notification(ui, &displayed_error);
                crate::ui_widgets::dialog_actions(ui, |ui| {
                    if ui
                        .button(crate::i18n::text("msg.8fbe9b75cbdfbfa6"))
                        .clicked()
                    {
                        self.visible = false;
                    }
                    if crate::ui_widgets::primary_enabled(
                        ui,
                        crate::i18n::text("msg.36b4c0b07f08c596"),
                        self.profile_error.is_empty(),
                    )
                    .on_hover_text(crate::i18n::text("msg.03aca69eeb54b98b"))
                    .clicked()
                    {
                        self.credentials.arm_connect();
                    }
                    if crate::ui_widgets::profile_save_button(
                        ui,
                        self.selected_profile.is_some(),
                        crate::i18n::text("msg.45c18dd6b9035529"),
                        self.profile_error.is_empty(),
                    ) {
                        if self.save_profile() {
                            self.credentials.save = true;
                        }
                    }
                });
            });
        self.visible &= open;
        if !self.visible {
            self.password.zeroize();
            self.key_picker = None;
            self.open_request = None;
        }
        if let Some(viewport) = self.key_picker_request.take().filter(|_| self.visible) {
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let request = crate::file_picker::Request {
                    id: egui::Id::new("ftp-ssh-key-picker"),
                    owner: viewport,
                    title: Some("msg.17f00b12c6c25727"),
                    mode: crate::file_picker::Mode::OpenFile,
                    directory: directories::BaseDirs::new()
                        .map(|dirs| dirs.home_dir().to_path_buf())
                        .unwrap_or_default(),
                    suggested_name: Default::default(),
                    filters: Vec::new(),
                };
                match broker.client().submit(request, owner) {
                    Ok(ticket) => {
                        self.key_picker = Some((
                            ticket,
                            owner,
                            self.selected_profile,
                            self.protocol,
                            self.key.clone(),
                        ))
                    }
                    Err(_) => self.set_phrase_error("msg.cc993a7d4be5ccd4"),
                }
            } else {
                self.set_phrase_error("msg.cc993a7d4be5ccd4");
            }
        }
    }
}

fn security_label(mode: Security) -> &'static str {
    match mode {
        Security::Explicit => "FTPS (AUTH TLS)",
        Security::Implicit => crate::i18n::text("msg.c3faa912507c077b"),
        Security::Plain => crate::i18n::text("msg.60775bff5ea42256"),
    }
}

impl Manager {
    pub fn saved_entries(&self) -> Vec<crate::saved_connections::Entry> {
        self.profiles
            .iter()
            .enumerate()
            .map(|(index, p)| {
                crate::saved_connections::entry(
                    crate::saved_connections::Kind::Ftp,
                    index,
                    p,
                    format!("{} · {}@{}:{}", p.protocol_label(), p.user, p.host, p.port),
                )
            })
            .collect()
    }
    pub fn edit_saved(&mut self, entry: &crate::saved_connections::Entry) -> anyhow::Result<()> {
        crate::saved_connections::checked(&self.profiles, entry)?;

        self.select_profile(Some(entry.index));
        self.visible = true;
        Ok(())
    }
    pub(crate) fn duplicate_saved(&mut self, entry: &crate::saved_connections::Entry) -> anyhow::Result<crate::saved_connections::Entry> {
        let (profiles, duplicate) = crate::saved_connections::duplicate_profiles(&self.profiles, entry)?;
        anyhow::ensure!(self.write_profiles(profiles), "{}", self.error);
        Ok(duplicate)
    }
    pub fn remove_saved(&mut self, entry: &crate::saved_connections::Entry) -> anyhow::Result<()> {
        crate::saved_connections::checked(&self.profiles, entry)?;
        let mut profiles = self.profiles.clone();
        profiles.remove(entry.index);
        if !self.write_profiles(profiles) {
            anyhow::bail!("{}", self.error);
        }
        self.selected_profile = match self.selected_profile {
            Some(selected) if selected == entry.index => None,
            Some(selected) if selected > entry.index => Some(selected - 1),
            other => other,
        };
        Ok(())
    }
}




