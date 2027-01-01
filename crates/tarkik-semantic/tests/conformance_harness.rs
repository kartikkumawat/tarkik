//! Executable Language-Agnostic Conformance Test Harness & Gap Reporter (P0, issue #30).
//!
//! - Zero hardcoded language switch: parser contract fixtures load from `tests/conformance/parser_contract.toml`.
//! - Actually EXECUTES every case in `tests/conformance/manifest.toml` against Tarkik's real
//!   engines (`ParserPool`, `cfg`, `dfg`, `oop`) and evaluates every declared assertion.
//! - Rejects path traversal on optional `fixture` paths and rejects unknown assertion kinds.
//! - Strictly separates:
//!   1. Test inventory coverage
//!   2. Test execution results (`passed` / `failed` / `not_executed`)
//!   3. Implementation verification (`verified` only for passing non-stale statuses)
//! - Emits `target/conformance/conformance-report.md` and `conformance-report.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::cfg::{extract_function_cfgs_with_language, CfgEdgeKind, CfgNodeKind};
use tarkik_parser::dfg::extract_function_dfgs_with_language;
use tarkik_parser::ParserPool;
use tarkik_semantic::{extract_oop_relations, OopRelationKind};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn load_toml_value(rel_path: &str) -> toml::Value {
    let path = workspace_root().join(rel_path);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    toml::from_str(&raw).unwrap_or_else(|e| panic!("failed to parse {}: {e}", path.display()))
}

fn load_safe_fixture(rel_fixture: &str) -> String {
    let p = Path::new(rel_fixture);
    assert!(
        !p.is_absolute()
            && !p
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_))),
        "unsafe fixture path rejected: '{rel_fixture}'"
    );
    let base = workspace_root()
        .join("tests")
        .join("conformance")
        .canonicalize()
        .expect("canonicalize conformance root");
    let full = base.join(p);
    let canon = full
        .canonicalize()
        .unwrap_or_else(|e| panic!("missing conformance fixture '{}': {e}", full.display()));
    assert!(
        canon.starts_with(&base),
        "symlink/path escape rejected for fixture '{rel_fixture}'"
    );
    fs::read_to_string(&canon)
        .unwrap_or_else(|e| panic!("failed reading fixture '{}': {e}", canon.display()))
}

fn is_strict_verified_status(status: &str) -> bool {
    matches!(
        status,
        "unit_verified" | "integration_verified" | "e2e_verified" | "real_project_verified"
    )
}

#[derive(serde::Serialize)]
struct CaseExecutionRecord {
    id: String,
    construct: String,
    language: String,
    status: String,
    detail: Option<String>,
}

#[derive(serde::Serialize)]
struct LanguageGapSummary {
    language: String,
    applicable_constructs: usize,
    verified: usize,
    partial: usize,
    missing_impl: usize,
    untracked_test_gap: usize,
    not_applicable: usize,
    lng_contract_executed: bool,
    grammar_named_node_kinds: usize,
}

#[derive(serde::Serialize)]
struct ConformanceReport {
    languages_audited: usize,
    constructs_audited: usize,
    manifest_cases: usize,
    manifest_executed: usize,
    manifest_passed: usize,
    manifest_failed: usize,
    manifest_not_executed: usize,
    lng_contract_passed: usize,
    lng_contract_skipped_dynamic: usize,
    extensions_checked: usize,
    total_applicable_pairs: usize,
    test_inventory_covered_pairs: usize,
    required_suite_ids: usize,
    required_suite_missing: Vec<String>,
    per_language: Vec<LanguageGapSummary>,
    executions: Vec<CaseExecutionRecord>,
}

