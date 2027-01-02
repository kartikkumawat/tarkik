//! Order 4 Static Guardrails:
//!
//! 1. **Codegen-vs-Source `@generated` / `DO NOT EDIT` Boundary:** Comment-anchored header
//!    detection across the first 15 non-empty lines of non-test/non-lockfile files. Always
//!    emits a `GeneratedFileEditWarning` when an edited file carries a generated header; emits a
//!    `GeneratedFrom` edge record strictly when the upstream schema exists on disk.
//! 2. **Literal-Key Config & Cargo Feature Parity:** Compares literal env/config lookups and
//!    `cfg!(feature = "...")` flags against `.env.example`, `.env.template`, `.env.sample`,
//!    `.tarkik/spec.toml`, and `Cargo.toml` `[features]` — strictly **excluding** `.env` / secrets.
//! 3. **Append-Only SQL / Django / Alembic Schema Migration Drift:** Detects dropped or renamed
//!    tables/columns from `ALTER TABLE ... DROP/RENAME COLUMN`, `CREATE TABLE` diffs, Django
//!    `RemoveField`/`RenameField`, and Alembic `op.drop_column`/`op.alter_column`, correlating
//!    against live SQL/code references and tagging `Confirmed` vs `Inferred`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tarkik_core::{Confidence, RelationshipKind};
use tarkik_semantic::is_standard_runtime_env;

/// Category of an Order 4 static guardrail finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailKind {
    /// Edited file carries a comment-anchored `@generated` / `DO NOT EDIT` banner.
    GeneratedFileEditWarning,
    /// Verified link from generated artifact to an existing upstream `.proto`/`.graphql`/spec file.
    GeneratedFromEdge,
    /// `cfg!(feature = "...")` or `#[cfg(feature = "...")]` references a feature undeclared in `Cargo.toml`.
    FeatureFlagMismatch,
    /// Literal config/env key lookup is missing from `.env.example`/`.env.template`/`.tarkik/spec.toml`.
    UndeclaredConfigKey,
    /// Migration or schema diff drops/renames a column or table still referenced in live queries/models.
    SchemaMigrationBreakage,
}

/// Deterministic guardrail finding emitted across `verify_diff`, `review-proof`, and `audit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardrailFinding {
    /// Classification of the guardrail finding.
    pub kind: GuardrailKind,
    /// Workspace-relative POSIX path of the offending or modified file.
    pub file_path: String,
    /// Optional 1-based line number where the finding applies.
    pub line: usize,
    /// Optional symbol, config key, feature name, or `table.column` target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Upstream schema path when a `GeneratedFrom` relationship exists on disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_path: Option<String>,
    /// Related graph relationship kind (`GeneratedFrom`, `UsesConfiguration`, `SchemaTouches`).
    pub relationship: RelationshipKind,
    /// Epistemic confidence (`Confirmed` vs `Inferred`).
    pub confidence: Confidence,
    /// Concise human-readable warning or error message.
    pub message: String,
}

impl GuardrailFinding {
    /// Returns `true` strictly for `Confirmed` destructive SQL/ORM schema breakages.
    pub fn is_confirmed_schema_breakage(&self) -> bool {
        self.kind == GuardrailKind::SchemaMigrationBreakage
            && self.confidence == Confidence::Confirmed
    }
}

fn is_skipped_generated_path(rel_path: &str) -> bool {
    let norm = rel_path.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    let fname = Path::new(&lower)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if matches!(
        fname,
        "cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "poetry.lock"
            | "guardrails.rs"
    ) {
        return true;
    }
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.contains("/fixtures/")
        || lower.contains("/__tests__/")
        || lower.ends_with(".lock")
        || lower.ends_with(".md")
}

fn is_comment_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('#')
        || trimmed.starts_with("--")
}

