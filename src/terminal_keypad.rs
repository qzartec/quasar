
#[derive(Clone, Copy)]
pub struct Key {
    numeric: u8,
    application: u8,
}

impl Key {
    const fn new(numeric: u8, application: u8) -> Self {
        Self {
            numeric,
            application,
        }
    }

    pub fn bytes(self, application: bool) -> Vec<u8> {
        if application {
            vec![0x1b, b'O', self.application]
        } else {
            vec![self.numeric]
        }
    }

    pub fn physical_event(text: &str) -> Option<Self> {
        let [0, numeric] = text.as_bytes() else {
            return None;
        };
        let application = match *numeric {
            b'0'..=b'9' => b'p' + (*numeric - b'0'),
            b'.' => b'n',
            b',' => b'l',
            b'/' => b'o',
            b'*' => b'j',
            b'-' => b'm',
            b'+' => b'k',
            b'\r' => b'M',
            b'=' => b'X',
            _ => return None,
        };
        Some(Self::new(*numeric, application))
    }
}


