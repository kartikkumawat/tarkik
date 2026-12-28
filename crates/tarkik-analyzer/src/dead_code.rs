//! Two-phase dead-code strongly connected component (SCC) archaeology.
//!
//! Runs Tarjan SCC reachability over live graph symbols (`Calls`, `ReadsFrom`, `WritesTo`,
//! `Imports`, `TestedBy`, `RoutesTo`), then lazily inspects only candidate unreachable files
//! via Tree-sitter to exempt dynamic dispatch / framework roots (`impl Trait`, `#[serde(...)]`,
//! `#[no_mangle]`, callbacks passed as `.map(helper)`, Python dunders & decorators,
//! TS/JS exports, re-exports, entrypoints, tests, and LCOV `runtime_coverage`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use petgraph::algo::tarjan_scc;
use petgraph::graph::DiGraph;
use serde::{Deserialize, Serialize};
use tarkik_core::{Confidence, RelationshipKind, StringInterner, SymbolId, SymbolKind, Visibility};
use tarkik_graph::{SoaCsrGraph, TarkikGraph};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_semantic::SymbolTable;

/// Read-only graph interface shared between [`TarkikGraph`] and [`SoaCsrGraph`].
pub trait DeadCodeGraphView {
    /// Returns all live symbol IDs indexed by the graph.
    fn live_symbol_ids(&self) -> Vec<SymbolId>;
    /// Returns directed outgoing edges `(target, kind)` from `symbol`.
    fn outgoing_dead_code_edges(&self, symbol: SymbolId) -> Vec<(SymbolId, RelationshipKind)>;
}

impl DeadCodeGraphView for TarkikGraph {
    fn live_symbol_ids(&self) -> Vec<SymbolId> {
        let mut ids: Vec<SymbolId> = self.raw_graph().node_weights().map(|n| n.id).collect();
        ids.sort_by_key(|id| id.as_u64());
        ids.dedup();
        ids
    }

    fn outgoing_dead_code_edges(&self, symbol: SymbolId) -> Vec<(SymbolId, RelationshipKind)> {
        self.get_callees(symbol)
            .iter()
            .map(|e| (e.target, e.relationship))
            .collect()
    }
}

impl DeadCodeGraphView for SoaCsrGraph {
    fn live_symbol_ids(&self) -> Vec<SymbolId> {
        let mut ids = Vec::with_capacity(self.total_node_count());
        for raw in 0..self.total_node_count() {
            let idx = raw as u32;
            if !self.is_deleted(idx) {
                if let Some(sym) = self.symbol_id(idx) {
                    ids.push(sym);
                }
            }
        }
        ids.sort_by_key(|id| id.as_u64());
        ids.dedup();
        ids
    }

    fn outgoing_dead_code_edges(&self, symbol: SymbolId) -> Vec<(SymbolId, RelationshipKind)> {
        let Some(u) = self.node_idx(symbol) else {
            return Vec::new();
        };
        if self.is_deleted(u) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.for_each_outgoing(u, |v, meta| {
            if !self.is_deleted(v) {
                if let Some(dst_sym) = self.symbol_id(v) {
                    out.push((dst_sym, meta.kind()));
                }
            }
        });
        out
    }
}

/// Classification of an unreachable dead-code SCC finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeadCodeReason {
    /// Single private function or method with zero incoming reachability from any root.
    UnreachablePrivateSymbol,
    /// Closed multi-symbol SCC island (e.g. mutually recursive helpers) unreachable from roots.
    IsolatedSccIsland,
}

/// Deterministic unreachable dead-code finding produced by [`analyze_dead_code_sccs`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeadCodeFinding {
    /// Representative root symbol name of the SCC (alphabetically first).
    pub root_symbol: String,
    /// All symbols belonging to this unreachable SCC.
    pub symbols: Vec<String>,
    /// Repository-relative POSIX path containing `root_symbol`.
    pub file_path: String,
    /// 1-based start line of `root_symbol`.
    pub line: u32,
    /// Why this SCC is considered unreachable.
    pub reason: DeadCodeReason,
    /// Confidence (`Confirmed` after lazy AST root verification, `Inferred` if AST unavailable).
    pub confidence: Confidence,
}

