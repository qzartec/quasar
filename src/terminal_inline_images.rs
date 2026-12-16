use base64::Engine as _;
use flate2::read::ZlibDecoder;
use image::{ImageReader, Limits};
use std::collections::VecDeque;
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub const MAX_TAB_IMAGE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_GLOBAL_IMAGE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_IMAGE_DIMENSION: u32 = 4096;
pub const MAX_IMAGE_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
const MAX_SIXEL_COLORS: usize = 256;

static GLOBAL_INLINE_IMAGE_BYTES: AtomicUsize = AtomicUsize::new(0);
static NEXT_INLINE_IMAGE_ID: AtomicU64 = AtomicU64::new(1);



#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineImageEntry {
    pub id: u64,
    pub kitty_id: Option<u32>,
    
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub anchor_abs_row: usize,
    pub anchor_col: u16,
    pub display_cols: Option<u16>,
    pub display_rows: Option<u16>,
    pub alt_screen: bool,
}

impl InlineImageEntry {
    pub fn byte_len(&self) -> usize {
        self.rgba.len()
    }
}

#[derive(Clone, Debug)]
struct PendingKittyTransfer {
    action: u8,
    format: u32,
    compression: Option<u8>,
    src_width: u32,
    src_height: u32,
    display_cols: Option<u16>,
    display_rows: Option<u16>,
    kitty_id: Option<u32>,
    quiet: u8,
    cursor_abs_row: usize,
    col: u16,
    alt: bool,
    b64_bytes: Vec<u8>,
    aborted: bool,
}

#[derive(Debug)]
pub struct InlineImageStore {
    entries: VecDeque<InlineImageEntry>,
    evicted_ids: Vec<u64>,
    tab_bytes: usize,
    max_tab_bytes: usize,
    max_global_bytes: usize,
    pending_kitty: Option<PendingKittyTransfer>,
    enabled: bool,
}

