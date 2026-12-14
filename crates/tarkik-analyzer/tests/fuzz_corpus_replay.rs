use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tarkik_analyzer::{
    check_schema_migration_drift, decode_clones_cache, extract_symbol_occ_digests_with_registry,
    load_clones_cache,
};
use tarkik_graph::SoaCsrGraph;
use tarkik_impact::{normalize_lcov_source_path, parse_lcov_to_runtime_coverage, SymbolLineSpan};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::{extract_function_cfgs, extract_function_dfgs, ParserPool};
use tempfile::tempdir;

fn collect_seed_files(target: &str) -> Vec<PathBuf> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let fuzz_root = manifest_dir.join("../../fuzz");
    let mut files = Vec::new();

    for sub in ["corpus", "artifacts"] {
        let dir = fuzz_root.join(sub).join(target);
        if !dir.is_dir() {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
                    if !name.starts_with('.') {
                        files.push(path);
                    }
                }
            }
        }
    }

    files.sort();
    files
}

fn replay_lcov_import(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let spans = [
        SymbolLineSpan {
            rel_path: "src/lib.rs".to_string(),
            symbol_name: "compute_sum".to_string(),
            start_line: 1,
            end_line: 25,
        },
        SymbolLineSpan {
            rel_path: "src/app.py".to_string(),
            symbol_name: "handle_request".to_string(),
            start_line: 5,
            end_line: 40,
        },
    ];
    let root = Path::new(".");
    let _ = normalize_lcov_source_path(text, root);
    let _ = parse_lcov_to_runtime_coverage(text, root, &spans, None);
    let _ = parse_lcov_to_runtime_coverage(text, root, &spans, Some("replay_test"));
}

fn replay_sql_migration_diff(data: &[u8]) {
    let split_idx = data.iter().position(|&b| b == 0).unwrap_or(data.len() / 2);
    let before_raw = &data[..split_idx];
    let after_raw = data.get(split_idx + 1..).unwrap_or(data);

    let before_sql = String::from_utf8_lossy(before_raw).into_owned();
    let after_text = String::from_utf8_lossy(after_raw).into_owned();

    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("migrations")).expect("mkdir migrations");
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    let sql_rel = "migrations/0001_schema.sql".to_string();
    let py_rel = "migrations/0002_orm.py".to_string();
    fs::write(root.join(&sql_rel), after_text.as_bytes()).expect("write sql");
    fs::write(root.join(&py_rel), after_text.as_bytes()).expect("write py");
    fs::write(
        root.join("src/queries.rs"),
        "pub const Q: &str = \"SELECT id, email FROM users\";\n",
    )
    .expect("write query");

    let mut before_contents = HashMap::new();
    before_contents.insert(sql_rel.clone(), before_sql);
    let modified = vec![sql_rel, py_rel];
    let _ = check_schema_migration_drift(root, &modified, &before_contents);
}

fn replay_extra_langs_parsers(data: &[u8], registry: &Arc<LanguageRegistry>, pool: &ParserPool) {
    if data.is_empty() {
        return;
    }
    let (lang, rel_path) = match data[0] % 6 {
        0 => (SupportedLanguage::Python, "fuzz.py"),
        1 => (SupportedLanguage::Rust, "fuzz.rs"),
        2 => (SupportedLanguage::Go, "fuzz.go"),
        3 => (SupportedLanguage::TypeScript, "fuzz.ts"),
        4 => (SupportedLanguage::Tsx, "fuzz.tsx"),
        _ => (SupportedLanguage::JavaScript, "fuzz.js"),
    };
    let payload = &data[1..];
    let Ok(source) = std::str::from_utf8(payload) else {
        return;
    };

    let adapter_opt = registry.get_for_path(Path::new(rel_path));
    if adapter_opt.is_some() {
        let parsed = pool.parse_source(lang, source);
        assert!(
            parsed.is_ok(),
            "registered language {lang} should parse seed {rel_path} without error"
        );
    } else {
        // Without `bundled-extra-langs`, Go/TS/TSX/JS return UnsupportedLanguage cleanly without panic.
        let _ = pool.parse_source(lang, source);
    }

    let _ = extract_function_cfgs(lang, payload);
    let _ = extract_function_dfgs(lang, payload);
    let _ = extract_symbol_occ_digests_with_registry(registry, Path::new(rel_path), payload);
}

fn replay_sidecar_deserializer(data: &[u8]) {
    let _ = decode_clones_cache(data);
    let _ = SoaCsrGraph::from_pod_slab(data);

    // Also test a 16-byte aligned, 16-byte padded buffer safely without unsafe.
    if !data.is_empty() {
        let padded_len = data.len().div_ceil(16) * 16;
        let mut raw = vec![0u8; padded_len + 16];
        let base_ptr = raw.as_ptr() as usize;
        let offset = (16 - (base_ptr % 16)) % 16;
        raw[offset..offset + data.len()].copy_from_slice(data);
        let _ = SoaCsrGraph::from_pod_slab(&raw[offset..offset + padded_len]);
    }

    let dir = tempdir().expect("tempdir");
    let tarkik_dir = dir.path().join(".tarkik");
    fs::create_dir_all(&tarkik_dir).expect("mkdir .tarkik");
    fs::write(tarkik_dir.join("clones.cache.bin"), data).expect("write clones.cache.bin");
    let loaded =
        load_clones_cache(&tarkik_dir).expect("load_clones_cache must not fail on corrupt bytes");
    let _ = loaded;
}

#[test]
fn test_fuzz_corpus_and_artifacts_replay_all_targets() {
    let lcov_files = collect_seed_files("fuzz_lcov_import");
    let mut replayed_lcov = 0usize;
    for path in &lcov_files {
        let bytes = fs::read(path).expect("read lcov seed");
        replay_lcov_import(&bytes);
        replayed_lcov += 1;
    }
    assert!(
        replayed_lcov >= 1,
        "fuzz_lcov_import replayed_files={replayed_lcov} must be >= 1"
    );

    let sql_files = collect_seed_files("fuzz_sql_migration_diff");
    let mut replayed_sql = 0usize;
    for path in &sql_files {
        let bytes = fs::read(path).expect("read sql seed");
        replay_sql_migration_diff(&bytes);
        replayed_sql += 1;
    }
    assert!(
        replayed_sql >= 1,
        "fuzz_sql_migration_diff replayed_files={replayed_sql} must be >= 1"
    );

    let parser_files = collect_seed_files("fuzz_extra_langs_parsers");
    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));
    let mut replayed_parsers = 0usize;
    for path in &parser_files {
        let bytes = fs::read(path).expect("read parser seed");
        replay_extra_langs_parsers(&bytes, &registry, &pool);
        replayed_parsers += 1;
    }
    assert!(
        replayed_parsers >= 1,
        "fuzz_extra_langs_parsers replayed_files={replayed_parsers} must be >= 1"
    );

    let sidecar_files = collect_seed_files("fuzz_sidecar_deserializer");
    let mut replayed_sidecar = 0usize;
    for path in &sidecar_files {
        let bytes = fs::read(path).expect("read sidecar seed");
        replay_sidecar_deserializer(&bytes);
        replayed_sidecar += 1;
    }
    assert!(
        replayed_sidecar >= 1,
        "fuzz_sidecar_deserializer replayed_files={replayed_sidecar} must be >= 1"
    );
}
