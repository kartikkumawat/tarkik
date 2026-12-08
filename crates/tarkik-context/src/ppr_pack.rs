//! Bidirectional Personalized PageRank (PPR), Multi-LOD Token-Budgeted Packing,
//! and Per-Session Monotonic Lock Ledger (`v0.4` Order 2).
//!
//! Features:
//! - **Bidirectional Quantized PPR**: walks `SoaCsrGraph` callers + callees + SQLite
//!   `co_changes`, teleporting dangling zero-outdegree nodes back to the seed vector.
//! - **Sparse-Hop Sub-Budget Cascade**: splits tokens across Handles+Types (`15%`),
//!   Hop 0 (`35%`), Hop 1 (`35%`), and Hop 2+ (`15%`), cascading unused sparse-hop tokens
//!   back into Hop 0 and Hop 1 while keeping `bytes.div_ceil(4) <= budget_tokens`.
//! - **Per-Session Lock Ledger**: stores `.tarkik/sessions/<id>.json` guarded by an
//!   in-process `Mutex` and `.tarkik/sessions/<id>.lock` (zero contention on `write.lock`).
//!   Keeps frozen prefix blocks byte-identical and records mid-session edits in
//!   `[TAIL: tarkik_expand]`.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tarkik_core::{FileId, StringInterner, SymbolId, SymbolKind};
use tarkik_graph::{NodeIdx, SoaCsrGraph, TarkikGraph};

use crate::error::{ContextError, ContextResult};

/// Co-change coupling input edge derived from git history (`co_changes`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoChangeEdge {
    /// First file relative path.
    pub file_a: String,
    /// Second file relative path.
    pub file_b: String,
    /// Commit co-change count.
    pub weight: u32,
}

/// Configuration parameters for bidirectional Personalized PageRank (`rank_subgraph_ppr`).
#[derive(Debug, Clone)]
pub struct PprRankConfig {
    /// Teleport probability back to the seed vector (`alpha`, default `0.15`).
    pub alpha: f64,
    /// Number of power-iteration rounds (default `12`).
    pub iterations: usize,
    /// Maximum ranked nodes returned.
    pub max_nodes: usize,
    /// Relative weight assigned to co-change file coupling edges vs direct call edges.
    pub co_change_weight: f64,
}

impl Default for PprRankConfig {
    fn default() -> Self {
        Self {
            alpha: 0.15,
            iterations: 12,
            max_nodes: 128,
            co_change_weight: 0.35,
        }
    }
}

/// Ranked candidate symbol produced by [`rank_subgraph_ppr`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PprRankedNode {
    /// Symbol identifier.
    pub symbol_id: SymbolId,
    /// Workspace-relative POSIX file path.
    pub rel_path: String,
    /// Short symbol name.
    pub name: String,
    /// Qualified hierarchical name.
    pub qualified_name: String,
    /// Semantic kind.
    pub kind: SymbolKind,
    /// Undirected hop distance from the closest seed (`0`, `1`, `2+`).
    pub hop: u8,
    /// Quantized PageRank mass (`(score * 1_000_000.0).round() as u64`).
    pub score_quantized: u64,
    /// Raw PageRank probability mass.
    pub score_f64: f64,
    /// Optional signature string.
    pub signature: Option<String>,
    /// Start 1-based line number.
    pub start_line: u32,
    /// End 1-based line number.
    pub end_line: u32,
    /// Optional 16-char normalized AST BLAKE3 OCC hash (populated lazily for Hop 0 anchors).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_occ_hash: Option<String>,
}

/// Cache management mode for persistent packing sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CacheMode {
    /// Preserve frozen prefix blocks byte-identical and emit `[INVALIDATED]` markers in `[TAIL]`.
    #[default]
    Append,
    /// Prune invalidated frozen blocks and re-freeze changed files with updated content.
    Prune,
}

/// Canonical handle target persisted in a session ledger so `@fN`/`@sN` never shift across revisions.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CanonicalHandleTarget {
    /// Handle string (`@f1` or `@s1`).
    pub handle: String,
    /// Canonical POSIX relative path.
    pub rel_path: String,
    /// Optional qualified symbol name (for `@sN` handles).
    pub symbol_name: Option<String>,
    /// Optional symbol kind label (for `@sN` handles).
    pub kind: Option<String>,
}

/// Persisted per-session ledger (`.tarkik/sessions/<id>.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionLedger {
    /// Sanitized session identifier.
    pub session_id: String,
    /// Slab/graph revision tag observed when frozen blocks were recorded.
    pub slab_rev: String,
    /// Map of `rel_path -> content_blake3` for frozen files.
    pub frozen_files: BTreeMap<String, String>,
    /// Map of `rel_path -> exact frozen prefix block` ordered at render time by handle number.
    #[serde(default)]
    pub frozen_blocks: BTreeMap<String, String>,
    /// Monotonic counter for `@fN` file handles.
    pub next_file_handle: u64,
    /// Monotonic counter for `@sN` symbol handles.
    pub next_symbol_handle: u64,
    /// Map of canonical target key -> handle descriptor.
    pub handles: BTreeMap<String, CanonicalHandleTarget>,
    /// Unix epoch timestamp (seconds) of the latest session update.
    pub last_used_unix_s: u64,
}

/// Budget allocation breakdown reported by [`pack_context_ppr`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackBudgetBreakdown {
    /// Total token budget requested.
    pub budget_tokens: usize,
    /// Final estimated tokens (`rendered.len().div_ceil(4)`).
    pub estimated_tokens_used: usize,
    /// Tokens consumed by `@fN`/`@sN` handles and hoisted `[TYPES]` table.
    pub handles_types_tokens: usize,
    /// Tokens consumed by Hop 0 target anchors + line hashes (after sparse-hop cascade).
    pub hop0_tokens: usize,
    /// Tokens consumed by Hop 1 collapsed skeletons.
    pub hop1_tokens: usize,
    /// Tokens consumed by Hop 2+ 1-line provenance signatures.
    pub hop2_tokens: usize,
    /// Unused tokens cascaded from sparse Hop 2+/Hop 1 pools into Hop 0 / Hop 1.
    pub cascaded_tokens: usize,
}