impl Default for InlineImageStore {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for InlineImageStore {
    fn drop(&mut self) {
        self.clear_all();
    }
}

impl InlineImageStore {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            evicted_ids: Vec::new(),
            tab_bytes: 0,
            max_tab_bytes: MAX_TAB_IMAGE_BYTES,
            max_global_bytes: MAX_GLOBAL_IMAGE_BYTES,
            pending_kitty: None,
            enabled: true,
        }
    }

    

    pub fn set_user_enabled(&mut self, user_enabled: bool, is_prod: bool, minimalist_mode: bool) {
        let allowed = user_enabled && is_inline_graphics_allowed(is_prod, minimalist_mode);
        self.enabled = allowed;
        if !allowed {
            self.clear_all();
        }
    }

    pub fn take_evicted_ids(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.evicted_ids)
    }

    pub fn drain_all_image_ids(&mut self) -> Vec<u64> {
        self.clear_all();
        self.take_evicted_ids()
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    

    

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    

    pub fn visible_entries(&self, alt_screen: bool) -> impl Iterator<Item = &InlineImageEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.alt_screen == alt_screen)
    }

    pub fn clear_alt_layer(&mut self) {
        let mut freed = 0usize;
        let evicted = &mut self.evicted_ids;
        self.entries.retain(|entry| {
            if entry.alt_screen {
                freed = freed.saturating_add(entry.byte_len());
                evicted.push(entry.id);
                false
            } else {
                true
            }
        });
        if let Some(pending) = &self.pending_kitty {
            if pending.alt {
                self.pending_kitty = None;
            }
        }
        if freed > 0 {
            self.tab_bytes = self.tab_bytes.saturating_sub(freed);
            release_global_bytes(freed);
        }
    }

    pub fn clear_all(&mut self) {
        let freed = self.tab_bytes;
        for entry in self.entries.drain(..) {
            self.evicted_ids.push(entry.id);
        }
        self.pending_kitty = None;
        self.tab_bytes = 0;
        if freed > 0 {
            release_global_bytes(freed);
        }
    }

    pub fn process_osc1337_raw(
        &mut self,
        payload: &[u8],
        cursor_abs_row: usize,
        col: u16,
        alt: bool,
    ) {
        if !self.enabled || payload.len() > MAX_IMAGE_PAYLOAD_BYTES * 4 / 3 + 4096 {
            return;
        }
        let Some(rest) = payload.strip_prefix(b"File=") else {
            return;
        };
        let Some(colon_pos) = rest.iter().position(|&b| b == b':') else {
            return;
        };
        let Ok(args) = std::str::from_utf8(&rest[..colon_pos]) else {
            return;
        };
        let base64_body = &rest[colon_pos + 1..];
        self.process_osc1337(args, base64_body, cursor_abs_row, col, alt);
    }

    pub fn process_osc1337(
        &mut self,
        args: &str,
        base64_body: &[u8],
        cursor_abs_row: usize,
        col: u16,
        alt: bool,
    ) {
        if !self.enabled {
            return;
        }
        let mut inline_enabled = false;
        let mut display_cols = None;
        let mut display_rows = None;
        for part in args.split(';') {
            let trimmed = part.trim();
            if let Some((key, val)) = trimmed.split_once('=') {
                match key.trim() {
                    "inline" => {
                        inline_enabled = val.trim() == "1";
                    }
                    "width" => {
                        display_cols = parse_osc1337_cells(val.trim());
                    }
                    "height" => {
                        display_rows = parse_osc1337_cells(val.trim());
                    }
                    _ => {}
                }
            }
        }
        if !inline_enabled {
            return;
        }
        let Some(decoded) = decode_base64_bounded(base64_body, MAX_IMAGE_PAYLOAD_BYTES) else {
            return;
        };
        let Some((width, height, rgba)) = decode_encoded_image(&decoded, self.max_tab_bytes) else {
            return;
        };
        let _ = self.insert_image(
            None,
            
            width,
            height,
            rgba,
            cursor_abs_row,
            col,
            display_cols,
            display_rows,
            alt,
        );
    }

    pub fn process_kitty_apc(
        &mut self,
        payload: &[u8],
        cursor_abs_row: usize,
        col: u16,
        alt: bool,
    ) -> Option<Vec<u8>> {
        if !self.enabled {
            return None;
        }
        let body = payload.strip_prefix(b"G").unwrap_or(payload);
        let (control_bytes, data_bytes) = match body.iter().position(|&b| b == b';') {
            Some(pos) => (&body[..pos], &body[pos + 1..]),
            None => (body, &[][..]),
        };
        let control_str = std::str::from_utf8(control_bytes).ok()?;
        let params = parse_kitty_params(control_str);

        if params.action == Some(b'd') {
            self.handle_kitty_delete(params.delete_selector, params.kitty_id, alt);
            return None;
        }

        let is_more = params.more == 1;
        let is_continuation = self.pending_kitty.is_some();

        if is_continuation {
            let mut pending = self.pending_kitty.take()?;
            if pending.aborted {
                let kitty_id = pending.kitty_id;
                let quiet = pending.quiet;
                if is_more {
                    self.pending_kitty = Some(pending);
                }
                return kitty_error_response(kitty_id, quiet, "ENOBUFS");
            }
            if !data_bytes.is_empty() {
                if !append_b64_bounded(
                    &mut pending.b64_bytes,
                    data_bytes,
                    max_b64_len_for(MAX_IMAGE_PAYLOAD_BYTES),
                ) {
                    pending.aborted = true;
                    pending.b64_bytes.clear();
                    if is_more {
                        self.pending_kitty = Some(pending);
                        return None;
                    }
                    return kitty_error_response(pending.kitty_id, pending.quiet, "EINVAL");
                }
            }
            if is_more {
                self.pending_kitty = Some(pending);
                return None;
            }
            return self.finalize_kitty_transfer(pending);
        }

        let mut b64_bytes = Vec::new();
        if !append_b64_bounded(
            &mut b64_bytes,
            data_bytes,
            max_b64_len_for(MAX_IMAGE_PAYLOAD_BYTES),
        ) {
            return kitty_error_response(params.kitty_id, params.quiet, "EINVAL");
        }

        let transfer = PendingKittyTransfer {
            action: params.action.unwrap_or(b'T'),
            format: params.format.unwrap_or(32),
            compression: params.compression,
            src_width: params.src_width,
            src_height: params.src_height,
            display_cols: params.display_cols,
            display_rows: params.display_rows,
            kitty_id: params.kitty_id,
            quiet: params.quiet,
            cursor_abs_row,
            col,
            alt,
            b64_bytes,
            aborted: false,
        };

        if is_more {
            self.pending_kitty = Some(transfer);
            return None;
        }

        self.finalize_kitty_transfer(transfer)
    }

    pub fn process_sixel_dcs(
        &mut self,
        params: &[u16],
        data: &[u8],
        cursor_abs_row: usize,
        col: u16,
        alt: bool,
    ) {
        if !self.enabled || data.is_empty() || data.len() > MAX_IMAGE_PAYLOAD_BYTES {
            return;
        }
        let transparent_bg = params.get(1).copied().unwrap_or(0) == 1;
        let Some((width, height, rgba)) = decode_sixel(data, transparent_bg, self.max_tab_bytes)
        else {
            return;
        };
        let _ = self.insert_image(
            None,
            
            width,
            height,
            rgba,
            cursor_abs_row,
            col,
            None,
            None,
            alt,
        );
    }

    fn finalize_kitty_transfer(&mut self, transfer: PendingKittyTransfer) -> Option<Vec<u8>> {
        let Some(raw_bytes) =
            decode_base64_bounded(&transfer.b64_bytes, MAX_IMAGE_PAYLOAD_BYTES)
        else {
            return kitty_error_response(transfer.kitty_id, transfer.quiet, "EINVAL");
        };
        let payload = if transfer.compression == Some(b'z') {
            match decompress_zlib_bounded(&raw_bytes, MAX_IMAGE_PAYLOAD_BYTES) {
                Some(bytes) => bytes,
                None => {
                    return kitty_error_response(transfer.kitty_id, transfer.quiet, "EINVAL");
                }
            }
        } else {
            raw_bytes
        };

        let decoded = match transfer.format {
            100 => decode_encoded_image(&payload, self.max_tab_bytes),
            32 => decode_raw_pixels(
                &payload,
                transfer.src_width,
                transfer.src_height,
                4,
                self.max_tab_bytes,
            ),
            24 => decode_raw_pixels(
                &payload,
                transfer.src_width,
                transfer.src_height,
                3,
                self.max_tab_bytes,
            ),
            _ => None,
        };

        let Some((width, height, rgba)) = decoded else {
            return kitty_error_response(transfer.kitty_id, transfer.quiet, "EINVAL");
        };

        if transfer.action == b'q' {
            return kitty_ok_response(transfer.kitty_id, transfer.quiet);
        }

        if self.insert_image(
            transfer.kitty_id,
            
            width,
            height,
            rgba,
            transfer.cursor_abs_row,
            transfer.col,
            transfer.display_cols,
            transfer.display_rows,
            transfer.alt,
        ) {
            kitty_ok_response(transfer.kitty_id, transfer.quiet)
        } else {
            kitty_error_response(transfer.kitty_id, transfer.quiet, "ENOMEM")
        }
    }

    fn handle_kitty_delete(&mut self, selector: Option<u8>, kitty_id: Option<u32>, alt: bool) {
        let mut freed = 0usize;
        let evicted = &mut self.evicted_ids;
        match selector.unwrap_or(b'a') {
            b'a' | b'A' => {
                self.entries.retain(|entry| {
                    if entry.alt_screen == alt {
                        freed = freed.saturating_add(entry.byte_len());
                        evicted.push(entry.id);
                        false
                    } else {
                        true
                    }
                });
            }
            b'i' | b'I' => {
                if let Some(target_id) = kitty_id {
                    self.entries.retain(|entry| {
                        if entry.kitty_id == Some(target_id) {
                            freed = freed.saturating_add(entry.byte_len());
                            evicted.push(entry.id);
                            false
                        } else {
                            true
                        }
                    });
                }
            }
            _ => {}
        }
        if freed > 0 {
            self.tab_bytes = self.tab_bytes.saturating_sub(freed);
            release_global_bytes(freed);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_image(
        &mut self,
        kitty_id: Option<u32>,
        
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        anchor_abs_row: usize,
        anchor_col: u16,
        display_cols: Option<u16>,
        display_rows: Option<u16>,
        alt_screen: bool,
    ) -> bool {
        if width == 0
            || height == 0
            || width > MAX_IMAGE_DIMENSION
            || height > MAX_IMAGE_DIMENSION
        {
            return false;
        }
        let byte_len = rgba.len();
        if byte_len == 0 || byte_len > self.max_tab_bytes || byte_len > self.max_global_bytes {
            return false;
        }

        while self.tab_bytes.saturating_add(byte_len) > self.max_tab_bytes {
            let Some(evicted) = self.entries.pop_front() else {
                break;
            };
            let evicted_bytes = evicted.byte_len();
            self.evicted_ids.push(evicted.id);
            self.tab_bytes = self.tab_bytes.saturating_sub(evicted_bytes);
            release_global_bytes(evicted_bytes);
        }

        while !try_reserve_global_bytes(byte_len, self.max_global_bytes) {
            let Some(evicted) = self.entries.pop_front() else {
                return false;
            };
            let evicted_bytes = evicted.byte_len();
            self.evicted_ids.push(evicted.id);
            self.tab_bytes = self.tab_bytes.saturating_sub(evicted_bytes);
            release_global_bytes(evicted_bytes);
        }

        let id = NEXT_INLINE_IMAGE_ID.fetch_add(1, Ordering::Relaxed);
        self.tab_bytes = self.tab_bytes.saturating_add(byte_len);
        self.entries.push_back(InlineImageEntry {
            id,
            kitty_id,
            
            width,
            height,
            rgba,
            anchor_abs_row,
            anchor_col,
            display_cols,
            display_rows,
            alt_screen,
        });
        true
    }
}

pub fn is_inline_graphics_allowed(is_prod: bool, minimalist_mode: bool) -> bool {
    !is_prod && !minimalist_mode
}



#[derive(Default, Debug)]
pub struct KittyApcScanner {
    in_apc: bool,
    saw_esc: bool,
    checking_prefix: bool,
    buffer: Vec<u8>,
    aborted: bool,
}

impl KittyApcScanner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn scan(&mut self, input: &[u8], mut on_kitty_apc: impl FnMut(&[u8])) {
        if !self.in_apc && !self.saw_esc && !input.contains(&0x1b) {
            return;
        }
        for &byte in input {
            if self.in_apc {
                if self.saw_esc {
                    self.saw_esc = false;
                    if byte == b'\\' {
                        if !self.aborted && !self.buffer.is_empty() {
                            on_kitty_apc(&self.buffer);
                        }
                        self.buffer.clear();
                        self.in_apc = false;
                        self.aborted = false;
                        continue;
                    }
                    if !self.aborted {
                        self.push_apc_byte(0x1b);
                        self.push_apc_byte(byte);
                    }
                } else if byte == 0x1b {
                    self.saw_esc = true;
                } else if !self.aborted {
                    self.push_apc_byte(byte);
                }
            } else if self.checking_prefix {
                self.checking_prefix = false;
                if byte == b'G' {
                    self.in_apc = true;
                    self.aborted = false;
                    self.buffer.clear();
                    self.buffer.push(b'G');
                }
            } else if self.saw_esc {
                self.saw_esc = false;
                if byte == b'_' {
                    self.checking_prefix = true;
                } else if byte == 0x1b {
                    self.saw_esc = true;
                }
            } else if byte == 0x1b {
                self.saw_esc = true;
            }
        }
    }

    fn push_apc_byte(&mut self, byte: u8) {
        if self.buffer.len() >= MAX_IMAGE_PAYLOAD_BYTES * 4 / 3 + 4096 {
            self.aborted = true;
            self.buffer.clear();
        } else {
            self.buffer.push(byte);
        }
    }
}

