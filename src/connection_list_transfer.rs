use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashSet},
    io::Write,
    net::IpAddr,
    path::Path,
};

const MAX_DOCUMENT: usize = 16 * 1024 * 1024;
const MAX_PROFILES: usize = 10_000;
const FORMAT: &str = "batat-saved-connections";

fn validate_text_field(value: &str, max_len: usize, field: &str) -> Result<()> {
    ensure!(
        value.len() <= max_len,
        "{field} exceeds maximum length ({max_len})"
    );
    ensure!(
        !value.chars().any(char::is_control),
        "{field} contains control characters"
    );
    Ok(())
}

type Identity = (String, String, String);

pub(crate) trait TransferProfile {
    fn group(&self) -> &str;
    fn identity(&self) -> Identity;
    fn strip_local_credentials(&mut self) {}
    fn strip_host_only_resources(&mut self) {}
    fn normalize_import(&mut self) {}
    fn validate_import(&self) -> Result<()>;
}

fn normalize_host(address: &str) -> String {
    let address = address.trim();
    let ip = address
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(address);
    ip.parse::<IpAddr>()
        .map(|value| value.to_string())
        .unwrap_or_else(|_| address.to_ascii_lowercase())
}

fn identity(name: &str, address: &str, user: &str) -> Identity {
    (name.trim().into(), normalize_host(address), user.trim().into())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ShareMeta {
    protocol: crate::network_shares::Protocol,
    share: String,
    domain: String,
    drive: String,
}

fn share_meta(profile: &crate::network_shares::Profile) -> ShareMeta {
    serde_json::to_value(profile)
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

fn disambiguate_share_names(
    existing: &[crate::network_shares::Profile],
    incoming: &mut [crate::network_shares::Profile],
) {
    let mut used: Vec<(crate::network_shares::Protocol, String, String)> = existing
        .iter()
        .map(|profile| {
            (
                share_meta(profile).protocol,
                profile.group.trim().to_owned(),
                profile.name.trim().to_owned(),
            )
        })
        .collect();
    for profile in incoming {
        let protocol = share_meta(profile).protocol;
        let group = profile.group.trim().to_owned();
        let trimmed_name = profile.name.trim().to_owned();
        let key = (protocol, group.clone(), trimmed_name.clone());
        if used.contains(&key) {
            let unique_name = crate::saved_connections::duplicate_name(
                &trimmed_name,
                used.iter()
                    .filter(|(p, g, _)| *p == protocol && *g == group)
                    .map(|(_, _, n)| n.as_str()),
            );
            profile.name = unique_name.clone();
            used.push((protocol, group, unique_name));
        } else {
            used.push(key);
        }
    }
}

fn disambiguate_s3_names(
    existing: &[crate::s3_browser::Profile],
    incoming: &mut [crate::s3_browser::Profile],
    preserve_vault_bindings: bool,
) {
    let mut used: Vec<(String, String)> = existing
        .iter()
        .map(|profile| (profile.group.trim().to_owned(), profile.name.trim().to_owned()))
        .collect();
    for profile in incoming {
        let group = profile.group.trim().to_owned();
        let trimmed_name = profile.name.trim().to_owned();
        let key = (group.clone(), trimmed_name.clone());
        if used.contains(&key) {
            let unique_name = crate::saved_connections::duplicate_name(
                &trimmed_name,
                used.iter()
                    .filter(|(g, _)| *g == group)
                    .map(|(_, n)| n.as_str()),
            );
            if preserve_vault_bindings && profile.credential_name.is_none() {
                profile.credential_name = Some(trimmed_name);
            }
            profile.name = unique_name.clone();
            used.push((group, unique_name));
        } else {
            used.push(key);
        }
    }
}

macro_rules! profile_identity {
    ($address:ident, $username:ident) => {
        fn group(&self) -> &str {
            &self.group
        }
        fn identity(&self) -> Identity {
            identity(&self.name, &self.$address, &self.$username)
        }
    };
}

impl TransferProfile for crate::session::Session {
    profile_identity!(host, user);

    fn strip_local_credentials(&mut self) {
        crate::session_catalog::sanitize_profile(self);
    }

    fn validate_import(&self) -> Result<()> {
        crate::session_catalog::validate_host_endpoint(&self.host)?;
        crate::session_catalog::validate_user(&self.user)?;
        crate::session_catalog::validate_jump(&self.jump)?;
        crate::session_catalog::validate_key(&self.key)?;
        self.validate_endpoint()?;
        self.validate_file_proxy()?;
        self.validate_command()
    }
}

impl TransferProfile for crate::ftp_ui::Profile {
    profile_identity!(host, user);

    fn strip_local_credentials(&mut self) {
        self.key.clear();
        self.credential_id = None;
    }

    fn validate_import(&self) -> Result<()> {
        validate_text_field(&self.name, 256, "name")?;
        validate_text_field(&self.group, 256, "group")?;
        validate_text_field(&self.host, 512, "host")?;
        validate_text_field(&self.user, 256, "user")?;
        ensure!(
            !self.user.is_empty() && !self.host.is_empty() && self.port != 0,
            "FTP profile requires non-empty user, host, and non-zero port"
        );
        ensure!(
            !self
                .host
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control()),
            "FTP host contains whitespace or control characters"
        );
        crate::ftp::validate_arg(&self.user)?;
        if self.protocol == crate::ftp_ui::Protocol::Sftp {
            self.ssh_profile().validate_endpoint()?;
        }
        Ok(())
    }
}

impl TransferProfile for crate::rdp_transport::Profile {
    profile_identity!(host, username);

    fn strip_local_credentials(&mut self) {
        self.credential_id = None;
        self.smartcard_login = false;
        self.smartcard_fingerprint.clear();
        self.gateway_smartcard_fingerprint = None;
        self.strip_host_only_resources();
    }

    fn strip_host_only_resources(&mut self) {
        self.shared_folder.clear();
        self.shared_folder_read_only = false;
        self.extra_folders.clear();
        self.drive_letters.clear();
        self.printer = false;
        self.printer_queue.clear();
        self.printer_driver.clear();
        self.ports = false;
        self.port_names = None;
        self.all_ports = false;
        self.smartcard = false;
        self.local_monitors.clear();
        self.all_local_monitors = false;
        self.primary_local_monitor = None;
        self.ssh_forward_port = None;
        self.vmconnect = None;
        self.alternate_shell.clear();
        self.work_dir.clear();
        self.remote_app = None;
    }

    fn validate_import(&self) -> Result<()> {
        crate::rdp_transport::Profile::validate_import(self)
    }
}

impl TransferProfile for crate::vnc::Profile {
    profile_identity!(host, username);

    fn strip_local_credentials(&mut self) {
        if let Some(ssh) = &mut self.ssh {
            ssh.strip_local_credentials();
        }
    }

    fn validate_import(&self) -> Result<()> {
        self.validate()
    }
}

impl TransferProfile for crate::network_shares::Profile {
    fn group(&self) -> &str {
        &self.group
    }

    fn identity(&self) -> Identity {
        let meta = share_meta(self);
        let protocol = if meta.protocol == crate::network_shares::Protocol::Smb {
            "smb"
        } else {
            "nfs"
        };
        let host = normalize_host(&self.host);
        let share = if meta.protocol == crate::network_shares::Protocol::Smb {
            meta.share
                .trim()
                .trim_matches(['/', '\\'])
                .replace('\\', "/")
                .to_ascii_lowercase()
        } else {
            meta.share.trim().to_owned()
        };
        let user = self.user.trim();
        let domain = meta.domain.trim();
        let account = if user.is_empty() || domain.is_empty() || user.contains(['\\', '@']) {
            user.to_owned()
        } else {
            format!("{domain}\\{user}")
        };
        (
            self.name.trim().into(),
            format!("{protocol}\0{}\0{host}\0{share}", self.group.trim()),
            account,
        )
    }

    fn validate_import(&self) -> Result<()> {
        let meta = share_meta(self);
        validate_text_field(&self.name, 256, "name")?;
        validate_text_field(&self.group, 256, "group")?;
        validate_text_field(&self.host, 512, "host")?;
        validate_text_field(&self.user, 256, "user")?;
        validate_text_field(&meta.share, 512, "share")?;
        validate_text_field(&meta.domain, 256, "domain")?;
        validate_text_field(&meta.drive, 16, "drive")?;
        self.validate()
    }
}

impl TransferProfile for crate::ports::Profile {
    fn group(&self) -> &str {
        &self.group
    }

    fn identity(&self) -> Identity {
        identity(&self.name, self.transfer_address(), "")
    }

    fn validate_import(&self) -> Result<()> {
        self.validate()
    }
}

impl TransferProfile for crate::s3_browser::Profile {
    fn group(&self) -> &str {
        &self.group
    }

    fn identity(&self) -> Identity {
        let region = self.region.trim().to_ascii_lowercase();
        let endpoint = crate::s3_browser::validate_custom_s3_endpoint(&self.endpoint_url, false)
            .ok()
            .flatten()
            .unwrap_or_else(|| {
                self.endpoint_url
                    .trim()
                    .trim_end_matches('/')
                    .to_ascii_lowercase()
            });
        (
            self.name.trim().into(),
            format!(
                "{}\0{region}\0{}\0{endpoint}",
                self.group.trim(),
                self.bucket.trim()
            ),
            String::new(),
        )
    }

    fn strip_local_credentials(&mut self) {
        self.credential_name = None;
    }

    fn normalize_import(&mut self) {
        self.region = self.region.trim().to_ascii_lowercase();
        if let Ok(Some(endpoint)) =
            crate::s3_browser::validate_custom_s3_endpoint(&self.endpoint_url, false)
        {
            self.endpoint_url = endpoint;
        } else if self.endpoint_url.trim().is_empty() {
            self.endpoint_url.clear();
        }
    }

    fn validate_import(&self) -> Result<()> {
        validate_text_field(&self.name, 256, "name")?;
        ensure!(
            !self.name.trim().is_empty(),
            crate::i18n::text("msg.2bfc1353f0c1b734")
        );
        validate_text_field(&self.group, 256, "group")?;
        validate_text_field(&self.bucket, 512, "bucket")?;
        if let Some(credential_name) = &self.credential_name {
            ensure!(
                !credential_name.trim().is_empty()
                    && credential_name.len() <= 256
                    && !credential_name.chars().any(char::is_control),
                crate::i18n::text("msg.ce7952b0903e73c7")
            );
        }
        let custom_endpoint =
            crate::s3_browser::validate_custom_s3_endpoint(&self.endpoint_url, false)?;
        let region = self.region.trim().to_ascii_lowercase();
        if region.is_empty() {
            ensure!(
                custom_endpoint.is_some(),
                crate::i18n::text("msg.ebae9a0045c1676c")
            );
        } else {
            ensure!(
                region.len() <= 64
                    && region.bytes().all(|ch| {
                        ch.is_ascii_lowercase()
                            || ch.is_ascii_digit()
                            || matches!(ch, b'-' | b'_' | b'.')
                    }),
                crate::i18n::text("msg.e0c856039cb798eb")
            );
        }
        Ok(())
    }
}

macro_rules! profile_lists {
    ($($kind:ident: $ty:ty => $save:path),+ $(,)?) => {
        #[derive(Default, Serialize, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub(crate) struct Profiles {
            $(#[serde(skip_serializing_if = "Vec::is_empty")]
            pub(crate) $kind: Vec<$ty>,)+
        }

        impl Profiles {
            pub(crate) fn groups(&self) -> BTreeSet<String> {
                let mut groups = BTreeSet::new();
                $(groups.extend(self.$kind.iter().map(|profile| profile.group().trim().to_owned()));)+
                groups
            }

            fn retain_groups(&mut self, groups: &BTreeSet<String>, preserve_vault_bindings: bool) {
                $(
                    self.$kind.retain(|profile| groups.contains(profile.group().trim()));
                    if preserve_vault_bindings {
                        self.$kind.iter_mut().for_each(TransferProfile::strip_host_only_resources);
                    } else {
                        self.$kind.iter_mut().for_each(TransferProfile::strip_local_credentials);
                    }
                )+
            }

            fn retain_new(&mut self, existing: &Self, preserve_vault_bindings: bool) -> Result<usize> {
                let mut duplicates = 0;
                $(
                    let mut seen: HashSet<_> =
                        existing.$kind.iter().map(TransferProfile::identity).collect();
                    self.$kind.retain(|profile| {
                        let unique = seen.insert(profile.identity());
                        duplicates += usize::from(!unique);
                        unique
                    });
                    for profile in &mut self.$kind {
                        if preserve_vault_bindings {
                            profile.strip_host_only_resources();
                        } else {
                            profile.strip_local_credentials();
                        }
                        profile.validate_import()?;
                        profile.normalize_import();
                    }
                )+
                disambiguate_share_names(&existing.shares, &mut self.shares);
                disambiguate_s3_names(&existing.s3, &mut self.s3, preserve_vault_bindings);
                Ok(duplicates)
            }

            fn strip_local_credentials(&mut self) {
                $(
                    self.$kind
                        .iter_mut()
                        .for_each(TransferProfile::strip_local_credentials);
                )+
            }

            pub(crate) fn len(&self) -> usize {
                0 $(+ self.$kind.len())+
            }

            fn filter_valid_and_dedup(
                &mut self,
                existing: &Self,
                skipped: &mut Vec<crate::session_importers::SkippedEntry>,
            ) -> usize {
                let mut duplicates = 0usize;
                for profile in &mut self.ssh {
                    crate::session_catalog::sanitize_external_import_profile(profile);
                }
                for profile in &mut self.rdp {
                    profile.strip_host_only_resources();
                }
                for profile in &mut self.s3 {
                    profile.strip_local_credentials();
                }
                $(
                    let mut seen: HashSet<_> =
                        existing.$kind.iter().map(TransferProfile::identity).collect();
                    let mut kept = Vec::with_capacity(self.$kind.len());
                    for mut profile in self.$kind.drain(..) {
                        if let Err(error) = profile.validate_import() {
                            let name = profile.identity().0;
                            skipped.push(crate::session_importers::SkippedEntry {
                                name,
                                reason: format!("{error:#}"),
                            });
                            continue;
                        }
                        if !seen.insert(profile.identity()) {
                            duplicates += 1;
                            continue;
                        }
                        profile.normalize_import();
                        kept.push(profile);
                    }
                    self.$kind = kept;
                )+
                disambiguate_share_names(&existing.shares, &mut self.shares);
                disambiguate_s3_names(&existing.s3, &mut self.s3, false);
                duplicates
            }

            fn validate_all_external(&self) -> Result<()> {
                $(
                    for profile in &self.$kind {
                        profile.validate_import()?;
                    }
                )+
                Ok(())
            }

            fn commit(self, existing: &Self, duplicates: usize) -> ImportOutcome {
                let mut outcome = ImportOutcome {
                    appended: Self::default(),
                    duplicates,
                    saved_all: false,
                    errors: Vec::new(),
                    vault_imported: None,
                };
                $(
                    if !self.$kind.is_empty() {
                        match append(&existing.$kind, &self.$kind, $save) {
                            Ok(()) => outcome.appended.$kind = self.$kind,
                            Err(error) => {
                                outcome
                                    .errors
                                    .push((stringify!($kind).to_owned(), format!("{error:#}")));
                            }
                        }
                    }
                )+
                outcome.saved_all = outcome.errors.is_empty();
                outcome
            }
        }
    };
}