/// Complete output of [`pack_context_ppr`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PprPackResult {
    /// Rendered packed markdown payload respecting `budget_tokens`.
    pub packed_markdown: String,
    /// Budget breakdown (`bytes.div_ceil(4)`).
    pub budget: PackBudgetBreakdown,
    /// Ordered ranked nodes selected into the bundle.
    pub ranked_nodes: Vec<PprRankedNode>,
    /// Mid-session invalidation notices appended to `[TAIL: tarkik_expand]`.
    pub invalidations: Vec<String>,
    /// Session identifier if persistence was used.
    pub session_id: Option<String>,
    /// Cache mode used for this pack call.
    pub cache_mode: CacheMode,
}

/// Computes the 3-character hex BLAKE3 line hash used by `tarkik-mcp` `edit_lines`.
pub fn short_line_hash(line: &str) -> String {
    let h = blake3::hash(line.as_bytes()).to_hex();
    h[..3].to_string()
}

/// Estimates token consumption conservatively (`bytes.div_ceil(4)`).
pub fn estimate_tokens_bytes(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.len().div_ceil(4)
    }
}

/// Strictly validates `session_id` against `^[A-Za-z0-9_-]{1,64}$`.
///
/// Rejects empty strings, strings longer than 64 characters, slashes, `..`, NUL bytes,
/// and whitespace to prevent path traversal outside `.tarkik/sessions/`.
pub fn validate_session_id(session_id: &str) -> ContextResult<&str> {
    if session_id.is_empty() || session_id.len() > 64 {
        return Err(ContextError::InvalidParameter(format!(
            "Invalid session_id length ({}): expected 1..=64 ASCII [A-Za-z0-9_-] chars",
            session_id.len()
        )));
    }
    if !session_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(ContextError::InvalidParameter(format!(
            "Invalid session_id '{session_id}': only [A-Za-z0-9_-] characters are allowed"
        )));
    }
    Ok(session_id)
}

fn in_process_session_mutex(lock_path: &Path) -> Arc<Mutex<()>> {
    static LOCK_REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let registry = LOCK_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = registry.lock().unwrap_or_else(|e| e.into_inner());
    let key = lock_path.to_path_buf();
    Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
}

/// Runs `op` while holding BOTH the in-process per-session `Mutex` AND the OS advisory
/// file lock on `.tarkik/sessions/<id>.lock` (for reads AND atomic temp-rename writes).
///
/// This guarantees zero contention against global `.tarkik/write.lock` (`tarkik --persist`)
/// while preventing parallel MCP `tarkik_expand` calls from racing on `@sN` handles or
/// triggering Windows rename sharing violations.
pub fn with_session_lock<T, F>(tarkik_dir: &Path, session_id: &str, op: F) -> ContextResult<T>
where
    F: FnOnce(&Path) -> ContextResult<T>,
{
    validate_session_id(session_id)?;
    let sessions_dir = tarkik_dir.join("sessions");
    fs::create_dir_all(&sessions_dir)?;
    let lock_path = sessions_dir.join(format!("{session_id}.lock"));
    let mutex = in_process_session_mutex(&lock_path);
    let _proc_guard = mutex.lock().unwrap_or_else(|e| e.into_inner());

    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    lock_file.lock()?;

    let res = op(&sessions_dir);
    let _ = lock_file.unlock();
    res
}

fn now_unix_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_atomic_json(target_path: &Path, ledger: &SessionLedger) -> ContextResult<()> {
    let tid = format!("{:?}", std::thread::current().id())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>();
    let tmp_name = format!(
        "{}.tmp.{}.{}",
        target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("session.json"),
        std::process::id(),
        tid
    );
    let tmp_path = target_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);
    let bytes = serde_json::to_vec_pretty(ledger)
        .map_err(|e| ContextError::Internal(format!("Failed to serialize ledger: {e}")))?;
    {
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&tmp_path)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    if let Err(err) = fs::rename(&tmp_path, target_path) {
        let _ = fs::remove_file(target_path);
        fs::rename(&tmp_path, target_path).map_err(|_| err)?;
    }
    Ok(())
}

/// Reads and deserializes `.tarkik/sessions/<id>.json` under the dedicated per-session lock.
pub fn load_session_ledger(
    tarkik_dir: &Path,
    session_id: &str,
) -> ContextResult<Option<SessionLedger>> {
    validate_session_id(session_id)?;
    with_session_lock(tarkik_dir, session_id, |sessions_dir| {
        let path = sessions_dir.join(format!("{session_id}.json"));
        if !path.exists() {
            return Ok(None);
        }
        let data = fs::read(&path)?;
        let ledger: SessionLedger = serde_json::from_slice(&data).map_err(|e| {
            ContextError::Internal(format!(
                "Corrupted session ledger '{}': {e}",
                path.display()
            ))
        })?;
        Ok(Some(ledger))
    })
}

