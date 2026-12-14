#![no_main]

use std::path::Path;

use libfuzzer_sys::fuzz_target;
use tarkik_impact::{normalize_lcov_source_path, parse_lcov_to_runtime_coverage, SymbolLineSpan};

fuzz_target!(|data: &[u8]| {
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
    let _ = parse_lcov_to_runtime_coverage(text, root, &spans, Some("fuzz_test"));
});