fn header_declares_generated(content: &str) -> Option<(usize, Option<String>)> {
    let mut non_empty = 0usize;
    let re_from = Regex::new(
        r"(?i)(?:from|source|schema|spec)\s*[:=]?\s*([A-Za-z0-9_./-]+\.(?:proto|graphql|gql|sql|ya?ml|json|openapi))\b",
    )
    .ok();

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        non_empty += 1;
        if non_empty > 15 {
            break;
        }
        // Stop before declarations so later string literals cannot masquerade as headers.
        if !is_comment_line(trimmed) {
            if trimmed.starts_with("fn ")
                || trimmed.starts_with("pub fn ")
                || trimmed.starts_with("struct ")
                || trimmed.starts_with("pub struct ")
                || trimmed.starts_with("def ")
                || trimmed.starts_with("class ")
                || trimmed.starts_with("export ")
            {
                break;
            }
            continue;
        }
        if trimmed.starts_with("//!") || trimmed.starts_with("///") {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let has_marker = (lower.contains("@generated") && !lower.contains("`@generated`"))
            || (lower.contains("do not edit") && !lower.contains("`do not edit`"));
        if has_marker {
            let upstream = re_from
                .as_ref()
                .and_then(|re| re.captures(trimmed))
                .and_then(|caps| caps.get(1))
                .map(|m| m.as_str().replace('\\', "/"));
            return Some((idx + 1, upstream));
        }
    }
    None
}

fn resolve_existing_upstream(
    repo_root: &Path,
    generated_rel: &str,
    hinted_upstream: Option<&str>,
) -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(hint) = hinted_upstream {
        candidates.push(hint.trim_start_matches("./").to_string());
    }
    if generated_rel.ends_with(".pb.rs") {
        candidates.push(generated_rel.trim_end_matches(".pb.rs").to_string() + ".proto");
    } else if generated_rel.ends_with("_pb2.py") {
        candidates.push(generated_rel.trim_end_matches("_pb2.py").to_string() + ".proto");
    } else if generated_rel.ends_with(".pb.ts") {
        candidates.push(generated_rel.trim_end_matches(".pb.ts").to_string() + ".proto");
    }

    let Ok(canon_root) = repo_root.canonicalize() else {
        return None;
    };
    for cand in candidates {
        let p = repo_root.join(&cand);
        if p.is_file() {
            if let Ok(canon) = p.canonicalize() {
                if canon.starts_with(&canon_root) {
                    return Some(cand.replace('\\', "/"));
                }
            }
        }
        // Fallback: search by filename when generated artifact sits under e.g. `src/gen/orders.pb.rs`
        if let Some(fname) = Path::new(&cand).file_name().and_then(|s| s.to_str()) {
            let proto_cand = repo_root.join("proto").join(fname);
            if proto_cand.is_file() {
                if let Ok(canon) = proto_cand.canonicalize() {
                    if canon.starts_with(&canon_root) {
                        return Some(format!("proto/{fname}"));
                    }
                }
            }
        }
    }
    None
}

/// Scans `modified_files` for comment-anchored `@generated` / `DO NOT EDIT` headers.
///
/// Always emits [`GuardrailKind::GeneratedFileEditWarning`] when an edited file carries a
/// generated banner — even if the upstream `.proto` / OpenAPI file wasn't resolved locally.
/// Emits [`GuardrailKind::GeneratedFromEdge`] strictly when `upstream_path` exists on disk.
pub fn scan_generated_file_edits(
    repo_root: &Path,
    modified_files: &[String],
) -> Vec<GuardrailFinding> {
    let mut out = Vec::new();
    for rel in modified_files {
        let norm = rel.replace('\\', "/");
        if is_skipped_generated_path(&norm) {
            continue;
        }
        let abs = repo_root.join(&norm);
        let Ok(content) = fs::read_to_string(&abs) else {
            continue;
        };
        if let Some((line, hinted)) = header_declares_generated(&content) {
            let upstream = resolve_existing_upstream(repo_root, &norm, hinted.as_deref());
            if let Some(ref up) = upstream {
                out.push(GuardrailFinding {
                    kind: GuardrailKind::GeneratedFromEdge,
                    file_path: norm.clone(),
                    line,
                    symbol: None,
                    upstream_path: Some(up.clone()),
                    relationship: RelationshipKind::GeneratedFrom,
                    confidence: Confidence::Confirmed,
                    message: format!("Generated artifact '{norm}' maps to upstream '{up}'."),
                });
            }
            let detail = match upstream {
                Some(ref up) => format!("Edit the upstream source '{up}' and regenerate instead of editing '{norm}' directly."),
                None => format!("File '{norm}' carries a comment-anchored @generated / DO NOT EDIT header; avoid hand-editing generated artifacts."),
            };
            out.push(GuardrailFinding {
                kind: GuardrailKind::GeneratedFileEditWarning,
                file_path: norm,
                line,
                symbol: None,
                upstream_path: upstream,
                relationship: RelationshipKind::GeneratedFrom,
                confidence: Confidence::Confirmed,
                message: detail,
            });
        }
    }
    out
}

