//! Context-Drift Linter (`v0.4` Order 4a).
//!
//! Validates project instruction files (`AGENTS.md`, `CLAUDE.md`, `.cursorrules`,
//! `.cursor/rules/*.mdc`, `.github/copilot-instructions.md`, `.agent/*.md`) for:
//! 1. Broken file path references (only strict path-like inline backtick tokens outside
//!    Markdown fenced code blocks ```` ``` ```` and `~~~`).
//! 2. Broken symbol references (`foo::bar`, `func()`, `.method` tokens matched against graph).
//! 3. Instruction fossilization (skipped on non-git or shallow clones; requires `>= 20` commits
//!    since last edit to the instruction file).
//! 4. Actual linter config overlap (`clippy.toml` / `Cargo.toml [lints]`, `ruff.toml` /
//!    `pyproject.toml [tool.ruff]`, `eslint.config.*` / `.eslintrc*`) and bloat (`>= 200` lines).

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tarkik_core::StringInterner;
use tarkik_graph::TarkikGraph;

/// Threshold (lines) above which an instruction file is flagged for context bloat.
pub const CONTEXT_BLOAT_MIN_LINES: usize = 200;
/// Minimum subsequent repo commits before flagging an instruction file as fossilized.
pub const FOSSILIZATION_MIN_SUBSEQUENT_COMMITS: usize = 20;

/// Classification of a context-lint finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextLintKind {
    /// Inline backticked file path does not exist in workspace.
    BrokenPathRef,
    /// Inline backticked symbol identifier was not found in the active symbol graph.
    BrokenSymbolRef,
    /// Instruction file has not been updated for >= 20 subsequent repository commits.
    FossilizedInstruction,
    /// Rule in instruction file duplicates an active rule configured in repo linter config.
    LinterRuleOverlap,
    /// Instruction file exceeds recommended line budget (`>= 200` lines).
    ContextBloat,
}

/// Single diagnostic produced by [`lint_context_files`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextLintFinding {
    /// Workspace-relative POSIX path to the instruction file.
    pub instruction_file: String,
    /// 1-based line number (or `1` for file-level findings).
    pub line: usize,
    /// Category of drift/bloat.
    pub kind: ContextLintKind,
    /// Referenced token or rule identifier (if applicable).
    pub token: Option<String>,
    /// Concise remediation message.
    pub message: String,
}

/// Aggregated report produced by [`lint_context_files`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextLintReport {
    /// Instruction files discovered and scanned.
    pub scanned_files: Vec<String>,
    /// Total findings.
    pub findings: Vec<ContextLintFinding>,
    /// Whether git shallow-clone guard skipped fossilization checks.
    pub fossilization_skipped_shallow_or_nongit: bool,
}

/// Discovers AI instruction files in `repo_root` using the supported discovery globs.
pub fn discover_instruction_files(repo_root: &Path) -> Vec<String> {
    let mut found = BTreeSet::new();

    for fixed in [
        "AGENTS.md",
        "CLAUDE.md",
        ".cursorrules",
        ".github/copilot-instructions.md",
    ] {
        if repo_root.join(fixed).is_file() {
            found.insert(fixed.to_string());
        }
    }

    collect_matching_files(
        &repo_root.join(".cursor").join("rules"),
        repo_root,
        "mdc",
        false,
        &mut found,
    );
    collect_matching_files(&repo_root.join(".agent"), repo_root, "md", true, &mut found);

    found.into_iter().collect()
}

