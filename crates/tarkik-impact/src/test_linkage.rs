//! Test linkage engine: discovers test symbols, maps call chains, formats Windows-safe
//! workspace execution commands, and imports LCOV runtime traces (`v0.4` Order 4b).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::error::{ImpactError, ImpactResult};
use crate::types::{AffectedTest, RuntimeCoverageLink, TestFramework};

/// Maximum individual test targets formatted into one Windows-safe command before falling back
/// to file/package scope (`> 25`).
pub const MAX_TEST_BATCH_TARGETS: usize = 25;

/// Symbol span descriptor supplied to [`parse_lcov_to_runtime_coverage`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolLineSpan {
    /// Workspace-relative POSIX file path.
    pub rel_path: String,
    /// Qualified or short symbol name.
    pub symbol_name: String,
    /// 1-based start line.
    pub start_line: u32,
    /// 1-based end line.
    pub end_line: u32,
}

/// Summary returned by [`parse_lcov_to_runtime_coverage`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LcovImportSummary {
    /// Deduplicated name-keyed coverage links `(test_id, rel_path, symbol_name, hit_count)`.
    pub links: Vec<RuntimeCoverageLink>,
    /// Number of LCOV `SF:` records processed.
    pub records_processed: usize,
    /// Number of covered `DA:` lines mapped to symbols.
    pub covered_lines_mapped: usize,
}

/// Identifies whether a given symbol is a test function or test class.
pub fn is_test_symbol(
    name: &str,
    file_path: &str,
    signature: Option<&str>,
    docstring: Option<&str>,
) -> bool {
    let lower_name = name.to_lowercase();
    let norm_path = file_path.replace('\\', "/").to_lowercase();

    // 1. Symbol name conventions
    if lower_name.starts_with("test_")
        || lower_name.ends_with("_test")
        || name.starts_with("Test")
        || lower_name == "test"
    {
        return true;
    }

    // 2. File path conventions
    if norm_path.contains("/tests/")
        || norm_path.starts_with("tests/")
        || norm_path.ends_with("_test.rs")
        || norm_path.ends_with("_test.py")
        || norm_path.contains("/test_")
    {
        // Inside test directories, functions starting with check_ or verify_ are also likely test helpers
        if lower_name.starts_with("check_") || lower_name.starts_with("verify_") {
            return true;
        }
    }

    // 3. Signature annotations / decorators
    if let Some(sig) = signature {
        if sig.contains("#[test]")
            || sig.contains("#[tokio::test]")
            || sig.contains("#[actix_rt::test]")
            || sig.contains("@pytest")
            || sig.contains("unittest.TestCase")
        {
            return true;
        }
    }

    // 4. Docstring assertions
    if let Some(doc) = docstring {
        if doc.contains("```rust") && doc.contains("assert") {
            return true;
        }
    }

    false
}

/// Detects the target testing framework from file characteristics.
pub fn detect_framework(file_path: &str) -> TestFramework {
    let lower = file_path.replace('\\', "/").to_lowercase();
    if lower.ends_with(".test.ts")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".spec.tsx")
        || lower.ends_with(".test.js")
        || lower.ends_with(".spec.js")
        || lower.ends_with(".test.jsx")
    {
        return TestFramework::Vitest;
    }
    let path = Path::new(file_path);
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("rs") => TestFramework::CargoTest,
        Some("py") | Some("pyi") => TestFramework::PyTest,
        _ => TestFramework::Custom("test-runner".to_string()),
    }
}

