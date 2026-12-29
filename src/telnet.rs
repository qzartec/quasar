use anyhow::{bail, Result};

const IAC: u8 = 255;
const WILL: u8 = 251;
const WONT: u8 = 252;
const DO: u8 = 253;
const DONT: u8 = 254;
const BINARY: u8 = 0;
const ECHO: u8 = 1;
const SGA: u8 = 3;
const TTYPE: u8 = 24;
const NAWS: u8 = 31;



#[derive(Clone, Copy, Default)]
enum Q {
    #[default]
    No,
    Yes,
    WantNo(bool),
    WantYes(bool),
}

impl Q {
    fn enabled(self) -> bool {
        matches!(self, Self::Yes)
    }
    fn request(&mut self, enable: bool) -> Option<bool> {
        match (*self, enable) {
            (Self::No, true) => {
                *self = Self::WantYes(false);
                Some(true)
            }
            (Self::Yes, false) => {
                *self = Self::WantNo(false);
                Some(false)
            }
            (Self::WantNo(false), true) => {
                *self = Self::WantNo(true);
                None
            }
            (Self::WantNo(true), false) => {
                *self = Self::WantNo(false);
                None
            }
            (Self::WantYes(false), false) => {
                *self = Self::WantYes(true);
                None
            }
            (Self::WantYes(true), true) => {
                *self = Self::WantYes(false);
                None
            }
            _ => None,
        }
    }
    fn receive(&mut self, positive: bool, acceptable: bool) -> Option<bool> {
        if positive {
            match *self {
                Self::No if acceptable => {
                    *self = Self::Yes;
                    Some(true)
                }
                Self::No => Some(false),
                Self::Yes => None,
                Self::WantNo(false) => {
                    *self = Self::No;
                    None
                }
                Self::WantNo(true) | Self::WantYes(false) => {
                    *self = Self::Yes;
                    None
                }
                Self::WantYes(true) => {
                    *self = Self::WantNo(false);
                    Some(false)
                }
            }
        } else {
            match *self {
                Self::No => None,
                Self::Yes => {
                    *self = Self::No;
                    Some(false)
                }
                Self::WantNo(true) => {
                    *self = Self::WantYes(false);
                    Some(true)
                }
                Self::WantNo(false) | Self::WantYes(_) => {
                    *self = Self::No;
                    None
                }
            }
        }
    }
}

enum State {
    Data,
    Iac,
    Verb(u8),
    Sub {
        option: Option<u8>,
        bytes: Vec<u8>,
        escaped: bool,
    },
}

pub struct Decoder {
    state: State,
    local: [Q; 256],
    remote: [Q; 256],
    terminal: String,
    rows: u16,
    cols: u16,
    pending_cr: bool,
    server: bool,
    peer_size: Option<(u16, u16)>,
}

pub struct Decoded {
    pub display: Vec<u8>,
    pub response: Vec<u8>,
}

impl Decoder {
    pub fn new(terminal: String) -> Result<Self> {
        if terminal.is_empty()
            || terminal.len() > 80
            || !terminal.bytes().all(|b| b.is_ascii_graphic() && b != IAC)
        {
            bail!(crate::i18n::text("msg.acfca7e42f1361ec"));
        }
        Ok(Self {
            state: State::Data,
            local: [Q::No; 256],
            remote: [Q::No; 256],
            terminal,
            rows: 30,
            cols: 100,
            pending_cr: false,
            server: false,
            peer_size: None,
        })
    }

    pub fn for_server() -> Result<Self> {
        let mut decoder = Self::new("xterm-256color".into())?;
        decoder.server = true;
        Ok(decoder)
    }

    pub fn take_peer_size(&mut self) -> Option<(u16, u16)> {
        self.peer_size.take()
    }

    pub fn initial(&mut self) -> Vec<u8> {
        let mut bytes = Vec::new();
        let local: &[u8] = if self.server {
            &[BINARY, SGA, ECHO]
        } else {
            &[BINARY, SGA, TTYPE, NAWS]
        };
        let remote: &[u8] = if self.server {
            &[BINARY, SGA, NAWS]
        } else {
            &[BINARY, SGA, ECHO]
        };
        for &option in local {
            if let Some(positive) = self.local[option as usize].request(true) {
                bytes.extend([IAC, if positive { WILL } else { WONT }, option]);
            }
        }
        for &option in remote {
            if let Some(positive) = self.remote[option as usize].request(true) {
                bytes.extend([IAC, if positive { DO } else { DONT }, option]);
            }
        }
        bytes
    }

    pub fn remote_echo(&self) -> bool {
        self.remote[ECHO as usize].enabled()
    }

    fn data(&mut self, byte: u8, output: &mut Vec<u8>) {
        if self.remote[BINARY as usize].enabled() {
            if self.pending_cr {
                output.push(13);
                self.pending_cr = false;
            }
            output.push(byte);
            return;
        }
        if self.pending_cr {
            self.pending_cr = false;
            output.push(13);
            if byte == 0 {
                return;
            }
        }
        if byte == 13 {
            self.pending_cr = true;
        } else {
            output.push(byte);
        }
    }

