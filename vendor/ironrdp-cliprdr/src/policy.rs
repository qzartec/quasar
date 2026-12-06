use crate::pdu::{ClipboardFormat, ClipboardFormatId as Id};

/// Local client's policy for the contents of the shared clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardPolicy {
    pub to_server: bool,
    pub from_server: bool,
    pub text: bool,
    pub images: bool,
    pub files: bool,
}

impl Default for ClipboardPolicy {
    fn default() -> Self {
        Self {
            to_server: true,
            from_server: true,
            text: true,
            images: true,
            files: true,
        }
    }
}

impl ClipboardPolicy {
    pub(crate) fn allows(&self, format: &ClipboardFormat) -> bool {
        if let Some(name) = format.name().map(|name| name.value()) {
            // Windows interprets registered formats by name. Do not accept
            // aliases that reuse an ID reserved for a built-in format.
            if !(0xc000..=0xffff).contains(&format.id().0) {
                return false;
            }
            return match name {
                "PNG" | "JFIF" | "GIF" => self.images,
                "FileGroupDescriptorW" | "Preferred DropEffect" => self.files,
                _ => false,
            };
        }
        match format.id() {
            Id::CF_TEXT | Id::CF_OEMTEXT | Id::CF_UNICODETEXT | Id::CF_LOCALE => self.text,
            Id::CF_BITMAP
            | Id::CF_DIB
            | Id::CF_DIBV5
            | Id::CF_TIFF
            | Id::CF_PALETTE
            | Id::CF_METAFILEPICT
            | Id::CF_ENHMETAFILE => self.images,
            _ => false,
        }
    }
}
