//! Stress benchmark: 25,000+ lines monolithic source file parsing, symbol extraction, and incremental update.

use std::fs;
use std::sync::Arc;
use std::time::Instant;
use tarkik_core::Confidence;
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::{ParserPool, TarkikParser};
use tempfile::tempdir;

/// Generates a valid Rust source file containing 25,000+ lines of realistic code.
fn generate_large_rust_file(total_target_lines: usize) -> (String, usize, usize) {
    let mut code = String::with_capacity(3 * 1024 * 1024);
    code.push_str("//! Auto-generated 25,000+ line monolithic system file.\n\n");
    code.push_str("use std::collections::HashMap;\nuse std::sync::Arc;\n\n");

    let mut struct_count = 0;
    let mut function_count = 0;

    while code.lines().count() < total_target_lines {
        struct_count += 1;
        code.push_str(&format!(
            "/// Service container component #{struct_count}.\n\
             pub struct ComponentService{struct_count} {{\n\
             \x20   pub id: u64,\n\
             \x20   pub name: String,\n\
             \x20   pub active: bool,\n\
             }}\n\n"
        ));

        code.push_str(&format!(
            "impl ComponentService{struct_count} {{\n\
             \x20   /// Initializes component instance.\n\
             \x20   pub fn new(id: u64, name: &str) -> Self {{\n\
             \x20       Self {{\n\
             \x20           id,\n\
             \x20           name: name.to_string(),\n\
             \x20           active: true,\n\
             \x20       }}\n\
             \x20   }}\n\n\
             \x20   /// Executes processing routine.\n\
             \x20   pub fn process_data(&mut self, factor: u32, offset: i64) -> i64 {{\n\
             \x20       let base = (self.id as i64) * (factor as i64);\n\
             \x20       base + offset\n\
             \x20   }}\n\
             }}\n\n"
        ));
        function_count += 2;

        // Add free-standing utility function
        function_count += 1;
        code.push_str(&format!(
            "/// Free-standing utility calculation #{function_count}.\n\
             pub fn compute_metrics_{function_count}(input_val: f64, iterations: u32) -> f64 {{\n\
             \x20   let mut acc = input_val;\n\
             \x20   for i in 0..iterations {{\n\
             \x20       acc += (i as f64) * 0.1;\n\
             \x20   }}\n\
             \x20   acc\n\
             }}\n\n"
        ));
    }

    (code, struct_count, function_count)
}

/// Generates a valid Python source file containing 25,000+ lines of realistic code.
fn generate_large_python_file(total_target_lines: usize) -> (String, usize, usize) {
    let mut code = String::with_capacity(3 * 1024 * 1024);
    code.push_str("\"\"\"Auto-generated 25,000+ line Python monolithic service module.\"\"\"\n\n");
    code.push_str("import os\nfrom typing import Dict, List, Optional\n\n");

    let mut class_count = 0;
    let mut function_count = 0;

    while code.lines().count() < total_target_lines {
        class_count += 1;
        code.push_str(&format!(
            "class PipelineHandler{class_count}:\n\
             \x20   \"\"\"Handles pipeline stage #{class_count}.\"\"\"\n\
             \x20   def __init__(self, stage_id: int, name: str):\n\
             \x20       self.stage_id = stage_id\n\
             \x20       self.name = name\n\
             \x20       self._cached_results = []\n\n\
             \x20   def execute_stage(self, items: List[str], timeout: float = 30.0) -> bool:\n\
             \x20       \"\"\"Executes pipeline tasks.\"\"\"\n\
             \x20       if not items:\n\
             \x20           return False\n\
             \x20       self._cached_results.extend(items)\n\
             \x20       return True\n\n"
        ));
        function_count += 2; // __init__ and execute_stage

        function_count += 1;
        code.push_str(&format!(
            "def process_batch_items_{function_count}(batch_id: str, limit: int = 100) -> Dict[str, int]:\n\
             \x20   \"\"\"Utility function #{function_count} to process items.\"\"\"\n\
             \x20   result = {{}}\n\
             \x20   for i in range(limit):\n\
             \x20       result[f\"item_{{i}}\"] = i * 2\n\
             \x20   return result\n\n"
        ));
    }

    (code, class_count, function_count)
}

