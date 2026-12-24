//! Shared domain types for QUASAR's 6-protocol Troy Disk Auditor backends,
//! cross-protocol transfer engine, and saved-connection destination picker.

#![allow(dead_code)]

use std::io::Read;
use std::path::{Path, PathBuf};

use troy_platform::StorageWriteStream;
use troy_ui::{HostSourceInfo, SavedDestinationProfile};
use zeroize::Zeroizing;

/// Non-seeking readable stream handle returned by protocol storage adapters.
pub type RemoteReadHandle = Box<dyn Read + Send>;

/// Non-seeking writable stream handle with explicit commit/abort semantics.
pub type RemoteWriteHandle = Box<dyn StorageWriteStream>;

/// Storage/transport protocol audited or targeted by Troy inside QUASAR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuditProtocol {
    Local,
    Ssh,
    Sftp,
    Ftp,
    S3,
    Smb,
}

impl AuditProtocol {
    /// Short protocol tag used in badges, task scopes, and profile selectors.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Local => "LOCAL",
            Self::Ssh => "SSH",
            Self::Sftp => "SFTP",
            Self::Ftp => "FTP",
            Self::S3 => "S3",
            Self::Smb => "SMB",
        }
    }

    /// Human-readable protocol name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::Ssh => "SSH",
            Self::Sftp => "SFTP",
            Self::Ftp => "FTP/FTPS",
            Self::S3 => "S3",
            Self::Smb => "SMB",
        }
    }

    /// Returns `true` when deletions on this protocol are always permanent (no OS trash).
    #[must_use]
    pub const fn permanent_delete_only(self) -> bool {
        !matches!(self, Self::Local)
    }

    /// Returns `true` for remote protocols whose paths are POSIX/slash-delimited (`/`),
    /// never Windows backslash-delimited (`\`).
    #[must_use]
    pub const fn is_posix_remote(self) -> bool {
        matches!(self, Self::Ssh | Self::Sftp | Self::Ftp | Self::S3)
    }
}

/// Normalizes `path` for display/transport: remote POSIX protocols (`SSH`, `SFTP`, `FTP`, `S3`)
/// always use forward slashes `/` (never Windows `\`), while `Local` and `SMB` keep native
/// platform separators.
#[must_use]
pub fn normalize_display_path(protocol: AuditProtocol, path: &Path) -> PathBuf {
    if protocol.is_posix_remote() {
        PathBuf::from(path.to_string_lossy().replace('\\', "/"))
    } else {
        path.to_path_buf()
    }
}

/// Ephemeral authentication material passed into a Troy audit or remote backup operation.
///
/// All secrets are wrapped in [`Zeroizing`] and are never persisted without explicit user consent.
#[derive(Clone, Default)]
pub enum AuditAuthInput {
    #[default]
    None,
    Password(Zeroizing<String>),
    Passphrase(Zeroizing<String>),
    SshSecrets {
        password: Option<Zeroizing<String>>,
        passphrase: Option<Zeroizing<String>>,
    },
    Credentials {
        username: String,
        password: Zeroizing<String>,
        domain: Option<String>,
    },
    S3Keys {
        access_key_id: String,
        secret_access_key: Zeroizing<String>,
        session_token: Option<Zeroizing<String>>,
    },
}

impl std::fmt::Debug for AuditAuthInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("AuditAuthInput::None"),
            Self::Password(_) => f.write_str("AuditAuthInput::Password([REDACTED])"),
            Self::Passphrase(_) => f.write_str("AuditAuthInput::Passphrase([REDACTED])"),
            Self::SshSecrets {
                password,
                passphrase,
            } => f
                .debug_struct("AuditAuthInput::SshSecrets")
                .field("has_password", &password.is_some())
                .field("has_passphrase", &passphrase.is_some())
                .finish(),
            Self::Credentials {
                username, domain, ..
            } => f
                .debug_struct("AuditAuthInput::Credentials")
                .field("username", username)
                .field("domain", domain)
                .field("password", &"[REDACTED]")
                .finish(),
            Self::S3Keys {
                access_key_id,
                session_token,
                ..
            } => f
                .debug_struct("AuditAuthInput::S3Keys")
                .field("access_key_id", access_key_id)
                .field("secret_access_key", &"[REDACTED]")
                .field("has_session_token", &session_token.is_some())
                .finish(),
        }
    }
}

/// Feature/capability flags exposed by a protocol backend for UI badges and op routing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditCapabilities {
    pub supports_allocated_blocks: bool,
    pub supports_hardlink_dedup: bool,
    pub supports_owner_stream: bool,
    pub supports_free_space: bool,
    pub supports_server_side_copy: bool,
    pub supports_server_side_move: bool,
    pub supports_trash: bool,
    pub logical_size_only: bool,
    pub protocol_mode_badge: String,
}

