//! Shared workspace diff hashing and `.tarkik/spec.toml` boundary gate.
//!
//! Provides:
//! - [`compute_workspace_diff_hash`]: deterministic 64-char BLAKE3 hex hash over
//!   modified and untracked non-ignored files in the workspace.
//! - [`SpecConfig`] / [`SpecCheck`]: TOML parser for optional `.tarkik/spec.toml`.
//! - [`SpecConfig::validate_changed_paths`]: boundary enforcement for `allowed_paths`,
//!   `forbidden_paths`, and `immutable_tests`.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};

use crate::error::StorageResult;

/// Recorded execution result of a `.tarkik/spec.toml` acceptance check for a diff hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecCheckRun {
    /// Deterministic 64-char BLAKE3 hex hash of the workspace diff.
    pub diff_hash: String,
    /// Check name from `.tarkik/spec.toml`.
    pub check_name: String,
    /// Process exit code (`0` indicates passing).
    pub exit_code: i32,
    /// Unix epoch timestamp (seconds) when the check was recorded.
    pub timestamp_unix: i64,
}

/// Single acceptance check entry in `.tarkik/spec.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecCheck {
    /// Human-readable check name (keyed in `spec_check_runs.check_name`).
    pub name: String,
    /// Argv array to execute (e.g. `["cargo", "test", "--offline"]`).
    pub cmd: Vec<String>,
}

/// Optional `.tarkik/spec.toml` boundary and acceptance specification.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpecConfig {
    /// Glob or prefix patterns of paths allowed to be modified.
    /// When non-empty, every changed file must match at least one pattern.
    pub allowed_paths: Vec<String>,
    /// Glob or prefix patterns of paths forbidden from modification.
    pub forbidden_paths: Vec<String>,
    /// Glob or prefix patterns of immutable test files that must not be modified.
    pub immutable_tests: Vec<String>,
    /// Acceptance checks that must pass (`exit_code == 0`) for the current `diff_hash`.
    pub acceptance_checks: Vec<SpecCheck>,
}

/// Kind of `.tarkik/spec.toml` boundary violation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecViolationKind {
    /// Changed file is not matched by any pattern in `allowed_paths`.
    OutsideAllowedPaths,
    /// Changed file matches a pattern in `forbidden_paths`.
    ForbiddenPath,
    /// Changed file matches a pattern in `immutable_tests`.
    ImmutableTestModified,
}

/// A single boundary violation detected against `.tarkik/spec.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecBoundaryViolation {
    /// Normalized relative path of the offending file.
    pub file_path: String,
    /// Violation category.
    pub kind: SpecViolationKind,
    /// Human-readable explanation.
    pub message: String,
}

impl SpecConfig {
    /// Loads and parses `<repo_root>/.tarkik/spec.toml` if present.
    ///
    /// Returns `Ok(None)` when `.tarkik/spec.toml` does not exist.
    pub fn load_from_repo(repo_root: &Path) -> StorageResult<Option<Self>> {
        let spec_path = repo_root.join(".tarkik").join("spec.toml");
        if !spec_path.is_file() {
            return Ok(None);
        }
        let content = std::fs::read_to_string(&spec_path)?;
        let cfg = Self::parse_toml(&content)?;
        Ok(Some(cfg))
    }

    /// Parses a `.tarkik/spec.toml` document from a TOML string.
    pub fn parse_toml(content: &str) -> StorageResult<Self> {
        Ok(toml::from_str(content)?)
    }

