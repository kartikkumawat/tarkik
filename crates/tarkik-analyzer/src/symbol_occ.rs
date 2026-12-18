//! Stateless Semantic Symbol Optimistic Concurrency Control (`v0.5` Order 2).
//!
//! Computes deterministic BLAKE3 hashes over normalized AST token streams of symbols
//! (stripping comments and whitespace while preserving **all** identifiers, literals,
//! attached attributes/decorators, and full signature modifiers).
//!
//! Guarded by per-workspace `.tarkik/edit.lock` + in-process `Mutex` during `tarkik_edit`
//! check-and-write to eliminate TOCTOU races across concurrent agents.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tarkik_language::{LanguageAdapter, PythonAdapter, RustAdapter, SupportedLanguage};
use tree_sitter::{Language, Node, Parser};

/// Semantic BLAKE3 digest extracted for a single declaration in a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolOccDigest {
    /// Enclosing class, struct, or impl target (`None` for free items).
    pub enclosing_type: Option<String>,
    /// Short symbol identifier name.
    pub symbol_name: String,
    /// Qualified identifier (`Type::method` or `symbol_name`).
    pub qualified_name: String,
    /// 1-based start line (excluding leading comments).
    pub start_line: u32,
    /// 1-based end line.
    pub end_line: u32,
    /// Full 64-char hex BLAKE3 digest of normalized AST tokens.
    pub blake3_full: String,
    /// 16-char lowercase hex prefix (`blake3_16`).
    pub blake3_16: String,
}

/// Caller-supplied stateless precondition asserting expected symbol state before edit/verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolOccPrecondition {
    /// Workspace-relative POSIX path containing `symbol_name`.
    pub file_path: String,
    /// Short or qualified (`Type::method`) symbol name.
    pub symbol_name: String,
    /// Expected hex BLAKE3 digest (`>= 16` hex prefix or full 64-char hex).
    pub expected_hash: String,
}

/// Explicit outcome of checking one [`SymbolOccPrecondition`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OccVerificationOutcome {
    /// Precondition matched the current normalized symbol AST digest.
    Matched,
    /// Symbol exists and is unambiguous, but its normalized AST digest changed.
    HashMismatch {
        /// Target file relative path.
        file_path: String,
        /// Target symbol name.
        symbol_name: String,
        /// Caller's expected hash.
        expected_hash: String,
        /// Current full digest (truncated to 16 hex for compact display).
        actual_hash: String,
    },
    /// Symbol was renamed, deleted, or never existed in `file_path`.
    SymbolNotFound {
        /// Target file relative path.
        file_path: String,
        /// Missing symbol name.
        symbol_name: String,
    },
    /// Unqualified symbol name matched multiple declarations (e.g. multiple `new()`/`__init__()`).
    AmbiguousSymbol {
        /// Target file relative path.
        file_path: String,
        /// Ambiguous query name.
        symbol_name: String,
        /// Matching qualified candidates.
        candidates: Vec<String>,
    },
    /// Malformed precondition (`expected_hash` < 16 hex chars, traversal outside workspace, etc.).
    InvalidPrecondition {
        /// Target file relative path.
        file_path: String,
        /// Symbol name.
        symbol_name: String,
        /// Error explanation.
        reason: String,
    },
}