profile_lists! {
    ssh: crate::session::Session => crate::session::save,
    ftp: crate::ftp_ui::Profile => save_ftp,
    rdp: crate::rdp_transport::Profile => save_rdp,
    vnc: crate::vnc::Profile => save_vnc,
    shares: crate::network_shares::Profile => save_shares,
    ports: crate::ports::Profile => save_ports,
    s3: crate::s3_browser::Profile => save_s3,
}

fn append<T: Clone>(
    existing: &[T],
    incoming: &[T],
    save: impl FnOnce(&[T], &[T]) -> Result<()>,
) -> Result<()> {
    let mut updated = existing.to_vec();
    updated.extend_from_slice(incoming);
    save(existing, &updated)
}

fn save_ftp(old: &[crate::ftp_ui::Profile], new: &[crate::ftp_ui::Profile]) -> Result<()> {
    crate::saved_connections::save_with_lock("ftp-profiles.json", "ftp-profiles.lock", old, new)
}

macro_rules! save_profiles {
    ($($save:ident($ty:path, $file:literal)),+ $(,)?) => {
        $(fn $save(old: &[$ty], new: &[$ty]) -> Result<()> {
            crate::saved_connections::save($file, old, new)
        })+
    };
}
save_profiles! {
    save_rdp(crate::rdp_transport::Profile, "rdp-profiles.json"),
    save_vnc(crate::vnc::Profile, "vnc-profiles.json"),
    save_shares(crate::network_shares::Profile, "network-shares.json"),
    save_ports(crate::ports::Profile, "terminal-profiles.json"),
    save_s3(crate::s3_browser::Profile, "s3-profiles.json"),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format: String,
    version: u32,
    profiles: Profiles,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vault_envelope_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    named_credentials_meta: Vec<crate::vault::NamedCredentialMeta>,
}

