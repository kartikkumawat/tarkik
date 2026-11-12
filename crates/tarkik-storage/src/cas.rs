//! Content-Addressed Storage (CAS) for source code deduplication across revisions.

use crate::compression::{compress, decompress, DEFAULT_COMPRESSION_LEVEL};
use crate::error::StorageResult;
use rusqlite::{params, Connection, OptionalExtension};

/// Content-Addressed Storage engine backed by BLAKE3 hashes and SQLite blob storage.
pub struct ContentAddressedStore;

impl ContentAddressedStore {
    /// Stores source code content, returning its authoritative 256-bit BLAKE3 hash in hexadecimal.
    ///
    /// If an identical blob already exists, increments its reference count without duplicating content.
    pub fn store_content(conn: &Connection, content: &[u8]) -> StorageResult<String> {
        let hash = blake3::hash(content).to_hex().to_string();

        let mut stmt = conn.prepare("SELECT ref_count FROM blobs WHERE hash = ?1")?;

        let existing_ref: Option<i64> =
            stmt.query_row(params![hash], |row| row.get(0)).optional()?;

        if let Some(count) = existing_ref {
            conn.execute(
                "UPDATE blobs SET ref_count = ?1 WHERE hash = ?2",
                params![count + 1, hash],
            )?;
        } else {
            let compressed = compress(content, DEFAULT_COMPRESSION_LEVEL)?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);

            conn.execute(
                "INSERT INTO blobs (hash, size_bytes, ref_count, created_at, content) VALUES (?1, ?2, 1, ?3, ?4)",
                params![hash, content.len() as i64, now, compressed],
            )?;
        }

        Ok(hash)
    }

    /// Retrieves uncompressed source content by its BLAKE3 hash.
    pub fn get_content(conn: &Connection, hash: &str) -> StorageResult<Option<Vec<u8>>> {
        let mut stmt = conn.prepare("SELECT content FROM blobs WHERE hash = ?1")?;
        let compressed: Option<Vec<u8>> =
            stmt.query_row(params![hash], |row| row.get(0)).optional()?;

        match compressed {
            Some(blob) => {
                let decompressed = decompress(&blob)?;
                Ok(Some(decompressed))
            }
            None => Ok(None),
        }
    }

    /// Releases a reference to a stored blob, deleting it when the reference count drops to zero.
    pub fn release_content(conn: &Connection, hash: &str) -> StorageResult<bool> {
        let mut stmt = conn.prepare("SELECT ref_count FROM blobs WHERE hash = ?1")?;
        let count: Option<i64> = stmt.query_row(params![hash], |row| row.get(0)).optional()?;

        match count {
            Some(c) if c <= 1 => {
                conn.execute("DELETE FROM blobs WHERE hash = ?1", params![hash])?;
                Ok(true)
            }
            Some(c) => {
                conn.execute(
                    "UPDATE blobs SET ref_count = ?1 WHERE hash = ?2",
                    params![c - 1, hash],
                )?;
                Ok(false)
            }
            None => Ok(false),
        }
    }

    /// Returns the total number of unique blobs stored.
    pub fn blob_count(conn: &Connection) -> StorageResult<usize> {
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM blobs", [], |r| r.get(0))?;
        Ok(count as usize)
    }

    /// Returns the total uncompressed bytes represented across all unique blobs.
    pub fn total_uncompressed_bytes(conn: &Connection) -> StorageResult<u64> {
        let total: Option<i64> = conn
            .query_row("SELECT SUM(size_bytes) FROM blobs", [], |r| r.get(0))
            .optional()?;
        Ok(total.unwrap_or(0).max(0) as u64)
    }
}
