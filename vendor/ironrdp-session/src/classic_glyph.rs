//! Bounded renderer for experimental FastIndex in classic desktop sessions.
//! The decoder accepts Cache Glyph Rev1 and Rev2 and limited GlyphIndex input.
//! The connector advertises only the experimental FastIndex capability.
#![allow(dead_code)]

const DEFAULT_LAYOUT: [(u16, usize); 10] = [
    (254, 4),
    (254, 4),
    (254, 8),
    (254, 8),
    (254, 16),
    (254, 32),
    (254, 64),
    (254, 128),
    (254, 256),
    (64, 256),
];
const GLYPH_UNICODE: u16 = 0x0100;
const DEFAULT_HORIZONTAL: u8 = 0x03;
const EQUAL_BITMAP_ADVANCE: u8 = 0x20;
const HORIZONTAL_HINTS: u8 = 0x10 | 0x40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OrderError {
    Truncated,
    Invalid,
    Unsupported,
    MissingGlyph,
    MissingFragment,
}

type Result<T> = std::result::Result<T, OrderError>;

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (prefix, tail) = self
            .0
            .split_at_checked(length)
            .ok_or(OrderError::Truncated)?;
        self.0 = tail;
        Ok(prefix)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn i16(&mut self) -> Result<i16> {
        let value = self.take(2)?;
        Ok(i16::from_le_bytes([value[0], value[1]]))
    }

    fn u16(&mut self) -> Result<u16> {
        let value = self.take(2)?;
        Ok(u16::from_le_bytes([value[0], value[1]]))
    }

    // MS-RDPEGDI 2.2.2.2.1.2.1.2, continuation bit followed by a big-endian magnitude.
    fn compact_unsigned(&mut self) -> Result<u16> {
        let first = self.byte()?;
        let high = u16::from(first & 0x7f);
        if first & 0x80 == 0 {
            Ok(high)
        } else {
            Ok((high << 8) | u16::from(self.byte()?))
        }
    }

    // MS-RDPEGDI 2.2.2.2.1.2.1.3, continuation and sign bits are separate.
    fn compact_signed(&mut self) -> Result<i16> {
        let first = self.byte()?;
        let mut magnitude = i16::from(first & 0x3f);
        if first & 0x80 != 0 {
            magnitude = (magnitude << 8) | i16::from(self.byte()?);
        }
        Ok(if first & 0x40 != 0 {
            -magnitude
        } else {
            magnitude
        })
    }

    fn coord(&mut self, prior: i16, delta: bool) -> Result<i16> {
        if !delta {
            return self.i16();
        }
        prior
            .checked_add(i16::from(self.byte()? as i8))
            .ok_or(OrderError::Invalid)
    }

    fn finish(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(OrderError::Invalid)
        }
    }
}

#[derive(Clone)]
struct Glyph {
    origin: (i16, i16),
    size: (u16, u16),
    mask: Box<[u8]>,
}

#[derive(Clone)]
pub struct GlyphCache {
    cells: [Vec<Option<Glyph>>; DEFAULT_LAYOUT.len()],
}

impl Default for GlyphCache {
    fn default() -> Self {
        Self {
            cells: std::array::from_fn(|id| (0..DEFAULT_LAYOUT[id].0).map(|_| None).collect()),
        }
    }
}

impl GlyphCache {
    /// Accepts one complete Rev1 secondary order without following records.
    /// A malformed order cannot replace part of the cache.
    pub fn store_revision1(&mut self, wire: &[u8]) -> Result<()> {
        self.store(wire, Revision::One)
    }

    /// Accepts one complete Rev2 secondary order without following records.
    pub fn store_revision2(&mut self, wire: &[u8]) -> Result<()> {
        self.store(wire, Revision::Two)
    }

