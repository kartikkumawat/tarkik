//! Lazy Revision-Independent LSH Clone Sidecar (`v0.4` Order 3).
//!
//! Features:
//! - **Zero cold-scan cost**: Never created during default `tarkik --persist`; built lazily
//!   on first `tarkik find-reusable` or `verify_diff` clone check.
//! - **Revision-Independent Sidecar (`.tarkik/clones.cache.bin`)**: Keyed by
//!   `(content_blake3, CLONE_SCHEMA_VERSION)` so `--persist` revision bumps never orphan the
//!   clone cache. Protected by `.tarkik/clones.lock` + in-process `Mutex` and atomic temp-rename
//!   writes; stale entries whose `content_blake3` is no longer active in the workspace are pruned
//!   automatically on write.
//! - **Deterministic Fixed-Seed SplitMix64 MinHash (`64` permutations) + `16 x 4` LSH**:
//!   Never uses `DefaultHasher`; verifies exact MinHash Jaccard similarity (`matches / 64.0`) on
//!   all bucket candidates (`>= 0.65` for `find-reusable`, `>= 0.70` for `verify_diff`).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tarkik_filesystem::RepositoryScanner;
use tarkik_graph::TarkikGraph;
use tarkik_language::{LanguageAdapter, PythonAdapter, RustAdapter, SupportedLanguage};
use tree_sitter::{Node, Parser};

/// Binary magic header for `.tarkik/clones.cache.bin`.
pub const CLONE_CACHE_MAGIC: [u8; 4] = *b"TKC1";
/// Binary schema version for `.tarkik/clones.cache.bin`.
pub const CLONE_SCHEMA_VERSION: u32 = 1;
/// Number of fixed-seed MinHash permutations per function signature.
pub const MINHASH_PERMS: usize = 64;
/// Number of LSH bands (`16 * 4 = 64`).
pub const LSH_BANDS: usize = 16;
/// Number of signature rows per LSH band.
pub const LSH_ROWS: usize = 4;

/// Minimum normalized AST node count required for `tarkik find-reusable`.
pub const FIND_REUSABLE_MIN_AST_NODES: usize = 40;
/// Minimum normalized AST node count required for `verify_diff` duplicate warning.
pub const VERIFY_DIFF_MIN_AST_NODES: usize = 60;
/// Minimum unique normalized AST 4-grams required across both modes.
pub const MIN_UNIQUE_4GRAMS: usize = 15;
/// Exact MinHash Jaccard threshold for `tarkik find-reusable`.
pub const FIND_REUSABLE_JACCARD_THRESHOLD: f64 = 0.65;
/// Exact MinHash Jaccard threshold for `verify_diff` clone gate warning.
pub const VERIFY_DIFF_JACCARD_THRESHOLD: f64 = 0.70;

/// Supported language tag inside `.tarkik/clones.cache.bin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum CloneLang {
    /// Rust source file.
    Rust = 0,
    /// Python source file.
    Python = 1,
}

impl CloneLang {
    fn from_supported(lang: SupportedLanguage) -> Option<Self> {
        match lang {
            SupportedLanguage::Rust => Some(Self::Rust),
            SupportedLanguage::Python => Some(Self::Python),
            SupportedLanguage::Go
            | SupportedLanguage::TypeScript
            | SupportedLanguage::Tsx
            | SupportedLanguage::JavaScript
            | SupportedLanguage::Css
            | SupportedLanguage::Html => None,
        }
    }

    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Rust),
            1 => Some(Self::Python),
            _ => None,
        }
    }
}

/// Extracted deterministic MinHash fingerprint for a single function/method AST subtree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneFunctionEntry {
    /// Enclosing type + function name (`Type::method` or `fn_name`).
    pub qual_name: String,
    /// Bare function name.
    pub fn_name: String,
    /// 1-based start line.
    pub start_line: u32,
    /// 1-based end line.
    pub end_line: u32,
    /// Count of normalized AST nodes in the subtree.
    pub normalized_ast_nodes: usize,
    /// Count of unique AST 4-gram shingles.
    pub unique_4grams: usize,
    /// Whether the enclosing path/attributes represent test or trait boilerplate.
    pub is_test_or_boilerplate: bool,
    /// Fixed-seed SplitMix64 64-element MinHash signature.
    pub signature: Vec<u64>,
}

/// Cached per-file entry persisted inside `.tarkik/clones.cache.bin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedFileClones {
    /// BLAKE3 digest of file bytes on disk.
    pub content_blake3: [u8; 32],
    /// Schema version with which the entry was computed.
    pub schema_version: u32,
    /// Language tag.
    pub lang: CloneLang,
    /// Workspace-relative POSIX path.
    pub rel_path: String,
    /// Extracted function signatures in the file.
    pub functions: Vec<CloneFunctionEntry>,
}

/// Clone similarity match returned by [`find_reusable`] or [`evaluate_clone_gate`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CloneMatch {
    /// Query/source function identifier (if comparing an input function/file).
    pub source_function: Option<String>,
    /// Matched reusable/existing helper path.
    pub matched_rel_path: String,
    /// Matched function qualified name.
    pub matched_function: String,
    /// Start line in `matched_rel_path`.
    pub matched_start_line: u32,
    /// End line in `matched_rel_path`.
    pub matched_end_line: u32,
    /// Exact MinHash Jaccard similarity (`0.0..=1.0`, `matches / 64.0`) or `None` for FST/BM25.
    pub jaccard_similarity: Option<f64>,
    /// Inbound call/reference fan-in of `matched_function` in the graph.
    pub fan_in: usize,
    /// Routing path (`"minhash_lsh"` vs `"fst_bm25"`).
    pub strategy: String,
}

