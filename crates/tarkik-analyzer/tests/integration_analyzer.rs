use tarkik_analyzer::{OptimizationCategory, StaticAnalyzer};
use tempfile::TempDir;

#[test]
fn test_rule_01_allocation_in_loop() {
    let code = r#"
    fn process_data(items: &[i32]) {
        for _ in 0..10 {
            let mut temp = Vec::new();
            temp.push(1);
        }
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT001-ALLOC-IN-LOOP" && s.category == OptimizationCategory::MemoryAllocation
    });
    assert!(match_found, "Expected OPT001-ALLOC-IN-LOOP finding");
}

#[test]
fn test_rule_02_excessive_cloning() {
    let code = r#"
    fn duplicate_val(s: &String) -> String {
        let copied = s.clone();
        copied
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT002-EXCESSIVE-CLONING"
            && s.category == OptimizationCategory::ExcessiveCloning
    });
    assert!(match_found, "Expected OPT002-EXCESSIVE-CLONING finding");
}

#[test]
fn test_rule_03_stack_storage_primitive_boxing() {
    let code = r#"
    fn box_flag() -> Box<bool> {
        let b = Box::new(true);
        b
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT003-UNNECESSARY-HEAP" && s.category == OptimizationCategory::HeapAllocation
    });
    assert!(match_found, "Expected OPT003-UNNECESSARY-HEAP finding");
}

#[test]
fn test_rule_04_slow_indexed_loops() {
    let code = r#"
    fn iterate_items(v: &[u32]) {
        for i in 0..v.len() {
            println!("{}", v[i]);
        }
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT004-INDEXED-LOOP" && s.category == OptimizationCategory::SlowLoops
    });
    assert!(match_found, "Expected OPT004-INDEXED-LOOP finding");
}

#[test]
fn test_rule_05_repeated_calculations() {
    let code = r#"
    fn format_header(s: &str) {
        let a = s.trim();
        let b = s.trim();
        let c = s.trim();
        println!("{a} {b} {c}");
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT005-REPEATED-CALC"
            && s.category == OptimizationCategory::RepeatedCalculations
    });
    assert!(match_found, "Expected OPT005-REPEATED-CALC finding");
}

#[test]
fn test_rule_06_excessive_copying_pass_by_value() {
    let code = r#"
    fn read_name(name: String, tags: Vec<i32>) {
        println!("{name}: {:?}", tags);
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    assert!(suggestions
        .iter()
        .any(|s| s.rule_id == "OPT006-PASS-BY-VALUE-STRING"));
    assert!(suggestions
        .iter()
        .any(|s| s.rule_id == "OPT006-PASS-BY-VALUE-VEC"));
}

#[test]
fn test_rule_07_cache_locality_pointer_indirection() {
    let code = r#"
    struct Node {
        val: Box<Box<i32>>,
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT007-POINTER-INDIRECTION"
            && s.category == OptimizationCategory::CacheLocality
    });
    assert!(match_found, "Expected OPT007-POINTER-INDIRECTION finding");
}

#[test]
fn test_rule_08_dynamic_dispatch() {
    let code = r#"
    trait Worker {
        fn run(&self);
    }
    fn dispatch(w: &dyn Worker) {
        w.run();
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT008-DYNAMIC-DISPATCH"
            && s.category == OptimizationCategory::DynamicDispatch
    });
    assert!(match_found, "Expected OPT008-DYNAMIC-DISPATCH finding");
}

#[test]
fn test_rule_09_excessive_synchronization() {
    let code = r#"
    use std::sync::Mutex;
    struct Store {
        data: Mutex<Vec<u32>>,
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT009-MUTEX-CONTENTION"
            && s.category == OptimizationCategory::Synchronization
    });
    assert!(match_found, "Expected OPT009-MUTEX-CONTENTION finding");
}

#[test]
fn test_rule_10_memory_leaks() {
    let code = r#"
    fn leak_buffer(b: Box<[u8]>) {
        Box::leak(b);
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT010-EXPLICIT-LEAK" && s.category == OptimizationCategory::MemoryLeaks
    });
    assert!(match_found, "Expected OPT010-EXPLICIT-LEAK finding");
}

#[test]
fn test_rule_11_slow_functions_and_cycles() {
    let code = r#"
    fn recursive_eval() {
        println!("cycling");
    }
    "#;

    let analyzer =
        StaticAnalyzer::new().with_recursive_cycles(&[vec!["recursive_eval".to_string()]]);
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT011-RECURSIVE-CYCLE" && s.category == OptimizationCategory::SlowFunctions
    });
    assert!(match_found, "Expected OPT011-RECURSIVE-CYCLE finding");
}

