use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::tree::{NodeFlags, NodeId};

const MIN_DISPLAY_YEAR: i64 = 1601;
const MAX_DISPLAY_YEAR: i64 = 9999;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectorEntry {
    pub node_id: Option<NodeId>,
    pub path: PathBuf,
    pub name: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub is_dir: bool,
    pub flags: NodeFlags,
    #[serde(default)]
    pub created_unix_secs: Option<i64>,
    #[serde(default)]
    pub modified_unix_secs: Option<i64>,
}

#[must_use]
pub fn format_unix_timestamp(unix_secs: Option<i64>) -> String {
    let Some(secs) = unix_secs else {
        return "—".to_string();
    };
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400);
    let hour = sec_of_day / 3_600;
    let minute = (sec_of_day % 3_600) / 60;
    let second = sec_of_day % 60;

    let Some(z) = days.checked_add(719_468) else {
        return "—".to_string();
    };
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let Some(era_years) = era.checked_mul(400) else {
        return "—".to_string();
    };
    let Some(y) = yoe.checked_add(era_years) else {
        return "—".to_string();
    };
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    if !(MIN_DISPLAY_YEAR..=MAX_DISPLAY_YEAR).contains(&year) {
        return "—".to_string();
    }

    format!("{d:02}.{m:02}.{year:04} {hour:02}:{minute:02}:{second:02}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CollectorRejectReason {
    ProtectedSystemPath,
    HiddenSpaceVirtual,
    SmallerObjectsGroup,
    SecondaryHardLink,
    AlreadyCoveredByAncestor,
    NotFound,
}

impl CollectorRejectReason {
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::ProtectedSystemPath => "Protected system path cannot be deleted",
            Self::HiddenSpaceVirtual => "Virtual Hidden Space cannot be added to Collector",
            Self::SmallerObjectsGroup => {
                "Open the group to select individual files instead of deleting all smaller objects"
            }
            Self::SecondaryHardLink => {
                "Secondary hard link accounts for 0 B; remove the primary entry or inspect links"
            }
            Self::AlreadyCoveredByAncestor => "Item is already covered by a parent folder in Collector",
            Self::NotFound => "Item no longer exists in the scan tree",
        }
    }
}

impl fmt::Display for CollectorRejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.description())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CollectorSummary {
    pub item_count: usize,
    pub total_allocated_bytes: u64,
    pub total_logical_bytes: u64,
    pub dir_count: usize,
    pub file_count: usize,
}

impl CollectorSummary {
    #[must_use]
    pub fn from_entries(entries: &[CollectorEntry]) -> Self {
        let mut summary = Self::default();
        for entry in entries {
            summary.item_count += 1;
            summary.total_allocated_bytes = summary
                .total_allocated_bytes
                .saturating_add(entry.allocated_bytes);
            summary.total_logical_bytes = summary
                .total_logical_bytes
                .saturating_add(entry.logical_bytes);
            if entry.is_dir {
                summary.dir_count += 1;
            } else {
                summary.file_count += 1;
            }
        }
        summary
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.item_count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_reason_display_and_summary() {
        let all = [
            CollectorRejectReason::ProtectedSystemPath,
            CollectorRejectReason::HiddenSpaceVirtual,
            CollectorRejectReason::SmallerObjectsGroup,
            CollectorRejectReason::SecondaryHardLink,
            CollectorRejectReason::AlreadyCoveredByAncestor,
            CollectorRejectReason::NotFound,
        ];
        for reason in all {
            assert!(!reason.description().is_empty());
            assert_eq!(reason.to_string(), reason.description());
        }

        let empty = CollectorSummary::from_entries(&[]);
        assert!(empty.is_empty());
        assert_eq!(empty.total_allocated_bytes, 0);

        let entries = vec![
            CollectorEntry {
                node_id: Some(NodeId(1)),
                path: PathBuf::from("/tmp/a"),
                name: "a".to_string(),
                allocated_bytes: 1000,
                logical_bytes: 900,
                is_dir: false,
                flags: NodeFlags::FILE,
                created_unix_secs: None,
                modified_unix_secs: None,
            },
            CollectorEntry {
                node_id: Some(NodeId(2)),
                path: PathBuf::from("/tmp/dir"),
                name: "dir".to_string(),
                allocated_bytes: 5000,
                logical_bytes: 4800,
                is_dir: true,
                flags: NodeFlags::DIR,
                created_unix_secs: Some(1_700_000_000),
                modified_unix_secs: Some(1_700_000_100),
            },
        ];
        let s = CollectorSummary::from_entries(&entries);
        assert!(!s.is_empty());
        assert_eq!(s.item_count, 2);
        assert_eq!(s.file_count, 1);
        assert_eq!(s.dir_count, 1);
        assert_eq!(s.total_allocated_bytes, 6000);
        assert_eq!(s.total_logical_bytes, 5700);
    }

    #[test]
    fn format_unix_timestamp_uses_russian_date_format_and_guards_bounds() {
        assert_eq!(format_unix_timestamp(None), "—");
        assert_eq!(format_unix_timestamp(Some(0)), "01.01.1970 00:00:00");
        assert_eq!(
            format_unix_timestamp(Some(1_700_000_000)),
            "14.11.2023 22:13:20"
        );
        assert_eq!(format_unix_timestamp(Some(-11_644_473_600)), "01.01.1601 00:00:00");
        assert_eq!(format_unix_timestamp(Some(-11_644_473_601)), "—");
        assert_eq!(format_unix_timestamp(Some(-62_167_219_200)), "—");
        assert_eq!(format_unix_timestamp(Some(253_402_300_800)), "—");
        assert_eq!(format_unix_timestamp(Some(i64::MAX)), "—");
        assert_eq!(format_unix_timestamp(Some(i64::MIN)), "—");
    }
}