pub(super) struct ImportOutcome {
    pub(super) appended: Profiles,
    pub(super) duplicates: usize,
    pub(super) saved_all: bool,
    pub(super) errors: Vec<(String, String)>,
    pub(super) vault_imported: Option<bool>,
}

pub(crate) struct ExternalImportPreview {
    pub(crate) format: crate::session_importers::ImportFormat,
    pub(crate) profiles: Profiles,
    pub(crate) counts: crate::session_importers::ProtocolCounts,
    pub(crate) duplicates: usize,
    pub(crate) skipped: Vec<crate::session_importers::SkippedEntry>,
    pub(crate) unsupported_fields: Vec<String>,
    pub(crate) warnings: Vec<String>,
}

pub(crate) fn preview_external(
    format: crate::session_importers::ImportFormat,
    path: &Path,
    root_group_prefix: &str,
    existing: &Profiles,
) -> Result<ExternalImportPreview> {
    let mut report = crate::session_importers::import_path(format, path)?;
    report.apply_root_group_prefix(root_group_prefix);
    let duplicates = report
        .profiles
        .filter_valid_and_dedup(existing, &mut report.skipped);
    report.recount();
    Ok(ExternalImportPreview {
        format: report.format,
        profiles: report.profiles,
        counts: report.counts,
        duplicates,
        skipped: report.skipped,
        unsupported_fields: report.unsupported_fields.into_iter().collect(),
        warnings: report.warnings,
    })
}