    fn store(&mut self, wire: &[u8], revision: Revision) -> Result<()> {
        let (length, flags, kind) = secondary_header(wire)?;
        if length != wire.len() {
            return Err(OrderError::Invalid);
        }
        if kind != 0x03 {
            return Err(OrderError::Unsupported);
        }
        let mut src = Reader(&wire[6..]);
        let (id, count, unicode) = match revision {
            Revision::One => {
                if flags & !GLYPH_UNICODE != 0 {
                    return Err(OrderError::Unsupported);
                }
                (
                    usize::from(src.byte()?),
                    usize::from(src.byte()?),
                    flags & GLYPH_UNICODE != 0,
                )
            }
            Revision::Two => {
                let operations = (flags >> 4) & 0x0f;
                if operations & 0x02 == 0 || operations & !0x03 != 0 {
                    return Err(OrderError::Unsupported);
                }
                (
                    usize::from(flags & 0x0f),
                    usize::from(flags >> 8),
                    operations & 0x01 != 0,
                )
            }
        };
        let &(slots, max_cell_bytes) = DEFAULT_LAYOUT.get(id).ok_or(OrderError::Invalid)?;
        let mut updates = Vec::with_capacity(count);
        for _ in 0..count {
            let (index, origin, size) = match revision {
                Revision::One => (
                    src.u16()?,
                    (src.i16()?, src.i16()?),
                    (src.u16()?, src.u16()?),
                ),
                Revision::Two => (
                    u16::from(src.byte()?),
                    (src.compact_signed()?, src.compact_signed()?),
                    (src.compact_unsigned()?, src.compact_unsigned()?),
                ),
            };
            if index >= slots {
                return Err(OrderError::Invalid);
            }
            let row_bytes = usize::from(size.0).div_ceil(8);
            let bytes = row_bytes
                .checked_mul(usize::from(size.1))
                .ok_or(OrderError::Invalid)?;
            let padded = bytes.next_multiple_of(4);
            if padded > max_cell_bytes {
                return Err(OrderError::Invalid);
            }
            let mask = src.take(padded)?[..bytes].into();
            updates.push((usize::from(index), Glyph { origin, size, mask }));
        }
        if unicode {
            src.take(count * 2)?;
        }
        src.finish()?;
        for (index, glyph) in updates {
            self.cells[id][index] = Some(glyph);
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        for cache in &mut self.cells {
            for entry in cache {
                *entry = None;
            }
        }
    }

    /// Renders an order into an existing RGBA surface.
    /// Rectangles use half-open coordinates. Returns the touched pixel bounds.
    pub fn paint(
        &self,
        order: &GlyphIndex<'_>,
        frame: &mut [[u8; 4]],
        dimensions: (u16, u16),
        clip: Rect,
    ) -> Result<Option<Rect>> {
        self.paint_inner(order, Some(frame), dimensions, clip)
            .map(|(damage, _)| damage)
    }

    fn paint_inner(
        &self,
        order: &GlyphIndex<'_>,
        frame: Option<&mut [[u8; 4]]>,
        dimensions: (u16, u16),
        clip: Rect,
    ) -> Result<(Option<Rect>, usize)> {
        let width = usize::from(dimensions.0);
        if let Some(frame) = &frame {
            check_frame(frame, dimensions)?;
        }
        let cache = self.cells.get(order.cache_id).ok_or(OrderError::Invalid)?;
        let direction = order.direction;
        let (start, constant) = if direction.vertical {
            (order.origin.1, order.origin.0)
        } else {
            order.origin
        };
        let mut cursor = i32::from(start);
        let constant = i32::from(constant);
        let placements: Vec<_> = order
            .indices
            .iter()
            .enumerate()
            .map(|(position, &index)| {
                let glyph = cache
                    .get(usize::from(index))
                    .and_then(Option::as_ref)
                    .ok_or(OrderError::MissingGlyph)?;
                let base = match order.advance {
                    Advance::Fixed(increment) => {
                        let base = cursor;
                        cursor += direction.sign * i32::from(increment);
                        base
                    }
                    Advance::BitmapWidth => {
                        let base = cursor;
                        let size = if direction.vertical {
                            glyph.size.1
                        } else {
                            glyph.size.0
                        };
                        cursor += direction.sign * i32::from(size);
                        base
                    }
                    Advance::Explicit => {
                        *order.positions.get(position).ok_or(OrderError::Invalid)?
                    }
                };
                let (x, y) = if direction.vertical {
                    (constant, base)
                } else {
                    (base, constant)
                };
                Ok((
                    glyph,
                    x + i32::from(glyph.origin.0),
                    y + i32::from(glyph.origin.1),
                ))
            })
            .collect::<Result<_>>()?;

        let clip = clip.intersect(Rect {
            left: 0,
            top: 0,
            right: i32::from(dimensions.0),
            bottom: i32::from(dimensions.1),
        });
        let opaque = order
            .opaque
            .map(|(rect, color)| (clip.intersect(rect), color))
            .filter(|(rect, _)| rect.left < rect.right && rect.top < rect.bottom);
        let opaque_work = opaque.map_or(0, |(rect, _)| {
            (rect.right - rect.left) as usize * (rect.bottom - rect.top) as usize
        });
        let work = opaque_work
            + placements
                .iter()
                .map(|(glyph, _, _)| glyph.mask.len() * 8)
                .sum::<usize>();
        let Some(frame) = frame else {
            return Ok((None, work));
        };
        let mut dirty = None;
        if let Some((opaque, color)) = opaque {
            for y in opaque.top..opaque.bottom {
                let row = y as usize * width;
                frame[row + opaque.left as usize..row + opaque.right as usize].fill(color);
            }
            dirty = Some(opaque);
        }
        let clip = order.text_bounds.map_or(clip, |text| clip.intersect(text));
        for (glyph, left, top) in placements {
            let visible = clip.intersect(Rect {
                left,
                top,
                right: left + i32::from(glyph.size.0),
                bottom: top + i32::from(glyph.size.1),
            });
            if visible.left >= visible.right || visible.top >= visible.bottom {
                continue;
            }
            let row_bytes = usize::from(glyph.size.0).div_ceil(8);
            for y in visible.top..visible.bottom {
                let mask_row = (y - top) as usize * row_bytes;
                let frame_row = y as usize * width;
                for x in visible.left..visible.right {
                    let bit = (x - left) as usize;
                    if glyph.mask[mask_row + bit / 8] & (0x80 >> (bit % 8)) != 0 {
                        frame[frame_row + x as usize] = order.color;
                        let single = Rect {
                            left: x,
                            top: y,
                            right: x + 1,
                            bottom: y + 1,
                        };
                        dirty = Some(match dirty {
                            Some(rect) => rect.union(single),
                            None => single,
                        });
                    }
                }
            }
        }
        Ok((dirty, work))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    fn intersect(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

#[derive(Clone, Copy)]
enum Advance {
    Fixed(u8),
    BitmapWidth,
    Explicit,
}

/// Fully populated transparent, left-to-right horizontal order using direct indices.
pub struct GlyphIndex<'a> {
    direction: WritingDirection,
    cache_id: usize,
    advance: Advance,
    origin: (i16, i16),
    color: [u8; 4],
    indices: &'a [u8],
    positions: &'a [i32],
    text_bounds: Option<Rect>,
    opaque: Option<(Rect, [u8; 4])>,
}

impl<'a> GlyphIndex<'a> {
    pub fn parse(wire: &'a [u8]) -> Result<Self> {
        let mut src = Reader(wire);
        // Explicit type change, no bounds or omitted header flags, all 22 fields present.
        if src.take(5)? != [0x09, 0x1b, 0xff, 0xff, 0x3f] {
            return Err(OrderError::Unsupported);
        }
        let cache_id = usize::from(src.byte()?);
        if cache_id >= DEFAULT_LAYOUT.len() {
            return Err(OrderError::Invalid);
        }
        let acceleration = src.byte()?;
        if acceleration & !(EQUAL_BITMAP_ADVANCE | HORIZONTAL_HINTS) != DEFAULT_HORIZONTAL {
            return Err(OrderError::Unsupported);
        }
        let increment = src.byte()?;
        let advance = match (increment, acceleration & EQUAL_BITMAP_ADVANCE != 0) {
            (0, true) => Advance::BitmapWidth,
            (0, false) => return Err(OrderError::Unsupported),
            (increment, _) => Advance::Fixed(increment),
        };
        if src.byte()? != 1 {
            return Err(OrderError::Unsupported);
        }
        // BackColor is the glyph ink, ForeColor is unused for the transparent variant.
        let color = [src.byte()?, src.byte()?, src.byte()?, 255];
        src.take(3)?; // ForeColor
        src.take(8)?; // Text background rectangle
        if src.take(8)? != [0; 8] {
            return Err(OrderError::Invalid);
        }
        src.take(2)?; // Brush origin
        if src.take(2)? != [0; 2] {
            return Err(OrderError::Unsupported);
        }
        src.take(7)?; // Brush extra, ignored for solid
        let origin = (src.i16()?, src.i16()?);
        let count = usize::from(src.byte()?);
        let indices = src.take(count)?;
        if indices.iter().any(|&byte| byte >= 0xfe) {
            return Err(OrderError::Unsupported);
        }
        src.finish()?;
        Ok(Self {
            direction: WritingDirection {
                vertical: false,
                sign: 1,
            },
            cache_id,
            advance,
            origin,
            color,
            indices,
            positions: &[],
            text_bounds: None,
            opaque: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append_glyph(
        wire: &mut Vec<u8>,
        index: u16,
        origin: (i16, i16),
        size: (u16, u16),
        mask: &[u8],
    ) {
        wire.extend(index.to_le_bytes());
        wire.extend(origin.0.to_le_bytes());
        wire.extend(origin.1.to_le_bytes());
        wire.extend(size.0.to_le_bytes());
        wire.extend(size.1.to_le_bytes());
        wire.extend(mask);
    }

    fn fix_secondary_length(wire: &mut [u8]) {
        let length = i16::try_from(wire.len()).unwrap() - 13;
        wire[1..3].copy_from_slice(&length.to_le_bytes());
    }

    fn cache_glyph(mask: [u8; 4]) -> Vec<u8> {
        let mut wire = vec![3, 0, 0, 0, 1, 3, 7, 1];
        append_glyph(&mut wire, 4, (-1, -1), (9, 2), &mask);
        wire.extend(0x0416u16.to_le_bytes());
        fix_secondary_length(&mut wire);
        wire
    }

    fn index_glyphs(flags: u8, inc: u8, origin: (i16, i16), indices: &[u8]) -> Vec<u8> {
        let mut wire = vec![0x09, 0x1b, 0xff, 0xff, 0x3f, 7, flags, inc, 1, 41, 170, 15];
        wire.extend([0; 30]); // ForeColor, both rectangles, and solid brush
        wire.extend(origin.0.to_le_bytes());
        wire.extend(origin.1.to_le_bytes());
        wire.push(indices.len() as u8);
        wire.extend(indices);
        wire
    }

    fn desktop() -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: 20,
            bottom: 5,
        }
    }

    #[test]
    fn renders_literal_indices_with_correct_stride_rows_and_color() {
        let mut cache = GlyphCache::default();
        cache
            .store_revision1(&cache_glyph([0xc0, 0x80, 0x20, 0x00]))
            .unwrap();
        let wire = index_glyphs(DEFAULT_HORIZONTAL, 10, (0, 2), &[4, 4]);
        let order = GlyphIndex::parse(&wire).unwrap();
        let untouched = [11, 22, 33, 255];
        let mut frame = [untouched; 100];
        let mut expected = frame;
        for (x, y) in [(0, 1), (7, 1), (1, 2), (9, 1), (10, 1), (17, 1), (11, 2)] {
            expected[y * 20 + x] = [41, 170, 15, 255];
        }
        assert_eq!(
            cache.paint(&order, &mut frame, (20, 5), desktop()).unwrap(),
            Some(Rect {
                left: 0,
                top: 1,
                right: 18,
                bottom: 3
            })
        );
        assert_eq!(frame, expected);
    }

    #[test]
    fn truncated_or_oversized_cache_update_cannot_replace_a_valid_entry() {
        let mut cache = GlyphCache::default();
        let initial = cache_glyph([0x80, 0, 0, 0]);
        cache.store_revision1(&initial).unwrap();
        for end in 0..initial.len() {
            assert!(cache.store_revision1(&initial[..end]).is_err());
        }
        let mut invalid = vec![3, 0, 0, 0, 0, 3, 7, 2];
        append_glyph(&mut invalid, 4, (0, 0), (1, 1), &[0x40, 0, 0, 0]);
        append_glyph(&mut invalid, 5, (0, 0), (u16::MAX, u16::MAX), &[]);
        fix_secondary_length(&mut invalid);
        assert_eq!(cache.store_revision1(&invalid), Err(OrderError::Invalid));

        let order = index_glyphs(DEFAULT_HORIZONTAL, 10, (2, 2), &[4]);
        let order = GlyphIndex::parse(&order).unwrap();
        let mut frame = [[0; 4]; 100];
        assert_eq!(
            cache.paint(&order, &mut frame, (20, 5), desktop()).unwrap(),
            Some(Rect {
                left: 1,
                top: 1,
                right: 2,
                bottom: 2
            }),
        );
    }

    #[test]
    fn refuses_fragments_opaque_reversed_delta_and_incomplete_orders() {
        for (flags, increment, indices) in [
            (DEFAULT_HORIZONTAL, 10, &[4, 0xfe, 1][..]),
            (DEFAULT_HORIZONTAL, 10, &[4, 0xff, 1, 1][..]),
            (DEFAULT_HORIZONTAL | 0x08, 10, &[4][..]),
            (DEFAULT_HORIZONTAL, 0, &[4, 0][..]),
        ] {
            assert!(matches!(
                GlyphIndex::parse(&index_glyphs(flags, increment, (0, 0), indices)),
                Err(OrderError::Unsupported)
            ));
        }
        let mut wire = index_glyphs(DEFAULT_HORIZONTAL, 10, (0, 0), &[4]);
        for end in 0..wire.len() {
            assert!(GlyphIndex::parse(&wire[..end]).is_err());
        }
        wire[8] = 0;
        assert!(matches!(
            GlyphIndex::parse(&wire),
            Err(OrderError::Unsupported)
        ));
    }

    #[test]
    fn bitmap_advance_uses_width_and_missing_glyph_does_not_paint() {
        let mut cache = GlyphCache::default();
        cache
            .store_revision1(&cache_glyph([0x80, 0, 0, 0]))
            .unwrap();
        let wire = index_glyphs(
            DEFAULT_HORIZONTAL | EQUAL_BITMAP_ADVANCE,
            0,
            (2, 2),
            &[4, 5],
        );
        let order = GlyphIndex::parse(&wire).unwrap();
        let mut frame = [[0; 4]; 100];
        assert_eq!(
            cache.paint(&order, &mut frame, (20, 5), desktop()),
            Err(OrderError::MissingGlyph)
        );
        assert!(frame.iter().all(|pixel| *pixel == [0; 4]));

        let wire = index_glyphs(
            DEFAULT_HORIZONTAL | EQUAL_BITMAP_ADVANCE,
            0,
            (2, 2),
            &[4, 4],
        );
        let order = GlyphIndex::parse(&wire).unwrap();
        cache.paint(&order, &mut frame, (20, 5), desktop()).unwrap();
        assert_eq!(frame[21], [41, 170, 15, 255]);
        assert_eq!(frame[30], [41, 170, 15, 255]);
        cache.clear();
        assert_eq!(
            cache.paint(&order, &mut frame, (20, 5), desktop()),
            Err(OrderError::MissingGlyph)
        );
    }
}

// MS-RDPEGDI 2.2.2.2.1.1.2 and 3.2.5.1.1.1 maintain common primary
// history and one record per order type. Keep FastIndex and GlyphIndex history separate.
const PRIMARY_GLYPH: u8 = 0x1b;
const PRIMARY_FAST_INDEX: u8 = 0x13;

#[derive(Clone, Copy)]
struct WritingDirection {
    vertical: bool,
    sign: i32,
}

impl WritingDirection {
    fn parse(acceleration: u8) -> Result<Self> {
        if acceleration & 0x81 != 1 {
            return Err(OrderError::Unsupported);
        }
        let vertical = match acceleration & 0x06 {
            0x02 => false,
            0x04 => true,
            _ => return Err(OrderError::Unsupported),
        };
        Ok(Self {
            vertical,
            sign: if acceleration & 0x08 != 0 { -1 } else { 1 },
        })
    }
}
const MAX_PLACEMENTS: usize = 4096;
const FRAGMENT_SLOTS: usize = 256;

#[derive(Clone, Default)]
struct GlyphFields {
    cache_id: u8,
    acceleration: u8,
    increment: u8,
    opaque_redundant: u8,
    colors: [[u8; 3]; 2],
    rectangles: [i16; 8],
    brush: [u8; 11],
    origin: (i16, i16),
    data: Vec<u8>,
}

#[derive(Clone)]
struct PrimaryHistory {
    last_type: u8,
    bounds: [i16; 4],
    glyph: GlyphFields,
    fast_index: GlyphFields,
}

impl Default for PrimaryHistory {
    fn default() -> Self {
        Self {
            last_type: 1, // PATBLT
            bounds: [0; 4],
            glyph: GlyphFields::default(),
            fast_index: GlyphFields::default(),
        }
    }
}

impl PrimaryHistory {
    fn decode(&mut self, wire: &[u8]) -> Result<(usize, Option<Rect>)> {
        let mut reader = Reader(wire);
        let control = reader.byte()?;
        if control & 0x03 != 0x01 {
            return Err(OrderError::Unsupported);
        }
        if control & 0x08 != 0 {
            self.last_type = reader.byte()?;
        }
        let (flag_bytes, field_count): (usize, u32) = match self.last_type {
            PRIMARY_GLYPH => (3, 22),
            PRIMARY_FAST_INDEX => (2, 15),
            _ => return Err(OrderError::Unsupported),
        };
        let zero_flags = usize::from(control >> 6);
        let present_flag_bytes = flag_bytes
            .checked_sub(zero_flags)
            .ok_or(OrderError::Invalid)?;
        let encoded = reader.take(present_flag_bytes)?;
        let mut bytes = [0; 4];
        bytes[..encoded.len()].copy_from_slice(encoded);
        let flags = u32::from_le_bytes(bytes);
        if flags >> field_count != 0 {
            return Err(OrderError::Invalid);
        }

        let has_bounds = control & 0x04 != 0;
        let reuse_bounds = control & 0x20 != 0;
        if reuse_bounds && !has_bounds {
            return Err(OrderError::Invalid);
        }
        if has_bounds && !reuse_bounds {
            let encodings = reader.byte()?;
            for (index, bound) in self.bounds.iter_mut().enumerate() {
                let absolute = encodings & (1 << index) != 0;
                let delta = encodings & (0x10 << index) != 0;
                if absolute && delta {
                    return Err(OrderError::Invalid);
                }
                if absolute {
                    *bound = reader.i16()?;
                } else if delta {
                    let offset = i16::from(reader.byte()? as i8);
                    *bound = bound.checked_add(offset).ok_or(OrderError::Invalid)?;
                }
            }
        }
        // Bounds in the order are inclusive, the framebuffer API is half-open.
        let bounds = has_bounds.then(|| Rect {
            left: i32::from(self.bounds[0]),
            top: i32::from(self.bounds[1]),
            right: i32::from(self.bounds[2]) + 1,
            bottom: i32::from(self.bounds[3]) + 1,
        });

        let present = |index| flags & (1u32 << index) != 0;
        if self.last_type == PRIMARY_FAST_INDEX {
            let fields = &mut self.fast_index;
            let delta = control & 0x10 != 0;
            if present(0) {
                fields.cache_id = reader.byte()?;
            }
            if present(1) {
                fields.increment = reader.byte()?;
                fields.acceleration = reader.byte()?;
            }
            for (index, color) in fields.colors.iter_mut().enumerate() {
                if present(2 + index) {
                    color.copy_from_slice(reader.take(3)?);
                }
            }
            for (index, component) in fields.rectangles.iter_mut().enumerate() {
                if present(4 + index) {
                    *component = reader.coord(*component, delta)?;
                }
            }
            if present(12) {
                fields.origin.0 = reader.coord(fields.origin.0, delta)?;
            }
            if present(13) {
                fields.origin.1 = reader.coord(fields.origin.1, delta)?;
            }
            if present(14) {
                let count = usize::from(reader.byte()?);
                fields.data.clear();
                fields.data.extend_from_slice(reader.take(count)?);
            }
            return Ok((wire.len() - reader.0.len(), bounds));
        }
        let fields = &mut self.glyph;
        for (index, byte) in [
            &mut fields.cache_id,
            &mut fields.acceleration,
            &mut fields.increment,
            &mut fields.opaque_redundant,
        ]
        .into_iter()
        .enumerate()
        {
            if present(index) {
                *byte = reader.byte()?;
            }
        }
        for (index, color) in fields.colors.iter_mut().enumerate() {
            if present(4 + index) {
                color.copy_from_slice(reader.take(3)?);
            }
        }
        // This order's rectangles, X and Y are fixed signed 16-bit fields,
        // unlike the Coord-typed positions in orders such as FastIndex.
        for (index, value) in fields.rectangles.iter_mut().enumerate() {
            if present(6 + index) {
                *value = reader.i16()?;
            }
        }
        for (index, value) in fields.brush[..4].iter_mut().enumerate() {
            if present(14 + index) {
                *value = reader.byte()?;
            }
        }
        if present(18) {
            fields.brush[4..].copy_from_slice(reader.take(7)?);
        }
        if present(19) {
            fields.origin.0 = reader.i16()?;
        }
        if present(20) {
            fields.origin.1 = reader.i16()?;
        }
        if present(21) {
            let count = usize::from(reader.byte()?);
            fields.data.clear();
            fields.data.extend_from_slice(reader.take(count)?);
        }
        Ok((wire.len() - reader.0.len(), bounds))
    }
}

#[derive(Clone)]
struct Fragment {
    data: Box<[u8]>,
    implicit_distances: Option<Box<[i32]>>,
}

struct FragmentPlan {
    indices: Vec<u8>,
    positions: Vec<i32>,
    additions: Vec<(usize, Fragment)>,
}

fn draw_distance(reader: &mut Reader<'_>) -> Result<i32> {
    match reader.byte()? {
        short @ 0..=0x7f => Ok(i32::from(short)),
        0x80 => {
            let distance = reader.u16()?;
            if distance <= 0x7f {
                return Err(OrderError::Invalid);
            }
            Ok(i32::from(distance))
        }
        _ => Err(OrderError::Invalid),
    }
}

impl FragmentPlan {
    fn draw_index(&mut self, index: u8, position: Option<i32>) -> Result<()> {
        if index >= 0xfe || self.indices.len() == MAX_PLACEMENTS {
            return Err(OrderError::Invalid);
        }
        self.indices.push(index);
        if let Some(position) = position {
            self.positions.push(position);
        }
        Ok(())
    }

    fn decode(
        data: &[u8],
        cached: &[Option<Fragment>; FRAGMENT_SLOTS],
        advance: Advance,
        cache: &[Option<Glyph>],
        start: i16,
        direction: WritingDirection,
    ) -> Result<Self> {
        let explicit = matches!(advance, Advance::Explicit);
        let sign = direction.sign;
        let mut reader = Reader(data);
        let mut plan = Self {
            indices: Vec::with_capacity(data.len()),
            positions: Vec::new(),
            additions: Vec::new(),
        };
        let mut literal_start = 0;
        let mut glyph_position = i32::from(start);
        let mut fragment_origin = glyph_position;
        while !reader.0.is_empty() {
            let cursor = data.len() - reader.0.len();
            match reader.byte()? {
                0xff => {
                    let index = usize::from(reader.byte()?);
                    let size = usize::from(reader.byte()?);
                    if size == 0 || size != cursor - literal_start {
                        return Err(OrderError::Invalid);
                    }
                    let literal = &data[literal_start..cursor];
                    let implicit_distances = if explicit {
                        None
                    } else {
                        let mut distance = 0;
                        let mut offsets = Vec::with_capacity(literal.len());
                        for &glyph in literal {
                            offsets.push(distance);
                            let step = match advance {
                                Advance::Fixed(step) => i32::from(step),
                                Advance::BitmapWidth => {
                                    let glyph = cache
                                        .get(usize::from(glyph))
                                        .and_then(Option::as_ref)
                                        .ok_or(OrderError::MissingGlyph)?;
                                    i32::from(if direction.vertical {
                                        glyph.size.1
                                    } else {
                                        glyph.size.0
                                    })
                                }
                                Advance::Explicit => unreachable!(),
                            };
                            distance += step;
                        }
                        Some(offsets.into_boxed_slice())
                    };
                    plan.additions.push((
                        index,
                        Fragment {
                            data: literal.into(),
                            implicit_distances,
                        },
                    ));
                    literal_start = data.len() - reader.0.len();
                }
                0xfe => {
                    let index = usize::from(reader.byte()?);
                    let fragment = cached[index].as_ref().ok_or(OrderError::MissingFragment)?;
                    if explicit {
                        fragment_origin = fragment_origin
                            .checked_add(sign * draw_distance(&mut reader)?)
                            .ok_or(OrderError::Invalid)?;
                        glyph_position = fragment_origin;
                    }
                    let implicit_distances = fragment.implicit_distances.as_deref();
                    let mut fragment = Reader(&fragment.data);
                    let mut ordinal = 0;
                    while !fragment.0.is_empty() {
                        let glyph = fragment.byte()?;
                        match implicit_distances {
                            Some(offsets) if explicit => {
                                // The use-site delta sets the fragment origin.
                                // Preserve producer spacing where the bytes have no deltas.
                                glyph_position = fragment_origin
                                    .checked_add(sign * offsets[ordinal])
                                    .ok_or(OrderError::Invalid)?;
                            }
                            Some(_) => {}
                            None => {
                                let distance = draw_distance(&mut fragment)?;
                                if explicit && ordinal != 0 {
                                    glyph_position = glyph_position
                                        .checked_add(sign * distance)
                                        .ok_or(OrderError::Invalid)?;
                                }
                            }
                        }
                        plan.draw_index(glyph, explicit.then_some(glyph_position))?;
                        ordinal += 1;
                    }
                    literal_start = data.len() - reader.0.len();
                }
                index => {
                    if explicit {
                        glyph_position = glyph_position
                            .checked_add(sign * draw_distance(&mut reader)?)
                            .ok_or(OrderError::Invalid)?;
                        if cursor == literal_start {
                            fragment_origin = glyph_position;
                        }
                    }
                    plan.draw_index(index, explicit.then_some(glyph_position))?;
                }
            }
        }
        Ok(plan)
    }
}

fn inclusive_rect(values: &[i16]) -> Result<Rect> {
    let [left, top, right, bottom] = values else {
        return Err(OrderError::Invalid);
    };
    if left > right || top > bottom {
        return Err(OrderError::Invalid);
    }
    Ok(Rect {
        left: i32::from(*left),
        top: i32::from(*top),
        right: i32::from(*right) + 1,
        bottom: i32::from(*bottom) + 1,
    })
}

fn fast_opaque(fields: &GlyphFields) -> Result<[i16; 4]> {
    let [
        bk_left,
        bk_top,
        bk_right,
        bk_bottom,
        mut left,
        top,
        mut right,
        bottom,
    ] = fields.rectangles;
    if bottom == i16::MIN {
        return match top {
            0x0f => Ok([bk_left, bk_top, bk_right, bk_bottom]),
            0x0d => Ok([bk_left, bk_top, right, bk_bottom]),
            _ => Err(OrderError::Invalid),
        };
    }
    if left == 0 {
        left = bk_left;
    }
    if right == 0 {
        right = bk_right;
    }
    Ok([left, top, right, bottom])
}

/// Per-activation classic glyph order state. Use only for trusted order dispatch
/// that has confirmed the format and precisely bounded the input slice.
#[derive(Clone)]
pub struct GlyphSession {
    pub glyphs: GlyphCache,
    history: PrimaryHistory,
    channel_offsets: [usize; 4],
    fragments: [Option<Fragment>; FRAGMENT_SLOTS],
}

impl Default for GlyphSession {
    fn default() -> Self {
        Self {
            glyphs: GlyphCache::default(),
            history: PrimaryHistory::default(),
            channel_offsets: [0, 1, 2, 3],
            fragments: std::array::from_fn(|_| None),
        }
    }
}

impl GlyphSession {
    pub(crate) fn set_channel_offsets(&mut self, channel_offsets: [usize; 4]) {
        self.channel_offsets = channel_offsets;
    }

    fn display_color(&self, color: [u8; 3]) -> [u8; 4] {
        let mut result = [255; 4];
        for (value, &offset) in color.into_iter().zip(&self.channel_offsets) {
            result[offset] = value;
        }
        result
    }

    pub fn reset(&mut self) {
        self.glyphs.clear();
        self.history = PrimaryHistory::default();
        self.fragments = std::array::from_fn(|_| None);
    }

    /// Decode, prepare and apply one RGB GlyphIndex or FastIndex order.
    /// A rejected order changes neither previous values, fragments nor pixels.
    pub fn draw(
        &mut self,
        wire: &[u8],
        frame: &mut [[u8; 4]],
        dimensions: (u16, u16),
        clip: Rect,
    ) -> Result<Option<Rect>> {
        let (_, dirty, _) = self.draw_prefix(wire, Some(frame), dimensions, clip, true)?;
        Ok(dirty)
    }

    fn draw_prefix(
        &mut self,
        wire: &[u8],
        frame: Option<&mut [[u8; 4]]>,
        dimensions: (u16, u16),
        clip: Rect,
        exact: bool,
    ) -> Result<(usize, Option<Rect>, usize)> {
        let mut candidate = self.history.clone();
        let (length, bounds) = candidate.decode(wire)?;
        if exact && length != wire.len() {
            return Err(OrderError::Invalid);
        }
        let fast_index = candidate.last_type == PRIMARY_FAST_INDEX;
        let fields = if fast_index {
            &candidate.fast_index
        } else {
            &candidate.glyph
        };
        let direction = WritingDirection::parse(fields.acceleration)?;
        let background = &fields.rectangles[..4];
        let text_bounds = if background == [0; 4] {
            None
        } else {
            Some(inclusive_rect(background)?)
        };
        let (origin, opaque) = if fast_index {
            let mut origin = fields.origin;
            if origin.0 == i16::MIN {
                origin.0 = fields.rectangles[0];
            }
            if origin.1 == i16::MIN {
                origin.1 = fields.rectangles[1];
            }
            let [left, top, right, bottom] = fast_opaque(fields)?;
            let fill = if left == right || top == bottom {
                None
            } else {
                Some((
                    inclusive_rect(&[left, top, right, bottom])?,
                    self.display_color(fields.colors[1]),
                ))
            };
            (origin, fill)
        } else {
            if fields.opaque_redundant > 1 || fields.brush[2..4] != [0, 0] {
                return Err(OrderError::Unsupported);
            }
            let fill = if fields.opaque_redundant == 1 {
                if fields.rectangles[4..] != [0; 4] {
                    return Err(OrderError::Invalid);
                }
                None
            } else {
                Some((
                    inclusive_rect(&fields.rectangles[4..])?,
                    self.display_color(fields.colors[1]),
                ))
            };
            (fields.origin, fill)
        };
        let advance = match (
            fields.increment,
            fields.acceleration & EQUAL_BITMAP_ADVANCE != 0,
        ) {
            (0, true) => Advance::BitmapWidth,
            (0, false) => Advance::Explicit,
            (increment, _) => Advance::Fixed(increment),
        };
        let plan = FragmentPlan::decode(
            &fields.data,
            &self.fragments,
            advance,
            self.glyphs
                .cells
                .get(usize::from(fields.cache_id))
                .ok_or(OrderError::Invalid)?,
            if direction.vertical {
                origin.1
            } else {
                origin.0
            },
            direction,
        )?;
        let order = GlyphIndex {
            direction,
            cache_id: usize::from(fields.cache_id),
            advance,
            origin,
            color: self.display_color(fields.colors[0]),
            indices: &plan.indices,
            positions: &plan.positions,
            text_bounds,
            opaque,
        };
        let clip = bounds.map_or(clip, |bounds| clip.intersect(bounds));
        let (painted, work) = self.glyphs.paint_inner(&order, frame, dimensions, clip)?;
        self.history = candidate;
        for (index, fragment) in plan.additions {
            self.fragments[index] = Some(fragment);
        }
        Ok((length, painted, work))
    }
}

#[cfg(test)]
mod state_tests {
    use super::*;

    fn glyph() -> Vec<u8> {
        vec![
            0x03, 0x09, 0, 0, 0, 0x03, 0, 1, 4, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0x80, 0, 0, 0,
        ]
    }

    fn first(data: &[u8], origin: (i16, i16), bounds: Option<[i16; 4]>) -> Vec<u8> {
        let mut bytes = vec![
            if bounds.is_some() { 0x0d } else { 0x09 },
            PRIMARY_GLYPH,
            0xff,
            0xff,
            0x3f,
        ];
        if let Some(bounds) = bounds {
            bytes.push(0x0f);
            for bound in bounds {
                bytes.extend(bound.to_le_bytes());
            }
        }
        bytes.extend([0, DEFAULT_HORIZONTAL, 2, 1, 11, 22, 33]);
        bytes.extend([0; 30]); // ForeColor, Bk/Op coordinates and solid brush
        bytes.extend(origin.0.to_le_bytes());
        bytes.extend(origin.1.to_le_bytes());
        bytes.push(data.len() as u8);
        bytes.extend(data);
        bytes
    }

    fn with_data(data: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0x01, 0, 0, 0x20, data.len() as u8];
        bytes.extend(data);
        bytes
    }

    fn display() -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: 10,
            bottom: 10,
        }
    }

    const INK: [u8; 4] = [11, 22, 33, 255];

    #[test]
    fn masked_fields_and_signed_bounds_keep_separate_history() {
        let mut s = GlyphSession::default();
        s.glyphs.store_revision1(&glyph()).unwrap();
        let mut frame = [[0; 4]; 100];
        let original = first(&[4, 4, 4], (2, 3), Some([0, 0, 4, 5]));
        s.draw(&original, &mut frame, (10, 10), display()).unwrap();
        assert_eq!(frame[32], INK);
        assert_eq!(frame[34], INK);

        // Absolute X remains 16-bit even when TS_DELTA_COORDINATES is set.
        // Bounds' right edge receives a separate signed delta of -1.
        frame.fill([0; 4]);
        s.draw(
            &[0x15, 0, 0, 0x08, 0x40, 0xff, 1, 0],
            &mut frame,
            (10, 10),
            display(),
        )
        .unwrap();
        assert_eq!(frame[31], INK);
        assert_eq!(frame[33], INK);
        assert_eq!(frame[35], [0; 4]);

        frame.fill([0; 4]);
        // All primary fields omitted and the previous bounds explicitly reused.
        s.draw(&[0xe5], &mut frame, (10, 10), display()).unwrap();
        assert_eq!(frame[31], INK);
        assert_eq!(frame[33], INK);

        // The two omitted high field-flag bytes preserve inherited order fields.
        s.draw(&[0x81, 0x10, 90, 80, 70], &mut frame, (10, 10), display())
            .unwrap();
        assert_eq!(frame[31], [90, 80, 70, 255]);
    }

    #[test]
    fn add_and_use_replay_committed_literals_in_wire_order() {
        let mut s = GlyphSession::default();
        s.glyphs.store_revision1(&glyph()).unwrap();
        let mut frame = [[0; 4]; 100];
        s.draw(
            &first(&[4, 4, 0xff, 99, 2], (1, 3), None),
            &mut frame,
            (10, 10),
            display(),
        )
        .unwrap();
        assert_eq!(frame[31], INK);
        assert_eq!(frame[33], INK);
        frame.fill([0; 4]);

        s.draw(&with_data(&[0xfe, 99, 4]), &mut frame, (10, 10), display())
            .unwrap();
        assert_eq!(frame[31], INK);
        assert_eq!(frame[33], INK);
        assert_eq!(frame[35], INK);
        s.reset();
        assert_eq!(
            s.draw(&[0xc1], &mut frame, (10, 10), display()),
            Err(OrderError::Unsupported)
        );
    }

    #[test]
    fn malformed_fragment_and_order_updates_are_atomic() {
        let mut s = GlyphSession::default();
        s.glyphs.store_revision1(&glyph()).unwrap();
        let mut frame = [[0; 4]; 100];
        s.draw(&first(&[4], (1, 3), None), &mut frame, (10, 10), display())
            .unwrap();
        let original = frame;
        for (bad, error) in [
            (&[4, 0xff, 37, 2][..], OrderError::Invalid),
            (&[4, 0xff, 37, 1, 0xfe, 37][..], OrderError::MissingFragment),
            (&[4, 0xff, 37, 1, 7][..], OrderError::MissingGlyph),
            (&[4, 0xfe][..], OrderError::Truncated),
        ] {
            assert_eq!(
                s.draw(&with_data(bad), &mut frame, (10, 10), display()),
                Err(error)
            );
            assert_eq!(frame, original);
            assert!(s.fragments[37].is_none());
        }
        // The same-frame rejected updates cannot alter state inherited by future orders.
        frame.fill([0; 4]);
        s.draw(&[0xc1], &mut frame, (10, 10), display()).unwrap();
        assert_eq!(frame, original);
    }

    #[test]
    fn fragment_expansion_cutoff_does_not_commit_a_partial_paint() {
        let mut s = GlyphSession::default();
        s.glyphs.store_revision1(&glyph()).unwrap();
        let mut frame = [[0; 4]; 100];
        let mut literal = vec![4; 100];
        literal.extend([0xff, 5, 100]);
        s.draw(
            &first(&literal, (0, 1), None),
            &mut frame,
            (10, 10),
            display(),
        )
        .unwrap();
        frame.fill([0; 4]);
        let repeated: Vec<u8> = [0xfe, 5].repeat(41);
        assert_eq!(
            s.draw(&with_data(&repeated), &mut frame, (10, 10), display()),
            Err(OrderError::Invalid)
        );
        assert!(frame.iter().all(|pixel| *pixel == [0; 4]));
    }
}

#[cfg(test)]
mod advance_tests {
    use super::*;

