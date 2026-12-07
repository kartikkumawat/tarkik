//! Bounded reusable `&[u8]` file reader for zero-churn parallel ingestion.
//!
//! Avoids per-file heap allocations and UTF-8 conversion failures on non-UTF-8
//! source files (e.g. Latin-1 comments) while enforcing strict size bounds.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Maximum source file size (20 MiB) accepted by the bounded reader.
pub const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// Buffer capacity threshold above which a reusable read buffer is shrunk after use.
pub const REUSABLE_BUF_HIGH_WATERMARK: usize = 512 * 1024;

/// Target capacity when shrinking an oversized reusable read buffer.
pub const REUSABLE_BUF_SHRINK_TARGET: usize = 256 * 1024;

/// Clears `buf` and shrinks its capacity to 256 KiB if it exceeded 512 KiB.
#[inline]
pub fn shrink_reusable_buf(buf: &mut Vec<u8>) {
    buf.clear();
    if buf.capacity() > REUSABLE_BUF_HIGH_WATERMARK {
        buf.shrink_to(REUSABLE_BUF_SHRINK_TARGET);
    }
}

/// Reads `path` into reusable `buf` if it is a regular file within `max_bytes`.
///
/// Returns `Ok(Some(bytes_read))` on success, or `Ok(None)` if the path is not a
/// regular file or exceeds `max_bytes` (including if it grew past `max_bytes` while reading).
pub fn read_bounded_into(
    path: &Path,
    buf: &mut Vec<u8>,
    max_bytes: u64,
) -> io::Result<Option<usize>> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return Ok(None);
    }

    buf.clear();
    buf.reserve(meta.len() as usize + 1);
    let n = file.take(max_bytes + 1).read_to_end(buf)?;
    if n > max_bytes as usize {
        shrink_reusable_buf(buf);
        return Ok(None);
    }

    Ok(Some(n))
}

/// Reads `path` into `buf` bounded by [`MAX_FILE_BYTES`], invokes `process(&buf)`,
/// and then clears/shrinks `buf` for reuse by the next file.
pub fn read_and_process_bounded<T>(
    path: &Path,
    buf: &mut Vec<u8>,
    max_bytes: u64,
    process: impl FnOnce(&[u8]) -> T,
) -> io::Result<Option<T>> {
    let Some(_) = read_bounded_into(path, buf, max_bytes)? else {
        return Ok(None);
    };

    let result = process(buf.as_slice());
    shrink_reusable_buf(buf);
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_bounded_reader_reads_and_shrinks_oversized_buffer() {
        let mut tmp = NamedTempFile::new().unwrap();
        let payload = vec![b'a'; 700 * 1024]; // 700 KiB > 512 KiB high watermark
        tmp.write_all(&payload).unwrap();
        tmp.flush().unwrap();

        let mut buf = Vec::with_capacity(64 * 1024);
        let out = read_and_process_bounded(tmp.path(), &mut buf, MAX_FILE_BYTES, |bytes| {
            assert_eq!(bytes.len(), 700 * 1024);
            bytes.len()
        })
        .unwrap();

        assert_eq!(out, Some(700 * 1024));
        assert!(buf.is_empty());
        assert!(buf.capacity() <= REUSABLE_BUF_HIGH_WATERMARK);
    }

    #[test]
    fn test_bounded_reader_skips_file_exceeding_limit() {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(&[b'x'; 2048]).unwrap();
        tmp.flush().unwrap();

        let mut buf = Vec::with_capacity(1024);
        let out = read_bounded_into(tmp.path(), &mut buf, 1024).unwrap();
        assert_eq!(out, None);
        assert!(buf.is_empty());
    }
}
