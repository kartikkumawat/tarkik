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
use tarkik_semantic::{JsPathAliasConfig, SymbolTable};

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
    /// Confidence (`Confirmed` after lazy AST root verification, `Inferred` if AST unavailable,
    /// internal export, or unresolved same-name references exist).
    pub confidence: Confidence,
    /// Deterministic evidence explaining why this finding was reported.
    #[serde(default)]
    pub why: Vec<String>,
    /// Number of inspected files containing unresolved import/top-level references to this symbol's name.
    #[serde(default)]
    pub unresolved_reference_count: usize,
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
    /// Number of findings classified as `Confirmed`.
    #[serde(default)]
    pub confirmed_count: usize,
    /// Number of findings classified as `Inferred`.
    #[serde(default)]
    pub inferred_count: usize,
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

fn normalize_rel_path(rel_path: &str) -> String {
    let normalized = rel_path.replace('\\', "/");
    let mut s = normalized.as_str();
    while let Some(rest) = s.strip_prefix("./").or_else(|| s.strip_prefix('/')) {
        s = rest;
    }
    s.to_ascii_lowercase()
}

fn is_test_path(rel_path: &str) -> bool {
    let lower = normalize_rel_path(rel_path);
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.starts_with("__tests__/")
        || lower.contains("/__tests__/")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.py")
        || lower.starts_with("test_")
        || lower.contains("/test_")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".spec.tsx")
        || lower.ends_with(".test.js")
        || lower.ends_with(".spec.js")
        || lower.ends_with(".test.jsx")
        || lower.ends_with(".spec.jsx")
        || lower.ends_with(".test.mjs")
        || lower.ends_with(".spec.mjs")
        || lower.ends_with(".test.cjs")
        || lower.ends_with(".spec.cjs")
}

fn is_rust_or_python_entry_path(rel_path: &str) -> bool {
    let lower = normalize_rel_path(rel_path);
    lower.ends_with("/main.rs")
        || lower == "main.rs"
        || lower.ends_with("/lib.rs")
        || lower == "lib.rs"
        || lower.ends_with("/mod.rs")
        || lower.contains("src/bin/")
        || lower.ends_with("__main__.py")
        || lower.ends_with("__init__.py")
}

