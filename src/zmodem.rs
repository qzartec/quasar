use anyhow::{bail, ensure, Context, Result};
use eframe::egui;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::mpsc,
    thread,
    time::Instant,
};

pub const ZPAD: u8 = b'*';
pub const ZDLE: u8 = 0x18;
pub const ZBIN: u8 = b'A';
pub const ZHEX: u8 = b'B';
pub const ZBIN32: u8 = b'C';

pub const XON: u8 = 0x11;
pub const XOFF: u8 = 0x13;
pub const CR: u8 = 0x0D;
pub const LF: u8 = 0x0A;
pub const BS: u8 = 0x08;
pub const TELNET_ESC: u8 = 0x1D;

pub const ZCRCE: u8 = b'h';
pub const ZCRCG: u8 = b'i';
pub const ZCRCQ: u8 = b'j';
pub const ZCRCW: u8 = b'k';
pub const ZRUB0: u8 = b'l';
pub const ZRUB1: u8 = b'm';

pub const CANFDX: u8 = 0x01;
pub const CANOVIO: u8 = 0x02;
pub const CANFC32: u8 = 0x20;
pub const ESCCTL: u8 = 0x40;

pub const CANCEL_SEQUENCE: [u8; 10] = [ZDLE, ZDLE, ZDLE, ZDLE, ZDLE, BS, BS, BS, BS, BS];

pub const MAX_SUBPACKET_LEN: usize = 64 * 1024;
const SEND_SUBPACKET_SIZE: usize = 1024;
const TX_PREFETCH_CHUNKS: usize = 32;
const MAX_RETRIES: u8 = 10;