    fn complete(
        fields: [u8; 10],
        text: [i16; 4],
        opaque: [i16; 4],
        x: i16,
        data: &[u8],
    ) -> Vec<u8> {
        let mut wire = vec![0x09, 0x1b, 0xff, 0xff, 0x3f];
        wire.extend(fields);
        for component in text.into_iter().chain(opaque) {
            wire.extend(component.to_le_bytes());
        }
        wire.extend([0; 11]); // solid brush
        wire.extend(x.to_le_bytes());
        wire.extend(2i16.to_le_bytes());
        wire.push(data.len() as u8);
        wire.extend(data);
        wire
    }

    fn data_only(data: &[u8]) -> Vec<u8> {
        let mut wire = vec![1, 0, 0, 0x20, data.len() as u8];
        wire.extend(data);
        wire
    }

    fn single_dot() -> Vec<u8> {
        vec![
            0x03, 0x09, 0, 0, 0, 0x03, 0, 1, 4, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0x80, 0, 0, 0,
        ]
    }

    fn fast_wire(
        increment: u8,
        acceleration: u8,
        rectangles: [i16; 8],
        origin: [i16; 2],
        data: &[u8],
    ) -> Vec<u8> {
        let mut wire = vec![0x09, 0x13, 0xff, 0x7f, 0, increment, acceleration];
        wire.extend([221, 122, 23, 10, 20, 30]);
        for coordinate in rectangles.into_iter().chain(origin) {
            wire.extend(coordinate.to_le_bytes());
        }
        wire.push(data.len() as u8);
        wire.extend(data);
        wire
    }

