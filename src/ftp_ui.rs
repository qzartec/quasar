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
    #[serde(default)]
    pub(crate) environment: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) credential_id: Option<String>,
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) initial_path: String,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: String::new(),
            environment: String::new(),
            credential_id: None,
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
            initial_path: String::new(),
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
            environment: self.environment.clone(),
            credential_id: self.credential_id.clone(),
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
    draft_environment: String,
    draft_credential_id: Option<String>,
    draft_initial_path: String,
    env_registry: crate::env_labels::Registry,
    named_credentials: Vec<crate::vault::NamedCredentialMeta>,
    rejected_named_credentials: std::collections::BTreeSet<String>,
    named_creds_synced: bool,
    named_waiting: bool,
    named_waiting_unlock: bool,
    named_epoch: u64,
    named_requested_key: String,
    used_named_credential_id: Option<String>,
    active_named_credential_id: Option<String>,
    pending_rejected_credential_id: Option<String>,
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
    close_after_save: bool,
    cert_trust: crate::saved_connections::CertTrustUi,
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
            draft_environment: String::new(),
            draft_credential_id: None,
            draft_initial_path: String::new(),
            env_registry: crate::env_labels::Registry::load(),
            named_credentials: Vec::new(),
            rejected_named_credentials: std::collections::BTreeSet::new(),
            named_creds_synced: false,
            named_waiting: false,
            named_waiting_unlock: false,
            named_epoch: 0,
            named_requested_key: String::new(),
            used_named_credential_id: None,
            active_named_credential_id: None,
            pending_rejected_credential_id: None,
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
            close_after_save: false,
            cert_trust: crate::saved_connections::CertTrustUi::new(),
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
    pub(crate) fn set_env_registry(&mut self, registry: &crate::env_labels::Registry) {
        if &self.env_registry != registry {
            self.env_registry = registry.clone();
        }
    }

    fn protocol_allowed_by_policy(
        protocol: Protocol,
        policy: &crate::enterprise_policy::Policy,
    ) -> bool {
        match protocol {
            Protocol::Ftp => policy.allow_ftp,
            Protocol::Sftp => policy.allow_sftp,
        }
    }

    pub(crate) fn open_quick_connect(&mut self, ctx: &egui::Context, profile: Profile) {
        let policy = crate::enterprise_policy::current();
        if !Self::protocol_allowed_by_policy(profile.protocol, &policy) {
            self.set_phrase_error("msg.596ebff47c93b467");
            return;
        }
        self.select_profile(None);
        self.profile_name = profile.name;
        self.profile_group = profile.group;
        self.draft_environment = profile.environment;
        self.draft_credential_id = profile.credential_id;
        self.draft_initial_path = profile.initial_path;
        self.host = profile.host;
        self.port = profile.port;
        self.user = profile.user;
        self.security = profile.security;
        self.active = profile.active;
        self.protocol = profile.protocol;
        self.key = profile.key;
        self.keepalive = profile.keepalive;
        self.compression = profile.compression;
        self.error.clear();
        self.error_phrase = None;
        self.error_is_local = false;
        self.close_after_save = false;
        self.visible = true;
        crate::ui_dialogs::Window::new("msg.a4303f9e40ad0869")
            .id(egui::Id::unique("file-connection-editor"))
            .focus_existing(ctx);
    }

    pub(crate) fn mark_named_credential_rejected(&mut self, credential_id: &str) {
        let trimmed = credential_id.trim();
        if !trimmed.is_empty() {
            self.rejected_named_credentials.insert(trimmed.to_owned());
            self.pending_rejected_credential_id = Some(trimmed.to_owned());
        }
    }

    fn transport_encrypted(&self) -> bool {
        self.protocol == Protocol::Sftp || self.security != Security::Plain
    }

    fn named_credential_deny_key(deny: crate::vault::NamedCredentialDeny) -> &'static str {
        match deny {
            crate::vault::NamedCredentialDeny::Rejected => "msg.fbb2cdeebb417c04",
            crate::vault::NamedCredentialDeny::UnencryptedDisallowed => "msg.22aace565980fb3f",
            crate::vault::NamedCredentialDeny::HostPatternMismatch => "msg.6f87d04515cbada8",
            crate::vault::NamedCredentialDeny::IntegrityMismatch => "msg.6d08cdc729f4c2d6",
            crate::vault::NamedCredentialDeny::NotFound => "msg.be329b6b77ef08fe",
            crate::vault::NamedCredentialDeny::VaultLocked => "msg.20b0b20553541456",
        }
    }

    pub(crate) fn open_new_connection_form(&mut self) {
        let policy = crate::enterprise_policy::current();
        if !policy.allow_ftp && !policy.allow_sftp {
            self.set_phrase_error("msg.596ebff47c93b467");
            return;
        }
        self.select_profile(None);
        if !policy.allow_ftp && policy.allow_sftp {
            self.change_protocol(Protocol::Sftp);
        }
        self.error.clear();
        self.error_phrase = None;
        self.error_is_local = false;
        self.close_after_save = false;
        self.visible = true;
    }

    pub(crate) fn set_draft_group(&mut self, group: &str) {
        self.profile_group = group.to_owned();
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
        if !Self::protocol_allowed_by_policy(self.protocol, &crate::enterprise_policy::current()) {
            self.credentials.connect = false;
            self.set_phrase_error("msg.596ebff47c93b467");
            return;
        }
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
        if let Some(rejected_id) = self.pending_rejected_credential_id.take() {
            vault.mark_rejected(&rejected_id);
        }
        if !self.named_creds_synced && vault.named_credentials().is_empty() {
            vault.reload_named_credentials();
            self.named_creds_synced = true;
        }
        let current_named = vault.named_credentials();
        if self.named_credentials != current_named {
            self.named_credentials = current_named.to_vec();
        }
        let current_rejected: std::collections::BTreeSet<String> = current_named
            .iter()
            .filter(|c| vault.is_rejected(&c.id))
            .map(|c| c.id.clone())
            .collect();
        if self.rejected_named_credentials != current_rejected {
            self.rejected_named_credentials = current_rejected;
        }
        self.flush_key_migrations(vault);
        let named_id = self
            .draft_credential_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        if let Some(cred_id) = named_id {
            if !self.visible {
                self.named_waiting = false;
                self.named_waiting_unlock = false;
                self.named_requested_key.clear();
                self.credentials.load = false;
                self.credentials.connect = false;
                self.credentials.save = false;
                return;
            }
            if self.credentials.connect && !self.save_profile() {
                self.credentials.connect = false;
                return;
            }
            self.flush_key_migrations(vault);
            self.credentials.save = false;
            if self.close_after_save {
                self.close_after_save = false;
                self.visible = false;
                self.password.zeroize();
                return;
            }
            if self.named_waiting && self.named_epoch != vault.cancellation_epoch() {
                self.named_waiting = false;
                self.named_waiting_unlock = false;
                self.named_requested_key.clear();
                self.credentials.connect = false;
            }
            let encrypted = self.transport_encrypted();
            let named_key = crate::vault::named_credential_key(&cred_id);
            if self.credentials.load
                || (self.credentials.connect && self.password.is_empty() && !self.named_waiting)
            {
                if self.credentials.load {
                    self.password.zeroize();
                    self.used_named_credential_id = None;
                }
                self.credentials.load = false;
                match vault.request_named_credential(&cred_id, &self.host, encrypted) {
                    Ok(queued) => {
                        self.named_waiting = queued;
                        self.named_waiting_unlock = false;
                        self.named_epoch = vault.cancellation_epoch();
                        self.named_requested_key = named_key;
                        if !queued {
                            self.credentials.connect = false;
                        }
                    }
                    Err(crate::vault::NamedCredentialDeny::VaultLocked)
                        if vault.may_have_vault() =>
                    {
                        self.named_waiting = true;
                        self.named_waiting_unlock = true;
                        self.named_epoch = vault.cancellation_epoch();
                        self.named_requested_key = named_key;
                    }
                    Err(deny) => {
                        self.credentials.connect = false;
                        self.named_waiting = false;
                        self.named_waiting_unlock = false;
                        self.named_requested_key.clear();
                        self.set_phrase_error(Self::named_credential_deny_key(deny));
                    }
                }
            } else if self.named_waiting && self.named_waiting_unlock && vault.is_unlocked() {
                self.named_waiting_unlock = false;
                match vault.request_named_credential(&cred_id, &self.host, encrypted) {
                    Ok(queued) => {
                        self.named_waiting = queued;
                        self.named_requested_key = named_key;
                        if !queued {
                            self.credentials.connect = false;
                        }
                    }
                    Err(deny) => {
                        self.credentials.connect = false;
                        self.named_waiting = false;
                        self.named_requested_key.clear();
                        self.set_phrase_error(Self::named_credential_deny_key(deny));
                    }
                }
            } else if self.named_waiting
                && !self.named_waiting_unlock
                && vault.available()
                && !self.named_requested_key.is_empty()
                && !vault.has_key(&self.named_requested_key)
            {
                self.named_waiting = false;
                self.credentials.connect = false;
                self.named_requested_key.clear();
                self.set_phrase_error(Self::named_credential_deny_key(
                    crate::vault::NamedCredentialDeny::NotFound,
                ));
            }
            if self.credentials.connect && !self.named_waiting && !self.password.is_empty() {
                self.credentials.connect = false;
                self.active_named_credential_id = Some(cred_id);
                self.request_open();
            }
            return;
        }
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
            self.active_named_credential_id = None;
            self.close_after_save = false;
            self.request_open();
        } else if self.close_after_save {
            self.close_after_save = false;
            self.visible = false;
            self.password.zeroize();
        }
    }
    pub(crate) fn fill_saved(&mut self, key: &str, credentials: &crate::vault::Credentials) {
        if self.visible {
            if let Some(cred_id) = self
                .draft_credential_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                if crate::vault::named_credential_key(cred_id) == key {
                    self.named_waiting = false;
                    self.named_waiting_unlock = false;
                    self.named_requested_key.clear();
                    self.password.zeroize();
                    let secret = if self.uses_key_passphrase() && !credentials.passphrase.is_empty()
                    {
                        credentials.passphrase.clone()
                    } else {
                        credentials.password.clone()
                    };
                    self.password = Zeroizing::new(secret);
                    self.used_named_credential_id = Some(cred_id.to_owned());
                    return;
                }
            }
        }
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
        self.named_waiting = false;
        self.named_waiting_unlock = false;
        self.named_requested_key.clear();
        self.used_named_credential_id = None;
        if let Some(profile) = index.and_then(|index| self.profiles.get(index)) {
            self.profile_name.clone_from(&profile.name);
            self.profile_group.clone_from(&profile.group);
            self.draft_environment.clone_from(&profile.environment);
            self.draft_credential_id.clone_from(&profile.credential_id);
            self.draft_initial_path.clone_from(&profile.initial_path);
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
            self.draft_environment.clear();
            self.draft_credential_id = None;
            self.draft_initial_path.clear();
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
            environment: self.draft_environment.trim().to_owned(),
            credential_id: self.draft_credential_id.clone(),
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
            initial_path: self.draft_initial_path.trim().to_owned(),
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
        if !Self::protocol_allowed_by_policy(self.protocol, &crate::enterprise_policy::current()) {
            self.set_phrase_error("msg.596ebff47c93b467");
            return;
        }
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
        let lower = error.to_ascii_lowercase();
        let is_auth_error = lower.contains("530")
            || lower.contains("430")
            || lower.contains("auth")
            || lower.contains("permission denied");
        if is_auth_error {
            if let Some(cred_id) = self
                .active_named_credential_id
                .take()
                .or_else(|| self.draft_credential_id.clone())
            {
                self.mark_named_credential_rejected(&cred_id);
                self.password.zeroize();
                self.error = error;
                self.error_phrase = None;
                self.error_is_local = false;
                self.visible = true;
                return;
            }
        }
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
                    let first = crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut self.profile_group)
                            .hint_text(crate::i18n::text("msg.9ed5aecdd190af4c")),
                    );
                    crate::ui_dialogs::focus_first_field_if_new(ui, &first);
                });
            },
            |ui| {
                form_field(ui, crate::i18n::text("msg.1da7e9372e2f45a2"), true, |ui| {
                    crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut self.profile_name),
                    );
                });
            },
        );
        form_field(ui, crate::i18n::text("msg.d4a6795c199fb461"), false, |ui| {
            let policy = crate::enterprise_policy::current();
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
                    if policy.allow_ftp || !policy.hide_disabled_ui {
                        ui.add_enabled_ui(policy.allow_ftp, |ui| {
                            ui.selectable_value(&mut protocol, Protocol::Ftp, "FTP");
                        });
                    }
                    if policy.allow_sftp || !policy.hide_disabled_ui {
                        ui.add_enabled_ui(policy.allow_sftp, |ui| {
                            ui.selectable_value(&mut protocol, Protocol::Sftp, "SFTP");
                        });
                    }
                });
            if protocol != self.protocol && Self::protocol_allowed_by_policy(protocol, &policy) {
                self.change_protocol(protocol);
            }
        });
        form_pair(
            ui,
            |ui| {
                form_field(ui, crate::i18n::text("msg.5a03382f1926059f"), false, |ui| {
                    crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut self.host),
                    );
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
                    crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut self.user),
                    );
                });
            },
            |ui| {
                form_field(ui, crate::i18n::text("msg.cb1a2074b3a027ff"), true, |ui| {
                    self.credentials.field(ui, &mut self.password);
                });
            },
        );
        crate::env_labels::selector_field(
            ui,
            "ftp-draft-environment",
            &mut self.draft_environment,
            &self.env_registry,
        );
        if !self.named_credentials.is_empty() || self.draft_credential_id.is_some() {
            let previous_cred = self.draft_credential_id.clone();
            let named_creds = self.named_credentials.clone();
            let rejected_creds = self.rejected_named_credentials.clone();
            let stale_cred_id = self
                .draft_credential_id
                .as_deref()
                .filter(|cid| !cid.trim().is_empty() && !named_creds.iter().any(|c| c.id == *cid))
                .map(str::to_owned);
            let selected_cred = self
                .draft_credential_id
                .as_deref()
                .and_then(|cid| named_creds.iter().find(|c| c.id == cid));
            let selected_rejected =
                selected_cred.is_some_and(|c| rejected_creds.contains(&c.id));
            form_field(ui, crate::i18n::text("msg.e41e73414f047ba2"), false, |ui| {
                let selected_label = if stale_cred_id.is_some() {
                    crate::i18n::text("msg.5a86e5d090b0143a").to_owned()
                } else if let Some(cred) = selected_cred {
                    if rejected_creds.contains(&cred.id) {
                        format!(
                            "{} [{}]",
                            cred.label,
                            crate::i18n::text("msg.fbb2cdeebb417c04")
                        )
                    } else {
                        cred.label.clone()
                    }
                } else {
                    crate::i18n::text("msg.43e5ab70f691a6a6").to_owned()
                };
                egui::ComboBox::from_id_salt("ftp-draft-named-cred")
                    .selected_text(selected_label)
                    .width(ui.available_width().max(110.0))
                    .show_ui(ui, |ui| {
                        let _ = ui.selectable_value(
                            &mut self.draft_credential_id,
                            None,
                            crate::i18n::text("msg.43e5ab70f691a6a6"),
                        );
                        for cred in &named_creds {
                            let base = if cred.username.trim().is_empty() {
                                cred.label.clone()
                            } else {
                                format!("{} ({})", cred.label, cred.username)
                            };
                            let label = if rejected_creds.contains(&cred.id) {
                                format!(
                                    "{base} [{}]",
                                    crate::i18n::text("msg.fbb2cdeebb417c04")
                                )
                            } else {
                                base
                            };
                            if ui
                                .selectable_value(
                                    &mut self.draft_credential_id,
                                    Some(cred.id.clone()),
                                    label,
                                )
                                .clicked()
                                && (self.user.trim().is_empty() || self.user == "anonymous")
                                && !cred.username.trim().is_empty()
                            {
                                self.user = cred.username.clone();
                            }
                        }
                    });
            });
            if stale_cred_id.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        egui::Color32::from_rgb(245, 190, 90),
                        crate::i18n::text("msg.5a86e5d090b0143a"),
                    );
                    if ui
                        .small_button(crate::i18n::text("msg.404b41bf6230cad8"))
                        .clicked()
                    {
                        self.draft_credential_id = None;
                    }
                });
            } else if selected_rejected {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    crate::i18n::text("msg.fd24f6992147f986"),
                );
            }
            if self.draft_credential_id != previous_cred {
                self.named_waiting = false;
                self.named_waiting_unlock = false;
                self.named_requested_key.clear();
                if self.used_named_credential_id.take().is_some() {
                    self.password.zeroize();
                }
            }
        }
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
            } else {
                let targets = if !self.host.trim().is_empty() && self.port > 0 {
                    vec![crate::ftp::ftps_pin_key(&self.host, self.port)]
                } else {
                    Vec::new()
                };
                egui::CollapsingHeader::new(crate::i18n::text("msg.ee2abb32ad93511d"))
                    .id_salt("ftps-editor-certs-header")
                    .default_open(true)
                    .show(ui, |ui| {
                        self.cert_trust.show_embedded(
                            ui,
                            Some(crate::saved_connections::CertProtocol::Ftps),
                            Some(&targets),
                            "ftps-editor-certs",
                        );
                    });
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
                    crate::ui_widgets::pasteable_singleline(
                        ui,
                        egui::TextEdit::singleline(&mut self.key)
                            .hint_text(crate::i18n::text("msg.f6d959d4c72b589e")),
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
            .id(egui::Id::unique("file-connection-editor"))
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
                let proto_allowed = Self::protocol_allowed_by_policy(
                    self.protocol,
                    &crate::enterprise_policy::current(),
                );
                let can_connect = self.profile_error.is_empty() && proto_allowed;
                if can_connect && crate::ui_widgets::modal_enter_pressed(ui) {
                    self.credentials.arm_connect();
                }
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
                        can_connect,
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
                            self.close_after_save = true;
                        }
                    }
                });
            });
        self.visible &= open;
        if self.visible {
            self.cert_trust.show_confirm_dialog(ctx, "ftps-editor-certs");
        }
        if !self.visible {
            self.password.zeroize();
            self.key_picker = None;
            self.open_request = None;
            self.close_after_save = false;
            self.cert_trust.invalidate();
        }
        if let Some(viewport) = self.key_picker_request.take().filter(|_| self.visible) {
            if let (Some(owner), Some(broker)) =
                (crate::ui_dialogs::owner_identity(ctx, viewport), broker)
            {
                broker.activate_owner(owner);
                let request = crate::file_picker::Request {
                    id: egui::Id::unique("ftp-ssh-key-picker"),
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
    fn profile_reachability_endpoint(profile: &Profile) -> Option<(String, u16)> {
        let host = profile.host.trim();
        if host.is_empty() {
            return None;
        }
        let port = if profile.port != 0 {
            profile.port
        } else {
            match (profile.protocol, profile.security) {
                (Protocol::Sftp, _) => 22,
                (Protocol::Ftp, Security::Implicit) => 990,
                (Protocol::Ftp, _) => 21,
            }
        };
        Some((host.to_owned(), port))
    }
    pub(crate) fn saved_endpoint(&self, index: usize) -> Option<(String, u16)> {
        self.profiles
            .get(index)
            .and_then(Self::profile_reachability_endpoint)
    }
    pub(crate) fn reachability_endpoints(&self) -> Vec<(String, u16)> {
        self.profiles
            .iter()
            .filter_map(Self::profile_reachability_endpoint)
            .collect()
    }
    pub(crate) fn saved_entry_cert_targets(
        &self,
        entry: &crate::saved_connections::Entry,
    ) -> Option<(crate::saved_connections::CertProtocol, String, Vec<String>)> {
        let profile = crate::saved_connections::checked(&self.profiles, entry).ok()?;
        if profile.protocol != Protocol::Ftp || profile.security == Security::Plain {
            return None;
        }
        let host = profile.host.trim();
        if host.is_empty() || profile.port == 0 {
            return None;
        }
        let target = crate::ftp::ftps_pin_key(host, profile.port);
        let title = if profile.name.trim().is_empty() {
            entry.name.clone()
        } else {
            profile.name.clone()
        };
        Some((
            crate::saved_connections::CertProtocol::Ftps,
            title,
            vec![target],
        ))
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




