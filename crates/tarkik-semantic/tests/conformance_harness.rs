//! Language-Agnostic Conformance Test Harness & Gap Report Generator (P0, issue #30).
//!
//! Dynamically reads `capability/languages.toml`, `capability/constructs.toml`,
//! `capability/construct_support.toml`, and `tests/conformance/manifest.toml`:
//! - Zero hardcoded language list for the `Languages x Constructs` matrix.
//! - Executes common parser contract tests (`LNG-001`, `LNG-002`, `LNG-003`, `LNG-012`,
//!   `LNG-013`, `LNG-014`, `LNG-022`) against every available registered language.
//! - Validates manifest integrity (valid construct/language IDs, non-empty assertions).
//! - Emits `target/conformance/conformance-report.md` and `conformance-report.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::ParserPool;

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

struct LangSamples {
    minimal: &'static str,
    comment_only: &'static str,
    malformed: &'static str,
    truncated: &'static str,
}

fn parser_contract_samples(lang: SupportedLanguage) -> LangSamples {
    match lang {
        SupportedLanguage::Rust => LangSamples {
            minimal: "pub fn ok() -> i32 { 1 }\n",
            comment_only: "// just a comment\n/* block */\n",
            malformed: "pub fn broken( { return ;;",
            truncated: "pub fn cut_off(a: i32",
        },
        SupportedLanguage::Python => LangSamples {
            minimal: "def ok():\n    return 1\n",
            comment_only: "# just a comment\n",
            malformed: "def broken(:\n    pass",
            truncated: "def cut_off(a,",
        },
        SupportedLanguage::JavaScript => LangSamples {
            minimal: "export function ok() { return 1; }\n",
            comment_only: "// comment\n/* block */\n",
            malformed: "export function broken( { ;;;",
            truncated: "export function cut_off(a",
        },
        SupportedLanguage::TypeScript => LangSamples {
            minimal: "export function ok(x: number): number { return x; }\n",
            comment_only: "// comment\n/* block */\n",
            malformed: "export function broken(: number { ;;;",
            truncated: "export interface Cut { a:",
        },
        SupportedLanguage::Tsx => LangSamples {
            minimal: "export function Ok() { return <div>ok</div>; }\n",
            comment_only: "// comment\n/* block */\n",
            malformed: "export function Broken() { return <div>; }",
            truncated: "export function Cut() { return <div",
        },
        SupportedLanguage::Go => LangSamples {
            minimal: "package main\nfunc Ok() int { return 1 }\n",
            comment_only: "// comment\n/* block */\n",
            malformed: "package main\nfunc Broken( { ;;;",
            truncated: "package main\nfunc Cut(a int",
        },
        SupportedLanguage::Css => LangSamples {
            minimal: ".btn { color: red; }\n",
            comment_only: "/* comment */\n",
            malformed: ".btn { color: ;;;",
            truncated: ".btn { color:",
        },
        SupportedLanguage::Html => LangSamples {
            minimal: "<html><body><p>ok</p></body></html>\n",
            comment_only: "<!-- comment -->\n",
            malformed: "<html><div><p></span></html>",
            truncated: "<html><div class=\"x",
        },
    }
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
    lng_contract_passed: usize,
    lng_contract_skipped_dynamic: usize,
    total_applicable_pairs: usize,
    test_inventory_covered_pairs: usize,
    per_language: Vec<LanguageGapSummary>,
}