/// Advisory warning emitted by `verify_diff` when newly added code duplicates an existing helper.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CloneGateWarning {
    /// File path being modified.
    pub new_rel_path: String,
    /// Newly added/edited function name.
    pub new_function: String,
    /// Existing helper file path that could be reused.
    pub existing_rel_path: String,
    /// Existing helper function name.
    pub existing_function: String,
    /// Existing helper start line.
    pub existing_start_line: u32,
    /// Exact MinHash Jaccard similarity (`>= 0.70`).
    pub jaccard: f64,
    /// Fan-in of the new function (`<= 1`).
    pub new_fn_fan_in: usize,
    /// Fan-in of the existing helper.
    pub existing_fn_fan_in: usize,
    /// Human-readable recommendation.
    pub recommendation: String,
}

/// Output returned by [`find_reusable`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FindReusableReport {
    /// Input query/target string.
    pub query: String,
    /// Chosen routing mode (`"minhash_lsh"` vs `"fst_bm25"`).
    pub routing: String,
    /// Ranked reusable matches.
    pub matches: Vec<CloneMatch>,
}

#[inline]
const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

const fn generate_fixed_seeds() -> [u64; MINHASH_PERMS] {
    let mut seeds = [0u64; MINHASH_PERMS];
    let mut i = 0usize;
    while i < MINHASH_PERMS {
        seeds[i] = splitmix64(0x517C_C1B7_2722_0A95 ^ (i as u64 + 1));
        i += 1;
    }
    seeds
}

static FIXED_MINHASH_SEEDS: [u64; MINHASH_PERMS] = generate_fixed_seeds();

fn in_process_clones_mutex(lock_path: &Path) -> Arc<Mutex<()>> {
    static LOCK_REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let registry = LOCK_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = registry.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        map.entry(lock_path.to_path_buf())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

fn with_clones_lock<T, F>(tarkik_dir: &Path, op: F) -> Result<T>
where
    F: FnOnce(&Path) -> Result<T>,
{
    fs::create_dir_all(tarkik_dir)?;
    let lock_path = tarkik_dir.join("clones.lock");
    let mutex = in_process_clones_mutex(&lock_path);
    let _proc_guard = mutex.lock().unwrap_or_else(|e| e.into_inner());

    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    lock_file.lock()?;

    let res = op(tarkik_dir);
    let _ = lock_file.unlock();
    res
}

fn put_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    put_u32(buf, bytes.len() as u32);
    buf.extend_from_slice(bytes);
}

fn read_u8(slice: &[u8], pos: &mut usize) -> Option<u8> {
    let b = *slice.get(*pos)?;
    *pos += 1;
    Some(b)
}

fn read_u32(slice: &[u8], pos: &mut usize) -> Option<u32> {
    let bytes: [u8; 4] = slice.get(*pos..*pos + 4)?.try_into().ok()?;
    *pos += 4;
    Some(u32::from_le_bytes(bytes))
}

fn read_u64(slice: &[u8], pos: &mut usize) -> Option<u64> {
    let bytes: [u8; 8] = slice.get(*pos..*pos + 8)?.try_into().ok()?;
    *pos += 8;
    Some(u64::from_le_bytes(bytes))
}

fn read_str(slice: &[u8], pos: &mut usize) -> Option<String> {
    let len = read_u32(slice, pos)? as usize;
    let end = pos.checked_add(len)?;
    let raw = slice.get(*pos..end)?;
    *pos = end;
    String::from_utf8(raw.to_vec()).ok()
}

/// Decodes a serialized `.tarkik/clones.cache.bin` payload, returning `None` on
/// invalid magic, unsupported schema version, or truncated/corrupt records.
pub fn decode_clones_cache(bytes: &[u8]) -> Option<HashMap<[u8; 32], CachedFileClones>> {
    if bytes.len() < 12 || bytes[0..4] != CLONE_CACHE_MAGIC {
        return None;
    }
    let mut pos = 4usize;
    let version = read_u32(bytes, &mut pos)?;
    if version != CLONE_SCHEMA_VERSION {
        return None;
    }
    let entry_count = read_u32(bytes, &mut pos)? as usize;
    const MIN_ENTRY_BYTES: usize = 32 + 1 + 4 + 4;
    if entry_count > bytes.len().saturating_sub(pos) / MIN_ENTRY_BYTES {
        return None;
    }
    let mut out = HashMap::with_capacity(entry_count);

    for _ in 0..entry_count {
        let hash_end = pos.checked_add(32)?;
        let hash: [u8; 32] = bytes.get(pos..hash_end)?.try_into().ok()?;
        pos = hash_end;
        let lang = CloneLang::from_u8(read_u8(bytes, &mut pos)?)?;
        let rel_path = read_str(bytes, &mut pos)?;
        let fn_count = read_u32(bytes, &mut pos)? as usize;
        const MIN_FN_BYTES: usize = 4 + 4 + 16 + 1 + (MINHASH_PERMS * 8);
        if fn_count > bytes.len().saturating_sub(pos) / MIN_FN_BYTES {
            return None;
        }
        let mut functions = Vec::with_capacity(fn_count);
        for _ in 0..fn_count {
            let qual_name = read_str(bytes, &mut pos)?;
            let fn_name = read_str(bytes, &mut pos)?;
            let start_line = read_u32(bytes, &mut pos)?;
            let end_line = read_u32(bytes, &mut pos)?;
            let normalized_ast_nodes = read_u32(bytes, &mut pos)? as usize;
            let unique_4grams = read_u32(bytes, &mut pos)? as usize;
            let is_test_or_boilerplate = read_u8(bytes, &mut pos)? != 0;
            let mut signature = Vec::with_capacity(MINHASH_PERMS);
            for _ in 0..MINHASH_PERMS {
                signature.push(read_u64(bytes, &mut pos)?);
            }
            functions.push(CloneFunctionEntry {
                qual_name,
                fn_name,
                start_line,
                end_line,
                normalized_ast_nodes,
                unique_4grams,
                is_test_or_boilerplate,
                signature,
            });
        }
        out.insert(
            hash,
            CachedFileClones {
                content_blake3: hash,
                schema_version: version,
                lang,
                rel_path,
                functions,
            },
        );
    }

    Some(out)
}