fn is_conservative_js_root_entry(rel_path: &str) -> bool {
    let lower = normalize_rel_path(rel_path);
    matches!(
        lower.as_str(),
        "index.js"
            | "index.jsx"
            | "index.ts"
            | "index.tsx"
            | "index.mjs"
            | "index.cjs"
            | "main.js"
            | "main.jsx"
            | "main.ts"
            | "main.tsx"
            | "main.mjs"
            | "main.cjs"
            | "src/index.js"
            | "src/index.jsx"
            | "src/index.ts"
            | "src/index.tsx"
            | "src/index.mjs"
            | "src/index.cjs"
            | "src/main.js"
            | "src/main.jsx"
            | "src/main.ts"
            | "src/main.tsx"
            | "src/main.mjs"
            | "src/main.cjs"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ProjectKind {
    Library,
    Application,
    #[default]
    Unknown,
}

#[derive(Debug, Default)]
struct ProjectContext {
    kind: ProjectKind,
    /// True when root `package.json` declares `"next"` in `dependencies`/`devDependencies`.
    has_next_js: bool,
    /// True when root `package.json` declares `"vite"` in `dependencies`/`devDependencies`.
    has_vite: bool,
    /// Normalized repo-relative paths declared in `package.json` (`main`, `module`, `exports`).
    package_entry_paths: HashSet<String>,
    /// Normalized repo-relative paths declared by HTML `<script type="module" src="...">`,
    /// `vite.config.*`, or `.tarkik/dead_code.toml`.
    app_entry_paths: HashSet<String>,
    /// User-defined symbol names exempted via `.tarkik/dead_code.toml`.
    ignore_symbols: HashSet<String>,
    /// User-defined normalized path prefixes exempted via `.tarkik/dead_code.toml`.
    ignore_paths: Vec<String>,
}

/// Optional repository-local dead-code configuration read from `.tarkik/dead_code.toml`.
#[derive(Debug, Default, Deserialize)]
struct DeadCodeConfigFile {
    #[serde(default)]
    entrypoints: Vec<String>,
    #[serde(default)]
    ignore_symbols: Vec<String>,
    #[serde(default)]
    ignore_paths: Vec<String>,
}

fn load_dead_code_config(repo_root: &Path) -> DeadCodeConfigFile {
    let cfg_path = repo_root.join(".tarkik/dead_code.toml");
    let Ok(raw) = std::fs::read_to_string(cfg_path) else {
        return DeadCodeConfigFile::default();
    };
    toml::from_str::<DeadCodeConfigFile>(&raw).unwrap_or_default()
}

/// Extracts static string entry paths from `vite.config.*` (`input:` / `entry:` fields)
/// without invoking Node.js or evaluating JavaScript. Only paths inside `repo_root` are kept.
fn extract_vite_config_entries(repo_root: &Path, config_src: &str) -> Vec<String> {
    let mut found = Vec::new();
    let stripped = strip_js_comments_simple(config_src);
    // Match `input: '...'`, `input: "..."`, `entry: '...'`, `entry: "..."`,
    // `input: { main: '...', admin: '...' }`, and `path.resolve(__dirname, '...')`.
    let re = regex::Regex::new(
        r#"(?s)\b(?:input|entry)\s*:\s*(?:\{([^}]*)\}|(?:path\.resolve\([^,]+,\s*)?['"]([^'"]+)['"])"#,
    )
    .expect("valid vite entry regex");
    let val_re = regex::Regex::new(r#"['"]([^'"]+\.(?:html|js|jsx|ts|tsx|mjs|mts|cjs|cts))['"]"#)
        .expect("valid vite value regex");
    for caps in re.captures_iter(&stripped) {
        if let Some(obj_body) = caps.get(1) {
            for vc in val_re.captures_iter(obj_body.as_str()) {
                if let Some(cand) = validate_vite_entry_path(repo_root, &vc[1]) {
                    found.push(cand);
                }
            }
        } else if let Some(single) = caps.get(2) {
            if let Some(cand) = validate_vite_entry_path(repo_root, single.as_str()) {
                found.push(cand);
            }
        }
    }
    found
}

fn validate_vite_entry_path(repo_root: &Path, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.contains("..")
    {
        return None;
    }
    let norm = normalize_rel_path(trimmed);
    if norm.is_empty() {
        return None;
    }
    let full = repo_root.join(&norm);
    full.is_file().then_some(norm)
}

fn strip_js_comments_simple(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn is_nextjs_entry_path(rel_path: &str) -> bool {
    let norm = normalize_rel_path(rel_path);
    let stripped = norm.strip_prefix("src/").unwrap_or(&norm);
    if matches!(
        stripped,
        "middleware.ts"
            | "middleware.tsx"
            | "middleware.js"
            | "middleware.jsx"
            | "middleware.mts"
            | "middleware.mjs"
    ) {
        return true;
    }
    if stripped.starts_with("pages/") {
        return matches!(
            Path::new(stripped).extension().and_then(|e| e.to_str()),
            Some("ts" | "tsx" | "js" | "jsx" | "mts" | "mjs" | "cts" | "cjs")
        );
    }
    if stripped.starts_with("app/") {
        let stem = Path::new(stripped)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let ext_ok = matches!(
            Path::new(stripped).extension().and_then(|e| e.to_str()),
            Some("ts" | "tsx" | "js" | "jsx" | "mts" | "mjs" | "cts" | "cjs")
        );
        return ext_ok
            && matches!(
                stem,
                "page"
                    | "layout"
                    | "loading"
                    | "error"
                    | "global-error"
                    | "not-found"
                    | "route"
                    | "template"
                    | "default"
            );
    }
    false
}

impl ProjectContext {
    fn is_library_entry(&self, rel_path: &str) -> bool {
        self.kind == ProjectKind::Library
            && self
                .package_entry_paths
                .contains(&normalize_rel_path(rel_path))
    }

    fn is_app_entry(&self, rel_path: &str) -> bool {
        let norm = normalize_rel_path(rel_path);
        if self.has_next_js && is_nextjs_entry_path(&norm) {
            return true;
        }
        if !self.app_entry_paths.is_empty() {
            return self.app_entry_paths.contains(&norm);
        }
        self.kind != ProjectKind::Library && is_conservative_js_root_entry(&norm)
    }
}

fn collect_package_export_targets(val: &serde_json::Value, out: &mut Vec<String>) {
    match val {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_package_export_targets(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for v in map.values() {
                collect_package_export_targets(v, out);
            }
        }
        _ => {}
    }
}

fn map_package_entry_to_source(repo_root: &Path, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('*') || trimmed.starts_with("http") {
        return None;
    }
    let norm = normalize_rel_path(trimmed);
    if repo_root.join(&norm).is_file() {
        return Some(norm);
    }
    // If `main`/`exports` points at built output (`dist/...` or `build/...`), map to `src/...`
    // only when a matching source file actually exists in the repository.
    let tail = norm
        .strip_prefix("dist/")
        .or_else(|| norm.strip_prefix("build/"))?;
    let stem = tail
        .strip_suffix(".d.ts")
        .or_else(|| tail.strip_suffix(".d.mts"))
        .or_else(|| tail.strip_suffix(".d.cts"))
        .or_else(|| {
            Path::new(tail)
                .extension()
                .and_then(|e| e.to_str())
                .and_then(|ext| tail.strip_suffix(&format!(".{ext}")))
        })
        .unwrap_or(tail);
    for ext in ["ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs"] {
        let candidate = format!("src/{stem}.{ext}");
        if repo_root.join(&candidate).is_file() {
            return Some(candidate);
        }
    }
    None
}

fn extract_html_module_script_srcs(html: &str) -> Vec<String> {
    let mut srcs = Vec::new();
    let lower = html.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(pos) = lower[offset..].find("<script") {
        let start = offset + pos;
        let Some(end_rel) = lower[start..].find('>') else {
            break;
        };
        let tag_raw = &html[start..start + end_rel + 1];
        let tag_lower = &lower[start..start + end_rel + 1];
        offset = start + end_rel + 1;

        let is_module = tag_lower.contains("type=\"module\"")
            || tag_lower.contains("type='module'")
            || tag_lower.contains("type=module");
        if !is_module {
            continue;
        }
        if let Some(src_val) = extract_html_attr(tag_raw, tag_lower, "src") {
            let trimmed = src_val.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("http://")
                && !trimmed.starts_with("https://")
                && !trimmed.starts_with("//")
            {
                srcs.push(normalize_rel_path(trimmed));
            }
        }
    }
    srcs
}

fn extract_html_attr(raw: &str, lower: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let pos = lower.find(&needle)?;
    let after = raw[pos + needle.len()..].trim_start();
    if let Some(rest) = after.strip_prefix('"') {
        let end = rest.find('"')?;
        Some(rest[..end].to_string())
    } else if let Some(rest) = after.strip_prefix('\'') {
        let end = rest.find('\'')?;
        Some(rest[..end].to_string())
    } else {
        let end = after
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(after.len());
        Some(after[..end].to_string())
    }
}

fn detect_project_context(repo_root: &Path) -> ProjectContext {
    let mut ctx = ProjectContext::default();

    // 1. Discover HTML/Vite `<script type="module" src="...">` entrypoints.
    for html_rel in ["index.html", "public/index.html"] {
        if let Ok(html) = std::fs::read_to_string(repo_root.join(html_rel)) {
            for src in extract_html_module_script_srcs(&html) {
                if repo_root.join(&src).is_file() {
                    ctx.app_entry_paths.insert(src);
                }
            }
        }
    }

    // 2. Inspect root `package.json` for `private`, `main`, `module`, `exports`.
    let pkg_private = if let Ok(pkg_str) = std::fs::read_to_string(repo_root.join("package.json")) {
        if let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&pkg_str) {
            let mut raw_entries = Vec::new();
            for key in ["main", "module", "exports"] {
                if let Some(v) = pkg.get(key) {
                    collect_package_export_targets(v, &mut raw_entries);
                }
            }
            for raw in raw_entries {
                if let Some(mapped) = map_package_entry_to_source(repo_root, &raw) {
                    ctx.package_entry_paths.insert(mapped);
                } else {
                    let norm = normalize_rel_path(&raw);
                    if !norm.is_empty() && !norm.contains('*') && !norm.starts_with("http") {
                        ctx.package_entry_paths.insert(norm);
                    }
                }
            }
            ctx.has_next_js = ["dependencies", "devDependencies"].iter().any(|section| {
                pkg.get(*section)
                    .and_then(|v| v.as_object())
                    .is_some_and(|deps| deps.contains_key("next"))
            });
            ctx.has_vite = ["dependencies", "devDependencies"].iter().any(|section| {
                pkg.get(*section)
                    .and_then(|v| v.as_object())
                    .is_some_and(|deps| deps.contains_key("vite"))
            });
            pkg.get("private").and_then(|v| v.as_bool())
        } else {
            None
        }
    } else {
        None
    };

    // 3. Lightweight Vite / Rolldown entry discovery (gated on `"vite"` in package.json).
    if ctx.has_vite {
        for cfg_name in [
            "vite.config.ts",
            "vite.config.js",
            "vite.config.mts",
            "vite.config.mjs",
            "vite.config.cts",
            "vite.config.cjs",
        ] {
            let cfg_path = repo_root.join(cfg_name);
            let Ok(src) = std::fs::read_to_string(&cfg_path) else {
                continue;
            };
            for entry in extract_vite_config_entries(repo_root, &src) {
                if entry.ends_with(".html") || entry.ends_with(".htm") {
                    if let Ok(html) = std::fs::read_to_string(repo_root.join(&entry)) {
                        for script_src in extract_html_module_script_srcs(&html) {
                            if repo_root.join(&script_src).is_file() {
                                ctx.app_entry_paths.insert(script_src);
                            }
                        }
                    }
                } else {
                    ctx.app_entry_paths.insert(entry);
                }
            }
        }
    }

    // 4. Optional user-defined `.tarkik/dead_code.toml` entrypoints and ignore rules.
    let user_cfg = load_dead_code_config(repo_root);
    for entry in user_cfg.entrypoints {
        let norm = normalize_rel_path(&entry);
        if !norm.is_empty() && !norm.contains("..") && repo_root.join(&norm).is_file() {
            ctx.app_entry_paths.insert(norm);
        }
    }
    for sym in user_cfg.ignore_symbols {
        let trimmed = sym.trim();
        if !trimmed.is_empty() {
            ctx.ignore_symbols.insert(trimmed.to_string());
        }
    }
    for p in user_cfg.ignore_paths {
        let norm = normalize_rel_path(&p);
        if !norm.is_empty() {
            ctx.ignore_paths.push(norm);
        }
    }

    ctx.kind = if pkg_private != Some(true) && !ctx.package_entry_paths.is_empty() {
        ProjectKind::Library
    } else if !ctx.app_entry_paths.is_empty() || pkg_private == Some(true) {
        ProjectKind::Application
    } else if !ctx.package_entry_paths.is_empty() {
        ProjectKind::Library
    } else {
        ProjectKind::Unknown
    };

    if ctx.has_next_js && !matches!(ctx.kind, ProjectKind::Library) {
        ctx.kind = ProjectKind::Application;
    }

    ctx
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
    if is_likely_framework_name(name)
        || is_test_path(rel_path)
        || is_rust_or_python_entry_path(rel_path)
    {
        return true;
    }
    // Public functions at Rust/Python crate/package API boundaries may have external callers.
    // JS/TS/TSX package exports are handled strictly via ProjectContext in Phase 2 so
    // unused internal exports in apps and non-entry barrel files stay detectable.
    if vis == Visibility::Public {
        let lower = normalize_rel_path(rel_path);
        if lower.ends_with("lib.rs") || lower.ends_with("mod.rs") || lower.ends_with("__init__.py")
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

/// Three-tier scope-qualified exemption sets for Phase 2 dead-code confirmation.
#[derive(Default)]
struct DeadCodeExemptions {
    /// Tier 1: Exact resolved target symbol IDs.
    resolved_ids: HashSet<SymbolId>,
    /// Tier 2: Module-scoped `(normalized_path, symbol_name)` exemptions for same-file
    /// declarations/callbacks, `JsPathAliasConfig`-resolved imports/re-exports,
    /// package entrypoints, and app entrypoint references.
    module_scoped: HashSet<(String, String)>,
    /// Tier 3a: CSS `@keyframes` animation names (applied strictly to `.css` symbols).
    css_keyframe_names: HashSet<String>,
    /// Tier 3b: Bare-name global fallback strictly for genuinely unresolvable dynamic cases
    /// (Rust `pub use` / glob re-exports, Python `__all__`).
    global_fallback_names: HashSet<String>,
}

impl DeadCodeExemptions {
    fn add_module_scoped(
        &mut self,
        norm_path: String,
        name: String,
        symbols_by_module_and_name: &HashMap<(String, String), Vec<SymbolId>>,
    ) {
        let key = (norm_path, name);
        if let Some(ids) = symbols_by_module_and_name.get(&key) {
            self.resolved_ids.extend(ids.iter().copied());
        }
        self.module_scoped.insert(key);
    }

    fn is_exempt(&self, sym: SymbolId, norm_rel: &str, name: &str) -> bool {
        if self.resolved_ids.contains(&sym) {
            return true;
        }
        if self
            .module_scoped
            .contains(&(norm_rel.to_string(), name.to_string()))
        {
            return true;
        }
        if norm_rel.ends_with(".css") && self.css_keyframe_names.contains(name) {
            return true;
        }
        self.global_fallback_names.contains(name)
    }
}

/// AST inspection summary for one candidate or entrypoint file during Phase 2 confirmation.
#[derive(Default)]
struct FileAstExemptions {
    parsed_cleanly: bool,
    /// Names declared inside `impl Trait for Type`, or carrying `#[test]`/`#[no_mangle]`/`#[serde]`
    /// / `@pytest.fixture` / `@field_validator`, or inside `mod tests`.
    exempt_names: HashSet<String>,
    /// Function/method names declared directly in this file (used to scope local callback refs).
    declared_names: HashSet<String>,
    /// Identifier tokens referenced as value expressions (callbacks `.map(fn)`, JSX `<Comp />`, etc.),
    /// excluding JS/TS export specifiers. Scoped during Phase 2 via `import_bindings` and
    /// same-file declarations rather than globally exempting bare names across the repo.
    value_ref_names: HashSet<String>,
    /// Rust `pub use ...` identifiers (including glob re-exports). Treated as global fallback exemptions.
    rust_pub_use_names: HashSet<String>,
    /// Python `__all__ = ["foo", "bar"]` dynamic export names. Treated as global fallback exemptions.
    python_all_names: HashSet<String>,
    /// JS/TS/TSX names exported directly from this file (`export function`, `export const`, etc.).
    exported_names: HashSet<String>,
    /// JS/TS/TSX named re-exports `(source_specifier, local_name)` from `export { a } from './x'`.
    reexport_specs: Vec<(String, String)>,
    /// JS/TS/TSX wildcard re-export sources from `export * from './x'`.
    reexport_all_sources: Vec<String>,
    /// Static string literal sources from `import('./x')` / `React.lazy(() => import('./x'))`.
    dynamic_import_sources: Vec<String>,
    /// JS/TS/TSX import bindings mapping local name -> `(source_specifier, imported_name)`.
    import_bindings: HashMap<String, (String, String)>,
    /// JS/TS/TSX identifiers referenced at module top level (e.g. `render(<App />)`),
    /// NOT inside function/class/arrow bodies.
    top_level_ref_names: HashSet<String>,
}

fn is_callback_or_value_context(node: tree_sitter::Node) -> bool {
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
    // Treat React component JSX tags (`<Browser />`, `<UI.Panel>`) as value references while
    // skipping lowercase intrinsic HTML elements (`<div>`, `<span>`).
    if matches!(pk, "jsx_opening_element" | "jsx_self_closing_element")
        && parent.child_by_field_name("name").map(|n| n.id()) == Some(node.id())
    {
        return true;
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
            _ => {}
        }
        node = p;
    }
    false
}

fn strip_js_string_quotes(s: &str) -> &str {
    s.trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim_matches('`')
}

fn collect_js_export_statement(node: tree_sitter::Node, bytes: &[u8], out: &mut FileAstExemptions) {
    let source_spec = node
        .child_by_field_name("source")
        .and_then(|n| n.utf8_text(bytes).ok())
        .map(|s| strip_js_string_quotes(s).to_string());

    if let Some(decl) = node.child_by_field_name("declaration") {
        match decl.kind() {
            "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration" => {
                if let Some(name) = decl
                    .child_by_field_name("name")
                    .and_then(|n| n.utf8_text(bytes).ok())
                {
                    out.exported_names.insert(name.to_string());
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                let mut c = decl.walk();
                for ch in decl.children(&mut c) {
                    if ch.kind() == "variable_declarator" {
                        if let Some(name_node) = ch.child_by_field_name("name") {
                            if name_node.kind() == "identifier" {
                                if let Ok(name) = name_node.utf8_text(bytes) {
                                    out.exported_names.insert(name.to_string());
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        return;
    }

    let mut has_clause = false;
    let mut is_default = false;
    let mut cursor = node.walk();
    for ch in node.children(&mut cursor) {
        if ch.kind() == "default" {
            is_default = true;
        } else if ch.kind() == "export_clause" {
            has_clause = true;
            let mut cc = ch.walk();
            for spec in ch.children(&mut cc) {
                if spec.kind() == "export_specifier" {
                    let name_opt = spec
                        .child_by_field_name("name")
                        .and_then(|n| n.utf8_text(bytes).ok());
                    if let Some(name) = name_opt {
                        if let Some(ref src) = source_spec {
                            out.reexport_specs.push((src.clone(), name.to_string()));
                        } else {
                            out.exported_names.insert(name.to_string());
                        }
                    }
                }
            }
        }
    }

    if is_default && source_spec.is_none() {
        // Handle bare `export default Identifier;`
        if let Some(val) = node.child_by_field_name("value") {
            if val.kind() == "identifier" {
                if let Ok(name) = val.utf8_text(bytes) {
                    out.exported_names.insert(name.to_string());
                }
            }
        }
    }

    if !has_clause {
        if let Some(src) = source_spec {
            // `export * from './mod'`
            out.reexport_all_sources.push(src);
        }
    }
}

fn collect_js_import_statement(node: tree_sitter::Node, bytes: &[u8], out: &mut FileAstExemptions) {
    let Some(source_spec) = node
        .child_by_field_name("source")
        .and_then(|n| n.utf8_text(bytes).ok())
        .map(|s| strip_js_string_quotes(s).to_string())
    else {
        return;
    };
    let mut cursor = node.walk();
    for ch in node.children(&mut cursor) {
        if ch.kind() == "import_clause" {
            let mut cc = ch.walk();
            for part in ch.children(&mut cc) {
                match part.kind() {
                    "identifier" => {
                        if let Ok(local) = part.utf8_text(bytes) {
                            out.import_bindings.insert(
                                local.to_string(),
                                (source_spec.clone(), local.to_string()),
                            );
                        }
                    }
                    "namespace_import" => {
                        let mut nc = part.walk();
                        for sub in part.children(&mut nc) {
                            if sub.kind() == "identifier" {
                                if let Ok(local) = sub.utf8_text(bytes) {
                                    out.import_bindings.insert(
                                        local.to_string(),
                                        (source_spec.clone(), "*".to_string()),
                                    );
                                }
                            }
                        }
                    }
                    "named_imports" => {
                        let mut nc = part.walk();
                        for spec in part.children(&mut nc) {
                            if spec.kind() == "import_specifier" {
                                let imported = spec
                                    .child_by_field_name("name")
                                    .and_then(|n| n.utf8_text(bytes).ok());
                                let alias = spec
                                    .child_by_field_name("alias")
                                    .and_then(|n| n.utf8_text(bytes).ok());
                                if let Some(imp) = imported {
                                    let local = alias.unwrap_or(imp);
                                    out.import_bindings.insert(
                                        local.to_string(),
                                        (source_spec.clone(), imp.to_string()),
                                    );
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn collect_top_level_js_refs(root: tree_sitter::Node, bytes: &[u8], out: &mut HashSet<String>) {
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            // Do not treat declarations/imports/exports themselves as top-level runtime calls.
            "import_statement"
            | "export_statement"
            | "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "type_alias_declaration"
            | "enum_declaration" => continue,
            "lexical_declaration" | "variable_declaration" => {
                // Only inspect initializer expressions (e.g. `const root = createRoot(...).render(<App />)`),
                // never the body of arrow/function expressions (`const unused = () => { foo() }`).
                let mut vc = child.walk();
                for decl in child.children(&mut vc) {
                    if decl.kind() == "variable_declarator" {
                        if let Some(val) = decl.child_by_field_name("value") {
                            collect_js_expr_refs(val, bytes, out);
                        }
                    }
                }
            }
            _ => collect_js_expr_refs(child, bytes, out),
        }
    }
}

fn collect_js_expr_refs(root: tree_sitter::Node, bytes: &[u8], out: &mut HashSet<String>) {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        match n.kind() {
            // Do not descend into nested function bodies defined at top level.
            "arrow_function"
            | "function_expression"
            | "function"
            | "generator_function"
            | "function_declaration"
            | "class"
            | "class_declaration" => continue,
            "jsx_opening_element" | "jsx_self_closing_element" => {
                if let Some(name_node) = n.child_by_field_name("name") {
                    if name_node.kind() == "identifier" {
                        if let Ok(txt) = name_node.utf8_text(bytes) {
                            out.insert(txt.to_string());
                        }
                    }
                }
            }
            "identifier" => {
                if let Ok(txt) = n.utf8_text(bytes) {
                    out.insert(txt.to_string());
                }
            }
            _ => {}
        }
        let mut c = n.walk();
        for ch in n.children(&mut c) {
            stack.push(ch);
        }
    }
}

fn inspect_file_exemptions(
    abs_path: &Path,
    registry: &LanguageRegistry,
) -> Option<FileAstExemptions> {
    let bytes = std::fs::read(abs_path).ok()?;
    let src = std::str::from_utf8(&bytes).ok()?;
    let lang = SupportedLanguage::from_path(abs_path)?;
    let is_js_family = matches!(
        lang,
        SupportedLanguage::TypeScript | SupportedLanguage::Tsx | SupportedLanguage::JavaScript
    );
    let Some(adapter) = registry.get_for_path(abs_path) else {
        if !is_js_family {
            return None;
        }
        // Without a loaded grammar, record exported names for ProjectContext gating
        // rather than blanket-exempting them.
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
                .or_else(|| trimmed.strip_prefix("export const "))
                .or_else(|| trimmed.strip_prefix("export let "))
                .or_else(|| trimmed.strip_prefix("export class "))
            {
                if let Some(name) = rest.split(['(', '<', ' ', '=', ':']).next() {
                    if !name.is_empty() {
                        out.exported_names.insert(name.to_string());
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

    if is_js_family {
        collect_top_level_js_refs(tree.root_node(), &bytes, &mut out.top_level_ref_names);
    }

    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "export_statement" if is_js_family => {
                collect_js_export_statement(node, &bytes, &mut out);
            }
            "import_statement" if is_js_family => {
                collect_js_import_statement(node, &bytes, &mut out);
            }
            "call_expression" if is_js_family => {
                collect_js_dynamic_import(node, &bytes, &mut out);
            }
            "function_item"
            | "function_definition"
            | "function_declaration"
            | "method_definition"
            | "method_declaration" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    if let Ok(name) = name_node.utf8_text(&bytes) {
                        out.declared_names.insert(name.to_string());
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
                            | SupportedLanguage::JavaScript
                            | SupportedLanguage::Css
                            | SupportedLanguage::Html => false,
                        };
                        if exempt {
                            out.exempt_names.insert(name.to_string());
                        }
                    }
                }
            }
            "assignment" if lang == SupportedLanguage::Python => {
                collect_python_all_exports(node, &bytes, &mut out.python_all_names);
            }
            "use_declaration" => {
                let txt = &src[node.byte_range()];
                if txt.trim_start().starts_with("pub ") {
                    let mut c = node.walk();
                    for child in node.children(&mut c) {
                        collect_identifiers_recursive(child, &bytes, &mut out.rust_pub_use_names);
                    }
                }
            }
            "identifier" | "property_identifier" if is_callback_or_value_context(node) => {
                if let Ok(ident) = node.utf8_text(&bytes) {
                    let is_jsx_tag = node.parent().is_some_and(|p| {
                        matches!(p.kind(), "jsx_opening_element" | "jsx_self_closing_element")
                    });
                    if !is_jsx_tag || ident.chars().next().is_some_and(char::is_uppercase) {
                        out.value_ref_names.insert(ident.to_string());
                    }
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

fn collect_js_dynamic_import(node: tree_sitter::Node, bytes: &[u8], out: &mut FileAstExemptions) {
    let Some(func) = node.child_by_field_name("function") else {
        return;
    };
    if func.kind() != "import" {
        return;
    }
    let Some(args) = node.child_by_field_name("arguments") else {
        return;
    };
    let Some(first) = args.named_child(0) else {
        return;
    };
    if first.kind() == "string" {
        if let Ok(raw) = first.utf8_text(bytes) {
            let spec = strip_js_string_quotes(raw);
            if !spec.is_empty() {
                out.dynamic_import_sources.push(spec.to_string());
            }
        }
    }
}

fn collect_python_all_exports(node: tree_sitter::Node, bytes: &[u8], out: &mut HashSet<String>) {
    let Some(left) = node.child_by_field_name("left") else {
        return;
    };
    if left.kind() != "identifier" || left.utf8_text(bytes).ok() != Some("__all__") {
        return;
    }
    let Some(right) = node.child_by_field_name("right") else {
        return;
    };
    if !matches!(right.kind(), "list" | "tuple") {
        return;
    }
    let mut cursor = right.walk();
    for ch in right.children(&mut cursor) {
        if ch.kind() == "string" {
            if let Ok(raw) = ch.utf8_text(bytes) {
                let name = raw
                    .trim()
                    .trim_start_matches(['r', 'R', 'u', 'U'])
                    .trim_matches('"')
                    .trim_matches('\'');
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    out.insert(name.to_string());
                }
            }
        }
    }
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
    let mut live_ids = graph.live_symbol_ids();
    if live_ids.is_empty() {
        return DeadCodeReport::default();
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
    }

    // Sort deterministically by source location and qualified name so SCC construction
    // and Phase 2 root traversal do not depend on parallel SymbolId insertion order.
    live_ids.sort_by(|a, b| {
        let ma = sym_meta.get(a);
        let mb = sym_meta.get(b);
        match (ma, mb) {
            (Some(a_meta), Some(b_meta)) => a_meta
                .4
                .cmp(&b_meta.4)
                .then_with(|| a_meta.5.cmp(&b_meta.5))
                .then_with(|| a_meta.1.cmp(&b_meta.1))
                .then_with(|| a.as_u64().cmp(&b.as_u64())),
            _ => a.as_u64().cmp(&b.as_u64()),
        }
    });

    let mut digraph = DiGraph::<SymbolId, ()>::with_capacity(live_ids.len(), live_ids.len() * 2);
    let mut sym_to_pg: HashMap<SymbolId, petgraph::graph::NodeIndex> =
        HashMap::with_capacity(live_ids.len());
    for &sym in &live_ids {
        let ni = digraph.add_node(sym);
        sym_to_pg.insert(sym, ni);
    }

    for &sym in &live_ids {
        let mut edges = graph.outgoing_dead_code_edges(sym);
        edges.sort_by_key(|(dst, _)| dst.as_u64());
        for (dst, kind) in edges {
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

    let project_ctx = detect_project_context(repo_root);
    let js_paths = JsPathAliasConfig::load(repo_root);
    let mut known_norm_paths: HashMap<String, String> = HashMap::new();
    for rel in file_paths_by_id.values() {
        if !rel.is_empty() {
            known_norm_paths.insert(normalize_rel_path(rel), rel.clone());
        }
    }

    let mut symbols_by_module_and_name: HashMap<(String, String), Vec<SymbolId>> = HashMap::new();
    for &sym in &live_ids {
        if let Some((name, _, kind, _, rel, _)) = sym_meta.get(&sym) {
            if matches!(kind, SymbolKind::Function | SymbolKind::Method) && !rel.is_empty() {
                symbols_by_module_and_name
                    .entry((normalize_rel_path(rel), name.clone()))
                    .or_default()
                    .push(sym);
            }
        }
    }

    // Phase 2: inspect files containing Phase 1 unreachable candidates plus declared
    // library/application entrypoints (so top-level `<App />` refs and package re-exports
    // are resolved even when the entrypoint file itself has no dead candidates).
    let mut files_to_inspect: HashSet<String> = HashSet::new();
    for &sym in &live_ids {
        if !reachable.contains(&sym) {
            if let Some((_, _, kind, _, rel, _)) = sym_meta.get(&sym) {
                if matches!(kind, SymbolKind::Function | SymbolKind::Method) && !rel.is_empty() {
                    files_to_inspect.insert(rel.clone());
                }
            }
        }
    }
    for rel in known_norm_paths.values() {
        if project_ctx.is_library_entry(rel) || project_ctx.is_app_entry(rel) {
            files_to_inspect.insert(rel.clone());
        }
    }

    let mut files_vec: Vec<String> = files_to_inspect.into_iter().collect();
    files_vec.sort();
    let ast_cache: HashMap<String, Option<FileAstExemptions>> = {
        use rayon::prelude::*;
        files_vec
            .into_par_iter()
            .map(|rel| {
                let abs = repo_root.join(&rel);
                let ex = inspect_file_exemptions(&abs, registry);
                (rel, ex)
            })
            .collect()
    };
    let mut ast_cache = ast_cache;

    let mut exemptions = DeadCodeExemptions::default();

    // 1. Per-file AST attribute/trait-impl/dunder/decorator exemptions -> Tier 1 + Tier 2.
    for (rel, ex_opt) in &ast_cache {
        if let Some(ex) = ex_opt {
            let norm_rel = normalize_rel_path(rel);
            for name in &ex.exempt_names {
                exemptions.add_module_scoped(
                    norm_rel.clone(),
                    name.clone(),
                    &symbols_by_module_and_name,
                );
            }
        }
    }

    // 2. Scoped public API roots `(normalized_rel_path, symbol_name)` derived strictly from
    //    `package.json` entrypoints when in a Library context -> Tier 1 + Tier 2.
    if project_ctx.kind == ProjectKind::Library {
        let mut entry_queue: VecDeque<String> = known_norm_paths
            .values()
            .filter(|rel| project_ctx.is_library_entry(rel))
            .cloned()
            .collect();
        let mut visited_entries: HashSet<String> = HashSet::new();
        while let Some(entry_rel) = entry_queue.pop_front() {
            let entry_norm = normalize_rel_path(&entry_rel);
            if !visited_entries.insert(entry_norm.clone()) {
                continue;
            }
            if !ast_cache.contains_key(&entry_rel) {
                let abs = repo_root.join(&entry_rel);
                ast_cache.insert(entry_rel.clone(), inspect_file_exemptions(&abs, registry));
            }
            let (exported, reexports, reexport_all) =
                match ast_cache.get(&entry_rel).and_then(|o| o.as_ref()) {
                    Some(ex) => (
                        ex.exported_names.clone(),
                        ex.reexport_specs.clone(),
                        ex.reexport_all_sources.clone(),
                    ),
                    None => continue,
                };
            for name in exported {
                exemptions.add_module_scoped(entry_norm.clone(), name, &symbols_by_module_and_name);
            }
            for (src, name) in reexports {
                resolve_reexport_chain(
                    repo_root,
                    registry,
                    &js_paths,
                    &entry_rel,
                    &src,
                    &name,
                    &known_norm_paths,
                    &symbols_by_module_and_name,
                    &mut ast_cache,
                    &mut exemptions,
                    0,
                );
            }
            for src in reexport_all {
                if let Some(target) =
                    js_paths.resolve_module_specifier(&entry_rel, &src, &known_norm_paths)
                {
                    entry_queue.push_back(target);
                }
            }
        }
    }

    // 3. Scoped application entrypoint symbol roots `(normalized_rel_path, symbol_name)` derived
    //    only from top-level runtime/JSX references (e.g. `render(<App />)`), never whole files.
    let app_entries: Vec<String> = known_norm_paths
        .values()
        .filter(|rel| project_ctx.is_app_entry(rel))
        .cloned()
        .collect();
    for entry_rel in app_entries {
        let entry_norm = normalize_rel_path(&entry_rel);
        let is_next_entry = project_ctx.has_next_js && is_nextjs_entry_path(&entry_rel);
        let (refs, imports, exported, dyn_imports) =
            match ast_cache.get(&entry_rel).and_then(|o| o.as_ref()) {
                Some(ex) => (
                    ex.top_level_ref_names.clone(),
                    ex.import_bindings.clone(),
                    if is_next_entry {
                        ex.exported_names.clone()
                    } else {
                        HashSet::new()
                    },
                    ex.dynamic_import_sources.clone(),
                ),
                None => continue,
            };
        for spec in dyn_imports {
            if let Some(target) =
                js_paths.resolve_module_specifier(&entry_rel, &spec, &known_norm_paths)
            {
                let target_norm = normalize_rel_path(&target);
                if !ast_cache.contains_key(&target) {
                    let abs = repo_root.join(&target);
                    ast_cache.insert(target.clone(), inspect_file_exemptions(&abs, registry));
                }
                if let Some(ex) = ast_cache.get(&target).and_then(|o| o.as_ref()) {
                    for name in &ex.exported_names {
                        exemptions.add_module_scoped(
                            target_norm.clone(),
                            name.clone(),
                            &symbols_by_module_and_name,
                        );
                    }
                }
            }
        }
        // Next.js runtime invokes exported route handlers (`GET`, `POST`, ...), page/layout
        // defaults, and lifecycle hooks (`generateMetadata`, `middleware`) directly.
        // Private helpers inside those files remain subject to dead-code checks.
        for name in exported {
            exemptions.add_module_scoped(entry_norm.clone(), name, &symbols_by_module_and_name);
        }
        for ident in refs {
            exemptions.add_module_scoped(
                entry_norm.clone(),
                ident.clone(),
                &symbols_by_module_and_name,
            );
            if let Some((src, imported_name)) = imports.get(&ident) {
                resolve_reexport_chain(
                    repo_root,
                    registry,
                    &js_paths,
                    &entry_rel,
                    src,
                    imported_name,
                    &known_norm_paths,
                    &symbols_by_module_and_name,
                    &mut ast_cache,
                    &mut exemptions,
                    0,
                );
            }
        }
    }

    // 4. Value/callback references (`.map(helper)`, `<Comp />`, etc.) -> Tier 1 + Tier 2 ONLY.
    //    Resolve through JS/TS import bindings (preserving aliases) or same-file declarations.
    //    Unresolved bare names are NOT promoted to global fallback exemptions.
    let mut cached_files: Vec<String> = ast_cache.keys().cloned().collect();
    cached_files.sort();
    for rel in cached_files {
        let norm_rel = normalize_rel_path(&rel);
        let (value_refs, declared, imports, rust_pub_use, py_all, dyn_imports) =
            match ast_cache.get(&rel).and_then(|o| o.as_ref()) {
                Some(ex) => (
                    ex.value_ref_names.clone(),
                    ex.declared_names.clone(),
                    ex.import_bindings.clone(),
                    ex.rust_pub_use_names.clone(),
                    ex.python_all_names.clone(),
                    ex.dynamic_import_sources.clone(),
                ),
                None => continue,
            };

        // Static `import("./...")` / `React.lazy(() => import("./..."))` target exports.
        for spec in dyn_imports {
            if let Some(target) = js_paths.resolve_module_specifier(&rel, &spec, &known_norm_paths)
            {
                let target_norm = normalize_rel_path(&target);
                if !ast_cache.contains_key(&target) {
                    let abs = repo_root.join(&target);
                    ast_cache.insert(target.clone(), inspect_file_exemptions(&abs, registry));
                }
                if let Some(ex) = ast_cache.get(&target).and_then(|o| o.as_ref()) {
                    for name in &ex.exported_names {
                        exemptions.add_module_scoped(
                            target_norm.clone(),
                            name.clone(),
                            &symbols_by_module_and_name,
                        );
                    }
                }
            }
        }

        for ident in value_refs {
            if let Some((src, imported_name)) = imports.get(&ident) {
                if imported_name != "*" {
                    resolve_reexport_chain(
                        repo_root,
                        registry,
                        &js_paths,
                        &rel,
                        src,
                        imported_name,
                        &known_norm_paths,
                        &symbols_by_module_and_name,
                        &mut ast_cache,
                        &mut exemptions,
                        0,
                    );
                }
            } else if declared.contains(&ident)
                || symbols_by_module_and_name.contains_key(&(norm_rel.clone(), ident.clone()))
            {
                exemptions.add_module_scoped(norm_rel.clone(), ident, &symbols_by_module_and_name);
            }
        }

        // Tier 3b: Genuinely unresolvable dynamic fallbacks ONLY.
        exemptions.global_fallback_names.extend(rust_pub_use);
        exemptions.global_fallback_names.extend(py_all);
    }

    // 5. Tier 3a: CSS `@keyframes` animation references (kept separate from global_fallback_names
    //    so CSS animation names only exempt `.css` symbols, never JS/TS/Rust/Python functions).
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
                exemptions
                    .css_keyframe_names
                    .extend(extract_css_animation_refs(&css_src));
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
            let norm_rel = normalize_rel_path(rel);
            let user_ignored = project_ctx.ignore_symbols.contains(name)
                || project_ctx
                    .ignore_paths
                    .iter()
                    .any(|prefix| norm_rel.starts_with(prefix.as_str()));
            if user_ignored || exemptions.is_exempt(sym, &norm_rel, name) {
                exempted_count += 1;
                if reachable.insert(sym) {
                    phase2_roots.push_back(sym);
                }
            }
        }
    }
    propagate_reachability(graph, &mut reachable, &mut phase2_roots);

    // Track distinct inspected files that import or reference a bare symbol name without
    // establishing graph reachability (signals potential unresolved alias/dynamic edges).
    let mut unresolved_ref_counts: HashMap<String, usize> = HashMap::new();
    for ex in ast_cache.values().flatten() {
        let mut seen_in_file: HashSet<&str> = HashSet::new();
        for (local, (_, imported)) in &ex.import_bindings {
            if imported != "*" {
                seen_in_file.insert(imported.as_str());
            } else {
                seen_in_file.insert(local.as_str());
            }
        }
        for name in &ex.top_level_ref_names {
            seen_in_file.insert(name.as_str());
        }
        for name in seen_in_file {
            *unresolved_ref_counts.entry(name.to_string()).or_insert(0) += 1;
        }
    }

    // Collect remaining unreachable SCCs that have no incoming edges from reachable nodes.
    let mut findings = Vec::new();
    let mut confirmed_count = 0usize;
    let mut inferred_count = 0usize;
    for scc in sccs {
        let syms: Vec<SymbolId> = scc.into_iter().map(|ni| digraph[ni]).collect();
        if syms.iter().all(|s| reachable.contains(s)) {
            continue;
        }
        let mut entries: Vec<(String, String, u32, bool, bool, String)> = syms
            .iter()
            .filter_map(|s| {
                sym_meta
                    .get(s)
                    .and_then(|(name, qname, kind, _, rel, line)| {
                        if matches!(kind, SymbolKind::Function | SymbolKind::Method)
                            && !reachable.contains(s)
                        {
                            let ex_opt = ast_cache.get(rel).and_then(|o| o.as_ref());
                            let parsed = ex_opt.is_some_and(|ex| ex.parsed_cleanly);
                            let is_internal_export =
                                ex_opt.is_some_and(|ex| ex.exported_names.contains(name));
                            Some((
                                qname.clone(),
                                rel.clone(),
                                *line,
                                parsed,
                                is_internal_export,
                                name.clone(),
                            ))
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
        let (root_symbol, file_path, line, parsed, is_internal_export, simple_name) =
            entries[0].clone();
        let unresolved_reference_count = unresolved_ref_counts
            .get(&simple_name)
            .copied()
            .unwrap_or(0);
        let mut why = Vec::with_capacity(4);
        why.push(match reason {
            DeadCodeReason::IsolatedSccIsland => "isolated_scc_cycle".to_string(),
            DeadCodeReason::UnreachablePrivateSymbol => {
                "no_incoming_reachability_edges".to_string()
            }
        });
        if parsed {
            why.push("ast_parsed_cleanly".to_string());
        } else {
            why.push("ast_unavailable_or_grammar_missing".to_string());
        }
        if is_internal_export {
            why.push("exported_not_in_package_entrypoint".to_string());
        }
        if project_ctx.has_next_js {
            why.push("nextjs_entrypoints_active".to_string());
        }
        if unresolved_reference_count > 0 {
            why.push(format!(
                "unresolved_same_name_refs:{unresolved_reference_count}"
            ));
        }
        let confidence = if parsed && !is_internal_export && unresolved_reference_count == 0 {
            confirmed_count += 1;
            Confidence::Confirmed
        } else {
            inferred_count += 1;
            Confidence::Inferred
        };
        let names = entries.into_iter().map(|e| e.0).collect();
        findings.push(DeadCodeFinding {
            root_symbol,
            symbols: names,
            file_path,
            line,
            reason,
            confidence,
            why,
            unresolved_reference_count,
        });
    }

    findings.sort_by(|a, b| {
        a.file_path
            .cmp(&b.file_path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.root_symbol.cmp(&b.root_symbol))
            .then_with(|| a.symbols.cmp(&b.symbols))
    });

    DeadCodeReport {
        total_live_symbols: live_ids.len(),
        total_sccs,
        findings,
        exempted_count,
        confirmed_count,
        inferred_count,
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_reexport_chain(
    repo_root: &Path,
    registry: &LanguageRegistry,
    js_paths: &JsPathAliasConfig,
    from_rel: &str,
    source_spec: &str,
    name: &str,
    known_norm_paths: &HashMap<String, String>,
    symbols_by_module_and_name: &HashMap<(String, String), Vec<SymbolId>>,
    ast_cache: &mut HashMap<String, Option<FileAstExemptions>>,
    exemptions: &mut DeadCodeExemptions,
    depth: usize,
) {
    if depth > 8 {
        return;
    }
    let Some(target) = js_paths.resolve_module_specifier(from_rel, source_spec, known_norm_paths)
    else {
        return;
    };
    let target_norm = normalize_rel_path(&target);
    exemptions.add_module_scoped(target_norm, name.to_string(), symbols_by_module_and_name);

    if !ast_cache.contains_key(&target) {
        let abs = repo_root.join(&target);
        ast_cache.insert(target.clone(), inspect_file_exemptions(&abs, registry));
    }
    let next_hops: Vec<String> = match ast_cache.get(&target).and_then(|o| o.as_ref()) {
        Some(ex) => ex
            .reexport_specs
            .iter()
            .filter(|(_, exported_name)| exported_name == name)
            .map(|(src, _)| src.clone())
            .collect(),
        None => Vec::new(),
    };
    for next_src in next_hops {
        resolve_reexport_chain(
            repo_root,
            registry,
            js_paths,
            &target,
            &next_src,
            name,
            known_norm_paths,
            symbols_by_module_and_name,
            ast_cache,
            exemptions,
            depth + 1,
        );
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

    #[derive(Default)]
    struct MockDeadCodeGraph {
        nodes: Vec<SymbolId>,
        edges: HashMap<SymbolId, Vec<(SymbolId, RelationshipKind)>>,
    }

    impl DeadCodeGraphView for MockDeadCodeGraph {
        fn live_symbol_ids(&self) -> Vec<SymbolId> {
            self.nodes.clone()
        }

        fn outgoing_dead_code_edges(&self, symbol: SymbolId) -> Vec<(SymbolId, RelationshipKind)> {
            self.edges.get(&symbol).cloned().unwrap_or_default()
        }
    }

    fn insert_mock_sym(
        table: &SymbolTable,
        interner: &StringInterner,
        id: u64,
        name: &str,
        file_id: u32,
        vis: Visibility,
        line: u32,
    ) -> SymbolId {
        let sym_id = SymbolId::new(id);
        let name_id = interner.intern(name);
        table.insert(tarkik_semantic::SymbolRecord {
            id: sym_id,
            name: name_id,
            qualified_name: name_id,
            kind: SymbolKind::Function,
            visibility: vis,
            file_id: tarkik_core::FileId::new(file_id),
            scope_id: tarkik_semantic::ScopeId::new(0),
            span: tarkik_core::Span::new(
                tarkik_core::Position::new(line, 0, 0),
                tarkik_core::Position::new(line, 1, 1),
            ),
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        })
    }

    #[test]
    fn test_test_paths_and_conservative_js_entrypoints() {
        assert!(is_test_path("src/Button.test.tsx"));
        assert!(is_test_path("src/Button.spec.tsx"));
        assert!(is_test_path("src/Button.test.jsx"));
        assert!(is_test_path("src/Button.spec.jsx"));
        assert!(is_test_path("src/utils.test.ts"));
        assert!(is_test_path("src/utils.spec.js"));
        assert!(is_test_path("src/__tests__/App.jsx"));
        assert!(!is_test_path("src/components/Button.tsx"));

        // Conservative root-level entrypoint fallback MUST NOT treat nested barrel files as roots.
        assert!(is_conservative_js_root_entry("src/main.jsx"));
        assert!(is_conservative_js_root_entry("src/index.ts"));
        assert!(is_conservative_js_root_entry("index.js"));
        assert!(!is_conservative_js_root_entry("src/components/index.jsx"));
        assert!(!is_conservative_js_root_entry("src/features/auth/index.ts"));

        // Phase 1 must NOT blanket-exempt src/main.jsx or src/components/index.js.
        let covered = HashSet::new();
        assert!(!is_phase1_static_root(
            "unusedHelper",
            "unusedHelper",
            SymbolKind::Function,
            Visibility::Private,
            "src/main.jsx",
            &covered,
        ));
        assert!(!is_phase1_static_root(
            "UnusedWidget",
            "UnusedWidget",
            SymbolKind::Function,
            Visibility::Public,
            "src/components/index.js",
            &covered,
        ));
        assert!(is_phase1_static_root(
            "render",
            "render",
            SymbolKind::Function,
            Visibility::Public,
            "src/Button.test.tsx",
            &covered,
        ));
    }

    #[test]
    fn test_project_context_detection_app_vs_library_vs_unknown() {
        // Application context via package.json private + Vite index.html
        let app_dir = tempdir().unwrap();
        std::fs::create_dir_all(app_dir.path().join("src")).unwrap();
        std::fs::write(
            app_dir.path().join("src/main.jsx"),
            "export function App() {}\n",
        )
        .unwrap();
        std::fs::write(
            app_dir.path().join("index.html"),
            r#"<!doctype html><html><body><script type="module" src="/src/main.jsx"></script></body></html>"#,
        )
        .unwrap();
        std::fs::write(
            app_dir.path().join("package.json"),
            r#"{"name":"my-app","private":true}"#,
        )
        .unwrap();
        let app_ctx = detect_project_context(app_dir.path());
        assert_eq!(app_ctx.kind, ProjectKind::Application);
        assert!(app_ctx.is_app_entry("src/main.jsx"));
        assert!(!app_ctx.is_library_entry("src/main.jsx"));
        assert!(!app_ctx.is_app_entry("src/components/index.jsx"));

        // Library context via package.json main/exports
        let lib_dir = tempdir().unwrap();
        std::fs::create_dir_all(lib_dir.path().join("src")).unwrap();
        std::fs::write(
            lib_dir.path().join("src/index.js"),
            "export function pubFn() {}\n",
        )
        .unwrap();
        std::fs::write(
            lib_dir.path().join("package.json"),
            r#"{"name":"my-lib","main":"./src/index.js","exports":{".":"./src/index.js"}}"#,
        )
        .unwrap();
        let lib_ctx = detect_project_context(lib_dir.path());
        assert_eq!(lib_ctx.kind, ProjectKind::Library);
        assert!(lib_ctx.is_library_entry("src/index.js"));
        assert!(!lib_ctx.is_library_entry("src/components/index.js"));

        // Unknown context without package.json or HTML entry
        let unk_dir = tempdir().unwrap();
        let unk_ctx = detect_project_context(unk_dir.path());
        assert_eq!(unk_ctx.kind, ProjectKind::Unknown);
    }

    #[test]
    fn test_app_vs_library_export_reachability() {
        let reg = LanguageRegistry::new();

        // 1. Application: unused private helper AND unused internal exported component stay detectable.
        let app_dir = tempdir().unwrap();
        std::fs::create_dir_all(app_dir.path().join("src")).unwrap();
        std::fs::write(
            app_dir.path().join("package.json"),
            r#"{"name":"demo-app","private":true}"#,
        )
        .unwrap();
        std::fs::write(
            app_dir.path().join("index.html"),
            r#"<html><body><script type="module" src="/src/main.jsx"></script></body></html>"#,
        )
        .unwrap();
        std::fs::write(
            app_dir.path().join("src/main.jsx"),
            "export function App() { return null; }\nfunction unusedMainHelper() { return 1; }\n",
        )
        .unwrap();
        std::fs::write(
            app_dir.path().join("src/UnusedCard.jsx"),
            "export function UnusedCard() { return null; }\nfunction unusedPrivate() { return 2; }\n",
        )
        .unwrap();

        let table = SymbolTable::new();
        let interner = StringInterner::new();
        let s_app = insert_mock_sym(&table, &interner, 1, "App", 1, Visibility::Public, 0);
        let s_main_helper = insert_mock_sym(
            &table,
            &interner,
            2,
            "unusedMainHelper",
            1,
            Visibility::Private,
            1,
        );
        let s_card = insert_mock_sym(&table, &interner, 3, "UnusedCard", 2, Visibility::Public, 0);
        let s_priv = insert_mock_sym(
            &table,
            &interner,
            4,
            "unusedPrivate",
            2,
            Visibility::Private,
            1,
        );
        let mut file_map = HashMap::new();
        file_map.insert(1, "src/main.jsx".to_string());
        file_map.insert(2, "src/UnusedCard.jsx".to_string());
        let graph = MockDeadCodeGraph {
            nodes: vec![s_app, s_main_helper, s_card, s_priv],
            edges: HashMap::new(),
        };

        let app_report = analyze_dead_code_sccs(
            app_dir.path(),
            &graph,
            &table,
            &interner,
            &file_map,
            &HashSet::new(),
            &reg,
        );
        let app_flagged: Vec<&str> = app_report
            .findings
            .iter()
            .map(|f| f.root_symbol.as_str())
            .collect();
        assert!(
            app_flagged.contains(&"unusedMainHelper"),
            "unusedHelper in entrypoint src/main.jsx must still be flagged: {app_flagged:?}"
        );
        assert!(
            app_flagged.contains(&"UnusedCard"),
            "unused internal export in app must still be flagged: {app_flagged:?}"
        );
        assert!(
            app_flagged.contains(&"unusedPrivate"),
            "unused private helper in app must still be flagged: {app_flagged:?}"
        );
        let card_finding = app_report
            .findings
            .iter()
            .find(|f| f.root_symbol == "UnusedCard")
            .unwrap();
        assert_eq!(card_finding.confidence, Confidence::Inferred);

        // 2. Library: package entry export IS rooted; unexported private helper stays detectable.
        let lib_dir = tempdir().unwrap();
        std::fs::create_dir_all(lib_dir.path().join("src")).unwrap();
        std::fs::write(
            lib_dir.path().join("package.json"),
            r#"{"name":"demo-lib","main":"./src/index.js"}"#,
        )
        .unwrap();
        std::fs::write(
            lib_dir.path().join("src/index.js"),
            "export function PublicApi() { return 1; }\nfunction privateDead() { return 2; }\n",
        )
        .unwrap();

        let l_table = SymbolTable::new();
        let l_interner = StringInterner::new();
        let l_pub = insert_mock_sym(
            &l_table,
            &l_interner,
            1,
            "PublicApi",
            1,
            Visibility::Public,
            0,
        );
        let l_priv = insert_mock_sym(
            &l_table,
            &l_interner,
            2,
            "privateDead",
            1,
            Visibility::Private,
            1,
        );
        let mut l_files = HashMap::new();
        l_files.insert(1, "src/index.js".to_string());
        let l_graph = MockDeadCodeGraph {
            nodes: vec![l_pub, l_priv],
            edges: HashMap::new(),
        };

        let lib_report = analyze_dead_code_sccs(
            lib_dir.path(),
            &l_graph,
            &l_table,
            &l_interner,
            &l_files,
            &HashSet::new(),
            &reg,
        );
        let lib_flagged: Vec<&str> = lib_report
            .findings
            .iter()
            .map(|f| f.root_symbol.as_str())
            .collect();
        assert!(
            !lib_flagged.contains(&"PublicApi"),
            "library package entry export must be treated as root: {lib_flagged:?}"
        );
        assert!(
            lib_flagged.contains(&"privateDead"),
            "unexported private helper inside library entry must still be flagged: {lib_flagged:?}"
        );
    }

    #[test]
    fn test_barrel_reexport_preserves_reachability_without_marking_unrelated_exports() {
        let reg = LanguageRegistry::new();
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/components")).unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"barrel-app","private":true}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("index.html"),
            r#"<html><body><script type="module" src="/src/main.jsx"></script></body></html>"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/main.jsx"),
            "import { App } from './App.jsx';\nexport function unusedEntryHelper() {}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/App.jsx"),
            "import { Button } from './components';\nexport function App() { return Button(); }\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/components/index.js"),
            "export { Button } from './Button.js';\nexport { UnusedModal } from './UnusedModal.js';\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/components/Button.js"),
            "export function Button() { return 'btn'; }\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/components/UnusedModal.js"),
            "export function UnusedModal() { return 'modal'; }\n",
        )
        .unwrap();

        let table = SymbolTable::new();
        let interner = StringInterner::new();
        let s_app = insert_mock_sym(&table, &interner, 1, "App", 1, Visibility::Public, 0);
        let s_btn = insert_mock_sym(&table, &interner, 2, "Button", 2, Visibility::Public, 0);
        let s_modal = insert_mock_sym(
            &table,
            &interner,
            3,
            "UnusedModal",
            3,
            Visibility::Public,
            0,
        );
        let s_unused_entry = insert_mock_sym(
            &table,
            &interner,
            4,
            "unusedEntryHelper",
            4,
            Visibility::Public,
            1,
        );

        let mut file_map = HashMap::new();
        file_map.insert(1, "src/App.jsx".to_string());
        file_map.insert(2, "src/components/Button.js".to_string());
        file_map.insert(3, "src/components/UnusedModal.js".to_string());
        file_map.insert(4, "src/main.jsx".to_string());

        let mut edges = HashMap::new();
        edges.insert(s_app, vec![(s_btn, RelationshipKind::Calls)]);
        let graph = MockDeadCodeGraph {
            nodes: vec![s_app, s_btn, s_modal, s_unused_entry],
            edges,
        };

        // Mark `App` as reachable via runtime coverage (simulating top-level `<App />` render
        // even when JS grammar isn't loaded in unit test environment).
        let mut covered = HashSet::new();
        covered.insert("App".to_string());

        let report = analyze_dead_code_sccs(
            dir.path(),
            &graph,
            &table,
            &interner,
            &file_map,
            &covered,
            &reg,
        );
        let flagged: Vec<&str> = report
            .findings
            .iter()
            .map(|f| f.root_symbol.as_str())
            .collect();

        assert!(
            !flagged.contains(&"Button"),
            "Button reachable via App -> barrel must NOT be flagged: {flagged:?}"
        );
        assert!(
            flagged.contains(&"UnusedModal"),
            "Unrelated export re-exported from barrel src/components/index.js MUST remain flagged: {flagged:?}"
        );
        assert!(
            flagged.contains(&"unusedEntryHelper"),
            "Unused export in src/main.jsx MUST remain flagged: {flagged:?}"
        );
    }

    #[test]
    fn test_nextjs_project_context_and_entrypoints() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{
                "name": "web-app",
                "private": true,
                "dependencies": { "next": "15.0.0", "react": "19.0.0" }
            }"#,
        )
        .unwrap();

        let ctx = detect_project_context(dir.path());
        assert!(ctx.has_next_js);
        assert_eq!(ctx.kind, ProjectKind::Application);
        assert!(ctx.is_app_entry("src/app/page.tsx"));
        assert!(ctx.is_app_entry("src/app/vacancies/[slug]/page.tsx"));
        assert!(ctx.is_app_entry("src/app/layout.tsx"));
        assert!(ctx.is_app_entry("app/api/health/route.ts"));
        assert!(ctx.is_app_entry("src/pages/about.tsx"));
        assert!(ctx.is_app_entry("src/middleware.ts"));
        assert!(
            !ctx.is_app_entry("src/components/UnusedWidget.tsx"),
            "Regular components must not be blanket-marked as Next.js entrypoints"
        );
        assert!(
            !ctx.is_app_entry("src/app/helpers.ts"),
            "Arbitrary helper files inside app/ must not be treated as Next.js routes"
        );
    }

    #[test]
    fn test_dead_code_report_evidence_and_confidence_counts() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("mod.py"),
            "def main():\n    return 1\n\ndef dead_helper():\n    return 2\n",
        )
        .unwrap();

        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let reg = LanguageRegistry::new();

        let s_main = insert_mock_sym(&table, &interner, 1, "main", 1, Visibility::Private, 0);
        let s_dead = insert_mock_sym(
            &table,
            &interner,
            2,
            "dead_helper",
            1,
            Visibility::Private,
            3,
        );
        let mut file_map = HashMap::new();
        file_map.insert(1, "mod.py".to_string());
        let graph = MockDeadCodeGraph {
            nodes: vec![s_main, s_dead],
            edges: HashMap::new(),
        };

        let report = analyze_dead_code_sccs(
            dir.path(),
            &graph,
            &table,
            &interner,
            &file_map,
            &HashSet::new(),
            &reg,
        );

        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.confirmed_count, 1);
        assert_eq!(report.inferred_count, 0);
        let f = &report.findings[0];
        assert_eq!(f.root_symbol, "dead_helper");
        assert_eq!(f.confidence, Confidence::Confirmed);
        assert_eq!(f.unresolved_reference_count, 0);
        assert!(
            f.why
                .contains(&"no_incoming_reachability_edges".to_string()),
            "{:?}",
            f.why
        );
        assert!(
            f.why.contains(&"ast_parsed_cleanly".to_string()),
            "{:?}",
            f.why
        );
    }

    #[test]
    fn test_cross_file_callback_collision_stays_flagged() {
        // Test A: module a references its own helper() as a callback; module b has an unused
        // helper() with the same bare name -> b::helper MUST remain flagged.
        // Uses Python so Tree-sitter parsing runs end-to-end under default features.
        let dir = tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("a.py"),
            r#"
def helper(x):
    return x * 2

def run_a(xs):
    return list(map(helper, xs))
"#,
        )
        .unwrap();
        std::fs::write(
            src.join("b.py"),
            r#"
def helper(x):
    return x + 1

def run_b():
    return 0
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

        let a_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "src/a.py" && f.root_symbol.contains("helper")
        });
        let b_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "src/b.py" && f.root_symbol.contains("helper")
        });

        assert!(
            !a_flagged,
            "src/a.py::helper passed to map(helper, xs) must be exempted: {:?}",
            report.findings
        );
        assert!(
            b_flagged,
            "src/b.py::helper MUST remain flagged despite src/a.py::helper callback: {:?}",
            report.findings
        );

        // Also assert DeadCodeExemptions never leaks bare-name TS callback exemptions across files.
        let sym_a = SymbolId::new(101);
        let sym_b = SymbolId::new(102);
        let mut by_mod: HashMap<(String, String), Vec<SymbolId>> = HashMap::new();
        by_mod.insert(("src/a.ts".to_string(), "helper".to_string()), vec![sym_a]);
        by_mod.insert(("src/b.ts".to_string(), "helper".to_string()), vec![sym_b]);
        let mut ex = DeadCodeExemptions::default();
        ex.add_module_scoped("src/a.ts".to_string(), "helper".to_string(), &by_mod);
        assert!(ex.is_exempt(sym_a, "src/a.ts", "helper"));
        assert!(!ex.is_exempt(sym_b, "src/b.ts", "helper"));
    }

    #[test]
    fn test_actual_module_import_marks_target_reachable() {
        // Test B: src/a.ts imports helper from "./b" and calls it -> src/b.ts::helper is reachable,
        // while an unrelated src/c.ts::helper remains flagged.
        let dir = tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"module-ref-app","private":true}"#,
        )
        .unwrap();
        std::fs::write(
            src.join("b.ts"),
            "export function helper(x: number): number { return x + 1; }\n",
        )
        .unwrap();
        std::fs::write(
            src.join("c.ts"),
            "function helper(x: number): number { return x * 9; }\n",
        )
        .unwrap();
        std::fs::write(
            src.join("a.ts"),
            "import { helper } from \"./b\";\nexport function runA(): number { return helper(1); }\n",
        )
        .unwrap();

        let table = SymbolTable::new();
        let interner = StringInterner::new();
        let s_main = insert_mock_sym(&table, &interner, 1, "main", 1, Visibility::Public, 0);
        let s_run_a = insert_mock_sym(&table, &interner, 2, "runA", 2, Visibility::Public, 1);
        let s_b_helper = insert_mock_sym(&table, &interner, 3, "helper", 3, Visibility::Public, 0);
        let s_c_helper = insert_mock_sym(&table, &interner, 4, "helper", 4, Visibility::Private, 0);

        let mut file_map = HashMap::new();
        file_map.insert(1, "src/main.ts".to_string());
        file_map.insert(2, "src/a.ts".to_string());
        file_map.insert(3, "src/b.ts".to_string());
        file_map.insert(4, "src/c.ts".to_string());

        let mut edges = HashMap::new();
        edges.insert(s_main, vec![(s_run_a, RelationshipKind::Calls)]);
        edges.insert(s_run_a, vec![(s_b_helper, RelationshipKind::Calls)]);
        let graph = MockDeadCodeGraph {
            nodes: vec![s_main, s_run_a, s_b_helper, s_c_helper],
            edges,
        };

        let reg = LanguageRegistry::new();
        let report = analyze_dead_code_sccs(
            dir.path(),
            &graph,
            &table,
            &interner,
            &file_map,
            &HashSet::new(),
            &reg,
        );

        let b_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "src/b.ts" && f.root_symbol.contains("helper")
        });
        let c_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "src/c.ts" && f.root_symbol.contains("helper")
        });

        assert!(
            !b_flagged,
            "src/b.ts::helper imported and called by src/a.ts must be reachable: {:?}",
            report.findings
        );
        assert!(
            c_flagged,
            "unrelated src/c.ts::helper MUST remain flagged: {:?}",
            report.findings
        );
    }

    #[test]
    fn test_aliased_import_marks_original_helper_reachable() {
        // Test C: import { helper as localHelper } from "./helpers"; localHelper();
        // Original helper in src/helpers.ts must be reachable via module resolution + SymbolId,
        // while an unrelated same-named helper in src/unrelated.ts stays flagged.
        let dir = tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"alias-import-app","private":true}"#,
        )
        .unwrap();
        std::fs::write(
            src.join("helpers.ts"),
            "export function helper(x: number): number { return x + 10; }\n",
        )
        .unwrap();
        std::fs::write(
            src.join("consumer.ts"),
            "import { helper as localHelper } from \"./helpers\";\nexport function runAliased(): number { return localHelper(1); }\n",
        )
        .unwrap();
        std::fs::write(
            src.join("unrelated.ts"),
            "function helper(x: number): number { return x; }\n",
        )
        .unwrap();

        let s_target = SymbolId::new(201);
        let s_unrelated = SymbolId::new(202);
        let mut known_norm_paths = HashMap::new();
        known_norm_paths.insert("src/helpers.ts".to_string(), "src/helpers.ts".to_string());
        known_norm_paths.insert("src/consumer.ts".to_string(), "src/consumer.ts".to_string());
        known_norm_paths.insert(
            "src/unrelated.ts".to_string(),
            "src/unrelated.ts".to_string(),
        );

        let mut by_mod: HashMap<(String, String), Vec<SymbolId>> = HashMap::new();
        by_mod.insert(
            ("src/helpers.ts".to_string(), "helper".to_string()),
            vec![s_target],
        );
        by_mod.insert(
            ("src/unrelated.ts".to_string(), "helper".to_string()),
            vec![s_unrelated],
        );

        let js_paths = JsPathAliasConfig::load(dir.path());
        let reg = LanguageRegistry::new();
        let mut ast_cache = HashMap::new();
        let mut exemptions = DeadCodeExemptions::default();

        // Simulate `import { helper as localHelper } from "./helpers";` binding resolution.
        let mut consumer_ex = FileAstExemptions::default();
        consumer_ex.import_bindings.insert(
            "localHelper".to_string(),
            ("./helpers".to_string(), "helper".to_string()),
        );
        let (source_spec, imported_name) = consumer_ex.import_bindings.get("localHelper").unwrap();
        resolve_reexport_chain(
            dir.path(),
            &reg,
            &js_paths,
            "src/consumer.ts",
            source_spec,
            imported_name,
            &known_norm_paths,
            &by_mod,
            &mut ast_cache,
            &mut exemptions,
            0,
        );

        assert!(
            exemptions.resolved_ids.contains(&s_target),
            "aliased import must resolve exact target SymbolId"
        );
        assert!(
            exemptions.is_exempt(s_target, "src/helpers.ts", "helper"),
            "original helper in src/helpers.ts must be exempted"
        );
        assert!(
            !exemptions.is_exempt(s_unrelated, "src/unrelated.ts", "helper"),
            "unrelated src/unrelated.ts::helper MUST remain unexempted"
        );
    }

    #[test]
    fn test_dynamic_fallback_css_isolation_python_all_and_path_norm() {
        // Test D:
        // 1. Windows/Linux path normalization produces identical module keys.
        assert_eq!(
            normalize_rel_path(r"src\utils\helper.ts"),
            normalize_rel_path("./src/utils/helper.ts")
        );
        assert_eq!(
            normalize_rel_path(r".\src\a.ts"),
            normalize_rel_path("/src/a.ts")
        );

        // 2. CSS @keyframes stays isolated to .css files (never exempts TS functions with same name),
        //    and Python __all__ keeps conservative global fallback behavior.
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("styles")).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("styles/anim.css"),
            r#"
@keyframes pulse { from { opacity: 0.4; } to { opacity: 1; } }
@keyframes unusedKey { from { opacity: 1; } to { opacity: 0; } }
"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("styles/app.css"),
            ".badge { animation: pulse 1s infinite; }\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/pulse.ts"),
            "function pulse(): number { return 42; }\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/pkg.py"),
            r#"
__all__ = ["exported_dyn"]

def exported_dyn():
    return 1

def truly_dead():
    return 2
"#,
        )
        .unwrap();

        let table = SymbolTable::new();
        let interner = StringInterner::new();
        let s_css_pulse = insert_mock_sym(&table, &interner, 1, "pulse", 1, Visibility::Public, 1);
        let s_css_unused =
            insert_mock_sym(&table, &interner, 2, "unusedKey", 1, Visibility::Public, 2);
        let s_ts_pulse = insert_mock_sym(&table, &interner, 3, "pulse", 2, Visibility::Private, 0);
        let s_py_exported = insert_mock_sym(
            &table,
            &interner,
            4,
            "exported_dyn",
            3,
            Visibility::Public,
            3,
        );
        let s_py_dead = insert_mock_sym(
            &table,
            &interner,
            5,
            "truly_dead",
            3,
            Visibility::Private,
            6,
        );
        let s_css_app = insert_mock_sym(&table, &interner, 6, ".badge", 4, Visibility::Public, 0);

        let mut file_map = HashMap::new();
        file_map.insert(1, "styles/anim.css".to_string());
        file_map.insert(2, "src/pulse.ts".to_string());
        file_map.insert(3, "src/pkg.py".to_string());
        file_map.insert(4, "styles/app.css".to_string());
        let graph = MockDeadCodeGraph {
            nodes: vec![
                s_css_pulse,
                s_css_unused,
                s_ts_pulse,
                s_py_exported,
                s_py_dead,
                s_css_app,
            ],
            edges: HashMap::new(),
        };

        let reg = LanguageRegistry::new();
        let report = analyze_dead_code_sccs(
            dir.path(),
            &graph,
            &table,
            &interner,
            &file_map,
            &HashSet::new(),
            &reg,
        );

        let css_pulse_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "styles/anim.css" && f.root_symbol.contains("pulse")
        });
        let css_unused_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "styles/anim.css"
                && f.root_symbol.contains("unusedKey")
        });
        let ts_pulse_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "src/pulse.ts" && f.root_symbol.contains("pulse")
        });
        let py_exported_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "src/pkg.py"
                && f.root_symbol.contains("exported_dyn")
        });
        let py_dead_flagged = report.findings.iter().any(|f| {
            normalize_rel_path(&f.file_path) == "src/pkg.py" && f.root_symbol.contains("truly_dead")
        });

        assert!(
            !css_pulse_flagged,
            "CSS @keyframes pulse referenced by animation must be exempted: {:?}",
            report.findings
        );
        assert!(
            css_unused_flagged,
            "CSS @keyframes unusedKey must remain flagged: {:?}",
            report.findings
        );
        assert!(
            ts_pulse_flagged,
            "TS function pulse() MUST remain flagged despite CSS animation: pulse: {:?}",
            report.findings
        );
        assert!(
            !py_exported_flagged,
            "Python __all__ exported_dyn must be exempted via dynamic fallback: {:?}",
            report.findings
        );
        assert!(
            py_dead_flagged,
            "Python truly_dead not in __all__ must remain flagged: {:?}",
            report.findings
        );
    }

    #[test]
    fn test_vite_config_entry_discovery_and_user_dead_code_config() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/plugins")).unwrap();
        std::fs::create_dir_all(dir.path().join(".tarkik")).unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"vite-app","private":true,"devDependencies":{"vite":"6.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("src/entry.ts"), "export const x = 1;").unwrap();
        std::fs::write(dir.path().join("src/admin.ts"), "export const y = 2;").unwrap();
        std::fs::write(
            dir.path().join("src/plugins/register.ts"),
            "export function init() {}",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("vite.config.ts"),
            r#"
export default {
  build: {
    rollupOptions: {
      input: {
        main: "src/entry.ts",
        admin: path.resolve(__dirname, "src/admin.ts"),
        escape: "../outside.ts",
      }
    }
  }
};
"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join(".tarkik/dead_code.toml"),
            r#"
entrypoints = ["src/plugins/register.ts", "../escape.ts"]
ignore_symbols = ["dynamicHook"]
ignore_paths = ["src/generated/"]
"#,
        )
        .unwrap();

        let ctx = detect_project_context(dir.path());
        assert!(ctx.has_vite);
        assert_eq!(ctx.kind, ProjectKind::Application);
        assert!(ctx.is_app_entry("src/entry.ts"));
        assert!(ctx.is_app_entry("src/admin.ts"));
        assert!(ctx.is_app_entry("src/plugins/register.ts"));
        assert!(!ctx.is_app_entry("../outside.ts"));
        assert!(ctx.ignore_symbols.contains("dynamicHook"));
        assert!(ctx.ignore_paths.contains(&"src/generated/".to_string()));
    }

    #[test]
    fn test_static_dynamic_import_and_user_ignore_rules() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/generated")).unwrap();
        std::fs::create_dir_all(dir.path().join(".tarkik")).unwrap();
        std::fs::write(
            dir.path().join("package.json"),
            r#"{"name":"lazy-app","private":true}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join(".tarkik/dead_code.toml"),
            "ignore_symbols = [\"ignoredByConfig\"]\nignore_paths = [\"src/generated/\"]\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/ignored.py"),
            "def ignoredByConfig():\n    return 1\n\ndef stillDead():\n    return 2\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/generated/gen.py"),
            "def generatedHelper():\n    return 3\n",
        )
        .unwrap();

        let table = SymbolTable::new();
        let interner = StringInterner::new();
        let s_ignored = insert_mock_sym(
            &table,
            &interner,
            1,
            "ignoredByConfig",
            1,
            Visibility::Private,
            0,
        );
        let s_dead = insert_mock_sym(&table, &interner, 2, "stillDead", 1, Visibility::Private, 3);
        let s_gen = insert_mock_sym(
            &table,
            &interner,
            3,
            "generatedHelper",
            2,
            Visibility::Private,
            0,
        );

        let mut file_map = HashMap::new();
        file_map.insert(1, "src/ignored.py".to_string());
        file_map.insert(2, "src/generated/gen.py".to_string());
        let graph = MockDeadCodeGraph {
            nodes: vec![s_ignored, s_dead, s_gen],
            edges: HashMap::new(),
        };

        let report = analyze_dead_code_sccs(
            dir.path(),
            &graph,
            &table,
            &interner,
            &file_map,
            &HashSet::new(),
            &LanguageRegistry::new(),
        );
        let flagged: Vec<&str> = report
            .findings
            .iter()
            .map(|f| f.root_symbol.as_str())
            .collect();
        assert!(
            !flagged.contains(&"ignoredByConfig"),
            "ignored_symbols must exempt: {flagged:?}"
        );
        assert!(
            !flagged.contains(&"generatedHelper"),
            "ignore_paths must exempt: {flagged:?}"
        );
        assert!(
            flagged.contains(&"stillDead"),
            "non-ignored dead symbol must remain flagged: {flagged:?}"
        );
    }
}