#[test]
fn conformance_matrix_lng_contract_and_report_generation() {
    let langs_toml = load_toml_value("capability/languages.toml");
    let constructs_toml = load_toml_value("capability/constructs.toml");
    let support_toml = load_toml_value("capability/construct_support.toml");
    let manifest_toml = load_toml_value("tests/conformance/manifest.toml");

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

    // 1. Validate manifest integrity (every case references a real construct & language + non-empty assertions).
    let cases = manifest_toml["cases"].as_array().expect("manifest cases");
    let mut seen_case_ids = BTreeSet::new();
    for case in cases {
        let cid = case["id"].as_str().expect("case id");
        assert!(
            seen_case_ids.insert(cid),
            "duplicate manifest case id '{cid}'"
        );
        let construct = case["construct"].as_str().expect("case construct");
        assert!(
            construct_ids.contains(construct),
            "manifest case '{cid}' references unknown construct '{construct}'"
        );
        let lang = case["language"].as_str().expect("case language");
        assert!(
            lang == "all" || lang_set.contains(lang),
            "manifest case '{cid}' references unknown language '{lang}'"
        );
        let assertions = case["assertions"].as_array().expect("case assertions");
        assert!(
            !assertions.is_empty(),
            "manifest case '{cid}' must have at least one assertion"
        );
    }

    // 2. Index construct_support cells dynamically.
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

    // 3. Execute common parser contract (LNG-001, 002, 003, 012, 013, 014, 022) across available adapters.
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
            "grammar for '{lang_id}' reported 0 named AST node kinds"
        );
        named_node_counts.insert(lang_id.clone(), named_kinds);
        let samples = parser_contract_samples(lang);

        // LNG-001: minimal valid source
        let p1 = pool
            .parse_source(lang, samples.minimal)
            .unwrap_or_else(|e| panic!("LNG-001 failed for {lang_id}: {e}"));
        // LNG-022: deterministic repeated parse
        let p2 = pool
            .parse_source(lang, samples.minimal)
            .unwrap_or_else(|e| panic!("LNG-022 failed for {lang_id}: {e}"));
        assert_eq!(
            p1.declarations.len(),
            p2.declarations.len(),
            "LNG-022 non-deterministic declaration count for {lang_id}"
        );
        // LNG-012: LF vs CRLF equivalence
        let crlf = samples.minimal.replace('\n', "\r\n");
        let p_crlf = pool
            .parse_source(lang, &crlf)
            .unwrap_or_else(|e| panic!("LNG-012 failed for {lang_id}: {e}"));
        assert_eq!(
            p1.declarations.len(),
            p_crlf.declarations.len(),
            "LNG-012 LF/CRLF declaration mismatch for {lang_id}"
        );
        // LNG-002: empty input
        let p_empty = pool
            .parse_source(lang, "")
            .unwrap_or_else(|e| panic!("LNG-002 failed for {lang_id}: {e}"));
        assert_eq!(
            p_empty.declarations.len(),
            0,
            "LNG-002 expected 0 declarations for {lang_id}"
        );
        // LNG-003: comment-only input
        let p_comment = pool
            .parse_source(lang, samples.comment_only)
            .unwrap_or_else(|e| panic!("LNG-003 failed for {lang_id}: {e}"));
        assert_eq!(
            p_comment.declarations.len(),
            0,
            "LNG-003 false declarations on comment-only source for {lang_id}"
        );
        // LNG-013 & LNG-014: malformed and truncated inputs must not panic
        let _ = pool.parse_source(lang, samples.malformed);
        let _ = pool.parse_source(lang, samples.truncated);

        // Metamorphic invariance: prepending comments + blank lines preserves declaration names
        let commented = format!("{}\n\n{}", samples.comment_only, samples.minimal);
        let p_meta = pool.parse_source(lang, &commented).unwrap_or_else(|e| {
            panic!("metamorphic comment-invariance parse failed for {lang_id}: {e}")
        });
        let names_orig: Vec<&str> = p1.declarations.iter().map(|d| d.name.as_str()).collect();
        let names_meta: Vec<&str> = p_meta
            .declarations
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(
            names_orig, names_meta,
            "metamorphic comment/whitespace invariance failed for {lang_id}"
        );

        executed_langs.insert(lang_id.as_str());
        lng_passed += 1;
    }

    // 3b. Per-extension independence check (LNG-017 / LNG-018): every extension in extensions.toml
    // must independently resolve to its registered language (including compound .d.ts/.d.mts/.d.cts).
    let extensions_toml = load_toml_value("capability/extensions.toml");
    let mut extensions_checked = 0usize;
    for ext_entry in extensions_toml["extensions"]
        .as_array()
        .expect("extensions array")
    {
        let ext = ext_entry["extension"].as_str().expect("extension");
        let expected_lang = ext_entry["language"].as_str().expect("extension language");
        let sample_name = format!("fixture{ext}");
        let detected = SupportedLanguage::from_path(std::path::Path::new(&sample_name))
            .unwrap_or_else(|| {
                panic!("LNG-017/018: extension '{ext}' failed SupportedLanguage::from_path")
            });
        assert_eq!(
            detected.as_str(),
            expected_lang,
            "LNG-017/018: extension '{ext}' resolved to '{}', expected '{expected_lang}'",
            detected.as_str()
        );
        extensions_checked += 1;
    }
    assert!(
        extensions_checked >= 16,
        "expected >=16 registered extensions verified independently, got {extensions_checked}"
    );

    assert!(
        lng_passed >= 4,
        "expected at least the 4 bundled languages (rust, python, css, html) to run LNG contract"
    );

    // 4. Compute Languages x Constructs gap summary dynamically (separating inventory vs implementation).
    let mut manifest_pairs = BTreeSet::new();
    for case in cases {
        let cid = case["construct"].as_str().expect("case construct");
        let lang = case["language"].as_str().expect("case language");
        if lang == "all" {
            for lid in &lang_ids {
                manifest_pairs.insert((cid, lid.as_str()));
            }
        } else {
            manifest_pairs.insert((cid, lang));
        }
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
                Some(&("supported", verif)) if verif != "not_tested" && verif != "failed" => {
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
        lng_contract_passed: lng_passed,
        lng_contract_skipped_dynamic: lng_skipped_dynamic,
        total_applicable_pairs,
        test_inventory_covered_pairs,
        per_language,
    };

    // 5. Emit machine-readable JSON and human-readable Markdown reports to target/conformance/.
    let out_dir = workspace_root().join("target").join("conformance");
    fs::create_dir_all(&out_dir).expect("create target/conformance");
    let json = serde_json::to_string_pretty(&report).expect("serialize conformance report");
    fs::write(out_dir.join("conformance-report.json"), json).expect("write json report");

    let mut md = String::new();
    md.push_str("# Tarkik Conformance & Test-Gap Report\n\n");
    md.push_str(&format!(
        "- Languages audited: **{}**\n- Canonical constructs: **{}**\n- Manifest cases: **{}**\n- Test inventory coverage: **{} / {}** applicable pairs\n- LNG contract passed: **{}** (dynamic skipped in this build: **{}**)\n\n",
        report.languages_audited,
        report.constructs_audited,
        report.manifest_cases,
        report.test_inventory_covered_pairs,
        report.total_applicable_pairs,
        report.lng_contract_passed,
        report.lng_contract_skipped_dynamic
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
}
