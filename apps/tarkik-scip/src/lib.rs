//! Optional SCIP compiler index importer plugin for Tarkik Engine.
//!
//! Parses `.scip` protobuf indexes, converts SCIP `(line, col)` ranges across all three
//! `PositionEncoding` modes (UTF-8, UTF-16, UTF-32) into UTF-8 byte offsets, normalizes
//! POSIX `/` relative paths across Windows and Unix, verifies file freshness via BLAKE3
//! content hashes (never mtime), and writes `EdgeProvenance::Compiler` edges into
//! `tarkik-storage` inside a single atomic SQLite transaction.

#![deny(unsafe_code)]
#![warn(missing_docs)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, Context, Result};
use protobuf::Message;
use rusqlite::{Connection, OpenFlags};
use scip::types::{Index, PositionEncoding, SymbolRole};
use tarkik_core::RelationshipKind;
use tarkik_storage::{CompilerEdgeInput, StorageEngine};

/// Summary report returned after importing a `.scip` index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScipImportReport {
    /// Total documents encountered in the `.scip` index.
    pub files_seen: usize,
    /// Documents whose BLAKE3 hashes and/or edges were imported.
    pub files_imported: usize,
    /// Documents skipped because `scip_file_hashes` already matched the live BLAKE3 hash.
    pub files_skipped_unchanged: usize,
    /// Documents skipped because the workspace file was missing or its BLAKE3 hash differed
    /// from the SCIP document's embedded text.
    pub files_skipped_stale_or_missing: usize,
    /// Number of unique `CompilerEdgeInput` edges written.
    pub edges_imported: usize,
    /// New monotonic `db_revision` if an import transaction was committed.
    pub new_revision: Option<u64>,
}

/// Normalizes a SCIP POSIX `/` (or mixed separator) relative path into a canonical
/// forward-slash relative path suitable for cross-platform matching and `scip_file_hashes`.
pub fn normalize_scip_path(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Resolves a normalized POSIX relative path against `repo_root` into a native `PathBuf`.
///
/// Rejects parent-directory traversal (`..`) and root prefixes so paths stay confined
/// inside `repo_root`.
pub fn resolve_workspace_path(repo_root: &Path, normalized_rel_path: &str) -> Result<PathBuf> {
    let mut out = repo_root.to_path_buf();
    for seg in normalized_rel_path.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            bail!("Refusing path traversal outside repo root: {normalized_rel_path}");
        }
        let candidate = Path::new(seg);
        if candidate
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            bail!("Invalid relative path segment '{seg}' in '{normalized_rel_path}'");
        }
        out.push(seg);
    }
    Ok(out)
}