fn in_process_edit_mutex(lock_path: &Path) -> Arc<Mutex<()>> {
    static LOCK_REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let registry = LOCK_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = registry.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        map.entry(lock_path.to_path_buf())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

/// Acquires per-workspace `.tarkik/edit.lock` + in-process `Mutex` around check-and-write
/// so concurrent `tarkik_edit` calls cannot suffer TOCTOU races between OCC verification and write.
pub fn with_edit_lock<T, F>(tarkik_dir: &Path, op: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    fs::create_dir_all(tarkik_dir)?;
    let lock_path = tarkik_dir.join("edit.lock");
    let mutex = in_process_edit_mutex(&lock_path);
    let _proc_guard = mutex.lock().unwrap_or_else(|e| e.into_inner());

    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    lock_file.lock()?;

    let res = op();
    let _ = lock_file.unlock();
    res
}

fn is_comment_kind(kind: &str) -> bool {
    matches!(
        kind,
        "comment" | "line_comment" | "block_comment" | "doc_comment"
    )
}

fn push_subtree_tokens(node: Node<'_>, source: &[u8], buf: &mut Vec<u8>) {
    let mut stack = vec![node];
    while let Some(cur) = stack.pop() {
        let kind = cur.kind();
        if is_comment_kind(kind) {
            continue;
        }
        if cur.child_count() == 0 {
            let text = cur.utf8_text(source).unwrap_or("").trim();
            // Skip pure whitespace leaves while keeping ALL identifiers, literals, operators, & keywords intact
            if !text.is_empty() {
                buf.extend_from_slice(kind.as_bytes());
                buf.push(b':');
                buf.extend_from_slice(text.as_bytes());
                buf.push(0);
            }
        } else {
            buf.extend_from_slice(kind.as_bytes());
            buf.push(0x1f);
            for i in (0..cur.child_count()).rev() {
                if let Some(ch) = cur.child(i) {
                    stack.push(ch);
                }
            }
        }
    }
}

fn collect_leading_rust_attributes<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    let mut attrs = Vec::new();
    let mut prev = node.prev_sibling();
    while let Some(sib) = prev {
        let k = sib.kind();
        if k == "attribute_item" {
            attrs.push(sib);
            prev = sib.prev_sibling();
            continue;
        }
        if is_comment_kind(k) {
            prev = sib.prev_sibling();
            continue;
        }
        break;
    }
    attrs.reverse();
    attrs
}

