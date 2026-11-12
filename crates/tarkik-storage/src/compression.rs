//! High-speed Zstandard compression and decompression for snapshots and deltas.

use crate::error::{StorageError, StorageResult};

/// Default Zstandard compression level for operational graph deltas (balanced speed/ratio).
pub const DEFAULT_COMPRESSION_LEVEL: i32 = 3;

/// Dense Zstandard compression level for durable checkpoint snapshots.
pub const CHECKPOINT_COMPRESSION_LEVEL: i32 = 7;

/// Compresses a byte slice using Zstandard at the specified compression level.
pub fn compress(data: &[u8], level: i32) -> StorageResult<Vec<u8>> {
    zstd::encode_all(data, level)
        .map_err(|e| StorageError::Compression(format!("Failed to compress payload: {e}")))
}

/// Decompresses a Zstandard-compressed byte buffer.
pub fn decompress(compressed: &[u8]) -> StorageResult<Vec<u8>> {
    zstd::decode_all(compressed)
        .map_err(|e| StorageError::Compression(format!("Failed to decompress payload: {e}")))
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
    }
}
