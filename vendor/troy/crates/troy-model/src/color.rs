//! "Luminous Precision" color system: pure-Rust OKLCH conversion with gamut
//! clamping, WCAG contrast helpers, jewel-tone hue inheritance, theme tokens,
//! and motion presets.

use serde::{Deserialize, Serialize};

/// 8-bit sRGBA color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    /// Creates an opaque sRGB color.
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Creates an sRGBA color.
    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Creates a color from a `0xRRGGBB` hex literal.
    #[must_use]
    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 255,
        }
    }

    /// Returns `[r, g, b, a]`.
    #[must_use]
    pub const fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Relative luminance per WCAG 2.1 in `[0.0, 1.0]`.
    #[must_use]
    pub fn relative_luminance(self) -> f32 {
        let r = srgb_to_linear(self.r as f32 / 255.0);
        let g = srgb_to_linear(self.g as f32 / 255.0);
        let b = srgb_to_linear(self.b as f32 / 255.0);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG contrast ratio between two opaque colors in `[1.0, 21.0]`.
    #[must_use]
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (bright, dark) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (bright + 0.05) / (dark + 0.05)
    }
}

/// Perceptually uniform OKLCH color (`l` in `[0, 1]`, `c >= 0`, `h` in degrees `[0, 360)`, `a` in `[0, 1]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OklchColor {
    pub l: f32,
    pub c: f32,
    pub h: f32,
    pub a: f32,
}

impl OklchColor {
    /// Constructs a normalized `OklchColor`.
    #[must_use]
    pub fn new(l: f32, c: f32, h: f32, a: f32) -> Self {
        Self {
            l: l.clamp(0.0, 1.0),
            c: c.max(0.0),
            h: h.rem_euclid(360.0),
            a: a.clamp(0.0, 1.0),
        }
    }

    /// Returns a copy with adjusted lightness clamped to `[0.0, 1.0]`.
    #[must_use]
    pub fn with_lightness(self, l: f32) -> Self {
        Self {
            l: l.clamp(0.0, 1.0),
            ..self
        }
    }

    /// Returns a copy with adjusted chroma clamped to `>= 0.0`.
    #[must_use]
    pub fn with_chroma(self, c: f32) -> Self {
        Self {
            c: c.max(0.0),
            ..self
        }
    }

    /// Returns a copy with its hue shifted by `delta_deg` wrapped into `[0, 360)`.
    #[must_use]
    pub fn with_hue_shift(self, delta_deg: f32) -> Self {
        Self {
            h: (self.h + delta_deg).rem_euclid(360.0),
            ..self
        }
    }

    /// Returns a copy with adjusted alpha clamped to `[0.0, 1.0]`.
    #[must_use]
    pub fn with_alpha(self, a: f32) -> Self {
        Self {
            a: a.clamp(0.0, 1.0),
            ..self
        }
    }

