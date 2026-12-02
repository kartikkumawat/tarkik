//! High-speed Zstandard (thread-local context reuse) and LZ4 frame compression helpers.

use std::cell::RefCell;
use std::io::{Read, Write};

use crate::error::{StorageError, StorageResult};

/// Default Zstandard compression level for operational graph deltas (balanced speed/ratio).
pub const DEFAULT_COMPRESSION_LEVEL: i32 = 3;

/// Dense Zstandard compression level for durable checkpoint snapshots.
pub const CHECKPOINT_COMPRESSION_LEVEL: i32 = 7;

thread_local! {
    static ZSTD_COMPRESSOR: RefCell<Option<zstd::bulk::Compressor<'static>>> =
        const { RefCell::new(None) };
    static ZSTD_DECOMPRESSOR: RefCell<Option<zstd::bulk::Decompressor<'static>>> =
        const { RefCell::new(None) };
}

/// Compresses a byte slice using Zstandard at the specified compression level,
/// reusing a thread-local `zstd::bulk::Compressor`.
pub fn compress(data: &[u8], level: i32) -> StorageResult<Vec<u8>> {
    ZSTD_COMPRESSOR.with(|cell| {
        let mut slot = cell.borrow_mut();
        let comp = match slot.as_mut() {
            Some(c) => {
                c.set_compression_level(level).map_err(|e| {
                    StorageError::Compression(format!("Failed to set Zstd level: {e}"))
                })?;
                c
            }
            None => {
                let c = zstd::bulk::Compressor::new(level).map_err(|e| {
                    StorageError::Compression(format!("Failed to initialize Zstd compressor: {e}"))
                })?;
                slot.insert(c)
            }
        };

        comp.compress(data)
            .map_err(|e| StorageError::Compression(format!("Failed to compress payload: {e}")))
    })
}

/// Decompresses a Zstandard-compressed byte buffer, reusing a thread-local
/// `zstd::bulk::Decompressor` with streaming fallback for high-ratio payloads.
pub fn decompress(compressed: &[u8]) -> StorageResult<Vec<u8>> {
    let cap_hint = compressed.len().saturating_mul(8).max(4096);
    let bulk_attempt = ZSTD_DECOMPRESSOR.with(|cell| {
        let mut slot = cell.borrow_mut();
        let decomp = match slot.as_mut() {
            Some(d) => d,
            None => {
                let d = zstd::bulk::Decompressor::new().map_err(|e| {
                    StorageError::Compression(format!(
                        "Failed to initialize Zstd decompressor: {e}"
                    ))
                })?;
                slot.insert(d)
            }
        };
        Ok::<_, StorageError>(decomp.decompress(compressed, cap_hint))
    })?;

    match bulk_attempt {
        Ok(out) => Ok(out),
        Err(_) => zstd::decode_all(compressed)
            .map_err(|e| StorageError::Compression(format!("Failed to decompress payload: {e}"))),
    }
}

/// Compresses a hot non-mmap payload (such as deltas or IPC messages) using LZ4 frame format.
pub fn compress_lz4_frame(data: &[u8]) -> StorageResult<Vec<u8>> {
    let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::with_capacity(data.len() / 2 + 64));
    encoder
        .write_all(data)
        .map_err(|e| StorageError::Compression(format!("LZ4 frame write failed: {e}")))?;
    encoder
        .finish()
        .map_err(|e| StorageError::Compression(format!("LZ4 frame finish failed: {e}")))
}

/// Decompresses an LZ4 frame-compressed payload.
pub fn decompress_lz4_frame(compressed: &[u8]) -> StorageResult<Vec<u8>> {
    let mut decoder = lz4_flex::frame::FrameDecoder::new(compressed);
    let mut out = Vec::with_capacity(compressed.len().saturating_mul(2));
    decoder
        .read_to_end(&mut out)
        .map_err(|e| StorageError::Compression(format!("LZ4 frame decode failed: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zstd_compression_roundtrip() {
        let original =
            b"pub fn calculate_hash() -> u64 { 42 } // Repeated repetitive source code content. "
                .repeat(100);
        let compressed = compress(&original, DEFAULT_COMPRESSION_LEVEL).unwrap();
        assert!(compressed.len() < original.len());

        let decompressed = decompress(&compressed).unwrap();
        assert_eq!(decompressed, original);

        // Second call exercises thread-local reuse with different level
        let dense = compress(&original, CHECKPOINT_COMPRESSION_LEVEL).unwrap();
        assert_eq!(decompress(&dense).unwrap(), original);
    }

    #[test]
    fn test_lz4_frame_roundtrip() {
        let original = b"delta_node_update_payload_0123456789abcdef".repeat(64);
        let compressed = compress_lz4_frame(&original).unwrap();
        assert!(compressed.len() < original.len());
        let decompressed = decompress_lz4_frame(&compressed).unwrap();
        assert_eq!(decompressed, original);
    }
}