pub(crate) fn commit_external(
    mut profiles: Profiles,
    existing: &Profiles,
) -> Result<ImportOutcome> {
    let mut skipped_during_commit = Vec::new();
    let duplicates = profiles.filter_valid_and_dedup(existing, &mut skipped_during_commit);
    ensure!(
        profiles.len() <= MAX_PROFILES && existing.len().saturating_add(profiles.len()) <= MAX_PROFILES,
        "connection list exceeds maximum profile count ({MAX_PROFILES})"
    );
    profiles.validate_all_external()?;
    Ok(profiles.commit(existing, duplicates))
}



pub(super) fn export_with_vault(
    path: &Path,
    mut profiles: Profiles,
    groups: &BTreeSet<String>,
    include_vault: bool,
) -> Result<()> {
    ensure!(
        crate::enterprise_policy::current().allow_connection_export,
        crate::i18n::text("msg.69c467057d1cf17c")
    );
    let (vault_envelope_b64, named_credentials_meta) = if include_vault {
        use base64::Engine;
        let (vault_bytes, named_meta) = crate::vault::export_encrypted_vault_with_named_meta()?;
        match vault_bytes {
            Some(bytes) => (
                Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
                named_meta,
            ),
            None => (None, Vec::new()),
        }
    } else {
        (None, Vec::new())
    };
    let preserve_bindings = vault_envelope_b64.is_some();
    profiles.retain_groups(groups, preserve_bindings);
    ensure!(profiles.len() != 0, "no profiles selected for export");
    let bytes = serde_json::to_vec_pretty(&Document {
        format: FORMAT.into(),
        version: 1,
        profiles,
        vault_envelope_b64,
        named_credentials_meta,
    })?;
    ensure!(
        bytes.len() <= MAX_DOCUMENT,
        "export document exceeds maximum size ({MAX_DOCUMENT} bytes)"
    );
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;
    Ok(())
}