#[derive(Default)]
struct KittyParams {
    action: Option<u8>,
    format: Option<u32>,
    compression: Option<u8>,
    more: u8,
    src_width: u32,
    src_height: u32,
    display_cols: Option<u16>,
    display_rows: Option<u16>,
    kitty_id: Option<u32>,
    quiet: u8,
    delete_selector: Option<u8>,
}

fn parse_kitty_params(control: &str) -> KittyParams {
    let mut out = KittyParams::default();
    for pair in control.split(',') {
        let Some((key, val)) = pair.split_once('=') else {
            continue;
        };
        match key {
            "a" => out.action = val.as_bytes().first().copied(),
            "f" => out.format = val.parse::<u32>().ok(),
            "o" => out.compression = val.as_bytes().first().copied(),
            "m" => out.more = val.parse::<u8>().unwrap_or(0),
            "s" => out.src_width = val.parse::<u32>().unwrap_or(0),
            "v" => out.src_height = val.parse::<u32>().unwrap_or(0),
            "c" => out.display_cols = val.parse::<u16>().ok().filter(|&n| n > 0),
            "r" => out.display_rows = val.parse::<u16>().ok().filter(|&n| n > 0),
            "i" => out.kitty_id = val.parse::<u32>().ok().filter(|&n| n > 0),
            "q" => out.quiet = val.parse::<u8>().unwrap_or(0),
            "d" => out.delete_selector = val.as_bytes().first().copied(),
            _ => {}
        }
    }
    out
}