    /// Converts OKLCH to 8-bit sRGBA, clamping out-of-gamut colors by binary
    /// searching chroma down toward the neutral axis to preserve perceived
    /// lightness and hue.
    #[must_use]
    pub fn to_srgba8(self) -> Rgba8 {
        let l = self.l.clamp(0.0, 1.0);
        let h_rad = self.h.rem_euclid(360.0).to_radians();
        let (sin_h, cos_h) = h_rad.sin_cos();

        let mut rgb = oklch_to_linear_rgb(l, self.c.max(0.0), cos_h, sin_h);
        if !in_srgb_gamut(rgb) {
            let mut lo = 0.0f32;
            let mut hi = self.c.max(0.0);
            for _ in 0..12 {
                let mid = 0.5 * (lo + hi);
                let candidate = oklch_to_linear_rgb(l, mid, cos_h, sin_h);
                if in_srgb_gamut(candidate) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            rgb = oklch_to_linear_rgb(l, lo, cos_h, sin_h);
        }

        let r = (linear_to_srgb(rgb[0].clamp(0.0, 1.0)) * 255.0).round() as u8;
        let g = (linear_to_srgb(rgb[1].clamp(0.0, 1.0)) * 255.0).round() as u8;
        let b = (linear_to_srgb(rgb[2].clamp(0.0, 1.0)) * 255.0).round() as u8;
        let a = (self.a.clamp(0.0, 1.0) * 255.0).round() as u8;
        Rgba8 { r, g, b, a }
    }
}

fn oklch_to_linear_rgb(l: f32, c: f32, cos_h: f32, sin_h: f32) -> [f32; 3] {
    let a = c * cos_h;
    let b = c * sin_h;

    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_35 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let b = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    [r, g, b]
}

fn in_srgb_gamut(rgb: [f32; 3]) -> bool {
    rgb.iter().all(|&v| (0.0..=1.0).contains(&v))
}

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Spread adjacent folder branches across clearly separated hue families.
/// Orange is reserved for deletion and amethyst for restricted content.
pub const TOP_LEVEL_HUES: &[f32] = &[
    249.0, 165.0, 348.0, 208.0, 132.0, 270.0, 183.0, 331.0, 228.0, 148.0,
];

/// The map and the sidebar use the same rank in size order.
#[must_use]
pub fn top_level_hue(index: usize) -> f32 {
    TOP_LEVEL_HUES[index % TOP_LEVEL_HUES.len()]
}

/// Deterministically derives a child folder hue from its parent hue within
/// `±6°..±12°` so sibling subtrees remain visually related yet distinguishable.
#[must_use]
pub fn child_hue(parent_hue: f32, child_index: usize, child_count: usize) -> f32 {
    let shift = if child_count <= 1 {
        6.0
    } else {
        let t = (child_index as f32 / (child_count - 1) as f32) * 2.0 - 1.0; // [-1, 1]
        let magnitude = 6.0 + 6.0 * t.abs(); // [6, 12]
        if t < 0.0 {
            -magnitude
        } else {
            magnitude
        }
    };
    (parent_hue + shift).rem_euclid(360.0)
}

/// Computes the OKLCH color for a folder sector at the given depth.
#[must_use]
pub fn folder_color(hue_deg: f32, depth: usize, dark_mode: bool) -> OklchColor {
    let step = depth.min(6) as f32;
    let lightness = if dark_mode { 0.665 + step * 0.013 } else { 0.555 + step * 0.016 };
    OklchColor::new(lightness, 0.185 - step * 0.006, hue_deg, 1.0)
}

/// The legend and sidebar share this extension-based classification with the map.
/// It is only a display hint and never affects actions on the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileCategory {
    Image,
    Video,
    Audio,
    Document,
    Archive,
    Code,
    Application,
    Other,
}

impl FileCategory {
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        let Some((stem, ext)) = name.rsplit_once('.') else { return Self::Other };
        if stem.is_empty() || ext.len() > 8 {
            return Self::Other;
        }
        match ext.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "svg" | "avif" | "bmp" | "ico"
            | "raw" | "tif" | "tiff" | "psd" => Self::Image,
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "wmv" | "m4v" | "flv" | "mpeg" => Self::Video,
            "mp3" | "wav" | "flac" | "m4a" | "ogg" | "aac" | "opus" | "wma" => Self::Audio,
            "pdf" | "doc" | "docx" | "txt" | "xls" | "xlsx" | "ppt" | "pptx" | "rtf" | "csv"
            | "md" | "epub" | "odt" => Self::Document,
            "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "zst" | "iso" | "vhd" | "vhdx" => Self::Archive,
            "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "cs" | "go" | "cpp" | "h" | "c" | "java"
            | "css" | "html" | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "ps1" | "sh" => Self::Code,
            "exe" | "dll" | "msi" | "msix" | "sys" | "appx" | "apk" | "jar" | "so" | "dylib" => Self::Application,
            _ => Self::Other,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Document => "Document",
            Self::Archive => "Archive / disk image",
            Self::Code => "Code / config",
            Self::Application => "App / library",
            Self::Other => "Other file",
        }
    }

    const fn hue(self) -> f32 {
        match self {
            // Standard UI/UX disk-analyzer semantic file colors:
            // Green images, Red video, Violet audio, Blue documents,
            // Gold/ochre archives, Cyan code, Slate apps/libs, Neutral gray other.
            Self::Image => 152.0,
            Self::Video => 22.0,
            Self::Audio => 278.0,
            Self::Document => 248.0,
            Self::Archive => 86.0,
            Self::Code => 198.0,
            Self::Application => 235.0,
            Self::Other => 255.0,
        }
    }

    const fn chroma(self) -> f32 {
        match self {
            Self::Video => 0.165,
            Self::Image | Self::Audio | Self::Archive => 0.145,
            Self::Document => 0.140,
            Self::Code => 0.135,
            Self::Application => 0.045,
            Self::Other => 0.022,
        }
    }
}

