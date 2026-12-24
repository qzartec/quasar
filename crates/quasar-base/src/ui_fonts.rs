
use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

const FALLBACK: &str = "codebase-dejavu";
const CJK: &str = "qzartec-noto-sans-sc";
static CJK_BYTES: &[u8] = include_bytes!("../../../assets/fonts/NotoSansSC-Regular.otf");
#[cfg(any(test, feature = "test-support"))]
pub fn cjk_bytes() -> &'static [u8] {
    CJK_BYTES
}

pub fn definitions() -> FontDefinitions {
    let mut definitions = FontDefinitions::default();
    definitions.font_data.insert(
        FALLBACK.to_owned(),
        std::sync::Arc::new(FontData::from_static(include_bytes!(
            "../../../assets/fonts/DejaVuSans.ttf"
        ))),
    );
    definitions.font_data.insert(
        CJK.to_owned(),
        std::sync::Arc::new(FontData::from_static(CJK_BYTES)),
    );
    definitions.families.insert(
        FontFamily::Proportional,
        vec![FALLBACK.to_owned(), CJK.to_owned()],
    );
    definitions
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push(FALLBACK.to_owned());
    definitions
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push(CJK.to_owned());
    definitions
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(definitions());
}


