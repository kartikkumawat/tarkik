use crate::error::FilesystemError;
use std::cell::RefCell;
use std::io::Read;
use std::path::Path;
use tarkik_core::RevisionId;

/// Files strictly smaller than 256 KiB are read into a thread-local reusable `Vec<u8>`
/// instead of `mmap` to avoid small-file TLB shootdowns.
pub const SMALL_FILE_THRESHOLD_BYTES: u64 = 256 * 1024;

thread_local! {
    static SMALL_FILE_BUF: RefCell<Vec<u8>> = RefCell::new(Vec::with_capacity(64 * 1024));
}

/// High-performance BLAKE3 content hasher for Tarkik Engine.
pub struct ContentHasher;

impl ContentHasher {
    /// Hash an in-memory byte slice using BLAKE3.
    #[inline]
    pub fn hash_bytes(data: &[u8]) -> (blake3::Hash, RevisionId) {
        let hash = blake3::hash(data);
        let rev = RevisionId::from_blake3(&hash);
        (hash, rev)
    }

    /// Validate UTF-8 using SIMD acceleration (`simdutf8`).
    #[inline]
    pub fn validate_utf8(data: &[u8]) -> Result<&str, simdutf8::basic::Utf8Error> {
        simdutf8::basic::from_utf8(data)
    }

    /// Read a small file (`< 256 KiB`) into the thread-local reusable buffer and invoke `f`.
    pub fn with_small_file_bytes<R>(
        path: &Path,
        size_hint: u64,
        f: impl FnOnce(&[u8], bool) -> R,
    ) -> Result<R, FilesystemError> {
        SMALL_FILE_BUF.with(|cell| {
            let mut buf = cell.borrow_mut();
            buf.clear();
            let reserve = (size_hint as usize).min(SMALL_FILE_THRESHOLD_BYTES as usize);
            if buf.capacity() < reserve {
                buf.reserve(reserve);
            }

            let mut file = std::fs::File::open(path).map_err(|e| FilesystemError::Io {
                path: path.to_path_buf(),
                source: e,
            })?;
            file.read_to_end(&mut buf)
                .map_err(|e| FilesystemError::Io {
                    path: path.to_path_buf(),
                    source: e,
                })?;

            let is_utf8 = simdutf8::basic::from_utf8(&buf).is_ok();
            Ok(f(&buf, is_utf8))
        })
    }

    /// Hash a file on disk:
    /// - `< 256 KiB`: reads into a thread-local reusable `Vec<u8>` + `simdutf8` + `blake3::Hasher::update`
    /// - `>= 256 KiB`: uses zero-copy `mmap` (`blake3::Hasher::update_mmap`) with `read` fallback.
    pub fn hash_file(path: &Path) -> Result<(blake3::Hash, RevisionId), FilesystemError> {
        let meta = std::fs::metadata(path).map_err(|e| FilesystemError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;
        let size = meta.len();

        if size < SMALL_FILE_THRESHOLD_BYTES {
            return Self::with_small_file_bytes(path, size, |bytes, _is_utf8| {
                let mut hasher = blake3::Hasher::new();
                hasher.update(bytes);
                let hash = hasher.finalize();
                let rev = RevisionId::from_blake3(&hash);
                (hash, rev)
            });
        }

        let mut hasher = blake3::Hasher::new();
        match hasher.update_mmap(path) {
            Ok(_) => {
                let hash = hasher.finalize();
                let rev = RevisionId::from_blake3(&hash);
                Ok((hash, rev))
            }
            Err(_) => {
                let bytes = std::fs::read(path).map_err(|e| FilesystemError::Io {
                    path: path.to_path_buf(),
                    source: e,
                })?;
                let hash = blake3::hash(&bytes);
                let rev = RevisionId::from_blake3(&hash);
                Ok((hash, rev))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_hash_bytes_deterministic() {
        let (hash1, rev1) = ContentHasher::hash_bytes(b"fn calculate() {}");
        let (hash2, rev2) = ContentHasher::hash_bytes(b"fn calculate() {}");
        assert_eq!(hash1, hash2);
        assert_eq!(rev1, rev2);
    }

    #[test]
    fn test_hash_file_small_and_large() {
        // Small file (< 256 KiB) -> thread-local read() path
        let mut small = NamedTempFile::new().expect("temp small file");
        let small_bytes = b"fn test_file() {}";
        small.write_all(small_bytes).expect("write small");

        let (hash, rev) = ContentHasher::hash_file(small.path()).expect("hash small file");
        let (mem_hash, mem_rev) = ContentHasher::hash_bytes(small_bytes);
        assert_eq!(hash, mem_hash);
        assert_eq!(rev, mem_rev);

        // Large file (>= 256 KiB) -> mmap path
        let mut large = NamedTempFile::new().expect("temp large file");
        let large_bytes = vec![b'a'; (SMALL_FILE_THRESHOLD_BYTES as usize) + 1024];
        large.write_all(&large_bytes).expect("write large");

        let (l_hash, l_rev) = ContentHasher::hash_file(large.path()).expect("hash large file");
        let (l_mem_hash, l_mem_rev) = ContentHasher::hash_bytes(&large_bytes);
        assert_eq!(l_hash, l_mem_hash);
        assert_eq!(l_rev, l_mem_rev);
    }

    #[test]
    fn test_validate_utf8() {
        assert_eq!(ContentHasher::validate_utf8(b"hello world"), Ok("hello world"));
        assert!(ContentHasher::validate_utf8(&[0xFF, 0xFE]).is_err());
    }
}