    #[test]
    fn fast_index_reversed_vertical_delta_and_primary_type_history() {
        let mut session = GlyphSession::default();
        session.glyphs.store_revision1(&single_dot()).unwrap();
        let mut frame = [[0; 4]; 100];
        let fast = fast_wire(2, 0x0d, [1, 1, 8, 8, 0, 0x0f, 0, i16::MIN], [3, 4], &[4, 4]);
        session.draw(&fast, &mut frame, (10, 10), clip(10)).unwrap();
        assert_eq!(frame[23], TEXT);
        assert_eq!(frame[43], TEXT);
        assert_eq!(frame[11], OPAQUE);
        assert_eq!(frame[88], OPAQUE);
        assert_eq!(frame[89], [0; 4]);
        let glyph = complete(EXPLICIT, [0; 4], [0; 4], 7, &[4, 0]);
        session
            .draw(&glyph, &mut frame, (10, 10), clip(10))
            .unwrap();
        frame.fill([0; 4]);
        let delta = [0x19, 0x13, 0, 0x30, 1, 1];
        session
            .draw(&delta, &mut frame, (10, 10), clip(10))
            .unwrap();
        assert_eq!(frame[54], TEXT);
        assert_eq!(frame[34], TEXT);
        assert_eq!(frame[43], OPAQUE);
    }

