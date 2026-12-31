//! Engineering Control Plane handlers for `tarkik-mcp`:
//! - 3-char line hashing (`42:f1a|code`) for read tools
//! - `edit_lines` (`--allow-writes`): CRLF-preserving, bottom-up multi-hunk atomic writes + `STORM` read-set validation
//! - `verify_diff`: `< 10 ms` in-process working-tree diff, `SEC-01..04`, Config/Env parity, 2-hop `P2P` tests, `review` mode, & 3-strike breaker
//! - `export_handoff`: Priority-truncated (`<= 600` tokens) session handoff

use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use tarkik_analyzer::{scan_security_rules, SecurityFinding, SecuritySeverity};
use tarkik_core::{FileId, SymbolId};
use tarkik_impact::{build_review_pack, collect_p2p_regression_tests, evaluate_escalation};
use tarkik_semantic::is_config_manifest_path;
use tarkik_storage::{compute_workspace_diff_hash, SpecConfig};

use crate::security::{
    redact_secrets, strip_invisible_unicode, validate_workspace_path, AccessMode,
};
use crate::state::McpState;
use crate::types::CallToolResult;

/// Computes a deterministic 3-hex-char hash for a single line (without trailing `\r`/`\n`).
pub fn line_hash_3char(line: &str) -> String {
    let h = blake3::hash(line.as_bytes());
    let b = h.as_bytes();
    let val = (((b[0] as u16) << 8) | (b[1] as u16)) & 0x0FFF;
    format!("{val:03x}")
}

/// Formats 1-based inclusive `[start, end]` lines as `42:f1a|code`.
pub fn format_lines_with_hashes(content: &str, start: usize, end: usize) -> String {
    format_lines_with_hashes_sanitized(content, start, end).0
}