/// Files have a lighter base than folders in both themes.
#[must_use]
pub fn file_color(depth: usize, dark_mode: bool) -> OklchColor {
    let step = depth.min(6) as f32;
    let lightness = if dark_mode { 0.77 + step * 0.008 } else { 0.645 + step * 0.01 };
    OklchColor::new(lightness, 0.135, 232.0, 1.0)
}

/// User-selectable color theme mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

/// Energy-efficiency and accessibility motion preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MotionPreset {
    /// Full damped-spring choreography at display refresh rate (0% idle GPU).
    #[default]
    FullMotion,
    /// Battery-saver mode: shorter springs, no ghost arcs, capped scan rate.
    Eco,
    /// Accessibility reduced motion: instant transitions or minimal cross-fades.
    Reduced,
}

/// Semantic color tokens for the "Luminous Precision" themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePalette {
    pub canvas: Rgba8,
    pub surface: Rgba8,
    pub specular_rim: Rgba8,
    pub divider: Rgba8,
    pub text_primary: Rgba8,
    pub text_secondary: Rgba8,
    pub accent_primary: Rgba8,
    pub accent_secondary: Rgba8,
    pub healthy: Rgba8,
    pub warning: Rgba8,
    pub critical: Rgba8,
    pub is_dark: bool,
    pub is_admin: bool,
}

impl ThemePalette {
    /// File hue is stable across scans and folders. Lightness separates adjacent
    /// files with the same extension, even in a folder full of one file type.
    #[must_use]
    pub fn map_file_color(&self, category: FileCategory, depth: usize, index: usize) -> OklchColor {
        let base = file_color(depth, self.is_dark);
        let variation = [0.0, -0.075, 0.050, -0.040][index % 4];
        let l_bias = match category {
            FileCategory::Other => if self.is_dark { -0.14 } else { -0.04 },
            FileCategory::Application => if self.is_dark { -0.08 } else { -0.02 },
            FileCategory::Video => if self.is_dark { -0.05 } else { -0.04 },
            _ => 0.0,
        };
        OklchColor::new(
            base.l + l_bias + variation,
            category.chroma(),
            category.hue(),
            1.0,
        )
    }

    /// Merge tiny entries into a translucent band in their branch's hue.
    #[must_use]
    pub fn grouped_color(&self, hue: f32) -> OklchColor {
        OklchColor::new(if self.is_dark { 0.71 } else { 0.56 }, 0.14, hue, 0.74)
    }

    /// Obsidian Dark OLED-friendly palette (`#0B0D12` / `#12161F`).
    #[must_use]
    pub const fn obsidian_dark() -> Self {
        Self {
            canvas: Rgba8::from_hex(0x0B0D12),
            surface: Rgba8::from_hex(0x12161F),
            specular_rim: Rgba8::rgba(255, 255, 255, 15),
            divider: Rgba8::rgba(255, 255, 255, 13),
            text_primary: Rgba8::from_hex(0xF1F5F9),
            text_secondary: Rgba8::from_hex(0x94A3B8),
            accent_primary: Rgba8::from_hex(0x38BDF8),
            accent_secondary: Rgba8::from_hex(0x0284C7),
            healthy: Rgba8::from_hex(0x22C55E),
            warning: Rgba8::from_hex(0xF59E0B),
            critical: Rgba8::from_hex(0xEF4444),
            is_dark: true,
            is_admin: false,
        }
    }

    /// Daylight Light palette (`#F4F6FA` / `#FFFFFF`).
    #[must_use]
    pub const fn daylight_light() -> Self {
        Self {
            canvas: Rgba8::from_hex(0xF4F6FA),
            surface: Rgba8::from_hex(0xFFFFFF),
            specular_rim: Rgba8::rgba(15, 23, 42, 18),
            divider: Rgba8::rgba(15, 23, 42, 15),
            text_primary: Rgba8::from_hex(0x0F172A),
            text_secondary: Rgba8::from_hex(0x475569),
            accent_primary: Rgba8::from_hex(0x0284C7),
            accent_secondary: Rgba8::from_hex(0x38BDF8),
            healthy: Rgba8::from_hex(0x16A34A),
            warning: Rgba8::from_hex(0xD97706),
            critical: Rgba8::from_hex(0xDC2626),
            is_dark: false,
            is_admin: false,
        }
    }