    #[test]
    fn fast_index_origin_aliases_and_abbreviated_clip() {
        let mut session = GlyphSession::default();
        session.glyphs.store_revision1(&single_dot()).unwrap();
        let mut frame = [[0; 4]; 100];
        let fast = fast_wire(
            2,
            3,
            [2, 2, 4, 4, 0, 0x0d, 5, i16::MIN],
            [i16::MIN; 2],
            &[4, 4, 4],
        );
        session.draw(&fast, &mut frame, (10, 10), clip(5)).unwrap();
        assert_eq!(frame[22], TEXT);
        assert_eq!(frame[24], TEXT);
        assert_eq!(frame[25], [0; 4]);
        assert_eq!(frame[44], OPAQUE);
        let original = frame;
        let bad = fast_wire(
            2,
            3,
            [2, 2, 4, 4, 0, 0x0c, 5, i16::MIN],
            [i16::MIN; 2],
            &[4],
        );
        assert_eq!(
            session.draw(&bad, &mut frame, (10, 10), clip(5)),
            Err(OrderError::Invalid)
        );
        assert_eq!(frame, original);
    }

    #[test]
    fn fast_index_replay_keeps_stored_framing_across_spacing_changes() {
        let mut session = GlyphSession::default();
        session.glyphs.store_revision1(&single_dot()).unwrap();
        let mut frame = [[0; 4]; 100];
        let variable = fast_wire(0, 3, [0; 8], [1, 2], &[4, 0, 4, 5, 0xff, 9, 4]);
        session
            .draw(&variable, &mut frame, (10, 10), clip(10))
            .unwrap();
        assert_eq!(frame[21], TEXT);
        assert_eq!(frame[26], TEXT);
        frame.fill([0; 4]);

        let fixed = fast_wire(2, 3, [0; 8], [2, 3], &[0xfe, 9]);
        session
            .draw(&fixed, &mut frame, (10, 10), clip(10))
            .unwrap();
        assert_eq!(frame[32], TEXT);
        assert_eq!(frame[34], TEXT);
        assert_eq!(frame[37], [0; 4]);

        let fixed = fast_wire(2, 3, [0; 8], [2, 4], &[4, 0xff, 8, 1]);
        session
            .draw(&fixed, &mut frame, (10, 10), clip(10))
            .unwrap();
        let variable = fast_wire(0, 3, [0; 8], [2, 5], &[0xfe, 8, 3]);
        session
            .draw(&variable, &mut frame, (10, 10), clip(10))
            .unwrap();
        assert_eq!(frame[55], TEXT);

        let fixed = fast_wire(2, 3, [0; 8], [2, 6], &[4, 4, 0xff, 8, 2]);
        session
            .draw(&fixed, &mut frame, (10, 10), clip(10))
            .unwrap();
        let variable = fast_wire(0, 3, [0; 8], [2, 7], &[0xfe, 8, 3]);
        session
            .draw(&variable, &mut frame, (10, 10), clip(10))
            .unwrap();
        assert_eq!(frame[75], TEXT);
        assert_eq!(frame[77], TEXT);
        assert_eq!(frame[76], [0; 4]);
    }