#[allow(dead_code)]
pub mod phrases {
    pub const OFFER_RECEIVE_TITLE: &str = "msg.771f0a96d360a6b6";
    pub const OFFER_SEND_TITLE: &str = "msg.22f21d363f73d0b6";
    pub const PROD_BADGE: &str = "PROD";
    pub const PROD_STEP1_CONFIRM: &str = "msg.a61025f8db20db22";
    pub const CHOOSE_FOLDER: &str = "msg.582804fbabc59b32";
    pub const CHOOSE_FILES: &str = "msg.0fb52ccfb8420bbf";
    pub const CANCEL: &str = "msg.8fbe9b75cbdfbfa6";
    pub const CLOSE: &str = "msg.a7a4033657e89fc9";
    pub const STATUS_ACTIVE: &str = "msg.f1212598edf10a29";
    pub const STATUS_COMPLETED: &str = "msg.9df8791e2f883072";
    pub const STATUS_CANCELLED: &str = "msg.0395a7e7657aa3a9";
    pub const STATUS_FAILED: &str = "msg.24e81faa7593303e";
    pub const POLICY_BLOCKED: &str = "msg.63777faa7831fa51";
    pub const PICKER_RECEIVE_TITLE: &str = "msg.0275358e128b5f7c";
    pub const PICKER_SEND_TITLE: &str = "msg.6faeae37b4819ec6";
    pub const INVALID_FILENAME: &str = "msg.10f5eb7057cd61eb";
    pub const FILE_ALREADY_EXISTS: &str = "msg.66d0169bf11d133b";
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0usize;
        while bit < 8 {
            if crc & 1 != 0 {
                crc = 0xEDB8_8320 ^ (crc >> 1);
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

pub fn crc16_update(mut crc: u16, byte: u8) -> u16 {
    crc ^= u16::from(byte) << 8;
    for _ in 0..8 {
        if crc & 0x8000 != 0 {
            crc = (crc << 1) ^ 0x1021;
        } else {
            crc <<= 1;
        }
    }
    crc
}

pub fn crc16_xmodem(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc = crc16_update(crc, byte);
    }
    crc
}

pub fn crc32_update(crc: u32, byte: u8) -> u32 {
    let index = ((crc ^ u32::from(byte)) & 0xFF) as usize;
    CRC32_TABLE[index] ^ (crc >> 8)
}

pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc = crc32_update(crc, byte);
    }
    !crc
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameType {
    Zrqinit = 0,
    Zrinit = 1,
    Zsinit = 2,
    Zack = 3,
    Zfile = 4,
    Zskip = 5,
    Znak = 6,
    Zabort = 7,
    Zfin = 8,
    Zrpos = 9,
    Zdata = 10,
    Zeof = 11,
    Zferr = 12,
    Zcrc = 13,
    Zchallenge = 14,
    Zcompl = 15,
    Zcan = 16,
    Zfreecnt = 17,
    Zcommand = 18,
    Zstderr = 19,
}

impl FrameType {
    pub fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            0 => Self::Zrqinit,
            1 => Self::Zrinit,
            2 => Self::Zsinit,
            3 => Self::Zack,
            4 => Self::Zfile,
            5 => Self::Zskip,
            6 => Self::Znak,
            7 => Self::Zabort,
            8 => Self::Zfin,
            9 => Self::Zrpos,
            10 => Self::Zdata,
            11 => Self::Zeof,
            12 => Self::Zferr,
            13 => Self::Zcrc,
            14 => Self::Zchallenge,
            15 => Self::Zcompl,
            16 => Self::Zcan,
            17 => Self::Zfreecnt,
            18 => Self::Zcommand,
            19 => Self::Zstderr,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderFormat {
    Hex,
    Bin16,
    Bin32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameEnd {
    Zcrce,
    Zcrcg,
    Zcrcq,
    Zcrcw,
}

impl FrameEnd {
    pub fn to_byte(self) -> u8 {
        match self {
            Self::Zcrce => ZCRCE,
            Self::Zcrcg => ZCRCG,
            Self::Zcrcq => ZCRCQ,
            Self::Zcrcw => ZCRCW,
        }
    }

    pub fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            ZCRCE => Self::Zcrce,
            ZCRCG => Self::Zcrcg,
            ZCRCQ => Self::Zcrcq,
            ZCRCW => Self::Zcrcw,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub format: HeaderFormat,
    pub frame_type: FrameType,
    pub params: [u8; 4],
}

impl Header {
    pub fn with_position(format: HeaderFormat, frame_type: FrameType, position: u32) -> Self {
        Self {
            format,
            frame_type,
            params: position.to_le_bytes(),
        }
    }

    pub fn with_flags(format: HeaderFormat, frame_type: FrameType, flags: [u8; 4]) -> Self {
        Self {
            format,
            frame_type,
            params: flags,
        }
    }

    pub fn position(&self) -> u32 {
        u32::from_le_bytes(self.params)
    }

    pub fn zf0(&self) -> u8 {
        self.params[3]
    }

    pub fn is_crc32(&self) -> bool {
        self.format == HeaderFormat::Bin32
    }

    pub fn encode(&self, options: EscapeOptions) -> Vec<u8> {
        let mut out = Vec::with_capacity(32);
        let raw = [
            self.frame_type as u8,
            self.params[0],
            self.params[1],
            self.params[2],
            self.params[3],
        ];
        match self.format {
            HeaderFormat::Hex => {
                out.extend_from_slice(&[ZPAD, ZPAD, ZDLE, ZHEX]);
                let crc = crc16_xmodem(&raw);
                for byte in raw {
                    push_hex_byte(&mut out, byte);
                }
                push_hex_byte(&mut out, (crc >> 8) as u8);
                push_hex_byte(&mut out, (crc & 0xFF) as u8);
                out.extend_from_slice(&[CR, LF]);
                if !matches!(self.frame_type, FrameType::Zfin | FrameType::Zack) {
                    out.push(XON);
                }
            }
            HeaderFormat::Bin16 => {
                out.extend_from_slice(&[ZPAD, ZDLE, ZBIN]);
                let crc = crc16_xmodem(&raw);
                let mut prev = 0u8;
                for byte in raw {
                    zdle_encode_byte(byte, prev, options, &mut out);
                    prev = byte;
                }
                let hi = (crc >> 8) as u8;
                let lo = (crc & 0xFF) as u8;
                zdle_encode_byte(hi, prev, options, &mut out);
                zdle_encode_byte(lo, hi, options, &mut out);
            }
            HeaderFormat::Bin32 => {
                out.extend_from_slice(&[ZPAD, ZDLE, ZBIN32]);
                let crc = crc32_ieee(&raw);
                let mut prev = 0u8;
                for byte in raw {
                    zdle_encode_byte(byte, prev, options, &mut out);
                    prev = byte;
                }
                for byte in crc.to_le_bytes() {
                    zdle_encode_byte(byte, prev, options, &mut out);
                    prev = byte;
                }
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EscapeOptions {
    pub escape_ctrl: bool,
    pub escape_openssh_tilde: bool,
    pub escape_telnet: bool,
}

impl Default for EscapeOptions {
    fn default() -> Self {
        Self {
            escape_ctrl: false,
            escape_openssh_tilde: true,
            escape_telnet: true,
        }
    }
}

pub fn zdle_encode_byte(byte: u8, prev_raw: u8, options: EscapeOptions, out: &mut Vec<u8>) {
    let low = byte & 0x7F;
    let must_escape = byte == ZDLE
        || matches!(low, 0x10 | 0x11 | 0x13)
        || (low == CR && ((prev_raw & 0x7F) == b'@' || options.escape_openssh_tilde))
        || (low == LF && options.escape_openssh_tilde)
        || (low == TELNET_ESC && options.escape_telnet)
        || (options.escape_ctrl && ((byte & 0x60) == 0 || byte == 0x7F || byte == 0xFF));

    if !must_escape {
        out.push(byte);
        return;
    }

    out.push(ZDLE);
    match byte {
        0x7F => out.push(ZRUB0),
        0xFF => out.push(ZRUB1),
        _ => out.push(byte ^ 0x40),
    }
}

pub fn encode_subpacket(
    data: &[u8],
    frame_end: FrameEnd,
    crc32: bool,
    options: EscapeOptions,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut prev = 0u8;
    for &byte in data {
        zdle_encode_byte(byte, prev, options, &mut out);
        prev = byte;
    }
    let end_byte = frame_end.to_byte();
    out.push(ZDLE);
    out.push(end_byte);
    if crc32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc = crc32_update(crc, byte);
        }
        crc = !crc32_update(crc, end_byte);
        let mut last = end_byte;
        for byte in crc.to_le_bytes() {
            zdle_encode_byte(byte, last, options, &mut out);
            last = byte;
        }
    } else {
        let mut crc = crc16_xmodem(data);
        crc = crc16_update(crc, end_byte);
        let hi = (crc >> 8) as u8;
        let lo = (crc & 0xFF) as u8;
        zdle_encode_byte(hi, end_byte, options, &mut out);
        zdle_encode_byte(lo, hi, options, &mut out);
    }
    if frame_end == FrameEnd::Zcrcw {
        out.push(XON);
    }
    out
}

fn push_hex_byte(out: &mut Vec<u8>, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(HEX[usize::from(byte >> 4)]);
    out.push(HEX[usize::from(byte & 0x0F)]);
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedItem {
    Header(Header),
    Subpacket {
        data: Vec<u8>,
        frame_end: FrameEnd,
    },
    OverAndOut,
    BadCrc,
    Cancelled,
}

enum DecoderState {
    Idle,
    GotPad,
    GotPadZdle,
    HexHeader {
        buf: [u8; 14],
        len: usize,
    },
    BinHeader {
        crc32: bool,
        buf: [u8; 9],
        len: usize,
        zdle: bool,
    },
    Subpacket {
        crc32: bool,
        data: Vec<u8>,
        zdle: bool,
        frame_end: Option<FrameEnd>,
        crc_buf: [u8; 4],
        crc_len: usize,
    },
}

pub struct FrameDecoder {
    state: DecoderState,
    can_count: u8,
    expect_oo: bool,
    oo_count: u8,
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self {
            state: DecoderState::Idle,
            can_count: 0,
            expect_oo: false,
            oo_count: 0,
        }
    }

    pub fn expect_subpacket(&mut self, crc32: bool) {
        self.expect_oo = false;
        self.oo_count = 0;
        self.can_count = 0;
        self.state = DecoderState::Subpacket {
            crc32,
            data: Vec::new(),
            zdle: false,
            frame_end: None,
            crc_buf: [0; 4],
            crc_len: 0,
        };
    }

    pub fn expect_over_and_out(&mut self) {
        self.expect_oo = true;
        self.oo_count = 0;
        self.can_count = 0;
        self.state = DecoderState::Idle;
    }

    pub fn reset(&mut self) {
        self.state = DecoderState::Idle;
        self.can_count = 0;
        self.expect_oo = false;
        self.oo_count = 0;
    }

    pub fn feed_byte(&mut self, byte: u8) -> Option<DecodedItem> {
        if byte == ZDLE {
            self.can_count = self.can_count.saturating_add(1);
            if self.can_count >= 5 {
                self.reset();
                return Some(DecodedItem::Cancelled);
            }
        } else {
            self.can_count = 0;
        }

        let current = std::mem::replace(&mut self.state, DecoderState::Idle);
        match current {
            DecoderState::Idle => {
                if self.expect_oo {
                    if byte == b'O' {
                        self.oo_count = self.oo_count.saturating_add(1);
                        if self.oo_count >= 2 {
                            self.reset();
                            return Some(DecodedItem::OverAndOut);
                        }
                        return None;
                    }
                    self.oo_count = 0;
                }
                if byte == ZPAD {
                    self.state = DecoderState::GotPad;
                }
                None
            }
            DecoderState::GotPad => {
                if byte == ZPAD {
                    self.state = DecoderState::GotPad;
                } else if byte == ZDLE {
                    self.state = DecoderState::GotPadZdle;
                }
                None
            }
            DecoderState::GotPadZdle => {
                match byte {
                    ZHEX => {
                        self.state = DecoderState::HexHeader {
                            buf: [0; 14],
                            len: 0,
                        };
                    }
                    ZBIN => {
                        self.state = DecoderState::BinHeader {
                            crc32: false,
                            buf: [0; 9],
                            len: 0,
                            zdle: false,
                        };
                    }
                    ZBIN32 => {
                        self.state = DecoderState::BinHeader {
                            crc32: true,
                            buf: [0; 9],
                            len: 0,
                            zdle: false,
                        };
                    }
                    ZPAD => {
                        self.state = DecoderState::GotPad;
                    }
                    ZDLE => {
                        self.state = DecoderState::GotPadZdle;
                    }
                    _ => {}
                }
                None
            }
            DecoderState::HexHeader { mut buf, mut len } => {
                let Some(nibble) = hex_nibble(byte) else {
                    if byte == ZPAD {
                        self.state = DecoderState::GotPad;
                    }
                    return Some(DecodedItem::BadCrc);
                };
                buf[len] = nibble;
                len += 1;
                if len < 14 {
                    self.state = DecoderState::HexHeader { buf, len };
                    return None;
                }
                let mut decoded = [0u8; 7];
                for i in 0..7 {
                    decoded[i] = (buf[i * 2] << 4) | buf[i * 2 + 1];
                }
                let expected = u16::from_be_bytes([decoded[5], decoded[6]]);
                if crc16_xmodem(&decoded[..5]) != expected {
                    return Some(DecodedItem::BadCrc);
                }
                let Some(frame_type) = FrameType::from_byte(decoded[0]) else {
                    return Some(DecodedItem::BadCrc);
                };
                Some(DecodedItem::Header(Header {
                    format: HeaderFormat::Hex,
                    frame_type,
                    params: [decoded[1], decoded[2], decoded[3], decoded[4]],
                }))
            }
            DecoderState::BinHeader {
                crc32,
                mut buf,
                mut len,
                zdle,
            } => {
                let needed = if crc32 { 9 } else { 7 };
                if !zdle {
                    if matches!(byte & 0x7F, XON | XOFF) {
                        self.state = DecoderState::BinHeader {
                            crc32,
                            buf,
                            len,
                            zdle: false,
                        };
                        return None;
                    }
                    if byte == ZDLE {
                        self.state = DecoderState::BinHeader {
                            crc32,
                            buf,
                            len,
                            zdle: true,
                        };
                        return None;
                    }
                    buf[len] = byte;
                    len += 1;
                } else {
                    let Some(unescaped) = zdle_unescape_data(byte) else {
                        return Some(DecodedItem::BadCrc);
                    };
                    buf[len] = unescaped;
                    len += 1;
                }
                if len < needed {
                    self.state = DecoderState::BinHeader {
                        crc32,
                        buf,
                        len,
                        zdle: false,
                    };
                    return None;
                }
                let crc_ok = if crc32 {
                    let expected = u32::from_le_bytes([buf[5], buf[6], buf[7], buf[8]]);
                    crc32_ieee(&buf[..5]) == expected
                } else {
                    let expected = u16::from_be_bytes([buf[5], buf[6]]);
                    crc16_xmodem(&buf[..5]) == expected
                };
                if !crc_ok {
                    return Some(DecodedItem::BadCrc);
                }
                let Some(frame_type) = FrameType::from_byte(buf[0]) else {
                    return Some(DecodedItem::BadCrc);
                };
                Some(DecodedItem::Header(Header {
                    format: if crc32 {
                        HeaderFormat::Bin32
                    } else {
                        HeaderFormat::Bin16
                    },
                    frame_type,
                    params: [buf[1], buf[2], buf[3], buf[4]],
                }))
            }
            DecoderState::Subpacket {
                crc32,
                mut data,
                zdle,
                mut frame_end,
                mut crc_buf,
                mut crc_len,
            } => {
                if let Some(end_kind) = frame_end {
                    let needed = if crc32 { 4 } else { 2 };
                    if !zdle {
                        if matches!(byte & 0x7F, XON | XOFF) {
                            self.state = DecoderState::Subpacket {
                                crc32,
                                data,
                                zdle: false,
                                frame_end: Some(end_kind),
                                crc_buf,
                                crc_len,
                            };
                            return None;
                        }
                        if byte == ZDLE {
                            self.state = DecoderState::Subpacket {
                                crc32,
                                data,
                                zdle: true,
                                frame_end: Some(end_kind),
                                crc_buf,
                                crc_len,
                            };
                            return None;
                        }
                        crc_buf[crc_len] = byte;
                        crc_len += 1;
                    } else {
                        let Some(unescaped) = zdle_unescape_data(byte) else {
                            return Some(DecodedItem::BadCrc);
                        };
                        crc_buf[crc_len] = unescaped;
                        crc_len += 1;
                    }
                    if crc_len < needed {
                        self.state = DecoderState::Subpacket {
                            crc32,
                            data,
                            zdle: false,
                            frame_end: Some(end_kind),
                            crc_buf,
                            crc_len,
                        };
                        return None;
                    }
                    let end_byte = end_kind.to_byte();
                    let crc_ok = if crc32 {
                        let mut crc = 0xFFFF_FFFFu32;
                        for &b in &data {
                            crc = crc32_update(crc, b);
                        }
                        crc = !crc32_update(crc, end_byte);
                        crc == u32::from_le_bytes(crc_buf)
                    } else {
                        let crc = crc16_update(crc16_xmodem(&data), end_byte);
                        crc == u16::from_be_bytes([crc_buf[0], crc_buf[1]])
                    };
                    if !crc_ok {
                        return Some(DecodedItem::BadCrc);
                    }
                    return Some(DecodedItem::Subpacket {
                        data,
                        frame_end: end_kind,
                    });
                }

                if !zdle {
                    if matches!(byte & 0x7F, XON | XOFF) {
                        self.state = DecoderState::Subpacket {
                            crc32,
                            data,
                            zdle: false,
                            frame_end: None,
                            crc_buf,
                            crc_len,
                        };
                        return None;
                    }
                    if byte == ZDLE {
                        self.state = DecoderState::Subpacket {
                            crc32,
                            data,
                            zdle: true,
                            frame_end: None,
                            crc_buf,
                            crc_len,
                        };
                        return None;
                    }
                    if data.len() >= MAX_SUBPACKET_LEN {
                        return Some(DecodedItem::BadCrc);
                    }
                    data.push(byte);
                } else if let Some(end_kind) = FrameEnd::from_byte(byte) {
                    frame_end = Some(end_kind);
                } else if let Some(unescaped) = zdle_unescape_data(byte) {
                    if data.len() >= MAX_SUBPACKET_LEN {
                        return Some(DecodedItem::BadCrc);
                    }
                    data.push(unescaped);
                } else {
                    return Some(DecodedItem::BadCrc);
                }
                self.state = DecoderState::Subpacket {
                    crc32,
                    data,
                    zdle: false,
                    frame_end,
                    crc_buf,
                    crc_len,
                };
                None
            }
        }
    }
}

fn zdle_unescape_data(byte: u8) -> Option<u8> {
    match byte {
        ZRUB0 => Some(0x7F),
        ZRUB1 => Some(0xFF),
        value if (value & 0x60) == 0x40 => Some(value ^ 0x40),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZmodemDirection {
    Receive,
    Send,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZmodemOffer {
    pub direction: ZmodemDirection,
    pub initial_bytes: Vec<u8>,
}

pub fn is_allowed_by_policy(kind: crate::terminal_io::Kind) -> bool {
    let policy = crate::enterprise_policy::current();
    let transport_ok = match kind {
        crate::terminal_io::Kind::Telnet => policy.allow_telnet,
        crate::terminal_io::Kind::Serial => policy.allow_serial,
        crate::terminal_io::Kind::Pty
        | crate::terminal_io::Kind::Tcp
        | crate::terminal_io::Kind::NamedPipe => true,
    };
    transport_ok && (policy.allow_sftp || policy.allow_scp)
}

pub fn sanitize_filename(raw: &str) -> Result<String> {
    if raw.is_empty() || raw.len() > 255 {
        bail!("{}", crate::i18n::text(phrases::INVALID_FILENAME));
    }
    if raw == "." || raw == ".." || raw.contains("..") {
        bail!("{}", crate::i18n::text(phrases::INVALID_FILENAME));
    }
    if raw.ends_with('.') || raw.ends_with(' ') || raw.starts_with(' ') {
        bail!("{}", crate::i18n::text(phrases::INVALID_FILENAME));
    }
    for ch in raw.chars() {
        if ch.is_control()
            || matches!(
                ch,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            )
        {
            bail!("{}", crate::i18n::text(phrases::INVALID_FILENAME));
        }
    }
    let path = Path::new(raw);
    let mut components = path.components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(name)), None) if name == OsStr::new(raw) => {}
        _ => bail!("{}", crate::i18n::text(phrases::INVALID_FILENAME)),
    }
    if path.file_name() != Some(OsStr::new(raw)) {
        bail!("{}", crate::i18n::text(phrases::INVALID_FILENAME));
    }
    if crate::transfer_stage::staging_name(raw) {
        bail!("{}", crate::i18n::text(phrases::INVALID_FILENAME));
    }
    let stem = raw.split('.').next().unwrap_or(raw).trim_end();
    if is_windows_reserved_device_name(stem) {
        bail!("{}", crate::i18n::text(phrases::INVALID_FILENAME));
    }
    Ok(raw.to_owned())
}

pub fn is_windows_reserved_device_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZFileInfo {
    pub raw_name: String,
    pub size: Option<u64>,
    pub mtime: Option<u64>,
    pub files_remaining: Option<usize>,
    pub total_bytes: Option<u64>,
}

pub fn parse_zfile_info(payload: &[u8]) -> Result<ZFileInfo> {
    let nul_pos = payload
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(payload.len());
    let raw_name = std::str::from_utf8(&payload[..nul_pos])
        .with_context(|| crate::i18n::text(phrases::INVALID_FILENAME).to_owned())?
        .to_owned();
    let rest = if nul_pos < payload.len() {
        let after = &payload[nul_pos + 1..];
        let end = after.iter().position(|&b| b == 0).unwrap_or(after.len());
        std::str::from_utf8(&after[..end]).unwrap_or("")
    } else {
        ""
    };
    let mut parts = rest.split_whitespace();
    let size = parts.next().and_then(|s| s.parse::<u64>().ok());
    let mtime = parts.next().and_then(|s| u64::from_str_radix(s, 8).ok());
    let _mode = parts.next();
    let _serial = parts.next();
    let files_remaining = parts.next().and_then(|s| s.parse::<usize>().ok());
    let total_bytes = parts.next().and_then(|s| s.parse::<u64>().ok());
    Ok(ZFileInfo {
        raw_name,
        size,
        mtime,
        files_remaining,
        total_bytes,
    })
}

fn wrapping_zmodem_offset(offset: u64) -> u32 {
    (offset & 0xFFFF_FFFF) as u32
}

fn resume_part_token(file_name: &str, expected_size: Option<u64>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(file_name.as_bytes());
    hasher.update(b"\0");
    if let Some(size) = expected_size {
        hasher.update(size.to_le_bytes());
    }
    let hex = sha256_hex(&hasher.finalize());
    hex.chars().take(32).collect()
}

fn sha256_hex(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedFile {
    pub path: PathBuf,
    pub file_name: String,
    pub bytes: u64,
    pub sha256_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedFile {
    pub raw_name: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferState {
    Active,
    Completed,
    Cancelled,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct TransferProgress {
    pub direction: ZmodemDirection,
    pub current_file: String,
    pub file_bytes: u64,
    pub file_total: Option<u64>,
    pub total_bytes: u64,
    pub files_completed: usize,
    pub files_total: Option<usize>,
    pub speed_bytes_per_sec: f64,
    pub started_at: Instant,
}

impl TransferProgress {
    fn new(direction: ZmodemDirection, files_total: Option<usize>) -> Self {
        Self {
            direction,
            current_file: String::new(),
            file_bytes: 0,
            file_total: None,
            total_bytes: 0,
            files_completed: 0,
            files_total,
            speed_bytes_per_sec: 0.0,
            started_at: Instant::now(),
        }
    }

    fn update_speed(&mut self) {
        let elapsed = self.started_at.elapsed().as_secs_f64();
        if elapsed > 0.001 {
            self.speed_bytes_per_sec = self.total_bytes as f64 / elapsed;
        }
    }
}

struct ActiveReceiveMeta {
    offset: u64,
    expected_size: Option<u64>,
    hasher: Sha256,
}

struct WorkerRxFile {
    file_name: String,
    dest_path: PathBuf,
    part_path: PathBuf,
    file: File,
}

enum RxDiskOp {
    Open {
        file_name: String,
        expected_size: Option<u64>,
        token: String,
    },
    Write(Vec<u8>),
    Finalize {
        offset: u64,
        expected_size: Option<u64>,
        sha256_hex: String,
    },
    Cleanup,
    PreserveAndShutdown,
    Shutdown,
}

enum RxDiskEvent {
    Opened {
        file_name: String,
        expected_size: Option<u64>,
        resume_offset: u64,
        resume_hasher: Sha256,
        worker_thread: thread::ThreadId,
    },
    Rejected {
        raw_name: String,
        reason: String,
    },
    Finalized(CompletedFile),
    Error(String),
}

fn open_existing_part_for_resume(
    part_path: &Path,
    expected_size: Option<u64>,
) -> Option<(File, u64, Sha256)> {
    let meta = std::fs::symlink_metadata(part_path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let existing_len = meta.len();
    if existing_len == 0 {
        return None;
    }
    if let Some(expected) = expected_size {
        if existing_len > expected {
            return None;
        }
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(part_path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
                total = total.saturating_add(n as u64);
            }
            Err(_) => return None,
        }
    }
    if file.seek(SeekFrom::End(0)).is_err() {
        return None;
    }
    Some((file, total, hasher))
}

fn spawn_rx_disk_worker(target_dir: PathBuf) -> Result<(mpsc::Sender<RxDiskOp>, mpsc::Receiver<RxDiskEvent>)> {
    let (op_tx, op_rx) = mpsc::channel::<RxDiskOp>();
    let (ev_tx, ev_rx) = mpsc::channel::<RxDiskEvent>();
    thread::Builder::new()
        .name("zmodem-rx-io".into())
        .spawn(move || {
            let dir_result = std::fs::canonicalize(&target_dir)
                .map_err(|error| format!("{error:#}"))
                .and_then(|canonical| {
                    if canonical.is_dir() {
                        Ok(canonical)
                    } else {
                        Err(crate::i18n::text("msg.f51acbd03c65b253").to_owned())
                    }
                });
            let canonical_dir = match dir_result {
                Ok(dir) => Some(dir),
                Err(reason) => {
                    let _ = ev_tx.send(RxDiskEvent::Error(reason));
                    crate::ui_widgets::wake_ui();
                    None
                }
            };
            let mut active: Option<WorkerRxFile> = None;
            let mut preserve_on_exit = false;
            let cleanup_active = |active: &mut Option<WorkerRxFile>| {
                if let Some(current) = active.take() {
                    drop(current.file);
                    let _ = crate::transfer_stage::remove_local(&current.part_path);
                }
            };
            let preserve_active = |active: &mut Option<WorkerRxFile>| {
                if let Some(mut current) = active.take() {
                    let _ = current.file.flush();
                    drop(current.file);
                }
            };
            while let Ok(op) = op_rx.recv() {
                match op {
                    RxDiskOp::Open {
                        file_name,
                        expected_size,
                        token,
                    } => {
                        cleanup_active(&mut active);
                        let Some(dir) = canonical_dir.as_ref() else {
                            continue;
                        };
                        let dest_path = dir.join(&file_name);
                        if crate::transfer_stage::require_new_local_destination(&dest_path, false)
                            .is_err()
                        {
                            let _ = ev_tx.send(RxDiskEvent::Rejected {
                                raw_name: file_name,
                                reason: crate::i18n::text(phrases::FILE_ALREADY_EXISTS).into(),
                            });
                            crate::ui_widgets::wake_ui();
                            continue;
                        }
                        let part_path = dir.join(format!(".codebase-{token}.part"));
                        if let Some((file, resume_offset, resume_hasher)) =
                            open_existing_part_for_resume(&part_path, expected_size)
                        {
                            active = Some(WorkerRxFile {
                                file_name: file_name.clone(),
                                dest_path,
                                part_path,
                                file,
                            });
                            let _ = ev_tx.send(RxDiskEvent::Opened {
                                file_name,
                                expected_size,
                                resume_offset,
                                resume_hasher,
                                worker_thread: thread::current().id(),
                            });
                            crate::ui_widgets::wake_ui();
                            continue;
                        }
                        let _ = crate::transfer_stage::remove_local(&part_path);
                        match crate::transfer_stage::open_local(&part_path, true) {
                            Ok(file) => {
                                active = Some(WorkerRxFile {
                                    file_name: file_name.clone(),
                                    dest_path,
                                    part_path,
                                    file,
                                });
                                let _ = ev_tx.send(RxDiskEvent::Opened {
                                    file_name,
                                    expected_size,
                                    resume_offset: 0,
                                    resume_hasher: Sha256::new(),
                                    worker_thread: thread::current().id(),
                                });
                                crate::ui_widgets::wake_ui();
                            }
                            Err(error) => {
                                let _ = ev_tx.send(RxDiskEvent::Error(format!("{error:#}")));
                                crate::ui_widgets::wake_ui();
                            }
                        }
                    }
                    RxDiskOp::Write(data) => {
                        if let Some(current) = &mut active {
                            if let Err(error) = current.file.write_all(&data) {
                                cleanup_active(&mut active);
                                let _ = ev_tx.send(RxDiskEvent::Error(format!("{error:#}")));
                                crate::ui_widgets::wake_ui();
                            }
                        }
                    }
                    RxDiskOp::Finalize {
                        offset,
                        expected_size,
                        sha256_hex,
                    } => {
                        let Some(mut current) = active.take() else {
                            continue;
                        };
                        let flush_res = current
                            .file
                            .flush()
                            .and_then(|_| current.file.sync_all());
                        drop(current.file);
                        if let Err(error) = flush_res {
                            let _ = crate::transfer_stage::remove_local(&current.part_path);
                            let _ = ev_tx.send(RxDiskEvent::Error(format!("{error:#}")));
                            crate::ui_widgets::wake_ui();
                            continue;
                        }
                        if let Some(expected) = expected_size {
                            if offset != expected {
                                let _ = crate::transfer_stage::remove_local(&current.part_path);
                                let _ = ev_tx.send(RxDiskEvent::Error(
                                    crate::i18n::text("msg.7f0fb81d008c949e").to_owned(),
                                ));
                                crate::ui_widgets::wake_ui();
                                continue;
                            }
                        }
                        if let Err(error) = crate::transfer_stage::publish_local(
                            &current.part_path,
                            &current.dest_path,
                            false,
                        ) {
                            let _ = crate::transfer_stage::remove_local(&current.part_path);
                            let _ = ev_tx.send(RxDiskEvent::Error(format!("{error:#}")));
                            crate::ui_widgets::wake_ui();
                            continue;
                        }
                        let _ = ev_tx.send(RxDiskEvent::Finalized(CompletedFile {
                            path: current.dest_path,
                            file_name: current.file_name,
                            bytes: offset,
                            sha256_hex,
                        }));
                        crate::ui_widgets::wake_ui();
                    }
                    RxDiskOp::Cleanup => {
                        cleanup_active(&mut active);
                    }
                    RxDiskOp::PreserveAndShutdown => {
                        preserve_active(&mut active);
                        preserve_on_exit = true;
                        break;
                    }
                    RxDiskOp::Shutdown => {
                        cleanup_active(&mut active);
                        break;
                    }
                }
            }
            if !preserve_on_exit {
                cleanup_active(&mut active);
            }
        })?;
    Ok((op_tx, ev_rx))
}

enum ReceivePhase {
    WaitFile,
    ExpectZsinitSubpacket,
    ExpectZfileSubpacket,
    OpeningFile,
    WaitDataHeader,
    ReceivingData { crc32: bool },
    FinalizingFile,
    WaitOverAndOut,
    Done,
}

pub struct ZmodemReceiver {
    escape: EscapeOptions,
    decoder: FrameDecoder,
    phase: ReceivePhase,
    state: TransferState,
    active: Option<ActiveReceiveMeta>,
    disk_tx: mpsc::Sender<RxDiskOp>,
    disk_rx: mpsc::Receiver<RxDiskEvent>,
    
    outgoing: Vec<u8>,
    retries: u8,
    completed: Vec<CompletedFile>,
    rejected: Vec<RejectedFile>,
    progress: TransferProgress,
}

impl ZmodemReceiver {
    pub fn new(target_dir: PathBuf, escape: EscapeOptions) -> Result<Self> {
        let (disk_tx, disk_rx) = spawn_rx_disk_worker(target_dir)?;
        let mut receiver = Self {
            escape,
            decoder: FrameDecoder::new(),
            phase: ReceivePhase::WaitFile,
            state: TransferState::Active,
            active: None,
            disk_tx,
            disk_rx,
            
            outgoing: Vec::new(),
            retries: 0,
            completed: Vec::new(),
            rejected: Vec::new(),
            progress: TransferProgress::new(ZmodemDirection::Receive, None),
        };
        receiver.emit_zrinit();
        Ok(receiver)
    }

    pub fn state(&self) -> &TransferState {
        &self.state
    }

    pub fn progress(&self) -> &TransferProgress {
        &self.progress
    }

    pub fn completed_files(&self) -> &[CompletedFile] {
        &self.completed
    }

    pub fn rejected_files(&self) -> &[RejectedFile] {
        &self.rejected
    }

    pub fn poll_io(&mut self) {
        while let Ok(event) = self.disk_rx.try_recv() {
            self.apply_disk_event(event);
        }
    }

    fn apply_disk_event(&mut self, event: RxDiskEvent) {
        match event {
            RxDiskEvent::Opened {
                file_name,
                expected_size,
                resume_offset,
                resume_hasher,
                worker_thread,
            } => {
                
                #[cfg(not(test))]
                let _ = worker_thread;
                if matches!(self.state, TransferState::Active)
                    && matches!(self.phase, ReceivePhase::OpeningFile)
                {
                    self.progress.current_file = file_name;
                    self.progress.file_bytes = resume_offset;
                    self.progress.file_total = expected_size;
                    self.active = Some(ActiveReceiveMeta {
                        offset: resume_offset,
                        expected_size,
                        hasher: resume_hasher,
                    });
                    self.phase = ReceivePhase::WaitDataHeader;
                    self.emit_zrpos(resume_offset);
                }
            }
            RxDiskEvent::Rejected { raw_name, reason } => {
                if matches!(self.state, TransferState::Active)
                    && matches!(self.phase, ReceivePhase::OpeningFile)
                {
                    self.rejected.push(RejectedFile { raw_name, reason });
                    self.phase = ReceivePhase::WaitFile;
                    self.emit_zskip();
                }
            }
            RxDiskEvent::Finalized(completed) => {
                if matches!(self.state, TransferState::Active)
                    && matches!(self.phase, ReceivePhase::FinalizingFile)
                {
                    self.completed.push(completed);
                    self.progress.files_completed = self.completed.len();
                    self.progress.update_speed();
                    self.phase = ReceivePhase::WaitFile;
                    self.emit_zrinit();
                }
            }
            RxDiskEvent::Error(reason) => {
                if matches!(self.state, TransferState::Active) {
                    self.fail(reason);
                }
            }
        }
    }

    

    pub fn take_outgoing(&mut self) -> Vec<u8> {
        self.poll_io();
        std::mem::take(&mut self.outgoing)
    }

    pub fn cancel(&mut self) {
        self.cleanup_active_part();
        self.phase = ReceivePhase::Done;
        self.state = TransferState::Cancelled;
        self.outgoing.extend_from_slice(&CANCEL_SEQUENCE);
    }

    pub fn disconnect_preserving_part(&mut self) {
        if matches!(self.state, TransferState::Active) {
            self.active = None;
            let _ = self.disk_tx.send(RxDiskOp::PreserveAndShutdown);
            self.phase = ReceivePhase::Done;
            self.state = TransferState::Failed("connection closed".into());
        }
    }

    

    pub fn feed_returning_remainder<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        self.poll_io();
        for (index, &byte) in bytes.iter().enumerate() {
            if !matches!(self.state, TransferState::Active) {
                return &bytes[index..];
            }
            if let Some(item) = self.decoder.feed_byte(byte) {
                self.handle_item(item);
                if !matches!(self.state, TransferState::Active) {
                    return &bytes[index + 1..];
                }
            }
        }
        self.poll_io();
        &[]
    }

    fn emit_zrinit(&mut self) {
        let mut zf0 = CANFDX | CANOVIO | CANFC32;
        if self.escape.escape_ctrl {
            zf0 |= ESCCTL;
        }
        let header = Header::with_flags(HeaderFormat::Hex, FrameType::Zrinit, [0, 0, 0, zf0]);
        self.outgoing.extend_from_slice(&header.encode(self.escape));
    }

    fn emit_zrpos(&mut self, offset: u64) {
        let pos = wrapping_zmodem_offset(offset);
        let header = Header::with_position(HeaderFormat::Hex, FrameType::Zrpos, pos);
        self.outgoing.extend_from_slice(&header.encode(self.escape));
    }

    fn emit_zack(&mut self, offset: u64) {
        let pos = wrapping_zmodem_offset(offset);
        let header = Header::with_position(HeaderFormat::Hex, FrameType::Zack, pos);
        self.outgoing.extend_from_slice(&header.encode(self.escape));
    }

    fn emit_zskip(&mut self) {
        let header = Header::with_position(HeaderFormat::Hex, FrameType::Zskip, 0);
        self.outgoing.extend_from_slice(&header.encode(self.escape));
    }

    fn emit_znak(&mut self) {
        let header = Header::with_position(HeaderFormat::Hex, FrameType::Znak, 0);
        self.outgoing.extend_from_slice(&header.encode(self.escape));
    }

    fn emit_zfin(&mut self) {
        let header = Header::with_position(HeaderFormat::Hex, FrameType::Zfin, 0);
        self.outgoing.extend_from_slice(&header.encode(self.escape));
    }

    fn cleanup_active_part(&mut self) {
        self.active = None;
        let _ = self.disk_tx.send(RxDiskOp::Cleanup);
    }

    fn fail(&mut self, reason: String) {
        self.cleanup_active_part();
        self.phase = ReceivePhase::Done;
        self.state = TransferState::Failed(reason);
        self.outgoing.extend_from_slice(&CANCEL_SEQUENCE);
    }

    fn handle_item(&mut self, item: DecodedItem) {
        match item {
            DecodedItem::Cancelled => {
                self.cleanup_active_part();
                self.phase = ReceivePhase::Done;
                self.state = TransferState::Cancelled;
            }
            DecodedItem::OverAndOut => {
                if matches!(self.phase, ReceivePhase::WaitOverAndOut) {
                    self.phase = ReceivePhase::Done;
                    self.state = TransferState::Completed;
                }
            }
            DecodedItem::BadCrc => {
                self.retries = self.retries.saturating_add(1);
                if self.retries > MAX_RETRIES {
                    self.fail("ZMODEM CRC retry limit exceeded".into());
                    return;
                }
                match self.phase {
                    ReceivePhase::ReceivingData { .. } | ReceivePhase::WaitDataHeader => {
                        let offset = self.active.as_ref().map_or(0, |a| a.offset);
                        self.phase = ReceivePhase::WaitDataHeader;
                        self.emit_zrpos(offset);
                    }
                    _ => {
                        self.phase = ReceivePhase::WaitFile;
                        self.emit_znak();
                    }
                }
            }
            DecodedItem::Header(header) => self.handle_header(header),
            DecodedItem::Subpacket { data, frame_end } => self.handle_subpacket(data, frame_end),
        }
    }

    fn handle_header(&mut self, header: Header) {
        self.retries = 0;
        match header.frame_type {
            FrameType::Zcan | FrameType::Zabort => {
                self.cleanup_active_part();
                self.phase = ReceivePhase::Done;
                self.state = TransferState::Cancelled;
            }
            FrameType::Zrqinit => {
                self.phase = ReceivePhase::WaitFile;
                self.emit_zrinit();
            }
            FrameType::Zsinit => {
                self.phase = ReceivePhase::ExpectZsinitSubpacket;
                self.decoder.expect_subpacket(header.is_crc32());
            }
            FrameType::Zfile => {
                self.cleanup_active_part();
                self.phase = ReceivePhase::ExpectZfileSubpacket;
                self.decoder.expect_subpacket(header.is_crc32());
            }
            FrameType::Zdata => {
                let Some(active) = &self.active else {
                    self.emit_zskip();
                    self.phase = ReceivePhase::WaitFile;
                    return;
                };
                if header.position() != wrapping_zmodem_offset(active.offset) {
                    let offset = active.offset;
                    self.phase = ReceivePhase::WaitDataHeader;
                    self.emit_zrpos(offset);
                    return;
                }
                let crc32 = header.is_crc32();
                self.phase = ReceivePhase::ReceivingData { crc32 };
                self.decoder.expect_subpacket(crc32);
            }
            FrameType::Zeof => {
                let Some(active) = self.active.as_ref() else {
                    self.emit_zrinit();
                    self.phase = ReceivePhase::WaitFile;
                    return;
                };
                if header.position() != wrapping_zmodem_offset(active.offset) {
                    let offset = active.offset;
                    self.phase = ReceivePhase::WaitDataHeader;
                    self.emit_zrpos(offset);
                    return;
                }
                if let Some(done) = self.active.take() {
                    let digest = done.hasher.finalize();
                    if self
                        .disk_tx
                        .send(RxDiskOp::Finalize {
                            offset: done.offset,
                            expected_size: done.expected_size,
                            sha256_hex: sha256_hex(&digest),
                        })
                        .is_err()
                    {
                        self.fail(crate::i18n::text("msg.f2fde0e2e526d4a3").to_owned());
                        return;
                    }
                    self.phase = ReceivePhase::FinalizingFile;
                }
            }
            FrameType::Zfin => {
                self.cleanup_active_part();
                self.emit_zfin();
                self.phase = ReceivePhase::WaitOverAndOut;
                self.decoder.expect_over_and_out();
            }
            _ => {}
        }
    }

    fn handle_subpacket(&mut self, data: Vec<u8>, frame_end: FrameEnd) {
        match self.phase {
            ReceivePhase::ExpectZsinitSubpacket => {
                self.phase = ReceivePhase::WaitFile;
                self.emit_zack(0);
            }
            ReceivePhase::ExpectZfileSubpacket => {
                let info = match parse_zfile_info(&data) {
                    Ok(info) => info,
                    Err(error) => {
                        self.rejected.push(RejectedFile {
                            raw_name: String::from_utf8_lossy(&data).into_owned(),
                            reason: format!("{error:#}"),
                        });
                        self.phase = ReceivePhase::WaitFile;
                        self.emit_zskip();
                        return;
                    }
                };
                let safe_name = match sanitize_filename(&info.raw_name) {
                    Ok(name) => name,
                    Err(error) => {
                        self.rejected.push(RejectedFile {
                            raw_name: info.raw_name,
                            reason: format!("{error:#}"),
                        });
                        self.phase = ReceivePhase::WaitFile;
                        self.emit_zskip();
                        return;
                    }
                };
                let token = resume_part_token(&safe_name, info.size);
                if self.progress.files_total.is_none() {
                    self.progress.files_total = info.files_remaining;
                }
                if self
                    .disk_tx
                    .send(RxDiskOp::Open {
                        file_name: safe_name,
                        expected_size: info.size,
                        token,
                    })
                    .is_err()
                {
                    self.fail(crate::i18n::text("msg.f2fde0e2e526d4a3").to_owned());
                    return;
                }
                self.phase = ReceivePhase::OpeningFile;
            }
            ReceivePhase::ReceivingData { crc32 } => {
                let Some(active) = &mut self.active else {
                    self.phase = ReceivePhase::WaitFile;
                    return;
                };
                let chunk_len = data.len() as u64;
                active.hasher.update(&data);
                if self.disk_tx.send(RxDiskOp::Write(data)).is_err() {
                    self.fail(crate::i18n::text("msg.f2fde0e2e526d4a3").to_owned());
                    return;
                }
                active.offset = active.offset.saturating_add(chunk_len);
                self.progress.file_bytes = active.offset;
                self.progress.total_bytes =
                    self.progress.total_bytes.saturating_add(chunk_len);
                self.progress.update_speed();
                let current_offset = active.offset;
                match frame_end {
                    FrameEnd::Zcrcg => {
                        self.decoder.expect_subpacket(crc32);
                    }
                    FrameEnd::Zcrcq => {
                        self.emit_zack(current_offset);
                        self.decoder.expect_subpacket(crc32);
                    }
                    FrameEnd::Zcrcw => {
                        self.emit_zack(current_offset);
                        self.phase = ReceivePhase::WaitDataHeader;
                    }
                    FrameEnd::Zcrce => {
                        self.phase = ReceivePhase::WaitDataHeader;
                    }
                }
            }
            _ => {}
        }
    }
}

impl Drop for ZmodemReceiver {
    fn drop(&mut self) {
        let preserve = matches!(self.state, TransferState::Active) && self.active.is_some();
        self.active = None;
        let op = if preserve {
            RxDiskOp::PreserveAndShutdown
        } else {
            RxDiskOp::Shutdown
        };
        let _ = self.disk_tx.send(op);
    }
}

struct ActiveSendMeta {
    path: PathBuf,
    file_name: String,
    size: u64,
    offset: u64,
    hasher: Sha256,
    chunks: VecDeque<Vec<u8>>,
    eof_reached: bool,
    read_in_flight: bool,
}

enum TxDiskOp {
    Open { generation: u64, path: PathBuf },
    ReadMore { generation: u64, max_chunks: usize },
    Seek { generation: u64, offset: u64 },
    CloseCurrent,
    Shutdown,
}

enum TxDiskEvent {
    Opened {
        generation: u64,
        path: PathBuf,
        file_name: String,
        size: u64,
        worker_thread: thread::ThreadId,
    },
    SeekReady {
        generation: u64,
        offset: u64,
        hasher: Sha256,
    },
    Chunk {
        generation: u64,
        data: Vec<u8>,
    },
    Eof {
        generation: u64,
    },
    Error {
        generation: u64,
        reason: String,
    },
}

fn read_tx_chunks_into(
    file: &mut File,
    generation: u64,
    max_chunks: usize,
    ev_tx: &mpsc::Sender<TxDiskEvent>,
) -> bool {
    let mut buf = [0u8; SEND_SUBPACKET_SIZE];
    let mut sent_any = false;
    for _ in 0..max_chunks {
        match file.read(&mut buf) {
            Ok(0) => {
                let _ = ev_tx.send(TxDiskEvent::Eof { generation });
                return true;
            }
            Ok(n) => {
                let _ = ev_tx.send(TxDiskEvent::Chunk {
                    generation,
                    data: buf[..n].to_vec(),
                });
                sent_any = true;
            }
            Err(error) => {
                let _ = ev_tx.send(TxDiskEvent::Error {
                    generation,
                    reason: format!("{error:#}"),
                });
                return true;
            }
        }
    }
    sent_any
}

fn spawn_tx_disk_worker() -> Result<(mpsc::Sender<TxDiskOp>, mpsc::Receiver<TxDiskEvent>)> {
    let (op_tx, op_rx) = mpsc::channel::<TxDiskOp>();
    let (ev_tx, ev_rx) = mpsc::channel::<TxDiskEvent>();
    thread::Builder::new()
        .name("zmodem-tx-io".into())
        .spawn(move || {
            let mut active: Option<(u64, PathBuf, File)> = None;
            while let Ok(op) = op_rx.recv() {
                match op {
                    TxDiskOp::Open { generation, path } => {
                        active = None;
                        let meta = match std::fs::metadata(&path) {
                            Ok(meta) if meta.is_file() => meta,
                            Ok(_) => {
                                let _ = ev_tx.send(TxDiskEvent::Error {
                                    generation,
                                    reason: "ZMODEM source is not a regular file".into(),
                                });
                                crate::ui_widgets::wake_ui();
                                continue;
                            }
                            Err(error) => {
                                let _ = ev_tx.send(TxDiskEvent::Error {
                                    generation,
                                    reason: format!("{error:#}"),
                                });
                                crate::ui_widgets::wake_ui();
                                continue;
                            }
                        };
                        let raw_name = match path.file_name().and_then(OsStr::to_str) {
                            Some(name) => name.to_owned(),
                            None => {
                                let _ = ev_tx.send(TxDiskEvent::Error {
                                    generation,
                                    reason: crate::i18n::text(phrases::INVALID_FILENAME).into(),
                                });
                                crate::ui_widgets::wake_ui();
                                continue;
                            }
                        };
                        let file_name = match sanitize_filename(&raw_name) {
                            Ok(name) => name,
                            Err(error) => {
                                let _ = ev_tx.send(TxDiskEvent::Error {
                                    generation,
                                    reason: format!("{error:#}"),
                                });
                                crate::ui_widgets::wake_ui();
                                continue;
                            }
                        };
                        let mut file = match File::open(&path) {
                            Ok(file) => file,
                            Err(error) => {
                                let _ = ev_tx.send(TxDiskEvent::Error {
                                    generation,
                                    reason: format!("{error:#}"),
                                });
                                crate::ui_widgets::wake_ui();
                                continue;
                            }
                        };
                        let size = meta.len();
                        let _ = ev_tx.send(TxDiskEvent::Opened {
                            generation,
                            path: path.clone(),
                            file_name,
                            size,
                            worker_thread: thread::current().id(),
                        });
                        let _ = read_tx_chunks_into(&mut file, generation, TX_PREFETCH_CHUNKS, &ev_tx);
                        active = Some((generation, path, file));
                        crate::ui_widgets::wake_ui();
                    }
                    TxDiskOp::ReadMore {
                        generation,
                        max_chunks,
                    } => {
                        if let Some((active_gen, _, ref mut file)) = active {
                            if active_gen == generation
                                && read_tx_chunks_into(file, generation, max_chunks, &ev_tx)
                            {
                                crate::ui_widgets::wake_ui();
                            }
                        }
                    }
                    TxDiskOp::Seek { generation, offset } => {
                        if let Some((ref mut active_gen, ref path, ref mut file)) = active {
                            if let Err(error) = file.seek(SeekFrom::Start(offset)) {
                                let _ = ev_tx.send(TxDiskEvent::Error {
                                    generation,
                                    reason: format!("{error:#}"),
                                });
                                crate::ui_widgets::wake_ui();
                                continue;
                            }
                            let mut hasher = Sha256::new();
                            if offset > 0 {
                                if let Ok(mut prefix_file) = File::open(path) {
                                    let mut remaining = offset;
                                    let mut buf = [0u8; 4096];
                                    while remaining > 0 {
                                        let step = usize::try_from(remaining.min(buf.len() as u64))
                                            .unwrap_or(buf.len());
                                        match prefix_file.read(&mut buf[..step]) {
                                            Ok(0) => break,
                                            Ok(n) => {
                                                hasher.update(&buf[..n]);
                                                remaining -= n as u64;
                                            }
                                            Err(_) => break,
                                        }
                                    }
                                }
                            }
                            *active_gen = generation;
                            let _ = ev_tx.send(TxDiskEvent::SeekReady {
                                generation,
                                offset,
                                hasher,
                            });
                            let _ =
                                read_tx_chunks_into(file, generation, TX_PREFETCH_CHUNKS, &ev_tx);
                            crate::ui_widgets::wake_ui();
                        }
                    }
                    TxDiskOp::CloseCurrent => {
                        active = None;
                    }
                    TxDiskOp::Shutdown => {
                        drop(active);
                        break;
                    }
                }
            }
        })?;
    Ok((op_tx, ev_rx))
}

enum SendPhase {
    WaitZrinit,
    OpeningFile,
    WaitZrpos,
    Seeking,
    SendingData,
    WaitEofAck,
    WaitFin,
    Done,
}

pub struct ZmodemSender {
    queue: VecDeque<PathBuf>,
    escape: EscapeOptions,
    use_crc32: bool,
    decoder: FrameDecoder,
    phase: SendPhase,
    state: TransferState,
    active: Option<ActiveSendMeta>,
    generation: u64,
    disk_tx: mpsc::Sender<TxDiskOp>,
    disk_rx: mpsc::Receiver<TxDiskEvent>,
    
    outgoing: Vec<u8>,
    retries: u8,
    completed: Vec<CompletedFile>,
    progress: TransferProgress,
}

impl ZmodemSender {
    pub fn new(files: Vec<PathBuf>, escape: EscapeOptions) -> Result<Self> {
        ensure!(
            !files.is_empty(),
            "{}",
            crate::i18n::text("msg.08ca2424db151987")
        );
        let (disk_tx, disk_rx) = spawn_tx_disk_worker()?;
        let total = files.len();
        let mut sender = Self {
            queue: files.into(),
            escape,
            use_crc32: true,
            decoder: FrameDecoder::new(),
            phase: SendPhase::WaitZrinit,
            state: TransferState::Active,
            active: None,
            generation: 0,
            disk_tx,
            disk_rx,
            
            outgoing: Vec::new(),
            retries: 0,
            completed: Vec::new(),
            progress: TransferProgress::new(ZmodemDirection::Send, Some(total)),
        };
        let init = Header::with_position(HeaderFormat::Hex, FrameType::Zrqinit, 0);
        sender.outgoing.extend_from_slice(&init.encode(escape));
        Ok(sender)
    }

    pub fn state(&self) -> &TransferState {
        &self.state
    }

    pub fn progress(&self) -> &TransferProgress {
        &self.progress
    }

    pub fn completed_files(&self) -> &[CompletedFile] {
        &self.completed
    }

    pub fn poll_io(&mut self) {
        while let Ok(event) = self.disk_rx.try_recv() {
            self.apply_disk_event(event);
        }
    }

    fn apply_disk_event(&mut self, event: TxDiskEvent) {
        match event {
            TxDiskEvent::Opened {
                generation,
                path,
                file_name,
                size,
                worker_thread,
            } => {
                if generation != self.generation || !matches!(self.state, TransferState::Active) {
                    return;
                }
                
                #[cfg(not(test))]
                let _ = worker_thread;
                if matches!(self.phase, SendPhase::OpeningFile) {
                    self.progress.current_file = file_name.clone();
                    self.progress.file_bytes = 0;
                    self.progress.file_total = Some(size);
                    self.active = Some(ActiveSendMeta {
                        path,
                        file_name,
                        size,
                        offset: 0,
                        hasher: Sha256::new(),
                        chunks: VecDeque::new(),
                        eof_reached: false,
                        read_in_flight: false,
                    });
                    if let Err(error) = self.send_active_zfile() {
                        self.fail(format!("{error:#}"));
                        return;
                    }
                    self.phase = SendPhase::WaitZrpos;
                }
            }
            TxDiskEvent::SeekReady {
                generation,
                offset,
                hasher,
            } => {
                if generation != self.generation || !matches!(self.state, TransferState::Active) {
                    return;
                }
                if matches!(self.phase, SendPhase::Seeking) {
                    if let Some(active) = &mut self.active {
                        active.offset = offset;
                        active.hasher = hasher;
                        active.chunks.clear();
                        active.eof_reached = false;
                        active.read_in_flight = false;
                        let pos = wrapping_zmodem_offset(offset);
                        let data_hdr =
                            Header::with_position(self.bin_format(), FrameType::Zdata, pos);
                        self.outgoing
                            .extend_from_slice(&data_hdr.encode(self.escape));
                        self.phase = SendPhase::SendingData;
                    }
                }
            }
            TxDiskEvent::Chunk { generation, data } => {
                if generation != self.generation {
                    return;
                }
                if let Some(active) = &mut self.active {
                    active.chunks.push_back(data);
                    active.read_in_flight = false;
                }
            }
            TxDiskEvent::Eof { generation } => {
                if generation != self.generation {
                    return;
                }
                if let Some(active) = &mut self.active {
                    active.eof_reached = true;
                    active.read_in_flight = false;
                }
            }
            TxDiskEvent::Error { generation, reason } => {
                if generation == self.generation && matches!(self.state, TransferState::Active) {
                    self.fail(reason);
                }
            }
        }
    }

    

    pub fn take_outgoing(&mut self) -> Vec<u8> {
        self.poll_io();
        std::mem::take(&mut self.outgoing)
    }

    pub fn cancel(&mut self) {
        self.active = None;
        let _ = self.disk_tx.send(TxDiskOp::CloseCurrent);
        self.phase = SendPhase::Done;
        self.state = TransferState::Cancelled;
        self.outgoing.extend_from_slice(&CANCEL_SEQUENCE);
    }

    

    pub fn feed_returning_remainder<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        self.poll_io();
        for (index, &byte) in bytes.iter().enumerate() {
            if !matches!(self.state, TransferState::Active) {
                return &bytes[index..];
            }
            if let Some(item) = self.decoder.feed_byte(byte) {
                self.handle_item(item);
                if !matches!(self.state, TransferState::Active) {
                    return &bytes[index + 1..];
                }
            }
        }
        self.poll_io();
        &[]
    }

    pub fn pump_outgoing(&mut self, max_chunks: usize) {
        self.poll_io();
        let sent = self.pump_outgoing_nonblocking(max_chunks);
        
        #[cfg(not(test))]
        let _ = sent;
    }

    fn pump_outgoing_nonblocking(&mut self, max_chunks: usize) -> usize {
        if !matches!(self.state, TransferState::Active)
            || !matches!(self.phase, SendPhase::SendingData)
        {
            return 0;
        }
        let bin_format = self.bin_format();
        let mut chunks_sent = 0usize;
        while chunks_sent < max_chunks {
            let Some(active) = &mut self.active else {
                break;
            };
            let remaining = active.size.saturating_sub(active.offset);
            if remaining == 0 {
                let eof_pos = wrapping_zmodem_offset(active.offset);
                let header = Header::with_position(bin_format, FrameType::Zeof, eof_pos);
                self.outgoing.extend_from_slice(&header.encode(self.escape));
                self.phase = SendPhase::WaitEofAck;
                break;
            }
            let Some(chunk) = active.chunks.pop_front() else {
                if active.eof_reached {
                    let eof_pos = wrapping_zmodem_offset(active.offset);
                    let header = Header::with_position(bin_format, FrameType::Zeof, eof_pos);
                    self.outgoing.extend_from_slice(&header.encode(self.escape));
                    self.phase = SendPhase::WaitEofAck;
                } else if !active.read_in_flight {
                    active.read_in_flight = true;
                    let _ = self.disk_tx.send(TxDiskOp::ReadMore {
                        generation: self.generation,
                        max_chunks: TX_PREFETCH_CHUNKS,
                    });
                }
                break;
            };
            let take = usize::try_from(remaining.min(chunk.len() as u64)).unwrap_or(chunk.len());
            if take == 0 {
                let eof_pos = wrapping_zmodem_offset(active.offset);
                let header = Header::with_position(bin_format, FrameType::Zeof, eof_pos);
                self.outgoing.extend_from_slice(&header.encode(self.escape));
                self.phase = SendPhase::WaitEofAck;
                break;
            }
            let slice = &chunk[..take];
            active.hasher.update(slice);
            active.offset = active.offset.saturating_add(take as u64);
            let is_last = active.offset >= active.size;
            let frame_end = if is_last {
                FrameEnd::Zcrce
            } else {
                FrameEnd::Zcrcg
            };
            let sub = encode_subpacket(slice, frame_end, self.use_crc32, self.escape);
            self.outgoing.extend_from_slice(&sub);
            self.progress.file_bytes = active.offset;
            self.progress.total_bytes = self.progress.total_bytes.saturating_add(take as u64);
            self.progress.update_speed();
            chunks_sent += 1;
            if is_last {
                let eof_pos = u32::try_from(active.offset).unwrap_or(u32::MAX);
                let header = Header::with_position(bin_format, FrameType::Zeof, eof_pos);
                self.outgoing.extend_from_slice(&header.encode(self.escape));
                self.phase = SendPhase::WaitEofAck;
                break;
            }
        }
        if matches!(self.phase, SendPhase::SendingData) {
            if let Some(active) = &mut self.active {
                if active.chunks.len() < 8 && !active.eof_reached && !active.read_in_flight {
                    active.read_in_flight = true;
                    let _ = self.disk_tx.send(TxDiskOp::ReadMore {
                        generation: self.generation,
                        max_chunks: TX_PREFETCH_CHUNKS,
                    });
                }
            }
        }
        chunks_sent
    }

    fn bin_format(&self) -> HeaderFormat {
        if self.use_crc32 {
            HeaderFormat::Bin32
        } else {
            HeaderFormat::Bin16
        }
    }

    fn fail(&mut self, reason: String) {
        self.active = None;
        let _ = self.disk_tx.send(TxDiskOp::CloseCurrent);
        self.phase = SendPhase::Done;
        self.state = TransferState::Failed(reason);
        self.outgoing.extend_from_slice(&CANCEL_SEQUENCE);
    }

    fn handle_item(&mut self, item: DecodedItem) {
        match item {
            DecodedItem::Cancelled => {
                self.active = None;
                let _ = self.disk_tx.send(TxDiskOp::CloseCurrent);
                self.phase = SendPhase::Done;
                self.state = TransferState::Cancelled;
            }
            DecodedItem::BadCrc => {
                self.retries = self.retries.saturating_add(1);
                if self.retries > MAX_RETRIES {
                    self.fail("ZMODEM CRC retry limit exceeded".into());
                }
            }
            DecodedItem::Header(header) => self.handle_header(header),
            DecodedItem::Subpacket { .. } | DecodedItem::OverAndOut => {}
        }
    }

    fn handle_header(&mut self, header: Header) {
        self.retries = 0;
        match header.frame_type {
            FrameType::Zcan | FrameType::Zabort => {
                self.active = None;
                let _ = self.disk_tx.send(TxDiskOp::CloseCurrent);
                self.phase = SendPhase::Done;
                self.state = TransferState::Cancelled;
            }
            FrameType::Zrinit => {
                let peer_flags = header.zf0();
                self.use_crc32 = (peer_flags & CANFC32) != 0;
                if (peer_flags & ESCCTL) != 0 {
                    self.escape.escape_ctrl = true;
                }
                if matches!(self.phase, SendPhase::WaitEofAck) {
                    if let Some(done) = self.active.take() {
                        let _ = self.disk_tx.send(TxDiskOp::CloseCurrent);
                        let digest = done.hasher.finalize();
                        self.completed.push(CompletedFile {
                            path: done.path,
                            file_name: done.file_name,
                            bytes: done.offset,
                            sha256_hex: sha256_hex(&digest),
                        });
                        self.progress.files_completed = self.completed.len();
                        self.progress.update_speed();
                    }
                }
                if matches!(self.phase, SendPhase::WaitZrinit | SendPhase::WaitEofAck) {
                    self.start_next_file();
                }
            }
            FrameType::Zskip => {
                self.active = None;
                let _ = self.disk_tx.send(TxDiskOp::CloseCurrent);
                self.start_next_file();
            }
            FrameType::Zrpos => {
                let offset = u64::from(header.position());
                let Some(active) = &mut self.active else {
                    return;
                };
                if offset > active.size {
                    self.fail("ZMODEM peer requested offset beyond file size".into());
                    return;
                }
                if offset == active.offset {
                    let data_hdr = Header::with_position(
                        self.bin_format(),
                        FrameType::Zdata,
                        header.position(),
                    );
                    self.outgoing
                        .extend_from_slice(&data_hdr.encode(self.escape));
                    self.phase = SendPhase::SendingData;
                    let _ = self.pump_outgoing_nonblocking(8);
                } else {
                    self.generation = self.generation.wrapping_add(1);
                    active.chunks.clear();
                    active.eof_reached = false;
                    active.read_in_flight = false;
                    self.phase = SendPhase::Seeking;
                    if self
                        .disk_tx
                        .send(TxDiskOp::Seek {
                            generation: self.generation,
                            offset,
                        })
                        .is_err()
                    {
                        self.fail(crate::i18n::text("msg.f2fde0e2e526d4a3").to_owned());
                    }
                }
            }
            FrameType::Zack => {
                if matches!(self.phase, SendPhase::SendingData) {
                    self.pump_outgoing(8);
                }
            }
            FrameType::Zfin => {
                if matches!(self.phase, SendPhase::WaitFin) {
                    self.outgoing.extend_from_slice(b"OO");
                    self.phase = SendPhase::Done;
                    self.state = TransferState::Completed;
                }
            }
            FrameType::Znak => {
                if matches!(self.phase, SendPhase::WaitZrpos) {
                    if let Err(error) = self.send_active_zfile() {
                        self.fail(format!("{error:#}"));
                    }
                }
            }
            _ => {}
        }
    }

    fn start_next_file(&mut self) {
        let Some(path) = self.queue.pop_front() else {
            let fin = Header::with_position(HeaderFormat::Hex, FrameType::Zfin, 0);
            self.outgoing.extend_from_slice(&fin.encode(self.escape));
            self.phase = SendPhase::WaitFin;
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        self.active = None;
        self.phase = SendPhase::OpeningFile;
        if self
            .disk_tx
            .send(TxDiskOp::Open {
                generation: self.generation,
                path,
            })
            .is_err()
        {
            self.fail(crate::i18n::text("msg.f2fde0e2e526d4a3").to_owned());
        }
    }

    fn send_active_zfile(&mut self) -> Result<()> {
        let Some(active) = &self.active else {
            return Ok(());
        };
        let remaining_files = self.queue.len() + 1;
        let payload = format!(
            "{}\0{} 0 0100644 0 {} {}\0",
            active.file_name, active.size, remaining_files, active.size
        );
        let header = Header::with_flags(self.bin_format(), FrameType::Zfile, [0, 0, 0, 0]);
        self.outgoing.extend_from_slice(&header.encode(self.escape));
        let sub = encode_subpacket(
            payload.as_bytes(),
            FrameEnd::Zcrcw,
            self.use_crc32,
            self.escape,
        );
        self.outgoing.extend_from_slice(&sub);
        Ok(())
    }
}

impl Drop for ZmodemSender {
    fn drop(&mut self) {
        self.active = None;
        let _ = self.disk_tx.send(TxDiskOp::Shutdown);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZmodemUiAction {
    None,
    PickDestination { direction: ZmodemDirection },
    Cancel,
    Dismiss,
}

#[derive(Default)]
pub enum ZmodemUiState {
    #[default]
    Idle,
    PendingOffer {
        offer: ZmodemOffer,
        prod_confirmed_step1: bool,
    },
    SelectingPath {
        offer: ZmodemOffer,
    },
    Active(TransferProgress),
    Completed {
        completed: Vec<CompletedFile>,
        rejected: Vec<RejectedFile>,
    },
    Failed(String),
    Cancelled,
}

impl ZmodemUiState {
    pub fn is_visible(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub fn set_offer(&mut self, offer: ZmodemOffer) {
        *self = Self::PendingOffer {
            offer,
            prod_confirmed_step1: false,
        };
    }

    pub fn mark_selecting_path(&mut self, offer: ZmodemOffer) {
        *self = Self::SelectingPath { offer };
    }

    pub fn transition_to_selecting_path(&mut self) -> bool {
        let offer = match self {
            Self::PendingOffer { offer, .. } => offer.clone(),
            _ => return false,
        };
        self.mark_selecting_path(offer);
        true
    }

    pub fn update_progress(&mut self, progress: TransferProgress) {
        *self = Self::Active(progress);
    }

    pub fn mark_completed(&mut self, completed: Vec<CompletedFile>, rejected: Vec<RejectedFile>) {
        *self = Self::Completed {
            completed,
            rejected,
        };
    }

    pub fn mark_failed(&mut self, reason: String) {
        *self = Self::Failed(reason);
    }

    pub fn mark_cancelled(&mut self) {
        *self = Self::Cancelled;
    }

    pub fn dismiss(&mut self) {
        *self = Self::Idle;
    }

    pub fn show_card(
        &mut self,
        ui: &mut egui::Ui,
        is_prod: bool,
        policy_allowed: bool,
    ) -> ZmodemUiAction {
        if matches!(self, Self::Idle) {
            return ZmodemUiAction::None;
        }
        let mut action = ZmodemUiAction::None;
        let border_color = if is_prod {
            egui::Color32::from_rgb(220, 68, 68)
        } else {
            crate::ui_widgets::BUTTON_BORDER
        };
        egui::Frame::NONE
            .fill(egui::Color32::from_rgb(20, 26, 22))
            .stroke(egui::Stroke::new(1.0_f32, border_color))
            .inner_margin(egui::Margin::symmetric(10, 6))
            .corner_radius(egui::CornerRadius::same(4))
            .show(ui, |ui| match self {
                Self::Idle => {}
                Self::PendingOffer {
                    offer,
                    prod_confirmed_step1,
                } => {
                    let direction = offer.direction;
                    ui.horizontal_wrapped(|ui| {
                        if is_prod {
                            ui.label(
                                egui::RichText::new(format!("[{}]", phrases::PROD_BADGE))
                                    .strong()
                                    .color(egui::Color32::from_rgb(255, 110, 110)),
                            );
                        }
                        let title = crate::i18n::text(match direction {
                            ZmodemDirection::Receive => phrases::OFFER_RECEIVE_TITLE,
                            ZmodemDirection::Send => phrases::OFFER_SEND_TITLE,
                        });
                        ui.label(egui::RichText::new(title).strong());
                    });
                    if !policy_allowed {
                        ui.colored_label(
                            egui::Color32::from_rgb(255, 110, 110),
                            crate::i18n::text(phrases::POLICY_BLOCKED),
                        );
                    } else if is_prod {
                        ui.checkbox(
                            prod_confirmed_step1,
                            crate::i18n::text(phrases::PROD_STEP1_CONFIRM),
                        );
                    }
                    ui.horizontal_wrapped(|ui| {
                        let proceed_enabled = policy_allowed && (!is_prod || *prod_confirmed_step1);
                        let proceed_label = crate::i18n::text(match direction {
                            ZmodemDirection::Receive => phrases::CHOOSE_FOLDER,
                            ZmodemDirection::Send => phrases::CHOOSE_FILES,
                        });
                        let proceed = crate::ui_widgets::primary_enabled(
                            ui,
                            proceed_label,
                            proceed_enabled,
                        );
                        let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if proceed.clicked() && !(is_prod && enter_pressed) {
                            action = ZmodemUiAction::PickDestination { direction };
                        }
                        if ui.button(crate::i18n::text(phrases::CANCEL)).clicked() {
                            action = ZmodemUiAction::Cancel;
                        }
                    });
                }
                Self::SelectingPath { offer } => {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        let title = crate::i18n::text(match offer.direction {
                            ZmodemDirection::Receive => phrases::PICKER_RECEIVE_TITLE,
                            ZmodemDirection::Send => phrases::PICKER_SEND_TITLE,
                        });
                        ui.label(title);
                        if ui.button(crate::i18n::text(phrases::CANCEL)).clicked() {
                            action = ZmodemUiAction::Cancel;
                        }
                    });
                }
                Self::Active(progress) => {
                    ui.horizontal_wrapped(|ui| {
                        let arrow = match progress.direction {
                            ZmodemDirection::Receive => "↓",
                            ZmodemDirection::Send => "↑",
                        };
                        ui.label(
                            egui::RichText::new(format!(
                                "{arrow} {}",
                                crate::i18n::text(phrases::STATUS_ACTIVE)
                            ))
                            .strong(),
                        );
                        if !progress.current_file.is_empty() {
                            ui.label(&progress.current_file);
                        }
                        let speed = format_speed(progress.speed_bytes_per_sec);
                        let size_text = match progress.file_total {
                            Some(total) if total > 0 => format!(
                                "{} / {} ({speed})",
                                format_bytes(progress.file_bytes),
                                format_bytes(total)
                            ),
                            _ => format!("{} ({speed})", format_bytes(progress.file_bytes)),
                        };
                        ui.small(size_text);
                        if ui.button(crate::i18n::text(phrases::CANCEL)).clicked() {
                            action = ZmodemUiAction::Cancel;
                        }
                    });
                    if let Some(total) = progress.file_total.filter(|&t| t > 0) {
                        let fraction =
                            (progress.file_bytes as f32 / total as f32).clamp(0.0_f32, 1.0_f32);
                        ui.add(
                            egui::ProgressBar::new(fraction)
                                .desired_width(ui.available_width().max(120.0_f32))
                                .show_percentage(),
                        );
                    }
                }
                Self::Completed {
                    completed,
                    rejected,
                } => {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            egui::Color32::LIGHT_GREEN,
                            format!(
                                "{} ({})",
                                crate::i18n::text(phrases::STATUS_COMPLETED),
                                completed.len()
                            ),
                        );
                        if !rejected.is_empty() {
                            ui.colored_label(
                                egui::Color32::from_rgb(255, 196, 86),
                                format!(
                                    "({}: {})",
                                    crate::i18n::text(phrases::INVALID_FILENAME),
                                    rejected.len()
                                ),
                            );
                        }
                        if crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::Close,
                            crate::i18n::text(phrases::CLOSE),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            action = ZmodemUiAction::Dismiss;
                        }
                    });
                }
                Self::Failed(reason) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            egui::Color32::from_rgb(255, 110, 110),
                            format!("{}: {reason}", crate::i18n::text(phrases::STATUS_FAILED)),
                        );
                        if crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::Close,
                            crate::i18n::text(phrases::CLOSE),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            action = ZmodemUiAction::Dismiss;
                        }
                    });
                }
                Self::Cancelled => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(crate::i18n::text(phrases::STATUS_CANCELLED));
                        if crate::ui_widgets::icon_button(
                            ui,
                            crate::ui_widgets::Icon::Close,
                            crate::i18n::text(phrases::CLOSE),
                            false,
                            true,
                        )
                        .clicked()
                        {
                            action = ZmodemUiAction::Dismiss;
                        }
                    });
                }
            });
        action
    }
}