fn encode_clones_cache(
    entries: &HashMap<[u8; 32], CachedFileClones>,
    active_hashes: Option<&HashSet<[u8; 32]>>,
) -> Vec<u8> {
    let mut kept: Vec<&CachedFileClones> = entries
        .values()
        .filter(|e| {
            e.schema_version == CLONE_SCHEMA_VERSION
                && active_hashes.is_none_or(|active| active.contains(&e.content_blake3))
        })
        .collect();
    kept.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    let mut buf = Vec::with_capacity(12 + kept.len() * 256);
    buf.extend_from_slice(&CLONE_CACHE_MAGIC);
    put_u32(&mut buf, CLONE_SCHEMA_VERSION);
    put_u32(&mut buf, kept.len() as u32);

    for entry in kept {
        buf.extend_from_slice(&entry.content_blake3);
        buf.push(entry.lang as u8);
        put_str(&mut buf, &entry.rel_path);
        put_u32(&mut buf, entry.functions.len() as u32);
        for func in &entry.functions {
            put_str(&mut buf, &func.qual_name);
            put_str(&mut buf, &func.fn_name);
            put_u32(&mut buf, func.start_line);
            put_u32(&mut buf, func.end_line);
            put_u32(&mut buf, func.normalized_ast_nodes as u32);
            put_u32(&mut buf, func.unique_4grams as u32);
            buf.push(u8::from(func.is_test_or_boilerplate));
            for i in 0..MINHASH_PERMS {
                let v = func.signature.get(i).copied().unwrap_or(u64::MAX);
                put_u64(&mut buf, v);
            }
        }
    }
    buf
}

fn write_atomic_bytes(target_path: &Path, bytes: &[u8]) -> Result<()> {
    let tid = format!("{:?}", std::thread::current().id())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>();
    let tmp_path = target_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(
            "clones.cache.bin.tmp.{}.{}",
            std::process::id(),
            tid
        ));
    {
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(err) = fs::rename(&tmp_path, target_path) {
        let _ = fs::remove_file(target_path);
        fs::rename(&tmp_path, target_path)
            .with_context(|| format!("atomic rename failed: {err}"))?;
    }
    Ok(())
}

/// Reads `.tarkik/clones.cache.bin` under `.tarkik/clones.lock`.
pub fn load_clones_cache(tarkik_dir: &Path) -> Result<HashMap<[u8; 32], CachedFileClones>> {
    with_clones_lock(tarkik_dir, |dir| {
        let path = dir.join("clones.cache.bin");
        if !path.exists() {
            return Ok(HashMap::new());
        }
        let bytes = fs::read(&path)?;
        Ok(decode_clones_cache(&bytes).unwrap_or_default())
    })
}

fn is_test_rel_path(rel_path: &str) -> bool {
    let lower = rel_path.replace('\\', "/").to_lowercase();
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_tests.rs")
        || lower
            .rsplit('/')
            .next()
            .is_some_and(|f| f.starts_with("test_") && f.ends_with(".py"))
}

fn is_noise_ast_kind(kind: &str) -> bool {
    matches!(
        kind,
        "line_comment"
            | "block_comment"
            | "comment"
            | "("
            | ")"
            | "{"
            | "}"
            | "["
            | "]"
            | ","
            | ";"
            | ":"
            | "."
            | "::"
            | "->"
            | "=>"
    )
}

fn normalized_ast_token(kind: &str) -> &str {
    match kind {
        "identifier" | "field_identifier" | "type_identifier" | "shorthand_field_identifier" => {
            "ID"
        }
        "integer_literal" | "float_literal" | "string_literal" | "raw_string_literal"
        | "char_literal" | "boolean_literal" | "integer" | "float" | "string" | "true"
        | "false" | "none" => "LIT",
        other => other,
    }
}

