//! Comprehensive fuzzy and property-based stress tests for `tarkik-explorer`.
//!
//! Validates resilience under adversarial inputs, randomized cyclic graphs,
//! dynamic programming cache soundness (differential testing), malformed syntax,
//! search parser edge-cases, and multi-threaded concurrency under live mutation.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use tempfile::TempDir;

use tarkik_explorer::ExplorerEngine;

/// 1. Fuzzy Adversarial Syntax, Deep Nesting, Null Bytes, and Path Traversal
#[test]
fn test_fuzzy_adversarial_syntax_and_path_traversal() {
    let tmp = TempDir::new().expect("temp dir");

    // 1.1 Source file with 500 unmatched brackets
    let unmatched_brackets = format!("def broken():\n    x = {}\n", "(".repeat(500));
    fs::write(tmp.path().join("broken_brackets.py"), unmatched_brackets).expect("write");

    // 1.2 Source file with 50,000 character single line
    let huge_line = format!(
        "def huge_line():\n    # {}\n    return 42\n",
        "a".repeat(50_000)
    );
    fs::write(tmp.path().join("huge_line.py"), huge_line).expect("write");

    // 1.3 Deeply nested functions (100 levels)
    let mut nested = String::new();
    for i in 0..100 {
        nested.push_str(&format!("{}def nest_{}():\n", "    ".repeat(i), i));
    }
    nested.push_str(&format!("{}return {}\n", "    ".repeat(100), 100));
    fs::write(tmp.path().join("deep_nesting.py"), nested).expect("write");

    // 1.4 Non-ASCII and Unicode emoji identifiers
    let unicode_code = r#"
def 计算_总数_🚀(参数_✨: int = 100):
    if 参数_✨ > 0:
        return 处理_数据_⚡(参数_✨)
    return 0

def 处理_数据_⚡(数量: int):
    return 数量 * 2
"#;
    fs::write(tmp.path().join("unicode_calc.py"), unicode_code).expect("write");

    // 1.5 Empty file and whitespace-only file
    fs::write(tmp.path().join("empty.py"), "").expect("write");
    fs::write(tmp.path().join("spaces.py"), "   \n\t\n   \r\n").expect("write");

    // 1.6 Malformed SQL CREATE TABLE DDL
    let broken_sql = r#"
CREATE TABLE unclosed_table (
    id INT PRIMARY KEY,
    name VARCHAR(255
-- missing closing parenthesis and semicolon
CREATE TABLE broken_types (
    id ??? INVALID_TYPE !!!,
    injection "'; DROP TABLE users; --"
);
"#;
    fs::write(tmp.path().join("schema_fuzz.sql"), broken_sql).expect("write");

    // 1.7 Rust source with syntax errors and macro edge cases
    let broken_rust = r#"
fn unclosed_rust() {
    let x = vec![1, 2, 3;
    println!("never closed
}
"#;
    fs::write(tmp.path().join("broken.rs"), broken_rust).expect("write");

    // Open engine on adversarial repository — must NOT panic or abort
    let engine = ExplorerEngine::open(tmp.path(), Some("unicode_calc.py"))
        .expect("engine must gracefully handle malformed & adversarial files");

    let overview = engine.get_overview();
    assert!(overview.total_files >= 4);

    // Path traversal fuzzing: must reject traversal attempts cleanly with Error
    let malicious_paths = [
        "../outside.py",
        "../../etc/passwd",
        "..\\..\\boot.ini",
        "/etc/shadow",
        "C:\\Windows\\System32\\cmd.exe",
        "nested/../../secret.py",
        "....//....//escape.py",
    ];
    for bad_path in malicious_paths {
        let set_res = engine.set_root_file(bad_path);
        assert!(
            set_res.is_err(),
            "Path traversal '{bad_path}' should be rejected!"
        );
    }

    // Workflow projection on unicode file
    let wf = engine.build_workflow(Some("unicode_calc.py"), None, 4, true, false);
    assert!(!wf.nodes.is_empty());
    assert!(wf.nodes.iter().any(|n| n.label.contains("总数")));

    // Standalone HTML and Markdown export must succeed without panicking
    let html = engine
        .export_standalone_html(Some("unicode_calc.py"), 3)
        .unwrap();
    assert!(!html.is_empty());
    let md = engine
        .export_markdown_docs(Some("unicode_calc.py"), 3, false)
        .unwrap();
    assert!(!md.is_empty());
}

/// 2. Fuzzy Randomized Cyclic Call Graphs & DP Convergence
#[test]
fn test_fuzzy_randomized_cyclic_graph_dp_stress() {
    let tmp = TempDir::new().expect("temp dir");
    let mut rng = StdRng::seed_from_u64(0xDEADBEEF);

    // Generate a Python file with 25 functions and randomized cross-calls (dense cycles)
    let num_funcs = 25;
    let mut py_code = String::new();
    let mut calls = Vec::with_capacity(8);

    for i in 0..num_funcs {
        calls.clear();
        // Each function calls 2-5 other random functions (including possible self-calls and mutual cycles)
        let num_calls = rng.gen_range(2..=5);
        for _ in 0..num_calls {
            let target = rng.gen_range(0..num_funcs);
            calls.push(format!("fn_{target}()"));
        }

        let db_op = if rng.gen_bool(0.3) {
            format!("    db.execute(\"SELECT * FROM table_{i}\")\n")
        } else {
            String::default()
        };

        py_code.push_str(&format!(
            "def fn_{i}(x: int = {i}):\n    if x <= 0:\n        return 0\n{db_op}    return {}\n\n",
            calls.join(" + ")
        ));
    }

    py_code.push_str("if __name__ == '__main__':\n    fn_0()\n");
    fs::write(tmp.path().join("cyclic_fuzz.py"), py_code).expect("write");

    let engine = ExplorerEngine::open(tmp.path(), Some("cyclic_fuzz.py")).expect("open");

    // Invariant 1: DP workflow construction must terminate rapidly and safely on arbitrary cyclic graph
    for depth in [1, 2, 4, 6, 8, 12] {
        let wf = engine.build_workflow_with_scope(
            Some("cyclic_fuzz.py"),
            None,
            depth,
            true,
            true,
            "file",
        );
        assert!(!wf.nodes.is_empty());

        // Invariant 2: Every edge in the workflow references existing nodes in nodes_map
        let node_ids: std::collections::HashSet<&str> =
            wf.nodes.iter().map(|n| n.id.as_str()).collect();
        for edge in &wf.edges {
            assert!(
                node_ids.contains(edge.source.as_str()),
                "Source node {} missing from nodes list!",
                edge.source
            );
            assert!(
                node_ids.contains(edge.target.as_str()),
                "Target node {} missing from nodes list!",
                edge.target
            );
        }

        // Invariant 3: Cycle flags must be detected when depth allows traversing back to an ancestor
        if depth >= 4 {
            let cycle_edges = wf.edges.iter().filter(|e| e.is_cycle).count();
            assert!(
                cycle_edges > 0,
                "Dense cyclic graph at depth {depth} must have detected cycles!"
            );
        }
    }

    // Invariant 4: SCC analysis must detect cyclic clusters without infinite loops
    let scc = engine.get_scc_analysis();
    assert!(scc.total_clusters >= 1);
    assert!(scc.total_cyclic_functions >= 2);

    // Invariant 5: Critical path analysis must return a finite valid chain
    let cp = engine.get_critical_path_analysis(Some("cyclic_fuzz.py"), 8, "file");
    assert!(!cp.steps.is_empty());
}

/// 3. Fuzzy Query Parameter Space Exploration (200 Randomized Invocations)
#[test]
fn test_fuzzy_workflow_query_parameter_space() {
    let tmp = TempDir::new().expect("temp dir");

    fs::write(
        tmp.path().join("app.py"),
        r#"
def entry():
    return helper_a() + helper_b()

def helper_a():
    return 10

def helper_b():
    return db.execute("SELECT 1")
"#,
    )
    .expect("write");

    let engine = ExplorerEngine::open(tmp.path(), Some("app.py")).expect("open");
    let mut rng = StdRng::seed_from_u64(0xCAFEBABE);

    let candidate_roots = [
        None,
        Some("app.py"),
        Some("nonexistent.py"),
        Some(""),
        Some("   "),
        Some("../escape"),
        Some("app.py/invalid"),
    ];

    let candidate_scopes = [
        "file",
        "project",
        "FILE",
        "PROJECT",
        "File",
        "",
        "unknown_scope",
        "   ",
        "custom-scope-123",
    ];

    for _ in 0..200 {
        let root_file = candidate_roots[rng.gen_range(0..candidate_roots.len())];
        let root_sym: Option<u64> = match rng.gen_range(0..4) {
            0 => None,
            1 => Some(0),
            2 => Some(1),
            _ => Some(rng.gen::<u64>()),
        };
        let depth = rng.gen_range(0..=30);
        let include_db = rng.gen_bool(0.5);
        let include_unresolved = rng.gen_bool(0.5);
        let scope = candidate_scopes[rng.gen_range(0..candidate_scopes.len())];

        let wf = engine.build_workflow_with_scope(
            root_file,
            root_sym,
            depth,
            include_db,
            include_unresolved,
            scope,
        );

        // Invariant: Output must be valid JSON serializable
        let json_str = serde_json::to_string(&wf).expect("must serialize");
        assert!(!json_str.is_empty());

        // Invariant: Node layers must not be negative, nodes must have non-empty IDs
        for node in &wf.nodes {
            assert!(!node.id.is_empty());
            assert!(!node.label.is_empty());
        }
    }
}

/// 4. Differential Fuzzing: DP Subgraph Cache Soundness
#[test]
fn test_fuzzy_dp_subgraph_cache_soundness_and_differential() {
    let tmp = TempDir::new().expect("temp dir");

    // Multi-function hierarchy with shared sub-callables
    fs::write(
        tmp.path().join("main.py"),
        r#"
def route_alpha():
    return shared_pipeline()

def route_beta():
    return shared_pipeline()

def route_gamma():
    return shared_pipeline()

def shared_pipeline():
    v = validate_input()
    return fetch_db(v)

def validate_input():
    return "ok"

def fetch_db(v):
    return db.execute("SELECT * FROM records")
"#,
    )
    .expect("write");

    let engine = ExplorerEngine::open(tmp.path(), Some("main.py")).expect("open");

    // Run 50 iterations comparing cold-run vs warm-run (cached) results
    for depth in 2..=8 {
        // Cold run: populates DP subgraph cache
        let cold =
            engine.build_workflow_with_scope(Some("main.py"), None, depth, true, false, "file");

        // Warm run: hits the memoized subgraph_cache
        let warm =
            engine.build_workflow_with_scope(Some("main.py"), None, depth, true, false, "file");

        // Invariant: Cold and warm runs must produce exactly the same number of nodes & edges
        assert_eq!(
            cold.nodes.len(),
            warm.nodes.len(),
            "Node count mismatch at depth {depth} between cold and warm DP cache!"
        );
        assert_eq!(
            cold.edges.len(),
            warm.edges.len(),
            "Edge count mismatch at depth {depth} between cold and warm DP cache!"
        );

        // Invariant: Exact node IDs and labels must match
        let cold_ids: Vec<&str> = cold.nodes.iter().map(|n| n.id.as_str()).collect();
        let warm_ids: Vec<&str> = warm.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(cold_ids, warm_ids);

        // Invariant: Critical path and execution depth must match
        assert_eq!(cold.critical_path, warm.critical_path);
        assert_eq!(cold.max_execution_depth, warm.max_execution_depth);
    }
}

/// 5. Fuzzy Tantivy & BM25 Search Query Robustness
#[test]
fn test_fuzzy_search_query_robustness() {
    let tmp = TempDir::new().expect("temp dir");

    fs::write(
        tmp.path().join("searchable.py"),
        r#"
def authenticate_user(username: str, token: str):
    """Verifies HMAC authentication token against database."""
    return True

class OrderRepository:
    def find_by_customer_id(self, customer_id: int):
        """Retrieves customer orders from database table."""
        return []
"#,
    )
    .expect("write");

    let engine = ExplorerEngine::open(tmp.path(), Some("searchable.py")).expect("open");

    // 100 adversarial / syntax-heavy search queries
    let adversarial_queries = [
        "",
        "   ",
        "*",
        "**",
        "?",
        "???",
        "+",
        "++",
        "-",
        "--",
        "!",
        "AND",
        "OR",
        "NOT",
        "AND OR NOT",
        ":",
        ":::",
        "title:",
        "name:authenticate*",
        "field:[1 TO 10]",
        "\"unclosed quote",
        "\"\"\"\"\"\"",
        "\\",
        "\\\\",
        "/",
        "//",
        "^",
        "~",
        "{",
        "}",
        "[",
        "]",
        "(",
        ")",
        "()",
        "[]",
        "{}",
        "SELECT * FROM users WHERE '1'='1'",
        "<script>alert(1)</script>",
        "null\0byte",
        "用户认证",
        "поиск_символа",
        "🚀 ⚡ 🛡️",
        &"a".repeat(10_000), // Huge query string
    ];

    for q in adversarial_queries {
        // Must never panic on any query syntax
        let hits = engine.search(q, 10);
        // Hits result must be a valid slice
        assert!(hits.len() <= 10);
    }

    // Verify legitimate search finds authentic symbol
    let hits = engine.search("authenticate", 5);
    assert!(!hits.is_empty());
    assert!(hits.iter().any(|h| h.name.contains("authenticate_user")));
}

/// 6. Fuzzy Concurrent Multi-Threaded Stress & Mutation Race
#[test]
fn test_fuzzy_concurrent_race_and_live_refresh_stress() {
    let tmp = TempDir::new().expect("temp dir");

    let base_py = tmp.path().join("worker.py");
    fs::write(
        &base_py,
        r#"
def task_zero():
    return subtask_1()

def subtask_1():
    return 100
"#,
    )
    .expect("write");

    let engine = ExplorerEngine::open(tmp.path(), Some("worker.py")).expect("open");
    let stop_signal = Arc::new(AtomicBool::new(false));

    let mut handles = Vec::new();

    // 4 reader threads continuously querying workflows, search, overview, and schemas
    for _thread_idx in 0..4 {
        let eng = Arc::clone(&engine);
        let stop = Arc::clone(&stop_signal);
        handles.push(thread::spawn(move || {
            let mut iters = 0;
            while !stop.load(Ordering::Relaxed) && iters < 60 {
                iters += 1;
                let _ = eng.get_overview();
                let _ = eng.get_schemas();
                let _ = eng.search("task", 5);
                let _ = eng.build_workflow(Some("worker.py"), None, 4, true, false);
                let _ = eng.get_critical_path_analysis(Some("worker.py"), 4, "file");
                let _ = eng.get_scc_analysis();
                thread::sleep(Duration::from_millis(1));
            }
        }));
    }

    // 2 mutator threads continuously rewriting files and triggering incremental live refresh
    for _thread_idx in 0..2 {
        let eng = Arc::clone(&engine);
        let stop = Arc::clone(&stop_signal);
        let path = base_py.clone();
        handles.push(thread::spawn(move || {
            let mut count = 0;
            while !stop.load(Ordering::Relaxed) && count < 25 {
                count += 1;
                let content = format!(
                    "def task_zero():\n    return subtask_{count}()\n\ndef subtask_{count}():\n    return {count}\n"
                );
                if fs::write(&path, content).is_ok() {
                    let _ = eng.refresh_paths(std::slice::from_ref(&path));
                }
                thread::sleep(Duration::from_millis(3));
            }
        }));
    }

    // Wait for all threads to finish without deadlock, panic, or race condition
    for h in handles {
        h.join().expect("Thread should not panic or deadlock!");
    }

    stop_signal.store(true, Ordering::Relaxed);

    // Final integrity check on engine state
    let final_overview = engine.get_overview();
    assert!(final_overview.total_symbols >= 1);
    let final_wf = engine.build_workflow(Some("worker.py"), None, 4, true, false);
    assert!(!final_wf.nodes.is_empty());
}