/// Formats 1-based inclusive `[start, end]` lines as `42:f1a|code` while:
/// 1. Computing the 3-char Hashline anchor from the **original** disk line bytes.
/// 2. Stripping invisible Unicode and applying secret redaction on the emitted text.
/// 3. Returning the 1-based line numbers whose text was redacted (`redacted_lines`).
pub fn format_lines_with_hashes_sanitized(
    content: &str,
    start: usize,
    end: usize,
) -> (String, Vec<usize>) {
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() || start > lines.len() {
        return (String::new(), Vec::new());
    }
    let s = start.max(1);
    let e = end.clamp(s, lines.len());
    let mut redacted_lines = Vec::new();
    let formatted = lines[s - 1..e]
        .iter()
        .enumerate()
        .map(|(i, orig_line)| {
            let line_no = s + i;
            let orig_hash = line_hash_3char(orig_line);
            let stripped = strip_invisible_unicode(orig_line);
            let sanitized = redact_secrets(&stripped);
            if sanitized != stripped {
                redacted_lines.push(line_no);
            }
            format!("{line_no}:{orig_hash}|{sanitized}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    (formatted, redacted_lines)
}

/// Records a file's current BLAKE3 hash into the session's `STORM` `read_set`.
pub fn record_file_read(state: &McpState, rel_path: &str) {
    let norm = rel_path.replace('\\', "/");
    if let Ok(full) = validate_workspace_path(&state.root_path, &norm, AccessMode::Read) {
        if let Ok(bytes) = std::fs::read(&full) {
            let hash = *blake3::hash(&bytes).as_bytes();
            state.read_set.lock().record_read(&norm, hash);
        }
    }
}

/// Collects relative paths within 2 graph hops of `target_rel`.
fn collect_2hop_graph_files(state: &McpState, target_rel: &str) -> HashSet<String> {
    let mut reachable = HashSet::new();
    let mut file_id_to_rel: HashMap<u32, String> = HashMap::new();
    let mut target_fid: Option<FileId> = None;

    for f in &state.summary.files {
        file_id_to_rel.insert(f.semantic.file_id.as_u32(), f.relative_path.clone());
        if f.relative_path == target_rel {
            target_fid = Some(f.semantic.file_id);
        }
    }

    let Some(fid) = target_fid else {
        return reachable;
    };

    let target_syms: Vec<SymbolId> = state
        .summary
        .files
        .iter()
        .find(|f| f.semantic.file_id == fid)
        .map(|f| f.semantic.symbols.iter().map(|s| s.id).collect())
        .unwrap_or_default();

    let mut hop1_syms = Vec::new();
    for sym_id in target_syms {
        for edge in state
            .graph
            .get_callers(sym_id)
            .iter()
            .chain(state.graph.get_callees(sym_id))
        {
            if let Some(node) = state.graph.get_node(edge.target) {
                if let Some(rel) = file_id_to_rel.get(&node.file_id.as_u32()) {
                    reachable.insert(rel.clone());
                }
                hop1_syms.push(node.id);
            }
        }
    }
    for sym_id in hop1_syms {
        for edge in state
            .graph
            .get_callers(sym_id)
            .iter()
            .chain(state.graph.get_callees(sym_id))
        {
            if let Some(node) = state.graph.get_node(edge.target) {
                if let Some(rel) = file_id_to_rel.get(&node.file_id.as_u32()) {
                    reachable.insert(rel.clone());
                }
            }
        }
    }
    reachable
}

fn parse_line_ref(spec: &str) -> Option<(usize, &str)> {
    let (line_str, hash) = spec.split_once(':')?;
    let line_no = line_str.trim().parse::<usize>().ok()?;
    let hash = hash.trim();
    if line_no == 0 || hash.len() != 3 {
        return None;
    }
    Some((line_no, hash))
}

#[derive(Debug)]
struct EditHunk {
    start_line: usize,
    end_line: usize,
    replacement: String,
}

fn parse_occ_preconditions(args: &Value) -> Vec<tarkik_analyzer::SymbolOccPrecondition> {
    let mut out = Vec::new();
    let Some(arr) = args
        .get("expected_symbol_hashes")
        .and_then(|v| v.as_array())
    else {
        return out;
    };
    for item in arr {
        let Some(fp) = item.get("file_path").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(sym) = item.get("symbol_name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(hash) = item.get("expected_hash").and_then(|v| v.as_str()) else {
            continue;
        };
        out.push(tarkik_analyzer::SymbolOccPrecondition {
            file_path: fp.to_string(),
            symbol_name: sym.to_string(),
            expected_hash: hash.to_string(),
        });
    }
    out
}

/// Applies `edit_lines` with `STORM` read-set validation, atomic `.tarkik/edit.lock` OCC
/// precondition verification, 3-char line hashes, CRLF/LF preservation, and atomic write.
pub fn handle_edit_lines(state: &McpState, args: &Value) -> Result<CallToolResult> {
    if !state.allow_writes {
        return Ok(CallToolResult::error(
            "Write operations are disabled; restart tarkik-mcp with --allow-writes to enable edit_lines.",
        ));
    }

    let file_path = args
        .get("file_path")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .replace('\\', "/");
    let refresh_read_set = args
        .get("refresh_read_set")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let canonical = match validate_workspace_path(&state.root_path, &file_path, AccessMode::Write) {
        Ok(p) => p,
        Err(e) => return Ok(CallToolResult::error(format!("Invalid path: {e}"))),
    };
    if !canonical.is_file() {
        return Ok(CallToolResult::error(format!(
            "Target file '{file_path}' does not exist."
        )));
    }

    let occ_preconditions = parse_occ_preconditions(args);
    let tarkik_dir = state.root_path.join(".tarkik");
    tarkik_analyzer::with_edit_lock(&tarkik_dir, || {
        // 0. Stateless Symbol OCC Precondition check under .tarkik/edit.lock (TOCTOU-safe)
        if !occ_preconditions.is_empty() {
            let registry = tarkik_language::LanguageRegistry::new();
            let outcomes = tarkik_analyzer::verify_symbol_preconditions(
                &state.root_path,
                &registry,
                &occ_preconditions,
            );
            let conflicts: Vec<tarkik_analyzer::OccVerificationOutcome> = outcomes
                .into_iter()
                .filter(|o| !matches!(o, tarkik_analyzer::OccVerificationOutcome::Matched))
                .collect();
            if !conflicts.is_empty() {
                let failures = state
                    .consecutive_hard_failures
                    .fetch_add(1, Ordering::Relaxed)
                    + 1;
                return Ok(CallToolResult::json(&json!({
                    "applied": false,
                    "error": "Symbol OCC precondition mismatch or unresolved target.",
                    "occ_conflicts": conflicts,
                    "requires_human_checkpoint": failures >= state.policy.max_consecutive_hard_failures,
                    "consecutive_hard_failures": failures,
                }))?);
            }
        }

        // 1. STORM Read-Set Validation (scoped to 2-hop graph-reachable or last 5 read calls)
        if refresh_read_set {
            state.read_set.lock().clear();
        } else {
            let reachable = collect_2hop_graph_files(state, &file_path);
            let stale = state.read_set.lock().find_stale_dependencies(
                &state.root_path,
                &file_path,
                &reachable,
            );
            if !stale.is_empty() {
                let failures = state
                    .consecutive_hard_failures
                    .fetch_add(1, Ordering::Relaxed)
                    + 1;
                let escalate = failures >= state.policy.max_consecutive_hard_failures;
                return Ok(CallToolResult::json(&json!({
                    "applied": false,
                    "error": "STORM stale-read rejection: a dependency in read_set was modified externally.",
                    "stale_dependencies": stale.iter().map(|(p, e, a)| json!({
                        "file_path": p,
                        "expected_hash": e,
                        "actual_hash": a,
                    })).collect::<Vec<_>>(),
                    "hint": "Re-read the stale dependencies or pass refresh_read_set: true after reviewing them.",
                    "requires_human_checkpoint": escalate,
                    "consecutive_hard_failures": failures,
                }))?);
            }
        }

        // 2. Read raw bytes, detect line ending & trailing newline
        let raw_bytes = std::fs::read(&canonical)?;
        let actual_file_hash = blake3::hash(&raw_bytes).to_hex().to_string();
        if let Some(expected_hash) = args.get("expected_hash").and_then(|v| v.as_str()) {
            if !actual_file_hash.starts_with(expected_hash) {
                let failures = state
                    .consecutive_hard_failures
                    .fetch_add(1, Ordering::Relaxed)
                    + 1;
                return Ok(CallToolResult::json(&json!({
                    "applied": false,
                    "error": format!("Target file '{file_path}' hash mismatch (expected {expected_hash}, actual {}).", &actual_file_hash[..16]),
                    "requires_human_checkpoint": failures >= state.policy.max_consecutive_hard_failures,
                    "consecutive_hard_failures": failures,
                }))?);
            }
        }

        let text = String::from_utf8(raw_bytes)
            .map_err(|_| anyhow::anyhow!("File '{file_path}' is not valid UTF-8"))?;
        let line_ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let had_trailing_newline = text.ends_with('\n');
        let mut lines: Vec<String> = text.lines().map(ToString::to_string).collect();

        // 3. Parse & validate hunks (single hunk shorthand or hunks array)
        let raw_hunks: Vec<&Value> = if let Some(arr) = args.get("hunks").and_then(|v| v.as_array())
        {
            arr.iter().collect()
        } else {
            vec![args]
        };
        if raw_hunks.is_empty() {
            return Ok(CallToolResult::error("No edit hunks provided."));
        }

        let mut hunks = Vec::with_capacity(raw_hunks.len());
        for h in raw_hunks {
            let from_str = h.get("from").and_then(|v| v.as_str()).unwrap_or_default();
            let to_str = h.get("to").and_then(|v| v.as_str()).unwrap_or(from_str);
            let replacement = h
                .get("replacement")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("Missing 'replacement' string in edit hunk"))?;

            let Some((start_line, start_hash)) = parse_line_ref(from_str) else {
                return Ok(CallToolResult::error(format!(
                "Invalid 'from' line-hash reference '{from_str}'. Expected '<line>:<3-char-hash>'."
            )));
            };
            let Some((end_line, end_hash)) = parse_line_ref(to_str) else {
                return Ok(CallToolResult::error(format!(
                    "Invalid 'to' line-hash reference '{to_str}'. Expected '<line>:<3-char-hash>'."
                )));
            };
            if start_line > end_line || end_line > lines.len() {
                return Ok(CallToolResult::error(format!(
                    "Line range {start_line}..={end_line} is out of bounds (file has {} lines).",
                    lines.len()
                )));
            }

            let actual_start_hash = line_hash_3char(&lines[start_line - 1]);
            let actual_end_hash = line_hash_3char(&lines[end_line - 1]);
            if actual_start_hash != start_hash || actual_end_hash != end_hash {
                let failures = state
                    .consecutive_hard_failures
                    .fetch_add(1, Ordering::Relaxed)
                    + 1;
                return Ok(CallToolResult::json(&json!({
                    "applied": false,
                    "error": format!(
                        "Line-hash mismatch in '{file_path}': expected {start_line}:{start_hash}..{end_line}:{end_hash}, actual {start_line}:{actual_start_hash}..{end_line}:{actual_end_hash}."
                    ),
                    "requires_human_checkpoint": failures >= state.policy.max_consecutive_hard_failures,
                    "consecutive_hard_failures": failures,
                }))?);
            }

            if replacement.contains("[REDACTED]") {
                let orig_had_redacted = lines[(start_line - 1)..end_line]
                    .iter()
                    .any(|l| l.contains("[REDACTED]"));
                if !orig_had_redacted {
                    return Ok(CallToolResult::json(&json!({
                        "applied": false,
                        "error": "Rejected replacement containing literal '[REDACTED]' because '[REDACTED]' did not exist in the original disk line(s).",
                    }))?);
                }
            }

            hunks.push(EditHunk {
                start_line,
                end_line,
                replacement: replacement.to_string(),
            });
        }

        // Validate non-overlapping and sort bottom-up (highest start_line first)
        hunks.sort_by_key(|h| h.start_line);
        for w in hunks.windows(2) {
            if w[0].end_line >= w[1].start_line {
                return Ok(CallToolResult::error(format!(
                    "Overlapping hunks detected: {}..={} overlaps {}..={}.",
                    w[0].start_line, w[0].end_line, w[1].start_line, w[1].end_line
                )));
            }
        }
        hunks.reverse();

        for hunk in hunks {
            let rep_lines: Vec<String> = if hunk.replacement.is_empty() {
                Vec::new()
            } else {
                hunk.replacement.lines().map(ToString::to_string).collect()
            };
            lines.splice((hunk.start_line - 1)..hunk.end_line, rep_lines);
        }

        let mut new_content = lines.join(line_ending);
        if had_trailing_newline && !new_content.is_empty() {
            new_content.push_str(line_ending);
        }

        // 4. Atomic temp -> sync_all -> rename
        let parent = canonical.parent().unwrap_or(&state.root_path);
        let tmp_path = parent.join(format!(
            ".tarkik_edit_{}_{}.tmp",
            std::process::id(),
            canonical
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
        ));
        {
            let mut f = std::fs::File::create(&tmp_path)?;
            f.write_all(new_content.as_bytes())?;
            f.sync_all()?;
        }
        if let Err(e) = std::fs::rename(&tmp_path, &canonical) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.into());
        }

        // 5. Update session read_set + ConfigParityIndex synchronously so verify_diff sees fresh state
        let new_hash_bytes = *blake3::hash(new_content.as_bytes()).as_bytes();
        let new_hash_hex = blake3::Hash::from_bytes(new_hash_bytes)
            .to_hex()
            .to_string();
        state
            .read_set
            .lock()
            .update_after_write(&file_path, new_hash_bytes);

        {
            let mut parity = state.config_parity.lock();
            if is_config_manifest_path(&file_path) {
                parity.ingest_manifest(&file_path, &new_content);
            } else {
                parity.ingest_source(&file_path, &new_content);
            }
        }

        state.consecutive_hard_failures.store(0, Ordering::Relaxed);

        Ok(CallToolResult::json(&json!({
            "applied": true,
            "file_path": file_path,
            "new_content_hash": new_hash_hex,
            "line_ending": if line_ending == "\r\n" { "CRLF" } else { "LF" },
            "total_lines": lines.len(),
        }))?)
    })
}