    /// Validates `changed_paths` against `allowed_paths`, `forbidden_paths`, and `immutable_tests`.
    pub fn validate_changed_paths(&self, changed_paths: &[String]) -> Vec<SpecBoundaryViolation> {
        let mut violations = Vec::new();
        for raw_path in changed_paths {
            let norm = normalize_rel_path(raw_path);
            if norm.is_empty() {
                continue;
            }
            if !self.allowed_paths.is_empty()
                && !self
                    .allowed_paths
                    .iter()
                    .any(|pat| pattern_matches(pat, &norm))
            {
                violations.push(SpecBoundaryViolation {
                    file_path: norm.clone(),
                    kind: SpecViolationKind::OutsideAllowedPaths,
                    message: format!("'{norm}' is outside .tarkik/spec.toml allowed_paths"),
                });
            }
            if self
                .forbidden_paths
                .iter()
                .any(|pat| pattern_matches(pat, &norm))
            {
                violations.push(SpecBoundaryViolation {
                    file_path: norm.clone(),
                    kind: SpecViolationKind::ForbiddenPath,
                    message: format!("'{norm}' matches .tarkik/spec.toml forbidden_paths"),
                });
            }
            if self
                .immutable_tests
                .iter()
                .any(|pat| pattern_matches(pat, &norm))
            {
                violations.push(SpecBoundaryViolation {
                    file_path: norm.clone(),
                    kind: SpecViolationKind::ImmutableTestModified,
                    message: format!("'{norm}' is protected by .tarkik/spec.toml immutable_tests"),
                });
            }
        }
        violations
    }
}

/// Normalizes a relative path to forward-slash form without leading `./`.
pub fn normalize_rel_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    replaced.strip_prefix("./").unwrap_or(&replaced).to_string()
}

/// Returns `true` for Tarkik runtime state files under `.tarkik/` (SQLite DB, WAL/SHM, audit log,
/// snapshots) that must not perturb `compute_workspace_diff_hash` when written during checks.
fn is_tarkik_runtime_artifact(norm_rel: &str) -> bool {
    if norm_rel == ".git" || norm_rel.starts_with(".git/") {
        return true;
    }
    if let Some(rest) = norm_rel.strip_prefix(".tarkik/") {
        return rest.starts_with("tarkik.db")
            || rest.starts_with("audit.jsonl")
            || rest.starts_with("snapshots/");
    }
    false
}

/// Computes a deterministic 64-char BLAKE3 hex hash over all modified and untracked non-ignored
/// files in `repo_root`.
///
/// Uses `git status --porcelain=v1 -z -uall` when `repo_root` is inside a git repository,
/// falling back to `ignore::WalkBuilder` in non-git directories.
pub fn compute_workspace_diff_hash(repo_root: &Path) -> StorageResult<String> {
    let entries = if let Some(git_paths) = collect_git_changed_paths(repo_root) {
        git_paths
    } else {
        collect_walkbuilder_paths(repo_root)?
    };

    // BTreeMap guarantees deterministic lexicographical ordering by normalized relative path.
    let mut hashed_entries: BTreeMap<String, Option<[u8; 32]>> = BTreeMap::new();
    for raw_rel in entries {
        let norm = normalize_rel_path(&raw_rel);
        if norm.is_empty() || is_tarkik_runtime_artifact(&norm) {
            continue;
        }
        let full = repo_root.join(&norm);
        let file_hash = if full.is_file() {
            let bytes = std::fs::read(&full)?;
            Some(*blake3::hash(&bytes).as_bytes())
        } else {
            None
        };
        hashed_entries.insert(norm, file_hash);
    }

    let mut hasher = blake3::Hasher::new();
    for (rel, file_hash) in hashed_entries {
        hasher.update(rel.as_bytes());
        hasher.update(&[0u8]);
        match file_hash {
            Some(bytes) => {
                hasher.update(b"F");
                hasher.update(&bytes);
            }
            None => {
                hasher.update(b"D");
            }
        }
        hasher.update(&[0u8]);
    }

    Ok(hasher.finalize().to_hex().to_string())
}

fn collect_git_changed_paths(repo_root: &Path) -> Option<Vec<String>> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args([
            "-c",
            "core.quotePath=false",
            "status",
            "--porcelain=v1",
            "-z",
            "-uall",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }

    let mut paths = Vec::new();
    let mut iter = out.stdout.split(|&b| b == 0).filter(|s| !s.is_empty());
    while let Some(rec) = iter.next() {
        if rec.len() < 4 {
            continue;
        }
        let x = rec[0];
        let y = rec[1];
        let path_bytes = &rec[3..];
        let path = String::from_utf8_lossy(path_bytes).to_string();
        paths.push(path);
        // Rename/copy records emit an extra NUL-terminated original path that must be consumed.
        if x == b'R' || x == b'C' || y == b'R' || y == b'C' {
            let _ = iter.next();
        }
    }
    Some(paths)
}

