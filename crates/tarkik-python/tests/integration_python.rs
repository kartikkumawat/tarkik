//! Integration test suite verifying Python SDK bindings and Free-Threaded PEP 703 safety.

use std::fs;
use std::sync::Arc;
use std::thread;
use tempfile::TempDir;

use pyo3::prelude::*;
use tarkik::PyTarkikEngine;

/// Helper initializing a test polyglot repository on disk.
fn setup_polyglot_test_sandbox() -> TempDir {
    let tmp = TempDir::new().expect("Failed to create temporary directory");
    let root = tmp.path();

    // 1. Rust module
    let rust_dir = root.join("src");
    fs::create_dir_all(&rust_dir).unwrap();
    let rust_code = r#"
/// High-speed billing transaction processor.
pub struct PaymentService {
    active: bool,
}

impl PaymentService {
    pub fn new() -> Self {
        Self { active: true }
    }

    /// Authorizes credit card and processes payment.
    pub fn process_payment(&self, amount: f64) -> bool {
        self.verify_account();
        amount > 0.0
    }

    fn verify_account(&self) -> bool {
        self.active
    }
}
"#;
    fs::write(rust_dir.join("payment.rs"), rust_code).unwrap();

    // 2. Python module
    let py_dir = root.join("app");
    fs::create_dir_all(&py_dir).unwrap();
    let py_code = r#"
class OrderManager:
    """Manages order creation and fulfillment workflow."""
    def __init__(self, db):
        self.db = db

    def submit_order(self, order_id: str, amount: float):
        """Validates inventory and executes checkout."""
        self.validate_inventory(order_id)
        return True

    def validate_inventory(self, order_id: str):
        return True
"#;
    fs::write(py_dir.join("orders.py"), py_code).unwrap();

    tmp
}

#[test]
fn test_py_01_engine_initialization_and_overview() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None)
            .expect("Engine should initialize");

        let overview = engine
            .get_project_overview(py)
            .expect("Overview should succeed");
        assert_eq!(overview.source_files_analyzed, 2);
        assert!(overview.total_symbols_indexed >= 4);
        assert!(overview.graph_edges >= 2);
    });
}

#[test]
fn test_py_02_bm25_symbol_search() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap();

        // Exact symbol name search
        let hits = engine
            .search_symbols(py, "process_payment", Some(5))
            .unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].name, "process_payment");
        assert_eq!(hits[0].kind, "method");
        assert!(hits[0].relevance_score > 0.0);

        // Concept docstring search
        let concept_hits = engine
            .search_symbols(py, "inventory fulfillment", Some(5))
            .unwrap();
        assert!(!concept_hits.is_empty());
        assert!(concept_hits
            .iter()
            .any(|h| h.name == "submit_order" || h.name == "OrderManager"));
    });
}

#[test]
fn test_py_03_call_graph_traversal() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap();

        let cg = engine
            .get_call_graph(py, "process_payment", Some(2), Some("callees"))
            .unwrap();
        assert_eq!(cg.root_symbol, "process_payment");
        assert!(!cg.edges.is_empty());
        assert_eq!(cg.edges[0].callee_name, "verify_account");
        assert_eq!(cg.edges[0].relationship.to_uppercase(), "CALLS");
    });
}

#[test]
fn test_py_04_context_bundle_progressive_budget() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap();

        // 1. Ample token budget
        let bundle = engine
            .build_context(py, "process_payment", Some(4000), Some(2))
            .unwrap();
        assert_eq!(bundle.query, "process_payment");
        assert!(bundle.budget.tokens_used > 0);
        assert!(bundle.budget.tokens_used <= 4000);
        assert!(!bundle.level3_symbols.is_empty());
        assert!(!bundle.level4_relationships.is_empty());
        assert!(!bundle.level5_evidence.is_empty());

        let json_text = bundle.to_json(None).unwrap();
        assert!(json_text.contains("process_payment"));

        // 2. Constrained token budget
        let constrained = engine
            .build_context(py, "process_payment", Some(100), Some(2))
            .unwrap();
        assert!(constrained.budget.tokens_used <= 100);
    });
}