/// Runs bidirectional quantized Personalized PageRank over `SoaCsrGraph` edges
/// (**callers + callees + `co_changes`**), teleporting dangling zero-outdegree nodes
/// back to the seed vector.
pub fn rank_subgraph_ppr(
    csr: &SoaCsrGraph,
    graph: &TarkikGraph,
    interner: &StringInterner,
    file_paths: &HashMap<FileId, String>,
    seeds: &[SymbolId],
    co_changes: &[CoChangeEdge],
    cfg: &PprRankConfig,
) -> Vec<PprRankedNode> {
    let n = csr.total_node_count();
    if n == 0 || seeds.is_empty() {
        return Vec::new();
    }

    // Collect valid, non-deleted seed indices.
    let mut seed_indices = Vec::new();
    let mut seed_set = HashSet::new();
    for &s in seeds {
        if let Some(idx) = csr.node_idx(s) {
            if !csr.is_deleted(idx) && seed_set.insert(idx) {
                seed_indices.push(idx);
            }
        }
    }
    if seed_indices.is_empty() {
        return Vec::new();
    }

    // Map each active rel_path -> representative SymbolId indices for co-change edges.
    let mut rep_by_file: HashMap<&str, Vec<NodeIdx>> = HashMap::new();
    for raw_idx in 0..n {
        let idx = raw_idx as NodeIdx;
        if csr.is_deleted(idx) {
            continue;
        }
        let Some(sym_id) = csr.symbol_id(idx) else {
            continue;
        };
        let Some(node) = graph.get_node(sym_id) else {
            continue;
        };
        if let Some(rp) = file_paths.get(&node.file_id) {
            let entry = rep_by_file.entry(rp.as_str()).or_default();
            if entry.len() < 3 {
                entry.push(idx);
            }
        }
    }

    // Build bidirectional adjacency with weights: outgoing (1.0) + incoming (1.0) + co_changes.
    let mut adj: Vec<Vec<(NodeIdx, f64)>> = vec![Vec::new(); n];
    for raw_u in 0..n {
        let u = raw_u as NodeIdx;
        if csr.is_deleted(u) {
            continue;
        }
        for (v, _meta) in csr.outgoing(u) {
            if !csr.is_deleted(v) && u != v {
                adj[u as usize].push((v, 1.0));
                adj[v as usize].push((u, 1.0));
            }
        }
    }

    if cfg.co_change_weight > 0.0 && !co_changes.is_empty() {
        for cc in co_changes {
            let w = (cfg.co_change_weight * (cc.weight.max(1) as f64).ln_1p()).min(1.0);
            if let (Some(a_nodes), Some(b_nodes)) = (
                rep_by_file.get(cc.file_a.as_str()),
                rep_by_file.get(cc.file_b.as_str()),
            ) {
                for &u in a_nodes {
                    for &v in b_nodes {
                        if u != v {
                            adj[u as usize].push((v, w));
                            adj[v as usize].push((u, w));
                        }
                    }
                }
            }
        }
    }

    // Deduplicate parallel edges deterministically per node & compute weight sums.
    let mut weight_sums: Vec<f64> = vec![0.0; n];
    for (u, nbrs) in adj.iter_mut().enumerate() {
        if nbrs.is_empty() {
            continue;
        }
        nbrs.sort_by_key(|(v, _)| *v);
        let mut dedup: Vec<(NodeIdx, f64)> = Vec::with_capacity(nbrs.len());
        for &(v, w) in nbrs.iter() {
            if let Some(last) = dedup.last_mut() {
                if last.0 == v {
                    last.1 = last.1.max(w);
                    continue;
                }
            }
            dedup.push((v, w));
        }
        weight_sums[u] = dedup.iter().map(|(_, w)| *w).sum();
        *nbrs = dedup;
    }

    // Undirected BFS hops from seeds for Multi-LOD tiering (0, 1, 2+).
    let mut hops: Vec<u8> = vec![u8::MAX; n];
    let mut queue = VecDeque::new();
    for &s in &seed_indices {
        hops[s as usize] = 0;
        queue.push_back(s);
    }
    while let Some(u) = queue.pop_front() {
        let next_hop = hops[u as usize].saturating_add(1);
        for &(v, _) in &adj[u as usize] {
            if hops[v as usize] > next_hop {
                hops[v as usize] = next_hop;
                queue.push_back(v);
            }
        }
    }

    // Initialize uniform seed distribution & iterate with dangling-node teleportation.
    let mut seed_vec = vec![0.0f64; n];
    let seed_mass = 1.0 / (seed_indices.len() as f64);
    for &s in &seed_indices {
        seed_vec[s as usize] = seed_mass;
    }

    let mut rank = seed_vec.clone();
    let mut next_rank = vec![0.0f64; n];
    let alpha = cfg.alpha.clamp(0.01, 0.99);

    for _ in 0..cfg.iterations.max(1) {
        next_rank.fill(0.0);
        let mut dangling_mass = 0.0f64;

        for u in 0..n {
            let r = rank[u];
            if r <= 0.0 {
                continue;
            }
            let total_w = weight_sums[u];
            if total_w <= 0.0 || adj[u].is_empty() {
                dangling_mass += r;
                continue;
            }
            let share = (1.0 - alpha) * r / total_w;
            for &(v, w) in &adj[u] {
                next_rank[v as usize] += share * w;
            }
        }

        // Teleport alpha + (1 - alpha) * dangling_mass back to seed_vec.
        let teleport_coeff = alpha + (1.0 - alpha) * dangling_mass;
        for &s in &seed_indices {
            next_rank[s as usize] += teleport_coeff * seed_vec[s as usize];
        }

        let delta: f64 = rank
            .iter()
            .zip(next_rank.iter())
            .map(|(a, b)| (a - b).abs())
            .sum();
        std::mem::swap(&mut rank, &mut next_rank);
        if delta < 1e-7 {
            break;
        }
    }

    let mut ranked = Vec::new();
    for raw_idx in 0..n {
        let idx = raw_idx as NodeIdx;
        if csr.is_deleted(idx) {
            continue;
        }
        let score_f64 = rank[raw_idx];
        let hop = hops[raw_idx];
        // Include seeds and reachable nodes (plus any non-trivial score)
        if hop == u8::MAX && score_f64 <= 0.0 {
            continue;
        }
        let Some(sym_id) = csr.symbol_id(idx) else {
            continue;
        };
        let Some(node) = graph.get_node(sym_id) else {
            continue;
        };
        let rel_path = file_paths.get(&node.file_id).cloned().unwrap_or_default();
        let name = interner
            .resolve(node.name)
            .as_deref()
            .unwrap_or("")
            .to_string();
        let qualified_name = interner
            .resolve(node.qualified_name)
            .as_deref()
            .unwrap_or(name.as_str())
            .to_string();
        let score_quantized = (score_f64 * 1_000_000.0).round() as u64;

        ranked.push(PprRankedNode {
            symbol_id: sym_id,
            rel_path,
            name,
            qualified_name,
            kind: node.kind,
            hop: if hop == u8::MAX { 3 } else { hop },
            score_quantized,
            score_f64,
            signature: node.signature.clone(),
            start_line: node.span.start.line,
            end_line: node.span.end.line,
            symbol_occ_hash: None,
        });
    }

    ranked.sort_by(|a, b| {
        Reverse(a.score_quantized)
            .cmp(&Reverse(b.score_quantized))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
            .then_with(|| a.name.cmp(&b.name))
    });
    if ranked.len() > cfg.max_nodes {
        ranked.truncate(cfg.max_nodes);
    }
    ranked
}