/// Computes working-tree modified files in-process by comparing disk BLAKE3 against SQLite `files`.
fn detect_modified_files_in_process(
    state: &McpState,
    explicit_paths: Option<&[String]>,
) -> Vec<String> {
    if let Some(paths) = explicit_paths {
        return paths.iter().map(|p| p.replace('\\', "/")).collect();
    }
    let tracked = state
        .storage
        .query_tracked_file_hashes()
        .unwrap_or_default();
    let mut modified = Vec::new();
    for (rel, expected_rev) in &tracked {
        let full = state.root_path.join(rel);
        if let Ok(bytes) = std::fs::read(&full) {
            let actual_rev = blake3::hash(&bytes).to_hex().to_string();
            if &actual_rev != expected_rev {
                modified.push(rel.clone());
            }
        }
    }
    modified.sort();
    modified
}

/// Scans file content for dynamic dispatch constructs where static/Tree-sitter call edges may be incomplete.
fn scan_dynamic_dispatch_warnings(rel_path: &str, content: &str) -> Vec<Value> {
    const PATTERNS: &[&str] = &[
        "getattr(",
        "__import__(",
        "importlib.import_module",
        "eval(",
        "exec(",
        "Box<dyn ",
        "Arc<dyn ",
        "Rc<dyn ",
        "dyn ",
    ];
    let mut warnings = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let mut matched_wrapper = false;
        for &pattern in PATTERNS {
            if pattern == "dyn " && matched_wrapper {
                continue;
            }
            if line.contains(pattern) {
                if matches!(pattern, "Box<dyn " | "Arc<dyn " | "Rc<dyn ") {
                    matched_wrapper = true;
                }
                warnings.push(json!({
                    "file_path": rel_path,
                    "line": line_no,
                    "pattern": pattern,
                    "code": "DYNAMIC_UNKNOWN",
                }));
            }
        }
    }
    warnings
}