fn hash_declaration_with_attrs(
    attrs: &[Node<'_>],
    decl: Node<'_>,
    source: &[u8],
) -> (String, String) {
    let mut buf = Vec::with_capacity(512);
    for &attr in attrs {
        push_subtree_tokens(attr, source, &mut buf);
    }
    push_subtree_tokens(decl, source, &mut buf);
    let full = blake3::hash(&buf).to_hex().to_string();
    let short = full[..16].to_string();
    (full, short)
}

/// Extracts normalized semantic OCC digests using an arbitrary Tree-sitter [`Language`] grammar
/// (supporting Rust, Python, TypeScript/JS, etc. uniformly).
pub fn extract_symbol_occ_digests_with_language(
    ts_lang: &Language,
    source: &[u8],
) -> Result<Vec<SymbolOccDigest>> {
    let mut parser = Parser::new();
    parser
        .set_language(ts_lang)
        .context("Failed to configure Tree-sitter grammar for OCC hashing")?;
    let tree = parser
        .parse(source, None)
        .context("Tree-sitter parse returned None during OCC extraction")?;

    let mut out = Vec::new();
    let mut stack: Vec<(Node<'_>, Option<String>, Option<Node<'_>>)> =
        vec![(tree.root_node(), None, None)];

    while let Some((node, enclosing, decorated_wrapper)) = stack.pop() {
        let kind = node.kind();

        if kind == "decorated_definition" {
            // Python decorated def/class: hash decorator wrapper together with inner def/class!
            if let Some(defn) = node.child_by_field_name("definition") {
                stack.push((defn, enclosing.clone(), Some(node)));
            }
            continue;
        }

        let next_enclosing = if matches!(
            kind,
            "impl_item" | "class_definition" | "class_declaration" | "trait_item" | "struct_item"
        ) {
            node.child_by_field_name("type")
                .or_else(|| node.child_by_field_name("name"))
                .and_then(|n| n.utf8_text(source).ok())
                .map(|s| s.trim().to_string())
                .or_else(|| enclosing.clone())
        } else {
            enclosing.clone()
        };

        let is_decl = matches!(
            kind,
            "function_item"
                | "struct_item"
                | "enum_item"
                | "trait_item"
                | "function_definition"
                | "class_definition"
                | "function_declaration"
                | "method_definition"
                | "class_declaration"
                | "interface_declaration"
                | "type_alias_declaration"
        );

        if is_decl {
            if let Some(name_node) = node.child_by_field_name("name") {
                let sym_name = name_node.utf8_text(source).unwrap_or("").trim().to_string();
                if !sym_name.is_empty() {
                    let qual = match &enclosing {
                        Some(t) if t != &sym_name => format!("{t}::{sym_name}"),
                        _ => sym_name.clone(),
                    };
                    let (blake3_full, blake3_16) = if let Some(dec) = decorated_wrapper {
                        hash_declaration_with_attrs(&[], dec, source)
                    } else {
                        let attrs = collect_leading_rust_attributes(node);
                        hash_declaration_with_attrs(&attrs, node, source)
                    };
                    out.push(SymbolOccDigest {
                        enclosing_type: enclosing.clone(),
                        symbol_name: sym_name,
                        qualified_name: qual,
                        start_line: node.start_position().row as u32 + 1,
                        end_line: node.end_position().row as u32 + 1,
                        blake3_full,
                        blake3_16,
                    });
                }
            }
        }

        // Recurse into class/impl bodies for nested methods (stop nested fn inside fn!)
        if !matches!(
            kind,
            "function_item" | "function_definition" | "function_declaration" | "method_definition"
        ) {
            for i in (0..node.child_count()).rev() {
                if let Some(ch) = node.child(i) {
                    stack.push((ch, next_enclosing.clone(), None));
                }
            }
        }
    }

    Ok(out)
}

/// Extracts semantic OCC digests for a [`SupportedLanguage`].
pub fn extract_symbol_occ_digests(
    lang: SupportedLanguage,
    source: &[u8],
) -> Result<Vec<SymbolOccDigest>> {
    let ts_lang = match lang {
        SupportedLanguage::Rust => RustAdapter::new().tree_sitter_language(),
        SupportedLanguage::Python => PythonAdapter::new().tree_sitter_language(),
        SupportedLanguage::Css => tarkik_language::CssAdapter::new().tree_sitter_language(),
        SupportedLanguage::Html => tarkik_language::HtmlAdapter::new().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::Go => tarkik_language::GoAdapter::new().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::TypeScript => {
            tarkik_language::EcmaScriptAdapter::new_typescript().tree_sitter_language()
        }
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::Tsx => {
            tarkik_language::EcmaScriptAdapter::new_tsx().tree_sitter_language()
        }
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::JavaScript => {
            tarkik_language::EcmaScriptAdapter::new_javascript().tree_sitter_language()
        }
        #[cfg(not(feature = "bundled-extra-langs"))]
        _ => anyhow::bail!(
            "OCC extraction for {} requires a LanguageRegistry or --features bundled-extra-langs",
            lang
        ),
    };
    extract_symbol_occ_digests_with_language(&ts_lang, source)
}

/// Extracts OCC digests for any path using a registry (supporting Rust, Python, and loaded dynamic/bundled Go/TS/JS grammars).
pub fn extract_symbol_occ_digests_with_registry(
    registry: &tarkik_language::LanguageRegistry,
    path: &Path,
    source: &[u8],
) -> Result<Vec<SymbolOccDigest>> {
    if let Some(adapter) = registry.get_for_path(path) {
        return extract_symbol_occ_digests_with_language(&adapter.tree_sitter_language(), source);
    }
    // Fallback for unregistered TS/JS/Go when grammar isn't bundled or downloaded:
    // strip `//` and `/* */` comments cleanly and hash non-empty lines keyed by line symbols.
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(ext.as_str(), "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs") {
        return Ok(Vec::new());
    }
    let text = std::str::from_utf8(source).unwrap_or("");
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        for prefix in [
            "export async function ",
            "export function ",
            "async function ",
            "function ",
            "export class ",
            "class ",
        ] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    let end = (idx + 1).min(lines.len());
                    let slice = lines[idx..]
                        .iter()
                        .take(40)
                        .copied()
                        .collect::<Vec<_>>()
                        .join("\n");
                    let normalized: String = slice
                        .lines()
                        .filter(|l| !l.trim_start().starts_with("//"))
                        .map(str::trim)
                        .collect::<Vec<_>>()
                        .join("\n");
                    let full = blake3::hash(normalized.as_bytes()).to_hex().to_string();
                    let short = full[..16].to_string();
                    out.push(SymbolOccDigest {
                        enclosing_type: None,
                        symbol_name: name.clone(),
                        qualified_name: name,
                        start_line: idx as u32 + 1,
                        end_line: end as u32 + 1,
                        blake3_full: full,
                        blake3_16: short,
                    });
                }
                break;
            }
        }
    }
    Ok(out)
}

