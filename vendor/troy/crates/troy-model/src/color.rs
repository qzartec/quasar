use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    #[must_use]
    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 255,
        }
    }

    #[must_use]
    pub const fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    #[must_use]
    pub fn relative_luminance(self) -> f32 {
        let r = srgb_to_linear(self.r as f32 / 255.0);
        let g = srgb_to_linear(self.g as f32 / 255.0);
        let b = srgb_to_linear(self.b as f32 / 255.0);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    #[must_use]
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let l1 = self.relative_luminance();
        let l2 = other.relative_luminance();
        let (bright, dark) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (bright + 0.05) / (dark + 0.05)
    }
}

const MAX_FINITE_CHROMA: f32 = 1.0;

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_chroma(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, MAX_FINITE_CHROMA)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_hue(v: f32) -> f32 {
    if v.is_finite() {
        v.rem_euclid(360.0)
    } else {
        0.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OklchColor {
    pub l: f32,
    pub c: f32,
    pub h: f32,
    pub a: f32,
}

impl OklchColor {
    #[must_use]
    pub fn new(l: f32, c: f32, h: f32, a: f32) -> Self {
        Self {
            l: sanitize_unit(l),
            c: sanitize_chroma(c),
            h: sanitize_hue(h),
            a: sanitize_unit(a),
        }
    }

    #[must_use]
    pub fn with_lightness(self, l: f32) -> Self {
        Self {
            l: sanitize_unit(l),
            ..self
        }
    }

    #[must_use]
    pub fn with_chroma(self, c: f32) -> Self {
        Self {
            c: sanitize_chroma(c),
            ..self
        }
    }

    #[must_use]
    pub fn with_hue_shift(self, delta_deg: f32) -> Self {
        let base = sanitize_hue(self.h);
        let delta = if delta_deg.is_finite() { delta_deg } else { 0.0 };
        Self {
            h: sanitize_hue(base + delta),
            ..self
        }
    }

    #[must_use]
    pub fn with_alpha(self, a: f32) -> Self {
        Self {
            a: sanitize_unit(a),
            ..self
        }
    }

    #[must_use]
    pub fn to_srgba8(self) -> Rgba8 {
        let l = sanitize_unit(self.l);
        let c = sanitize_chroma(self.c);
        let h_rad = sanitize_hue(self.h).to_radians();
        let alpha = sanitize_unit(self.a);
        let (sin_h, cos_h) = h_rad.sin_cos();

        let mut rgb = oklch_to_linear_rgb(l, c, cos_h, sin_h);
        if !in_srgb_gamut(rgb) {
            let mut lo = 0.0f32;
            let mut hi = c;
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

        let r = (linear_to_srgb(sanitize_unit(rgb[0])) * 255.0).round() as u8;
        let g = (linear_to_srgb(sanitize_unit(rgb[1])) * 255.0).round() as u8;
        let b = (linear_to_srgb(sanitize_unit(rgb[2])) * 255.0).round() as u8;
        let a = (alpha * 255.0).round() as u8;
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
    rgb.iter().all(|&v| v.is_finite() && (0.0..=1.0).contains(&v))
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

pub const TOP_LEVEL_HUES: &[f32] = &[
    249.0, 165.0, 348.0, 208.0, 132.0, 270.0, 183.0, 331.0, 228.0, 148.0,
];

#[must_use]
pub fn top_level_hue(index: usize) -> f32 {
    TOP_LEVEL_HUES[index % TOP_LEVEL_HUES.len()]
}

#[must_use]
pub fn child_hue(parent_hue: f32, child_index: usize, child_count: usize) -> f32 {
    let base_hue = sanitize_hue(parent_hue);
    let shift = if child_count <= 1 {
        6.0
    } else {
        let clamped_index = child_index.min(child_count - 1);
        let t = (clamped_index as f32 / (child_count - 1) as f32) * 2.0 - 1.0;
        let magnitude = 6.0 + 6.0 * t.abs();
        if t < 0.0 {
            -magnitude
        } else {
            magnitude
        }
    };
    sanitize_hue(base_hue + shift)
}

#[must_use]
pub fn folder_color(hue_deg: f32, depth: usize, dark_mode: bool) -> OklchColor {
    let step = depth.min(6) as f32;
    let lightness = if dark_mode { 0.665 + step * 0.013 } else { 0.555 + step * 0.016 };
    OklchColor::new(lightness, 0.185 - step * 0.006, hue_deg, 1.0)
}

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
        let Some((stem, ext)) = name.rsplit_once('.') else {
            return Self::Other;
        };
        if stem.is_empty() || ext.is_empty() || ext.len() > 8 {
            return Self::Other;
        }
        let mut lower = [0u8; 8];
        for (dst, &src) in lower.iter_mut().zip(ext.as_bytes()) {
            *dst = src.to_ascii_lowercase();
        }
        match &lower[..ext.len()] {
            b"png" | b"jpg" | b"jpeg" | b"gif" | b"webp" | b"heic" | b"svg" | b"avif" | b"bmp"
            | b"ico" | b"raw" | b"tif" | b"tiff" | b"psd" => Self::Image,
            b"mp4" | b"mov" | b"mkv" | b"avi" | b"webm" | b"wmv" | b"m4v" | b"flv" | b"mpeg" => {
                Self::Video
            }
            b"mp3" | b"wav" | b"flac" | b"m4a" | b"ogg" | b"aac" | b"opus" | b"wma" => Self::Audio,
            b"pdf" | b"doc" | b"docx" | b"txt" | b"xls" | b"xlsx" | b"ppt" | b"pptx" | b"rtf"
            | b"csv" | b"md" | b"epub" | b"odt" => Self::Document,
            b"zip" | b"7z" | b"rar" | b"tar" | b"gz" | b"xz" | b"bz2" | b"zst" | b"iso" | b"vhd"
            | b"vhdx" => Self::Archive,
            b"rs" | b"py" | b"js" | b"ts" | b"tsx" | b"jsx" | b"cs" | b"go" | b"cpp" | b"h"
            | b"c" | b"java" | b"css" | b"html" | b"json" | b"toml" | b"yaml" | b"yml" | b"xml"
            | b"sql" | b"ps1" | b"sh" => Self::Code,
            b"exe" | b"dll" | b"msi" | b"msix" | b"sys" | b"appx" | b"apk" | b"jar" | b"so"
            | b"dylib" => Self::Application,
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
            Self::Image => 144.0,
            Self::Video => 24.0,
            Self::Audio => 306.0,
            Self::Document => 260.0,
            Self::Archive => 102.0,
            Self::Code => 196.0,
            Self::Application => 350.0,
            Self::Other => 76.0,
        }
    }

    const fn chroma(self) -> f32 {
        match self {
            Self::Audio => 0.255,
            Self::Document | Self::Application => 0.245,
            Self::Video => 0.240,
            Self::Image => 0.235,
            Self::Archive => 0.215,
            Self::Code => 0.180,
            Self::Other => 0.135,
        }
    }
}

#[must_use]
pub fn file_color(depth: usize, dark_mode: bool) -> OklchColor {
    let step = depth.min(6) as f32;
    let lightness = if dark_mode { 0.77 + step * 0.008 } else { 0.645 + step * 0.01 };
    OklchColor::new(lightness, 0.135, 232.0, 1.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MotionPreset {
    #[default]
    FullMotion,
    Eco,
    Reduced,
}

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
    #[must_use]
    pub fn map_file_color(&self, category: FileCategory, depth: usize, index: usize) -> OklchColor {
        let base = file_color(depth, self.is_dark);
        let variation = [0.0, -0.075, 0.050, -0.040][index % 4];
        let l_bias = match category {
            FileCategory::Video => if self.is_dark { -0.17 } else { -0.13 },
            FileCategory::Archive => if self.is_dark { 0.11 } else { 0.14 },
            FileCategory::Image => -0.02,
            FileCategory::Code => if self.is_dark { 0.06 } else { 0.04 },
            FileCategory::Document => if self.is_dark { -0.19 } else { -0.15 },
            FileCategory::Audio => if self.is_dark { -0.15 } else { -0.12 },
            FileCategory::Application => 0.0,
            FileCategory::Other => if self.is_dark { -0.21 } else { -0.19 },
        };
        OklchColor::new(
            base.l + l_bias + variation,
            category.chroma(),
            category.hue(),
            1.0,
        )
    }

    #[must_use]
    pub fn grouped_color(&self, hue: f32) -> OklchColor {
        OklchColor::new(if self.is_dark { 0.71 } else { 0.56 }, 0.14, hue, 0.74)
    }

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

        let dark = Rgba8::rgb(5, 5, 5);
        assert!(dark.relative_luminance() > 0.0);
    }

    #[test]
    fn oklch_conversion_gamut_clamping_and_nan_inf_safety() {
        let black = OklchColor::new(0.0, 0.0, 0.0, 1.0).to_srgba8();
        assert_eq!(black, Rgba8::rgb(0, 0, 0));

        let white = OklchColor::new(1.0, 0.0, 0.0, 1.0).to_srgba8();
        assert_eq!(white, Rgba8::rgb(255, 255, 255));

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

        let non_finite = OklchColor {
            l: f32::NAN,
            c: f32::INFINITY,
            h: f32::NEG_INFINITY,
            a: f32::NAN,
        };
        assert_eq!(non_finite.to_srgba8(), Rgba8::rgba(0, 0, 0, 0));
        let sanitized = OklchColor::new(f32::NAN, f32::INFINITY, f32::NAN, f32::INFINITY)
            .with_hue_shift(f32::NAN);
        assert_eq!(sanitized.l, 0.0);
        assert_eq!(sanitized.c, 0.0);
        assert_eq!(sanitized.h, 0.0);
        assert_eq!(sanitized.a, 0.0);
    }

    #[test]
    fn hue_palette_and_inheritance_clamps_index() {
        assert!(!TOP_LEVEL_HUES.is_empty());
        assert_eq!(top_level_hue(0), TOP_LEVEL_HUES[0]);
        assert_eq!(top_level_hue(TOP_LEVEL_HUES.len()), TOP_LEVEL_HUES[0]);

        for &h in TOP_LEVEL_HUES {
            assert!(!(285.0..=320.0).contains(&h), "hue {h} collides with admin band");
        }

        let single = child_hue(200.0, 0, 1);
        assert!((single - 206.0).abs() < 1e-4);

        let first = child_hue(200.0, 0, 3);
        let mid = child_hue(200.0, 1, 3);
        let last = child_hue(200.0, 2, 3);
        let out_of_range = child_hue(200.0, 999, 3);
        assert!((first - 188.0).abs() < 1e-4);
        assert!((mid - 206.0).abs() < 1e-4);
        assert!((last - 212.0).abs() < 1e-4);
        assert!((out_of_range - 212.0).abs() < 1e-4);
        assert!((child_hue(f32::NAN, 0, 1) - 6.0).abs() < 1e-4);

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
            ("trailing.", FileCategory::Other),
        ] {
            assert_eq!(FileCategory::from_name(name), category);
            assert!(!category.label().is_empty());
            let dark = ThemePalette::obsidian_dark().map_file_color(category, 0, 0);
            let light = ThemePalette::daylight_light().map_file_color(category, 3, 1);
            assert_eq!(dark.h, light.h);
            assert!(!(25.0..=75.0).contains(&dark.h));
            assert!(dark.c >= 0.13 && light.c >= 0.13);
        }

        let srgb_to_oklab = |c: Rgba8| -> [f32; 3] {
            let rl = srgb_to_linear(c.r as f32 / 255.0);
            let gl = srgb_to_linear(c.g as f32 / 255.0);
            let bl = srgb_to_linear(c.b as f32 / 255.0);
            let l_ = (0.412_221_47 * rl + 0.536_332_55 * gl + 0.051_445_995 * bl).cbrt();
            let m_ = (0.211_903_5 * rl + 0.680_699_5 * gl + 0.107_396_96 * bl).cbrt();
            let s_ = (0.088_302_46 * rl + 0.281_718_84 * gl + 0.629_978_7 * bl).cbrt();
            [
                0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
                1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
                0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
            ]
        };
        let all_cats = [
            FileCategory::Video,
            FileCategory::Image,
            FileCategory::Audio,
            FileCategory::Archive,
            FileCategory::Document,
            FileCategory::Code,
            FileCategory::Application,
            FileCategory::Other,
        ];
        for pal in [ThemePalette::obsidian_dark(), ThemePalette::daylight_light()] {
            let labs: Vec<[f32; 3]> = all_cats
                .iter()
                .map(|&cat| srgb_to_oklab(pal.map_file_color(cat, 0, 0).to_srgba8()))
                .collect();
            for i in 0..labs.len() {
                for j in (i + 1)..labs.len() {
                    let dl = labs[i][0] - labs[j][0];
                    let da = labs[i][1] - labs[j][1];
                    let db = labs[i][2] - labs[j][2];
                    let de = (dl * dl + da * da + db * db).sqrt();
                    assert!(
                        de >= 0.16,
                        "categories {:?} and {:?} too close (dE={de:.3}, dark={})",
                        all_cats[i],
                        all_cats[j],
                        pal.is_dark
                    );
                }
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
        assert!(dark.grouped_color(200.0).a > 0.0);
        assert!(light.grouped_color(200.0).a > 0.0);
    }
}