    #[test]
    fn fast_index_degenerate_opaque_rect_leaves_other_pixels_unchanged() {
        let mut session = GlyphSession::default();
        session.glyphs.store_revision1(&single_dot()).unwrap();
        for rectangles in [[1, 1, 8, 8, 3, 2, 3, 7], [1, 1, 8, 8, 2, 3, 7, 3]] {
            let mut frame = [[7; 4]; 100];
            let wire = fast_wire(2, 3, rectangles, [3, 3], &[4]);
            let damage = session.draw(&wire, &mut frame, (10, 10), clip(10)).unwrap();
            assert_eq!(
                damage,
                Some(Rect {
                    left: 3,
                    top: 3,
                    right: 4,
                    bottom: 4
                })
            );
            assert_eq!(frame[33], TEXT);
            assert_eq!(frame.iter().filter(|&&pixel| pixel != [7; 4]).count(), 1);
        }
    }

    fn clip(right: i32) -> Rect {
        Rect {
            left: 0,
            top: 0,
            right,
            bottom: 10,
        }
    }

    const TEXT: [u8; 4] = [221, 122, 23, 255];
    const OPAQUE: [u8; 4] = [10, 20, 30, 255];
    const EXPLICIT: [u8; 10] = [0, 0x03, 0, 1, 221, 122, 23, 10, 20, 30];

    #[test]
    fn documented_short_and_long_distances_place_glyphs_at_exact_pixels() {
        let mut session = GlyphSession::default();
        session.glyphs.store_revision1(&single_dot()).unwrap();
        let mut frame = vec![[0; 4]; 400 * 10];
        // MS-RDPEGDI 2.2.2.2.1.1.2.13, direct index, short delta, and long 0x80 LE delta.
        let wire = complete(
            EXPLICIT,
            [0; 4],
            [0; 4],
            5,
            &[4, 0, 4, 3, 4, 0x80, 0xc8, 0x00],
        );
        session
            .draw(&wire, &mut frame, (400, 10), clip(400))
            .unwrap();
        let lit: Vec<_> = frame
            .iter()
            .enumerate()
            .filter_map(|(i, &pixel)| (pixel == TEXT).then_some(i))
            .collect();
        assert_eq!(lit, [805, 808, 1008]);
        let original = frame.clone();
        for malformed in [&[4, 0x81][..], &[4, 0x80, 127, 0], &[4, 0x80, 128]] {
            assert!(
                session
                    .draw(&data_only(malformed), &mut frame, (400, 10), clip(400))
                    .is_err()
            );
            assert_eq!(frame, original);
        }
    }

    #[test]
    fn variable_use_delta_is_measured_between_fragment_origins() {
        let mut session = GlyphSession::default();
        session.glyphs.store_revision1(&single_dot()).unwrap();
        let mut frame = vec![[0; 4]; 100 * 10];
        let store = complete(EXPLICIT, [0; 4], [0; 4], 5, &[4, 0, 4, 20, 0xff, 9, 4]);
        session
            .draw(&store, &mut frame, (100, 10), clip(100))
            .unwrap();
        frame.fill([0; 4]);
        // Logical starts: 5+5=10, 10+10=20. Both cached runs span 20 pixels.
        session
            .draw(
                &data_only(&[0xfe, 9, 5, 0xfe, 9, 10]),
                &mut frame,
                (100, 10),
                clip(100),
            )
            .unwrap();
        let lit: Vec<_> = frame
            .iter()
            .enumerate()
            .filter_map(|(i, &pixel)| (pixel == TEXT).then_some(i))
            .collect();
        assert_eq!(lit, [210, 220, 230, 240]);
        let original = frame.clone();
        assert_eq!(
            session.draw(&data_only(&[0xfe, 9]), &mut frame, (100, 10), clip(100)),
            Err(OrderError::Truncated)
        );
        assert_eq!(frame, original);
        session
            .draw(
                &data_only(&[4, 1, 0xff, 8, 2]),
                &mut frame,
                (100, 10),
                clip(100),
            )
            .unwrap();
        frame.fill([0; 4]);
        session
            .draw(&data_only(&[0xfe, 8, 3]), &mut frame, (100, 10), clip(100))
            .unwrap();
        assert_eq!(frame[208], TEXT);
        assert_eq!(frame[209], [0; 4]);
    }