/// Summary report returned by [`analyze_dead_code_sccs`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeadCodeReport {
    /// Total live symbols examined in the graph.
    pub total_live_symbols: usize,
    /// Total strongly connected components computed across the reachability subgraph.
    pub total_sccs: usize,
    /// Unreachable candidate findings confirmed non-exempt by Phase 2 AST inspection.
    pub findings: Vec<DeadCodeFinding>,
    /// Number of Phase 1 unreachable candidates exempted after Phase 2 AST/callback confirmation.
    pub exempted_count: usize,
}

/// Returns `true` if `kind` carries execution/data/import reachability for dead-code traversal.
fn is_reachability_edge(kind: RelationshipKind) -> bool {
    matches!(
        kind,
        RelationshipKind::Calls
            | RelationshipKind::ReadsFrom
            | RelationshipKind::WritesTo
            | RelationshipKind::Imports
            | RelationshipKind::TestedBy
            | RelationshipKind::RoutesTo
            | RelationshipKind::Inherits
            | RelationshipKind::Implements
    )
}

fn is_test_or_entry_path(rel_path: &str) -> bool {
    let lower = rel_path.replace('\\', "/").to_ascii_lowercase();
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.ends_with("_test.rs")
        || lower.ends_with("/main.rs")
        || lower == "main.rs"
        || lower.ends_with("/lib.rs")
        || lower == "lib.rs"
        || lower.ends_with("/mod.rs")
        || lower.contains("src/bin/")
        || lower.ends_with("__main__.py")
        || lower.ends_with("__init__.py")
        || lower.starts_with("test_")
        || lower.contains("/test_")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".test.js")
        || lower.ends_with(".spec.js")
        || lower.ends_with("index.ts")
        || lower.ends_with("index.js")
}

fn is_likely_framework_name(name: &str) -> bool {
    if name == "main" || name == "new" || name == "default" || name.starts_with("test_") {
        return true;
    }
    name.starts_with("__") && name.ends_with("__") && name.len() > 4
}

fn is_phase1_static_root(
    name: &str,
    qualified_name: &str,
    kind: SymbolKind,
    vis: Visibility,
    rel_path: &str,
    runtime_covered: &HashSet<String>,
) -> bool {
    if !matches!(kind, SymbolKind::Function | SymbolKind::Method) {
        return true;
    }
    let lower_ext_path = rel_path.to_ascii_lowercase();
    if lower_ext_path.ends_with(".html") || lower_ext_path.ends_with(".htm") {
        return true;
    }
    if runtime_covered.contains(name) || runtime_covered.contains(qualified_name) {
        return true;
    }
    if is_likely_framework_name(name) || is_test_or_entry_path(rel_path) {
        return true;
    }
    // Public functions at crate/package API boundaries or methods implementing traits/interfaces
    // may have external downstream callers; keep focus on private or internal unreachable SCCs.
    if vis == Visibility::Public {
        let lower = rel_path.replace('\\', "/").to_ascii_lowercase();
        if lower.ends_with("lib.rs")
            || lower.ends_with("mod.rs")
            || lower.ends_with("__init__.py")
            || lower.ends_with("index.ts")
            || lower.ends_with("index.js")
        {
            return true;
        }
    }
    false
}

/// Extracts referenced `@keyframes` animation names from CSS `animation` and `animation-name`
/// declarations (supporting comma-separated shorthand lists and ignoring comments/keywords/durations).
pub fn extract_css_animation_refs(css: &str) -> HashSet<String> {
    let mut refs = HashSet::new();
    let stripped = strip_css_comments(css);
    for decl in stripped.split([';', '{', '}']) {
        let trimmed = decl.trim();
        let Some((prop, value)) = trimmed.split_once(':') else {
            continue;
        };
        let prop_lower = prop.trim().to_ascii_lowercase();
        if prop_lower == "animation-name" {
            for item in value.split(',') {
                let name = item.trim();
                if is_css_keyframe_ident(name) {
                    refs.insert(name.to_string());
                }
            }
        } else if prop_lower == "animation" {
            for item in split_top_level_commas(value) {
                for tok in split_top_level_whitespace(item) {
                    if is_css_keyframe_ident(tok) {
                        refs.insert(tok.to_string());
                    }
                }
            }
        }
    }
    refs
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("*/") {
            rest = &after[end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(s[start..].trim());
    parts
}

fn split_top_level_whitespace(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth += 1;
            }
            ')' => depth = depth.saturating_sub(1),
            c if c.is_whitespace() && depth == 0 => {
                if let Some(st) = start.take() {
                    parts.push(&s[st..i]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(i);
                }
            }
        }
    }
    if let Some(st) = start {
        parts.push(&s[st..]);
    }
    parts
}