#[allow(dead_code)]
pub(crate) fn file_picker_request(
    direction: ZmodemDirection,
    terminal_id: u64,
    owner: egui::ViewportId,
    initial_directory: PathBuf,
) -> crate::file_picker::Request {
    match direction {
        ZmodemDirection::Receive => crate::file_picker::Request {
            id: egui::Id::unique(("zmodem-receive-picker", terminal_id)),
            owner,
            title: None,
            mode: crate::file_picker::Mode::Folder,
            directory: initial_directory,
            suggested_name: Default::default(),
            filters: Vec::new(),
        },
        ZmodemDirection::Send => crate::file_picker::Request {
            id: egui::Id::unique(("zmodem-send-picker", terminal_id)),
            owner,
            title: None,
            mode: crate::file_picker::Mode::OpenFiles,
            directory: initial_directory,
            suggested_name: Default::default(),
            filters: Vec::new(),
        },
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.2} GiB", value / GIB)
    } else if value >= MIB {
        format!("{:.2} MiB", value / MIB)
    } else if value >= KIB {
        format!("{:.1} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_speed(bytes_per_sec: f64) -> String {
    if bytes_per_sec >= 1024.0 * 1024.0 {
        format!("{:.2} MiB/s", bytes_per_sec / (1024.0 * 1024.0))
    } else if bytes_per_sec >= 1024.0 {
        format!("{:.1} KiB/s", bytes_per_sec / 1024.0)
    } else {
        format!("{:.0} B/s", bytes_per_sec)
    }
}


