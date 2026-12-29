use std::sync::Arc;

use troy_model::{RichError, ThemePalette};

use crate::strings::{DefaultEnglishStrings, TroyStrings};

#[must_use]
pub fn rich_error_message(err: &RichError) -> String {
    let detail = err.technical_detail.trim();
    if detail.is_empty() {
        err.summary_i18n_key.clone()
    } else {
        detail.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HostSourceInfo {
    pub protocol: String,
    pub display_label: String,
    pub masked_label: Option<String>,
    pub can_navigate_parent: bool,
    pub can_navigate_root: bool,
}

impl HostSourceInfo {
    #[must_use]
    pub fn is_remote(&self) -> bool {
        let p = self.protocol.trim();
        !p.is_empty() && !p.eq_ignore_ascii_case("LOCAL")
    }

    #[must_use]
    pub fn effective_label(&self, streamer_mode: bool, hidden_token: &str) -> String {
        if streamer_mode {
            if let Some(ref masked) = self.masked_label {
                return masked.clone();
            }
            if self.protocol.is_empty() {
                return hidden_token.to_string();
            }
            return format!("{} · {hidden_token}", self.protocol);
        }
        if self.protocol.is_empty() {
            self.display_label.clone()
        } else if self.display_label.is_empty() {
            self.protocol.clone()
        } else {
            format!("{} · {}", self.protocol, self.display_label)
        }
    }
}

#[must_use]
pub fn mask_path_for_streamer(raw: &str, hidden_token: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    let raw = raw.trim();
    let (body, min_segments) = split_mask_authority(raw);
    let segments: Vec<&str> = body
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() <= min_segments {
        return hidden_token.to_string();
    }
    match segments.last() {
        Some(leaf) => format!("{hidden_token}/{leaf}"),
        None => hidden_token.to_string(),
    }
}

fn split_mask_authority(raw: &str) -> (&str, usize) {
    if let Some((scheme, rest)) = raw.split_once("://") {
        if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
            return (rest, 1);
        }
    }
    let lower = raw.to_ascii_lowercase();
    for prefix in [r"\\?\unc\", r"//?/unc/", r"\\.\unc\"] {
        if lower.starts_with(prefix) {
            return (&raw[prefix.len()..], 2);
        }
    }
    for prefix in [r"\\?\", r"//?/", r"\\.\"] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            return (rest, 1);
        }
    }
    if let Some(rest) = raw.strip_prefix(r"\\").or_else(|| raw.strip_prefix("//")) {
        return (rest, 2);
    }
    (raw, 1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedDestinationProfile {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub default_path: String,
    pub requires_password_prompt: bool,
    pub blocked_by_policy: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDirEntry {
    pub name: String,
    pub full_path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteBrowseOutcome {
    Loading,
    Entries(Vec<RemoteDirEntry>),
    AuthRequired(String),
    OAuthPending(String),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDestinationSelection {
    pub profile_id: String,
    pub profile_name: String,
    pub protocol: String,
    pub remote_path: String,
    pub inline_secret: Option<String>,
}

pub trait DestinationPickerProvider: Send + Sync {
    fn list_profiles(&self) -> Vec<SavedDestinationProfile>;

    fn browse_subfolders(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> RemoteBrowseOutcome;

    fn probe_free_space(
        &self,
        profile_id: &str,
        path: &str,
        inline_secret: Option<&str>,
    ) -> Result<Option<u64>, String>;

    fn reopen_oauth_browser(&self, _profile_id: &str) {}
}

pub struct TroyUiHostConfig {
    pub embedded_mode: bool,
    pub streamer_mode: bool,
    pub source_info: Option<HostSourceInfo>,
    pub strings: Arc<dyn TroyStrings>,
    pub theme_override: Option<ThemePalette>,
    pub destination_picker: Option<Arc<dyn DestinationPickerProvider>>,
}

impl Default for TroyUiHostConfig {
    fn default() -> Self {
        Self {
            embedded_mode: false,
            streamer_mode: false,
            source_info: None,
            strings: Arc::new(DefaultEnglishStrings),
            theme_override: None,
            destination_picker: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_source_info_and_streamer_mode_masking() {
        let src = HostSourceInfo {
            protocol: "SSH".to_string(),
            display_label: "prod-db-01.internal:/var/lib/postgres".to_string(),
            masked_label: None,
            can_navigate_parent: true,
            can_navigate_root: true,
        };
        assert_eq!(
            src.effective_label(false, "[hidden]"),
            "SSH · prod-db-01.internal:/var/lib/postgres"
        );
        assert!(src.is_remote());
        assert_eq!(src.effective_label(true, "[hidden]"), "SSH · [hidden]");

        let custom_masked = HostSourceInfo {
            protocol: "S3".to_string(),
            display_label: "s3://corp-secrets".to_string(),
            masked_label: Some("S3 · bucket-***".to_string()),
            can_navigate_parent: false,
            can_navigate_root: true,
        };
        assert_eq!(
            custom_masked.effective_label(true, "[hidden]"),
            "S3 · bucket-***"
        );

        let no_proto = HostSourceInfo {
            protocol: String::new(),
            display_label: "D:\\Work".to_string(),
            ..HostSourceInfo::default()
        };
        assert_eq!(no_proto.effective_label(false, "[hidden]"), "D:\\Work");
        assert_eq!(no_proto.effective_label(true, "[hidden]"), "[hidden]");

        let proto_only = HostSourceInfo {
            protocol: "LOCAL".to_string(),
            display_label: String::new(),
            ..HostSourceInfo::default()
        };
        assert_eq!(proto_only.effective_label(false, "[hidden]"), "LOCAL");
        assert!(!proto_only.is_remote());
        assert!(!no_proto.is_remote());

        assert_eq!(mask_path_for_streamer("", "[hidden]"), "");
        assert_eq!(mask_path_for_streamer("secret.host", "[hidden]"), "[hidden]");
        assert_eq!(
            mask_path_for_streamer("/var/log/nginx", "[hidden]"),
            "[hidden]/nginx"
        );
        assert_eq!(
            mask_path_for_streamer(r"\\nas.corp\finance\q4", "[hidden]"),
            "[hidden]/q4"
        );
        assert_eq!(
            mask_path_for_streamer(r"\\nas.corp\finance", "[hidden]"),
            "[hidden]"
        );
        assert_eq!(
            mask_path_for_streamer("s3://corp-secret-bucket", "[hidden]"),
            "[hidden]"
        );
        assert_eq!(
            mask_path_for_streamer("s3://corp-secret-bucket/archive.zip", "[hidden]"),
            "[hidden]/archive.zip"
        );
        assert_eq!(
            mask_path_for_streamer("sftp://alice@db.internal", "[hidden]"),
            "[hidden]"
        );
        assert_eq!(
            mask_path_for_streamer("sftp://alice@db.internal/var/backups/db.sql", "[hidden]"),
            "[hidden]/db.sql"
        );
        assert_eq!(
            mask_path_for_streamer(r"\\?\UNC\nas.corp\finance", "[hidden]"),
            "[hidden]"
        );
        assert_eq!(
            mask_path_for_streamer(r"\\?\UNC\nas.corp\finance\report.pdf", "[hidden]"),
            "[hidden]/report.pdf"
        );
        assert_eq!(
            mask_path_for_streamer(r"\\?\C:\Users\alice\secret.txt", "[hidden]"),
            "[hidden]/secret.txt"
        );
        assert_eq!(
            mask_path_for_streamer("//server/share", "[hidden]"),
            "[hidden]"
        );
        assert_eq!(
            mask_path_for_streamer("//?/C:/", "[hidden]"),
            "[hidden]"
        );

        let rich_with_detail = RichError::new(
            troy_model::RichErrorCode::UnclassifiedIo,
            troy_model::ErrorSubsystem::BackupCopy,
            troy_model::OperationStage::WriteStagingStream,
            troy_model::FailureSide::Destination,
            "err.summary",
            "err.remediation",
        )
        .with_technical_detail("disk full");
        assert_eq!(rich_error_message(&rich_with_detail), "disk full");

        let rich_no_detail = RichError::new(
            troy_model::RichErrorCode::UnclassifiedIo,
            troy_model::ErrorSubsystem::BackupCopy,
            troy_model::OperationStage::WriteStagingStream,
            troy_model::FailureSide::Destination,
            "err.summary",
            "err.remediation",
        );
        assert_eq!(rich_error_message(&rich_no_detail), "err.summary");
    }

    #[test]
    fn host_config_default_matches_standalone_mode() {
        let cfg = TroyUiHostConfig::default();
        assert!(!cfg.embedded_mode);
        assert!(!cfg.streamer_mode);
        assert!(cfg.source_info.is_none());
        assert!(cfg.theme_override.is_none());
        assert!(cfg.destination_picker.is_none());
        assert_eq!(cfg.strings.app_title(), "Troy Disk Auditor");
    }
}