fn extract_minhash_from_subtree(node: Node<'_>) -> (usize, usize, Vec<u64>) {
    let mut tokens: Vec<&'static str> = Vec::with_capacity(64);
    let mut raw_tokens: Vec<String> = Vec::with_capacity(64);
    let mut stack = vec![node];
    while let Some(cur) = stack.pop() {
        let k = cur.kind();
        if !is_noise_ast_kind(k) {
            let norm = normalized_ast_token(k);
            if matches!(norm, "ID" | "LIT") {
                tokens.push(norm);
            } else {
                raw_tokens.push(norm.to_string());
                tokens.push("");
            }
        }
        let child_count = cur.child_count();
        for idx in (0..child_count).rev() {
            if let Some(ch) = cur.child(idx) {
                stack.push(ch);
            }
        }
    }

    // Build flat normalized string slice vector for 4-grams.
    let mut flat: Vec<String> = Vec::with_capacity(tokens.len());
    let mut raw_iter = raw_tokens.into_iter();
    for t in tokens {
        if t.is_empty() {
            if let Some(r) = raw_iter.next() {
                flat.push(r);
            }
        } else {
            flat.push(t.to_string());
        }
    }

    let normalized_ast_nodes = flat.len();
    if flat.len() < 4 {
        return (normalized_ast_nodes, 0, vec![u64::MAX; MINHASH_PERMS]);
    }

    let mut shingles = HashSet::with_capacity(flat.len());
    let mut hasher_buf = String::with_capacity(64);
    for win in flat.windows(4) {
        hasher_buf.clear();
        hasher_buf.push_str(&win[0]);
        hasher_buf.push('|');
        hasher_buf.push_str(&win[1]);
        hasher_buf.push('|');
        hasher_buf.push_str(&win[2]);
        hasher_buf.push('|');
        hasher_buf.push_str(&win[3]);
        let b3 = blake3::hash(hasher_buf.as_bytes());
        let h0 = u64::from_le_bytes(b3.as_bytes()[0..8].try_into().unwrap_or([0; 8]));
        shingles.insert(h0);
    }

    let unique_4grams = shingles.len();
    let mut signature = vec![u64::MAX; MINHASH_PERMS];
    for (perm_idx, &seed) in FIXED_MINHASH_SEEDS.iter().enumerate() {
        let mut min_val = u64::MAX;
        for &h0 in &shingles {
            let mixed = splitmix64(h0 ^ seed);
            if mixed < min_val {
                min_val = mixed;
            }
        }
        signature[perm_idx] = min_val;
    }

    (normalized_ast_nodes, unique_4grams, signature)
}

fn node_text<'a>(node: Node<'_>, source: &'a [u8]) -> &'a str {
    node.utf8_text(source).unwrap_or("").trim()
}

fn is_rust_boilerplate_impl(impl_header: &str) -> bool {
    let trimmed = impl_header.trim();
    for trait_name in ["Debug", "Default", "Display", "Clone", "PartialEq", "From"] {
        if trimmed.contains(&format!("impl {trait_name} "))
            || trimmed.contains(&format!("impl<{trait_name}"))
            || trimmed.contains(&format!(":: {trait_name}"))
            || trimmed.starts_with(&format!("impl {trait_name}<"))
        {
            return true;
        }
    }
    false
}

fn has_preceding_test_or_derive(node: Node<'_>, source: &[u8]) -> bool {
    let mut prev = node.prev_sibling();
    while let Some(sib) = prev {
        if sib.kind() == "attribute_item" {
            let txt = node_text(sib, source);
            if txt.contains("#[test]")
                || txt.contains("cfg(test)")
                || txt.contains("derive(")
                || txt.contains("@app.")
                || txt.contains("@router.")
            {
                return true;
            }
            prev = sib.prev_sibling();
            continue;
        }
        break;
    }
    if node.kind() == "decorated_definition" {
        let txt = node_text(node, source);
        if txt.contains("@app.") || txt.contains("@router.") {
            return true;
        }
    }
    false
}