    #[test]
    fn solid_opaque_background_keeps_order_and_clips_before_painting_glyph_ink() {
        let mut session = GlyphSession::default();
        session.glyphs.store_revision1(&single_dot()).unwrap();
        let mut frame = [[0; 4]; 100];
        let mut fields = EXPLICIT;
        fields[2] = 2; // fixed step
        fields[3] = 0; // opaque
        let wire = complete(fields, [2, 2, 4, 3], [1, 1, 7, 4], 2, &[4, 4, 4]);
        let clip = Rect {
            left: 0,
            top: 0,
            right: 6,
            bottom: 4,
        };
        let changed = session.draw(&wire, &mut frame, (10, 10), clip).unwrap();
        let mut expected = [[0; 4]; 100];
        for y in 1..=3 {
            expected[y * 10 + 1..y * 10 + 6].fill(OPAQUE);
        }
        expected[22] = TEXT;
        expected[24] = TEXT;
        assert_eq!(frame, expected);
        assert_eq!(
            changed,
            Some(Rect {
                left: 1,
                top: 1,
                right: 6,
                bottom: 4
            })
        );

        let mut untouched = [[0; 4]; 100];
        assert_eq!(
            session.draw(&data_only(&[4, 7]), &mut untouched, (10, 10), clip),
            Err(OrderError::MissingGlyph)
        );
        assert_eq!(untouched, [[0; 4]; 100]);
    }

    #[test]
    fn microsoft_revision_one_documented_bitmap_renders_top_down_and_msb_first() {
        // MS-RDPEGDI 4.2.4 glyph #49 bitmap and placement. The framing is
        // constructed separately with the normative Rev1 Unicode flag.
        let mask = [0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xc0, 0xf8];
        let mut cache = vec![3, 15, 0, 0, 1, 3, 7, 1, 49, 0, 0, 0, 0xf8, 0xff, 5, 0, 8, 0];
        cache.extend(mask);
        cache.extend(u16::from(b'L').to_le_bytes());
        let mut session = GlyphSession::default();
        session.glyphs.store_revision1(&cache).unwrap();
        let mut fields = EXPLICIT;
        fields[0] = 7;
        let mut wire = complete(fields, [0; 4], [0; 4], 0, &[49, 0]);
        wire[44..46].copy_from_slice(&8i16.to_le_bytes());
        let mut frame = [[0; 4]; 100];
        session.draw(&wire, &mut frame, (10, 10), clip(10)).unwrap();
        for row in 0..7 {
            assert_eq!(
                &frame[row * 10..row * 10 + 5],
                &[TEXT, TEXT, [0; 4], [0; 4], [0; 4]]
            );
        }
        assert_eq!(&frame[70..75], &[TEXT; 5]);
    }
}

#[derive(Clone, Copy)]
enum Revision {
    One,
    Two,
}

fn secondary_header(wire: &[u8]) -> Result<(usize, u16, u8)> {
    let mut reader = Reader(wire);
    if reader.byte()? != 0x03 {
        return Err(OrderError::Unsupported);
    }
    let actual = i32::from(reader.i16()?) + 13;
    let length = usize::try_from(actual).map_err(|_| OrderError::Invalid)?;
    let flags = reader.u16()?;
    let kind = reader.byte()?;
    if length < 6 {
        return Err(OrderError::Invalid);
    }
    if length > wire.len() {
        return Err(OrderError::Truncated);
    }
    Ok((length, flags, kind))
}

fn check_frame(frame: &[[u8; 4]], dimensions: (u16, u16)) -> Result<()> {
    let pixels = usize::from(dimensions.0) * usize::from(dimensions.1);
    if pixels == frame.len() && pixels != 0 {
        Ok(())
    } else {
        Err(OrderError::Invalid)
    }
}

const MAX_UPDATE_ORDERS: u16 = 256;
const MAX_UPDATE_BYTES: usize = 256 * 1024;
const MAX_UPDATE_WORK: usize = 64 * 1024 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct UpdateResult {
    pub processed: u16,
    pub skipped_secondary: u16,
    pub damage: Option<Rect>,
}

impl GlyphSession {
    /// Decodes the Fast-Path Orders payload after the Fast-Path Update header.
    pub fn fast_path_orders(
        &mut self,
        payload: &[u8],
        frame: &mut [[u8; 4]],
        dimensions: (u16, u16),
        clip: Rect,
    ) -> Result<UpdateResult> {
        let mut reader = Reader(payload);
        let count = reader.u16()?;
        self.dispatch_update(reader.0, count, frame, dimensions, clip)
    }

    /// Decodes the Slow-Path graphics payload after the Share Data header.
    pub fn slow_path_orders(
        &mut self,
        payload: &[u8],
        frame: &mut [[u8; 4]],
        dimensions: (u16, u16),
        clip: Rect,
    ) -> Result<UpdateResult> {
        let mut reader = Reader(payload);
        if reader.u16()? != 0 {
            return Err(OrderError::Unsupported);
        }
        reader.take(2)?; // pad2OctetsA
        let count = reader.u16()?;
        reader.take(2)?; // pad2OctetsB
        self.dispatch_update(reader.0, count, frame, dimensions, clip)
    }

    fn dispatch_update(
        &mut self,
        records: &[u8],
        count: u16,
        frame: &mut [[u8; 4]],
        dimensions: (u16, u16),
        clip: Rect,
    ) -> Result<UpdateResult> {
        check_frame(frame, dimensions)?;
        if records.len() > MAX_UPDATE_BYTES || count > MAX_UPDATE_ORDERS {
            return Err(OrderError::Invalid);
        }
        // Preflight using a bounded cache/history snapshot; no frame copy and
        // no pixels touched until every record, dependency, and extent is valid.
        self.clone()
            .dispatch_records(records, count, None, dimensions, clip)?;
        self.dispatch_records(records, count, Some(frame), dimensions, clip)
    }