fn collect_walkbuilder_paths(repo_root: &Path) -> StorageResult<Vec<String>> {
    let mut paths = Vec::new();
    let walker = WalkBuilder::new(repo_root)
        .hidden(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();

    for entry in walker {
        let Ok(entry) = entry else {
            continue;
        };
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(repo_root) {
            paths.push(normalize_rel_path(&rel.to_string_lossy()));
        }
    }
    Ok(paths)
}

/// Matches a normalized relative path against a `.tarkik/spec.toml` pattern.
///
/// Supports exact paths, directory prefixes (`dir/` or `dir`), and globs (`*`, `**`, `?`).
fn pattern_matches(raw_pattern: &str, norm_path: &str) -> bool {
    let pat = normalize_rel_path(raw_pattern);
    if pat.is_empty() {
        return false;
    }
    if !pat.contains('*') && !pat.contains('?') {
        if let Some(dir_prefix) = pat.strip_suffix('/') {
            return norm_path == dir_prefix || norm_path.starts_with(&pat);
        }
        return norm_path == pat || norm_path.starts_with(&format!("{pat}/"));
    }
    glob_match(pat.as_bytes(), norm_path.as_bytes())
}

fn glob_match(pat: &[u8], text: &[u8]) -> bool {
    let mut p = 0;
    let mut t = 0;
    let mut star_p: Option<usize> = None;
    let mut star_t = 0;
    let mut star_is_double = false;

    while t < text.len() {
        if p + 1 < pat.len() && pat[p] == b'*' && pat[p + 1] == b'*' {
            // Collapse consecutive `*` and optional following `/`
            while p < pat.len() && pat[p] == b'*' {
                p += 1;
            }
            if p < pat.len() && pat[p] == b'/' {
                p += 1;
            }
            star_p = Some(p);
            star_t = t;
            star_is_double = true;
        } else if p < pat.len() && pat[p] == b'*' {
            p += 1;
            star_p = Some(p);
            star_t = t;
            star_is_double = false;
        } else if p < pat.len() && (pat[p] == b'?' && text[t] != b'/' || pat[p] == text[t]) {
            p += 1;
            t += 1;
        } else if let Some(sp) = star_p {
            if !star_is_double && text[star_t] == b'/' {
                return false;
            }
            star_t += 1;
            t = star_t;
            p = sp;
        } else {
            return false;
        }
    }

    while p < pat.len() && (pat[p] == b'*' || pat[p] == b'/') {
        if pat[p] == b'/' && !star_is_double {
            break;
        }
        p += 1;
    }
    p == pat.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StorageEngine;

    #[test]
    fn test_compute_workspace_diff_hash_determinism_git_modified_and_untracked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        // Initialize a git repository with one committed file
        let init = Command::new("git")
            .current_dir(root)
            .args(["init"])
            .output()
            .unwrap();
        assert!(init.status.success(), "git init failed");
        Command::new("git")
            .current_dir(root)
            .args(["config", "user.email", "test@tarkik.dev"])
            .output()
            .unwrap();
        Command::new("git")
            .current_dir(root)
            .args(["config", "user.name", "Tarkik Test"])
            .output()
            .unwrap();

        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "pub fn a() -> i32 { 1 }\n").unwrap();
        std::fs::write(root.join(".gitignore"), "ignored.txt\n").unwrap();

        Command::new("git")
            .current_dir(root)
            .args(["add", "."])
            .output()
            .unwrap();
        let commit = Command::new("git")
            .current_dir(root)
            .args(["commit", "-m", "init"])
            .output()
            .unwrap();
        assert!(commit.status.success(), "git commit failed");

        let clean_hash = compute_workspace_diff_hash(root).unwrap();
        assert_eq!(clean_hash.len(), 64);

        // Ignored file must not change the diff hash
        std::fs::write(root.join("ignored.txt"), "secret\n").unwrap();
        assert_eq!(compute_workspace_diff_hash(root).unwrap(), clean_hash);

        // Modify tracked file + add untracked file
        std::fs::write(root.join("src/a.rs"), "pub fn a() -> i32 { 2 }\n").unwrap();
        std::fs::write(root.join("src/b.rs"), "pub fn b() -> i32 { 3 }\n").unwrap();

        let dirty_hash_1 = compute_workspace_diff_hash(root).unwrap();
        let dirty_hash_2 = compute_workspace_diff_hash(root).unwrap();
        assert_eq!(dirty_hash_1.len(), 64);
        assert_eq!(dirty_hash_1, dirty_hash_2);
        assert_ne!(dirty_hash_1, clean_hash);

        // Changing untracked file content changes the diff hash
        std::fs::write(root.join("src/b.rs"), "pub fn b() -> i32 { 4 }\n").unwrap();
        let dirty_hash_3 = compute_workspace_diff_hash(root).unwrap();
        assert_ne!(dirty_hash_3, dirty_hash_1);
    }

    #[test]
    fn test_compute_workspace_diff_hash_walkbuilder_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn x() {}\n").unwrap();

        let h1 = compute_workspace_diff_hash(root).unwrap();
        let h2 = compute_workspace_diff_hash(root).unwrap();
        assert_eq!(h1.len(), 64);
        assert_eq!(h1, h2);

        std::fs::write(root.join("src/lib.rs"), "pub fn x() { let _ = 1; }\n").unwrap();
        let h3 = compute_workspace_diff_hash(root).unwrap();
        assert_ne!(h1, h3);
    }

    #[test]
    fn test_spec_check_runs_persistence_and_stale_after_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub fn ok() -> bool { true }\n").unwrap();

        let db_path = root.join(".tarkik").join("tarkik.db");
        let storage = StorageEngine::open(&db_path).unwrap();

        let diff_hash = compute_workspace_diff_hash(root).unwrap();
        storage
            .record_spec_check_run(&diff_hash, "unit_tests", 0, 1_700_000_000)
            .unwrap();

        let runs = storage.get_spec_check_runs(&diff_hash).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].check_name, "unit_tests");
        assert_eq!(runs[0].exit_code, 0);

        // Re-computing hash without source edits still matches the recorded attestation
        let same_hash = compute_workspace_diff_hash(root).unwrap();
        assert_eq!(same_hash, diff_hash);

        // Editing a source file invalidates the diff hash -> no attested runs for new hash
        std::fs::write(root.join("src/lib.rs"), "pub fn ok() -> bool { false }\n").unwrap();
        let new_hash = compute_workspace_diff_hash(root).unwrap();
        assert_ne!(new_hash, diff_hash);
        assert!(storage.get_spec_check_runs(&new_hash).unwrap().is_empty());
    }

    #[test]
    fn test_spec_config_parse_and_boundary_validation() {
        let toml_str = r#"
allowed_paths = ["crates/tarkik-storage/**", "apps/tarkik-mcp/src/control_plane.rs"]
forbidden_paths = ["Cargo.toml", "crates/tarkik-core/**"]
immutable_tests = ["crates/tarkik-storage/tests/*.rs"]

[[acceptance_checks]]
name = "storage_tests"
cmd = ["cargo", "test", "-p", "tarkik-storage", "--offline"]
"#;
        let cfg = SpecConfig::parse_toml(toml_str).unwrap();
        assert_eq!(cfg.acceptance_checks.len(), 1);
        assert_eq!(cfg.acceptance_checks[0].name, "storage_tests");
        assert_eq!(
            cfg.acceptance_checks[0].cmd,
            vec!["cargo", "test", "-p", "tarkik-storage", "--offline"]
        );

        let ok = cfg.validate_changed_paths(&[
            "crates/tarkik-storage/src/db.rs".to_string(),
            "apps/tarkik-mcp/src/control_plane.rs".to_string(),
        ]);
        assert!(ok.is_empty(), "expected no violations, got {ok:?}");

        let violations = cfg.validate_changed_paths(&[
            "crates/tarkik-core/src/lib.rs".to_string(),
            "crates/tarkik-storage/tests/locked.rs".to_string(),
            "README.md".to_string(),
        ]);
        assert!(violations
            .iter()
            .any(|v| v.kind == SpecViolationKind::ForbiddenPath));
        assert!(violations
            .iter()
            .any(|v| v.kind == SpecViolationKind::ImmutableTestModified));
        assert!(violations
            .iter()
            .any(|v| v.kind == SpecViolationKind::OutsideAllowedPaths));
    }
}