/// Computes the 64-character lowercase hex BLAKE3 content hash of a file on disk.
pub fn compute_file_blake3(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read file {}", path.display()))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

/// Returns `true` iff `scip_file_hashes` records a BLAKE3 hash for `norm_rel_path` that
/// matches the live file's BLAKE3 content hash on disk.
///
/// Never relies on filesystem `mtime`: touching `mtime` without altering bytes keeps
/// SCIP edges valid, whereas editing file content invalidates them so live Tree-sitter wins.
pub fn is_scip_file_fresh(
    engine: &StorageEngine,
    repo_root: &Path,
    norm_rel_path: &str,
) -> Result<bool> {
    let norm = normalize_scip_path(norm_rel_path);
    let Some(recorded) = engine.get_scip_file_hash(&norm)? else {
        return Ok(false);
    };
    let abs = resolve_workspace_path(repo_root, &norm)?;
    if !abs.is_file() {
        return Ok(false);
    }
    let live = compute_file_blake3(&abs)?;
    Ok(recorded == live)
}

/// Converts a 0-based `(line, col)` coordinate in the given SCIP [`PositionEncoding`] into
/// a UTF-8 byte offset from the start of `source`.
///
/// Supports:
/// - `UTF8CodeUnitOffsetFromLineStart` (and `UnspecifiedPositionEncoding` fallback)
/// - `UTF16CodeUnitOffsetFromLineStart`
/// - `UTF32CodeUnitOffsetFromLineStart`
pub fn line_col_to_byte_offset(
    source: &str,
    line: u32,
    col: u32,
    encoding: PositionEncoding,
) -> Option<usize> {
    let (line_start, line_str) = find_line_slice(source, line)?;
    let in_line = match encoding {
        PositionEncoding::UTF8CodeUnitOffsetFromLineStart
        | PositionEncoding::UnspecifiedPositionEncoding => {
            let mut pos = (col as usize).min(line_str.len());
            while pos > 0 && !line_str.is_char_boundary(pos) {
                pos -= 1;
            }
            pos
        }
        PositionEncoding::UTF16CodeUnitOffsetFromLineStart => {
            let mut utf16_acc: u32 = 0;
            let mut found = line_str.len();
            for (byte_idx, ch) in line_str.char_indices() {
                if utf16_acc >= col {
                    found = byte_idx;
                    break;
                }
                utf16_acc = utf16_acc.saturating_add(ch.len_utf16() as u32);
            }
            found
        }
        PositionEncoding::UTF32CodeUnitOffsetFromLineStart => {
            let target = col as usize;
            let mut found = line_str.len();
            for (char_idx, (byte_idx, _ch)) in line_str.char_indices().enumerate() {
                if char_idx >= target {
                    found = byte_idx;
                    break;
                }
            }
            found
        }
    };
    Some(line_start + in_line)
}

/// Converts a SCIP `Occurrence.range` (`[start_line, start_char, end_char]` or
/// `[start_line, start_char, end_line, end_char]`) into `(start_line_1based, start_byte, end_byte)`.
pub fn scip_range_to_byte_span(
    source: &str,
    range: &[i32],
    encoding: PositionEncoding,
) -> Option<(u32, usize, usize)> {
    let (start_line, start_col, end_line, end_col) = match range {
        [sl, sc, ec] => (*sl, *sc, *sl, *ec),
        [sl, sc, el, ec] => (*sl, *sc, *el, *ec),
        _ => return None,
    };
    if start_line < 0 || start_col < 0 || end_line < 0 || end_col < 0 {
        return None;
    }
    let start_byte =
        line_col_to_byte_offset(source, start_line as u32, start_col as u32, encoding)?;
    let end_byte = line_col_to_byte_offset(source, end_line as u32, end_col as u32, encoding)?;
    let (lo, hi) = if start_byte <= end_byte {
        (start_byte, end_byte)
    } else {
        (end_byte, start_byte)
    };
    Some((start_line as u32 + 1, lo, hi))
}

fn find_line_slice(source: &str, target_line: u32) -> Option<(usize, &str)> {
    let mut current_line: u32 = 0;
    let mut line_start: usize = 0;
    let bytes = source.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if current_line == target_line {
            let mut line_end = idx;
            while line_end < bytes.len() && bytes[line_end] != b'\n' {
                line_end += 1;
            }
            let raw_line = &source[line_start..line_end];
            let trimmed = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            return Some((line_start, trimmed));
        }
        if b == b'\n' {
            current_line += 1;
            line_start = idx + 1;
        }
    }
    if current_line == target_line {
        let raw_line = &source[line_start..];
        let trimmed = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        return Some((line_start, trimmed));
    }
    None
}

#[derive(Debug, Clone, Copy)]
struct IndexedSymbolSpan {
    symbol_id: u64,
    start_byte: usize,
    end_byte: usize,
}

struct WorkspaceSymbolLookup {
    file_ids_by_path: HashMap<String, i64>,
    symbols_by_file: HashMap<i64, Vec<IndexedSymbolSpan>>,
}