fn collect_matching_files(
    dir: &Path,
    repo_root: &Path,
    ext: &str,
    recursive: bool,
    out: &mut BTreeSet<String>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if recursive {
                collect_matching_files(&path, repo_root, ext, true, out);
            }
            continue;
        }
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            if let Ok(rel) = path.strip_prefix(repo_root) {
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

/// Yields `(1-based line_number, line_text)` outside Markdown fenced code blocks (```` ``` ```` / `~~~`).
fn strip_markdown_fences(content: &str) -> Vec<(usize, &str)> {
    let mut result = Vec::new();
    let mut fence_char: Option<u8> = None;
    let mut fence_len: usize = 0;

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(fc) = fence_char {
            let count = trimmed.bytes().take_while(|&b| b == fc).count();
            if count >= fence_len && trimmed[count..].trim().is_empty() {
                fence_char = None;
                fence_len = 0;
            }
            continue;
        }

        if let Some(first) = trimmed.bytes().next() {
            if first == b'`' || first == b'~' {
                let count = trimmed.bytes().take_while(|&b| b == first).count();
                if count >= 3 {
                    fence_char = Some(first);
                    fence_len = count;
                    continue;
                }
            }
        }
        result.push((idx + 1, line));
    }
    result
}

/// Extracts single-backtick inline tokens from one non-fenced Markdown line.
fn extract_inline_backticks(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            // Skip multi-backtick spans (` ``foo`` `) cleanly to closing match
            let tick_count = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let content_start = i + tick_count;
            let mut j = content_start;
            let mut found_end = None;
            while j < bytes.len() {
                if bytes[j] == b'`' {
                    let close_count = bytes[j..].iter().take_while(|&&b| b == b'`').count();
                    if close_count == tick_count {
                        found_end = Some(j);
                        break;
                    }
                    j += close_count;
                    continue;
                }
                j += 1;
            }
            if let Some(end) = found_end {
                let inner = line[content_start..end].trim();
                if !inner.is_empty() {
                    out.push(inner);
                }
                i = end + tick_count;
                continue;
            }
            break;
        }
        i += 1;
    }
    out
}

fn has_known_source_or_config_ext(tok: &str) -> bool {
    let base = tok
        .split('#')
        .next()
        .unwrap_or(tok)
        .split(':')
        .next()
        .unwrap_or(tok);
    let lower = base.to_lowercase();
    [
        ".rs", ".py", ".pyi", ".ts", ".tsx", ".js", ".jsx", ".toml", ".yml", ".yaml", ".json",
        ".md", ".mdc", ".sql", ".sh", ".ps1",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext) && lower.len() > ext.len())
}

fn is_all_caps_ident(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && s.bytes().any(|b| b.is_ascii_uppercase())
}

fn is_common_disqualified_token(tok: &str) -> bool {
    tok.is_empty()
        || tok.chars().any(char::is_whitespace)
        || tok.contains('*')
        || tok.contains('?')
        || tok.contains('<')
        || tok.contains('>')
        || tok.contains('{')
        || tok.contains('}')
        || tok.starts_with('-')
        || tok.contains("://")
        || is_all_caps_ident(tok)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenClass {
    Path,
    Symbol,
    Ignore,
}

fn classify_backtick_token(tok: &str) -> TokenClass {
    if is_common_disqualified_token(tok) {
        return TokenClass::Ignore;
    }

    // Qualified path token: contains '/' (not starting with a flag or URL), or known extension without '::' or '()'
    if !tok.contains("::")
        && !tok.ends_with("()")
        && (tok.contains('/') || has_known_source_or_config_ext(tok))
    {
        return TokenClass::Path;
    }

    // Symbol token: contains '::', ends with '()', or identifier.method call form
    if tok.contains("::") || tok.ends_with("()") {
        return TokenClass::Symbol;
    }
    if let Some((lhs, rhs)) = tok.split_once('.') {
        if !lhs.is_empty()
            && !rhs.is_empty()
            && lhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && rhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !has_known_source_or_config_ext(tok)
        {
            return TokenClass::Symbol;
        }
    }

    TokenClass::Ignore
}

fn path_token_exists(repo_root: &Path, tok: &str) -> bool {
    let trimmed = tok.trim_end_matches('/').split('#').next().unwrap_or(tok);
    // Strip optional trailing :line anchor cleanly without breaking C:\...
    let clean = match trimmed.rsplit_once(':') {
        Some((prefix, suffix))
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            prefix
        }
        _ => trimmed,
    };
    let clean = clean.trim_start_matches("./");
    if clean.is_empty() {
        return true;
    }
    let direct = repo_root.join(clean);
    if direct.exists() {
        return true;
    }
    // Allow shorthand subdirectory prefix match only when relative path matches inside workspace dirs
    false
}

