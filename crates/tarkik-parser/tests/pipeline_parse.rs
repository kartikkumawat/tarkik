//! Integration test for parsing pipeline, incremental updates, and grammar extraction.

use std::fs;
use std::sync::Arc;
use tarkik_core::{Confidence, SymbolKind, Visibility};
use tarkik_filesystem::scanner::RepositoryScanner;
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::{ParserPool, TarkikParser};
use tempfile::tempdir;

#[test]
fn test_streaming_ingestion_to_parser_pipeline() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // Create a multi-language repo structure
    fs::create_dir_all(root.join("src/services")).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();

    let rust_source = r#"
//! Core restoration engine.

use std::path::Path;

/// Primary restore coordinator.
pub struct RestoreService {
    active_jobs: usize,
}

impl RestoreService {
    /// Dispatches a restoration job for given identifier.
    pub fn restore_file(file_id: u64, dest: &Path) -> bool {
        true
    }

    fn internal_cleanup(&mut self) {
    }
}
"#;
    fs::write(root.join("src/services/restore.rs"), rust_source).unwrap();

    let python_source = r#"
"""Python utility scripts."""

from typing import List

class IngestionManager:
    """Manages file ingestion jobs."""
    def run_batch(self, batch_id: str, limit: int = 100) -> int:
        """Processes the batch."""
        return limit

def calculate_checksum(data: bytes) -> str:
    return "hash"
"#;
    fs::write(root.join("scripts/ingest.py"), python_source).unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));

    // Stream files from repository scanner
    let scanner = RepositoryScanner::new();
    let (tx, rx) = crossbeam_channel::bounded(256);
    let root_buf = root.to_path_buf();
    std::thread::spawn(move || {
        let _ = scanner.scan_repository_streaming(&root_buf, tx);
    });

    let mut parsed_count = 0;
    let mut total_symbols = 0;

    for discovered in rx {
        let path = root.join(&discovered.relative_path);
        if let Some(adapter) = registry.get_for_path(&path) {
            let lang = adapter.language();
            let content = fs::read_to_string(&path).unwrap();

            let parsed = pool.parse_source(lang, &content).unwrap();
            parsed_count += 1;
            total_symbols += parsed.declarations.len();

            assert!(!parsed.has_errors());
            assert_eq!(parsed.syntax_health(), 1.0);

            if lang == SupportedLanguage::Rust {
                let decl_names: Vec<&str> = parsed
                    .declarations
                    .iter()
                    .map(|d| d.name.as_str())
                    .collect();
                assert!(decl_names.contains(&"RestoreService"));
                assert!(decl_names.contains(&"restore_file"));
                assert!(decl_names.contains(&"internal_cleanup"));

                let restore_fn = parsed
                    .declarations
                    .iter()
                    .find(|d| d.name == "restore_file")
                    .unwrap();
                assert_eq!(restore_fn.kind, SymbolKind::Method);
                assert_eq!(restore_fn.qualified_name, "RestoreService::restore_file");
                assert_eq!(restore_fn.visibility, Visibility::Public);
                assert_eq!(restore_fn.confidence, Confidence::Confirmed);
                assert_eq!(restore_fn.parameters.len(), 2);
                assert_eq!(restore_fn.parameters[0].name, "file_id");
            } else if lang == SupportedLanguage::Python {
                let decl_names: Vec<&str> = parsed
                    .declarations
                    .iter()
                    .map(|d| d.name.as_str())
                    .collect();
                assert!(decl_names.contains(&"IngestionManager"));
                assert!(decl_names.contains(&"run_batch"));
                assert!(decl_names.contains(&"calculate_checksum"));

                let run_batch = parsed
                    .declarations
                    .iter()
                    .find(|d| d.name == "run_batch")
                    .unwrap();
                assert_eq!(run_batch.kind, SymbolKind::Method);
                assert_eq!(run_batch.qualified_name, "IngestionManager.run_batch");
                assert_eq!(run_batch.parameters.len(), 3);
            }
        }
    }

    assert_eq!(parsed_count, 2);
    assert_eq!(total_symbols, 6);
}

#[test]
fn test_incremental_reparsing_efficiency() {
    let registry = Arc::new(LanguageRegistry::new());
    let adapter = registry.get(SupportedLanguage::Rust).unwrap();
    let mut parser = TarkikParser::new(adapter).unwrap();

    let initial_code = r#"
pub fn compute_sum(a: i32, b: i32) -> i32 {
    a + b
}
"#;
    let initial_parsed = parser.parse(initial_code).unwrap();
    assert_eq!(initial_parsed.declarations.len(), 1);
    assert_eq!(initial_parsed.declarations[0].name, "compute_sum");

    // Slightly modified code (renamed function to compute_total)
    let modified_code = r#"
pub fn compute_total(a: i32, b: i32) -> i32 {
    a + b
}
"#;
    let edit = tree_sitter::InputEdit {
        start_byte: 8,
        old_end_byte: 19,
        new_end_byte: 21,
        start_position: tree_sitter::Point::new(1, 7),
        old_end_position: tree_sitter::Point::new(1, 18),
        new_end_position: tree_sitter::Point::new(1, 20),
    };

    // Pass old tree with applied InputEdit to enable Tree-sitter incremental parsing
    let reparsed = parser
        .parse_incremental_with_edit(modified_code, initial_parsed.tree.clone(), &edit)
        .unwrap();

    assert_eq!(reparsed.declarations.len(), 1);
    assert_eq!(reparsed.declarations[0].name, "compute_total");
    assert!(!reparsed.has_errors());
}

#[test]
fn test_syntax_error_resilience() {
    let registry = Arc::new(LanguageRegistry::new());
    let adapter = registry.get(SupportedLanguage::Python).unwrap();
    let mut parser = TarkikParser::new(adapter).unwrap();

    let broken_code = r#"
def valid_function():
    return 42

def broken_syntax(
    # missing parameter list close and colon
"#;
    let parsed = parser.parse(broken_code).unwrap();
    assert!(parsed.has_errors());
    assert!(parsed.syntax_health() < 1.0);
    assert!(!parsed.syntax_errors.is_empty());

    // Ensure the valid function was still extracted despite later syntax error
    let valid_fn = parsed
        .declarations
        .iter()
        .find(|d| d.name == "valid_function");
    assert!(valid_fn.is_some());
}