fn is_css_keyframe_ident(tok: &str) -> bool {
    let t = tok.trim();
    if t.is_empty() || t.contains('(') || t.contains(')') {
        return false;
    }
    let first = t.chars().next().unwrap();
    if !(first.is_ascii_alphabetic() || first == '_' || first == '-') {
        return false;
    }
    // Reject CSS custom property references (--foo) and durations / numbers.
    if t.starts_with("--") {
        return false;
    }
    if !t
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "none"
            | "infinite"
            | "normal"
            | "reverse"
            | "alternate"
            | "alternate-reverse"
            | "forwards"
            | "backwards"
            | "both"
            | "running"
            | "paused"
            | "ease"
            | "ease-in"
            | "ease-out"
            | "ease-in-out"
            | "linear"
            | "step-start"
            | "step-end"
            | "inherit"
            | "initial"
            | "unset"
            | "revert"
            | "revert-layer"
    )
}

/// AST inspection summary for one candidate file during Phase 2 confirmation.
#[derive(Default)]
struct FileAstExemptions {
    parsed_cleanly: bool,
    /// Names declared inside `impl Trait for Type`, or carrying `#[test]`/`#[no_mangle]`/`#[serde]`
    /// / `@pytest.fixture` / `@field_validator` / `export ...`, or inside `mod tests`.
    exempt_names: HashSet<String>,
    /// All identifier tokens referenced as value expressions (callbacks `.map(fn)`, `__all__`,
    /// `pub use ... fn`), mapped from identifier text -> count of non-callee-name occurrences.
    value_ref_names: HashSet<String>,
}

fn is_callback_or_export_context(node: tree_sitter::Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let pk = parent.kind();
    // Skip the declaration's own name field so defining `fn helper()` doesn't exempt itself.
    if matches!(
        pk,
        "function_item" | "function_definition" | "function_declaration" | "method_definition"
    ) && parent.child_by_field_name("name").map(|n| n.id()) == Some(node.id())
    {
        return false;
    }
    matches!(
        pk,
        "arguments"
            | "argument_list"
            | "expression_list"
            | "array"
            | "array_expression"
            | "list"
            | "tuple"
            | "use_list"
            | "scoped_use_list"
            | "export_specifier"
            | "export_clause"
            | "pair"
            | "keyword_argument"
            | "return_statement"
    )
}

fn has_rust_exempt_attr_before(node: tree_sitter::Node, src: &str) -> bool {
    let mut cur = node.prev_sibling();
    while let Some(prev) = cur {
        if prev.kind() == "attribute_item" {
            let txt = &src[prev.byte_range()];
            if txt.contains("test")
                || txt.contains("no_mangle")
                || txt.contains("export_name")
                || txt.contains("serde")
                || txt.contains("allow(dead_code)")
                || txt.contains("bench")
                || txt.contains("ctor")
                || txt.contains("proc_macro")
            {
                return true;
            }
            cur = prev.prev_sibling();
        } else {
            break;
        }
    }
    false
}

fn has_python_decorator(node: tree_sitter::Node) -> bool {
    node.parent()
        .is_some_and(|p| p.kind() == "decorated_definition")
}

fn is_inside_rust_trait_impl_or_test_mod(mut node: tree_sitter::Node, src: &str) -> bool {
    while let Some(p) = node.parent() {
        match p.kind() {
            "impl_item" if p.child_by_field_name("trait").is_some() => return true,
            "mod_item" if has_rust_exempt_attr_before(p, src) => return true,
            "export_statement" => return true,
            _ => {}
        }
        node = p;
    }
    false
}

