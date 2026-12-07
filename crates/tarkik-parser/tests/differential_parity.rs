//! Differential parity and edge-case tests for the `Box<[KindTag]>` + `TreeCursor` CST walker.
//!
//! Verifies exact parity between the C-speed `Box<[KindTag]>` + `TreeCursor` + `NonZeroU16` `field_id`
//! CST walker, the legacy `AstStackFrame` extractor, and a `tree_sitter::QueryCursor` reference
//! extractor across Rust and Python fixtures as well as UTF-8 BOM, CRLF, Latin-1, and `ERROR` nodes.
//!
//! Note: `tarkik-language` statically links `tree-sitter-rust` and `tree-sitter-python` only
//! (no `tree-sitter-typescript` crate is present in this offline workspace).

use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use streaming_iterator::StreamingIterator;
use tarkik_language::{
    LanguageAdapter, LanguageRegistry, PythonAdapter, RustAdapter, SupportedLanguage,
};
use tarkik_parser::{IngestionPipeline, KindTag, LanguageKindTable, TarkikParser};
use tempfile::tempdir;
use tree_sitter::{Query, QueryCursor};

fn assert_parser_parity(lang: SupportedLanguage, source: &[u8]) {
    let registry = Arc::new(LanguageRegistry::new());
    let adapter = registry.get(lang).unwrap();
    let mut parser = TarkikParser::new(adapter).unwrap();

    let fast = parser.parse_incremental_bytes(source, None).unwrap();
    let legacy = parser.parse_incremental_bytes_legacy(source, None).unwrap();

    assert_eq!(
        fast.declarations, legacy.declarations,
        "declarations mismatch between Box<[KindTag]> CST walker and legacy walker for {lang:?}"
    );
    assert_eq!(
        fast.imports, legacy.imports,
        "imports mismatch between Box<[KindTag]> CST walker and legacy walker for {lang:?}"
    );
    assert_eq!(
        fast.syntax_errors, legacy.syntax_errors,
        "syntax_errors mismatch between Box<[KindTag]> CST walker and legacy walker for {lang:?}"
    );
    assert_eq!(fast.source_bytes, legacy.source_bytes);
}

#[test]
fn test_differential_parity_rust_fixture_with_query_cursor() {
    let rust_fixture = br#"
//! Module documentation.

use std::collections::HashMap;
use std::sync::Arc;

pub const MAX_ITEMS: usize = 100;
pub type ItemMap = HashMap<String, u64>;

/// Service configuration.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub workers: usize,
}

pub enum EngineState {
    Idle,
    Running,
}

pub trait Runnable {
    fn start(&mut self) -> bool;
}

impl EngineConfig {
    /// Creates a new configuration.
    pub fn new(workers: usize) -> Self {
        Self { workers }
    }

    pub async fn run_async(&self, label: &str) -> Result<(), String> {
        Ok(())
    }
}

pub fn top_level_helper(a: i32, b: i32) -> i32 {
    a + b
}

macro_rules! make_id {
    ($x:expr) => {
        $x
    };
}
"#;

    assert_parser_parity(SupportedLanguage::Rust, rust_fixture);

    // Cross-check against a legacy tree_sitter::Query + QueryCursor extractor
    let adapter = RustAdapter::new();
    let ts_lang = adapter.tree_sitter_language();
    let mut parser = TarkikParser::new(Arc::new(adapter)).unwrap();
    let parsed = parser.parse_bytes(rust_fixture).unwrap();

    let query_src = r#"
        (function_item name: (identifier) @decl)
        (struct_item name: (type_identifier) @decl)
        (enum_item name: (type_identifier) @decl)
        (trait_item name: (type_identifier) @decl)
        (type_item name: (type_identifier) @decl)
        (const_item name: (identifier) @decl)
        (macro_definition name: (identifier) @decl)
    "#;
    let query = Query::new(&ts_lang, query_src).unwrap();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, parsed.tree.root_node(), rust_fixture.as_slice());
    let mut query_names = BTreeSet::new();
    while let Some(m) = matches.next() {
        for cap in m.captures {
            if let Ok(name) = cap.node.utf8_text(rust_fixture) {
                query_names.insert(name.to_string());
            }
        }
    }

    let walker_names: BTreeSet<String> =
        parsed.declarations.iter().map(|d| d.name.clone()).collect();
    assert_eq!(walker_names, query_names);
}

#[test]
fn test_differential_parity_python_fixture_with_query_cursor() {
    let python_fixture = br#"
"""Top-level Python module."""

import os
from typing import Dict, List, Optional

type UserId = int

class DataProcessor:
    """Processes incoming records."""

    def __init__(self, batch_size: int = 32):
        self.batch_size = batch_size

    async def process(self, items: List[str]) -> Dict[str, int]:
        """Async processing."""
        return {}

def standalone_fn(x: float, y: float = 1.0) -> float:
    return x + y
"#;

    assert_parser_parity(SupportedLanguage::Python, python_fixture);

    // Cross-check against a legacy tree_sitter::Query + QueryCursor extractor
    let adapter = PythonAdapter::new();
    let ts_lang = adapter.tree_sitter_language();
    let mut parser = TarkikParser::new(Arc::new(adapter)).unwrap();
    let parsed = parser.parse_bytes(python_fixture).unwrap();

    let query_src = r#"
        (function_definition name: (identifier) @decl)
        (class_definition name: (identifier) @decl)
    "#;
    let query = Query::new(&ts_lang, query_src).unwrap();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, parsed.tree.root_node(), python_fixture.as_slice());
    let mut query_names = BTreeSet::new();
    while let Some(m) = matches.next() {
        for cap in m.captures {
            if let Ok(name) = cap.node.utf8_text(python_fixture) {
                query_names.insert(name.to_string());
            }
        }
    }

    let walker_names: BTreeSet<String> =
        parsed.declarations.iter().map(|d| d.name.clone()).collect();
    assert_eq!(walker_names, query_names);
}