/// Extracts MinHash AST clone entries for every function in `source`.
pub fn extract_file_clone_entries(
    lang: SupportedLanguage,
    rel_path: &str,
    source: &[u8],
) -> Result<Vec<CloneFunctionEntry>> {
    let ts_lang = match lang {
        SupportedLanguage::Rust => RustAdapter::new().tree_sitter_language(),
        SupportedLanguage::Python => PythonAdapter::new().tree_sitter_language(),
        _ => return Ok(Vec::new()),
    };
    let mut parser = Parser::new();
    parser.set_language(&ts_lang)?;
    let tree = parser
        .parse(source, None)
        .context("Tree-sitter parse failed during clone extraction")?;

    let is_test_path = is_test_rel_path(rel_path);
    let mut out = Vec::new();
    let mut stack: Vec<(Node<'_>, Option<String>, bool)> = vec![(tree.root_node(), None, false)];

    while let Some((node, enclosing, in_boiler)) = stack.pop() {
        let kind = node.kind();
        let mut next_enclosing = enclosing.clone();
        let mut next_boiler = in_boiler;

        if matches!(kind, "impl_item" | "class_definition") {
            if let Some(t) = node
                .child_by_field_name("type")
                .or_else(|| node.child_by_field_name("name"))
            {
                next_enclosing = Some(node_text(t, source).to_string());
            }
            if kind == "impl_item" && is_rust_boilerplate_impl(node_text(node, source)) {
                next_boiler = true;
            }
        }

        if matches!(kind, "function_item" | "function_definition") {
            let fn_name = node
                .child_by_field_name("name")
                .map(|n| node_text(n, source).to_string())
                .unwrap_or_else(|| "<anon>".to_string());
            let qual_name = match &enclosing {
                Some(t) => format!("{t}::{fn_name}"),
                None => fn_name.clone(),
            };
            let is_boiler =
                is_test_path || next_boiler || has_preceding_test_or_derive(node, source);
            let (normalized_ast_nodes, unique_4grams, signature) =
                extract_minhash_from_subtree(node);
            out.push(CloneFunctionEntry {
                qual_name,
                fn_name,
                start_line: node.start_position().row as u32 + 1,
                end_line: node.end_position().row as u32 + 1,
                normalized_ast_nodes,
                unique_4grams,
                is_test_or_boilerplate: is_boiler,
                signature,
            });
            continue;
        }

        let count = node.child_count();
        for idx in (0..count).rev() {
            if let Some(ch) = node.child(idx) {
                stack.push((ch, next_enclosing.clone(), next_boiler));
            }
        }
    }

    Ok(out)
}

/// Computes exact MinHash Jaccard similarity (`matches / 64.0`) between two signatures.
pub fn exact_minhash_jaccard(a: &[u64], b: &[u64]) -> f64 {
    if a.len() < MINHASH_PERMS || b.len() < MINHASH_PERMS {
        return 0.0;
    }
    let matches = (0..MINHASH_PERMS).filter(|&i| a[i] == b[i]).count();
    (matches as f64) / (MINHASH_PERMS as f64)
}

fn lsh_band_key(lang: CloneLang, band: usize, sig: &[u64]) -> u64 {
    let base = band * LSH_ROWS;
    let mut acc = (lang as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (band as u64 + 1);
    for row in 0..LSH_ROWS {
        let v = sig.get(base + row).copied().unwrap_or(u64::MAX);
        acc = splitmix64(acc ^ v);
    }
    acc
}

/// Lazily initializes/updates `.tarkik/clones.cache.bin` for the current workspace and prunes stale hashes.
pub fn sync_clones_cache_for_workspace(repo_root: &Path) -> Result<Vec<CachedFileClones>> {
    let entries = RepositoryScanner::new().scan_metadata_only(repo_root)?;
    let mut disk_files: Vec<(String, SupportedLanguage, [u8; 32], Vec<u8>)> = Vec::new();
    let mut active_hashes = HashSet::new();

    for entry in entries {
        let Some(lang) = SupportedLanguage::from_path(&entry.absolute_path) else {
            continue;
        };
        let Ok(bytes) = fs::read(&entry.absolute_path) else {
            continue;
        };
        let hash = *blake3::hash(&bytes).as_bytes();
        let rel = entry.relative_path.replace('\\', "/");
        active_hashes.insert(hash);
        disk_files.push((rel, lang, hash, bytes));
    }

    let tarkik_dir = repo_root.join(".tarkik");
    with_clones_lock(&tarkik_dir, |dir| {
        let cache_path = dir.join("clones.cache.bin");
        let mut cache_map = if cache_path.exists() {
            fs::read(&cache_path)
                .ok()
                .and_then(|b| decode_clones_cache(&b))
                .unwrap_or_default()
        } else {
            HashMap::new()
        };

        let mut dirty = false;
        let stale_keys: Vec<[u8; 32]> = cache_map
            .keys()
            .filter(|h| !active_hashes.contains(*h))
            .copied()
            .collect();
        for k in stale_keys {
            cache_map.remove(&k);
            dirty = true;
        }

        for (rel, lang, hash, bytes) in &disk_files {
            if let Some(existing) = cache_map.get(hash) {
                if existing.rel_path == *rel && existing.schema_version == CLONE_SCHEMA_VERSION {
                    continue;
                }
            }
            let Some(clone_lang) = CloneLang::from_supported(*lang) else {
                continue;
            };
            let functions = extract_file_clone_entries(*lang, rel, bytes)?;
            cache_map.insert(
                *hash,
                CachedFileClones {
                    content_blake3: *hash,
                    schema_version: CLONE_SCHEMA_VERSION,
                    lang: clone_lang,
                    rel_path: rel.clone(),
                    functions,
                },
            );
            dirty = true;
        }

        if dirty || !cache_path.exists() {
            let encoded = encode_clones_cache(&cache_map, Some(&active_hashes));
            write_atomic_bytes(&cache_path, &encoded)?;
        }

        let mut out: Vec<CachedFileClones> = cache_map.into_values().collect();
        out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        Ok(out)
    })
}

fn fan_in_lookup_map(
    graph: &TarkikGraph,
    interner: &tarkik_core::StringInterner,
) -> HashMap<String, usize> {
    let mut map: HashMap<String, usize> = HashMap::new();
    for node in graph.raw_graph().node_weights() {
        let deg = graph.in_degree(node.id);
        if let Some(name) = interner.resolve(node.name) {
            let entry = map.entry(name.to_string()).or_insert(0);
            *entry = (*entry).max(deg);
        }
        if let Some(qname) = interner.resolve(node.qualified_name) {
            let entry = map.entry(qname.to_string()).or_insert(0);
            *entry = (*entry).max(deg);
        }
    }
    map
}

fn looks_like_code_or_file(repo_root: &Path, query: &str) -> bool {
    let direct = repo_root.join(query);
    if direct.is_file() {
        return true;
    }
    query.contains('{')
        || query.contains('(')
        || query.contains('\n')
        || query.contains(';')
        || query.starts_with("fn ")
        || query.starts_with("def ")
        || query.ends_with(".rs")
        || query.ends_with(".py")
}

type LshBucketMap<'a> = HashMap<(usize, u64), Vec<(CloneLang, &'a str, &'a CloneFunctionEntry)>>;

fn build_lsh_buckets<'a>(cached: &'a [CachedFileClones], min_ast_nodes: usize) -> LshBucketMap<'a> {
    let mut lsh_buckets: LshBucketMap<'a> = HashMap::new();
    for file in cached {
        for func in &file.functions {
            if func.is_test_or_boilerplate
                || func.normalized_ast_nodes < min_ast_nodes
                || func.unique_4grams < MIN_UNIQUE_4GRAMS
            {
                continue;
            }
            for band in 0..LSH_BANDS {
                let key = lsh_band_key(file.lang, band, &func.signature);
                lsh_buckets.entry((band, key)).or_default().push((
                    file.lang,
                    file.rel_path.as_str(),
                    func,
                ));
            }
        }
    }
    lsh_buckets
}