/// Discovers the enclosing Cargo `[package].name` by walking up from `rel_path`.
pub fn detect_cargo_package_name(repo_root: &Path, rel_path: &str) -> Option<String> {
    let mut cur = repo_root.join(rel_path);
    if cur.is_file() || cur.extension().is_some() {
        cur.pop();
    }
    while cur.starts_with(repo_root) {
        let cargo = cur.join("Cargo.toml");
        if cargo.is_file() {
            if let Ok(raw) = fs::read_to_string(&cargo) {
                if let Some(pkg_name) = extract_cargo_package_name(&raw) {
                    return Some(pkg_name);
                }
            }
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

fn extract_cargo_package_name(cargo_toml: &str) -> Option<String> {
    let mut in_package = false;
    for raw_line in cargo_toml.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if in_package {
            if let Some((lhs, rhs)) = line.split_once('=') {
                if lhs.trim() == "name" {
                    let val = rhs.trim().trim_matches('"').trim_matches('\'');
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Formats a single runnable CLI test execution command for an individual test.
pub fn format_run_command(framework: &TestFramework, file_path: &str, test_name: &str) -> String {
    format_workspace_run_command(None, framework, file_path, test_name)
}

/// Formats a single workspace-aware, Windows-safe CLI execution command (including
/// `cargo test -p <crate>`, `pytest <posix>::<fn>`, and `vitest run <file>`).
pub fn format_workspace_run_command(
    repo_root: Option<&Path>,
    framework: &TestFramework,
    file_path: &str,
    test_name: &str,
) -> String {
    let norm_path = file_path.replace('\\', "/");
    match framework {
        TestFramework::CargoTest => {
            let pkg = repo_root.and_then(|r| detect_cargo_package_name(r, &norm_path));
            let is_integ = norm_path.starts_with("tests/") || norm_path.contains("/tests/");
            if is_integ {
                let stem = Path::new(&norm_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                match pkg {
                    Some(p) => format!("cargo test -p {p} --test {stem} {test_name}"),
                    None => format!("cargo test --test {stem} {test_name}"),
                }
            } else {
                match pkg {
                    Some(p) => format!("cargo test -p {p} {test_name}"),
                    None => format!("cargo test {test_name}"),
                }
            }
        }
        TestFramework::PyTest => format!("pytest {norm_path}::{test_name}"),
        TestFramework::Vitest => format!("vitest run {norm_path}"),
        TestFramework::Custom(cmd) => format!("{cmd} {test_name}"),
    }
}

/// Formats a single unified batch CLI command to execute all affected tests.
pub fn format_batch_command(tests: &[AffectedTest]) -> Option<String> {
    format_workspace_batch_command(None, tests)
}

/// Formats workspace-scoped, Windows-safe batch commands with `> 25` target fallback to
/// file/package scope so Windows CLI argument limits are never exceeded.
pub fn format_workspace_batch_command(
    repo_root: Option<&Path>,
    tests: &[AffectedTest],
) -> Option<String> {
    if tests.is_empty() {
        return None;
    }

    let mut cargo_by_pkg: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
    let mut pytest_targets: Vec<String> = Vec::new();
    let mut pytest_files: BTreeSet<String> = BTreeSet::new();
    let mut vitest_files: BTreeSet<String> = BTreeSet::new();
    let mut custom_cmds: Vec<String> = Vec::new();

    let mut seen_pytest = HashSet::new();

    for t in tests {
        let norm_path = t.file_path.replace('\\', "/");
        match &t.framework {
            TestFramework::CargoTest => {
                let pkg = repo_root.and_then(|r| detect_cargo_package_name(r, &norm_path));
                let entry = cargo_by_pkg.entry(pkg).or_default();
                if !entry.contains(&t.test_name) {
                    entry.push(t.test_name.clone());
                }
            }
            TestFramework::PyTest => {
                pytest_files.insert(norm_path.clone());
                let target = format!("{norm_path}::{}", t.test_name);
                if seen_pytest.insert(target.clone()) {
                    pytest_targets.push(target);
                }
            }
            TestFramework::Vitest => {
                vitest_files.insert(norm_path);
            }
            TestFramework::Custom(_) => {
                if !custom_cmds.contains(&t.run_command) {
                    custom_cmds.push(t.run_command.clone());
                }
            }
        }
    }

    let mut parts = Vec::new();
    for (pkg, names) in cargo_by_pkg {
        let cmd = match pkg {
            Some(p) if names.len() > MAX_TEST_BATCH_TARGETS => format!("cargo test -p {p}"),
            Some(p) => format!("cargo test -p {p} {}", names.join(" ")),
            None if names.len() > MAX_TEST_BATCH_TARGETS => "cargo test".to_string(),
            None => format!("cargo test {}", names.join(" ")),
        };
        parts.push(cmd);
    }

    if !pytest_targets.is_empty() {
        if pytest_targets.len() > MAX_TEST_BATCH_TARGETS {
            if pytest_files.len() > MAX_TEST_BATCH_TARGETS {
                let dirs: BTreeSet<String> = pytest_files
                    .iter()
                    .map(|f| {
                        Path::new(f)
                            .parent()
                            .map(|p| p.to_string_lossy().replace('\\', "/"))
                            .filter(|d| !d.is_empty())
                            .unwrap_or_else(|| ".".to_string())
                    })
                    .collect();
                parts.push(format!(
                    "pytest {}",
                    dirs.into_iter().collect::<Vec<_>>().join(" ")
                ));
            } else {
                parts.push(format!(
                    "pytest {}",
                    pytest_files.into_iter().collect::<Vec<_>>().join(" ")
                ));
            }
        } else {
            parts.push(format!("pytest {}", pytest_targets.join(" ")));
        }
    }

    if !vitest_files.is_empty() {
        if vitest_files.len() > MAX_TEST_BATCH_TARGETS {
            parts.push("vitest run".to_string());
        } else {
            parts.push(format!(
                "vitest run {}",
                vitest_files.into_iter().collect::<Vec<_>>().join(" ")
            ));
        }
    }

    for c in custom_cmds {
        parts.push(c);
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" && "))
    }
}

/// Relativizes and POSIX-normalizes an LCOV `SF:` path against `repo_root`.
pub fn normalize_lcov_source_path(sf_path: &str, repo_root: &Path) -> String {
    let raw_norm = sf_path.trim().replace('\\', "/");
    let root_norm = repo_root
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let canon_root_norm = fs::canonicalize(repo_root)
        .ok()
        .map(|p| {
            let s = p.to_string_lossy().replace('\\', "/");
            s.strip_prefix("//?/")
                .unwrap_or(&s)
                .trim_end_matches('/')
                .to_string()
        })
        .unwrap_or_else(|| root_norm.clone());

    for prefix in [&canon_root_norm, &root_norm] {
        if prefix.is_empty() {
            continue;
        }
        if raw_norm.len() > prefix.len()
            && raw_norm.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
            && raw_norm.as_bytes()[prefix.len()] == b'/'
        {
            return raw_norm[prefix.len() + 1..]
                .trim_start_matches("./")
                .to_string();
        }
    }

    raw_norm.trim_start_matches("./").to_string()
}

/// Parses an LCOV trace payload, strictly enforcing non-blank `TN:<test_name>` or explicit
/// `--test <test_id>`, relativizing `SF:` paths, and mapping covered `DA:` lines (`hits > 0`)
/// to enclosing symbol spans.
pub fn parse_lcov_to_runtime_coverage(
    lcov_text: &str,
    repo_root: &Path,
    symbol_spans: &[SymbolLineSpan],
    explicit_test_id: Option<&str>,
) -> ImpactResult<LcovImportSummary> {
    if let Some(tid) = explicit_test_id {
        if tid.trim().is_empty() {
            return Err(ImpactError::InvalidInput(
                "--test flag cannot be empty or whitespace".to_string(),
            ));
        }
    }

    let mut spans_by_file: HashMap<&str, Vec<&SymbolLineSpan>> = HashMap::new();
    for sp in symbol_spans {
        spans_by_file
            .entry(sp.rel_path.as_str())
            .or_default()
            .push(sp);
    }

    let mut links_map: BTreeMap<(String, String, String), u64> = BTreeMap::new();
    let mut records_processed = 0usize;
    let mut covered_lines_mapped = 0usize;

    let mut current_tn: String = String::new();
    let mut current_sf: Option<String> = None;
    let mut current_da: Vec<(u32, u64)> = Vec::new();

    for raw_line in lcov_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(tn) = line.strip_prefix("TN:") {
            current_tn = tn.trim().to_string();
        } else if let Some(sf) = line.strip_prefix("SF:") {
            current_sf = Some(normalize_lcov_source_path(sf, repo_root));
            current_da.clear();
        } else if let Some(da) = line.strip_prefix("DA:") {
            let mut parts = da.split(',');
            if let (Some(ln_s), Some(hits_s)) = (parts.next(), parts.next()) {
                if let (Ok(ln), Ok(hits)) =
                    (ln_s.trim().parse::<u32>(), hits_s.trim().parse::<u64>())
                {
                    if hits > 0 {
                        current_da.push((ln, hits));
                    }
                }
            }
        } else if line == "end_of_record" {
            let eff_test_id = if let Some(explicit) = explicit_test_id {
                explicit.trim().to_string()
            } else if !current_tn.is_empty() {
                current_tn.clone()
            } else {
                return Err(ImpactError::InvalidInput(
                    "Aggregate LCOV trace has blank 'TN:' and no '--test <test_id>' flag was provided; cannot attribute lines to a specific test"
                        .to_string(),
                ));
            };

            if let Some(rel_path) = current_sf.take() {
                records_processed += 1;
                if let Some(file_spans) = spans_by_file.get(rel_path.as_str()) {
                    for &(ln, hits) in &current_da {
                        let mut matched_any = false;
                        for sp in file_spans {
                            if ln >= sp.start_line && ln <= sp.end_line {
                                matched_any = true;
                                let key = (
                                    eff_test_id.clone(),
                                    rel_path.clone(),
                                    sp.symbol_name.clone(),
                                );
                                let entry = links_map.entry(key).or_insert(0);
                                *entry = (*entry).max(hits);
                            }
                        }
                        if matched_any {
                            covered_lines_mapped += 1;
                        }
                    }
                }
            }
            current_da.clear();
        }
    }

    if records_processed == 0 {
        return Err(ImpactError::InvalidInput(
            "LCOV trace contained zero complete SF:/end_of_record sections".to_string(),
        ));
    }

    let links = links_map
        .into_iter()
        .map(
            |((test_id, rel_path, symbol_name), hit_count)| RuntimeCoverageLink {
                test_id,
                rel_path,
                symbol_name,
                hit_count,
            },
        )
        .collect();

    Ok(LcovImportSummary {
        links,
        records_processed,
        covered_lines_mapped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{Confidence, SymbolId};

    #[test]
    fn test_windows_safe_batch_command_fallback_over_25_pytest_targets() {
        let mut tests = Vec::new();
        for i in 0..30 {
            let file = format!("tests\\unit\\test_mod_{}.py", i % 5);
            tests.push(AffectedTest {
                symbol_id: SymbolId::new(i as u64 + 1),
                test_name: format!("test_case_{i}"),
                file_path: file.clone(),
                framework: TestFramework::PyTest,
                run_command: format_run_command(
                    &TestFramework::PyTest,
                    &file,
                    &format!("test_case_{i}"),
                ),
                hop_distance: 1,
                confidence: Confidence::Confirmed,
            });
        }
        assert!(tests[0]
            .run_command
            .contains("tests/unit/test_mod_0.py::test_case_0"));
        let cmd = format_batch_command(&tests).unwrap();
        assert!(cmd.starts_with("pytest "));
        // Above 25 targets, falls back to file scope rather than emitting 30 individual ::test_case_N args
        assert!(!cmd.contains("::test_case_0"));
        assert!(cmd.contains("tests/unit/test_mod_0.py"));
    }

    #[test]
    fn test_workspace_cargo_package_and_vitest_commands() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"my-crate\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        assert_eq!(
            detect_framework("src/button.test.ts"),
            TestFramework::Vitest
        );
        let rs_cmd = format_workspace_run_command(
            Some(dir.path()),
            &TestFramework::CargoTest,
            "src/auth.rs",
            "tests::verify",
        );
        assert_eq!(rs_cmd, "cargo test -p my-crate tests::verify");
        let ts_cmd = format_workspace_run_command(
            Some(dir.path()),
            &TestFramework::Vitest,
            "web\\login.test.ts",
            "renders_form",
        );
        assert_eq!(ts_cmd, "vitest run web/login.test.ts");
    }

    #[test]
    fn test_lcov_rejects_aggregate_blank_tn_and_relativizes_windows_posix_paths() {
        let dir = tempfile::tempdir().unwrap();
        let spans = vec![SymbolLineSpan {
            rel_path: "src/auth.rs".to_string(),
            symbol_name: "verify_jwt".to_string(),
            start_line: 10,
            end_line: 25,
        }];

        let blank_tn_lcov = format!(
            "TN:\nSF:{}\\src\\auth.rs\nDA:15,3\nend_of_record\n",
            dir.path().display()
        );
        // Blank TN without --test must be rejected cleanly
        assert!(parse_lcov_to_runtime_coverage(&blank_tn_lcov, dir.path(), &spans, None).is_err());

        // With explicit --test, Windows backslash SF path is relativized & POSIX-normalized
        let explicit =
            parse_lcov_to_runtime_coverage(&blank_tn_lcov, dir.path(), &spans, Some("test_login"))
                .unwrap();
        assert_eq!(explicit.links.len(), 1);
        assert_eq!(explicit.links[0].test_id, "test_login");
        assert_eq!(explicit.links[0].rel_path, "src/auth.rs");
        assert_eq!(explicit.links[0].symbol_name, "verify_jwt");
        assert_eq!(explicit.links[0].hit_count, 3);

        // Explicit TN: inside LCOV also attributes cleanly without --test
        let named_tn_lcov = "TN:test_token_exp\nSF:src/auth.rs\nDA:12,7\nend_of_record\n";
        let from_tn =
            parse_lcov_to_runtime_coverage(named_tn_lcov, dir.path(), &spans, None).unwrap();
        assert_eq!(from_tn.links[0].test_id, "test_token_exp");
        assert_eq!(from_tn.links[0].hit_count, 7);
    }

    #[test]
    fn test_lcov_normalize_path_multibyte_utf8_does_not_panic() {
        // Regression test for nightly libFuzzer crash-550eb21ade62847c78a591139457b39fb6608cd9
        let root = Path::new(".");
        let normalized = normalize_lcov_source_path("\u{04b1}:", root);
        assert_eq!(normalized, "\u{04b1}:");
        // Must not panic on malformed UTF-8 LCOV input (Err is acceptable)
        let _ = parse_lcov_to_runtime_coverage("\u{04b1}:", root, &[], Some("fuzz_test"));
    }
}