fn build_graph_symbol_index(graph: &TarkikGraph, interner: &StringInterner) -> HashSet<String> {
    let mut set = HashSet::new();
    for node in graph.raw_graph().node_weights() {
        if let Some(name) = interner.resolve(node.name) {
            set.insert(name.to_string());
        }
        if let Some(qname) = interner.resolve(node.qualified_name) {
            set.insert(qname.to_string());
        }
    }
    set
}

fn normalize_symbol_lookup(tok: &str) -> Vec<String> {
    let base = tok
        .trim_end_matches("()")
        .trim_start_matches("crate::")
        .trim_start_matches("self::")
        .trim_start_matches("super::");
    let mut cands = vec![base.to_string()];
    if let Some((_, last)) = base.rsplit_once("::") {
        cands.push(last.to_string());
    }
    if let Some((_, rhs)) = base.rsplit_once('.') {
        cands.push(rhs.to_string());
    }
    cands
}

fn is_non_git_or_shallow(repo_root: &Path) -> bool {
    if !repo_root.join(".git").exists() {
        return true;
    }
    let Ok(out) = Command::new("git")
        .args([
            "-C",
            &repo_root.to_string_lossy(),
            "rev-parse",
            "--is-shallow-repository",
        ])
        .output()
    else {
        return true;
    };
    if !out.status.success() {
        return true;
    }
    String::from_utf8_lossy(&out.stdout).trim() == "true"
}

fn subsequent_commits_since_edit(repo_root: &Path, rel_path: &str) -> Option<usize> {
    let last = Command::new("git")
        .args([
            "-C",
            &repo_root.to_string_lossy(),
            "log",
            "-n",
            "1",
            "--format=%H",
            "--",
            rel_path,
        ])
        .output()
        .ok()?;
    if !last.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&last.stdout).trim().to_string();
    if sha.is_empty() {
        return None;
    }
    let count_out = Command::new("git")
        .args([
            "-C",
            &repo_root.to_string_lossy(),
            "rev-list",
            "--count",
            &format!("{sha}..HEAD"),
        ])
        .output()
        .ok()?;
    if !count_out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&count_out.stdout)
        .trim()
        .parse::<usize>()
        .ok()
}