    fn negotiate(&mut self, command: u8, option: u8, response: &mut Vec<u8>) {
        let before = self.local[NAWS as usize].enabled();
        let (local, positive) = match command {
            DO => (true, true),
            DONT => (true, false),
            WILL => (false, true),
            _ => (false, false),
        };
        let acceptable = match (self.server, local) {
            (true, true) => matches!(option, BINARY | SGA | ECHO),
            (true, false) => matches!(option, BINARY | SGA | NAWS),
            (false, true) => matches!(option, BINARY | SGA | TTYPE | NAWS),
            (false, false) => matches!(option, BINARY | SGA | ECHO),
        };
        let state = if local {
            &mut self.local[option as usize]
        } else {
            &mut self.remote[option as usize]
        };
        if let Some(positive) = state.receive(positive, acceptable) {
            response.extend([
                IAC,
                match (local, positive) {
                    (true, true) => WILL,
                    (true, false) => WONT,
                    (false, true) => DO,
                    (false, false) => DONT,
                },
                option,
            ]);
        }
        if !before && self.local[NAWS as usize].enabled() {
            response.extend(self.window());
        }
    }

    fn subnegotiation(&mut self, option: Option<u8>, bytes: &[u8], response: &mut Vec<u8>) {
        if self.server && option == Some(NAWS) && self.remote[NAWS as usize].enabled() {
            if let [w1, w2, h1, h2] = bytes {
                let cols = u16::from_be_bytes([*w1, *w2]);
                let rows = u16::from_be_bytes([*h1, *h2]);
                if rows != 0 && cols != 0 {
                    self.peer_size = Some((rows.min(500), cols.min(500)));
                }
            }
        }
        if option == Some(TTYPE) && bytes == [1] && self.local[TTYPE as usize].enabled() {
            response.extend([IAC, 250, TTYPE, 0]);
            response.extend(self.terminal.as_bytes());
            response.extend([IAC, 240]);
        }
    }

    pub fn receive(&mut self, input: &[u8]) -> Result<Decoded> {
        let mut display = Vec::with_capacity(input.len());
        let mut response = Vec::new();
        for &byte in input {
            match std::mem::replace(&mut self.state, State::Data) {
                State::Data => {
                    if byte == IAC {
                        self.state = State::Iac;
                    } else {
                        self.data(byte, &mut display);
                    }
                }
                State::Iac => match byte {
                    IAC => self.data(IAC, &mut display),
                    WILL | WONT | DO | DONT => self.state = State::Verb(byte),
                    250 => {
                        self.state = State::Sub {
                            option: None,
                            bytes: Vec::new(),
                            escaped: false,
                        }
                    }
                    247 if self.server => display.push(0x7f),
                    248 if self.server => display.push(0x15),
                    244 if self.server => display.push(0x03),
                    247 => display.extend(b"\x08 \x08"),
                    248 => display.extend(b"\r\x1b[2K"),
                    _ => {}
                },
                State::Verb(command) => self.negotiate(command, byte, &mut response),
                State::Sub {
                    mut option,
                    mut bytes,
                    mut escaped,
                } => {
                    if escaped {
                        if byte == 240 {
                            self.subnegotiation(option, &bytes, &mut response);
                            continue;
                        }
                        if byte != IAC {
                            self.state = State::Data;
                            continue;
                        }
                        if option.is_none() {
                            option = Some(IAC);
                        } else {
                            bytes.push(IAC);
                        }
                        escaped = false;
                    } else if byte == IAC {
                        escaped = true;
                    } else if option.is_none() {
                        option = Some(byte);
                    } else {
                        bytes.push(byte);
                    }
                    if bytes.len() > 4096 {
                        self.state = State::Data;
                        continue;
                    }
                    self.state = State::Sub {
                        option,
                        bytes,
                        escaped,
                    };
                }
            }
        }
        Ok(Decoded { display, response })
    }

    fn window(&self) -> Vec<u8> {
        let mut bytes = vec![IAC, 250, NAWS];
        for byte in self
            .cols
            .to_be_bytes()
            .into_iter()
            .chain(self.rows.to_be_bytes())
        {
            bytes.push(byte);
            if byte == IAC {
                bytes.push(IAC);
            }
        }
        bytes.extend([IAC, 240]);
        bytes
    }
    pub fn resize(&mut self, rows: u16, cols: u16) -> Vec<u8> {
        self.rows = rows;
        self.cols = cols;
        if self.local[NAWS as usize].enabled() {
            self.window()
        } else {
            Vec::new()
        }
    }
    pub fn finish(&mut self) -> Vec<u8> {
        if self.pending_cr {
            self.pending_cr = false;
            vec![13]
        } else {
            Vec::new()
        }
    }
    pub fn escape(data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(data.len());
        for &byte in data {
            bytes.push(byte);
            if byte == IAC {
                bytes.push(byte);
            }
        }
        bytes
    }
    pub fn keepalive() -> [u8; 2] {
        [IAC, 241]
    }
    pub fn break_signal() -> [u8; 2] {
        [IAC, 243]
    }
}


