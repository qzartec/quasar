use anyhow::{bail, Context, Result};
use encoding_rs::{CoderResult, Decoder};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextEncoding {
    #[default]
    Utf8,
    Windows1251,
    Dos866,
    Koi8R,
    Windows1252,
}

impl TextEncoding {
    pub const ALL: [Self; 5] = [
        Self::Utf8,
        Self::Windows1251,
        Self::Dos866,
        Self::Koi8R,
        Self::Windows1252,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Windows1251 => "Windows-1251",
            Self::Dos866 => "CP866 (DOS)",
            Self::Koi8R => "KOI8-R",
            Self::Windows1252 => "Windows-1252",
        }
    }
    fn encoding(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Utf8 => encoding_rs::UTF_8,
            Self::Windows1251 => encoding_rs::WINDOWS_1251,
            Self::Dos866 => encoding_rs::IBM866,
            Self::Koi8R => encoding_rs::KOI8_R,
            Self::Windows1252 => encoding_rs::WINDOWS_1252,
        }
    }
}

pub struct Codec {
    pub source: TextEncoding,
    decoder: Decoder,
    finished: bool,
}

impl Codec {
    pub fn new(source: TextEncoding) -> Self {
        Self {
            source,
            decoder: source.encoding().new_decoder_without_bom_handling(),
            finished: false,
        }
    }
    pub fn decode(&mut self, bytes: &[u8], last: bool) -> Result<String> {
        if self.finished {
            return Ok(String::new());
        }
        let mut text = String::new();
        let mut consumed = 0;
        loop {
            let required = self
                .decoder
                .max_utf8_buffer_length(bytes.len() - consumed)
                .context(crate::i18n::text("msg.8a2c192dbca71ff6"))?
                .max(32);
            text.try_reserve(required)?;
            let (result, read, _) =
                self.decoder
                    .decode_to_string(&bytes[consumed..], &mut text, last);
            consumed += read;
            if result == CoderResult::InputEmpty {
                self.finished = last;
                break;
            }
        }
        Ok(text)
    }
    pub fn encode(&self, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        if self.source == TextEncoding::Utf8 {
            return Ok(Zeroizing::new(bytes.to_vec()));
        }
        let text = std::str::from_utf8(bytes).context(crate::i18n::text("msg.878646dd76ecce5a"))?;
        let (encoded, _, replaced) = self.source.encoding().encode(text);
        let encoded = Zeroizing::new(encoded.into_owned());
        if replaced {
            bail!(crate::tr_format!(
                "msg.726c180cb813eeb8",
                self.source.label()
            ));
        }
        Ok(encoded)
    }
}