#[test]
fn test_bom_crlf_spans_parity() {
    // UTF-8 BOM (\u{FEFF} = EF BB BF) + CRLF (\r\n) line endings
    let rust_bom_crlf = "\u{FEFF}pub struct BomStruct {\r\n    pub val: i32,\r\n}\r\n\r\npub fn bom_fn(x: i32) -> i32 {\r\n    x + 1\r\n}\r\n";
    assert_parser_parity(SupportedLanguage::Rust, rust_bom_crlf.as_bytes());

    let python_bom_crlf =
        "\u{FEFF}class BomClass:\r\n    def method(self, a: int) -> int:\r\n        return a\r\n";
    assert_parser_parity(SupportedLanguage::Python, python_bom_crlf.as_bytes());

    let registry = Arc::new(LanguageRegistry::new());
    let mut parser = TarkikParser::new(registry.get(SupportedLanguage::Rust).unwrap()).unwrap();
    let parsed = parser.parse_bytes(rust_bom_crlf.as_bytes()).unwrap();
    let bom_fn = parsed
        .declarations
        .iter()
        .find(|d| d.name == "bom_fn")
        .unwrap();
    // Byte offset must account for 3-byte BOM and CRLF line endings
    assert!(bom_fn.span.start.byte_offset >= 3);
    assert_eq!(bom_fn.span.start.line, 5);
}

#[test]
fn test_latin1_bytes_and_error_nodes_no_panic() {
    // Latin-1 bytes (0xE9 = 'é', 0xF1 = 'ñ') in comments and invalid syntax producing ERROR nodes
    let mut rust_latin1 = Vec::new();
    rust_latin1.extend_from_slice(b"// Commentaire en Latin-1: caf\xE9, Espa\xF1a\n");
    rust_latin1.extend_from_slice(b"pub fn valid_after_latin1() -> i32 { 42 }\n");
    rust_latin1.extend_from_slice(b"pub fn broken_syntax( { @@@ \xFF\xFE\n");

    assert_parser_parity(SupportedLanguage::Rust, &rust_latin1);

    let registry = Arc::new(LanguageRegistry::new());
    let mut rust_parser =
        TarkikParser::new(registry.get(SupportedLanguage::Rust).unwrap()).unwrap();
    let parsed = rust_parser.parse_bytes(&rust_latin1).unwrap();
    assert!(parsed.has_errors());
    assert!(parsed
        .declarations
        .iter()
        .any(|d| d.name == "valid_after_latin1"));

    // Python with Latin-1 bytes in comment + invalid identifier bytes
    let mut py_latin1 = Vec::new();
    py_latin1.extend_from_slice(b"# Latin-1 comment: r\xE9sum\xE9\n");
    py_latin1.extend_from_slice(b"def valid_py_fn(x: int) -> int:\n    return x\n");
    py_latin1.extend_from_slice(b"def bad_\xE9(:\n");

    assert_parser_parity(SupportedLanguage::Python, &py_latin1);
}

#[test]
fn test_error_node_kind_id_u16_max_is_guarded() {
    let adapter = RustAdapter::new();
    let ts_lang = adapter.tree_sitter_language();
    let table = LanguageKindTable::build(SupportedLanguage::Rust, &ts_lang);

    let mut parser = TarkikParser::new(Arc::new(adapter)).unwrap();
    let parsed = parser.parse("fn broken( { @@@").unwrap();
    assert!(parsed.has_errors());

    // Verify ERROR node has kind_id == u16::MAX and tag_for_node returns KindTag::Ignore
    let mut cursor = parsed.tree.walk();
    let mut found_error = false;
    loop {
        let node = cursor.node();
        if node.is_error() {
            assert_eq!(node.kind_id(), u16::MAX);
            assert_eq!(table.tag_for_node(&node), KindTag::Ignore);
            found_error = true;
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                assert!(
                    found_error,
                    "expected at least one ERROR node in broken input"
                );
                return;
            }
        }
    }
}

#[test]
fn test_ingestion_pipeline_handles_bom_crlf_and_latin1_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();

    // File 1: UTF-8 BOM + CRLF
    fs::write(
        root.join("src/bom.rs"),
        "\u{FEFF}pub fn from_bom() -> bool {\r\n    true\r\n}\r\n",
    )
    .unwrap();

    // File 2: Latin-1 bytes in comment
    fs::write(
        root.join("src/latin1.py"),
        b"# caf\xE9\ndef from_latin1():\n    return 1\n",
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = IngestionPipeline::new(registry);
    let summary = pipeline.ingest_repository(root).unwrap();

    assert_eq!(summary.source_files_parsed, 2);
    assert_eq!(summary.total_declarations, 2);
}