/// Runs `< 10 ms` in-process verification (`mode: "verify" | "review"`).
pub fn handle_verify_diff(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let started = Instant::now();
    let mode = args
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("verify");
    let explicit_paths: Option<Vec<String>> =
        args.get("paths").and_then(|v| v.as_array()).map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.replace('\\', "/")))
                .collect()
        });

    let modified_files = detect_modified_files_in_process(state, explicit_paths.as_deref());
    let modified_set: HashSet<String> = modified_files.iter().cloned().collect();

    // Spec Gate (v2.2): fail immediately if .tarkik/spec.toml boundary rules are violated
    let spec_config = match SpecConfig::load_from_repo(&state.root_path) {
        Ok(cfg) => cfg,
        Err(e) => {
            return Ok(CallToolResult::error(format!(
                "Failed to parse .tarkik/spec.toml: {e}"
            )));
        }
    };
    if let Some(ref spec) = spec_config {
        let spec_violations = spec.validate_changed_paths(&modified_files);
        if !spec_violations.is_empty() {
            let consecutive = state
                .consecutive_hard_failures
                .fetch_add(1, Ordering::Relaxed)
                + 1;
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            return Ok(CallToolResult::json(&json!({
                "mode": mode,
                "passed": false,
                "elapsed_ms": format!("{elapsed_ms:.2}"),
                "modified_files": modified_files,
                "hard_errors": spec_violations.len(),
                "spec_violations": spec_violations,
                "requires_human_checkpoint": consecutive >= state.policy.max_consecutive_hard_failures,
                "consecutive_hard_failures": consecutive,
            }))?);
        }
    }

    let mut security_findings: Vec<SecurityFinding> = Vec::new();
    let mut dynamic_unknown_warnings: Vec<Value> = Vec::new();
    for rel in &modified_files {
        if let Ok(full) = validate_workspace_path(&state.root_path, rel, AccessMode::Read) {
            if let Ok(content) = std::fs::read_to_string(&full) {
                security_findings.extend(scan_security_rules(rel, &content));
                dynamic_unknown_warnings.extend(scan_dynamic_dispatch_warnings(rel, &content));
            }
        }
    }

    let parity_findings = {
        let parity = state.config_parity.lock();
        if modified_set.is_empty() {
            Vec::new()
        } else {
            parity.evaluate(Some(&modified_set))
        }
    };

    let dep_guard_report =
        tarkik_analyzer::evaluate_manifest_diff(&state.root_path, &modified_files, None);

    // Order 1 (v0.4): Advisory-only lazy intra-procedural CFG plan verification (`verify_plan`)
    let verify_plan_warnings = collect_verify_plan_warnings(&state.root_path, &modified_files);

    // Order 3 (v0.4): Advisory-only lazy LSH clone gate (`new_fn.fan_in <= 1`, exact Jaccard >= 0.70)
    let clone_warnings = tarkik_analyzer::evaluate_clone_gate(
        &state.root_path,
        &modified_files,
        &state.graph,
        state.pipeline.interner(),
        &state.registry,
    )
    .unwrap_or_default();

    // Order 4a (v0.4): Scoped context-lint (runs ONLY when diff touches instruction file or referenced path)
    let context_lint_warnings = tarkik_analyzer::evaluate_context_lint_on_diff(
        &state.root_path,
        &modified_files,
        &state.graph,
        state.pipeline.interner(),
    )
    .unwrap_or_default();

    let mut modified_symbols: Vec<SymbolId> = Vec::new();
    let mut file_paths_by_id: HashMap<u32, String> = HashMap::new();
    for f in &state.summary.files {
        file_paths_by_id.insert(f.semantic.file_id.as_u32(), f.relative_path.clone());
        if modified_set.contains(&f.relative_path) {
            for sym in &f.semantic.symbols {
                modified_symbols.push(sym.id);
            }
        }
    }

    let path_refs: Vec<&str> = modified_files.iter().map(String::as_str).collect();
    let file_churn = state
        .storage
        .query_file_churn(&path_refs)
        .unwrap_or_default();
    let co_hits = state
        .storage
        .query_co_changes(&path_refs, 2, 10)
        .unwrap_or_default();
    let untouched_coupled: Vec<String> = co_hits
        .into_iter()
        .map(|h| h.coupled_file)
        .filter(|c| !modified_set.contains(c))
        .collect();

    // Order 2 (v0.5): Stateless Symbol OCC verification on explicit expected_symbol_hashes
    let occ_preconditions = parse_occ_preconditions(args);
    let occ_conflicts: Vec<tarkik_analyzer::OccVerificationOutcome> =
        if occ_preconditions.is_empty() {
            Vec::new()
        } else {
            let reg = tarkik_language::LanguageRegistry::new();
            tarkik_analyzer::verify_symbol_preconditions(&state.root_path, &reg, &occ_preconditions)
                .into_iter()
                .filter(|o| !matches!(o, tarkik_analyzer::OccVerificationOutcome::Matched))
                .collect()
        };

    // Order 4 (v0.5): Static Guardrails (@generated, config/feature parity, schema migration drift)
    let mut before_sql = HashMap::new();
    for rel in &modified_files {
        if rel.to_ascii_lowercase().ends_with(".sql") {
            if let Ok(out) = std::process::Command::new("git")
                .args([
                    "-C",
                    &state.root_path.to_string_lossy(),
                    "show",
                    &format!("HEAD:{rel}"),
                ])
                .output()
            {
                if out.status.success() {
                    if let Ok(txt) = String::from_utf8(out.stdout) {
                        before_sql.insert(rel.clone(), txt);
                    }
                }
            }
        }
    }
    let guardrail_findings =
        tarkik_analyzer::evaluate_order4_guardrails(&state.root_path, &modified_files, &before_sql);
    let schema_hard_errors = guardrail_findings
        .iter()
        .filter(|g| g.is_confirmed_schema_breakage())
        .count();

    let hard_errors = security_findings
        .iter()
        .filter(|f| f.severity == SecuritySeverity::Error)
        .count()
        + parity_findings.len()
        + dep_guard_report.blocked_count
        + occ_conflicts.len()
        + schema_hard_errors;

    let consecutive = if hard_errors > 0 {
        state
            .consecutive_hard_failures
            .fetch_add(1, Ordering::Relaxed)
            + 1
    } else {
        state.consecutive_hard_failures.store(0, Ordering::Relaxed);
        0
    };

    let p2p_tests = collect_p2p_regression_tests(
        &state.graph,
        state.pipeline.interner(),
        &modified_symbols,
        &file_paths_by_id,
    );
    let (requires_human_checkpoint, escalation_reasons) = evaluate_escalation(
        &state.graph,
        state.pipeline.interner(),
        &modified_files,
        &modified_symbols,
        &file_churn,
        consecutive,
        &state.policy,
    );

    // Spec Gate (v2.2): check read-only spec_check_runs attestation for current workspace diff_hash
    let (diff_hash, checks_stale) = if let Some(ref spec) = spec_config {
        if spec.acceptance_checks.is_empty() {
            (None, false)
        } else {
            let hash = compute_workspace_diff_hash(&state.root_path)?;
            let runs = state.storage.get_spec_check_runs(&hash).unwrap_or_default();
            let stale = spec.acceptance_checks.iter().any(|check| {
                !runs
                    .iter()
                    .any(|r| r.check_name == check.name && r.exit_code == 0)
            });
            (Some(hash), stale)
        }
    } else {
        (None, false)
    };

    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

    if mode == "review" {
        let pack = build_review_pack(
            "working-tree",
            &state.graph,
            state.pipeline.interner(),
            &modified_files,
            &modified_symbols,
            &file_paths_by_id,
            &file_churn,
            untouched_coupled,
            consecutive,
            &state.policy,
        );
        let mut resp = json!({
            "mode": "review",
            "elapsed_ms": format!("{elapsed_ms:.2}"),
            "hard_errors": hard_errors,
            "security_findings": security_findings,
            "config_parity_findings": parity_findings,
            "dep_guard": dep_guard_report,
            "occ_conflicts": occ_conflicts,
            "guardrail_findings": guardrail_findings,
            "verify_plan_warnings": verify_plan_warnings,
            "clone_warnings": clone_warnings,
            "context_lint_warnings": context_lint_warnings,
            "dynamic_unknown_warnings": dynamic_unknown_warnings,
            "checks_stale": checks_stale,
            "review_pack": pack,
            "markdown": pack.to_markdown(),
        });
        if let Some(ref h) = diff_hash {
            resp["diff_hash"] = json!(h);
        }
        if checks_stale {
            resp["recommended_command"] = json!("tarkik check-spec");
        }
        return Ok(CallToolResult::json(&resp)?);
    }

    let mut resp = json!({
        "mode": "verify",
        "elapsed_ms": format!("{elapsed_ms:.2}"),
        "modified_files": modified_files,
        "hard_errors": hard_errors,
        "security_findings": security_findings,
        "config_parity_findings": parity_findings,
        "dep_guard": dep_guard_report,
        "occ_conflicts": occ_conflicts,
        "guardrail_findings": guardrail_findings,
        "verify_plan_warnings": verify_plan_warnings,
        "clone_warnings": clone_warnings,
        "context_lint_warnings": context_lint_warnings,
        "dynamic_unknown_warnings": dynamic_unknown_warnings,
        "checks_stale": checks_stale,
        "p2p_regression_tests": p2p_tests,
        "untouched_coupled_files": untouched_coupled,
        "requires_human_checkpoint": requires_human_checkpoint,
        "escalation_reasons": escalation_reasons,
        "consecutive_hard_failures": consecutive,
    });
    if let Some(ref h) = diff_hash {
        resp["diff_hash"] = json!(h);
    }
    if checks_stale {
        resp["recommended_command"] = json!("tarkik check-spec");
    }
    Ok(CallToolResult::json(&resp)?)
}