fn is_safe_env_template(rel_path: &str) -> bool {
    let norm = rel_path.replace('\\', "/");
    let lower = Path::new(&norm)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".env.example" | ".env.template" | ".env.sample"
    )
}

fn collect_safe_config_and_feature_keys(
    repo_root: &Path,
) -> (HashSet<String>, bool, HashMap<String, HashSet<String>>) {
    let mut declared_env = HashSet::new();
    let mut has_template_manifest = false;
    let mut crate_features: HashMap<String, HashSet<String>> = HashMap::new();

    for name in [".env.example", ".env.template", ".env.sample"] {
        let p = repo_root.join(name);
        if is_safe_env_template(name) && p.is_file() {
            has_template_manifest = true;
            if let Ok(txt) = fs::read_to_string(&p) {
                for line in txt.lines() {
                    let t = line.trim();
                    if t.is_empty() || t.starts_with('#') {
                        continue;
                    }
                    let stripped = t.strip_prefix("export ").unwrap_or(t);
                    if let Some((k, _)) = stripped.split_once('=') {
                        let key = k.trim();
                        if !key.is_empty() {
                            declared_env.insert(key.to_string());
                        }
                    }
                }
            }
        }
    }

    let spec_path = repo_root.join(".tarkik").join("spec.toml");
    if spec_path.is_file() {
        if let Ok(txt) = fs::read_to_string(&spec_path) {
            if let Ok(val) = toml::from_str::<toml::Value>(&txt) {
                for section in ["env", "config"] {
                    if let Some(tbl) = val.get(section).and_then(|v| v.as_table()) {
                        has_template_manifest = true;
                        for k in tbl.keys() {
                            declared_env.insert(k.clone());
                        }
                    }
                }
                if let Some(arr) = val
                    .get("config")
                    .and_then(|v| v.get("declared_keys"))
                    .and_then(|v| v.as_array())
                {
                    has_template_manifest = true;
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            declared_env.insert(s.to_string());
                        }
                    }
                }
            }
        }
    }

    // Collect `[features]` from Cargo.toml manifests cleanly without scanning secrets.
    let mut dirs = vec![repo_root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let fname = entry.file_name();
            let name = fname.to_string_lossy();
            if p.is_dir() {
                if !matches!(
                    name.as_ref(),
                    "target" | ".git" | ".tarkik" | "node_modules" | ".venv" | "venv"
                ) {
                    dirs.push(p);
                }
            } else if name == "Cargo.toml" {
                if let Ok(txt) = fs::read_to_string(&p) {
                    if let Ok(val) = toml::from_str::<toml::Value>(&txt) {
                        if let Some(feats) = val.get("features").and_then(|v| v.as_table()) {
                            let crate_dir = p
                                .parent()
                                .and_then(|d| d.strip_prefix(repo_root).ok())
                                .map(|r| r.to_string_lossy().replace('\\', "/"))
                                .unwrap_or_default();
                            let set = crate_features.entry(crate_dir).or_default();
                            for k in feats.keys() {
                                set.insert(k.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    (declared_env, has_template_manifest, crate_features)
}

fn find_nearest_crate_features<'a>(
    rel_file: &str,
    crate_features: &'a HashMap<String, HashSet<String>>,
) -> Option<&'a HashSet<String>> {
    let mut cur = Path::new(rel_file).parent();
    while let Some(dir) = cur {
        let key = dir.to_string_lossy().replace('\\', "/");
        if let Some(feats) = crate_features.get(&key) {
            return Some(feats);
        }
        cur = dir.parent();
    }
    crate_features.get("")
}

/// Checks literal config/env keys and `cfg!(feature = "...")` flags on `modified_files`
/// against safe manifests (`.env.example`, `.env.template`, `.env.sample`, `.tarkik/spec.toml`,
/// and `Cargo.toml` `[features]`), never reading `.env`.
pub fn check_config_and_feature_parity(
    repo_root: &Path,
    modified_files: &[String],
) -> Vec<GuardrailFinding> {
    let (declared_env, has_template, crate_features) =
        collect_safe_config_and_feature_keys(repo_root);
    let re_rust_env =
        Regex::new(r#"(?:std::env::var|option_env!|env!)\(\s*"([A-Za-z_][A-Za-z0-9_]*)"\s*\)"#)
            .ok();
    let re_py_env = Regex::new(
        r#"(?:os\.environ(?:\.get)?|os\.getenv)\(\s*["']([A-Za-z_][A-Za-z0-9_]*)["']|os\.environ\[\s*["']([A-Za-z_][A-Za-z0-9_]*)["']\s*\]"#,
    )
    .ok();
    let re_js_env = Regex::new(r#"process\.env\.([A-Za-z_][A-Za-z0-9_]*)"#).ok();
    let re_cfg_feat = Regex::new(r#"cfg!?\(\s*feature\s*=\s*"([A-Za-z0-9_-]+)"\s*\)"#).ok();

    let mut out = Vec::new();
    for rel in modified_files {
        let norm = rel.replace('\\', "/");
        if norm.ends_with(".md") || norm.ends_with(".lock") {
            continue;
        }
        let abs = repo_root.join(&norm);
        let Ok(content) = fs::read_to_string(&abs) else {
            continue;
        };
        let nearest_feats = find_nearest_crate_features(&norm, &crate_features);

        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if is_comment_line(trimmed) {
                continue;
            }
            let line_no = idx + 1;

            if let Some(ref re) = re_cfg_feat {
                if let Some(feats) = nearest_feats {
                    for caps in re.captures_iter(line) {
                        if let Some(feat) = caps.get(1).map(|m| m.as_str()) {
                            if feat != "test" && !feats.contains(feat) {
                                out.push(GuardrailFinding {
                                    kind: GuardrailKind::FeatureFlagMismatch,
                                    file_path: norm.clone(),
                                    line: line_no,
                                    symbol: Some(feat.to_string()),
                                    upstream_path: None,
                                    relationship: RelationshipKind::UsesConfiguration,
                                    confidence: Confidence::Confirmed,
                                    message: format!(
                                        "Feature '{feat}' checked via cfg!(feature = \"{feat}\") is not declared in Cargo.toml [features]."
                                    ),
                                });
                            }
                        }
                    }
                }
            }

            if has_template {
                let mut found_keys = Vec::new();
                if let Some(ref re) = re_rust_env {
                    for c in re.captures_iter(line) {
                        if let Some(m) = c.get(1) {
                            found_keys.push(m.as_str().to_string());
                        }
                    }
                }
                if let Some(ref re) = re_py_env {
                    for c in re.captures_iter(line) {
                        if let Some(m) = c.get(1).or_else(|| c.get(2)) {
                            found_keys.push(m.as_str().to_string());
                        }
                    }
                }
                if let Some(ref re) = re_js_env {
                    for c in re.captures_iter(line) {
                        if let Some(m) = c.get(1) {
                            found_keys.push(m.as_str().to_string());
                        }
                    }
                }
                for key in found_keys {
                    if !is_standard_runtime_env(&key) && !declared_env.contains(&key) {
                        out.push(GuardrailFinding {
                            kind: GuardrailKind::UndeclaredConfigKey,
                            file_path: norm.clone(),
                            line: line_no,
                            symbol: Some(key.clone()),
                            upstream_path: None,
                            relationship: RelationshipKind::UsesConfiguration,
                            confidence: Confidence::Confirmed,
                            message: format!(
                                "Literal config key '{key}' is missing from .env.example/.env.template/.tarkik/spec.toml."
                            ),
                        });
                    }
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
struct DroppedColumnEvent {
    file_path: String,
    line: usize,
    table: String,
    column: String,
    kind_label: String,
}

fn normalize_ident(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`' | '[' | ']'))
        .to_ascii_lowercase()
}

fn extract_create_table_columns(sql: &str) -> HashMap<String, HashSet<String>> {
    let mut tables: HashMap<String, HashSet<String>> = HashMap::new();
    let re_tbl = Regex::new(
        r#"(?is)CREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+([A-Za-z0-9_."`\[\]]+)\s*\((.*?)\)\s*;"#,
    )
    .ok();
    let Some(re_tbl) = re_tbl else {
        return tables;
    };
    for caps in re_tbl.captures_iter(sql) {
        let Some(tbl_raw) = caps.get(1).map(|m| m.as_str()) else {
            continue;
        };
        let table = normalize_ident(tbl_raw.split('.').next_back().unwrap_or(tbl_raw));
        let body = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let cols = tables.entry(table).or_default();
        for item in body.split(',') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let upper = trimmed.to_ascii_uppercase();
            if upper.starts_with("PRIMARY KEY")
                || upper.starts_with("UNIQUE")
                || upper.starts_with("CONSTRAINT")
                || upper.starts_with("FOREIGN KEY")
                || upper.starts_with("CHECK")
            {
                continue;
            }
            if let Some(first) = trimmed.split_whitespace().next() {
                let col = normalize_ident(first);
                if !col.is_empty() {
                    cols.insert(col);
                }
            }
        }
    }
    tables
}

fn scan_migration_drop_events(
    repo_root: &Path,
    modified_files: &[String],
    before_contents: &HashMap<String, String>,
) -> Vec<DroppedColumnEvent> {
    let re_sql_drop = Regex::new(
        r#"(?i)ALTER\s+TABLE\s+(?:ONLY\s+)?([A-Za-z0-9_."`\[\]]+)\s+DROP\s+(?:COLUMN\s+(?:IF\s+EXISTS\s+)?)?([A-Za-z0-9_."`\[\]]+)"#,
    )
    .ok();
    let re_sql_rename = Regex::new(
        r#"(?i)ALTER\s+TABLE\s+(?:ONLY\s+)?([A-Za-z0-9_."`\[\]]+)\s+RENAME\s+(?:COLUMN\s+)?([A-Za-z0-9_."`\[\]]+)\s+TO\s+([A-Za-z0-9_."`\[\]]+)"#,
    )
    .ok();
    let re_django_rm = Regex::new(
        r#"(?is)migrations\.(?:RemoveField|RenameField)\(\s*model_name\s*=\s*["']([^"']+)["']\s*,\s*(?:name|old_name)\s*=\s*["']([^"']+)["']"#,
    )
    .ok();
    let re_alembic_drop =
        Regex::new(r#"(?is)op\.drop_column\(\s*["']([^"']+)["']\s*,\s*["']([^"']+)["']"#).ok();
    let re_alembic_rename = Regex::new(
        r#"(?is)op\.alter_column\(\s*["']([^"']+)["']\s*,\s*["']([^"']+)["'][^)]*new_column_name\s*="#,
    )
    .ok();

    let mut events = Vec::new();
    for rel in modified_files {
        let norm = rel.replace('\\', "/");
        let lower = norm.to_ascii_lowercase();
        if !(lower.ends_with(".sql") || lower.ends_with(".py")) {
            continue;
        }
        let abs = repo_root.join(&norm);
        let Ok(content) = fs::read_to_string(&abs) else {
            continue;
        };

        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            if let Some(ref re) = re_sql_drop {
                if let Some(c) = re.captures(line) {
                    let tbl = normalize_ident(
                        c.get(1)
                            .map_or("", |m| m.as_str())
                            .split('.')
                            .next_back()
                            .unwrap_or(""),
                    );
                    let col = normalize_ident(c.get(2).map_or("", |m| m.as_str()));
                    if !tbl.is_empty() && !col.is_empty() {
                        events.push(DroppedColumnEvent {
                            file_path: norm.clone(),
                            line: line_no,
                            table: tbl,
                            column: col,
                            kind_label: "DROP COLUMN".to_string(),
                        });
                    }
                }
            }
            if let Some(ref re) = re_sql_rename {
                if let Some(c) = re.captures(line) {
                    let tbl = normalize_ident(
                        c.get(1)
                            .map_or("", |m| m.as_str())
                            .split('.')
                            .next_back()
                            .unwrap_or(""),
                    );
                    let col = normalize_ident(c.get(2).map_or("", |m| m.as_str()));
                    if !tbl.is_empty() && !col.is_empty() {
                        events.push(DroppedColumnEvent {
                            file_path: norm.clone(),
                            line: line_no,
                            table: tbl,
                            column: col,
                            kind_label: "RENAME COLUMN".to_string(),
                        });
                    }
                }
            }
        }

        if lower.ends_with(".py") {
            for re in [&re_django_rm, &re_alembic_drop, &re_alembic_rename]
                .into_iter()
                .flatten()
            {
                for c in re.captures_iter(&content) {
                    let tbl = normalize_ident(c.get(1).map_or("", |m| m.as_str()));
                    let col = normalize_ident(c.get(2).map_or("", |m| m.as_str()));
                    let byte_off = c.get(0).map_or(0, |m| m.start());
                    let line_no = content[..byte_off].lines().count().max(1);
                    if !tbl.is_empty() && !col.is_empty() {
                        events.push(DroppedColumnEvent {
                            file_path: norm.clone(),
                            line: line_no,
                            table: tbl,
                            column: col,
                            kind_label: "ORM DROP/RENAME".to_string(),
                        });
                    }
                }
            }
        }

        if lower.ends_with(".sql") {
            if let Some(prev_sql) = before_contents.get(&norm) {
                let prev_tables = extract_create_table_columns(prev_sql);
                let next_tables = extract_create_table_columns(&content);
                for (tbl, prev_cols) in prev_tables {
                    if let Some(next_cols) = next_tables.get(&tbl) {
                        for col in prev_cols {
                            if !next_cols.contains(&col) {
                                events.push(DroppedColumnEvent {
                                    file_path: norm.clone(),
                                    line: 1,
                                    table: tbl.clone(),
                                    column: col,
                                    kind_label: "CREATE TABLE COLUMN REMOVED".to_string(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    events.sort_by(|a, b| {
        (
            a.file_path.as_str(),
            a.line,
            a.table.as_str(),
            a.column.as_str(),
            a.kind_label.as_str(),
        )
            .cmp(&(
                b.file_path.as_str(),
                b.line,
                b.table.as_str(),
                b.column.as_str(),
                b.kind_label.as_str(),
            ))
    });
    events
}

fn find_live_column_references(
    repo_root: &Path,
    table: &str,
    column: &str,
    skip_migration_file: &str,
) -> Option<(String, bool)> {
    let mut dirs = vec![repo_root.to_path_buf()];
    let mut fallback_hit: Option<String> = None;

    while let Some(dir) = dirs.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let sname = name.to_string_lossy();
            if p.is_dir() {
                if !matches!(
                    sname.as_ref(),
                    "target" | ".git" | ".tarkik" | "node_modules" | ".venv" | "venv"
                ) {
                    dirs.push(p);
                }
                continue;
            }
            let rel = p
                .strip_prefix(repo_root)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if rel == skip_migration_file || is_skipped_generated_path(&rel) {
                continue;
            }
            let lower = rel.to_ascii_lowercase();
            if !(lower.ends_with(".rs")
                || lower.ends_with(".py")
                || lower.ends_with(".ts")
                || lower.ends_with(".tsx")
                || lower.ends_with(".js")
                || lower.ends_with(".sql"))
            {
                continue;
            }
            if lower.contains("migrations/") && lower.ends_with(".sql") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&p) else {
                continue;
            };
            let text_lower = text.to_ascii_lowercase();
            if !text_lower.contains(column) {
                continue;
            }
            // Confirmed when both table and column (or qualified `table.column` / SQL statement mentioning table + column) appear in non-migration live code.
            let qualified = format!("{table}.{column}");
            if text_lower.contains(&qualified)
                || (text_lower.contains(table)
                    && (text_lower.contains("select ")
                        || text_lower.contains("where ")
                        || text_lower.contains("update ")
                        || text_lower.contains("insert ")
                        || text_lower.contains("from ")))
            {
                return Some((rel, true));
            }
            if fallback_hit.is_none() {
                fallback_hit = Some(rel);
            }
        }
    }

    fallback_hit.map(|r| (r, false))
}

/// Checks append-only migrations and schema diffs against live SQL queries and ORM models.
pub fn check_schema_migration_drift(
    repo_root: &Path,
    modified_files: &[String],
    before_contents: &HashMap<String, String>,
) -> Vec<GuardrailFinding> {
    let events = scan_migration_drop_events(repo_root, modified_files, before_contents);
    let mut out = Vec::new();
    for ev in events {
        let qualified = format!("{}.{}", ev.table, ev.column);
        match find_live_column_references(repo_root, &ev.table, &ev.column, &ev.file_path) {
            Some((caller_file, confirmed)) => {
                out.push(GuardrailFinding {
                    kind: GuardrailKind::SchemaMigrationBreakage,
                    file_path: ev.file_path,
                    line: ev.line,
                    symbol: Some(qualified.clone()),
                    upstream_path: Some(caller_file.clone()),
                    relationship: RelationshipKind::SchemaTouches,
                    confidence: if confirmed {
                        Confidence::Confirmed
                    } else {
                        Confidence::Inferred
                    },
                    message: format!(
                        "{} on '{qualified}' impacts live references in '{caller_file}'.",
                        ev.kind_label
                    ),
                });
            }
            None => {
                out.push(GuardrailFinding {
                    kind: GuardrailKind::SchemaMigrationBreakage,
                    file_path: ev.file_path,
                    line: ev.line,
                    symbol: Some(qualified.clone()),
                    upstream_path: None,
                    relationship: RelationshipKind::SchemaTouches,
                    confidence: Confidence::Inferred,
                    message: format!(
                        "{} on '{qualified}' removes/renames a schema column; verify external/dynamic readers.",
                        ev.kind_label
                    ),
                });
            }
        }
    }
    out
}

/// Runs all three Order 4 guardrails (`@generated`, config/feature parity, schema migration drift)
/// on `modified_files`.
pub fn evaluate_order4_guardrails(
    repo_root: &Path,
    modified_files: &[String],
    before_contents: &HashMap<String, String>,
) -> Vec<GuardrailFinding> {
    let mut findings = scan_generated_file_edits(repo_root, modified_files);
    findings.extend(check_config_and_feature_parity(repo_root, modified_files));
    findings.extend(check_schema_migration_drift(
        repo_root,
        modified_files,
        before_contents,
    ));
    findings.sort_by(|a, b| {
        a.file_path
            .cmp(&b.file_path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.symbol.cmp(&b.symbol))
    });
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_generated_header_warns_even_without_local_upstream_and_skips_self() {
        // Self-scan on guardrails.rs must produce zero false positives.
        let self_src = include_str!("guardrails.rs");
        assert!(
            header_declares_generated(self_src).is_none(),
            "guardrails.rs doc comments must not trigger generated header detection"
        );

        let dir = tempdir().unwrap();
        let gen_dir = dir.path().join("src").join("gen");
        let proto_dir = dir.path().join("proto");
        fs::create_dir_all(&gen_dir).unwrap();
        fs::create_dir_all(&proto_dir).unwrap();

        fs::write(
            proto_dir.join("orders.proto"),
            "message Order { string id = 1; }\n",
        )
        .unwrap();
        fs::write(
            gen_dir.join("orders.pb.rs"),
            "// @generated by protoc-gen-rust from proto/orders.proto\npub struct Order {}\n",
        )
        .unwrap();
        fs::write(
            gen_dir.join("orphan.pb.rs"),
            "// Code generated by tool. DO NOT EDIT.\npub struct Orphan {}\n",
        )
        .unwrap();

        let modified = vec![
            "src/gen/orders.pb.rs".to_string(),
            "src/gen/orphan.pb.rs".to_string(),
        ];
        let findings = scan_generated_file_edits(dir.path(), &modified);
        assert!(findings.iter().any(|f| {
            f.kind == GuardrailKind::GeneratedFromEdge
                && f.file_path == "src/gen/orders.pb.rs"
                && f.upstream_path.as_deref() == Some("proto/orders.proto")
        }));
        assert!(findings.iter().any(|f| {
            f.kind == GuardrailKind::GeneratedFileEditWarning
                && f.file_path == "src/gen/orders.pb.rs"
        }));
        // Missing upstream on disk must STILL emit GeneratedFileEditWarning, without GeneratedFromEdge.
        assert!(findings.iter().any(|f| {
            f.kind == GuardrailKind::GeneratedFileEditWarning
                && f.file_path == "src/gen/orphan.pb.rs"
                && f.upstream_path.is_none()
        }));
        assert!(!findings.iter().any(|f| {
            f.kind == GuardrailKind::GeneratedFromEdge && f.file_path == "src/gen/orphan.pb.rs"
        }));
    }

    #[test]
    fn test_config_and_feature_parity_ignores_dotenv_and_catches_missing_keys() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[features]\nfast_mode = []\n",
        )
        .unwrap();
        fs::write(dir.path().join(".env.example"), "DECLARED_KEY=ok\n").unwrap();
        // `.env` has SECRET_ONLY which MUST be ignored!
        fs::write(dir.path().join(".env"), "SECRET_ONLY=should_not_count\n").unwrap();
        fs::write(
            dir.path().join("src/lib.rs"),
            r#"
pub fn read_cfg() {
    let _ = std::env::var("DECLARED_KEY");
    let _ = std::env::var("SECRET_ONLY");
    if cfg!(feature = "nonexistent_feat") {
        println!("oops");
    }
}
"#,
        )
        .unwrap();

        let findings = check_config_and_feature_parity(dir.path(), &["src/lib.rs".to_string()]);
        assert!(findings.iter().any(|f| {
            f.kind == GuardrailKind::UndeclaredConfigKey
                && f.symbol.as_deref() == Some("SECRET_ONLY")
        }));
        assert!(!findings
            .iter()
            .any(|f| { f.symbol.as_deref() == Some("DECLARED_KEY") }));
        assert!(findings.iter().any(|f| {
            f.kind == GuardrailKind::FeatureFlagMismatch
                && f.symbol.as_deref() == Some("nonexistent_feat")
        }));
    }

    #[test]
    fn test_append_only_migration_drop_column_correlates_confirmed_live_query() {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("migrations")).unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(
            dir.path().join("migrations/001_init.sql"),
            "CREATE TABLE users (id INT PRIMARY KEY, email TEXT);\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("migrations/002_drop_email.sql"),
            "ALTER TABLE users DROP COLUMN email;\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("src/repo.rs"),
            r#"pub const Q: &str = "SELECT id, email FROM users WHERE email = $1";
"#,
        )
        .unwrap();

        let findings = check_schema_migration_drift(
            dir.path(),
            &["migrations/002_drop_email.sql".to_string()],
            &HashMap::new(),
        );
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, GuardrailKind::SchemaMigrationBreakage);
        assert_eq!(findings[0].confidence, Confidence::Confirmed);
        assert!(findings[0].is_confirmed_schema_breakage());
        assert_eq!(findings[0].symbol.as_deref(), Some("users.email"));
    }
}
