use serde::{Deserialize, Serialize};
use std::sync::mpsc::{self, Receiver};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const NAMED_CREDENTIAL_PREFIX: &str = "named:";
pub const SSH_TOTP_SECRET_PREFIX: &str = "ssh-totp:";

pub fn named_credential_key(id: &str) -> String {
    format!("{NAMED_CREDENTIAL_PREFIX}{id}")
}

pub fn named_credential_id(key: &str) -> Option<&str> {
    key.strip_prefix(NAMED_CREDENTIAL_PREFIX)
}

#[derive(Clone, Default, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Credentials {
    pub password: String,
    pub passphrase: String,
    #[serde(default)]
    pub gateway_password: String,
}

impl Credentials {
    pub fn password_only(password: String) -> Self {
        Self {
            password,
            passphrase: String::new(),
            gateway_password: String::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.password.is_empty()
            && self.passphrase.is_empty()
            && self.gateway_password.is_empty()
    }

    pub fn merge_from(&mut self, incoming: &mut Self) {
        for (stored, incoming) in [
            (&mut self.password, &mut incoming.password),
            (&mut self.passphrase, &mut incoming.passphrase),
            (&mut self.gateway_password, &mut incoming.gateway_password),
        ] {
            if !incoming.is_empty() {
                stored.zeroize();
                std::mem::swap(stored, incoming);
            }
        }
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(any(test, feature = "test-support"), derive(Serialize))]
pub enum CredentialField {
    Password,
    Passphrase,
    Gateway,
}

impl CredentialField {
    pub const ALL: [Self; 3] = [Self::Password, Self::Passphrase, Self::Gateway];

    pub fn label(self, record_key: &str) -> &'static str {
        if record_key.starts_with(SSH_TOTP_SECRET_PREFIX) && matches!(self, Self::Password) {
            return crate::i18n::text("msg.53080e5d26af2852");
        }
        crate::i18n::text(match (record_key.starts_with("s3:"), self) {
            (true, Self::Password) => "msg.d172b2fce8a28eb9",
            (true, Self::Passphrase) => "msg.96e55503b3f28bf0",
            (true, Self::Gateway) => "msg.2a373c6b850cefcf",
            (false, Self::Password) => "msg.2fe04a29706f6d9b",
            (false, Self::Passphrase) => "msg.3e315e887c83ff8a",
            (false, Self::Gateway) => "msg.9c2fe1d8b6ec618d",
        })
    }

    pub fn value(self, credentials: &Credentials) -> &str {
        match self {
            Self::Password => &credentials.password,
            Self::Passphrase => &credentials.passphrase,
            Self::Gateway => &credentials.gateway_password,
        }
    }

    pub fn clear(self, credentials: &mut Credentials) {
        match self {
            Self::Password => credentials.password.zeroize(),
            Self::Passphrase => credentials.passphrase.zeroize(),
            Self::Gateway => credentials.gateway_password.zeroize(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedCredentialMeta {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub host_patterns: Vec<String>,
    #[serde(default)]
    pub allow_unencrypted: bool,
}

fn wildcard_match_ascii_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let h: Vec<char> = text.chars().collect();
    let (mut pi, mut hi) = (0usize, 0usize);
    let (mut star_idx, mut match_idx) = (None, 0usize);
    while hi < h.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi].eq_ignore_ascii_case(&h[hi])) {
            pi += 1;
            hi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = hi;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            hi = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn canonicalize_host_token(raw_host: &str) -> Option<String> {
    let mut host = raw_host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    if host.contains(':') && !host.contains(['*', '?']) {
        if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
            host = ip.to_string();
        }
    }
    Some(host)
}

fn parse_port_token(raw_port: &str, allow_wildcards: bool) -> Option<String> {
    if raw_port.is_empty() {
        return None;
    }
    if let Ok(port) = raw_port.parse::<u16>() {
        return Some(port.to_string());
    }
    if allow_wildcards
        && raw_port
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '*' || ch == '?')
    {
        return Some(raw_port.to_owned());
    }
    None
}

fn split_host_and_optional_port(
    raw: &str,
    allow_wildcards: bool,
) -> Option<(String, Option<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (bracketed, after) = rest.split_once(']')?;
        let host = canonicalize_host_token(bracketed)?;
        if after.is_empty() {
            return Some((host, None));
        }
        let port_raw = after.strip_prefix(':')?;
        let port = parse_port_token(port_raw, allow_wildcards)?;
        return Some((host, Some(port)));
    }
    if trimmed.contains(']') {
        return None;
    }
    let colon_count = trimmed.bytes().filter(|&b| b == b':').count();
    if colon_count == 0 || colon_count >= 2 {
        let host = canonicalize_host_token(trimmed)?;
        return Some((host, None));
    }
    let (host_part, port_part) = trimmed.split_once(':')?;
    let host = canonicalize_host_token(host_part)?;
    let port = parse_port_token(port_part, allow_wildcards)?;
    Some((host, Some(port)))
}

pub fn matches_host_pattern(pattern: &str, host: &str) -> bool {
    let Some((p_host, p_port)) = split_host_and_optional_port(pattern, true) else {
        return false;
    };
    let Some((h_host, h_port)) = split_host_and_optional_port(host, false) else {
        return false;
    };
    if let Some(expected_port) = p_port {
        let Some(actual_port) = h_port else {
            return false;
        };
        if !wildcard_match_ascii_ci(&expected_port, &actual_port) {
            return false;
        }
    }
    wildcard_match_ascii_ci(&p_host, &h_host)
}

pub fn named_credential_binding(meta: &NamedCredentialMeta) -> String {
    use sha2::{Digest, Sha256};
    let canonical = meta.normalized();
    let bytes = serde_json::to_vec(&(
        &canonical.id,
        &canonical.label,
        &canonical.username,
        &canonical.host_patterns,
        canonical.allow_unencrypted,
    ))
    .unwrap_or_default();
    format!("named-v1:{:x}", Sha256::digest(bytes))
}

impl NamedCredentialMeta {
    pub fn normalized(&self) -> Self {
        let mut patterns = Vec::new();
        for pattern in &self.host_patterns {
            let trimmed = pattern.trim();
            if !trimmed.is_empty() {
                patterns.push(trimmed.to_owned());
            }
        }
        Self {
            id: self.id.trim().to_owned(),
            label: self.label.trim().to_owned(),
            username: self.username.trim().to_owned(),
            host_patterns: patterns,
            allow_unencrypted: self.allow_unencrypted,
        }
    }

