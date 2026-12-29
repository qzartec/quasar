use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SizeUnit {
    #[default]
    Si,
    Iec,
}

impl SizeUnit {
    const SI_SUFFIXES: &'static [&'static str] = &["B", "KB", "MB", "GB", "TB", "PB"];
    const IEC_SUFFIXES: &'static [&'static str] = &["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

    #[must_use]
    pub const fn base(self) -> f64 {
        match self {
            Self::Si => 1000.0,
            Self::Iec => 1024.0,
        }
    }

    #[must_use]
    pub const fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Si => Self::SI_SUFFIXES,
            Self::Iec => Self::IEC_SUFFIXES,
        }
    }
}

#[must_use]
pub fn format_size(bytes: u64, unit: SizeUnit) -> String {
    let base = unit.base();
    let suffixes = unit.suffixes();

    if (bytes as f64) < base {
        return format!("{bytes} {}", suffixes[0]);
    }

    let mut value = bytes as f64;
    let mut idx = 0usize;
    while value >= base && idx < suffixes.len() - 1 {
        value /= base;
        idx += 1;
    }

    if value < 10.0 {
        let rounded = (value * 100.0).round() / 100.0;
        if rounded < 10.0 {
            return format!("{rounded:.2} {}", suffixes[idx]);
        }
        value = rounded;
    }

    if value < 100.0 {
        let rounded = (value * 10.0).round() / 10.0;
        if rounded < 100.0 {
            return format!("{rounded:.1} {}", suffixes[idx]);
        }
        value = rounded;
    }

    let rounded = value.round();
    if rounded >= base && idx < suffixes.len() - 1 {
        idx += 1;
        let promoted = rounded / base;
        return format!("{promoted:.2} {}", suffixes[idx]);
    }
    format!("{rounded:.0} {}", suffixes[idx])
}

#[must_use]
pub fn format_percent(part: u64, total: u64) -> String {
    if total == 0 || part == 0 {
        return "0.0%".to_string();
    }
    let pct = (part as f64 / total as f64) * 100.0;
    if pct < 0.1 {
        "<0.1%".to_string()
    } else if pct >= 100.0 {
        "100.0%".to_string()
    } else {
        format!("{pct:.1}%")
    }
}

#[must_use]
pub fn format_count(count: u64) -> String {
    let digits = count.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[must_use]
pub fn format_rate_files_per_sec(rate: f64) -> String {
    if !rate.is_finite() || rate <= 0.0 {
        return "0 files/s".to_string();
    }
    if rate >= 1_000_000.0 {
        format!("{:.2}M files/s", rate / 1_000_000.0)
    } else if rate >= 1_000.0 {
        format!("{:.1}k files/s", rate / 1_000.0)
    } else {
        format!("{rate:.0} files/s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_unit_defaults_and_tables() {
        assert_eq!(SizeUnit::default(), SizeUnit::Si);
        assert_eq!(SizeUnit::Si.base(), 1000.0);
        assert_eq!(SizeUnit::Iec.base(), 1024.0);
        assert_eq!(SizeUnit::Si.suffixes()[3], "GB");
        assert_eq!(SizeUnit::Iec.suffixes()[3], "GiB");
    }

    #[test]
    fn format_size_si_and_iec_and_rounding_boundaries() {
        assert_eq!(format_size(0, SizeUnit::Si), "0 B");
        assert_eq!(format_size(999, SizeUnit::Si), "999 B");
        assert_eq!(format_size(1_000, SizeUnit::Si), "1.00 KB");
        assert_eq!(format_size(1_500, SizeUnit::Si), "1.50 KB");
        assert_eq!(format_size(9_996, SizeUnit::Si), "10.0 KB");
        assert_eq!(format_size(99_960, SizeUnit::Si), "100 KB");
        assert_eq!(format_size(999_950, SizeUnit::Si), "1.00 MB");
        assert_eq!(format_size(42_300_000, SizeUnit::Si), "42.3 MB");
        assert_eq!(format_size(512_000_000_000, SizeUnit::Si), "512 GB");
        assert_eq!(format_size(2_500_000_000_000_000, SizeUnit::Si), "2.50 PB");

        assert_eq!(format_size(1023, SizeUnit::Iec), "1023 B");
        assert_eq!(format_size(1024, SizeUnit::Iec), "1.00 KiB");
        assert_eq!(format_size(1_048_575, SizeUnit::Iec), "1.00 MiB");
        assert_eq!(format_size(10 * 1024 * 1024, SizeUnit::Iec), "10.0 MiB");
        assert_eq!(
            format_size(512 * 1024 * 1024 * 1024, SizeUnit::Iec),
            "512 GiB"
        );
        assert_eq!(format_size(3 * 1024u64.pow(5), SizeUnit::Iec), "3.00 PiB");
    }

    #[test]
    fn format_percent_edge_cases() {
        assert_eq!(format_percent(0, 0), "0.0%");
        assert_eq!(format_percent(0, 100), "0.0%");
        assert_eq!(format_percent(50, 0), "0.0%");
        assert_eq!(format_percent(1, 10_000), "<0.1%");
        assert_eq!(format_percent(425, 1000), "42.5%");
        assert_eq!(format_percent(1000, 1000), "100.0%");
        assert_eq!(format_percent(1500, 1000), "100.0%");
    }

    #[test]
    fn format_count_uses_thousands_separators() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(12_500), "12,500");
        assert_eq!(format_count(1_234_567), "1,234,567");
        assert_eq!(format_count(u64::MAX), "18,446,744,073,709,551,615");
    }

    #[test]
    fn format_rate_handles_ranges_and_non_finite() {
        assert_eq!(format_rate_files_per_sec(0.0), "0 files/s");
        assert_eq!(format_rate_files_per_sec(-10.0), "0 files/s");
        assert_eq!(format_rate_files_per_sec(f64::NAN), "0 files/s");
        assert_eq!(format_rate_files_per_sec(f64::INFINITY), "0 files/s");
        assert_eq!(format_rate_files_per_sec(450.2), "450 files/s");
        assert_eq!(format_rate_files_per_sec(12_340.0), "12.3k files/s");
        assert_eq!(format_rate_files_per_sec(1_250_000.0), "1.25M files/s");
    }
}