/// Finds reusable helpers for `query_or_target`, routing code/file/symbol inputs to
/// lazy LSH + exact MinHash Jaccard (`>= 0.65`) and free-text descriptions to FST/keyword
/// signature/docstring search, ranked by higher `fan_in` first.
pub fn find_reusable(
    repo_root: &Path,
    query_or_target: &str,
    graph: &TarkikGraph,
    interner: &tarkik_core::StringInterner,
) -> Result<FindReusableReport> {
    let fan_in_map = fan_in_lookup_map(graph, interner);

    if looks_like_code_or_file(repo_root, query_or_target) {
        let cached = sync_clones_cache_for_workspace(repo_root)?;
        let lsh_buckets = build_lsh_buckets(&cached, FIND_REUSABLE_MIN_AST_NODES);

        // Extract query AST signatures from file path OR inline snippet.
        let direct = repo_root.join(query_or_target);
        let query_entries: Vec<(CloneLang, String, CloneFunctionEntry)> = if direct.is_file() {
            let lang = SupportedLanguage::from_path(&direct)
                .context("Unsupported file extension for AST clone matching")?;
            let clone_lang = CloneLang::from_supported(lang)
                .context("AST clone matching is currently supported for Rust and Python")?;
            let bytes = fs::read(&direct)?;
            let rel = query_or_target.replace('\\', "/");
            extract_file_clone_entries(lang, &rel, &bytes)?
                .into_iter()
                .map(|f| (clone_lang, rel.clone(), f))
                .collect()
        } else {
            let lang = if query_or_target.contains("def ") {
                SupportedLanguage::Python
            } else {
                SupportedLanguage::Rust
            };
            let clone_lang = CloneLang::from_supported(lang).unwrap_or(CloneLang::Rust);
            extract_file_clone_entries(lang, "<snippet>", query_or_target.as_bytes())?
                .into_iter()
                .map(|f| (clone_lang, "<snippet>".to_string(), f))
                .collect()
        };

        let mut matches = Vec::new();
        let mut seen = HashSet::new();
        for (q_lang, q_rel, q_fn) in &query_entries {
            for band in 0..LSH_BANDS {
                let key = lsh_band_key(*q_lang, band, &q_fn.signature);
                if let Some(bucket) = lsh_buckets.get(&(band, key)) {
                    for &(cand_lang, cand_rel, cand_fn) in bucket {
                        if cand_lang != *q_lang
                            || (cand_rel == q_rel && cand_fn.qual_name == q_fn.qual_name)
                        {
                            continue;
                        }
                        let sim = exact_minhash_jaccard(&q_fn.signature, &cand_fn.signature);
                        if sim >= FIND_REUSABLE_JACCARD_THRESHOLD {
                            let dedup_key = (
                                q_fn.qual_name.clone(),
                                cand_rel.to_string(),
                                cand_fn.qual_name.clone(),
                            );
                            if seen.insert(dedup_key) {
                                let fi = fan_in_map
                                    .get(&cand_fn.qual_name)
                                    .or_else(|| fan_in_map.get(&cand_fn.fn_name))
                                    .copied()
                                    .unwrap_or(0);
                                matches.push(CloneMatch {
                                    source_function: Some(q_fn.qual_name.clone()),
                                    matched_rel_path: cand_rel.to_string(),
                                    matched_function: cand_fn.qual_name.clone(),
                                    matched_start_line: cand_fn.start_line,
                                    matched_end_line: cand_fn.end_line,
                                    jaccard_similarity: Some(sim),
                                    fan_in: fi,
                                    strategy: "minhash_lsh".to_string(),
                                });
                            }
                        }
                    }
                }
            }
        }

        matches.sort_by(|a, b| {
            Reverse(a.fan_in)
                .cmp(&Reverse(b.fan_in))
                .then_with(|| {
                    b.jaccard_similarity
                        .unwrap_or(0.0)
                        .total_cmp(&a.jaccard_similarity.unwrap_or(0.0))
                })
                .then_with(|| a.matched_rel_path.cmp(&b.matched_rel_path))
                .then_with(|| a.matched_start_line.cmp(&b.matched_start_line))
        });

        return Ok(FindReusableReport {
            query: query_or_target.to_string(),
            routing: "minhash_lsh".to_string(),
            matches,
        });
    }

    // Free-text query -> rank graph symbols using token/BM25-style keyword match + fan_in!
    let terms: Vec<String> = query_or_target
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();

    let mut scored: Vec<(usize, usize, CloneMatch)> = Vec::new();
    for node in graph.raw_graph().node_weights() {
        let name = interner.resolve(node.name).unwrap_or_default();
        let qname = interner
            .resolve(node.qualified_name)
            .unwrap_or_else(|| name.clone());
        let sig = node.signature.as_deref().unwrap_or("");
        let doc = node.docstring.as_deref().unwrap_or("");
        let hay = format!("{qname} {sig} {doc}").to_lowercase();
        let hits = terms.iter().filter(|t| hay.contains(t.as_str())).count();
        if hits == 0 {
            continue;
        }
        let fi = graph.in_degree(node.id);
        scored.push((
            hits,
            fi,
            CloneMatch {
                source_function: None,
                matched_rel_path: format!("file_id:{}", node.file_id.as_u32()),
                matched_function: qname.to_string(),
                matched_start_line: node.span.start.line,
                matched_end_line: node.span.end.line,
                jaccard_similarity: None,
                fan_in: fi,
                strategy: "fst_bm25".to_string(),
            },
        ));
    }

    scored.sort_by(|a, b| {
        Reverse(a.1)
            .cmp(&Reverse(b.1))
            .then_with(|| Reverse(a.0).cmp(&Reverse(b.0)))
            .then_with(|| a.2.matched_function.cmp(&b.2.matched_function))
    });

    Ok(FindReusableReport {
        query: query_or_target.to_string(),
        routing: "fst_bm25".to_string(),
        matches: scored.into_iter().take(25).map(|x| x.2).collect(),
    })
}