    /// Admin Mode Royal Amethyst overlay (`#120B1F` / `#7C3AED` / `#A855F7` for dark).
    #[must_use]
    pub const fn admin_overlay(dark: bool) -> Self {
        if dark {
            Self {
                canvas: Rgba8::from_hex(0x120B1F),
                surface: Rgba8::from_hex(0x1A1229),
                specular_rim: Rgba8::rgba(168, 85, 247, 71),
                divider: Rgba8::rgba(168, 85, 247, 36),
                text_primary: Rgba8::from_hex(0xF5F3FF),
                text_secondary: Rgba8::from_hex(0xC4B5FD),
                accent_primary: Rgba8::from_hex(0xA855F7),
                accent_secondary: Rgba8::from_hex(0x7C3AED),
                healthy: Rgba8::from_hex(0x22C55E),
                warning: Rgba8::from_hex(0xF59E0B),
                critical: Rgba8::from_hex(0xEF4444),
                is_dark: true,
                is_admin: true,
            }
        } else {
            Self {
                canvas: Rgba8::from_hex(0xF3EEFD),
                surface: Rgba8::from_hex(0xFAF7FF),
                specular_rim: Rgba8::rgba(168, 85, 247, 71),
                divider: Rgba8::rgba(168, 85, 247, 36),
                text_primary: Rgba8::from_hex(0x1E1036),
                text_secondary: Rgba8::from_hex(0x5B21B6),
                accent_primary: Rgba8::from_hex(0x7C3AED),
                accent_secondary: Rgba8::from_hex(0xA855F7),
                healthy: Rgba8::from_hex(0x16A34A),
                warning: Rgba8::from_hex(0xD97706),
                critical: Rgba8::from_hex(0xDC2626),
                is_dark: false,
                is_admin: true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_constructors_and_contrast() {
        let white = Rgba8::rgb(255, 255, 255);
        let black = Rgba8::from_hex(0x000000);
        assert_eq!(white.to_array(), [255, 255, 255, 255]);
        assert!((white.relative_luminance() - 1.0).abs() < 1e-4);
        assert!(black.relative_luminance().abs() < 1e-4);
        assert!((white.contrast_ratio(black) - 21.0).abs() < 0.05);
        assert!((black.contrast_ratio(white) - 21.0).abs() < 0.05);
        assert!((white.contrast_ratio(white) - 1.0).abs() < 1e-4);

        // Linear segment branch (<= 0.04045)
        let dark = Rgba8::rgb(5, 5, 5);
        assert!(dark.relative_luminance() > 0.0);
    }

    #[test]
    fn oklch_conversion_and_gamut_clamping() {
        let black = OklchColor::new(0.0, 0.0, 0.0, 1.0).to_srgba8();
        assert_eq!(black, Rgba8::rgb(0, 0, 0));

        let white = OklchColor::new(1.0, 0.0, 0.0, 1.0).to_srgba8();
        assert_eq!(white, Rgba8::rgb(255, 255, 255));

        // Out-of-gamut high chroma clamps safely without panicking or wrapping.
        let extreme = OklchColor::new(0.7, 0.5, 145.0, 0.5).to_srgba8();
        assert_eq!(extreme.a, 128);
        assert!(extreme.g > extreme.r && extreme.g > extreme.b);

        let shifted = OklchColor::new(0.65, 0.16, 355.0, 1.0)
            .with_hue_shift(15.0)
            .with_lightness(1.5)
            .with_chroma(-0.1)
            .with_alpha(2.0);
        assert!((shifted.h - 10.0).abs() < 1e-4);
        assert_eq!(shifted.l, 1.0);
        assert_eq!(shifted.c, 0.0);
        assert_eq!(shifted.a, 1.0);
    }

    #[test]
    fn hue_palette_and_inheritance() {
        assert!(!TOP_LEVEL_HUES.is_empty());
        assert_eq!(top_level_hue(0), TOP_LEVEL_HUES[0]);
        assert_eq!(top_level_hue(TOP_LEVEL_HUES.len()), TOP_LEVEL_HUES[0]);

        // Avoids restricted/admin amethyst band (~285..320).
        for &h in TOP_LEVEL_HUES {
            assert!(!(285.0..=320.0).contains(&h), "hue {h} collides with admin band");
        }

        let single = child_hue(200.0, 0, 1);
        assert!((single - 206.0).abs() < 1e-4);

        let first = child_hue(200.0, 0, 3);
        let mid = child_hue(200.0, 1, 3);
        let last = child_hue(200.0, 2, 3);
        assert!((first - 188.0).abs() < 1e-4);
        assert!((mid - 206.0).abs() < 1e-4);
        assert!((last - 212.0).abs() < 1e-4);

        let f_dark = folder_color(200.0, 2, true);
        let f_light = folder_color(200.0, 2, false);
        assert!(f_dark.c > 0.0 && f_light.c > 0.0);

        let file_dark = file_color(1, true);
        let file_light = file_color(1, false);
        assert!(file_dark.c > 0.1 && file_light.c > 0.1);
    }

    #[test]
    fn file_categories_follow_extensions_and_keep_their_hue() {
        for (name, category) in [
            ("Trip.JPG", FileCategory::Image),
            ("film.mkv", FileCategory::Video),
            ("album.FLAC", FileCategory::Audio),
            ("report.docx", FileCategory::Document),
            ("data.tar.gz", FileCategory::Archive),
            ("main.rs", FileCategory::Code),
            ("photo.jpg.exe", FileCategory::Application),
            (".zip", FileCategory::Other),
            ("README", FileCategory::Other),
        ] {
            assert_eq!(FileCategory::from_name(name), category);
            let dark = ThemePalette::obsidian_dark().map_file_color(category, 0, 0);
            let light = ThemePalette::daylight_light().map_file_color(category, 3, 1);
            assert_eq!(dark.h, light.h);
            assert!(!(25.0..=75.0).contains(&dark.h));
            if matches!(category, FileCategory::Application | FileCategory::Other) {
                assert!(dark.c < 0.06 && light.c < 0.06);
            } else {
                assert!(dark.c > 0.12 && light.c > 0.12);
            }
        }
    }

    #[test]
    fn theme_palettes_match_tokens_and_wcag_aa() {
        let dark = ThemePalette::obsidian_dark();
        assert_eq!(dark.canvas, Rgba8::from_hex(0x0B0D12));
        assert_eq!(dark.surface, Rgba8::from_hex(0x12161F));
        assert!(dark.is_dark && !dark.is_admin);
        assert!(dark.text_primary.contrast_ratio(dark.canvas) >= 4.5);
        assert!(dark.text_secondary.contrast_ratio(dark.surface) >= 4.5);

        let light = ThemePalette::daylight_light();
        assert_eq!(light.canvas, Rgba8::from_hex(0xF4F6FA));
        assert_eq!(light.surface, Rgba8::from_hex(0xFFFFFF));
        assert!(!light.is_dark && !light.is_admin);
        assert!(light.text_primary.contrast_ratio(light.canvas) >= 4.5);
        assert!(light.text_secondary.contrast_ratio(light.surface) >= 4.5);

        let admin_dark = ThemePalette::admin_overlay(true);
        assert_eq!(admin_dark.canvas, Rgba8::from_hex(0x120B1F));
        assert_eq!(admin_dark.accent_secondary, Rgba8::from_hex(0x7C3AED));
        assert_eq!(admin_dark.accent_primary, Rgba8::from_hex(0xA855F7));
        assert!(admin_dark.is_dark && admin_dark.is_admin);
        assert!(admin_dark.text_primary.contrast_ratio(admin_dark.canvas) >= 4.5);

        let admin_light = ThemePalette::admin_overlay(false);
        assert!(!admin_light.is_dark && admin_light.is_admin);
        assert!(admin_light.text_primary.contrast_ratio(admin_light.canvas) >= 4.5);

        assert_eq!(ThemeMode::default(), ThemeMode::Dark);
        assert_eq!(MotionPreset::default(), MotionPreset::FullMotion);
    }
}
