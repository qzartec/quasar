use super::{byte, read, Framebuffer, Rect};
use anyhow::{ensure, Context, Result};
use flate2::{Decompress, FlushDecompress};
use std::io::{Cursor, Read};

pub(super) struct Decoder {
    streams: [Decompress; 4],
    allow_jpeg: bool,
}

fn compact_length(input: &mut impl Read) -> Result<usize> {
    let first = byte(input)?;
    let mut length = (first & 127) as usize;
    if first & 128 != 0 {
        let second = byte(input)?;
        length |= ((second & 127) as usize) << 7;
        if second & 128 != 0 {
            length |= (byte(input)? as usize) << 14;
        }
    }
    Ok(length)
}

fn pixel(input: &mut impl Read) -> Result<[u8; 4]> {
    let rgb = read::<3>(input)?;
    Ok([rgb[0], rgb[1], rgb[2], 255])
}

fn inflate(input: &mut impl Read, decoder: &mut Decompress, expected: usize) -> Result<Vec<u8>> {
    let length = compact_length(input)?;
    let mut encoded = vec![0; length];
    input.read_exact(&mut encoded)?;
    let mut decoded = Vec::new();
    decoded.try_reserve_exact(expected)?;
    let mut consumed = 0;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let before_in = decoder.total_in();
        let before_out = decoder.total_out();
        decoder
            .decompress(&encoded[consumed..], &mut chunk, FlushDecompress::Sync)
            .context(super::RfbText("msg.00c72b6189badcfd"))?;
        let read = (decoder.total_in() - before_in) as usize;
        let written = (decoder.total_out() - before_out) as usize;
        consumed += read;
        ensure!(
            written <= expected.saturating_sub(decoded.len()),
            super::RfbText("msg.95da37ffe929c3ab")
        );
        decoded.extend_from_slice(&chunk[..written]);
        if consumed == encoded.len() && written < chunk.len() {
            break;
        }
        ensure!(
            read > 0 || written > 0,
            super::RfbText("msg.9b7d19a27437ce1c")
        );
    }
    ensure!(
        decoded.len() == expected,
        super::RfbText("msg.214923bf30740410")
    );
    Ok(decoded)
}

fn write_pixel(frame: &mut Framebuffer, rect: Rect, x: usize, y: usize, color: [u8; 4]) {
    let destination = ((rect.y as usize + y) * frame.width as usize + rect.x as usize + x) * 4;
    frame.pixels[destination..destination + 4].copy_from_slice(&color);
}

impl Decoder {
    pub(super) fn new(allow_jpeg: bool) -> Self {
        Self {
            streams: std::array::from_fn(|_| Decompress::new(true)),
            allow_jpeg,
        }
    }
    pub(super) fn rectangle(
        &mut self,
        input: &mut impl Read,
        frame: &mut Framebuffer,
        rect: Rect,
    ) -> Result<()> {
        frame.validate(rect)?;
        ensure!(
            rect.width > 0 && rect.height > 0,
            super::RfbText("msg.45708557cc4c030a")
        );
        let control = byte(input)?;
        for index in 0..4 {
            if control & (1 << index) != 0 {
                self.streams[index] = Decompress::new(true);
            }
        }
        let method = control >> 4;
        if method == 8 {
            return frame.fill(rect, pixel(input)?);
        }
        if method == 9 {
            ensure!(self.allow_jpeg, super::RfbText("msg.27b3cc063b07a3d5"));
            return jpeg(input, frame, rect);
        }
        ensure!(method <= 7, super::RfbFailure::TightMethod(method));
        ensure!(
            rect.width <= 2048,
            super::RfbText("msg.45708557cc4c030a")
        );
        let stream_id = (method & 3) as usize;
        let filter = if method & 4 != 0 { byte(input)? } else { 0 };
        ensure!(filter <= 2, super::RfbFailure::TightFilter(filter));
        let mut palette = Vec::new();
        if filter == 1 {
            let count = byte(input)? as usize + 1;
            ensure!(count >= 2, super::RfbText("msg.54bb15fffd100000"));
            for _ in 0..count {
                palette.push(pixel(input)?);
            }
        }
        let width = rect.width as usize;
        let height = rect.height as usize;
        let stride = if palette.len() == 2 {
            (width + 7) / 8
        } else if filter == 1 {
            width
        } else {
            width * 3
        };
        let expected = stride * height;
        let data = if expected < 12 {
            let mut data = vec![0; expected];
            input.read_exact(&mut data)?;
            data
        } else {
            inflate(input, &mut self.streams[stream_id], expected)?
        };
        match filter {
            0 => {
                for y in 0..height {
                    for x in 0..width {
                        let offset = (y * width + x) * 3;
                        write_pixel(
                            frame,
                            rect,
                            x,
                            y,
                            [data[offset], data[offset + 1], data[offset + 2], 255],
                        );
                    }
                }
            }
            1 => {
                for y in 0..height {
                    for x in 0..width {
                        let index = if palette.len() == 2 {
                            ((data[y * stride + x / 8] >> (7 - x % 8)) & 1) as usize
                        } else {
                            data[y * stride + x] as usize
                        };
                        let color = *palette
                            .get(index)
                            .context(super::RfbText("msg.ed31b35f9cbe95ca"))?;
                        write_pixel(frame, rect, x, y, color);
                    }
                }
            }
            2 => {
                let mut previous = vec![[0u8; 3]; width];
                let mut current = vec![[0u8; 3]; width];
                for y in 0..height {
                    for x in 0..width {
                        for component in 0..3 {
                            let left = if x == 0 {
                                0
                            } else {
                                current[x - 1][component] as i16
                            };
                            let above = previous[x][component] as i16;
                            let diagonal = if x == 0 {
                                0
                            } else {
                                previous[x - 1][component] as i16
                            };
                            let predicted = (left + above - diagonal).clamp(0, 255) as u8;
                            current[x][component] =
                                predicted.wrapping_add(data[(y * width + x) * 3 + component]);
                        }
                        let [r, g, b] = current[x];
                        write_pixel(frame, rect, x, y, [r, g, b, 255]);
                    }
                    std::mem::swap(&mut current, &mut previous);
                }
            }
            _ => anyhow::bail!(super::RfbFailure::TightFilter(filter)),
        }
        Ok(())
    }
}

fn jpeg(input: &mut impl Read, frame: &mut Framebuffer, rect: Rect) -> Result<()> {
    let length = compact_length(input)?;
    let mut encoded = vec![0; length];
    input.read_exact(&mut encoded)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(u32::from(rect.width));
    limits.max_image_height = Some(u32::from(rect.height));
    limits.max_alloc = Some(rect.width as u64 * rect.height as u64 * 8 + 64 * 1024 * 1024);
    let mut reader =
        image::ImageReader::with_format(Cursor::new(encoded), image::ImageFormat::Jpeg);
    reader.limits(limits);
    let image = reader
        .decode()
        .context(super::RfbText("msg.9cb82a9d6daddd6e"))?
        .to_rgba8();
    ensure!(
        image.dimensions() == (u32::from(rect.width), u32::from(rect.height)),
        super::RfbText("msg.d9f93be4cc670723")
    );
    for y in 0..rect.height as usize {
        let source = y * rect.width as usize * 4;
        let destination = ((rect.y as usize + y) * frame.width as usize + rect.x as usize) * 4;
        frame.pixels[destination..destination + rect.width as usize * 4]
            .copy_from_slice(&image.as_raw()[source..source + rect.width as usize * 4]);
    }
    Ok(())
}