fn eval_assertion(
    pool: &ParserPool,
    registry: &LanguageRegistry,
    lang: SupportedLanguage,
    source: &str,
    kind: &str,
    expected: &str,
) -> Result<(), String> {
    let ts_lang = registry
        .get(lang)
        .ok_or_else(|| format!("grammar unavailable for {lang}"))?
        .tree_sitter_language();

    match kind {
        "declaration_present" => {
            let parsed = pool
                .parse_source(lang, source)
                .map_err(|e| format!("parse error: {e}"))?;
            let found = parsed.declarations.iter().any(|d| d.name == expected);
            if found {
                Ok(())
            } else {
                let got: Vec<&str> = parsed
                    .declarations
                    .iter()
                    .map(|d| d.name.as_str())
                    .collect();
                Err(format!("expected declaration '{expected}', got {got:?}"))
            }
        }
        "declaration_is_async" => {
            let (name, want) = expected
                .split_once(':')
                .ok_or_else(|| format!("expected 'name:true|false', got '{expected}'"))?;
            let want_async: bool = want
                .parse()
                .map_err(|_| format!("invalid bool in '{expected}'"))?;
            let parsed = pool
                .parse_source(lang, source)
                .map_err(|e| format!("parse error: {e}"))?;
            let decl = parsed
                .declarations
                .iter()
                .find(|d| d.name == name)
                .ok_or_else(|| format!("declaration '{name}' not found"))?;
            if decl.is_async == want_async {
                Ok(())
            } else {
                Err(format!(
                    "expected '{name}' is_async={want_async}, got {}",
                    decl.is_async
                ))
            }
        }
        "declaration_param_count" => {
            let (name, want) = expected
                .split_once(':')
                .ok_or_else(|| format!("expected 'name:count', got '{expected}'"))?;
            let want_n: usize = want
                .parse()
                .map_err(|_| format!("invalid count in '{expected}'"))?;
            let parsed = pool
                .parse_source(lang, source)
                .map_err(|e| format!("parse error: {e}"))?;
            let decl = parsed
                .declarations
                .iter()
                .find(|d| d.name == name)
                .ok_or_else(|| format!("declaration '{name}' not found"))?;
            if decl.parameters.len() == want_n {
                Ok(())
            } else {
                Err(format!(
                    "expected '{name}' param_count={want_n}, got {}",
                    decl.parameters.len()
                ))
            }
        }
        "cfg_loop_count"
        | "cfg_loop_count_exact"
        | "cfg_loop_back_edge_count"
        | "cfg_loop_back_edge_count_exact" => {
            let want_n: usize = expected
                .parse()
                .map_err(|_| format!("invalid count in '{expected}'"))?;
            let cfgs = extract_function_cfgs_with_language(lang, ts_lang, source.as_bytes())
                .map_err(|e| format!("CFG error: {e}"))?;
            let got = match kind {
                "cfg_loop_count" | "cfg_loop_count_exact" => cfgs
                    .iter()
                    .map(|c| {
                        c.nodes
                            .iter()
                            .filter(|n| matches!(n.kind, CfgNodeKind::LoopHeader { .. }))
                            .count()
                    })
                    .max()
                    .unwrap_or(0),
                _ => cfgs
                    .iter()
                    .map(|c| {
                        c.edges
                            .iter()
                            .filter(|e| e.kind == CfgEdgeKind::LoopBack)
                            .count()
                    })
                    .max()
                    .unwrap_or(0),
            };
            let ok = if kind.ends_with("_exact") {
                got == want_n
            } else {
                got >= want_n
            };
            if ok {
                Ok(())
            } else {
                Err(format!(
                    "CFG assertion '{kind}' expected {want_n}, got {got}"
                ))
            }
        }
        "cfg_loop_header"
        | "cfg_loop_back"
        | "cfg_branch"
        | "cfg_early_return"
        | "cfg_exception_handler"
        | "cfg_finally_block"
        | "cfg_async_suspend" => {
            let cfgs = extract_function_cfgs_with_language(lang, ts_lang, source.as_bytes())
                .map_err(|e| format!("CFG error: {e}"))?;
            let ok = match kind {
                "cfg_loop_header" => cfgs.iter().any(|c| {
                    c.nodes
                        .iter()
                        .any(|n| matches!(n.kind, CfgNodeKind::LoopHeader { .. }))
                }),
                "cfg_loop_back" => cfgs
                    .iter()
                    .any(|c| c.edges.iter().any(|e| e.kind == CfgEdgeKind::LoopBack)),
                "cfg_branch" => cfgs.iter().any(|c| {
                    c.nodes
                        .iter()
                        .any(|n| matches!(n.kind, CfgNodeKind::Branch { .. }))
                }),
                "cfg_early_return" => cfgs
                    .iter()
                    .any(|c| c.edges.iter().any(|e| e.kind == CfgEdgeKind::EarlyReturn)),
                "cfg_exception_handler" => cfgs.iter().any(|c| {
                    c.nodes
                        .iter()
                        .any(|n| matches!(n.kind, CfgNodeKind::ExceptionHandler { .. }))
                }),
                "cfg_finally_block" => cfgs.iter().any(|c| {
                    c.nodes
                        .iter()
                        .any(|n| matches!(n.kind, CfgNodeKind::FinallyBlock { .. }))
                }),
                "cfg_async_suspend" => cfgs
                    .iter()
                    .any(|c| c.edges.iter().any(|e| e.kind == CfgEdgeKind::AsyncSuspend)),
                _ => false,
            };
            if ok {
                Ok(())
            } else {
                Err(format!("CFG assertion '{kind}' not satisfied"))
            }
        }
        "dfg_use_count_min" => {
            let (name, want) = expected
                .split_once(':')
                .ok_or_else(|| format!("expected 'name:min_uses', got '{expected}'"))?;
            let min_uses: usize = want
                .parse()
                .map_err(|_| format!("invalid count in '{expected}'"))?;
            let dfgs = extract_function_dfgs_with_language(lang, ts_lang, source.as_bytes())
                .map_err(|e| format!("DFG error: {e}"))?;
            let got = dfgs
                .iter()
                .flat_map(|d| d.bindings.iter())
                .filter(|b| b.name == name)
                .map(|b| b.uses.len())
                .max()
                .unwrap_or(0);
            if got >= min_uses {
                Ok(())
            } else {
                Err(format!(
                    "DFG '{name}' expected >= {min_uses} uses, got {got}"
                ))
            }
        }
        "dfg_binding_present"
        | "dfg_reassigned"
        | "dfg_unused_contains"
        | "dfg_captured_escapes" => {
            let dfgs = extract_function_dfgs_with_language(lang, ts_lang, source.as_bytes())
                .map_err(|e| format!("DFG error: {e}"))?;
            let ok = match kind {
                "dfg_binding_present" => dfgs
                    .iter()
                    .any(|d| d.bindings.iter().any(|b| b.name == expected)),
                "dfg_reassigned" => dfgs.iter().any(|d| {
                    d.bindings
                        .iter()
                        .any(|b| b.name == expected && !b.reassigned_lines.is_empty())
                }),
                "dfg_unused_contains" => dfgs
                    .iter()
                    .any(|d| d.unused_bindings().iter().any(|b| b.name == expected)),
                "dfg_captured_escapes" => dfgs.iter().any(|d| {
                    d.bindings
                        .iter()
                        .any(|b| b.name == expected && b.escapes_or_returned)
                }),
                _ => false,
            };
            if ok {
                Ok(())
            } else {
                Err(format!("DFG assertion '{kind}({expected})' not satisfied"))
            }
        }
        "oop_relation" | "oop_relation_absent" => {
            let parsed = pool
                .parse_source(lang, source)
                .map_err(|e| format!("parse error: {e}"))?;
            let rels = extract_oop_relations(lang, parsed.tree.root_node(), source.as_bytes());
            let (kind_str, pair) = expected
                .split_once(':')
                .ok_or_else(|| format!("invalid {kind} spec '{expected}'"))?;
            let (src_t, tgt_t) = pair
                .split_once("->")
                .ok_or_else(|| format!("invalid {kind} pair '{expected}'"))?;
            let want_kind = match kind_str {
                "extends" => OopRelationKind::Extends,
                "implements" => OopRelationKind::Implements,
                "embeds" => OopRelationKind::Embeds,
                other => return Err(format!("unknown OOP relation kind '{other}'")),
            };
            let found = rels
                .iter()
                .any(|r| r.kind == want_kind && r.source_type == src_t && r.target_type == tgt_t);
            if kind == "oop_relation" {
                if found {
                    Ok(())
                } else {
                    Err(format!("expected OOP relation '{expected}', got {rels:?}"))
                }
            } else if !found {
                Ok(())
            } else {
                Err(format!(
                    "expected OOP relation '{expected}' to be absent, got {rels:?}"
                ))
            }
        }
        other => Err(format!("unsupported assertion kind '{other}'")),
    }
}