/// Emits a compact (`<= 600` tokens) priority-truncated session handoff snapshot.
pub fn handle_export_handoff(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let explicit_paths: Option<Vec<String>> =
        args.get("paths").and_then(|v| v.as_array()).map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.replace('\\', "/")))
                .collect()
        });
    let modified_files = detect_modified_files_in_process(state, explicit_paths.as_deref());
    let modified_set: HashSet<String> = modified_files.iter().cloned().collect();

    // 1. Hard errors first (capped to top 10)
    let mut hard_errors = Vec::new();
    for rel in &modified_files {
        let full = state.root_path.join(rel);
        if let Ok(content) = std::fs::read_to_string(&full) {
            for f in scan_security_rules(rel, &content) {
                if f.severity == SecuritySeverity::Error {
                    hard_errors.push(format!(
                        "{}:{} [{}] {}",
                        f.file_path, f.line, f.rule_id, f.message
                    ));
                }
            }
        }
    }
    {
        let parity = state.config_parity.lock();
        if !modified_set.is_empty() {
            for p in parity.evaluate(Some(&modified_set)) {
                hard_errors.push(format!(
                    "{}:{} [{}] {}",
                    p.file_path, p.line, p.rule_id, p.message
                ));
            }
        }
    }
    let omitted_errors = hard_errors.len().saturating_sub(10);
    hard_errors.truncate(10);

    // 2. Active read_set hashes (capped to 10 most recent)
    let read_set_recent = state.read_set.lock().recent_hex(10);

    // 3. Top modified files + untested symbols (capped to 10)
    let mut untested_symbols = Vec::new();
    let interner = state.pipeline.interner();
    let sym_table = state.pipeline.symbol_table();
    let mut file_paths_by_id = HashMap::new();
    for f in &state.summary.files {
        file_paths_by_id.insert(f.semantic.file_id.as_u32(), f.relative_path.clone());
        if modified_set.contains(&f.relative_path) {
            for s in &f.semantic.symbols {
                let p2p = collect_p2p_regression_tests(
                    &state.graph,
                    interner,
                    &[s.id],
                    &file_paths_by_id,
                );
                if p2p.is_empty() {
                    if let Some(rec) = sym_table.get(s.id) {
                        if let Some(name) = interner.resolve(rec.name) {
                            untested_symbols.push(format!("{}:{}", f.relative_path, name));
                        }
                    }
                }
            }
        }
    }
    let omitted_untested = untested_symbols.len().saturating_sub(10);
    untested_symbols.truncate(10);

    let omitted_files = modified_files.len().saturating_sub(10);
    let top_files: Vec<String> = modified_files.into_iter().take(10).collect();

    let consecutive = state.consecutive_hard_failures.load(Ordering::Relaxed);

    Ok(CallToolResult::json(&json!({
        "handoff_version": 1,
        "consecutive_hard_failures": consecutive,
        "hard_errors": hard_errors,
        "hard_errors_omitted": omitted_errors,
        "active_read_set": read_set_recent.into_iter().map(|(p, h)| json!({"path": p, "hash": h})).collect::<Vec<_>>(),
        "modified_files": top_files,
        "modified_files_omitted": omitted_files,
        "untested_modified_symbols": untested_symbols,
        "untested_symbols_omitted": omitted_untested,
    }))?)
}

