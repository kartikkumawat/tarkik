use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use codegraph_core::RevisionId;
use crate::error::FilesystemError;

/// High-performance BLAKE3 content hasher for CodeGraph Engine.
pub struct ContentHasher;

impl ContentHasher {
    /// Hash an in-memory byte slice using BLAKE3.
    #[inline]
    pub fn hash_bytes(data: &[u8]) -> (blake3::Hash, RevisionId) {
        let hash = blake3::hash(data);
        let rev = RevisionId::from_blake3(&hash);
        (hash, rev)
    }

    /// Hash a file on disk with streaming buffer to keep memory overhead bounded.
    pub fn hash_file(path: &Path) -> Result<(blake3::Hash, RevisionId), FilesystemError> {
        let file = File::open(path).map_err(|e| FilesystemError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;

        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut hasher = blake3::Hasher::new();
        let mut buffer = [0u8; 64 * 1024];

        loop {
            let bytes_read = reader.read(&mut buffer).map_err(|e| FilesystemError::Io {
                path: path.to_path_buf(),
                source: e,
            })?;

            if bytes_read == 0 {
                break;
            }
            hasher.update(&buffer[..bytes_read]);
        }

        let hash = hasher.finalize();
        let rev = RevisionId::from_blake3(&hash);
        Ok((hash, rev))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;
    use std::io::Write;

    #[test]
    fn test_hash_bytes_deterministic() {
        let (hash1, rev1) = ContentHasher::hash_bytes(b"fn calculate() {}");
        let (hash2, rev2) = ContentHasher::hash_bytes(b"fn calculate() {}");
        assert_eq!(hash1, hash2);
        assert_eq!(rev1, rev2);
    }

    #[test]
    fn test_hash_file() {
        let mut file = NamedTempFile::new().expect("temp file");
        file.write_all(b"fn test_file() {}").expect("write");
        let path = file.path();

        let (hash, rev) = ContentHasher::hash_file(path).expect("hash file");
        let (mem_hash, mem_rev) = ContentHasher::hash_bytes(b"fn test_file() {}");

        assert_eq!(hash, mem_hash);
        assert_eq!(rev, mem_rev);
    }
}