/// Convenience wrapper building a temporary `SoaCsrGraph` from `TarkikGraph`.
pub fn rank_graph_ppr(
    graph: &TarkikGraph,
    interner: &StringInterner,
    file_paths: &HashMap<FileId, String>,
    seeds: &[SymbolId],
    co_changes: &[CoChangeEdge],
    cfg: &PprRankConfig,
) -> Vec<PprRankedNode> {
    let csr = graph.build_soa_csr();
    rank_subgraph_ppr(&csr, graph, interner, file_paths, seeds, co_changes, cfg)
}

fn ensure_file_handle(ledger: &mut SessionLedger, rel_path: &str) -> String {
    let key = format!("file:{rel_path}");
    if let Some(existing) = ledger.handles.get(&key) {
        return existing.handle.clone();
    }
    ledger.next_file_handle += 1;
    let handle = format!("@f{}", ledger.next_file_handle);
    ledger.handles.insert(
        key,
        CanonicalHandleTarget {
            handle: handle.clone(),
            rel_path: rel_path.to_string(),
            symbol_name: None,
            kind: None,
        },
    );
    handle
}

fn ensure_symbol_handle(ledger: &mut SessionLedger, node: &PprRankedNode) -> String {
    let kind_str = format!("{:?}", node.kind);
    let key = format!(
        "sym:{}::{}::{}",
        node.rel_path, node.qualified_name, kind_str
    );
    if let Some(existing) = ledger.handles.get(&key) {
        return existing.handle.clone();
    }
    ledger.next_symbol_handle += 1;
    let handle = format!("@s{}", ledger.next_symbol_handle);
    ledger.handles.insert(
        key,
        CanonicalHandleTarget {
            handle: handle.clone(),
            rel_path: node.rel_path.clone(),
            symbol_name: Some(node.qualified_name.clone()),
            kind: Some(kind_str),
        },
    );
    handle
}

fn format_hop0_block(
    node: &PprRankedNode,
    file_handle: &str,
    sym_handle: &str,
    source: Option<&str>,
    max_lines: usize,
) -> String {
    let occ_tag = node
        .symbol_occ_hash
        .as_deref()
        .map(|h| format!(" occ:{h}"))
        .unwrap_or_default();
    let mut out = format!(
        "### {sym_handle} `{}` ({:?}, {file_handle} {}:{}-{}{occ_tag})\n",
        node.qualified_name, node.kind, node.rel_path, node.start_line, node.end_line
    );
    if let Some(src) = source {
        let lines: Vec<&str> = src.lines().collect();
        let start = node.start_line.max(1) as usize;
        let end = (node.end_line as usize).min(lines.len());
        if start <= end {
            let capped_end = end.min(start + max_lines.saturating_sub(1));
            for (offset, line) in lines[start - 1..capped_end].iter().enumerate() {
                let ln = start + offset;
                let trimmed = line.trim_end_matches('\r');
                out.push_str(&format!("{ln}:{}|{trimmed}\n", short_line_hash(trimmed)));
            }
            if capped_end < end {
                out.push_str(&format!("... (+{} lines)\n", end - capped_end));
            }
        }
    } else if let Some(sig) = &node.signature {
        out.push_str(&format!("sig: {sig}\n"));
    }
    out
}

fn format_hop1_skeleton(node: &PprRankedNode, file_handle: &str, sym_handle: &str) -> String {
    let sig = node
        .signature
        .as_deref()
        .unwrap_or(node.qualified_name.as_str());
    format!(
        "- {sym_handle} [{file_handle}:{}-{}] `{}` ({:?})\n",
        node.start_line, node.end_line, sig, node.kind
    )
}

fn format_hop2_provenance(node: &PprRankedNode, file_handle: &str, sym_handle: &str) -> String {
    format!(
        "- {sym_handle} `{}` ({file_handle}:{})\n",
        node.qualified_name, node.start_line
    )
}