fn kitty_ok_response(kitty_id: Option<u32>, quiet: u8) -> Option<Vec<u8>> {
    if quiet >= 1 {
        return None;
    }
    let id = kitty_id?;
    Some(format!("\x1b_Gi={id};OK\x1b\\").into_bytes())
}

fn kitty_error_response(kitty_id: Option<u32>, quiet: u8, code: &str) -> Option<Vec<u8>> {
    if quiet >= 2 {
        return None;
    }
    let id = kitty_id?;
    Some(format!("\x1b_Gi={id};{code}\x1b\\").into_bytes())
}

fn parse_osc1337_cells(val: &str) -> Option<u16> {
    if val.ends_with("px") || val.ends_with('%') || val == "auto" {
        return None;
    }
    val.parse::<u16>().ok().filter(|&n| n > 0)
}

fn max_b64_len_for(max_decoded_bytes: usize) -> usize {
    max_decoded_bytes
        .saturating_add(2)
        .saturating_div(3)
        .saturating_mul(4)
        .saturating_add(4)
}

fn append_b64_bounded(dst: &mut Vec<u8>, input: &[u8], max_b64_len: usize) -> bool {
    let added = input.iter().filter(|b| !b.is_ascii_whitespace()).count();
    if dst.len().saturating_add(added) > max_b64_len {
        return false;
    }
    dst.reserve(added);
    for &b in input {
        if !b.is_ascii_whitespace() {
            dst.push(b);
        }
    }
    true
}

