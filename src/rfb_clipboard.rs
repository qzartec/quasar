use super::{read, Event, Outbound, OutboundMessage, MAX_TEXT};
use anyhow::{ensure, Context, Result};
use flate2::{write::ZlibEncoder, Compression, Decompress, FlushDecompress, Status};
use std::{
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
        Arc,
    },
};
use zeroize::Zeroizing;

pub(super) const ENCODING: i32 = 0xc0a1e5ceu32 as i32;
const TEXT: u32 = 1;
const CAPS: u32 = 1 << 24;
const REQUEST: u32 = 1 << 25;
const PEEK: u32 = 1 << 26;
const NOTIFY: u32 = 1 << 27;
const PROVIDE: u32 = 1 << 28;
const FORMATS: u32 = 0xffff;
const ACTIONS: u32 = 0xff00_0000;
const MAX_WIRE: usize = MAX_TEXT + 64 * 1024;
const MAX_DRAIN: usize = 32 * 1024 * 1024;

pub(super) enum Control {
    Caps { flags: u32, limit: u32 },
    Request(u32),
    Peek,
    Notify(u32),
}

fn packet(flags: u32, data: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(vec![6, 0, 0, 0]);
    bytes.extend((-((data.len() + 4) as i32)).to_be_bytes());
    bytes.extend(flags.to_be_bytes());
    bytes.extend_from_slice(data);
    bytes
}

fn utf8(text: &str) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        text.len() <= MAX_TEXT && !text.contains('\0'),
        super::RfbText("msg.5cf784e29134baf6")
    );
    let mut output = Zeroizing::new(Vec::new());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            output.extend_from_slice(b"\r\n");
        } else {
            let mut encoded = [0; 4];
            output.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
        }
        ensure!(
            output.len() < MAX_TEXT,
            super::RfbText("msg.a537aa2345bc2db0")
        );
    }
    output.push(0);
    Ok(output)
}

pub(super) fn validate(text: &str, extended: bool) -> Result<()> {
    ensure!(
        text.len() <= MAX_TEXT && !text.contains('\0'),
        super::RfbText("msg.5cf784e29134baf6")
    );
    if !extended {
        ensure!(
            text.chars().all(|ch| ch as u32 <= 255),
            super::RfbText("msg.012621dd187a439f")
        );
    } else {
        ensure!(
            wire_length(text) <= MAX_TEXT,
            super::RfbText("msg.a537aa2345bc2db0")
        );
    }
    Ok(())
}

fn wire_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    bytes.len()
        + 1
        + bytes
            .iter()
            .enumerate()
            .filter(|(index, byte)| {
                (**byte == b'\r' && bytes.get(*index + 1) != Some(&b'\n'))
                    || (**byte == b'\n' && (*index == 0 || bytes[*index - 1] != b'\r'))
            })
            .count()
}

pub(super) struct Writer {
    flags: u32,
    limit: u32,
    local: Option<Zeroizing<String>>,
    ready: Arc<AtomicBool>,
}

impl Writer {
    pub(super) fn new(ready: Arc<AtomicBool>) -> Self {
        Self {
            flags: 0,
            limit: 0,
            local: None,
            ready,
        }
    }

    fn available(&self) -> u32 {
        if self.local.is_some() {
            TEXT
        } else {
            0
        }
    }

    fn provide(&self) -> Result<Zeroizing<Vec<u8>>> {
        let text = self
            .local
            .as_ref()
            .context(super::RfbText("msg.2b4e419175db3c47"))?;
        let data = utf8(text)?;
        let mut encoded = Zeroizing::new(Vec::new());
        {
            let mut encoder = ZlibEncoder::new(&mut *encoded, Compression::fast());
            encoder.write_all(&(data.len() as u32).to_be_bytes())?;
            encoder.write_all(&data)?;
            encoder.finish()?;
        }
        ensure!(
            encoded.len() + 4 <= MAX_WIRE,
            super::RfbText("msg.65fb80230b54be69")
        );
        Ok(packet(PROVIDE | TEXT, &encoded))
    }