impl WorkspaceSymbolLookup {
    fn load(db_path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .with_context(|| format!("failed to open Tarkik SQLite DB at {}", db_path.display()))?;

        let mut file_ids_by_path = HashMap::new();
        {
            let mut stmt = conn.prepare("SELECT file_id, path FROM files")?;
            let rows = stmt.query_map([], |row| {
                let fid: i64 = row.get(0)?;
                let path: String = row.get(1)?;
                Ok((fid, path))
            })?;
            for row in rows {
                let (fid, path) = row?;
                file_ids_by_path.insert(normalize_scip_path(&path), fid);
            }
        }

        let mut symbols_by_file: HashMap<i64, Vec<IndexedSymbolSpan>> = HashMap::new();
        {
            let mut stmt =
                conn.prepare("SELECT symbol_id, file_id, start_byte, end_byte FROM symbols")?;
            let rows = stmt.query_map([], |row| {
                let sid: i64 = row.get(0)?;
                let fid: i64 = row.get(1)?;
                let sb: i64 = row.get(2)?;
                let eb: i64 = row.get(3)?;
                Ok((sid as u64, fid, sb.max(0) as usize, eb.max(0) as usize))
            })?;
            for row in rows {
                let (symbol_id, fid, start_byte, end_byte) = row?;
                symbols_by_file
                    .entry(fid)
                    .or_default()
                    .push(IndexedSymbolSpan {
                        symbol_id,
                        start_byte,
                        end_byte,
                    });
            }
        }

        Ok(Self {
            file_ids_by_path,
            symbols_by_file,
        })
    }

    /// Finds the innermost Tarkik symbol whose byte span `[start_byte, end_byte]` contains
    /// `byte_offset`.
    fn find_enclosing_symbol(&self, norm_path: &str, byte_offset: usize) -> Option<u64> {
        let &fid = self.file_ids_by_path.get(norm_path)?;
        let syms = self.symbols_by_file.get(&fid)?;
        syms.iter()
            .filter(|s| s.start_byte <= byte_offset && byte_offset <= s.end_byte)
            .min_by_key(|s| (s.end_byte.saturating_sub(s.start_byte), s.symbol_id))
            .map(|s| s.symbol_id)
    }
}

fn relationship_kind_from_roles(symbol_roles: i32) -> u8 {
    if (symbol_roles & (SymbolRole::Import as i32)) != 0 {
        RelationshipKind::Imports as u8
    } else if (symbol_roles & (SymbolRole::WriteAccess as i32)) != 0 {
        RelationshipKind::WritesTo as u8
    } else if (symbol_roles & (SymbolRole::ReadAccess as i32)) != 0 {
        RelationshipKind::ReadsFrom as u8
    } else {
        RelationshipKind::Calls as u8
    }
}

struct PreparedDoc {
    norm_path: String,
    source_text: String,
    encoding: PositionEncoding,
    live_hash: String,
    already_imported: bool,
    doc_index: usize,
}

/// Imports a `.scip` index file into `<repo_root>/.tarkik/tarkik.db`.
pub fn import_scip_file(scip_path: &Path, repo_root: &Path) -> Result<ScipImportReport> {
    let bytes = std::fs::read(scip_path)
        .with_context(|| format!("failed to read SCIP index at {}", scip_path.display()))?;
    let db_path = repo_root.join(".tarkik").join("tarkik.db");
    if !db_path.exists() {
        bail!(
            "Tarkik database not found at {}. Run 'tarkik --persist {}' first.",
            db_path.display(),
            repo_root.display()
        );
    }
    let engine = StorageEngine::open(&db_path)
        .with_context(|| format!("failed to open Tarkik storage at {}", db_path.display()))?;
    import_scip_bytes(&bytes, repo_root, &engine, &db_path)
}

