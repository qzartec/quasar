use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SourceKind {
    #[default]
    LocalVolume,
    Folder,
    CloudRemote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DriveMediaType {
    Ssd,
    Hdd,
    Network,
    Cloud,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GaugeLevel {
    Green,
    Yellow,
    Orange,
    Red,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HiddenSpaceBreakdown {
    pub purgeable_bytes: u64,
    pub other_volumes_bytes: u64,
    pub still_hidden_bytes: u64,
}

impl HiddenSpaceBreakdown {
    #[must_use]
    pub fn compute(
        volume_used_bytes: u64,
        scanned_unique_bytes: u64,
        purgeable_bytes: u64,
        other_volumes_bytes: u64,
    ) -> Self {
        let total_hidden = volume_used_bytes.saturating_sub(scanned_unique_bytes);
        let clamped_purgeable = purgeable_bytes.min(total_hidden);
        let remaining_after_purgeable = total_hidden.saturating_sub(clamped_purgeable);
        let clamped_other = other_volumes_bytes.min(remaining_after_purgeable);
        let still_hidden_bytes = remaining_after_purgeable.saturating_sub(clamped_other);
        Self {
            purgeable_bytes: clamped_purgeable,
            other_volumes_bytes: clamped_other,
            still_hidden_bytes,
        }
    }

    #[must_use]
    pub fn total(&self) -> u64 {
        self.purgeable_bytes
            .saturating_add(self.other_volumes_bytes)
            .saturating_add(self.still_hidden_bytes)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
}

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
    #[must_use]
    pub const fn has_known_capacity(&self) -> bool {
        self.total_bytes > 0
    }

    #[must_use]
    pub fn usage_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.used_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
    }

    #[must_use]
    pub fn free_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        (self.available_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
    }

    #[must_use]
    pub fn effective_available_bytes(&self) -> u64 {
        let combined = self.available_bytes.saturating_add(self.purgeable_bytes);
        if self.total_bytes == 0 {
            combined
        } else {
            combined.min(self.total_bytes)
        }
    }

    #[must_use]
    pub fn try_gauge_level(&self) -> Option<GaugeLevel> {
        if self.total_bytes == 0 {
            return None;
        }
        let free_pct = (self.effective_available_bytes() as f64 / self.total_bytes as f64) * 100.0;
        let level = if free_pct >= 50.0 {
            GaugeLevel::Green
        } else if free_pct >= 30.0 {
            GaugeLevel::Yellow
        } else if free_pct >= 15.0 {
            GaugeLevel::Orange
        } else {
            GaugeLevel::Red
        };
        Some(level)
    }

    #[must_use]
    pub fn gauge_level(&self) -> GaugeLevel {
        self.try_gauge_level().unwrap_or(GaugeLevel::Green)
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

        let over = HiddenSpaceBreakdown::compute(100, 120, 10, 5);
        assert_eq!(over.purgeable_bytes, 0);
        assert_eq!(over.other_volumes_bytes, 0);
        assert_eq!(over.still_hidden_bytes, 0);
        assert_eq!(over.total(), 0);
        assert!(over.is_empty());

        let accounted_over = HiddenSpaceBreakdown::compute(100, 80, 15, 10);
        assert_eq!(accounted_over.purgeable_bytes, 15);
        assert_eq!(accounted_over.other_volumes_bytes, 5);
        assert_eq!(accounted_over.still_hidden_bytes, 0);
        assert_eq!(accounted_over.total(), 20);

        let purgeable_over = HiddenSpaceBreakdown::compute(100, 90, 25, 10);
        assert_eq!(purgeable_over.purgeable_bytes, 10);
        assert_eq!(purgeable_over.other_volumes_bytes, 0);
        assert_eq!(purgeable_over.still_hidden_bytes, 0);
        assert_eq!(purgeable_over.total(), 10);

        let empty = HiddenSpaceBreakdown::default();
        assert!(empty.is_empty());
        assert_eq!(empty.total(), 0);
    }

    #[test]
    fn disk_info_ratios_and_effective_available() {
        let d = sample_disk(1000, 600, 400, 100);
        assert!(d.has_known_capacity());
        assert!((d.usage_ratio() - 0.6).abs() < 1e-9);
        assert!((d.free_ratio() - 0.4).abs() < 1e-9);
        assert_eq!(d.effective_available_bytes(), 500);
        assert_eq!(d.try_gauge_level(), Some(GaugeLevel::Green));
        assert_eq!(d.gauge_level(), GaugeLevel::Green);

        let capped = sample_disk(1000, 200, 900, 300);
        assert_eq!(capped.effective_available_bytes(), 1000);

        let zero = sample_disk(0, 0, 0, 50);
        assert!(!zero.has_known_capacity());
        assert_eq!(zero.usage_ratio(), 0.0);
        assert_eq!(zero.free_ratio(), 0.0);
        assert_eq!(zero.effective_available_bytes(), 50);
        assert_eq!(zero.try_gauge_level(), None);
        assert_eq!(zero.gauge_level(), GaugeLevel::Green);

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