/// Identifies a concrete QUASAR local or remote storage endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuasarEndpoint {
    Local {
        root_path: PathBuf,
    },
    Ssh {
        profile_name: String,
        host: String,
        port: u16,
        username: String,
        root_path: String,
        key_path: Option<PathBuf>,
        allow_exec: bool,
    },
    Sftp {
        profile_name: String,
        host: String,
        port: u16,
        username: String,
        root_path: String,
        key_path: Option<PathBuf>,
    },
    Ftp {
        profile_name: String,
        host: String,
        port: u16,
        username: String,
        security: crate::ftp::Security,
        root_path: String,
    },
    S3 {
        profile_name: String,
        endpoint_url: Option<String>,
        region: String,
        bucket: String,
        prefix: String,
        force_path_style: bool,
    },
    Smb {
        profile_name: String,
        /// Canonical UNC share root (`\\server\share`) or Linux mount root.
        share_root: PathBuf,
        /// Current audited folder path inside the share/mount.
        mount_path: PathBuf,
        host: String,
        share: String,
        domain: Option<String>,
        username: Option<String>,
        /// `true` when backed by an already-authorized QUASAR network-share lease.
        is_active_lease: bool,
    },
}

impl QuasarEndpoint {
    /// Returns the [`AuditProtocol`] for this endpoint.
    #[must_use]
    pub const fn protocol(&self) -> AuditProtocol {
        match self {
            Self::Local { .. } => AuditProtocol::Local,
            Self::Ssh { .. } => AuditProtocol::Ssh,
            Self::Sftp { .. } => AuditProtocol::Sftp,
            Self::Ftp { .. } => AuditProtocol::Ftp,
            Self::S3 { .. } => AuditProtocol::S3,
            Self::Smb { .. } => AuditProtocol::Smb,
        }
    }

    /// Stable per-connection key used to remember backup destination preferences across
    /// sessions without including ephemeral subfolder paths or secrets.
    #[must_use]
    pub fn connection_memory_key(&self) -> String {
        match self {
            Self::Local { .. } => "local".to_string(),
            Self::Ssh {
                profile_name,
                host,
                port,
                username,
                ..
            } => format!(
                "ssh:{}:{}:{}:{}",
                profile_name.trim(),
                username.trim(),
                host.trim().to_ascii_lowercase(),
                port
            ),
            Self::Sftp {
                profile_name,
                host,
                port,
                username,
                ..
            } => format!(
                "sftp:{}:{}:{}:{}",
                profile_name.trim(),
                username.trim(),
                host.trim().to_ascii_lowercase(),
                port
            ),
            Self::Ftp {
                profile_name,
                host,
                port,
                username,
                ..
            } => format!(
                "ftp:{}:{}:{}:{}",
                profile_name.trim(),
                username.trim(),
                host.trim().to_ascii_lowercase(),
                port
            ),
            Self::S3 {
                profile_name,
                endpoint_url,
                region,
                bucket,
                ..
            } => format!(
                "s3:{}:{}:{}:{}",
                profile_name.trim(),
                endpoint_url.as_deref().unwrap_or("").trim().to_ascii_lowercase(),
                region.trim().to_ascii_lowercase(),
                bucket.trim()
            ),
            Self::Smb {
                profile_name,
                host,
                share,
                ..
            } => format!(
                "smb:{}:{}:{}",
                profile_name.trim(),
                host.trim().to_ascii_lowercase(),
                share.trim().to_ascii_lowercase()
            ),
        }
    }

    /// Unmasked human-readable endpoint label (do NOT show when Streamer Mode is active).
    #[must_use]
    pub fn display_label(&self) -> String {
        match self {
            Self::Local { root_path } => root_path.display().to_string(),
            Self::Ssh {
                host, root_path, ..
            }
            | Self::Sftp {
                host, root_path, ..
            }
            | Self::Ftp {
                host, root_path, ..
            } => {
                let p = root_path.replace('\\', "/");
                format!("{host}:{p}")
            }
            Self::S3 { bucket, prefix, .. } => {
                let cleaned = prefix.replace('\\', "/");
                let p = cleaned.trim_start_matches('/');
                if p.is_empty() {
                    format!("s3://{bucket}")
                } else {
                    format!("s3://{bucket}/{p}")
                }
            }
            Self::Smb { mount_path, .. } => mount_path.display().to_string(),
        }
    }