fn collect_verify_plan_warnings(repo_root: &Path, modified_files: &[String]) -> Vec<Value> {
    let mut warnings = Vec::new();
    for rel in modified_files {
        let Some(lang) = tarkik_language::SupportedLanguage::from_path(Path::new(rel)) else {
            continue;
        };
        let Ok(full) = validate_workspace_path(repo_root, rel, AccessMode::Read) else {
            continue;
        };
        let Ok(after_bytes) = std::fs::read(&full) else {
            continue;
        };
        let Ok(after_cfgs) = tarkik_parser::extract_function_cfgs(lang, &after_bytes) else {
            // UnsupportedLanguage (e.g. TS/JS in v0.4) -> skip silently
            continue;
        };
        let git_out = std::process::Command::new("git")
            .args([
                "-C",
                &repo_root.to_string_lossy(),
                "show",
                &format!("HEAD:{rel}"),
            ])
            .output();
        let Ok(out) = git_out else {
            continue;
        };
        if !out.status.success() {
            // New untracked file -> skip diff_cfgs
            continue;
        }
        let Ok(before_cfgs) = tarkik_parser::extract_function_cfgs(lang, &out.stdout) else {
            continue;
        };
        for delta in tarkik_parser::diff_cfgs(&before_cfgs, &after_cfgs, &[]) {
            if let Some(msg) = delta.advisory_message {
                warnings.push(json!({
                    "file": rel,
                    "enclosing_type": delta.key.enclosing_type,
                    "function": delta.key.fn_name,
                    "markers": delta.markers,
                    "message": msg,
                }));
            }
        }
        if let (Ok(before_dfgs), Ok(after_dfgs)) = (
            tarkik_parser::extract_function_dfgs(lang, &out.stdout),
            tarkik_parser::extract_function_dfgs(lang, &after_bytes),
        ) {
            for dw in tarkik_parser::diff_dfgs(&before_dfgs, &after_dfgs) {
                warnings.push(json!({
                    "file": rel,
                    "function": dw.function,
                    "kind": dw.kind,
                    "message": dw.message,
                }));
            }
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tempfile::tempdir;

    #[test]
    fn test_concurrent_edit_lines_occ_serialized_under_edit_lock() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let initial = "pub fn compute(x: i32) -> i32 {\n    x + 1\n}\n";
        std::fs::write(src.join("lib.rs"), initial).unwrap();

        let state =
            Arc::new(McpState::initialize_with_options(dir.path(), None, None, true).unwrap());

        let digests = tarkik_analyzer::extract_symbol_occ_digests(
            tarkik_language::SupportedLanguage::Rust,
            initial.as_bytes(),
        )
        .unwrap();
        let occ_hash = digests[0].blake3_16.clone();
        let h_line2 = format!("2:{}", line_hash_3char("    x + 1"));

        // Two agents read the same state concurrently and race to patch line 2 with the same OCC precondition.
        let mut handles = Vec::new();
        for new_val in ["    x + 10", "    x + 20"] {
            let st = Arc::clone(&state);
            let l2 = h_line2.clone();
            let oh = occ_hash.clone();
            handles.push(std::thread::spawn(move || {
                let res = handle_edit_lines(
                    &st,
                    &json!({
                        "file_path": "src/lib.rs",
                        "from": l2,
                        "replacement": new_val,
                        "expected_symbol_hashes": [{
                            "file_path": "src/lib.rs",
                            "symbol_name": "compute",
                            "expected_hash": oh,
                        }]
                    }),
                )
                .unwrap();
                let crate::types::ContentItem::Text { text } = &res.content[0];
                let parsed: Value = serde_json::from_str(text).unwrap();
                parsed
                    .get("applied")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            }));
        }

        let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let ok_count = results.iter().filter(|&&b| b).count();
        assert_eq!(
            ok_count, 1,
            "exactly one concurrent edit must apply while the second rejects cleanly under .tarkik/edit.lock"
        );
    }
}
