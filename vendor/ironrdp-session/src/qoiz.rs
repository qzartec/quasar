//! Zstd decompression for the QOIZ bitmap codec.

use crate::{SessionResult, reason_err};

// Allow a full 4K RGBA update while bounding per-update memory, including zstd's window.
const MAX_DECOMPRESSED_SIZE: usize = 64 * 1024 * 1024;
const WINDOW_LOG_MAX: u32 = 26;

fn bounded_output_capacity(requested: usize) -> usize {
    // Keep one byte beyond the permitted output so an exact-limit stream can finish.
    requested.min(MAX_DECOMPRESSED_SIZE + 1)
}

#[cfg(test)]
#[test]
fn qoiz_output_capacity_is_bounded_before_reservation() {
    assert_eq!(bounded_output_capacity(4), 4);
    assert_eq!(bounded_output_capacity(MAX_DECOMPRESSED_SIZE), MAX_DECOMPRESSED_SIZE);
    assert_eq!(bounded_output_capacity(MAX_DECOMPRESSED_SIZE * 2), MAX_DECOMPRESSED_SIZE + 1);
}

/// Streaming decompressor for QOIZ updates.
///
/// The server compresses all QOIZ updates of a session as a single zstd stream and flushes it after each update.
/// Feed every update in order, because an update can reference data from earlier ones.
#[cfg_attr(feature = "__test", visibility::make(pub))]
#[derive(Default)]
pub(crate) struct Decompressor {
    zdctx: zstd_safe::DCtx<'static>,
}

impl Decompressor {
    /// Decompresses the payload of a single QOIZ update.
    #[cfg_attr(feature = "__test", visibility::make(pub))]
    pub(crate) fn decompress(&mut self, compressed: &[u8]) -> SessionResult<Vec<u8>> {
        self.zdctx
            .set_parameter(zstd_safe::DParameter::WindowLogMax(WINDOW_LOG_MAX))
            .map_err(zstd_safe::get_error_name)
            .map_err(|e| reason_err!("zstd", "{}", e))?;
        let mut input = zstd_safe::InBuffer::around(compressed);
        // Never start empty, or the buffer could not grow and the loop would never end.
        let capacity = bounded_output_capacity(compressed.len().max(1).saturating_mul(4));
        let mut data = Vec::new();
        data.try_reserve_exact(capacity)
            .map_err(|e| reason_err!("zstd", "allocate bitmap: {}", e))?;
        data.resize(capacity, 0);
        let mut pos = 0;

        loop {
            let mut output = zstd_safe::OutBuffer::around_pos(data.as_mut_slice(), pos);
            self.zdctx
                .decompress_stream(&mut output, &mut input)
                .map_err(zstd_safe::get_error_name)
                .map_err(|e| reason_err!("zstd", "{}", e))?;
            pos = output.pos();
            if pos > MAX_DECOMPRESSED_SIZE {
                return Err(reason_err!("zstd", "bitmap exceeds decompression limit"));
            }
            if pos == output.capacity() {
                let capacity = bounded_output_capacity(data.len() * 2);
                data.try_reserve_exact(capacity - data.len())
                    .map_err(|e| reason_err!("zstd", "allocate bitmap: {}", e))?;
                data.resize(capacity, 0);
            } else {
                break;
            }
        }

        data.truncate(pos);

        Ok(data)
    }
}