fn collect_configured_linter_rules(repo_root: &Path) -> BTreeSet<(String, String)> {
    let mut rules = BTreeSet::new();

    // 1. Cargo.toml [lints.clippy] / [workspace.lints.clippy] and clippy.toml
    let cargo_path = repo_root.join("Cargo.toml");
    if let Ok(raw) = fs::read_to_string(&cargo_path) {
        if let Ok(val) = toml::from_str::<toml::Value>(&raw) {
            for clippy_tbl in [
                val.get("lints").and_then(|l| l.get("clippy")),
                val.get("workspace")
                    .and_then(|w| w.get("lints"))
                    .and_then(|l| l.get("clippy")),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(map) = clippy_tbl.as_table() {
                    for k in map.keys() {
                        rules.insert(("clippy".to_string(), k.clone()));
                    }
                }
            }
        }
    }
    for clippy_cfg in ["clippy.toml", ".clippy.toml"] {
        if let Ok(raw) = fs::read_to_string(repo_root.join(clippy_cfg)) {
            if let Ok(val) = toml::from_str::<toml::Value>(&raw) {
                if let Some(map) = val.as_table() {
                    for k in map.keys() {
                        rules.insert(("clippy".to_string(), k.clone()));
                    }
                }
            }
        }
    }

    // 2. ruff.toml / .ruff.toml / pyproject.toml [tool.ruff]
    for ruff_file in ["ruff.toml", ".ruff.toml"] {
        if let Ok(raw) = fs::read_to_string(repo_root.join(ruff_file)) {
            if let Ok(val) = toml::from_str::<toml::Value>(&raw) {
                collect_ruff_table(&val, &mut rules);
            }
        }
    }
    if let Ok(raw) = fs::read_to_string(repo_root.join("pyproject.toml")) {
        if let Ok(val) = toml::from_str::<toml::Value>(&raw) {
            if let Some(ruff_tbl) = val.get("tool").and_then(|t| t.get("ruff")) {
                collect_ruff_table(ruff_tbl, &mut rules);
            }
        }
    }

    // 3. eslint.config.* / .eslintrc*
    for eslint_file in [
        "eslint.config.js",
        "eslint.config.mjs",
        "eslint.config.cjs",
        ".eslintrc.json",
        ".eslintrc.js",
    ] {
        if let Ok(raw) = fs::read_to_string(repo_root.join(eslint_file)) {
            if eslint_file.ends_with(".json") {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if let Some(obj) = val.get("rules").and_then(|r| r.as_object()) {
                        for k in obj.keys() {
                            rules.insert(("eslint".to_string(), k.clone()));
                        }
                    }
                }
            } else {
                for line in raw.lines() {
                    if let Some((lhs, _)) = line.split_once(':') {
                        let clean = lhs.trim().trim_matches('"').trim_matches('\'');
                        if clean.contains('-')
                            && clean
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'/')
                        {
                            rules.insert(("eslint".to_string(), clean.to_string()));
                        }
                    }
                }
            }
        }
    }

    rules
}

fn collect_ruff_table(val: &toml::Value, rules: &mut BTreeSet<(String, String)>) {
    for tbl in [Some(val), val.get("lint")].into_iter().flatten() {
        for key in ["select", "extend-select"] {
            if let Some(arr) = tbl.get(key).and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(code) = item.as_str() {
                        if code.len() >= 2 {
                            rules.insert(("ruff".to_string(), code.to_string()));
                        }
                    }
                }
            }
        }
    }
}