fn inspect_file_exemptions(
    abs_path: &Path,
    registry: &LanguageRegistry,
) -> Option<FileAstExemptions> {
    let bytes = std::fs::read(abs_path).ok()?;
    let src = std::str::from_utf8(&bytes).ok()?;
    let lang = SupportedLanguage::from_path(abs_path)?;
    let Some(adapter) = registry.get_for_path(abs_path) else {
        if !matches!(
            lang,
            SupportedLanguage::TypeScript | SupportedLanguage::Tsx | SupportedLanguage::JavaScript
        ) {
            return None;
        }
        let mut out = FileAstExemptions {
            parsed_cleanly: false,
            ..Default::default()
        };
        for line in src.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed
                .strip_prefix("export function ")
                .or_else(|| trimmed.strip_prefix("export async function "))
                .or_else(|| trimmed.strip_prefix("export default function "))
            {
                if let Some(name) = rest.split(['(', '<', ' ']).next() {
                    if !name.is_empty() {
                        out.exempt_names.insert(name.to_string());
                    }
                }
            }
        }
        return Some(out);
    };

    let ts_lang = adapter.tree_sitter_language();
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&ts_lang).ok()?;
    let tree = parser.parse(&bytes, None)?;

    let mut out = FileAstExemptions {
        parsed_cleanly: true,
        ..Default::default()
    };

    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "function_item"
            | "function_definition"
            | "function_declaration"
            | "method_definition"
            | "method_declaration" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    if let Ok(name) = name_node.utf8_text(&bytes) {
                        let exempt = match lang {
                            SupportedLanguage::Rust => {
                                has_rust_exempt_attr_before(node, src)
                                    || is_inside_rust_trait_impl_or_test_mod(node, src)
                            }
                            SupportedLanguage::Python => {
                                (name.starts_with("__") && name.ends_with("__"))
                                    || has_python_decorator(node)
                            }
                            SupportedLanguage::Go => {
                                name.chars().next().is_some_and(char::is_uppercase)
                            }
                            SupportedLanguage::TypeScript
                            | SupportedLanguage::Tsx
                            | SupportedLanguage::JavaScript => {
                                is_inside_rust_trait_impl_or_test_mod(node, src)
                            }
                            SupportedLanguage::Css | SupportedLanguage::Html => false,
                        };
                        if exempt {
                            out.exempt_names.insert(name.to_string());
                        }
                    }
                }
            }
            "use_declaration" => {
                let txt = &src[node.byte_range()];
                if txt.trim_start().starts_with("pub ") {
                    let mut c = node.walk();
                    for child in node.children(&mut c) {
                        collect_identifiers_recursive(child, &bytes, &mut out.value_ref_names);
                    }
                }
            }
            "identifier" | "property_identifier" if is_callback_or_export_context(node) => {
                if let Ok(ident) = node.utf8_text(&bytes) {
                    out.value_ref_names.insert(ident.to_string());
                }
            }
            _ => {}
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }

    Some(out)
}

fn collect_identifiers_recursive(root: tree_sitter::Node, bytes: &[u8], out: &mut HashSet<String>) {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.kind() == "identifier" {
            if let Ok(txt) = n.utf8_text(bytes) {
                out.insert(txt.to_string());
            }
        }
        let mut c = n.walk();
        for ch in n.children(&mut c) {
            stack.push(ch);
        }
    }
}