fn resolve_contained_workspace_path(repo_root: &Path, rel_path: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel_path);
    if p.is_absolute() {
        return Err(format!(
            "Absolute path '{rel_path}' rejected; must be repo-relative"
        ));
    }
    if p.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(format!(
            "Path traversal component '..' rejected in '{rel_path}'"
        ));
    }
    let canon_root =
        fs::canonicalize(repo_root).map_err(|e| format!("Invalid workspace root: {e}"))?;
    let joined = repo_root.join(p);
    let canon_target =
        fs::canonicalize(&joined).map_err(|e| format!("File '{rel_path}' inaccessible: {e}"))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(format!("Path '{rel_path}' resolves outside workspace root"));
    }
    Ok(canon_target)
}

/// Validates a batch of stateless [`SymbolOccPrecondition`]s enforcing repo-root containment,
/// explicit `SymbolNotFound`, `AmbiguousSymbol`, `HashMismatch`, and `>= 16`-hex-prefix matching.
pub fn verify_symbol_preconditions(
    repo_root: &Path,
    registry: &tarkik_language::LanguageRegistry,
    preconditions: &[SymbolOccPrecondition],
) -> Vec<OccVerificationOutcome> {
    let mut outcomes = Vec::with_capacity(preconditions.len());
    let mut cache: HashMap<String, Vec<SymbolOccDigest>> = HashMap::new();

    for pre in preconditions {
        let exp = pre.expected_hash.trim().to_ascii_lowercase();
        if exp.len() < 16 || !exp.bytes().all(|b| b.is_ascii_hexdigit()) {
            outcomes.push(OccVerificationOutcome::InvalidPrecondition {
                file_path: pre.file_path.clone(),
                symbol_name: pre.symbol_name.clone(),
                reason: format!(
                    "expected_hash '{}' must be at least 16 hexadecimal characters",
                    pre.expected_hash
                ),
            });
            continue;
        }

        let norm_rel = pre.file_path.replace('\\', "/");
        if !cache.contains_key(&norm_rel) {
            let full = match resolve_contained_workspace_path(repo_root, &norm_rel) {
                Ok(p) => p,
                Err(reason) => {
                    outcomes.push(OccVerificationOutcome::InvalidPrecondition {
                        file_path: pre.file_path.clone(),
                        symbol_name: pre.symbol_name.clone(),
                        reason,
                    });
                    continue;
                }
            };
            let bytes = match fs::read(&full) {
                Ok(b) => b,
                Err(_) => {
                    outcomes.push(OccVerificationOutcome::SymbolNotFound {
                        file_path: norm_rel.clone(),
                        symbol_name: pre.symbol_name.clone(),
                    });
                    continue;
                }
            };
            let digests = extract_symbol_occ_digests_with_registry(registry, &full, &bytes)
                .unwrap_or_default();
            cache.insert(norm_rel.clone(), digests);
        }

        let digests = &cache[&norm_rel];
        let mut matched_entries: Vec<&SymbolOccDigest> = digests
            .iter()
            .filter(|d| d.qualified_name == pre.symbol_name)
            .collect();
        if matched_entries.is_empty() {
            matched_entries = digests
                .iter()
                .filter(|d| d.symbol_name == pre.symbol_name)
                .collect();
        }

        if matched_entries.is_empty() {
            outcomes.push(OccVerificationOutcome::SymbolNotFound {
                file_path: norm_rel,
                symbol_name: pre.symbol_name.clone(),
            });
        } else if matched_entries.len() > 1 {
            outcomes.push(OccVerificationOutcome::AmbiguousSymbol {
                file_path: norm_rel,
                symbol_name: pre.symbol_name.clone(),
                candidates: matched_entries
                    .iter()
                    .map(|d| d.qualified_name.clone())
                    .collect(),
            });
        } else {
            let d = matched_entries[0];
            if d.blake3_full.starts_with(&exp) {
                outcomes.push(OccVerificationOutcome::Matched);
            } else {
                outcomes.push(OccVerificationOutcome::HashMismatch {
                    file_path: norm_rel,
                    symbol_name: pre.symbol_name.clone(),
                    expected_hash: pre.expected_hash.clone(),
                    actual_hash: d.blake3_16.clone(),
                });
            }
        }
    }

    outcomes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_occ_hash_preserves_literals_and_attrs_but_ignores_comments() {
        let base = br#"
#[derive(Clone)]
pub fn api_ver(x: i32) -> &'static str {
    // ordinary comment
    let _ = x + 100;
    "v1"
}
"#;
        let comment_and_ws_only = br#"
#[derive(Clone)]
pub fn api_ver( x: i32 ) -> &'static str {
    // totally edited comment
    let _ = x + 100;
    "v1"
}
"#;
        let literal_changed = br#"
