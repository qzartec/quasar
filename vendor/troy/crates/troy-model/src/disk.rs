//! Volume metadata, drive types, gauge thresholds, and hidden space accounting.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Origin kind of a scan source on the Overview screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SourceKind {
    #[default]
    LocalVolume,
    Folder,
    CloudRemote,
}

/// Physical/logical media classification used by the SSD/HDD scan scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DriveMediaType {
    Ssd,
    Hdd,
    Network,
    Cloud,
    #[default]
    Unknown,
}

/// Semantic health level for a disk capacity gauge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GaugeLevel {
    /// At least 50% of the volume is free.
    Green,
    /// Between 30% and 50% free.
    Yellow,
    /// Between 15% and 30% free.
    Orange,
    /// Less than 15% free (action recommended).
    Red,
}

/// Breakdown of disk space reported as used by the OS but not covered by
/// uniquely scanned files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HiddenSpaceBreakdown {
    pub purgeable_bytes: u64,
    pub other_volumes_bytes: u64,
    pub still_hidden_bytes: u64,
}

impl HiddenSpaceBreakdown {
    /// Computes the hidden space breakdown from OS volume usage and the
    /// uniquely scanned total.
    #[must_use]
    pub fn compute(
        volume_used_bytes: u64,
        scanned_unique_bytes: u64,
        purgeable_bytes: u64,
        other_volumes_bytes: u64,
    ) -> Self {
        let total_hidden = volume_used_bytes.saturating_sub(scanned_unique_bytes);
        let accounted = purgeable_bytes.saturating_add(other_volumes_bytes);
        let still_hidden_bytes = total_hidden.saturating_sub(accounted);
        Self {
            purgeable_bytes,
            other_volumes_bytes,
            still_hidden_bytes,
        }
    }

    /// Total bytes across all hidden space categories.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.purgeable_bytes
            .saturating_add(self.other_volumes_bytes)
            .saturating_add(self.still_hidden_bytes)
    }

    /// Returns `true` when there is no hidden space recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

/// Summary information for a volume, starred folder, or cloud remote displayed
/// on the Overview screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskInfo {
    pub id: String,
    pub name: String,
    pub mount_path: PathBuf,
    pub source_kind: SourceKind,
    pub media_type: DriveMediaType,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub purgeable_bytes: u64,
    pub is_system: bool,
    pub is_removable: bool,
    pub is_starred: bool,
    pub filesystem: String,
}

impl DiskInfo {
    /// Fraction of the volume currently used in `[0.0, 1.0]`.
    #[must_use]
    pub fn usage_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.used_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
    }

    /// Fraction of the volume currently available (excluding purgeable) in `[0.0, 1.0]`.
    #[must_use]
    pub fn free_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.available_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
    }

    /// Potentially available bytes including OS-reported purgeable space,
    /// capped at `total_bytes`.
    #[must_use]
    pub fn effective_available_bytes(&self) -> u64 {
        let combined = self.available_bytes.saturating_add(self.purgeable_bytes);
        if self.total_bytes == 0 {
            combined
        } else {
            combined.min(self.total_bytes)
        }
    }

    /// Capacity gauge color threshold derived from effective available ratio.
    #[must_use]
    pub fn gauge_level(&self) -> GaugeLevel {
        if self.total_bytes == 0 {
            return GaugeLevel::Green;
        }
        let free_pct = (self.effective_available_bytes() as f64 / self.total_bytes as f64) * 100.0;
        if free_pct >= 50.0 {
            GaugeLevel::Green
        } else if free_pct >= 30.0 {
            GaugeLevel::Yellow
        } else if free_pct >= 15.0 {
            GaugeLevel::Orange
        } else {
            GaugeLevel::Red
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_disk(total: u64, used: u64, available: u64, purgeable: u64) -> DiskInfo {
        DiskInfo {
            id: "vol-1".to_string(),
            name: "System".to_string(),
            mount_path: PathBuf::from("C:\\"),
            source_kind: SourceKind::LocalVolume,
            media_type: DriveMediaType::Ssd,
            total_bytes: total,
            used_bytes: used,
            available_bytes: available,
            purgeable_bytes: purgeable,
            is_system: true,
            is_removable: false,
            is_starred: false,
            filesystem: "NTFS".to_string(),
        }
    }

    #[test]
    fn hidden_space_breakdown_compute_and_total() {
        let b = HiddenSpaceBreakdown::compute(500, 350, 40, 30);
        assert_eq!(b.purgeable_bytes, 40);
        assert_eq!(b.other_volumes_bytes, 30);
        assert_eq!(b.still_hidden_bytes, 80);
        assert_eq!(b.total(), 150);
        assert!(!b.is_empty());

        // Scanned exceeds volume_used: saturates safely at 0 still hidden.
        let over = HiddenSpaceBreakdown::compute(100, 120, 10, 5);
        assert_eq!(over.still_hidden_bytes, 0);
        assert_eq!(over.total(), 15);

        // Accounted exceeds delta: still_hidden saturates at 0.
        let accounted_over = HiddenSpaceBreakdown::compute(100, 80, 15, 10);
        assert_eq!(accounted_over.still_hidden_bytes, 0);
        assert_eq!(accounted_over.total(), 25);

        let empty = HiddenSpaceBreakdown::default();
        assert!(empty.is_empty());
        assert_eq!(empty.total(), 0);
    }

    #[test]
    fn disk_info_ratios_and_effective_available() {
        let d = sample_disk(1000, 600, 400, 100);
        assert!((d.usage_ratio() - 0.6).abs() < 1e-9);
        assert!((d.free_ratio() - 0.4).abs() < 1e-9);
        assert_eq!(d.effective_available_bytes(), 500);
        assert_eq!(d.gauge_level(), GaugeLevel::Green);

        // Capped at total_bytes.
        let capped = sample_disk(1000, 200, 900, 300);
        assert_eq!(capped.effective_available_bytes(), 1000);

        // Zero total volume edge case.
        let zero = sample_disk(0, 0, 0, 50);
        assert_eq!(zero.usage_ratio(), 0.0);
        assert_eq!(zero.free_ratio(), 0.0);
        assert_eq!(zero.effective_available_bytes(), 50);
        assert_eq!(zero.gauge_level(), GaugeLevel::Green);

        // Over-reported usage clamps to 1.0.
        let over = sample_disk(100, 150, 0, 0);
        assert_eq!(over.usage_ratio(), 1.0);
    }

    #[test]
    fn disk_info_gauge_thresholds() {
        assert_eq!(sample_disk(100, 40, 60, 0).gauge_level(), GaugeLevel::Green);
        assert_eq!(sample_disk(100, 50, 50, 0).gauge_level(), GaugeLevel::Green);
        assert_eq!(sample_disk(100, 60, 40, 0).gauge_level(), GaugeLevel::Yellow);
        assert_eq!(sample_disk(100, 70, 30, 0).gauge_level(), GaugeLevel::Yellow);
        assert_eq!(sample_disk(100, 80, 20, 0).gauge_level(), GaugeLevel::Orange);
        assert_eq!(sample_disk(100, 85, 15, 0).gauge_level(), GaugeLevel::Orange);
        assert_eq!(sample_disk(100, 86, 14, 0).gauge_level(), GaugeLevel::Red);
        assert_eq!(sample_disk(100, 100, 0, 0).gauge_level(), GaugeLevel::Red);
    }

    #[test]
    fn defaults_are_sensible() {
        assert_eq!(SourceKind::default(), SourceKind::LocalVolume);
        assert_eq!(DriveMediaType::default(), DriveMediaType::Unknown);
    }
}