    /// Safe label for Streamer Mode that never exposes hostnames, IPs, bucket names, or paths.
    #[must_use]
    pub fn masked_label(&self) -> String {
        format!("{} · [hidden]", self.protocol().badge())
    }

    /// Returns `true` when both endpoints refer to the exact same server/share/bucket so
    /// native server-side copy/move fast paths can be used safely.
    #[must_use]
    pub fn same_endpoint(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local { .. }, Self::Local { .. }) => true,
            (
                Self::Ssh {
                    host: h1,
                    port: p1,
                    username: u1,
                    ..
                },
                Self::Ssh {
                    host: h2,
                    port: p2,
                    username: u2,
                    ..
                },
            )
            | (
                Self::Sftp {
                    host: h1,
                    port: p1,
                    username: u1,
                    ..
                },
                Self::Sftp {
                    host: h2,
                    port: p2,
                    username: u2,
                    ..
                },
            ) => h1.eq_ignore_ascii_case(h2) && p1 == p2 && u1 == u2,
            (
                Self::Ftp {
                    host: h1,
                    port: p1,
                    username: u1,
                    security: s1,
                    ..
                },
                Self::Ftp {
                    host: h2,
                    port: p2,
                    username: u2,
                    security: s2,
                    ..
                },
            ) => h1.eq_ignore_ascii_case(h2) && p1 == p2 && u1 == u2 && s1 == s2,
            (
                Self::S3 {
                    endpoint_url: e1,
                    region: r1,
                    bucket: b1,
                    ..
                },
                Self::S3 {
                    endpoint_url: e2,
                    region: r2,
                    bucket: b2,
                    ..
                },
            ) => e1 == e2 && r1 == r2 && b1 == b2,
            (
                Self::Smb {
                    share_root: r1, ..
                },
                Self::Smb {
                    share_root: r2, ..
                },
            ) => paths_eq_case_aware(r1, r2),
            _ => false,
        }
    }

    /// Returns `true` if a parent directory exists above the current audited path.
    #[must_use]
    pub fn can_navigate_parent(&self) -> bool {
        match self {
            Self::Local { root_path } => root_path.parent().is_some(),
            Self::Ssh { root_path, .. }
            | Self::Sftp { root_path, .. }
            | Self::Ftp { root_path, .. } => {
                let t = root_path.trim_end_matches('/');
                !t.is_empty() && t != "/"
            }
            Self::S3 { prefix, .. } => !prefix.trim_matches('/').is_empty(),
            Self::Smb {
                share_root,
                mount_path,
                ..
            } => !paths_eq_case_aware(share_root, mount_path) && mount_path.parent().is_some(),
        }
    }

    /// Returns `true` if jumping to the root (`/`, volume root, bucket root, share root)
    /// moves to a different location than the current root.
    #[must_use]
    pub fn can_navigate_root(&self) -> bool {
        self.can_navigate_parent()
    }

    /// Converts this endpoint into [`troy_ui::HostSourceInfo`] for the embedded toolbar badge.
    #[must_use]
    pub fn to_host_source_info(&self) -> HostSourceInfo {
        HostSourceInfo {
            protocol: self.protocol().badge().to_string(),
            display_label: self.display_label(),
            masked_label: Some(self.masked_label()),
            can_navigate_parent: self.can_navigate_parent(),
            can_navigate_root: self.can_navigate_root(),
        }
    }

    /// Default protocol capability descriptor.
    #[must_use]
    pub fn default_capabilities(&self) -> AuditCapabilities {
        match self {
            Self::Local { .. } => AuditCapabilities {
                supports_allocated_blocks: true,
                supports_hardlink_dedup: true,
                supports_owner_stream: true,
                supports_free_space: true,
                supports_server_side_copy: false,
                supports_server_side_move: true,
                supports_trash: true,
                logical_size_only: false,
                protocol_mode_badge: "Local".to_string(),
            },
            Self::Ssh { allow_exec, .. } => AuditCapabilities {
                supports_allocated_blocks: *allow_exec,
                supports_hardlink_dedup: *allow_exec,
                supports_owner_stream: *allow_exec,
                supports_free_space: true,
                supports_server_side_copy: *allow_exec,
                supports_server_side_move: true,
                supports_trash: false,
                logical_size_only: !*allow_exec,
                protocol_mode_badge: if *allow_exec {
                    "SSH-exec".to_string()
                } else {
                    "SFTP".to_string()
                },
            },
            Self::Sftp { .. } => AuditCapabilities {
                supports_allocated_blocks: false,
                supports_hardlink_dedup: false,
                supports_owner_stream: true,
                supports_free_space: true,
                supports_server_side_copy: false,
                supports_server_side_move: true,
                supports_trash: false,
                logical_size_only: true,
                protocol_mode_badge: "SFTP".to_string(),
            },
            Self::Ftp { .. } => AuditCapabilities {
                supports_allocated_blocks: false,
                supports_hardlink_dedup: false,
                supports_owner_stream: false,
                supports_free_space: false,
                supports_server_side_copy: false,
                supports_server_side_move: true,
                supports_trash: false,
                logical_size_only: true,
                protocol_mode_badge: "FTP-MLSD".to_string(),
            },
            Self::S3 { .. } => AuditCapabilities {
                supports_allocated_blocks: false,
                supports_hardlink_dedup: false,
                supports_owner_stream: false,
                supports_free_space: false,
                supports_server_side_copy: true,
                supports_server_side_move: true,
                supports_trash: false,
                logical_size_only: true,
                protocol_mode_badge: "S3-parallel".to_string(),
            },
            Self::Smb { .. } => AuditCapabilities {
                supports_allocated_blocks: true,
                supports_hardlink_dedup: false,
                supports_owner_stream: false,
                supports_free_space: true,
                supports_server_side_copy: true,
                supports_server_side_move: true,
                supports_trash: false,
                logical_size_only: false,
                protocol_mode_badge: "SMB".to_string(),
            },
        }
    }
}