    pub(super) fn offer(&mut self, text: Zeroizing<String>) -> Result<Vec<Zeroizing<Vec<u8>>>> {
        let extended = self.flags & (TEXT | PROVIDE) == (TEXT | PROVIDE);
        validate(&text, extended)?;
        self.local = Some(text);
        if extended {
            if self.flags & NOTIFY != 0 {
                return Ok(vec![packet(NOTIFY | TEXT, &[])]);
            }
            let size = wire_length(self.local.as_ref().unwrap());
            ensure!(
                size <= self.limit as usize,
                super::RfbText("msg.928d1d1bbb6f6eb1")
            );
            return Ok(vec![self.provide()?]);
        }
        let mut latin = Zeroizing::new(Vec::new());
        let mut chars = self.local.as_ref().unwrap().chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                continue;
            }
            latin.push(if ch == '\r' { b'\n' } else { ch as u8 });
        }
        let mut bytes = Zeroizing::new(vec![6, 0, 0, 0]);
        bytes.extend((latin.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&latin);
        Ok(vec![bytes])
    }

    pub(super) fn control(&mut self, control: Control) -> Result<Vec<Zeroizing<Vec<u8>>>> {
        match control {
            Control::Caps { flags, limit } => {
                self.flags = flags;
                self.limit = limit;
                self.ready.store(
                    flags & (TEXT | PROVIDE) == (TEXT | PROVIDE),
                    Ordering::Release,
                );
                let mut packets = vec![packet(
                    CAPS | TEXT | REQUEST | PEEK | NOTIFY | PROVIDE,
                    &0u32.to_be_bytes(),
                )];
                if self.local.is_some() && flags & NOTIFY != 0 {
                    packets.push(packet(NOTIFY | TEXT, &[]));
                }
                Ok(packets)
            }
            Control::Request(formats) => {
                if formats & TEXT != 0 && self.local.is_some() && self.flags & PROVIDE != 0 {
                    Ok(vec![self.provide()?])
                } else {
                    Ok(vec![packet(NOTIFY | self.available(), &[])])
                }
            }
            Control::Peek => Ok(vec![packet(NOTIFY | self.available(), &[])]),
            Control::Notify(formats) => {
                if formats & TEXT != 0 && self.flags & REQUEST != 0 {
                    Ok(vec![packet(REQUEST | TEXT, &[])])
                } else {
                    Ok(Vec::new())
                }
            }
        }
    }
}

fn inflate(encoded: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let mut decoder = Decompress::new(true);
    let mut output = Zeroizing::new(Vec::new());
    let mut position = 0;
    let mut buffer = Zeroizing::new([0; 16 * 1024]);
    loop {
        let before_in = decoder.total_in();
        let before_out = decoder.total_out();
        let status =
            decoder.decompress(&encoded[position..], &mut buffer[..], FlushDecompress::None)?;
        let consumed = (decoder.total_in() - before_in) as usize;
        let produced = (decoder.total_out() - before_out) as usize;
        position += consumed;
        ensure!(
            produced <= (MAX_TEXT + 64).saturating_sub(output.len()),
            super::RfbText("msg.3fbe27c2a25b99f9")
        );
        output.extend_from_slice(&buffer[..produced]);
        if status == Status::StreamEnd {
            ensure!(
                position == encoded.len(),
                super::RfbText("msg.e1833fa3374daac8")
            );
            break;
        }
        ensure!(
            consumed > 0 || produced > 0,
            super::RfbText("msg.917131bf6f5e1d86")
        );
    }
    Ok(output)
}

fn next_u32(bytes: &[u8], position: &mut usize) -> Result<u32> {
    let end = (*position)
        .checked_add(4)
        .context(super::RfbText("msg.65cb8cb7e1b9bd13"))?;
    let value = u32::from_be_bytes(
        bytes
            .get(*position..end)
            .context(super::RfbText("msg.ca0b0adb61d7cca6"))?
            .try_into()?,
    );
    *position = end;
    Ok(value)
}

enum ExtendedOutcome {
    Text(Option<String>),
    Control(Control),
    Notify(Control),
    Ignore,
}

fn drain_exact(input: &mut impl Read, len: usize) -> Result<()> {
    let mut taken = input.take(len as u64);
    let copied = std::io::copy(&mut taken, &mut std::io::sink())?;
    ensure!(
        copied as usize == len,
        std::io::Error::from(std::io::ErrorKind::UnexpectedEof)
    );
    Ok(())
}

