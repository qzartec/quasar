//! Typed IPC contracts exchanged between the unprivileged GUI process and
//! the read-only privileged `troy-disk-helper` process.
//!
//! All types implement `serde::Serialize` and `serde::Deserialize` so they
//! work directly with both `postcard` (IPC frames) and `serde_json` (CLI).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::disk::HiddenSpaceBreakdown;
use crate::tree::NodeFlags;

/// Throttled scan progress snapshot emitted at ≤ 30 Hz.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ScanProgress {
    pub scanned_files: u64,
    pub scanned_dirs: u64,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files_per_sec: f64,
    pub current_path: String,
    pub restricted_count: u64,
    /// Optional active protocol/engine mode badge (e.g. `"SSH-exec"`, `"SFTP"`, `"S3-parallel"`).
    #[serde(default)]
    pub protocol_mode: Option<String>,
    /// `true` once the soft node memory cap was reached and trailing small files are folded.
    #[serde(default)]
    pub node_cap_reached: bool,
}

/// Categorized error kind reported over IPC or scanner channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScanErrorKind {
    AccessDenied,
    NotFound,
    Io,
    Cancelled,
    Protocol,
    PermissionRequired,
    InvalidPath,
}

/// Compact node record transmitted in `ScanStreamEvent::BatchNodes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperNodeBatchItem {
    pub parent_index: u32,
    pub name: String,
    pub flags: NodeFlags,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
}

/// Strict allow-listed commands accepted by `troy-disk-helper`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelperRequest {
    ScanPath {
        request_id: u64,
        path: PathBuf,
        follow_volume_boundary: bool,
    },
    Cancel {
        request_id: u64,
    },
    GetVolumeStats {
        request_id: u64,
        path: PathBuf,
    },
}

/// Streaming events emitted by the scanner or `troy-disk-helper`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ScanStreamEvent {
    Started {
        request_id: u64,
        root_path: PathBuf,
        is_admin: bool,
    },
    Progress {
        request_id: u64,
        progress: ScanProgress,
    },
    BatchNodes {
        request_id: u64,
        nodes: Vec<HelperNodeBatchItem>,
    },
    AccessDenied {
        request_id: u64,
        path: PathBuf,
    },
    Completed {
        request_id: u64,
        total_files: u64,
        total_dirs: u64,
        total_allocated_bytes: u64,
        volume_used_bytes: u64,
        volume_total_bytes: u64,
        hidden_space: HiddenSpaceBreakdown,
    },
    Error {
        request_id: u64,
        kind: ScanErrorKind,
        message: String,
    },
    Cancelled {
        request_id: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::{CollectorEntry, CollectorRejectReason, CollectorSummary};
    use crate::color::{MotionPreset, OklchColor, Rgba8, ThemeMode, ThemePalette};
    use crate::disk::{DiskInfo, DriveMediaType, SourceKind};
    use crate::format::SizeUnit;
    use crate::tree::{Node, NodeId, ScanTree};
    use serde::de::DeserializeOwned;
    use serde::Serialize;

    fn assert_serde<T: Serialize + DeserializeOwned>() {}

    #[test]
    fn all_contract_types_implement_serde() {
        assert_serde::<SourceKind>();
        assert_serde::<DriveMediaType>();
        assert_serde::<HiddenSpaceBreakdown>();
        assert_serde::<DiskInfo>();
        assert_serde::<SizeUnit>();
        assert_serde::<Rgba8>();
        assert_serde::<OklchColor>();
        assert_serde::<ThemeMode>();
        assert_serde::<MotionPreset>();
        assert_serde::<ThemePalette>();
        assert_serde::<NodeId>();
        assert_serde::<NodeFlags>();
        assert_serde::<Node>();
        assert_serde::<ScanTree>();
        assert_serde::<CollectorEntry>();
        assert_serde::<CollectorRejectReason>();
        assert_serde::<CollectorSummary>();
        assert_serde::<ScanProgress>();
        assert_serde::<ScanErrorKind>();
        assert_serde::<HelperNodeBatchItem>();
        assert_serde::<HelperRequest>();
        assert_serde::<ScanStreamEvent>();
    }

    #[test]
    fn ipc_variants_construct_cleanly() {
        let req = HelperRequest::ScanPath {
            request_id: 1,
            path: PathBuf::from("C:\\"),
            follow_volume_boundary: true,
        };
        assert!(matches!(req, HelperRequest::ScanPath { request_id: 1, .. }));

        let cancel = HelperRequest::Cancel { request_id: 1 };
        assert!(matches!(cancel, HelperRequest::Cancel { request_id: 1 }));

        let stats = HelperRequest::GetVolumeStats {
            request_id: 2,
            path: PathBuf::from("C:\\"),
        };
        assert!(matches!(stats, HelperRequest::GetVolumeStats { request_id: 2, .. }));

        let ev = ScanStreamEvent::Progress {
            request_id: 1,
            progress: ScanProgress {
                scanned_files: 100,
                scanned_dirs: 10,
                allocated_bytes: 4096,
                logical_bytes: 3900,
                files_per_sec: 1200.0,
                current_path: "C:\\Windows".to_string(),
                restricted_count: 1,
                protocol_mode: Some("Local".to_string()),
                node_cap_reached: false,
            },
        };
        assert!(matches!(ev, ScanStreamEvent::Progress { .. }));
    }
}