    fn dispatch_records(
        &mut self,
        records: &[u8],
        count: u16,
        mut frame: Option<&mut [[u8; 4]]>,
        dimensions: (u16, u16),
        clip: Rect,
    ) -> Result<UpdateResult> {
        let mut reader = Reader(records);
        let mut result = UpdateResult::default();
        let mut work = 0usize;
        for _ in 0..count {
            let control = *reader.0.first().ok_or(OrderError::Truncated)?;
            if control == 0x03 {
                let (length, flags, kind) = secondary_header(reader.0)?;
                let order = reader.take(length)?;
                if kind == 0x03 {
                    if flags & 0x20 == 0 {
                        self.glyphs.store_revision1(order)?;
                    } else {
                        self.glyphs.store_revision2(order)?;
                    }
                    result.processed += 1;
                } else if matches!(kind, 0x00 | 0x01 | 0x02 | 0x04 | 0x05 | 0x07 | 0x08) {
                    // MS-RDPEGDI defines these, but a glyph never consumes them.
                    result.skipped_secondary += 1;
                } else {
                    return Err(OrderError::Unsupported);
                }
            } else if control == 0x02 {
                // Alternate Secondary Switch Surface. A desktop-only session
                // already draws to SCREEN_BITMAP_SURFACE and has no offscreen cache.
                reader.byte()?;
                if reader.u16()? != 0xffff {
                    return Err(OrderError::Unsupported);
                }
                result.processed += 1;
            } else if control & 0x03 == 0x01 {
                let (length, dirty, paint_work) =
                    self.draw_prefix(reader.0, frame.as_deref_mut(), dimensions, clip, false)?;
                reader.take(length)?;
                work = work.checked_add(paint_work).ok_or(OrderError::Invalid)?;
                if work > MAX_UPDATE_WORK {
                    return Err(OrderError::Invalid);
                }
                if let Some(dirty) = dirty {
                    result.damage = Some(result.damage.map_or(dirty, |prior| prior.union(dirty)));
                }
                result.processed += 1;
            } else {
                // Unknown alternate-secondary or unrecognized control flag.
                return Err(OrderError::Unsupported);
            }
        }
        reader.finish()?;
        Ok(result)
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    // Exact wire record from MS-RDPEGDI 4.2.5, including Unicode for the quote.
    const MICROSOFT_REV2: [u8; 17] = [
        0x03, 0x04, 0x00, 0x37, 0x01, 0x03, 0x34, 0x00, 0x49, 0x03, 0x03, 0xa0, 0xa0, 0xa0, 0x00,
        0x22, 0x00,
    ];
    const DOT_REV1: [u8; 22] = [
        0x03, 0x09, 0, 0, 0, 0x03, 7, 1, 4, 0, 0, 0, 0, 0, 1, 0, 1, 0, 0x80, 0, 0, 0,
    ];
    const INK: [u8; 4] = [210, 100, 30, 255];

    fn primary(index: u8, x: i16, y: i16) -> Vec<u8> {
        let mut wire = vec![
            0x09, 0x1b, 0xff, 0xff, 0x3f, 7, 3, 1, 1, INK[0], INK[1], INK[2],
        ];
        wire.extend([0; 30]);
        wire.extend(x.to_le_bytes());
        wire.extend(y.to_le_bytes());
        wire.extend([1, index]);
        wire
    }

    fn fix_length(wire: &mut [u8]) {
        let length = i16::try_from(wire.len()).unwrap() - 13;
        wire[1..3].copy_from_slice(&length.to_le_bytes());
    }

    fn clip() -> Rect {
        Rect {
            left: 0,
            top: 0,
            right: 140,
            bottom: 12,
        }
    }

    #[test]
    fn microsoft_revision_two_record_decodes_then_paints_exact_mask() {
        let mut session = GlyphSession::default();
        session.glyphs.store_revision2(&MICROSOFT_REV2).unwrap();
        let mut frame = [[0; 4]; 120];
        session
            .draw(&primary(52, 2, 10), &mut frame, (10, 12), clip())
            .unwrap();
        let ink: Vec<_> = frame
            .iter()
            .enumerate()
            .filter_map(|(i, &p)| (p == INK).then_some(i))
            .collect();
        assert_eq!(ink, [12, 14, 22, 24, 32, 34]);
    }

    #[test]
    fn revision_two_bounds_compact_lengths_and_commits_whole_order_only() {
        let mut cache = GlyphCache::default();
        cache.store_revision2(&MICROSOFT_REV2).unwrap();
        for end in 0..MICROSOFT_REV2.len() {
            assert!(cache.store_revision2(&MICROSOFT_REV2[..end]).is_err());
        }
        let mut wire = vec![3, 0, 0, 0x27, 2, 3, 52, 0, 0, 1, 1, 0, 0, 0, 0, 53, 0xc0];
        fix_length(&mut wire);
        assert_eq!(cache.store_revision2(&wire), Err(OrderError::Truncated));
        assert_eq!(cache.cells[7][52].as_ref().unwrap().origin, (0, -9));

        let mut long = vec![3, 0, 0, 0x27, 1, 3, 53, 0xc0, 0x41, 2, 0x80, 0x80, 1];
        long.extend([0; 16]);
        long[13] = 0x80;
        long[28] = 1;
        fix_length(&mut long);
        cache.store_revision2(&long).unwrap();
        assert_eq!(cache.cells[7][53].as_ref().unwrap().origin, (-65, 2));
        assert_eq!(cache.cells[7][53].as_ref().unwrap().size, (128, 1));
        let wire = primary(53, 65, 2);
        let glyph = GlyphIndex::parse(&wire).unwrap();
        let mut frame = vec![[0; 4]; 140 * 12];
        cache.paint(&glyph, &mut frame, (140, 12), clip()).unwrap();
        assert_eq!(frame[4 * 140], INK);
        assert_eq!(frame[4 * 140 + 127], INK);
        assert_eq!(frame[4 * 140 + 128], [0; 4]);
    }

    #[test]
    fn desktop_surface_switch_retains_history_and_rejects_offscreen_targets() {
        let mut session = GlyphSession::default();
        let mut frame = [[0; 4]; 120];
        let mut fast = vec![4, 0];
        fast.extend(DOT_REV1);
        fast.extend(primary(4, 1, 8));
        fast.extend([0x02, 0xff, 0xff]);
        fast.extend([0x81, 0x10, 11, 22, 33]);
        let update = session
            .fast_path_orders(&fast, &mut frame, (10, 12), clip())
            .unwrap();
        assert_eq!(update.processed, 4);
        assert_eq!(frame[81], [11, 22, 33, 255]);

        let original = frame;
        assert_eq!(
            session.fast_path_orders(&[1, 0, 0x02, 0, 0], &mut frame, (10, 12), clip()),
            Err(OrderError::Unsupported)
        );
        assert_eq!(
            session.fast_path_orders(&[1, 0, 0x02, 0xff], &mut frame, (10, 12), clip()),
            Err(OrderError::Truncated)
        );
        assert_eq!(frame, original);
    }

    #[test]
    fn mixed_fast_and_slow_payloads_share_exact_order_state() {
        let mut session = GlyphSession::default();
        let mut frame = [[0; 4]; 120];
        let mut fast = vec![6, 0];
        fast.extend(DOT_REV1);
        fast.extend(primary(4, 1, 8));
        // Synthetic bounded secondary framing, type 0x07 (Cache Brush).
        fast.extend([3, 0xf9, 0xff, 0, 0, 7]);
        fast.extend(MICROSOFT_REV2);
        // Retain primary history across secondary records. Change only the data.
        fast.extend([0x01, 0, 0, 0x20, 1, 52]);
        fast.extend([0x81, 0x10, 11, 22, 33]); // Inherit glyph index, change color.
        let update = session
            .fast_path_orders(&fast, &mut frame, (10, 12), clip())
            .unwrap();
        assert_eq!(update.processed, 5);
        assert_eq!(update.skipped_secondary, 1);
        assert_eq!(frame[81], INK);
        // Rev2 glyph y=-9 is partially clipped at origin y=8.
        assert_eq!(frame[1], [11, 22, 33, 255]);
        assert_eq!(frame[13], [11, 22, 33, 255]);

        frame.fill([0; 4]);
        // Slow order payload contains the update type, arbitrary padding and the count.
        let slow = [0, 0, 0xde, 0xad, 1, 0, 0xbe, 0xef, 0xc1];
        session
            .slow_path_orders(&slow, &mut frame, (10, 12), clip())
            .unwrap();
        assert_eq!(frame[1], [11, 22, 33, 255]);
        assert_eq!(frame[81], [0; 4]);
    }

    #[test]
    fn unknown_primary_or_bad_framing_stops_before_any_update_effect() {
        let mut frame = [[0; 4]; 120];
        let mut session = GlyphSession::default();
        let mut fast = vec![3, 0];
        fast.extend(DOT_REV1);
        fast.extend(primary(4, 0, 1));
        fast.extend([0x09, 0x0a]); // OpaqueRect is an unsupported lengthless primary.
        assert_eq!(
            session.fast_path_orders(&fast, &mut frame, (10, 12), clip()),
            Err(OrderError::Unsupported)
        );
        assert!(frame.iter().all(|pixel| *pixel == [0; 4]));
        assert!(session.glyphs.cells[7][4].is_none());
        assert_eq!(session.history.last_type, 1);

        let mut truncated = vec![2, 0];
        truncated.extend(DOT_REV1);
        assert_eq!(
            session.fast_path_orders(&truncated, &mut frame, (10, 12), clip()),
            Err(OrderError::Truncated)
        );
        let invalid_length = [1, 0, 3, 0xf8, 0xff, 0, 0, 7];
        assert_eq!(
            session.fast_path_orders(&invalid_length, &mut frame, (10, 12), clip()),
            Err(OrderError::Invalid)
        );
        let trailing = [0, 0, 0xc1];
        assert_eq!(
            session.fast_path_orders(&trailing, &mut frame, (10, 12), clip()),
            Err(OrderError::Invalid)
        );
        let too_many = [1, 1];
        assert_eq!(
            session.fast_path_orders(&too_many, &mut frame, (10, 12), clip()),
            Err(OrderError::Invalid)
        );
        assert!(session.glyphs.cells[7][4].is_none());
    }

    #[test]
    fn update_pixel_budget_rejects_before_touching_the_frame() {
        let mut frame = [[0; 4]; 120];
        let mut session = GlyphSession::default();
        let mut large = vec![3, 0, 0, 0, 0, 3, 7, 1, 4, 0, 0, 0, 0, 0, 32, 0, 32, 0];
        large.extend([0xff; 128]);
        fix_length(&mut large);
        let mut initial = primary(4, 0, 0);
        initial.truncate(initial.len() - 2);
        initial.push(103);
        initial.extend([4; 100]);
        initial.extend([0xff, 9, 100]);
        let mut group = vec![0x01, 0, 0, 0x20, 80];
        group.extend([0xfe, 9].repeat(40));
        let mut update = vec![19, 0];
        update.extend(large);
        update.extend(initial);
        for _ in 0..17 {
            update.extend(&group);
        }
        assert_eq!(
            session.fast_path_orders(&update, &mut frame, (10, 12), clip()),
            Err(OrderError::Invalid)
        );
        assert!(frame.iter().all(|pixel| *pixel == [0; 4]));
        assert!(session.glyphs.cells[7][4].is_none());
        assert!(session.fragments[9].is_none());
    }
}
