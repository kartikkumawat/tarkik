use crate::error::FilesystemError;
use std::cell::RefCell;
use std::io::{ErrorKind, Read};
use std::path::Path;
use tarkik_core::RevisionId;

/// Files strictly smaller than 256 KiB are read into a thread-local reusable `Vec<u8>`.
pub const SMALL_FILE_THRESHOLD_BYTES: u64 = 256 * 1024;

/// Maximum capacity retained in the thread-local scratch buffer after processing a file (2 MiB).
pub const MAX_SCRATCH_BUFFER_CAPACITY: usize = 2 * 1024 * 1024;

/// Chunk size (64 KiB) used when streaming oversized files for BLAKE3 hashing.
pub const STREAM_CHUNK_SIZE: usize = 64 * 1024;

thread_local! {
    static SCRATCH_FILE_BUF: RefCell<Vec<u8>> = RefCell::new(Vec::with_capacity(STREAM_CHUNK_SIZE));
}

struct ScratchBufGuard<'a>(&'a mut Vec<u8>);

impl Drop for ScratchBufGuard<'_> {
    fn drop(&mut self) {
        self.0.clear();
        if self.0.capacity() > MAX_SCRATCH_BUFFER_CAPACITY {
            self.0.shrink_to(STREAM_CHUNK_SIZE);
        }
    }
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

    /// Read a file into the thread-local reusable scratch `Vec<u8>` buffer and invoke `f`.
    ///
    /// Clears the buffer after `f` returns and shrinks capacity back to 64 KiB if it grew
    /// beyond 2 MiB. Never uses `mmap` on mutable repository files.
    pub fn with_file_bytes<R>(
        path: &Path,
        size_hint: u64,
        f: impl FnOnce(&[u8], bool) -> R,
    ) -> Result<R, FilesystemError> {
        SCRATCH_FILE_BUF.with(|cell| {
            let mut buf = cell.borrow_mut();
            let guard = ScratchBufGuard(&mut buf);
            guard.0.clear();

            let reserve = (size_hint as usize).min(MAX_SCRATCH_BUFFER_CAPACITY);
            if guard.0.capacity() < reserve {
                guard.0.reserve(reserve - guard.0.len());
            }

            let mut file = std::fs::File::open(path).map_err(|e| FilesystemError::Io {
                path: path.to_path_buf(),
                source: e,
            })?;
            file.read_to_end(guard.0).map_err(|e| FilesystemError::Io {
                path: path.to_path_buf(),
                source: e,
            })?;

            let is_utf8 = simdutf8::basic::from_utf8(guard.0).is_ok();
            Ok(f(guard.0, is_utf8))
        })
    }

    /// Read a small file into the thread-local reusable buffer and invoke `f`.
    #[inline]
    pub fn with_small_file_bytes<R>(
        path: &Path,
        size_hint: u64,
        f: impl FnOnce(&[u8], bool) -> R,
    ) -> Result<R, FilesystemError> {
        Self::with_file_bytes(path, size_hint, f)
    }

    /// Hash a file on disk using BLAKE3 without `mmap`:
    /// - `<= 2 MiB`: reads into a thread-local reusable `Vec<u8>` scratch buffer
    /// - `> 2 MiB`: streams in 64 KiB chunks into `blake3::Hasher`
    pub fn hash_file(path: &Path) -> Result<(blake3::Hash, RevisionId), FilesystemError> {
        let meta = std::fs::metadata(path).map_err(|e| FilesystemError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;
        let size = meta.len();

        if size <= MAX_SCRATCH_BUFFER_CAPACITY as u64 {
            return Self::with_file_bytes(path, size, |bytes, _is_utf8| Self::hash_bytes(bytes));
        }

        let mut file = std::fs::File::open(path).map_err(|e| FilesystemError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;
        let mut hasher = blake3::Hasher::new();
        let mut chunk = [0u8; STREAM_CHUNK_SIZE];

        loop {
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    hasher.update(&chunk[..n]);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => {
                    return Err(FilesystemError::Io {
                        path: path.to_path_buf(),
                        source: e,
                    });
                }
            }
        }

        let hash = hasher.finalize();
        let rev = RevisionId::from_blake3(&hash);
        Ok((hash, rev))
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
    fn test_hash_file_small_medium_and_oversized() {
        // Small file (< 256 KiB) -> thread-local scratch buffer
        let mut small = NamedTempFile::new().expect("temp small file");
        let small_bytes = b"fn test_file() {}";
        small.write_all(small_bytes).expect("write small");

        let (hash, rev) = ContentHasher::hash_file(small.path()).expect("hash small file");
        let (mem_hash, mem_rev) = ContentHasher::hash_bytes(small_bytes);
        assert_eq!(hash, mem_hash);
        assert_eq!(rev, mem_rev);

        // Medium file (>= 256 KiB, <= 2 MiB) -> thread-local scratch buffer
        let mut medium = NamedTempFile::new().expect("temp medium file");
        let medium_bytes = vec![b'a'; (SMALL_FILE_THRESHOLD_BYTES as usize) + 1024];
        medium.write_all(&medium_bytes).expect("write medium");

        let (m_hash, m_rev) = ContentHasher::hash_file(medium.path()).expect("hash medium file");
        let (m_mem_hash, m_mem_rev) = ContentHasher::hash_bytes(&medium_bytes);
        assert_eq!(m_hash, m_mem_hash);
        assert_eq!(m_rev, m_mem_rev);

        // Oversized file (> 2 MiB) -> 64 KiB chunked streaming path
        let mut large = NamedTempFile::new().expect("temp large file");
        let large_bytes = vec![b'z'; MAX_SCRATCH_BUFFER_CAPACITY + 4096];
        large.write_all(&large_bytes).expect("write large");

        let (l_hash, l_rev) = ContentHasher::hash_file(large.path()).expect("hash large file");
        let (l_mem_hash, l_mem_rev) = ContentHasher::hash_bytes(&large_bytes);
        assert_eq!(l_hash, l_mem_hash);
        assert_eq!(l_rev, l_mem_rev);
    }

    #[test]
    fn test_validate_utf8() {
        assert_eq!(
            ContentHasher::validate_utf8(b"hello world"),
            Ok("hello world")
        );
        assert!(ContentHasher::validate_utf8(&[0xFF, 0xFE]).is_err());
    }
}