#[test]
fn test_py_05_source_code_and_path_security() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap();

        // Valid source line retrieval
        let excerpt = engine
            .get_source_code(py, "src/payment.rs", Some(1), Some(5))
            .unwrap();
        assert_eq!(excerpt.file_path, "src/payment.rs");
        assert_eq!(excerpt.start_line, 1);
        assert_eq!(excerpt.end_line, 5);
        assert!(excerpt.source.contains("PaymentService"));
        assert!(!excerpt.content_hash.is_empty());

        // Path traversal attack blocked
        let err = engine.get_source_code(py, "../outside.rs", None, None);
        assert!(err.is_err());
    });
}

#[test]
fn test_py_06_file_context() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap();

        let ctx = engine.get_file_context(py, "app/orders.py").unwrap();
        assert_eq!(ctx.language, "python");
        assert!(ctx.line_count > 5);
        assert!(ctx.symbols.len() >= 2);
    });
}

#[test]
fn test_py_07_incremental_update_salsa_cutoff() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap();

        // Edit internal body only (preserving signature)
        let edited_py_code = r#"
class OrderManager:
    """Manages order creation and fulfillment workflow."""
    def __init__(self, db):
        self.db = db

    def submit_order(self, order_id: str, amount: float):
        """Validates inventory and executes checkout."""
        self.validate_inventory(order_id)
        # Optimized logic
        return amount > 10.0

    def validate_inventory(self, order_id: str):
        return True
"#;
        let report = engine
            .update_file(py, "app/orders.py", edited_py_code)
            .unwrap();
        assert!(!report.requires_cross_file_invalidation); // Salsa early cutoff verified!
        assert!(report.elapsed_us > 0);
    });
}

#[test]
fn test_py_08_concurrent_pep703_multithreading() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    let engine = Python::with_gil(|py| {
        Arc::new(PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap())
    });

    let mut handles = Vec::new();

    // Spawn 8 OS threads simulating concurrent Python 3.13 free-threaded workers
    for i in 0..8 {
        let eng = Arc::clone(&engine);
        let handle = thread::spawn(move || {
            Python::with_gil(|py| {
                for _ in 0..10 {
                    let hits = eng.search_symbols(py, "payment", Some(5)).unwrap();
                    assert!(!hits.is_empty());

                    let bundle = eng.build_context(py, "order", Some(1000), Some(2)).unwrap();
                    assert!(bundle.budget.tokens_used > 0);

                    let cg = eng
                        .get_call_graph(py, "submit_order", Some(2), None)
                        .unwrap();
                    assert_eq!(cg.root_symbol, "submit_order");
                }
            });
            i
        });
        handles.push(handle);
    }

    for h in handles {
        let thread_id = h.join().expect("Worker thread panicked");
        assert!(thread_id < 8);
    }
}

#[test]
fn test_py_09_analyze_change_impact_and_test_linkage() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap();

        // 1. Analyze symbol impact
        let report = engine.analyze_impact(py, "verify_account", 3).unwrap();
        assert_eq!(report.target_name, "verify_account");
        assert!(report.risk_score > 0.0);
        assert!(!report.summary.is_empty());

        // 2. Analyze file impact
        let file_report = engine.analyze_file_impact(py, "app/orders.py", 3).unwrap();
        assert_eq!(file_report.symbols_analyzed, 4); // OrderManager, __init__, submit_order, validate_inventory
        assert!(!file_report.summary.is_empty());
    });
}

#[test]
fn test_py_10_audit_code_quality() {
    pyo3::prepare_freethreaded_python();
    let sandbox = setup_polyglot_test_sandbox();

    Python::with_gil(|py| {
        let engine = PyTarkikEngine::open(py, sandbox.path().to_str().unwrap(), None).unwrap();

        // Audit the sandbox repository
        let report = engine.audit_code_quality(py, None).unwrap();
        assert_eq!(report.files_analyzed, 2);
        assert!(report.health_score > 0.0);
        assert!(report.elapsed_ms >= 0.0);

        // JSON serialization
        let json = report.to_json(Some(true)).unwrap();
        assert!(json.contains("health_score"));
        assert!(json.contains("files_analyzed"));
    });
}