/// Complete launch specification for opening/switching Troy Disk Auditor to a target.
#[derive(Debug, Clone)]
pub struct AuditTarget {
    pub endpoint: QuasarEndpoint,
    pub(crate) live_ssh: Option<crate::sftp::live_scan::Client>,
    pub target_path: String,
    pub auth: AuditAuthInput,
    pub streamer_mode: bool,
    pub source_scope: String,
}

impl AuditTarget {
    /// Creates an [`AuditTarget`] for `endpoint` with default scope label.
    #[must_use]
    pub fn new(endpoint: QuasarEndpoint, target_path: impl Into<String>, streamer_mode: bool) -> Self {
        let source_scope = if streamer_mode {
            endpoint.masked_label()
        } else {
            format!("{} {}", endpoint.protocol().badge(), endpoint.display_label())
        };
        Self {
            endpoint,
            live_ssh: None,
            target_path: target_path.into(),
            auth: AuditAuthInput::None,
            streamer_mode,
            source_scope,
        }
    }
}

/// Resolved remote destination chosen from QUASAR's saved connections for Backup/Move.
#[derive(Debug, Clone)]
pub struct RemoteDestination {
    pub endpoint: QuasarEndpoint,
    pub remote_path: String,
    pub auth: AuditAuthInput,
    pub profile_id: Option<String>,
    pub profile_name: String,
}

/// Saved QUASAR connection entry exposed to `QuasarDestinationPicker`.
#[derive(Debug, Clone)]
pub struct EndpointCatalogEntry {
    pub id: String,
    pub name: String,
    pub protocol: AuditProtocol,
    pub endpoint: QuasarEndpoint,
    pub default_path: String,
    pub has_active_session: bool,
    pub has_vault_secret: bool,
    pub requires_password_prompt: bool,
    pub blocked_by_policy: Option<String>,
}

impl EndpointCatalogEntry {
    /// Converts this catalog entry to [`troy_ui::SavedDestinationProfile`].
    #[must_use]
    pub fn to_saved_destination_profile(&self) -> SavedDestinationProfile {
        SavedDestinationProfile {
            id: self.id.clone(),
            name: self.name.clone(),
            protocol: self.protocol.badge().to_string(),
            default_path: self.default_path.clone(),
            requires_password_prompt: self.requires_password_prompt
                && !self.has_active_session
                && !self.has_vault_secret,
            blocked_by_policy: self.blocked_by_policy.clone(),
        }
    }
}

/// Request emitted when the user triggers "Reveal" inside embedded Troy so QUASAR can
/// navigate the matching File Manager, SSH Explorer, or S3 Browser panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevealRequest {
    pub protocol: AuditProtocol,
    pub endpoint: QuasarEndpoint,
    pub path: PathBuf,
    pub remote_path: String,
}

pub(crate) fn paths_eq_case_aware(a: &Path, b: &Path) -> bool {
    let sa = a.to_string_lossy().replace('/', "\\");
    let sb = b.to_string_lossy().replace('/', "\\");
    let ta = sa.trim_end_matches('\\');
    let tb = sb.trim_end_matches('\\');
    #[cfg(windows)]
    {
        ta.eq_ignore_ascii_case(tb)
    }
    #[cfg(not(windows))]
    {
        ta == tb
    }
}