fn decode_base64_bounded(input: &[u8], max_decoded_bytes: usize) -> Option<Vec<u8>> {
    let cleaned_len = input
        .iter()
        .filter(|b| !b.is_ascii_whitespace())
        .count();
    let max_b64_len = max_b64_len_for(max_decoded_bytes);
    if cleaned_len > max_b64_len {
        return None;
    }
    if cleaned_len == input.len() {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(input)
            .ok()?;
        (decoded.len() <= max_decoded_bytes).then_some(decoded)
    } else {
        let mut cleaned = Vec::with_capacity(cleaned_len);
        for &b in input {
            if !b.is_ascii_whitespace() {
                cleaned.push(b);
            }
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&cleaned)
            .ok()?;
        (decoded.len() <= max_decoded_bytes).then_some(decoded)
    }
}

fn decompress_zlib_bounded(compressed: &[u8], max_raw_bytes: usize) -> Option<Vec<u8>> {
    let mut decoder = ZlibDecoder::new(Cursor::new(compressed)).take(
        u64::try_from(max_raw_bytes)
            .ok()?
            .saturating_add(1),
    );
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).ok()?;
    if out.len() > max_raw_bytes {
        return None;
    }
    Some(out)
}

fn decode_encoded_image(bytes: &[u8], max_alloc_bytes: usize) -> Option<(u32, u32, Vec<u8>)> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(u64::try_from(max_alloc_bytes.max(1024 * 1024)).unwrap_or(u64::MAX));
    reader.limits(limits);
    let (w, h) = reader.into_dimensions().ok()?;
    if w == 0 || h == 0 || w > MAX_IMAGE_DIMENSION || h > MAX_IMAGE_DIMENSION {
        return None;
    }
    let rgba_bytes = usize::try_from(w)
        .ok()?
        .checked_mul(usize::try_from(h).ok()?)?
        .checked_mul(4)?;
    if rgba_bytes > max_alloc_bytes {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(u64::try_from(max_alloc_bytes.max(1024 * 1024)).unwrap_or(u64::MAX));
    reader.limits(limits);
    let decoded = reader.decode().ok()?;
    let rgba = decoded.to_rgba8();
    let (dw, dh) = rgba.dimensions();
    if dw == 0 || dh == 0 || dw > MAX_IMAGE_DIMENSION || dh > MAX_IMAGE_DIMENSION {
        return None;
    }
    let raw = rgba.into_raw();
    (raw.len() <= max_alloc_bytes).then_some((dw, dh, raw))
}