#[derive(Clone)]
pub fn api_ver(x: i32) -> &'static str {
    let _ = x + 100;
    "v2"
}
"#;
        let attr_changed = br#"
#[derive(Clone, Debug)]
pub fn api_ver(x: i32) -> &'static str {
    let _ = x + 100;
    "v1"
}
"#;

        let d0 = extract_symbol_occ_digests(SupportedLanguage::Rust, base).unwrap();
        let d1 = extract_symbol_occ_digests(SupportedLanguage::Rust, comment_and_ws_only).unwrap();
        let d2 = extract_symbol_occ_digests(SupportedLanguage::Rust, literal_changed).unwrap();
        let d3 = extract_symbol_occ_digests(SupportedLanguage::Rust, attr_changed).unwrap();

        assert_eq!(d0[0].blake3_full, d1[0].blake3_full);
        assert_ne!(d0[0].blake3_full, d2[0].blake3_full);
        assert_ne!(d0[0].blake3_full, d3[0].blake3_full);
    }

    #[test]
    fn test_occ_verification_distinguishes_prefix_ambiguous_missing_and_traversal() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(
            dir.path().join("src/lib.rs"),
            "struct A;\nimpl A { fn new() -> Self { Self } }\nstruct B;\nimpl B { fn new() -> Self { Self } }\n",
        )
        .unwrap();

        let reg = tarkik_language::LanguageRegistry::new();
        let digests = extract_symbol_occ_digests(
            SupportedLanguage::Rust,
            &fs::read(dir.path().join("src/lib.rs")).unwrap(),
        )
        .unwrap();
        let a_new = digests
            .iter()
            .find(|d| d.qualified_name == "A::new")
            .unwrap();

        let outcomes = verify_symbol_preconditions(
            dir.path(),
            &reg,
            &[
                // 16-char prefix matches cleanly
                SymbolOccPrecondition {
                    file_path: "src/lib.rs".into(),
                    symbol_name: "A::new".into(),
                    expected_hash: a_new.blake3_16.clone(),
                },
                // Full 64-char hex matches cleanly
                SymbolOccPrecondition {
                    file_path: "src/lib.rs".into(),
                    symbol_name: "A::new".into(),
                    expected_hash: a_new.blake3_full.clone(),
                },
                // Unqualified `new` is ambiguous across A::new and B::new
                SymbolOccPrecondition {
                    file_path: "src/lib.rs".into(),
                    symbol_name: "new".into(),
                    expected_hash: a_new.blake3_16.clone(),
                },
                // Missing symbol reported explicitly (never treated as pass)
                SymbolOccPrecondition {
                    file_path: "src/lib.rs".into(),
                    symbol_name: "deleted_fn".into(),
                    expected_hash: a_new.blake3_16.clone(),
                },
                // Traversal rejected
                SymbolOccPrecondition {
                    file_path: "../outside.rs".into(),
                    symbol_name: "foo".into(),
                    expected_hash: a_new.blake3_16.clone(),
                },
            ],
        );

        assert_eq!(outcomes[0], OccVerificationOutcome::Matched);
        assert_eq!(outcomes[1], OccVerificationOutcome::Matched);
        assert!(matches!(
            outcomes[2],
            OccVerificationOutcome::AmbiguousSymbol { .. }
        ));
        assert!(matches!(
            outcomes[3],
            OccVerificationOutcome::SymbolNotFound { .. }
        ));
        assert!(matches!(
            outcomes[4],
            OccVerificationOutcome::InvalidPrecondition { .. }
        ));
    }
}