/// Evaluates `verify_diff` advisory clone gate on `modified_files`.
///
/// Enforces:
/// - `normalized_ast_nodes >= 60` (`VERIFY_DIFF_MIN_AST_NODES`)
/// - `unique_4grams >= 15` (`MIN_UNIQUE_4GRAMS`)
/// - exact MinHash Jaccard `>= 0.70` (`VERIFY_DIFF_JACCARD_THRESHOLD`)
/// - `new_fn.fan_in <= 1`
pub fn evaluate_clone_gate(
    repo_root: &Path,
    modified_files: &[String],
    graph: &TarkikGraph,
    interner: &tarkik_core::StringInterner,
) -> Result<Vec<CloneGateWarning>> {
    if modified_files.is_empty() {
        return Ok(Vec::new());
    }
    let cached = sync_clones_cache_for_workspace(repo_root)?;
    let fan_in_map = fan_in_lookup_map(graph, interner);
    let lsh_buckets = build_lsh_buckets(&cached, VERIFY_DIFF_MIN_AST_NODES);

    let modified_set: HashSet<String> = modified_files
        .iter()
        .map(|s| s.replace('\\', "/"))
        .collect();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();

    for file in &cached {
        if !modified_set.contains(&file.rel_path) {
            continue;
        }
        for new_fn in &file.functions {
            if new_fn.is_test_or_boilerplate
                || new_fn.normalized_ast_nodes < VERIFY_DIFF_MIN_AST_NODES
                || new_fn.unique_4grams < MIN_UNIQUE_4GRAMS
            {
                continue;
            }
            let new_fan_in = fan_in_map
                .get(&new_fn.qual_name)
                .or_else(|| fan_in_map.get(&new_fn.fn_name))
                .copied()
                .unwrap_or(0);
            if new_fan_in > 1 {
                continue;
            }

            for band in 0..LSH_BANDS {
                let key = lsh_band_key(file.lang, band, &new_fn.signature);
                if let Some(bucket) = lsh_buckets.get(&(band, key)) {
                    for &(cand_lang, cand_rel, cand_fn) in bucket {
                        if cand_lang != file.lang
                            || (cand_rel == file.rel_path && cand_fn.qual_name == new_fn.qual_name)
                        {
                            continue;
                        }
                        let sim = exact_minhash_jaccard(&new_fn.signature, &cand_fn.signature);
                        if sim >= VERIFY_DIFF_JACCARD_THRESHOLD {
                            let dedup = (
                                file.rel_path.clone(),
                                new_fn.qual_name.clone(),
                                cand_rel.to_string(),
                                cand_fn.qual_name.clone(),
                            );
                            if seen.insert(dedup) {
                                let cand_fi = fan_in_map
                                    .get(&cand_fn.qual_name)
                                    .or_else(|| fan_in_map.get(&cand_fn.fn_name))
                                    .copied()
                                    .unwrap_or(0);
                                warnings.push(CloneGateWarning {
                                    new_rel_path: file.rel_path.clone(),
                                    new_function: new_fn.qual_name.clone(),
                                    existing_rel_path: cand_rel.to_string(),
                                    existing_function: cand_fn.qual_name.clone(),
                                    existing_start_line: cand_fn.start_line,
                                    jaccard: sim,
                                    new_fn_fan_in: new_fan_in,
                                    existing_fn_fan_in: cand_fi,
                                    recommendation: format!(
                                        "Reuse '{}' in {}:{} (exact MinHash Jaccard {:.2})",
                                        cand_fn.qual_name, cand_rel, cand_fn.start_line, sim
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    warnings.sort_by(|a, b| {
        b.jaccard
            .total_cmp(&a.jaccard)
            .then_with(|| a.new_rel_path.cmp(&b.new_rel_path))
            .then_with(|| a.new_function.cmp(&b.new_function))
    });
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{
        Confidence, FileId, Position, Span, StringInterner, SymbolId, SymbolKind, Visibility,
    };
    use tarkik_graph::GraphNode;

    fn big_helper_rust(fn_name: &str, var_prefix: &str) -> String {
        format!(
            "pub fn {fn_name}(input: &[u64], factor: u64) -> Vec<u64> {{\n\
             \tlet mut {var_prefix}_acc = Vec::with_capacity(input.len());\n\
             \tlet mut {var_prefix}_sum = 0u64;\n\
             \tfor &{var_prefix}_item in input {{\n\
             \t\tif {var_prefix}_item > 10 {{\n\
             \t\t\tlet {var_prefix}_scaled = {var_prefix}_item.saturating_mul(factor);\n\
             \t\t\t{var_prefix}_sum = {var_prefix}_sum.saturating_add({var_prefix}_scaled);\n\
             \t\t\t{var_prefix}_acc.push({var_prefix}_scaled ^ 0x55);\n\
             \t\t}} else if {var_prefix}_item == 0 {{\n\
             \t\t\t{var_prefix}_acc.push(1);\n\
             \t\t}} else {{\n\
             \t\t\t{var_prefix}_acc.push({var_prefix}_item + {var_prefix}_sum);\n\
             \t\t}}\n\
             \t}}\n\
             \t{var_prefix}_acc\n\
             }}\n"
        )
    }

    #[test]
    fn test_clones_cache_roundtrip_and_revision_independence_plus_active_pruning() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let a_path = src_dir.join("helper_a.rs");
        let b_path = src_dir.join("helper_b.rs");
        fs::write(&a_path, big_helper_rust("compute_norm", "lhs")).unwrap();
        fs::write(&b_path, big_helper_rust("compute_dup", "rhs")).unwrap();

        // Lazy sidecar absent until explicitly synced (zero cold-scan overhead contract).
        assert!(!dir.path().join(".tarkik").join("clones.cache.bin").exists());

        let synced = sync_clones_cache_for_workspace(dir.path()).unwrap();
        assert_eq!(synced.len(), 2);
        assert!(dir.path().join(".tarkik").join("clones.cache.bin").exists());

        // Remove helper_b.rs -> re-sync prunes stale content_blake3 automatically.
        fs::remove_file(&b_path).unwrap();
        let pruned = sync_clones_cache_for_workspace(dir.path()).unwrap();
        assert_eq!(pruned.len(), 1);
        assert_eq!(pruned[0].rel_path, "src/helper_a.rs");
    }

    #[test]
    fn test_exact_minhash_verification_noise_floor_and_clone_gate() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("helper.rs"),
            big_helper_rust("canonical_helper", "h"),
        )
        .unwrap();
        fs::write(
            src_dir.join("new_dup.rs"),
            big_helper_rust("new_duplicate", "n"),
        )
        .unwrap();
        // Tiny getter < 40 AST nodes must be suppressed by noise floor.
        fs::write(
            src_dir.join("tiny.rs"),
            "pub fn tiny(x: i32) -> i32 { x + 1 }\n",
        )
        .unwrap();

        let interner = StringInterner::new();
        let mut graph = TarkikGraph::new();
        let s_name = interner.intern("canonical_helper");
        graph.add_node(GraphNode::new(
            SymbolId::new(1),
            s_name,
            s_name,
            SymbolKind::Function,
            Visibility::Public,
            FileId::new(1),
            Span::new(Position::new(1, 1, 0), Position::new(15, 1, 200)),
            Confidence::Confirmed,
            false,
        ));

        let rep = find_reusable(dir.path(), "src/new_dup.rs", &graph, &interner).unwrap();
        assert_eq!(rep.routing, "minhash_lsh");
        assert!(
            rep.matches
                .iter()
                .any(|m| m.matched_function == "canonical_helper"
                    && m.jaccard_similarity.unwrap_or(0.0) >= 0.70),
            "expected canonical_helper match in {:?}",
            rep.matches
        );

        let tiny_rep = find_reusable(dir.path(), "src/tiny.rs", &graph, &interner).unwrap();
        assert!(tiny_rep.matches.is_empty());

        let warnings = evaluate_clone_gate(
            dir.path(),
            &["src/new_dup.rs".to_string()],
            &graph,
            &interner,
        )
        .unwrap();
        assert!(
            warnings.iter().any(|w| w.new_function == "new_duplicate"
                && w.existing_function == "canonical_helper"
                && w.jaccard >= 0.70),
            "expected clone gate warning for new_duplicate: {:?}",
            warnings
        );
    }

    #[test]
    fn test_exact_jaccard_filters_weak_candidates() {
        let mut a = vec![10u64; MINHASH_PERMS];
        let b = vec![20u64; MINHASH_PERMS];
        // Make 1 band (4 rows) match (~6.25% Jaccard), well below 0.65.
        a[..4].fill(20);
        assert!(exact_minhash_jaccard(&a, &b) < FIND_REUSABLE_JACCARD_THRESHOLD);
    }
}