fn decode_raw_pixels(
    payload: &[u8],
    width: u32,
    height: u32,
    channels: usize,
    max_alloc_bytes: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIMENSION
        || height > MAX_IMAGE_DIMENSION
    {
        return None;
    }
    let pixel_count = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?;
    let expected_in = pixel_count.checked_mul(channels)?;
    let expected_rgba = pixel_count.checked_mul(4)?;
    if payload.len() != expected_in || expected_rgba > max_alloc_bytes {
        return None;
    }
    if channels == 4 {
        return Some((width, height, payload.to_vec()));
    }
    let mut rgba = Vec::with_capacity(expected_rgba);
    for chunk in payload.chunks_exact(3) {
        rgba.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
    }
    Some((width, height, rgba))
}

fn default_sixel_palette() -> [[u8; 4]; MAX_SIXEL_COLORS] {
    let mut pal = [[0, 0, 0, 255]; MAX_SIXEL_COLORS];
    let base: [[u8; 3]; 16] = [
        [0, 0, 0],
        [51, 51, 204],
        [204, 51, 51],
        [51, 204, 51],
        [204, 51, 204],
        [51, 204, 204],
        [204, 204, 51],
        [135, 135, 135],
        [66, 66, 66],
        [84, 84, 153],
        [153, 84, 84],
        [84, 153, 84],
        [153, 84, 153],
        [84, 153, 153],
        [153, 153, 84],
        [204, 204, 204],
    ];
    for (idx, rgb) in base.iter().enumerate() {
        pal[idx] = [rgb[0], rgb[1], rgb[2], 255];
    }
    pal
}