/// Parses raw `.scip` protobuf bytes, verifies BLAKE3 file freshness against `repo_root`,
/// resolves SCIP occurrences against `db_path`, and commits `CompilerEdgeInput` edges +
/// `scip_file_hashes` + a transactional revision bump via `engine.import_compiler_edges(...)`.
pub fn import_scip_bytes(
    scip_bytes: &[u8],
    repo_root: &Path,
    engine: &StorageEngine,
    db_path: &Path,
) -> Result<ScipImportReport> {
    let index = Index::parse_from_bytes(scip_bytes)
        .context("failed to parse .scip protobuf Index message")?;
    let lookup = WorkspaceSymbolLookup::load(db_path)?;

    let mut report = ScipImportReport {
        files_seen: index.documents.len(),
        ..ScipImportReport::default()
    };

    let mut prepared_docs: Vec<PreparedDoc> = Vec::with_capacity(index.documents.len());
    let mut scip_def_map: HashMap<String, u64> = HashMap::new();

    for (doc_index, doc) in index.documents.iter().enumerate() {
        let norm_path = normalize_scip_path(&doc.relative_path);
        if norm_path.is_empty() {
            report.files_skipped_stale_or_missing += 1;
            continue;
        }
        let Ok(abs_path) = resolve_workspace_path(repo_root, &norm_path) else {
            report.files_skipped_stale_or_missing += 1;
            continue;
        };
        if !abs_path.is_file() {
            report.files_skipped_stale_or_missing += 1;
            continue;
        }

        let source_bytes = std::fs::read(&abs_path)
            .with_context(|| format!("failed to read workspace file {}", abs_path.display()))?;
        let live_hash = blake3::hash(&source_bytes).to_hex().to_string();

        // If the SCIP document embeds source text and its BLAKE3 hash differs from the live
        // workspace file, the SCIP index is stale for this file — let live Tree-sitter win.
        if !doc.text.is_empty() {
            let scip_text_hash = blake3::hash(doc.text.as_bytes()).to_hex().to_string();
            if scip_text_hash != live_hash {
                report.files_skipped_stale_or_missing += 1;
                continue;
            }
        }

        let already_imported =
            engine.get_scip_file_hash(&norm_path)?.as_deref() == Some(&live_hash);
        let source_text = String::from_utf8_lossy(&source_bytes).into_owned();
        let encoding = doc.position_encoding.enum_value_or_default();

        // Index all definitions in valid documents (including unchanged ones) so cross-file
        // references from newly modified files can still resolve targets.
        for occ in &doc.occurrences {
            if occ.symbol.is_empty() {
                continue;
            }
            if (occ.symbol_roles & (SymbolRole::Definition as i32)) != 0 {
                if let Some((_line, start_byte, _end_byte)) =
                    scip_range_to_byte_span(&source_text, &occ.range, encoding)
                {
                    if let Some(target_sid) = lookup.find_enclosing_symbol(&norm_path, start_byte) {
                        scip_def_map.entry(occ.symbol.clone()).or_insert(target_sid);
                    }
                }
            }
        }

        if already_imported {
            report.files_skipped_unchanged += 1;
        }

        prepared_docs.push(PreparedDoc {
            norm_path,
            source_text,
            encoding,
            live_hash,
            already_imported,
            doc_index,
        });
    }

    let mut file_hashes_map: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_edges: HashSet<(u64, u64, u8)> = HashSet::new();
    let mut edges: Vec<CompilerEdgeInput> = Vec::new();

    for pdoc in &prepared_docs {
        if pdoc.already_imported {
            continue;
        }
        file_hashes_map.insert(pdoc.norm_path.clone(), pdoc.live_hash.clone());
        report.files_imported += 1;

        let doc = &index.documents[pdoc.doc_index];
        for occ in &doc.occurrences {
            if occ.symbol.is_empty() || (occ.symbol_roles & (SymbolRole::Definition as i32)) != 0 {
                continue;
            }
            let Some(&target_symbol_id) = scip_def_map.get(&occ.symbol) else {
                continue;
            };
            let Some((line_1based, start_byte, _end_byte)) =
                scip_range_to_byte_span(&pdoc.source_text, &occ.range, pdoc.encoding)
            else {
                continue;
            };
            let Some(source_symbol_id) = lookup.find_enclosing_symbol(&pdoc.norm_path, start_byte)
            else {
                continue;
            };
            if source_symbol_id == target_symbol_id {
                continue;
            }

            let kind = relationship_kind_from_roles(occ.symbol_roles);
            if seen_edges.insert((source_symbol_id, target_symbol_id, kind)) {
                edges.push(CompilerEdgeInput {
                    source_symbol_id,
                    target_symbol_id,
                    line: line_1based,
                    kind,
                    confidence: 0, // Confidence::Confirmed
                });
            }
        }
    }

    if !file_hashes_map.is_empty() || !edges.is_empty() {
        let hashes_vec: Vec<(String, String)> = file_hashes_map.into_iter().collect();
        let rev = engine.import_compiler_edges(&hashes_vec, &edges)?;
        report.edges_imported = edges.len();
        report.new_revision = Some(rev);
    }

    Ok(report)
}