#[test]
fn conformance_matrix_lng_contract_and_report_generation() {
    let langs_toml = load_toml_value("capability/languages.toml");
    let constructs_toml = load_toml_value("capability/constructs.toml");
    let support_toml = load_toml_value("capability/construct_support.toml");
    let manifest_toml = load_toml_value("tests/conformance/manifest.toml");
    let contract_toml = load_toml_value("tests/conformance/parser_contract.toml");

    let lang_ids: Vec<String> = langs_toml["languages"]
        .as_array()
        .expect("languages array")
        .iter()
        .map(|l| l["id"].as_str().expect("lang id").to_string())
        .collect();
    let lang_set: BTreeSet<&str> = lang_ids.iter().map(String::as_str).collect();

    let constructs = constructs_toml["constructs"]
        .as_array()
        .expect("constructs array");
    let mut construct_ids = BTreeSet::new();
    for c in constructs {
        let id = c["id"].as_str().expect("construct id");
        assert!(
            construct_ids.insert(id),
            "duplicate construct id '{id}' in constructs.toml"
        );
    }

    // 1. Load registry-driven parser contract fixtures (no hardcoded Rust match arm!).
    let mut contract_map: BTreeMap<&str, &toml::map::Map<String, toml::Value>> = BTreeMap::new();
    for entry in contract_toml["languages"]
        .as_array()
        .expect("parser_contract languages")
    {
        let t = entry.as_table().expect("contract table");
        let id = t["id"].as_str().expect("contract id");
        contract_map.insert(id, t);
    }

    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));
    let mut lng_passed = 0usize;
    let mut lng_skipped_dynamic = 0usize;
    let mut executed_langs = BTreeSet::new();
    let mut named_node_counts: BTreeMap<String, usize> = BTreeMap::new();

    for lang_id in &lang_ids {
        let Some(lang) = LanguageRegistry::parse_language_name(lang_id) else {
            panic!("language '{lang_id}' in languages.toml has no SupportedLanguage mapping");
        };
        let samples = contract_map.get(lang_id.as_str()).unwrap_or_else(|| {
            panic!("missing parser_contract.toml entry for registered language '{lang_id}'")
        });
        let Some(adapter) = registry.get(lang) else {
            lng_skipped_dynamic += 1;
            continue;
        };

        let ts_lang = adapter.tree_sitter_language();
        let named_kinds = (0..ts_lang.node_kind_count() as u16)
            .filter(|&id| ts_lang.node_kind_is_named(id))
            .count();
        assert!(
            named_kinds > 0,
            "grammar '{lang_id}' reported 0 named AST node kinds"
        );
        named_node_counts.insert(lang_id.clone(), named_kinds);

        let minimal = samples["minimal"].as_str().expect("minimal");
        let comment_only = samples["comment_only"].as_str().expect("comment_only");
        let malformed = samples["malformed"].as_str().expect("malformed");
        let truncated = samples["truncated"].as_str().expect("truncated");

        let p1 = pool.parse_source(lang, minimal).expect("LNG-001 parse");
        let p2 = pool
            .parse_source(lang, minimal)
            .expect("LNG-022 repeat parse");
        let norm = |p: &tarkik_parser::ParsedFile| -> Vec<(String, String, bool)> {
            p.declarations
                .iter()
                .map(|d| (format!("{:?}", d.kind), d.name.clone(), d.is_async))
                .collect()
        };
        assert_eq!(
            norm(&p1),
            norm(&p2),
            "LNG-022 non-deterministic for {lang_id}"
        );

        let p_crlf = pool
            .parse_source(lang, &minimal.replace('\n', "\r\n"))
            .expect("LNG-012 CRLF");
        assert_eq!(
            norm(&p1),
            norm(&p_crlf),
            "LNG-012 LF/CRLF mismatch for {lang_id}"
        );

        let p_empty = pool.parse_source(lang, "").expect("LNG-002 empty");
        assert_eq!(p_empty.declarations.len(), 0, "LNG-002 for {lang_id}");

        let p_comment = pool
            .parse_source(lang, comment_only)
            .expect("LNG-003 comments");
        assert_eq!(p_comment.declarations.len(), 0, "LNG-003 for {lang_id}");

        let _ = pool.parse_source(lang, malformed);
        let _ = pool.parse_source(lang, truncated);

        // Metamorphic invariance: prepending comments + blank lines preserves normalized decl tuples
        let p_meta = pool
            .parse_source(lang, &format!("{comment_only}\n\n{minimal}"))
            .expect("metamorphic comment-insertion");
        assert_eq!(
            norm(&p1),
            norm(&p_meta),
            "metamorphic comment/whitespace invariance failed for {lang_id}"
        );

        executed_langs.insert(lang_id.as_str());
        lng_passed += 1;
    }

    // 2. Per-extension independence check (LNG-017 / LNG-018) across all registered extensions.
    let extensions_toml = load_toml_value("capability/extensions.toml");
    let mut extensions_checked = 0usize;
    for ext_entry in extensions_toml["extensions"]
        .as_array()
        .expect("extensions array")
    {
        let ext = ext_entry["extension"].as_str().expect("extension");
        let expected_lang = ext_entry["language"].as_str().expect("extension language");
        let detected = SupportedLanguage::from_path(Path::new(&format!("fixture{ext}")))
            .unwrap_or_else(|| panic!("extension '{ext}' failed SupportedLanguage::from_path"));
        assert_eq!(
            detected.as_str(),
            expected_lang,
            "extension mismatch for '{ext}'"
        );
        extensions_checked += 1;
    }

    // 3. ACTUALLY EXECUTE every case in manifest.toml and record passed / failed / not_executed.
    let cases = manifest_toml["cases"].as_array().expect("manifest cases");
    let mut seen_case_ids = BTreeSet::new();
    let mut manifest_pairs = BTreeSet::new();
    let mut executions = Vec::new();
    let mut manifest_executed = 0usize;
    let mut manifest_passed = 0usize;
    let mut manifest_failed = 0usize;
    let mut manifest_not_executed = 0usize;
    let mut failures = Vec::new();

    for case in cases {
        let cid = case["id"].as_str().expect("case id");
        assert!(
            seen_case_ids.insert(cid),
            "duplicate manifest case id '{cid}'"
        );
        let construct = case["construct"].as_str().expect("case construct");
        assert!(
            construct_ids.contains(construct),
            "case '{cid}' references unknown construct '{construct}'"
        );
        let lang_id = case["language"].as_str().expect("case language");
        assert!(
            lang_set.contains(lang_id),
            "case '{cid}' references unknown language '{lang_id}'"
        );
        let assertions = case["assertions"].as_array().expect("case assertions");
        assert!(
            !assertions.is_empty(),
            "case '{cid}' must have >=1 assertion"
        );

        manifest_pairs.insert((construct, lang_id));

        let lang = LanguageRegistry::parse_language_name(lang_id).expect("valid lang");
        if registry.get(lang).is_none() {
            manifest_not_executed += 1;
            executions.push(CaseExecutionRecord {
                id: cid.to_string(),
                construct: construct.to_string(),
                language: lang_id.to_string(),
                status: "not_executed".to_string(),
                detail: Some("dynamic grammar unavailable in this build".to_string()),
            });
            continue;
        }

        let source = if let Some(inline) = case.get("source").and_then(|v| v.as_str()) {
            inline.to_string()
        } else if let Some(fix) = case.get("fixture").and_then(|v| v.as_str()) {
            load_safe_fixture(fix)
        } else {
            panic!("manifest case '{cid}' must specify 'source' or 'fixture'");
        };

        manifest_executed += 1;
        let mut case_errs = Vec::new();
        for a in assertions {
            let akind = a["kind"].as_str().expect("assertion kind");
            let aexp = a["expected"].as_str().expect("assertion expected");
            if let Err(e) = eval_assertion(&pool, &registry, lang, &source, akind, aexp) {
                case_errs.push(e);
            }
        }
        if !case_errs.is_empty() {
            let joined = case_errs.join("; ");
            manifest_failed += 1;
            failures.push(format!("{cid}: {joined}"));
            executions.push(CaseExecutionRecord {
                id: cid.to_string(),
                construct: construct.to_string(),
                language: lang_id.to_string(),
                status: "failed".to_string(),
                detail: Some(joined),
            });
        } else {
            manifest_passed += 1;
            executions.push(CaseExecutionRecord {
                id: cid.to_string(),
                construct: construct.to_string(),
                language: lang_id.to_string(),
                status: "passed".to_string(),
                detail: None,
            });
        }
    }

    // 3b. Enforce mandatory [[required_test_suites]] IDs exist and passed.
    let mut required_suite_ids = 0usize;
    let mut required_suite_missing = Vec::new();
    let passed_ids: BTreeSet<&str> = executions
        .iter()
        .filter(|e| e.status == "passed")
        .map(|e| e.id.as_str())
        .collect();
    if let Some(suites) = manifest_toml
        .get("required_test_suites")
        .and_then(|v| v.as_array())
    {
        for suite in suites {
            let s_construct = suite["construct"].as_str().expect("suite construct");
            assert!(
                construct_ids.contains(s_construct),
                "required_test_suites references unknown construct '{s_construct}'"
            );
            for req in suite["required_test_ids"]
                .as_array()
                .expect("required_test_ids")
            {
                let rid = req.as_str().expect("required test id");
                required_suite_ids += 1;
                if !seen_case_ids.contains(rid) {
                    required_suite_missing.push(format!("{rid} (missing from manifest)"));
                } else if cfg!(feature = "bundled-extra-langs") && !passed_ids.contains(rid) {
                    required_suite_missing.push(format!("{rid} (not passed)"));
                }
            }
        }
    }

    // 4. Compute Languages x Constructs gap summary strictly (no stale/unknown counted as verified).
    let mut support_map: BTreeMap<(&str, &str), (&str, &str)> = BTreeMap::new();
    for s in support_toml["construct_support"]
        .as_array()
        .expect("construct_support array")
    {
        let c = s["construct"].as_str().expect("construct");
        let l = s["language"].as_str().expect("language");
        let impl_s = s["implementation"].as_str().expect("implementation");
        let verif_s = s["verification"].as_str().expect("verification");
        support_map.insert((c, l), (impl_s, verif_s));
    }

    let mut per_language = Vec::new();
    let mut total_applicable_pairs = 0usize;
    let mut test_inventory_covered_pairs = 0usize;
    for lang_id in &lang_ids {
        let mut summary = LanguageGapSummary {
            language: lang_id.clone(),
            applicable_constructs: 0,
            verified: 0,
            partial: 0,
            missing_impl: 0,
            untracked_test_gap: 0,
            not_applicable: 0,
            lng_contract_executed: executed_langs.contains(lang_id.as_str()),
            grammar_named_node_kinds: named_node_counts.get(lang_id).copied().unwrap_or(0),
        };
        for c in constructs {
            let cid = c["id"].as_str().expect("construct id");
            let applicable = c["applicable_languages"]
                .as_array()
                .map(|a| a.iter().any(|v| v.as_str() == Some(lang_id.as_str())))
                .unwrap_or(false);
            if !applicable {
                summary.not_applicable += 1;
                continue;
            }
            summary.applicable_constructs += 1;
            total_applicable_pairs += 1;
            if manifest_pairs.contains(&(cid, lang_id.as_str())) {
                test_inventory_covered_pairs += 1;
            }
            match support_map.get(&(cid, lang_id.as_str())) {
                Some(&("supported", verif)) if is_strict_verified_status(verif) => {
                    summary.verified += 1;
                }
                Some(&("partial", _)) => summary.partial += 1,
                Some(&("missing", _)) | Some(&("planned", _)) => summary.missing_impl += 1,
                _ => summary.untracked_test_gap += 1,
            }
        }
        per_language.push(summary);
    }

    let report = ConformanceReport {
        languages_audited: lang_ids.len(),
        constructs_audited: constructs.len(),
        manifest_cases: cases.len(),
        manifest_executed,
        manifest_passed,
        manifest_failed,
        manifest_not_executed,
        lng_contract_passed: lng_passed,
        lng_contract_skipped_dynamic: lng_skipped_dynamic,
        extensions_checked,
        total_applicable_pairs,
        test_inventory_covered_pairs,
        required_suite_ids,
        required_suite_missing: required_suite_missing.clone(),
        per_language,
        executions,
    };

    let out_dir = workspace_root().join("target").join("conformance");
    fs::create_dir_all(&out_dir).expect("create target/conformance");
    fs::write(
        out_dir.join("conformance-report.json"),
        serde_json::to_string_pretty(&report).expect("serialize report"),
    )
    .expect("write json report");

    let mut md = String::new();
    md.push_str("# Tarkik Conformance & Execution Report\n\n");
    md.push_str(&format!(
        "- Languages audited: **{}** (LNG contract PASS: **{}**, dynamic unavailable: **{}**)\n\
         - Extensions independently verified: **{}**\n\
         - Canonical constructs: **{}**\n\
         - Manifest cases: **{}** (executed: **{}**, passed: **{}**, failed: **{}**, not_executed: **{}**)\n\
         - Test inventory coverage: **{} / {}** applicable pairs\n\n",
        report.languages_audited,
        report.lng_contract_passed,
        report.lng_contract_skipped_dynamic,
        report.extensions_checked,
        report.constructs_audited,
        report.manifest_cases,
        report.manifest_executed,
        report.manifest_passed,
        report.manifest_failed,
        report.manifest_not_executed,
        report.test_inventory_covered_pairs,
        report.total_applicable_pairs
    ));
    md.push_str("| Language | Applicable | Verified | Partial | Missing Impl | Untracked Test Gap | N/A | Grammar Named Nodes | LNG Contract |\n");
    md.push_str("| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |\n");
    for row in &report.per_language {
        md.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            row.language,
            row.applicable_constructs,
            row.verified,
            row.partial,
            row.missing_impl,
            row.untracked_test_gap,
            row.not_applicable,
            row.grammar_named_node_kinds,
            if row.lng_contract_executed {
                "PASS"
            } else {
                "dynamic_unavailable"
            }
        ));
    }
    fs::write(out_dir.join("conformance-report.md"), md).expect("write md report");

    #[cfg(feature = "bundled-extra-langs")]
    assert_eq!(
        manifest_not_executed, 0,
        "bundled-extra-langs build must execute all manifest cases (not_executed={manifest_not_executed})"
    );

    assert!(
        failures.is_empty(),
        "conformance manifest failures:\n{}",
        failures.join("\n")
    );
    assert!(
        required_suite_missing.is_empty(),
        "required_test_suites missing/unpassed IDs:\n{}",
        required_suite_missing.join("\n")
    );
}