fn hls_to_rgb(h_deg: u16, l_pct: u16, s_pct: u16) -> [u8; 3] {
    let h = f32::from(h_deg % 360) / 360.0;
    let l = f32::from(l_pct.min(100)) / 100.0;
    let s = f32::from(s_pct.min(100)) / 100.0;
    if s <= 0.0 {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return [v, v, v];
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let r = (hue2rgb(h + 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    let g = (hue2rgb(h) * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = (hue2rgb(h - 1.0 / 3.0) * 255.0).round().clamp(0.0, 255.0) as u8;
    [r, g, b]
}

fn decode_sixel(
    data: &[u8],
    transparent_bg: bool,
    max_alloc_bytes: usize,
) -> Option<(u32, u32, Vec<u8>)> {
    let mut palette = default_sixel_palette();
    let mut color_idx: usize = 0;
    let mut x: u32 = 0;
    let mut y: u32 = 0;
    let mut max_x: u32 = 0;
    let mut max_y: u32 = 0;
    let mut raster_w: u32 = 0;
    let mut raster_h: u32 = 0;

    let mut ops: Vec<(u32, u32, u8, [u8; 4])> = Vec::new();
    let mut i = 0usize;

    while i < data.len() {
        let b = data[i];
        i += 1;
        match b {
            b'"' => {
                let nums = read_sixel_params(data, &mut i);
                if let Some(&ph) = nums.get(2) {
                    if ph > MAX_IMAGE_DIMENSION {
                        return None;
                    }
                    raster_w = ph;
                }
                if let Some(&pv) = nums.get(3) {
                    if pv > MAX_IMAGE_DIMENSION {
                        return None;
                    }
                    raster_h = pv;
                }
            }
            b'#' => {
                let nums = read_sixel_params(data, &mut i);
                if let Some(&pc) = nums.first() {
                    let reg = usize::try_from(pc).unwrap_or(0) % MAX_SIXEL_COLORS;
                    color_idx = reg;
                    if nums.len() >= 5 {
                        let pu = nums[1];
                        let px = nums[2];
                        let py = nums[3];
                        let pz = nums[4];
                        if pu == 2 {
                            let r = ((px.min(100) * 255 + 50) / 100) as u8;
                            let g = ((py.min(100) * 255 + 50) / 100) as u8;
                            let bl = ((pz.min(100) * 255 + 50) / 100) as u8;
                            palette[reg] = [r, g, bl, 255];
                        } else if pu == 1 {
                            let rgb = hls_to_rgb(
                                u16::try_from(px.min(360)).unwrap_or(0),
                                u16::try_from(py.min(100)).unwrap_or(0),
                                u16::try_from(pz.min(100)).unwrap_or(0),
                            );
                            palette[reg] = [rgb[0], rgb[1], rgb[2], 255];
                        }
                    }
                }
            }
            b'!' => {
                let nums = read_sixel_params(data, &mut i);
                let repeat = nums.first().copied().unwrap_or(1).max(1);
                if i < data.len() {
                    let ch = data[i];
                    i += 1;
                    if (0x3f..=0x7e).contains(&ch) {
                        let bits = ch - 0x3f;
                        if x.saturating_add(repeat) > MAX_IMAGE_DIMENSION
                            || y.saturating_add(6) > MAX_IMAGE_DIMENSION
                        {
                            return None;
                        }
                        let color = palette[color_idx];
                        for _ in 0..repeat {
                            if bits != 0 {
                                ops.push((x, y, bits, color));
                            }
                            x += 1;
                        }
                        max_x = max_x.max(x);
                        max_y = max_y.max(y + 6);
                    }
                }
            }
            b'$' => {
                x = 0;
            }
            b'-' => {
                x = 0;
                y = y.saturating_add(6);
                if y > MAX_IMAGE_DIMENSION {
                    return None;
                }
            }
            0x3f..=0x7e => {
                let bits = b - 0x3f;
                if x.saturating_add(1) > MAX_IMAGE_DIMENSION
                    || y.saturating_add(6) > MAX_IMAGE_DIMENSION
                {
                    return None;
                }
                if bits != 0 {
                    ops.push((x, y, bits, palette[color_idx]));
                }
                x += 1;
                max_x = max_x.max(x);
                max_y = max_y.max(y + 6);
            }
            _ => {}
        }
    }

    let width = max_x.max(raster_w);
    let height = max_y.max(raster_h);
    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIMENSION
        || height > MAX_IMAGE_DIMENSION
    {
        return None;
    }

    let total_bytes = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?
        .checked_mul(4)?;
    if total_bytes > max_alloc_bytes {
        return None;
    }

    let bg = if transparent_bg {
        [0, 0, 0, 0]
    } else {
        palette[0]
    };
    let mut rgba = vec![0u8; total_bytes];
    if bg != [0, 0, 0, 0] {
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&bg);
        }
    }

    let w_usize = usize::try_from(width).ok()?;
    for (px, py, bits, color) in ops {
        for bit in 0..6u32 {
            if (bits & (1u8 << bit)) != 0 {
                let ry = py + bit;
                if px < width && ry < height {
                    let offset = (usize::try_from(ry).ok()? * w_usize + usize::try_from(px).ok()?) * 4;
                    rgba[offset..offset + 4].copy_from_slice(&color);
                }
            }
        }
    }

    Some((width, height, rgba))
}

fn read_sixel_params(data: &[u8], idx: &mut usize) -> Vec<u32> {
    let mut out = Vec::new();
    let mut current: Option<u32> = None;
    while *idx < data.len() {
        let b = data[*idx];
        if b.is_ascii_digit() {
            let digit = u32::from(b - b'0');
            current = Some(current.unwrap_or(0).saturating_mul(10).saturating_add(digit));
            *idx += 1;
        } else if b == b';' {
            out.push(current.unwrap_or(0));
            current = None;
            *idx += 1;
        } else {
            break;
        }
    }
    if let Some(val) = current {
        out.push(val);
    }
    out
}

fn try_reserve_global_bytes(bytes: usize, limit: usize) -> bool {
    let mut current = GLOBAL_INLINE_IMAGE_BYTES.load(Ordering::Relaxed);
    loop {
        let Some(next) = current.checked_add(bytes) else {
            return false;
        };
        if next > limit {
            return false;
        }
        match GLOBAL_INLINE_IMAGE_BYTES.compare_exchange_weak(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Relaxed,
        ) {
            Ok(_) => return true,
            Err(actual) => current = actual,
        }
    }
}

fn release_global_bytes(bytes: usize) {
    let mut current = GLOBAL_INLINE_IMAGE_BYTES.load(Ordering::Relaxed);
    loop {
        let next = current.saturating_sub(bytes);
        match GLOBAL_INLINE_IMAGE_BYTES.compare_exchange_weak(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Relaxed,
        ) {
            Ok(_) => return,
            Err(actual) => current = actual,
        }
    }
}