/// Performs two-phase SCC dead-code archaeology over either [`TarkikGraph`] or [`SoaCsrGraph`].
///
/// 1. Runs `petgraph::algo::tarjan_scc` over live symbols and propagates reachability from
///    entry points, tests, crate/module boundaries, and SQLite `runtime_coverage` symbols.
/// 2. Lazily Tree-sitter parses ONLY candidate files containing unreachable functions/methods
///    to exempt `impl Trait`, attributes/decorators (`#[serde]`, `#[no_mangle]`, `@pytest.fixture`,
///    `@field_validator`), Python dunders, `pub use` re-exports, TS/JS exports, and callbacks
///    (`.map(helper)`), propagating reachability from any newly discovered Phase 2 roots.
#[allow(clippy::too_many_arguments)]
pub fn analyze_dead_code_sccs<G: DeadCodeGraphView>(
    repo_root: &Path,
    graph: &G,
    symbol_table: &SymbolTable,
    interner: &StringInterner,
    file_paths_by_id: &HashMap<u32, String>,
    runtime_covered_symbols: &HashSet<String>,
    registry: &LanguageRegistry,
) -> DeadCodeReport {
    let live_ids = graph.live_symbol_ids();
    if live_ids.is_empty() {
        return DeadCodeReport::default();
    }

    let mut digraph = DiGraph::<SymbolId, ()>::with_capacity(live_ids.len(), live_ids.len() * 2);
    let mut sym_to_pg: HashMap<SymbolId, petgraph::graph::NodeIndex> =
        HashMap::with_capacity(live_ids.len());
    for &sym in &live_ids {
        let ni = digraph.add_node(sym);
        sym_to_pg.insert(sym, ni);
    }

    let mut sym_meta: HashMap<SymbolId, (String, String, SymbolKind, Visibility, String, u32)> =
        HashMap::with_capacity(live_ids.len());
    for &sym in &live_ids {
        if let Some(rec) = symbol_table.get(sym) {
            let name = interner
                .resolve(rec.name)
                .map(|s| s.to_string())
                .unwrap_or_default();
            let qname = interner
                .resolve(rec.qualified_name)
                .map(|s| s.to_string())
                .unwrap_or_else(|| name.clone());
            let rel_path = file_paths_by_id
                .get(&rec.file_id.as_u32())
                .cloned()
                .unwrap_or_default();
            sym_meta.insert(
                sym,
                (
                    name,
                    qname,
                    rec.kind,
                    rec.visibility,
                    rel_path,
                    rec.span.start.line + 1,
                ),
            );
        }
        for (dst, kind) in graph.outgoing_dead_code_edges(sym) {
            if is_reachability_edge(kind) {
                if let (Some(&s_ni), Some(&d_ni)) = (sym_to_pg.get(&sym), sym_to_pg.get(&dst)) {
                    if s_ni != d_ni {
                        digraph.add_edge(s_ni, d_ni, ());
                    }
                }
            }
        }
    }

    let sccs = tarjan_scc(&digraph);
    let total_sccs = sccs.len();

    // BFS reachability from static roots.
    let mut reachable: HashSet<SymbolId> = HashSet::new();
    let mut queue: VecDeque<SymbolId> = VecDeque::new();
    for &sym in &live_ids {
        let is_root = sym_meta
            .get(&sym)
            .is_none_or(|(name, qname, kind, vis, rel, _)| {
                is_phase1_static_root(name, qname, *kind, *vis, rel, runtime_covered_symbols)
            });
        if is_root && reachable.insert(sym) {
            queue.push_back(sym);
        }
    }
    propagate_reachability(graph, &mut reachable, &mut queue);

    // Phase 2: inspect ONLY files containing Phase 1 unreachable candidates.
    let mut candidate_files: HashSet<String> = HashSet::new();
    for &sym in &live_ids {
        if !reachable.contains(&sym) {
            if let Some((_, _, kind, _, rel, _)) = sym_meta.get(&sym) {
                if matches!(kind, SymbolKind::Function | SymbolKind::Method) && !rel.is_empty() {
                    candidate_files.insert(rel.clone());
                }
            }
        }
    }

    let mut ast_cache: HashMap<String, Option<FileAstExemptions>> =
        HashMap::with_capacity(candidate_files.len());
    for rel in candidate_files {
        let abs = repo_root.join(&rel);
        ast_cache.insert(rel, inspect_file_exemptions(&abs, registry));
    }

    // Any symbol globally re-exported or callback-referenced anywhere in inspected files is a root.
    let mut global_exempt_names: HashSet<String> = HashSet::new();
    for ex in ast_cache.values().flatten() {
        for r in &ex.value_ref_names {
            global_exempt_names.insert(r.clone());
        }
    }

    // If any candidate lives in a CSS file, scan all known CSS files in the repo graph for
    // `animation` / `animation-name` references so cross-file @keyframes are preserved while
    // genuinely unreferenced @keyframes remain detectable.
    let has_css_candidate = live_ids.iter().any(|sym| {
        !reachable.contains(sym)
            && sym_meta
                .get(sym)
                .is_some_and(|(_, _, _, _, rel, _)| rel.to_ascii_lowercase().ends_with(".css"))
    });
    if has_css_candidate {
        let mut css_files: HashSet<&str> = HashSet::new();
        for (_, _, _, _, rel, _) in sym_meta.values() {
            if !rel.is_empty() && rel.to_ascii_lowercase().ends_with(".css") {
                css_files.insert(rel.as_str());
            }
        }
        for rel in css_files {
            if let Ok(css_src) = std::fs::read_to_string(repo_root.join(rel)) {
                global_exempt_names.extend(extract_css_animation_refs(&css_src));
            }
        }
    }

    let mut exempted_count = 0usize;
    let mut phase2_roots: VecDeque<SymbolId> = VecDeque::new();
    for &sym in &live_ids {
        if reachable.contains(&sym) {
            continue;
        }
        if let Some((name, _, _, _, rel, _)) = sym_meta.get(&sym) {
            let is_file_exempt = ast_cache
                .get(rel)
                .and_then(|o| o.as_ref())
                .is_some_and(|ex| ex.exempt_names.contains(name));
            let is_global_ref = global_exempt_names.contains(name);
            if is_file_exempt || is_global_ref {
                exempted_count += 1;
                if reachable.insert(sym) {
                    phase2_roots.push_back(sym);
                }
            }
        }
    }
    propagate_reachability(graph, &mut reachable, &mut phase2_roots);

    // Collect remaining unreachable SCCs that have no incoming edges from reachable nodes.
    let mut findings = Vec::new();
    for scc in sccs {
        let syms: Vec<SymbolId> = scc.into_iter().map(|ni| digraph[ni]).collect();
        if syms.iter().all(|s| reachable.contains(s)) {
            continue;
        }
        let mut entries: Vec<(String, String, u32, bool)> = syms
            .iter()
            .filter_map(|s| {
                sym_meta
                    .get(s)
                    .and_then(|(_name, qname, kind, _, rel, line)| {
                        if matches!(kind, SymbolKind::Function | SymbolKind::Method)
                            && !reachable.contains(s)
                        {
                            let parsed = ast_cache
                                .get(rel)
                                .and_then(|o| o.as_ref())
                                .is_some_and(|ex| ex.parsed_cleanly);
                            Some((qname.clone(), rel.clone(), *line, parsed))
                        } else {
                            None
                        }
                    })
            })
            .collect();
        if entries.is_empty() {
            continue;
        }
        entries.sort();
        let reason = if entries.len() > 1 {
            DeadCodeReason::IsolatedSccIsland
        } else {
            DeadCodeReason::UnreachablePrivateSymbol
        };
        let (root_symbol, file_path, line, parsed) = entries[0].clone();
        let names = entries.into_iter().map(|e| e.0).collect();
        findings.push(DeadCodeFinding {
            root_symbol,
            symbols: names,
            file_path,
            line,
            reason,
            confidence: if parsed {
                Confidence::Confirmed
            } else {
                Confidence::Inferred
            },
        });
    }

    findings.sort_by(|a, b| {
        a.file_path
            .cmp(&b.file_path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.root_symbol.cmp(&b.root_symbol))
    });

    DeadCodeReport {
        total_live_symbols: live_ids.len(),
        total_sccs,
        findings,
        exempted_count,
    }
}

