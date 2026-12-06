use crate::rdp_transport::{Link, Profile};

#[derive(Clone, Copy)]
pub(crate) enum GraphicsPreset {
    Bandwidth,
    Balanced,
    Quality,
}

impl GraphicsPreset {
    pub(crate) fn apply(self, profile: &mut Profile) {
        let (link, depth, lossy) = match self {
            Self::Bandwidth => (Link::Slow, 16, true),
            Self::Balanced => (Link::Adaptive, 32, false),
            Self::Quality => (Link::Fast, 32, false),
        };

        let quality = matches!(self, Self::Quality);
        let readable_text = !matches!(self, Self::Bandwidth);
        profile.link = link;
        profile.color_depth = depth;
        profile.lossy = lossy;
        profile.wallpaper = quality;
        profile.themes = readable_text;
        profile.font_smoothing = readable_text;
        profile.composition = quality;
        profile.window_drag = quality;
        profile.menu_animations = quality;
    }
}