#[test]
fn conformance_assertion_evaluator_catches_mutated_expectations() {
    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));
    let rs_async = "pub async fn fetch_user(id: i32) -> i32 { id }\n";
    assert!(eval_assertion(
        &pool,
        &registry,
        SupportedLanguage::Rust,
        rs_async,
        "declaration_is_async",
        "fetch_user:false"
    )
    .is_err());
    assert!(eval_assertion(
        &pool,
        &registry,
        SupportedLanguage::Rust,
        rs_async,
        "declaration_param_count",
        "fetch_user:2"
    )
    .is_err());
    assert!(eval_assertion(
        &pool,
        &registry,
        SupportedLanguage::Rust,
        "pub fn one() { loop { work(); } }\n",
        "cfg_loop_count_exact",
        "2"
    )
    .is_err());
    assert!(eval_assertion(
        &pool,
        &registry,
        SupportedLanguage::Rust,
        "pub fn two() { loop { loop { work(); } } }\n",
        "cfg_loop_count_exact",
        "1"
    )
    .is_err());
    assert!(eval_assertion(
        &pool,
        &registry,
        SupportedLanguage::Rust,
        "struct A;\n",
        "oop_relation",
        "extends:A->B"
    )
    .is_err());
    assert!(eval_assertion(
        &pool,
        &registry,
        SupportedLanguage::Rust,
        "trait Handler {}\nstruct Svc;\nimpl Handler for Svc {}\n",
        "oop_relation_absent",
        "implements:Svc->Handler"
    )
    .is_err());
    assert!(eval_assertion(
        &pool,
        &registry,
        SupportedLanguage::Rust,
        "struct A;\n",
        "oop_relation_absent",
        "extends:A->B"
    )
    .is_ok());
}