#[test]
fn test_rule_12_large_binary_monomorphization() {
    let code = r#"
    fn generic_heavy<T1, T2, T3, T4>(a: T1, b: T2, c: T3, d: T4) {
        println!("heavy");
    }
    "#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/lib.rs", code);

    let match_found = suggestions.iter().any(|s| {
        s.rule_id == "OPT012-MONOMORPHIZATION" && s.category == OptimizationCategory::CodeGeneration
    });
    assert!(match_found, "Expected OPT012-MONOMORPHIZATION finding");
}

#[test]
fn test_repository_analysis_and_health_score() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src");
    std::fs::create_dir_all(&src_dir).unwrap();

    let clean_code = r#"
    /// High-performance calculator.
    pub fn compute_sum(values: &[i64]) -> i64 {
        values.iter().sum()
    }
    "#;
    std::fs::write(src_dir.join("calc.rs"), clean_code).unwrap();

    let analyzer = StaticAnalyzer::new();
    let report = analyzer.analyze_repository(tmp.path()).unwrap();

    assert_eq!(report.files_analyzed, 1);
    assert!(
        report.health_score >= 95.0,
        "Expected high health score for clean code: {}",
        report.health_score
    );
}

#[test]
fn test_python_optimization_rules() {
    let py_code = r#"
def process_items(items):
    for i in range(len(items)):
        buf = list()
        buf.append(items[i])
"#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/pipeline.py", py_code);

    let has_loop_rule = suggestions
        .iter()
        .any(|s| s.rule_id == "OPT004-INDEXED-LOOP");
    let has_alloc_rule = suggestions
        .iter()
        .any(|s| s.rule_id == "OPT001-ALLOC-IN-LOOP");

    assert!(has_loop_rule, "Expected Python OPT004-INDEXED-LOOP finding");
    assert!(
        has_alloc_rule,
        "Expected Python OPT001-ALLOC-IN-LOOP finding"
    );
}

#[test]
fn test_inline_comment_suppression() {
    let suppressed_code = r#"
fn run_clone() {
    // tarkik:allow(OPT002-EXCESSIVE-CLONING)
    let s = String::from("hello").clone();
    // tarkik-ignore
    let s2 = String::from("world").clone();
}
"#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("src/suppressed.rs", suppressed_code);

    assert!(
        suggestions.is_empty(),
        "Expected suggestions to be suppressed by inline comments, but found: {:?}",
        suggestions
    );
}

#[test]
fn test_test_context_detection() {
    let test_file_code = r#"
#[test]
fn test_duplicate() {
    let s = String::from("abc").clone();
    assert_eq!(s, "abc");
}
"#;

    let analyzer = StaticAnalyzer::new();
    let suggestions = analyzer.analyze_source("tests/sample_test.rs", test_file_code);

    assert!(!suggestions.is_empty());
    assert!(
        suggestions.iter().all(|s| s.is_test),
        "Expected all suggestions in test file to have is_test = true"
    );
}

#[test]
fn test_static_analyzer_with_registry_and_applicability() {
    use std::sync::Arc;
    use tarkik_language::LanguageRegistry;

    let registry = Arc::new(LanguageRegistry::new());
    let analyzer = StaticAnalyzer::with_registry(Arc::clone(&registry));
    assert!(Arc::ptr_eq(analyzer.registry(), &registry));

    // Rust-only repo has applicable optimization rules.
    let rust_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        rust_dir.path().join("main.rs"),
        "fn main() { let s = String::from(\"hi\").clone(); let _ = s; }\n",
    )
    .unwrap();
    let rust_report = analyzer.analyze_repository(rust_dir.path()).unwrap();
    assert_eq!(rust_report.files_analyzed, 1);
    assert_eq!(rust_report.optimization_applicable_files, 1);
    assert!(rust_report.has_applicable_optimization_rules());

    // JS/JSX-only repo has 0 applicable optimization rules (must not imply 100.0 optimization audit).
    let js_dir = tempfile::tempdir().unwrap();
    std::fs::write(
        js_dir.path().join("App.jsx"),
        "export function App() { return <div>hello</div>; }\n",
    )
    .unwrap();
    let js_report = analyzer.analyze_repository(js_dir.path()).unwrap();
    assert_eq!(js_report.files_analyzed, 1);
    assert_eq!(js_report.optimization_applicable_files, 0);
    assert!(!js_report.has_applicable_optimization_rules());
}