/// Scans discovered instruction files in `repo_root` and validates references, fossilization,
/// actual linter rule overlaps, and line bloat (`>= 200` lines).
pub fn lint_context_files(
    repo_root: &Path,
    graph: &TarkikGraph,
    interner: &StringInterner,
) -> Result<ContextLintReport> {
    let files = discover_instruction_files(repo_root);
    let sym_index = build_graph_symbol_index(graph, interner);
    let has_symbols = !sym_index.is_empty();
    let skip_fossil = is_non_git_or_shallow(repo_root);
    let active_linter_rules = collect_configured_linter_rules(repo_root);

    let mut report = ContextLintReport {
        scanned_files: files.clone(),
        findings: Vec::new(),
        fossilization_skipped_shallow_or_nongit: skip_fossil,
    };

    for rel in files {
        let full = repo_root.join(&rel);
        let Ok(content) = fs::read_to_string(&full) else {
            continue;
        };
        let total_lines = content.lines().count();
        if total_lines >= CONTEXT_BLOAT_MIN_LINES {
            report.findings.push(ContextLintFinding {
                instruction_file: rel.clone(),
                line: 1,
                kind: ContextLintKind::ContextBloat,
                token: None,
                message: format!(
                    "Instruction file is {total_lines} lines (>= {CONTEXT_BLOAT_MIN_LINES}); split or compact to curb context bloat"
                ),
            });
        }

        let prose_lines = strip_markdown_fences(&content);
        let mut reported_rules = HashSet::new();
        for (line_no, line_txt) in prose_lines {
            for tok in extract_inline_backticks(line_txt) {
                match classify_backtick_token(tok) {
                    TokenClass::Path => {
                        if !path_token_exists(repo_root, tok) {
                            report.findings.push(ContextLintFinding {
                                instruction_file: rel.clone(),
                                line: line_no,
                                kind: ContextLintKind::BrokenPathRef,
                                token: Some(tok.to_string()),
                                message: format!("Referenced path '{tok}' does not exist"),
                            });
                        }
                    }
                    TokenClass::Symbol => {
                        if has_symbols {
                            let cands = normalize_symbol_lookup(tok);
                            if !cands.iter().any(|c| sym_index.contains(c)) {
                                report.findings.push(ContextLintFinding {
                                    instruction_file: rel.clone(),
                                    line: line_no,
                                    kind: ContextLintKind::BrokenSymbolRef,
                                    token: Some(tok.to_string()),
                                    message: format!(
                                        "Referenced symbol '{tok}' not found in graph"
                                    ),
                                });
                            }
                        }
                    }
                    TokenClass::Ignore => {}
                }
            }

            if !active_linter_rules.is_empty() {
                for (linter, rule) in &active_linter_rules {
                    if line_txt.contains(rule.as_str()) && reported_rules.insert(rule.clone()) {
                        report.findings.push(ContextLintFinding {
                            instruction_file: rel.clone(),
                            line: line_no,
                            kind: ContextLintKind::LinterRuleOverlap,
                            token: Some(rule.clone()),
                            message: format!(
                                "Rule '{rule}' is already enforced by {linter} configuration; omit from prose instructions"
                            ),
                        });
                    }
                }
            }
        }

        if !skip_fossil {
            if let Some(subsequent) = subsequent_commits_since_edit(repo_root, &rel) {
                if subsequent >= FOSSILIZATION_MIN_SUBSEQUENT_COMMITS {
                    report.findings.push(ContextLintFinding {
                        instruction_file: rel.clone(),
                        line: 1,
                        kind: ContextLintKind::FossilizedInstruction,
                        token: None,
                        message: format!(
                            "Instruction file untouched for {subsequent} subsequent commits (>= {FOSSILIZATION_MIN_SUBSEQUENT_COMMITS}); verify currency"
                        ),
                    });
                }
            }
        }
    }

    Ok(report)
}

