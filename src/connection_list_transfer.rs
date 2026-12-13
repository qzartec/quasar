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

trait TransferProfile {
    fn group(&self) -> &str;
    fn identity(&self) -> Identity;
    fn strip_local_credentials(&mut self) {}
    fn strip_host_only_resources(&mut self) {}
    fn validate_import(&self) -> Result<()>;
}

fn identity(name: &str, address: &str, user: &str) -> Identity {
    let address = address.trim();
    let ip = address
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(address);
    let address = ip
        .parse::<IpAddr>()
        .map(|value| value.to_string())
        .unwrap_or_else(|_| address.to_ascii_lowercase());
    (name.trim().into(), address, user.trim().into())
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
        self.validate()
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
    profile_identity!(host, user);

    fn validate_import(&self) -> Result<()> {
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
        identity(&self.name, &format!("{}/{}", self.region, self.bucket), "")
    }

    fn strip_local_credentials(&mut self) {
        self.credential_name = None;
    }

    fn validate_import(&self) -> Result<()> {
        validate_text_field(&self.name, 256, "name")?;
        validate_text_field(&self.group, 256, "group")?;
        validate_text_field(&self.bucket, 512, "bucket")?;
        ensure!(!self.region.is_empty(), "S3 region must not be empty");
        ensure!(
            self.region.len() <= 64
                && self
                    .region
                    .bytes()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-'),
            "S3 region contains invalid characters"
        );
        Ok(())
    }
}

macro_rules! profile_lists {
    ($($kind:ident: $ty:ty => $save:path),+ $(,)?) => {
        #[derive(Default, Serialize, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub(super) struct Profiles {
            $(#[serde(skip_serializing_if = "Vec::is_empty")]
            pub(super) $kind: Vec<$ty>,)+
        }

        impl Profiles {
            pub(super) fn groups(&self) -> BTreeSet<String> {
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
                    }
                )+
                Ok(duplicates)
            }

            fn strip_local_credentials(&mut self) {
                $(
                    self.$kind
                        .iter_mut()
                        .for_each(TransferProfile::strip_local_credentials);
                )+
            }

            pub(super) fn len(&self) -> usize {
                0 $(+ self.$kind.len())+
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
}

pub(super) struct ImportOutcome {
    pub(super) appended: Profiles,
    pub(super) duplicates: usize,
    pub(super) saved_all: bool,
    pub(super) errors: Vec<(String, String)>,
    pub(super) vault_imported: Option<bool>,
}



pub(super) fn export_with_vault(
    path: &Path,
    mut profiles: Profiles,
    groups: &BTreeSet<String>,
    include_vault: bool,
) -> Result<()> {
    let vault_envelope_b64 = if include_vault {
        use base64::Engine;
        crate::vault::export_encrypted_vault_bytes()?
            .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))
    } else {
        None
    };
    let preserve_bindings = vault_envelope_b64.is_some();
    profiles.retain_groups(groups, preserve_bindings);
    ensure!(profiles.len() != 0, "no profiles selected for export");
    let bytes = serde_json::to_vec_pretty(&Document {
        format: FORMAT.into(),
        version: 1,
        profiles,
        vault_envelope_b64,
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
                    .map_err(|_| anyhow::anyhow!("invalid encrypted vault backup encoding"))?,
            )
        }
        None => None,
    };
    let duplicates = document
        .profiles
        .retain_new(existing, envelope_bytes.is_some())?;
    let vault_imported = match envelope_bytes {
        Some(bytes) => Some(crate::vault::import_encrypted_vault_bytes(&bytes)?),
        None => None,
    };
    if vault_imported == Some(false) {
        document.profiles.strip_local_credentials();
    }
    let mut outcome = document.profiles.commit(existing, duplicates);
    outcome.vault_imported = vault_imported;
    Ok(outcome)
}


