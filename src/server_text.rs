#[derive(Debug)]
pub(crate) struct Text(pub &'static str);

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(self.0))
    }
}

impl std::error::Error for Text {}