pub(super) fn import(path: &Path, existing: &Profiles) -> Result<ImportOutcome> {
    let raw = crate::storage::read_profile_bytes(path)?.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            crate::i18n::text("msg.78095640b961cb63"),
        )
    })?;
    let bytes = zeroize::Zeroizing::new(raw);
    ensure!(
        bytes.len() <= MAX_DOCUMENT,
        "import document exceeds maximum size ({MAX_DOCUMENT} bytes)"
    );
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    let mut document: Document = serde_json::from_slice(slice)?;
    ensure!(
        document.format == FORMAT,
        "unsupported connection list format: {}",
        document.format
    );
    ensure!(
        document.version == 1,
        "unsupported connection list version: {}",
        document.version
    );
    ensure!(
        document.profiles.len() != 0,
        "connection list contains no profiles"
    );
    ensure!(
        document.profiles.len() <= MAX_PROFILES,
        "connection list exceeds maximum profile count ({MAX_PROFILES})"
    );
    let envelope_bytes = match document.vault_envelope_b64.as_deref() {
        Some(encoded) => {
            use base64::Engine;
            Some(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded.trim())
                    .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.3a7f3a151a83b58c")))?,
            )
        }
        None => None,
    };
    ensure!(
        envelope_bytes.is_some() || document.named_credentials_meta.is_empty(),
        crate::i18n::text("msg.3a7f3a151a83b58c")
    );
    if envelope_bytes.is_some() {
        let _ = crate::vault::validate_restored_named_credentials_meta(
            &document.named_credentials_meta,
        )?;
    }
    let duplicates = document
        .profiles
        .retain_new(existing, envelope_bytes.is_some())?;
    let vault_imported = match envelope_bytes {
        Some(bytes) => Some(crate::vault::import_encrypted_vault_with_named_meta(
            &bytes,
            &document.named_credentials_meta,
        )?),
        None => None,
    };
    if vault_imported == Some(false) {
        document.profiles.strip_local_credentials();
    }
    let mut outcome = document.profiles.commit(existing, duplicates);
    outcome.vault_imported = vault_imported;
    Ok(outcome)
}