#[test]
fn test_stress_25k_lines_rust_file() {
    let (code, expected_structs, expected_functions) = generate_large_rust_file(25_100);
    let line_count = code.lines().count();
    let file_size_bytes = code.len();

    assert!(
        line_count >= 25_000,
        "Generated file must have >= 25,000 lines (got {line_count})"
    );

    let dir = tempdir().unwrap();
    let file_path = dir.path().join("monolith_25k.rs");
    fs::write(&file_path, &code).unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let adapter = registry.get(SupportedLanguage::Rust).unwrap();
    let mut parser = TarkikParser::new(adapter).unwrap();

    // 1. Benchmark full parsing and AST generation
    let parse_start = Instant::now();
    let parsed = parser
        .parse(&code)
        .expect("Failed to parse 25,000-line Rust file");
    let parse_duration = parse_start.elapsed();

    // 2. Validate extracted syntax tree and declarations
    assert_eq!(parsed.language, SupportedLanguage::Rust);
    assert!(!parsed.has_errors());
    assert_eq!(parsed.syntax_health(), 1.0);

    let total_expected_symbols = expected_structs + expected_functions;
    assert_eq!(
        parsed.declarations.len(),
        total_expected_symbols,
        "Mismatch in extracted declaration count"
    );

    // Verify confidence invariant
    for decl in &parsed.declarations {
        assert_eq!(decl.confidence, Confidence::Confirmed);
    }

    // 3. Benchmark Incremental Re-parsing on 25k-line file
    // Modify a single character inside a function near line 10,000
    let target_sub = "let base = (self.id as i64) * (factor as i64);";
    let replace_sub = "let base = (self.id as i64) * (factor as i64) + 1;";
    let modify_start = code.find(target_sub).expect("Target snippet not found");
    let old_end = modify_start + target_sub.len();
    let new_end = modify_start + replace_sub.len();

    let mut modified_code = code.clone();
    modified_code.replace_range(modify_start..old_end, replace_sub);

    let edit = tree_sitter::InputEdit {
        start_byte: modify_start,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: tree_sitter::Point::new(100, 4),
        old_end_position: tree_sitter::Point::new(100, 4 + target_sub.len()),
        new_end_position: tree_sitter::Point::new(100, 4 + replace_sub.len()),
    };

    let incremental_start = Instant::now();
    let reparsed = parser
        .parse_incremental_with_edit(&modified_code, parsed.tree.clone(), &edit)
        .expect("Incremental re-parse failed on 25k file");
    let incremental_duration = incremental_start.elapsed();

    assert_eq!(reparsed.declarations.len(), total_expected_symbols);
    assert!(!reparsed.has_errors());

    println!("\n=== Rust 25,000-Line Stress Test Results ===");
    println!("Total Lines:              {}", line_count);
    println!(
        "File Payload Size:        {:.2} MB ({} bytes)",
        file_size_bytes as f64 / (1024.0 * 1024.0),
        file_size_bytes
    );
    println!(
        "Extracted Symbols:        {} ({} structs, {} functions/methods)",
        total_expected_symbols, expected_structs, expected_functions
    );
    println!("Full Parse + Extract:     {:.2?}", parse_duration);
    println!(
        "Throughput:               {:.2} lines/sec ({:.2} MB/sec)",
        line_count as f64 / parse_duration.as_secs_f64(),
        (file_size_bytes as f64 / (1024.0 * 1024.0)) / parse_duration.as_secs_f64()
    );
    println!("Incremental Re-Parse:     {:.3?}", incremental_duration);
    println!("============================================");

    // Assert that incremental re-parsing on 25,000 lines finishes under 1 second
    assert!(
        incremental_duration.as_millis() < 1000,
        "Incremental re-parse took too long: {:?}",
        incremental_duration
    );
}

#[test]
fn test_stress_25k_lines_python_file() {
    let (code, expected_classes, expected_functions) = generate_large_python_file(25_100);
    let line_count = code.lines().count();
    let file_size_bytes = code.len();

    assert!(
        line_count >= 25_000,
        "Generated file must have >= 25,000 lines (got {line_count})"
    );

    let dir = tempdir().unwrap();
    let file_path = dir.path().join("monolith_25k.py");
    fs::write(&file_path, &code).unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(registry);

    let parse_start = Instant::now();
    let parsed = pool
        .parse_source(SupportedLanguage::Python, &code)
        .expect("Failed to parse 25,000-line Python file");
    let parse_duration = parse_start.elapsed();

    assert_eq!(parsed.language, SupportedLanguage::Python);
    assert!(!parsed.has_errors());
    assert_eq!(parsed.syntax_health(), 1.0);

    let total_expected_symbols = expected_classes + expected_functions;
    assert_eq!(
        parsed.declarations.len(),
        total_expected_symbols,
        "Mismatch in extracted Python declaration count"
    );

    println!("\n=== Python 25,000-Line Stress Test Results ===");
    println!("Total Lines:              {}", line_count);
    println!(
        "File Payload Size:        {:.2} MB ({} bytes)",
        file_size_bytes as f64 / (1024.0 * 1024.0),
        file_size_bytes
    );
    println!(
        "Extracted Symbols:        {} ({} classes, {} functions/methods)",
        total_expected_symbols, expected_classes, expected_functions
    );
    println!("Full Parse + Extract:     {:.2?}", parse_duration);
    println!(
        "Throughput:               {:.2} lines/sec ({:.2} MB/sec)",
        line_count as f64 / parse_duration.as_secs_f64(),
        (file_size_bytes as f64 / (1024.0 * 1024.0)) / parse_duration.as_secs_f64()
    );
    println!("==============================================");
}