    pub fn matches_host(&self, host: &str) -> bool {
        let host = host.trim();
        if host.is_empty() || self.host_patterns.is_empty() {
            return false;
        }
        self.host_patterns
            .iter()
            .any(|pattern| matches_host_pattern(pattern, host))
    }

    pub fn allows_target(&self, host: &str, encrypted_transport: bool) -> bool {
        (encrypted_transport || self.allow_unencrypted) && self.matches_host(host)
    }

    pub fn binding_checksum(&self) -> String {
        named_credential_binding(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedCredentialDeny {
    NotFound,
    Rejected,
    UnencryptedDisallowed,
    HostPatternMismatch,
    IntegrityMismatch,
    VaultLocked,
}

pub trait VaultBridge {
    fn is_unlocked(&self) -> bool;
    fn available(&self) -> bool;
    fn may_have_vault(&self) -> bool;
    fn is_status_loaded(&self) -> bool;
    fn show_unlock_prompt(&mut self);
    fn unlock_epoch(&self) -> u64;
    fn cancellation_epoch(&self) -> u64;
    fn has_key(&self, key: &str) -> bool;
    fn remove_key(&mut self, key: String) -> bool;
    fn request_key(&mut self, key: String) -> bool;
    fn store_other_password(
        &mut self,
        key: String,
        label: String,
        password: Zeroizing<String>,
    ) -> bool;
    fn request_store(
        &mut self,
        key: String,
        label: String,
        credentials: Credentials,
    ) -> Option<Receiver<bool>>;
    fn request_named_credential(
        &mut self,
        id: &str,
        host: &str,
        encrypted_transport: bool,
    ) -> Result<bool, NamedCredentialDeny>;
    fn named_credentials(&self) -> &[NamedCredentialMeta];
    fn reload_named_credentials(&mut self);
    fn is_rejected(&self, id: &str) -> bool;
    fn mark_rejected(&mut self, id: &str);
    fn offer_key_migration(
        &mut self,
        old_key: String,
        new_key: String,
        new_label: String,
        clone_source: bool,
    );
}

pub struct CredentialSaveDraft {
    changed: [bool; 3],
    pending: Option<Receiver<bool>>,
}

impl Default for CredentialSaveDraft {
    fn default() -> Self {
        Self {
            changed: [true; 3],
            pending: None,
        }
    }
}

impl CredentialSaveDraft {
    pub fn changed(&mut self) {
        *self = Self::default();
    }

    pub fn loaded(&mut self) {
        self.changed = [false; 3];
        self.pending = None;
    }

    pub fn field_changed(&mut self, field: CredentialField) {
        self.changed[field as usize] = true;
        self.pending = None;
    }

    pub fn can_save(&self, credentials: &Credentials) -> bool {
        self.pending.is_none()
            && CredentialField::ALL
                .into_iter()
                .any(|field| self.changed[field as usize] && !field.value(credentials).is_empty())
    }

    pub fn can_save_password(&self, password: &str) -> bool {
        self.pending.is_none()
            && self.changed[CredentialField::Password as usize]
            && !password.is_empty()
    }

    pub fn request<V: VaultBridge + ?Sized>(
        &mut self,
        vault: &mut V,
        key: String,
        label: String,
        mut credentials: Credentials,
    ) {
        if self.can_save(&credentials) {
            for field in CredentialField::ALL {
                if !self.changed[field as usize] {
                    field.clear(&mut credentials);
                }
            }
            self.pending = vault.request_store(key, label, credentials);
        }
    }

    pub fn accepted(&mut self) -> bool {
        match self.pending.as_ref().map(Receiver::try_recv) {
            Some(Ok(true)) => {
                self.loaded();
                true
            }
            Some(Ok(false) | Err(mpsc::TryRecvError::Disconnected)) => {
                self.pending = None;
                false
            }
            _ => false,
        }
    }
}