fn propagate_reachability<G: DeadCodeGraphView>(
    graph: &G,
    reachable: &mut HashSet<SymbolId>,
    queue: &mut VecDeque<SymbolId>,
) {
    while let Some(sym) = queue.pop_front() {
        for (dst, kind) in graph.outgoing_dead_code_edges(sym) {
            if is_reachability_edge(kind) && reachable.insert(dst) {
                queue.push_back(dst);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tarkik_graph::GraphBuilder;
    use tarkik_semantic::SemanticPipeline;
    use tempfile::tempdir;

    #[test]
    fn test_dead_code_exempts_impl_trait_callbacks_dunders_and_fixtures() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("helpers.rs"),
            r#"
use std::fmt;

struct Item(i32);

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

fn double_it(v: i32) -> i32 {
    v * 2
}

pub fn run_items(vals: Vec<i32>) -> Vec<i32> {
    vals.into_iter().map(double_it).collect()
}

pub fn main() {
    let _ = run_items(vec![1, 2]);
}
"#,
        )
        .unwrap();
        std::fs::write(
            src.join("py_hooks.py"),
            r#"
import pytest

class Guard:
    def __enter__(self):
        return self

@pytest.fixture
def sample_ctx():
    return Guard()
"#,
        )
        .unwrap();

        let reg = Arc::new(LanguageRegistry::new());
        let pipeline = SemanticPipeline::new(Arc::clone(&reg));
        let summary = pipeline.ingest_repository(dir.path()).unwrap();
        let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
        let file_map: HashMap<u32, String> = summary
            .files
            .iter()
            .map(|f| (f.semantic.file_id.as_u32(), f.relative_path.clone()))
            .collect();

        let report = analyze_dead_code_sccs(
            dir.path(),
            &graph,
            pipeline.symbol_table(),
            pipeline.interner(),
            &file_map,
            &HashSet::new(),
            &reg,
        );

        let flagged: Vec<&str> = report
            .findings
            .iter()
            .flat_map(|f| f.symbols.iter().map(String::as_str))
            .collect();
        assert!(
            !flagged.iter().any(|s| s.contains("double_it")),
            "callback passed to .map(double_it) must be exempted: {flagged:?}"
        );
        assert!(
            !flagged.iter().any(|s| s.ends_with("fmt")),
            "impl Trait method must be exempted: {flagged:?}"
        );
        assert!(
            !flagged
                .iter()
                .any(|s| s.contains("__enter__") || s.contains("sample_ctx")),
            "Python dunders and @pytest.fixture must be exempted: {flagged:?}"
        );
    }

    #[test]
    fn test_dead_code_flags_private_unreachable_cycle_and_works_on_soa_csr() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("dead.rs"),
            r#"
fn dead_a(n: i32) -> i32 {
    if n <= 0 { 0 } else { dead_b(n - 1) }
}

fn dead_b(n: i32) -> i32 {
    if n <= 0 { 0 } else { dead_a(n - 1) }
}

pub fn main() {
    println!("ok");
}
"#,
        )
        .unwrap();

        let reg = Arc::new(LanguageRegistry::new());
        let pipeline = SemanticPipeline::new(Arc::clone(&reg));
        let summary = pipeline.ingest_repository(dir.path()).unwrap();
        let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
        let csr = graph.build_soa_csr();
        let file_map: HashMap<u32, String> = summary
            .files
            .iter()
            .map(|f| (f.semantic.file_id.as_u32(), f.relative_path.clone()))
            .collect();

        let r_graph = analyze_dead_code_sccs(
            dir.path(),
            &graph,
            pipeline.symbol_table(),
            pipeline.interner(),
            &file_map,
            &HashSet::new(),
            &reg,
        );
        let r_csr = analyze_dead_code_sccs(
            dir.path(),
            &csr,
            pipeline.symbol_table(),
            pipeline.interner(),
            &file_map,
            &HashSet::new(),
            &reg,
        );

        assert_eq!(
            r_graph.findings, r_csr.findings,
            "TarkikGraph and SoaCsrGraph must emit identical dead-code SCC findings"
        );
        let islands: Vec<&DeadCodeFinding> = r_csr
            .findings
            .iter()
            .filter(|f| f.symbols.iter().any(|s| s.contains("dead_a")))
            .collect();
        assert_eq!(
            islands.len(),
            1,
            "mutually recursive dead_a/dead_b must collapse into one IsolatedSccIsland: {:?}",
            r_csr.findings
        );
        assert_eq!(islands[0].reason, DeadCodeReason::IsolatedSccIsland);
        assert_eq!(islands[0].confidence, Confidence::Confirmed);
        assert!(islands[0].symbols.iter().any(|s| s.contains("dead_b")));
    }

    #[test]
    fn test_css_animation_refs_trace_referenced_and_detect_unused() {
        let css = r#"
            /* animation: commentedOut 1s linear; */
            .hero { animation: fadeIn 0.3s ease-in forwards; }
            .modal { animation-name: slideIn, bounceUp; }
            .multi { animation: 200ms cubic-bezier(0.2, 0, 0, 1) infinite alternate pulse, var(--d) spin; }
            .off { animation: none; }
            @keyframes fadeIn { from { opacity: 0; } to { opacity: 1; } }
            @keyframes unusedAnim { from { opacity: 1; } to { opacity: 0; } }
        "#;
        let refs = extract_css_animation_refs(css);
        assert!(refs.contains("fadeIn"));
        assert!(refs.contains("slideIn"));
        assert!(refs.contains("bounceUp"));
        assert!(refs.contains("pulse"));
        assert!(refs.contains("spin"));
        assert!(!refs.contains("commentedOut"));
        assert!(!refs.contains("unusedAnim"));
        assert!(!refs.contains("none"));
        assert!(!refs.contains("infinite"));
        assert!(!refs.contains("alternate"));
        assert!(!refs.contains("forwards"));
        assert!(!refs.contains("ease-in"));

        // End-to-end dead-code SCC check: HTML stays live-rooted, CSS uses reference tracing.
        let covered = HashSet::new();
        assert!(is_phase1_static_root(
            "div",
            "div",
            SymbolKind::Function,
            Visibility::Public,
            "index.html",
            &covered,
        ));
        assert!(!is_phase1_static_root(
            "unusedAnim",
            "unusedAnim",
            SymbolKind::Function,
            Visibility::Public,
            "styles/animations.css",
            &covered,
        ));
    }

    #[test]
    fn test_css_dead_code_cross_file_keyframes_integration() {
        let dir = tempdir().unwrap();
        let styles = dir.path().join("styles");
        std::fs::create_dir_all(&styles).unwrap();
        std::fs::write(
            styles.join("animations.css"),
            r#"
@keyframes fadeIn { from { opacity: 0; } to { opacity: 1; } }
@keyframes slideIn { from { transform: translateX(-8px); } to { transform: translateX(0); } }
@keyframes unusedSpin { from { transform: rotate(0deg); } to { transform: rotate(360deg); } }
"#,
        )
        .unwrap();
        std::fs::write(
            styles.join("components.css"),
            r#"
.hero { animation: fadeIn 0.3s ease-in forwards; }
.drawer { animation-name: slideIn; }
"#,
        )
        .unwrap();

        let reg = Arc::new(LanguageRegistry::new());
        let pipeline = SemanticPipeline::new(Arc::clone(&reg));
        let summary = pipeline.ingest_repository(dir.path()).unwrap();
        let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
        let file_map: HashMap<u32, String> = summary
            .files
            .iter()
            .map(|f| (f.semantic.file_id.as_u32(), f.relative_path.clone()))
            .collect();

        let report = analyze_dead_code_sccs(
            dir.path(),
            &graph,
            pipeline.symbol_table(),
            pipeline.interner(),
            &file_map,
            &HashSet::new(),
            &reg,
        );

        let flagged: Vec<String> = report
            .findings
            .iter()
            .flat_map(|f| f.symbols.iter().cloned())
            .collect();

        assert!(
            !flagged.iter().any(|s| s.contains("fadeIn")),
            "Cross-file referenced @keyframes fadeIn must NOT be flagged: {flagged:?}"
        );
        assert!(
            !flagged.iter().any(|s| s.contains("slideIn")),
            "Cross-file referenced @keyframes slideIn must NOT be flagged: {flagged:?}"
        );
        assert!(
            flagged.iter().any(|s| s.contains("unusedSpin")),
            "Genuinely unreferenced @keyframes unusedSpin MUST be flagged: {flagged:?}"
        );
    }
}