fn parse_extended(payload: &[u8]) -> Result<ExtendedOutcome> {
    let mut position = 0;
    let flags = next_u32(payload, &mut position)?;
    let formats = flags & FORMATS;
    if flags & CAPS != 0 {
        let mut limit = 0;
        for bit in 0..16 {
            if formats & (1 << bit) != 0 {
                let size = next_u32(payload, &mut position)?;
                if bit == 0 {
                    limit = size;
                }
            }
        }
        ensure!(
            position == payload.len(),
            super::RfbText("msg.947a85723895d215")
        );
        return Ok(ExtendedOutcome::Control(Control::Caps { flags, limit }));
    }
    let action = flags & ACTIONS;
    ensure!(
        action.count_ones() == 1,
        super::RfbText("msg.6594774135c51d05")
    );
    match action {
        PROVIDE => {
            let decoded = inflate(&payload[position..])?;
            let mut offset = 0;
            let mut text = None;
            for bit in 0..16 {
                if formats & (1 << bit) != 0 {
                    let size = next_u32(&decoded, &mut offset)? as usize;
                    let end = offset
                        .checked_add(size)
                        .context(super::RfbText("msg.ddae77722c382da5"))?;
                    let data = decoded
                        .get(offset..end)
                        .context(super::RfbText("msg.3ea1df1195ab7f12"))?;
                    if bit == 0 {
                        ensure!(size <= MAX_TEXT, super::RfbText("msg.d714a7765b4528fd"));
                        let data = data
                            .strip_suffix(&[0])
                            .context(super::RfbText("msg.776ae080c1f1c07b"))?;
                        ensure!(!data.contains(&0), super::RfbText("msg.dcd64d89739f8a39"));
                        text = Some(
                            std::str::from_utf8(data)
                                .context(super::RfbText("msg.2ea8810673b3872e"))?
                                .replace("\r\n", "\n"),
                        );
                    }
                    offset = end;
                }
            }
            ensure!(
                offset == decoded.len(),
                super::RfbText("msg.f2c2682d1471ea9c")
            );
            Ok(ExtendedOutcome::Text(text))
        }
        REQUEST | PEEK | NOTIFY => {
            ensure!(payload.len() == 4, super::RfbText("msg.2d1a0772bb8cfbe1"));
            match action {
                REQUEST => Ok(ExtendedOutcome::Control(Control::Request(formats))),
                PEEK => Ok(ExtendedOutcome::Control(Control::Peek)),
                _ => Ok(ExtendedOutcome::Notify(Control::Notify(formats))),
            }
        }
        _ => Ok(ExtendedOutcome::Ignore),
    }
}

pub(super) fn receive(
    input: &mut impl Read,
    events: &SyncSender<Event>,
    outbound: &Outbound,
) -> Result<()> {
    let length = i32::from_be_bytes(read(input)?);
    if length >= 0 {
        let len = length as usize;
        if len > MAX_TEXT {
            ensure!(len <= MAX_DRAIN, super::RfbText("msg.b7cdc754c893ab6a"));
            drain_exact(input, len)?;
            super::send_failure(
                events,
                super::RfbFailure::Clipboard(super::RfbText("msg.b7cdc754c893ab6a").into()).into(),
            );
            return Ok(());
        }
        let mut data = Zeroizing::new(vec![0; len]);
        input.read_exact(&mut data)?;
        return Ok(events.send(Event::Clipboard(
            data.iter().copied().map(char::from).collect(),
        ))?);
    }
    let length = length
        .checked_abs()
        .context(super::RfbText("msg.9dcf1e8366ae076a"))? as usize;
    if length > MAX_WIRE && length <= MAX_DRAIN {
        drain_exact(input, length)?;
        super::send_failure(
            events,
            super::RfbFailure::Clipboard(super::RfbText("msg.80f3855d8c0b4101").into()).into(),
        );
        return Ok(());
    }
    ensure!(
        (4..=MAX_WIRE).contains(&length),
        super::RfbText("msg.80f3855d8c0b4101")
    );
    let mut payload = Zeroizing::new(vec![0; length]);
    input.read_exact(&mut payload)?;
    let outcome = match parse_extended(&payload) {
        Ok(outcome) => outcome,
        Err(error) => {
            super::send_failure(events, super::RfbFailure::Clipboard(error).into());
            return Ok(());
        }
    };
    match outcome {
        ExtendedOutcome::Text(Some(text)) => {
            events.send(Event::Clipboard(text))?;
        }
        ExtendedOutcome::Text(None) | ExtendedOutcome::Ignore => {}
        ExtendedOutcome::Control(control) => {
            outbound.send(OutboundMessage::ClipboardControl(control))?;
        }
        ExtendedOutcome::Notify(control) => {
            events.send(Event::Clipboard(String::new()))?;
            outbound.send(OutboundMessage::ClipboardControl(control))?;
        }
    }
    Ok(())
}