/// Packs PPR-ranked nodes into a Multi-LOD, token-budgeted payload (`bytes.div_ceil(4)`)
/// with deterministic sparse-hop sub-budget cascade and optional per-session lock ledger
/// persistence (`.tarkik/sessions/<id>.json` + `<id>.lock`).
#[allow(clippy::too_many_arguments)]
pub fn pack_context_ppr(
    tarkik_dir: &Path,
    slab_rev: &str,
    ranked_nodes: &[PprRankedNode],
    source_files: &HashMap<String, String>,
    budget_tokens: usize,
    session_id: Option<&str>,
    reset_session: bool,
    cache_mode: CacheMode,
) -> ContextResult<PprPackResult> {
    let budget_tokens = budget_tokens.max(64);
    if let Some(sid) = session_id {
        validate_session_id(sid)?;
    }

    let pack_op = |ledger: &mut SessionLedger| -> ContextResult<PprPackResult> {
        if reset_session {
            *ledger = SessionLedger {
                session_id: session_id.unwrap_or("").to_string(),
                slab_rev: slab_rev.to_string(),
                ..Default::default()
            };
        }
        ledger.slab_rev = slab_rev.to_string();
        ledger.last_used_unix_s = now_unix_s();

        // Check existing frozen files against current disk/source hashes BEFORE rendering new blocks.
        let mut invalidations = Vec::new();
        let mut to_prune = Vec::new();
        for (rel_path, recorded_hash) in &ledger.frozen_files {
            let f_handle = ledger
                .handles
                .get(&format!("file:{rel_path}"))
                .map(|h| h.handle.as_str())
                .unwrap_or("@f?");
            let current_hash = source_files
                .get(rel_path)
                .map(|s| blake3::hash(s.as_bytes()).to_hex().to_string());
            if current_hash.as_ref() != Some(recorded_hash) {
                match cache_mode {
                    CacheMode::Append => {
                        invalidations.push(format!(
                            "[INVALIDATED: {f_handle} ({rel_path}) updated mid-session]"
                        ));
                    }
                    CacheMode::Prune => {
                        to_prune.push(rel_path.clone());
                    }
                }
            }
        }
        if cache_mode == CacheMode::Prune {
            for p in to_prune {
                ledger.frozen_files.remove(&p);
                ledger.frozen_blocks.remove(&p);
            }
        }

        // Group ranked candidates by Hop 0 / Hop 1 / Hop 2+ preserving deterministic PPR order.
        let hop0: Vec<&PprRankedNode> = ranked_nodes.iter().filter(|n| n.hop == 0).collect();
        let hop1: Vec<&PprRankedNode> = ranked_nodes.iter().filter(|n| n.hop == 1).collect();
        let hop2: Vec<&PprRankedNode> = ranked_nodes.iter().filter(|n| n.hop >= 2).collect();

        // Partition sub-budgets: 15% handles/types, 35% hop0, 35% hop1, 15% hop2+
        let reserve_tail = if invalidations.is_empty() { 12 } else { 40 };
        let usable_budget = budget_tokens.saturating_sub(reserve_tail).max(48);
        let handles_budget = (usable_budget * 15) / 100;
        let base_hop0_budget = (usable_budget * 35) / 100;
        let base_hop1_budget = (usable_budget * 35) / 100;
        let base_hop2_budget =
            usable_budget.saturating_sub(handles_budget + base_hop0_budget + base_hop1_budget);

        // Assign monotonic @fN/@sN handles deterministically.
        let mut sym_handles: Vec<(String, String)> = Vec::with_capacity(ranked_nodes.len());
        let mut touched_files_order: Vec<(u64, String, String)> = Vec::new();
        let mut seen_rel = HashSet::new();
        for node in ranked_nodes {
            let fh = ensure_file_handle(ledger, &node.rel_path);
            let sh = ensure_symbol_handle(ledger, node);
            if seen_rel.insert(node.rel_path.clone()) {
                let fnum = fh
                    .trim_start_matches("@f")
                    .parse::<u64>()
                    .unwrap_or(u64::MAX);
                touched_files_order.push((fnum, node.rel_path.clone(), fh.clone()));
            }
            sym_handles.push((fh, sh));
        }

        let handle_for_ptr = |node: &PprRankedNode| -> (String, String) {
            for (idx, n) in ranked_nodes.iter().enumerate() {
                if std::ptr::eq(n, node) {
                    return sym_handles[idx].clone();
                }
            }
            ("@f0".to_string(), "@s0".to_string())
        };

        // 1. Render Hop 2+ first so any unused budget cascades to Hop 0 / Hop 1.
        let mut hop2_section = String::new();
        for node in &hop2 {
            let (fh, sh) = handle_for_ptr(node);
            let line = format_hop2_provenance(node, &fh, &sh);
            if estimate_tokens_bytes(&hop2_section) + estimate_tokens_bytes(&line)
                <= base_hop2_budget
            {
                hop2_section.push_str(&line);
            } else {
                break;
            }
        }
        let hop2_used = estimate_tokens_bytes(&hop2_section);
        let spare_from_hop2 = base_hop2_budget.saturating_sub(hop2_used);

        // 2. Render Hop 1 skeletons and cascade any unused tokens to Hop 0!
        // First estimate Hop 1 consumption up to base_hop1_budget; if sparse, give spare to Hop 0.
        let mut hop1_section = String::new();
        for node in &hop1 {
            let (fh, sh) = handle_for_ptr(node);
            let line = format_hop1_skeleton(node, &fh, &sh);
            if estimate_tokens_bytes(&hop1_section) + estimate_tokens_bytes(&line)
                <= base_hop1_budget
            {
                hop1_section.push_str(&line);
            } else {
                break;
            }
        }
        let hop1_used = estimate_tokens_bytes(&hop1_section);
        let spare_from_hop1 = base_hop1_budget.saturating_sub(hop1_used);

        // 3. Hop 0 receives base_hop0_budget + spare_from_hop2 + spare_from_hop1!
        let effective_hop0_budget = base_hop0_budget + spare_from_hop2 + spare_from_hop1;
        let cascaded_tokens = spare_from_hop2 + spare_from_hop1;
        let mut hop0_section = String::new();
        for node in &hop0 {
            let (fh, sh) = handle_for_ptr(node);
            let src = source_files.get(&node.rel_path).map(String::as_str);
            // Adaptive line cap proportional to effective Hop 0 budget
            let line_cap = ((effective_hop0_budget * 4) / 56).clamp(8, 160);
            let block = format_hop0_block(node, &fh, &sh, src, line_cap);
            if estimate_tokens_bytes(&hop0_section) + estimate_tokens_bytes(&block)
                <= effective_hop0_budget
            {
                hop0_section.push_str(&block);
            } else if hop0_section.is_empty() {
                // Ensure at least a header/partial anchor if budget is small
                let compact = format_hop0_block(node, &fh, &sh, src, 4);
                let max_bytes = effective_hop0_budget * 4;
                hop0_section.push_str(&compact.chars().take(max_bytes).collect::<String>());
                break;
            } else {
                break;
            }
        }
        let hop0_used = estimate_tokens_bytes(&hop0_section);

        // If Hop 0 didn't consume all of effective_hop0_budget and Hop 1 was truncated, expand Hop 1
        let spare_after_hop0 = effective_hop0_budget.saturating_sub(hop0_used);
        if spare_after_hop0 > 16 {
            let max_h1 = base_hop1_budget + spare_after_hop0;
            let mut expanded_h1 = String::new();
            for node in &hop1 {
                let (fh, sh) = handle_for_ptr(node);
                let line = format_hop1_skeleton(node, &fh, &sh);
                if estimate_tokens_bytes(&expanded_h1) + estimate_tokens_bytes(&line) <= max_h1 {
                    expanded_h1.push_str(&line);
                } else {
                    break;
                }
            }
            hop1_section = expanded_h1;
        }
        let hop1_used_final = estimate_tokens_bytes(&hop1_section);

        // 4. Handles + hoisted [TYPES] table (budgeted strictly within handles_budget + any leftover)
        let leftover_before_handles =
            usable_budget.saturating_sub(handles_budget + hop0_used + hop1_used_final + hop2_used);
        let effective_handles_budget = handles_budget + leftover_before_handles;
        let mut handles_section = String::from("[HANDLES & TYPES]\n");
        let mut sorted_handles: Vec<(u64, &CanonicalHandleTarget)> = ledger
            .handles
            .values()
            .filter_map(|t| {
                let n = t
                    .handle
                    .trim_start_matches("@f")
                    .trim_start_matches("@s")
                    .parse::<u64>()
                    .ok()?;
                Some((n, t))
            })
            .collect();
        sorted_handles.sort_by(|a, b| a.1.handle.cmp(&b.1.handle).then_with(|| a.0.cmp(&b.0)));

        for (_, t) in sorted_handles {
            let line = match (&t.symbol_name, &t.kind) {
                (Some(sym), Some(kind)) => {
                    format!("{} = {} ({kind} in {})\n", t.handle, sym, t.rel_path)
                }
                _ => format!("{} = {}\n", t.handle, t.rel_path),
            };
            if estimate_tokens_bytes(&handles_section) + estimate_tokens_bytes(&line)
                <= effective_handles_budget
            {
                handles_section.push_str(&line);
            }
        }
        let handles_used = estimate_tokens_bytes(&handles_section);

        // 5. Session KV-prefix invariance: keep existing frozen_blocks byte-identical in @fN order,
        //    and freeze new files touched in this run.
        let mut ordered_frozen: Vec<(u64, String, String)> = ledger
            .frozen_blocks
            .iter()
            .map(|(rp, blk)| {
                let fnum = ledger
                    .handles
                    .get(&format!("file:{rp}"))
                    .and_then(|h| h.handle.trim_start_matches("@f").parse::<u64>().ok())
                    .unwrap_or(u64::MAX);
                (fnum, rp.clone(), blk.clone())
            })
            .collect();
        ordered_frozen.sort_by_key(|x| x.0);

        // Assemble newly generated body block(s) for newly touched files
        let mut newly_frozen_summary = String::new();
        touched_files_order.sort_by_key(|x| x.0);
        for (_, rp, fh) in &touched_files_order {
            if !ledger.frozen_blocks.contains_key(rp) {
                let mut block = format!("[FROZEN {fh} {rp}]\n");
                for node in ranked_nodes.iter().filter(|n| &n.rel_path == rp) {
                    block.push_str(&format!(
                        "- {} ({:?} lines {}-{})\n",
                        node.qualified_name, node.kind, node.start_line, node.end_line
                    ));
                }
                if let Some(src) = source_files.get(rp) {
                    let hash = blake3::hash(src.as_bytes()).to_hex().to_string();
                    ledger.frozen_files.insert(rp.clone(), hash);
                }
                ledger.frozen_blocks.insert(rp.clone(), block.clone());
                newly_frozen_summary.push_str(&block);
            }
        }

        let mut prefix_section = String::new();
        for (_, _, blk) in &ordered_frozen {
            prefix_section.push_str(blk);
        }
        prefix_section.push_str(&newly_frozen_summary);

        // Construct final markdown respecting budget_tokens cleanly:
        // If session_id is active, emit frozen KV prefix FIRST (byte-identical across turns!)
        // followed by current Multi-LOD view + [TAIL: tarkik_expand].
        let mut rendered = String::new();
        if session_id.is_some() && !prefix_section.is_empty() {
            rendered.push_str(&prefix_section);
            rendered.push('\n');
        }
        rendered.push_str(&handles_section);
        if !hop0_section.is_empty() {
            rendered.push_str("\n## Hop 0 (Target Anchors)\n");
            rendered.push_str(&hop0_section);
        }
        if !hop1_section.is_empty() {
            rendered.push_str("\n## Hop 1 (Skeleton Neighbors)\n");
            rendered.push_str(&hop1_section);
        }
        if !hop2_section.is_empty() {
            rendered.push_str("\n## Hop 2+ (Provenance)\n");
            rendered.push_str(&hop2_section);
        }

        // Trim volatile dynamic tail if total exceeded budget_tokens, WITHOUT mutating frozen prefix!
        let mut tail = String::from("\n[TAIL: tarkik_expand]\n");
        if invalidations.is_empty() {
            tail.push_str("status=CLEAN\n");
        } else {
            for inv in &invalidations {
                tail.push_str(inv);
                tail.push('\n');
            }
        }

        // Guarantee total estimated tokens <= budget_tokens (truncate dynamic middle sections if needed)
        let max_bytes = budget_tokens * 4;
        if rendered.len() + tail.len() > max_bytes && tail.len() < max_bytes {
            let keep_body_bytes = max_bytes - tail.len();
            if rendered.len() > keep_body_bytes {
                let prefix_len = if session_id.is_some() {
                    prefix_section.len()
                } else {
                    0
                };
                if prefix_len < keep_body_bytes {
                    let truncated_len = rendered
                        .char_indices()
                        .take_while(|(i, _)| *i <= keep_body_bytes)
                        .last()
                        .map(|(i, _)| i)
                        .unwrap_or(prefix_len);
                    rendered.truncate(truncated_len.max(prefix_len));
                }
            }
        }
        rendered.push_str(&tail);

        let total_tokens = estimate_tokens_bytes(&rendered);
        Ok(PprPackResult {
            packed_markdown: rendered,
            budget: PackBudgetBreakdown {
                budget_tokens,
                estimated_tokens_used: total_tokens,
                handles_types_tokens: handles_used,
                hop0_tokens: hop0_used,
                hop1_tokens: hop1_used_final,
                hop2_tokens: hop2_used,
                cascaded_tokens,
            },
            ranked_nodes: ranked_nodes.to_vec(),
            invalidations,
            session_id: session_id.map(str::to_string),
            cache_mode,
        })
    };

    if let Some(sid) = session_id {
        with_session_lock(tarkik_dir, sid, |sessions_dir| {
            let ledger_path = sessions_dir.join(format!("{sid}.json"));
            let mut ledger = if ledger_path.exists() && !reset_session {
                let bytes = fs::read(&ledger_path)?;
                serde_json::from_slice::<SessionLedger>(&bytes).unwrap_or_else(|_| SessionLedger {
                    session_id: sid.to_string(),
                    slab_rev: slab_rev.to_string(),
                    ..Default::default()
                })
            } else {
                SessionLedger {
                    session_id: sid.to_string(),
                    slab_rev: slab_rev.to_string(),
                    ..Default::default()
                }
            };
            let result = pack_op(&mut ledger)?;
            write_atomic_json(&ledger_path, &ledger)?;
            Ok(result)
        })
    } else {
        let mut ephemeral = SessionLedger::default();
        pack_op(&mut ephemeral)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{Confidence, Position, RelationshipKind, Span, Visibility};
    use tarkik_graph::{GraphEdge, GraphNode};

    fn make_symbol(
        graph: &mut TarkikGraph,
        interner: &StringInterner,
        id: u64,
        name: &str,
        file_id: u32,
        lines: (u32, u32),
        sig: &str,
    ) -> SymbolId {
        let sym_id = SymbolId::new(id);
        let s_name = interner.intern(name);
        let node = GraphNode::new(
            sym_id,
            s_name,
            s_name,
            SymbolKind::Function,
            Visibility::Public,
            FileId::new(file_id),
            Span::new(Position::new(lines.0, 1, 0), Position::new(lines.1, 1, 10)),
            Confidence::Confirmed,
            false,
        )
        .with_signature(sig);
        graph.add_node(node);
        sym_id
    }

    #[test]
    fn test_session_id_sanitization_rejects_traversal() {
        assert!(validate_session_id("agent_session-01").is_ok());
        assert!(validate_session_id("").is_err());
        assert!(validate_session_id("../etc/passwd").is_err());
        assert!(validate_session_id("a/b").is_err());
        assert!(validate_session_id("a\\b").is_err());
        assert!(validate_session_id("bad\0id").is_err());
        let long = "a".repeat(65);
        assert!(validate_session_id(&long).is_err());
    }

    #[test]
    fn test_bidirectional_ppr_leaf_utility_ranks_callers_and_dangling_teleports() {
        let interner = StringInterner::new();
        let mut graph = TarkikGraph::new();
        let mut file_paths = HashMap::new();
        file_paths.insert(FileId::new(1), "src/leaf.rs".to_string());
        file_paths.insert(FileId::new(2), "src/service.rs".to_string());
        file_paths.insert(FileId::new(3), "src/unrelated.rs".to_string());

        let leaf = make_symbol(
            &mut graph,
            &interner,
            1,
            "hash_token",
            1,
            (1, 5),
            "pub fn hash_token()",
        );
        let caller = make_symbol(
            &mut graph,
            &interner,
            2,
            "issue_jwt",
            2,
            (10, 25),
            "pub fn issue_jwt()",
        );
        let _unrelated = make_symbol(
            &mut graph,
            &interner,
            3,
            "render_css",
            3,
            (1, 5),
            "pub fn render_css()",
        );
        // caller -> leaf (so leaf has 0 out_degree, 1 in_degree!)
        graph
            .add_edge(
                caller,
                leaf,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();

        let ranked = rank_graph_ppr(
            &graph,
            &interner,
            &file_paths,
            &[leaf],
            &[],
            &PprRankConfig::default(),
        );
        let caller_entry = ranked
            .iter()
            .find(|r| r.symbol_id == caller)
            .expect("caller must be ranked from leaf seed via reverse edge");
        assert_eq!(caller_entry.hop, 1);
        assert!(caller_entry.score_quantized > 0);
        assert!(ranked.iter().all(|r| r.name != "render_css"));
    }

    #[test]
    fn test_sparse_hop_cascade_reallocates_unused_hop2_budget_to_hop0() {
        let dir = tempfile::tempdir().unwrap();
        let ranked = vec![PprRankedNode {
            symbol_id: SymbolId::new(10),
            rel_path: "src/leaf.rs".to_string(),
            name: "solo".to_string(),
            qualified_name: "solo".to_string(),
            kind: SymbolKind::Function,
            hop: 0,
            score_quantized: 1_000_000,
            score_f64: 1.0,
            signature: Some("pub fn solo()".to_string()),
            start_line: 1,
            end_line: 4,
            symbol_occ_hash: None,
        }];
        let mut sources = HashMap::new();
        sources.insert(
            "src/leaf.rs".to_string(),
            "pub fn solo() {\n    let a = 1;\n    let b = a + 2;\n}\n".to_string(),
        );

        let packed = pack_context_ppr(
            dir.path(),
            "rev1",
            &ranked,
            &sources,
            1000,
            None,
            false,
            CacheMode::Append,
        )
        .unwrap();
        assert_eq!(packed.budget.hop2_tokens, 0);
        assert!(
            packed.budget.cascaded_tokens > 0,
            "sparse Hop 1/Hop 2+ budget must cascade into Hop 0"
        );
        assert!(packed.budget.estimated_tokens_used <= 1000);
        assert!(packed.packed_markdown.contains("let b = a + 2;"));
    }

    #[test]
    fn test_session_ledger_concurrent_threads_and_mid_session_invalidation() {
        let dir = tempfile::tempdir().unwrap();
        let tarkik_dir = Arc::new(dir.path().to_path_buf());

        let ranked_a = vec![PprRankedNode {
            symbol_id: SymbolId::new(1),
            rel_path: "src/a.rs".to_string(),
            name: "alpha".to_string(),
            qualified_name: "alpha".to_string(),
            kind: SymbolKind::Function,
            hop: 0,
            score_quantized: 1_000_000,
            score_f64: 1.0,
            signature: Some("pub fn alpha()".to_string()),
            start_line: 1,
            end_line: 2,
            symbol_occ_hash: None,
        }];
        let mut sources = HashMap::new();
        sources.insert("src/a.rs".to_string(), "pub fn alpha() {}\n".to_string());
        sources.insert("src/b.rs".to_string(), "pub fn beta() {}\n".to_string());

        // Turn 1: establish @f1 / @s1 and frozen prefix for src/a.rs
        let turn1 = pack_context_ppr(
            tarkik_dir.as_ref(),
            "rev1",
            &ranked_a,
            &sources,
            1000,
            Some("sess-concurrency"),
            false,
            CacheMode::Append,
        )
        .unwrap();
        let frozen_prefix_a = load_session_ledger(tarkik_dir.as_ref(), "sess-concurrency")
            .unwrap()
            .unwrap()
            .frozen_blocks["src/a.rs"]
            .clone();
        assert!(turn1.packed_markdown.starts_with(&frozen_prefix_a));

        // Parallel calls sharing session_id trying to register new symbols -> no handle corruption!
        let mut handles = Vec::new();
        for i in 0..4u64 {
            let td = Arc::clone(&tarkik_dir);
            let mut src_clone = sources.clone();
            let path = format!("src/p{i}.rs");
            src_clone.insert(path.clone(), format!("pub fn p{i}() {{}}\n"));
            let node = vec![PprRankedNode {
                symbol_id: SymbolId::new(100 + i),
                rel_path: path,
                name: format!("p{i}"),
                qualified_name: format!("p{i}"),
                kind: SymbolKind::Function,
                hop: 0,
                score_quantized: 900_000,
                score_f64: 0.9,
                signature: Some(format!("pub fn p{i}()")),
                start_line: 1,
                end_line: 1,
                symbol_occ_hash: None,
            }];
            handles.push(std::thread::spawn(move || {
                pack_context_ppr(
                    td.as_ref(),
                    "rev1",
                    &node,
                    &src_clone,
                    1000,
                    Some("sess-concurrency"),
                    false,
                    CacheMode::Append,
                )
                .unwrap()
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let ledger = load_session_ledger(tarkik_dir.as_ref(), "sess-concurrency")
            .unwrap()
            .unwrap();
        // Verify unique handles across all entries (no duplicate @sN or @fN!)
        let unique_handles: HashSet<&str> =
            ledger.handles.values().map(|v| v.handle.as_str()).collect();
        assert_eq!(unique_handles.len(), ledger.handles.len());

        // Mid-session edit to src/a.rs: frozen prefix stays byte-identical & [TAIL] emits INVALIDATED!
        sources.insert(
            "src/a.rs".to_string(),
            "pub fn alpha() { let x = 42; }\n".to_string(),
        );
        let turn2 = pack_context_ppr(
            tarkik_dir.as_ref(),
            "rev2",
            &ranked_a,
            &sources,
            1000,
            Some("sess-concurrency"),
            false,
            CacheMode::Append,
        )
        .unwrap();
        assert!(
            turn2.packed_markdown.starts_with(&frozen_prefix_a),
            "frozen prefix for src/a.rs must remain byte-identical under Append mode"
        );
        assert!(
            turn2
                .invalidations
                .iter()
                .any(|m| m.contains("@f1") && m.contains("src/a.rs")),
            "expected [INVALIDATED: @f1 (src/a.rs)] in turn2: {:?}",
            turn2.invalidations
        );
        assert!(turn2.packed_markdown.contains("[TAIL: tarkik_expand]"));
    }
}