/// Scoped `verify_diff` hook: runs `lint_context_files` ONLY when the working-tree diff
/// modifies an instruction file or deletes/renames a path referenced inside one.
pub fn evaluate_context_lint_on_diff(
    repo_root: &Path,
    modified_files: &[String],
    graph: &TarkikGraph,
    interner: &StringInterner,
) -> Result<Vec<ContextLintFinding>> {
    let instruction_files = discover_instruction_files(repo_root);
    if instruction_files.is_empty() {
        return Ok(Vec::new());
    }

    let inst_set: HashSet<&str> = instruction_files.iter().map(String::as_str).collect();
    let mod_norm: Vec<String> = modified_files
        .iter()
        .map(|s| s.replace('\\', "/"))
        .collect();

    let mut triggered = mod_norm.iter().any(|m| inst_set.contains(m.as_str()));
    if !triggered {
        // Also trigger if any modified path has disappeared (deleted/renamed) AND is cited in an instruction file.
        let missing_paths: Vec<&str> = mod_norm
            .iter()
            .filter(|m| !repo_root.join(m).exists())
            .map(String::as_str)
            .collect();
        if !missing_paths.is_empty() {
            'outer: for rel in &instruction_files {
                if let Ok(text) = fs::read_to_string(repo_root.join(rel)) {
                    for (_, line) in strip_markdown_fences(&text) {
                        for tok in extract_inline_backticks(line) {
                            if classify_backtick_token(tok) == TokenClass::Path
                                && missing_paths.iter().any(|mp| tok.contains(mp))
                            {
                                triggered = true;
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
    }

    if !triggered {
        return Ok(Vec::new());
    }

    Ok(lint_context_files(repo_root, graph, interner)?.findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{Confidence, FileId, Position, Span, SymbolId, SymbolKind, Visibility};
    use tarkik_graph::GraphNode;

    #[test]
    fn test_fenced_code_blocks_cli_flags_and_placeholders_produce_zero_false_positives() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("real.rs"), "pub fn valid_fn() {}\n").unwrap();
        fs::create_dir_all(dir.path().join(".cursor").join("rules")).unwrap();

        let agents_md = "\
# Guide\n\
Use `src/real.rs` and `valid_fn()`.\n\
Pass `--persist`, `RUST_LOG`, `<TARGET_DIR>`, `{id}`, `https://example.com/a/b.rs`, and `cargo check`.\n\
```rust\n\
// Inside fenced block: nonexistent paths and symbols must NEVER fail lint!\n\
// Check `src/fake_inside_fence.rs` and `bogus_symbol::missing()`\n\
```\n\
~~~\n\
`src/tilde_fence_fake.py`\n\
~~~\n";
        fs::write(dir.path().join("AGENTS.md"), agents_md).unwrap();
        fs::write(
            dir.path().join(".cursor").join("rules").join("rust.mdc"),
            "Always check `src/real.rs`.\n",
        )
        .unwrap();

        let interner = StringInterner::new();
        let mut graph = TarkikGraph::new();
        let s = interner.intern("valid_fn");
        graph.add_node(GraphNode::new(
            SymbolId::new(1),
            s,
            s,
            SymbolKind::Function,
            Visibility::Public,
            FileId::new(1),
            Span::new(Position::new(1, 1, 0), Position::new(1, 18, 18)),
            Confidence::Confirmed,
            false,
        ));

        let rep = lint_context_files(dir.path(), &graph, &interner).unwrap();
        assert_eq!(rep.scanned_files.len(), 2);
        assert!(
            rep.findings.is_empty(),
            "expected zero false positives, got {:?}",
            rep.findings
        );
        assert!(rep.fossilization_skipped_shallow_or_nongit);
    }

    #[test]
    fn test_broken_refs_linter_overlap_and_scoped_verify_diff_trigger() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "pub fn real_sym() {}\n").unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[lints.clippy]\nunwrap_used = \"deny\"\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("CLAUDE.md"),
            "Read `src/deleted_file.rs` and never trigger `unwrap_used` or `missing_mod::missing_fn()`.\n",
        )
        .unwrap();

        let interner = StringInterner::new();
        let mut graph = TarkikGraph::new();
        let s = interner.intern("real_sym");
        graph.add_node(GraphNode::new(
            SymbolId::new(1),
            s,
            s,
            SymbolKind::Function,
            Visibility::Public,
            FileId::new(1),
            Span::new(Position::new(1, 1, 0), Position::new(1, 18, 18)),
            Confidence::Confirmed,
            false,
        ));

        let rep = lint_context_files(dir.path(), &graph, &interner).unwrap();
        assert!(rep
            .findings
            .iter()
            .any(|f| f.kind == ContextLintKind::BrokenPathRef));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.kind == ContextLintKind::BrokenSymbolRef));
        assert!(rep
            .findings
            .iter()
            .any(|f| f.kind == ContextLintKind::LinterRuleOverlap
                && f.token.as_deref() == Some("unwrap_used")));

        // Modifying unrelated src/lib.rs does NOT trigger context-lint in verify_diff.
        let un_scoped = evaluate_context_lint_on_diff(
            dir.path(),
            &["src/lib.rs".to_string()],
            &graph,
            &interner,
        )
        .unwrap();
        assert!(un_scoped.is_empty());

        // Modifying CLAUDE.md DOES trigger context-lint in verify_diff.
        let scoped = evaluate_context_lint_on_diff(
            dir.path(),
            &["CLAUDE.md".to_string()],
            &graph,
            &interner,
        )
        .unwrap();
        assert!(!scoped.is_empty());
    }
}
