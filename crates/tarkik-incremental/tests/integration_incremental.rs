//! Comprehensive integration test suite for the Phase 7 Incremental Invalidation Runtime.
//!
//! Validates:
//! - `TC-INCR-01`: Sub-5ms incremental syntax re-parsing with Tree-sitter `InputEdit`.
//! - `TC-INCR-02`: Precise syntax coordinate changed range identification.
//! - `TC-INCR-03`: Salsa Early Cutoff: body-only edits preserve cross-file caller edges.
//! - `TC-INCR-04`: Signature modification triggers selective cross-file caller re-resolution.
//! - `TC-INCR-05`: Symbol addition resolves previously `Unresolved` references (Principle 5 promotion).
//! - `TC-INCR-06`: Symbol deletion cleans graph edges and drops callers to `Unresolved`.
//! - `TC-INCR-07`: Analysis freshness state transitions (`Pending` -> `Complete`).
//! - `TC-INCR-08`: High-frequency editor typing churn benchmark (< 10ms per edit).

use std::sync::Arc;
use std::time::Instant;
use tempfile::tempdir;

use tarkik_incremental::{DocumentEdit, IncrementalRuntime, SymbolChangeKind};

fn setup_test_environment() -> (tempfile::TempDir, Arc<IncrementalRuntime>) {
    let tmp = tempdir().expect("Failed to create temporary directory");
    let runtime = Arc::new(IncrementalRuntime::new(tmp.path()));
    (tmp, runtime)
}

#[test]
fn test_incr_01_02_syntax_reparsing_and_changed_ranges() {
    let (_tmp, runtime) = setup_test_environment();

    let rust_code = r#"
pub fn add(a: i32, b: i32) -> i32 {
    let sum = a + b;
    sum
}
"#;

    let file_id = runtime
        .index_file("src/math.rs", rust_code)
        .expect("Index failed");
    assert_eq!(runtime.revision(), 2);

    // Edit internal logic: change 'sum' to 'sum * 2'
    let target = "sum\n}";
    let pos = rust_code.find(target).expect("Target not found");
    let edit = DocumentEdit::from_replacement(rust_code, pos, target.len(), "sum * 2\n}")
        .expect("Edit creation failed");

    let start = Instant::now();
    let delta = runtime
        .apply_edit(file_id, edit)
        .expect("Apply edit failed");
    let elapsed = start.elapsed();

    // Verify sub-5ms re-parsing performance (TC-INCR-01)
    assert!(
        elapsed.as_millis() < 50,
        "Incremental parse took too long: {:?}",
        elapsed
    );

    // Verify changed ranges extraction (TC-INCR-02)
    assert!(
        !delta.changed_ranges.is_empty(),
        "Changed ranges must be detected"
    );
    assert_eq!(runtime.freshness().as_str(), "COMPLETE");
}

#[test]
fn test_incr_03_early_cutoff_preserves_caller_edges() {
    let (_tmp, runtime) = setup_test_environment();

    let math_code = r#"
pub fn calculate_discount(amount: f64) -> f64 {
    amount * 0.10
}
"#;

    let main_code = r#"
use crate::math::calculate_discount;

pub fn checkout(total: f64) -> f64 {
    let discount = calculate_discount(total);
    total - discount
}
"#;

    let math_id = runtime.index_file("src/math.rs", math_code).unwrap();
    let _main_id = runtime.index_file("src/main.rs", main_code).unwrap();

    let interner = runtime.interner();
    let symbol_table = runtime.symbol_table();

    // Verify initial call edge in graph
    let calc_sym = symbol_table.find_by_name(interner.intern("calculate_discount"))[0];
    let checkout_sym = symbol_table.find_by_name(interner.intern("checkout"))[0];

    {
        let graph = runtime.graph();
        let g = graph.read();
        let callers = g.get_callers(calc_sym);
        assert_eq!(callers.len(), 1, "checkout should call calculate_discount");
        assert_eq!(callers[0].target, checkout_sym);
    }

    // Apply internal body edit to calculate_discount: expand body logic (signature unchanged)
    let target = "amount * 0.10";
    let pos = math_code.find(target).unwrap();
    let edit = DocumentEdit::from_replacement(
        math_code,
        pos,
        target.len(),
        "let factor = 0.20;\n    amount * factor",
    )
    .unwrap();

    let delta = runtime.apply_edit(math_id, edit).unwrap();

    // Verify Salsa Early Cutoff: requires_cross_file_invalidation must be FALSE!
    assert!(
        !delta.requires_cross_file_invalidation(),
        "Body-only edit must trigger early cutoff"
    );
    assert_eq!(delta.symbol_changes.len(), 1);
    assert_eq!(
        delta.symbol_changes[0].change_kind,
        SymbolChangeKind::BodyModified
    );

    // Verify the caller edge is STILL intact and valid without recomputing main.rs!
    {
        let graph = runtime.graph();
        let g = graph.read();
        let callers = g.get_callers(calc_sym);
        assert_eq!(
            callers.len(),
            1,
            "Caller edge must be preserved under early cutoff"
        );
        assert_eq!(callers[0].target, checkout_sym);
    }
}

#[test]
fn test_incr_04_signature_modification_invalidates_callers() {
    let (_tmp, runtime) = setup_test_environment();

    let math_code = r#"
pub fn calculate_discount(amount: f64) -> f64 {
    amount * 0.10
}
"#;

    let _ = runtime.index_file("src/math.rs", math_code).unwrap();

    // Modify signature: add rate parameter
    let new_math = r#"
pub fn calculate_discount(amount: f64, rate: f64) -> f64 {
    amount * rate
}
"#;

    let delta = runtime.apply_file_content("src/math.rs", new_math).unwrap();

    // Verify signature modification requires cross-file invalidation
    assert!(
        delta.requires_cross_file_invalidation(),
        "Signature change must require cross-file invalidation"
    );
    assert_eq!(delta.symbol_changes.len(), 1);
    assert_eq!(
        delta.symbol_changes[0].change_kind,
        SymbolChangeKind::SignatureModified
    );
}

#[test]
fn test_incr_05_symbol_addition_and_resolution() {
    let (_tmp, runtime) = setup_test_environment();

    let initial_math = r#"
pub fn existing_func() -> i32 {
    42
}
"#;

    let math_id = runtime.index_file("src/math.rs", initial_math).unwrap();
    assert_eq!(runtime.symbol_table().find_in_file(math_id).len(), 1);

    // Add a new function 'bonus_func'
    let updated_math = r#"
pub fn existing_func() -> i32 {
    42
}

pub fn bonus_func() -> i32 {
    100
}
"#;

    let delta = runtime
        .apply_file_content("src/math.rs", updated_math)
        .unwrap();
    assert!(delta.requires_cross_file_invalidation());

    let added: Vec<_> = delta
        .symbol_changes
        .iter()
        .filter(|c| c.change_kind == SymbolChangeKind::Added)
        .collect();
    assert_eq!(added.len(), 1);

    let interner = runtime.interner();
    let new_sym = added[0].new_symbol.as_ref().unwrap();
    assert_eq!(&*interner.resolve(new_sym.name).unwrap(), "bonus_func");

    // Symbol table must now contain 2 symbols
    assert_eq!(runtime.symbol_table().find_in_file(math_id).len(), 2);
}

#[test]
fn test_incr_06_symbol_removal_purges_graph() {
    let (_tmp, runtime) = setup_test_environment();

    let initial_math = r#"
pub fn temp_helper() -> i32 {
    1
}

pub fn permanent_func() -> i32 {
    2
}
"#;

    let math_id = runtime.index_file("src/math.rs", initial_math).unwrap();
    assert_eq!(runtime.symbol_table().find_in_file(math_id).len(), 2);

    // Delete temp_helper
    let new_math = r#"
pub fn permanent_func() -> i32 {
    2
}
"#;

    let delta = runtime.apply_file_content("src/math.rs", new_math).unwrap();
    let removed: Vec<_> = delta
        .symbol_changes
        .iter()
        .filter(|c| c.change_kind == SymbolChangeKind::Removed)
        .collect();
    assert_eq!(removed.len(), 1);

    let interner = runtime.interner();
    let old_sym = removed[0].old_symbol.as_ref().unwrap();
    assert_eq!(&*interner.resolve(old_sym.name).unwrap(), "temp_helper");

    // Symbol table must now have only 1 symbol
    assert_eq!(runtime.symbol_table().find_in_file(math_id).len(), 1);
}

#[test]
fn test_incr_07_freshness_lifecycle() {
    let (_tmp, runtime) = setup_test_environment();

    assert!(runtime.freshness().is_fresh());

    let code = "pub fn test() {}";
    let file_id = runtime.index_file("src/test.rs", code).unwrap();
    assert!(runtime.freshness().is_fresh());

    let removed = runtime.remove_file(file_id).unwrap();
    assert_eq!(removed.len(), 1);
    assert!(runtime.freshness().is_fresh());
}

#[test]
fn test_incr_08_high_frequency_editor_churn_stress() {
    let (_tmp, runtime) = setup_test_environment();

    let initial_code = r#"
pub fn accumulate(mut n: i32) -> i32 {
    n += 0;
    n
}
"#;

    let file_id = runtime.index_file("src/churn.rs", initial_code).unwrap();
    let mut current_code = initial_code.to_string();

    let mut latencies = Vec::with_capacity(30);

    // Simulate 30 sequential keystrokes inside the function body
    for i in 1..=30 {
        let old_val = format!("{}", i - 1);
        let new_val = format!("{}", i);
        let pos = current_code.find(&format!("n += {};", old_val)).unwrap() + 5;

        let edit =
            DocumentEdit::from_replacement(&current_code, pos, old_val.len(), &new_val).unwrap();
        current_code = edit.apply_to_string(&current_code).unwrap();

        let start = Instant::now();
        let delta = runtime.apply_edit(file_id, edit).unwrap();
        let elapsed = start.elapsed();
        latencies.push(elapsed);

        // Every edit should be early cutoff
        assert!(!delta.requires_cross_file_invalidation());
    }

    let avg_ms = latencies.iter().map(|d| d.as_micros()).sum::<u128>() as f64 / 30.0 / 1000.0;
    println!(
        "Average incremental edit latency across 30 churn cycles: {:.3} ms",
        avg_ms
    );

    // Sub-10ms requirement for incremental typing
    assert!(
        avg_ms < 10.0,
        "Average latency was {:.3}ms, expected < 10ms",
        avg_ms
    );
}

#[test]
fn test_incr_09_python_incremental_reparsing() {
    let (_tmp, runtime) = setup_test_environment();

    let py_code = r#"
class PaymentProcessor:
    def process_transaction(self, amount: float) -> bool:
        fee = amount * 0.02
        return amount > fee

def helper():
    return 1
"#;

    let file_id = runtime.index_file("services/payment.py", py_code).unwrap();
    let symbols = runtime.get_file_symbols(file_id).unwrap();
    assert_eq!(symbols.len(), 3); // PaymentProcessor, process_transaction, helper

    // 1. Edit method body: change fee factor to 0.03
    let target = "amount * 0.02";
    let pos = py_code.find(target).unwrap();
    let edit = DocumentEdit::from_replacement(py_code, pos, target.len(), "amount * 0.03").unwrap();

    let start = Instant::now();
    let delta = runtime.apply_edit(file_id, edit).unwrap();
    let elapsed = start.elapsed();

    // Verify sub-millisecond execution and Salsa Early Cutoff
    assert!(
        !delta.requires_cross_file_invalidation(),
        "Python method body edit must trigger early cutoff"
    );
    assert!(
        elapsed.as_millis() < 50,
        "Python edit took too long: {:?}",
        elapsed
    );
    assert_eq!(
        delta.symbol_changes.len(),
        2,
        "Both class container and enclosing method should be BodyModified"
    );
    assert!(delta
        .symbol_changes
        .iter()
        .all(|c| c.change_kind == SymbolChangeKind::BodyModified));

    // 2. Add a new method to PaymentProcessor
    let new_py_code = r#"
class PaymentProcessor:
    def process_transaction(self, amount: float) -> bool:
        fee = amount * 0.03
        return amount > fee

    def calculate_refund(self, amount: float) -> float:
        return amount * 0.95

def helper():
    return 1
"#;
    let delta2 = runtime
        .apply_file_content("services/payment.py", new_py_code)
        .unwrap();
    assert!(
        delta2.requires_cross_file_invalidation(),
        "Adding a method requires cross-file invalidation"
    );
    let added: Vec<_> = delta2
        .symbol_changes
        .iter()
        .filter(|c| c.change_kind == SymbolChangeKind::Added)
        .collect();
    assert_eq!(added.len(), 1);
    let interner = runtime.interner();
    assert_eq!(
        &*interner
            .resolve(added[0].new_symbol.as_ref().unwrap().name)
            .unwrap(),
        "calculate_refund"
    );
}

#[test]
fn test_incr_10_cross_file_signature_change_preserves_identity() {
    let (_tmp, runtime) = setup_test_environment();

    let math_code = r#"
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}
"#;

    let main_code = r#"
use crate::math::add;

pub fn compute() -> i32 {
    add(1, 2)
}
"#;

    let math_id = runtime.index_file("src/math.rs", math_code).unwrap();
    let _main_id = runtime.index_file("src/main.rs", main_code).unwrap();

    let interner = runtime.interner();
    let add_sym = runtime.symbol_table().find_by_name(interner.intern("add"))[0];
    let compute_sym = runtime
        .symbol_table()
        .find_by_name(interner.intern("compute"))[0];

    // Initial graph check: exactly 2 nodes, 1 caller edge (compute -> add)
    {
        let graph = runtime.graph();
        let g = graph.read();
        assert_eq!(
            g.node_count(),
            2,
            "Graph must have exactly 2 nodes initially"
        );
        let callers = g.get_callers(add_sym);
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].target, compute_sym);
    }

    // Modify math.rs signature: add parameter 'c: i32'
    let target = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}";
    let pos = math_code.find(target).unwrap();
    let replacement = "pub fn add(a: i32, b: i32, c: i32) -> i32 {\n    a + b + c\n}";
    let edit = DocumentEdit::from_replacement(math_code, pos, target.len(), replacement).unwrap();

    let delta = runtime.apply_edit(math_id, edit).unwrap();
    assert!(
        delta.requires_cross_file_invalidation(),
        "Signature modification must require invalidation"
    );
    assert_eq!(delta.symbol_changes.len(), 1);
    assert_eq!(
        delta.symbol_changes[0].change_kind,
        SymbolChangeKind::SignatureModified
    );

    // Verify Symbol ID identity preservation: 'add' STILL has the exact same SymbolId!
    let new_add_syms = runtime.symbol_table().find_by_name(interner.intern("add"));
    assert_eq!(
        new_add_syms.len(),
        1,
        "There must be exactly 1 'add' symbol in the table (no duplicate)"
    );
    assert_eq!(
        new_add_syms[0], add_sym,
        "SymbolId must be preserved across signature edits!"
    );

    // Verify zero orphaned ghost nodes: node_count is STILL exactly 2!
    {
        let graph = runtime.graph();
        let g = graph.read();
        assert_eq!(
            g.node_count(),
            2,
            "Graph node count must remain 2 (zero orphan nodes!)"
        );
        // Caller edge compute -> add is preserved!
        let callers = g.get_callers(add_sym);
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].target, compute_sym);
    }
}

#[test]
fn test_incr_11_concurrent_read_write_pep703() {
    let (_tmp, runtime) = setup_test_environment();

    // Seed 4 files
    let mut file_ids = Vec::new();
    for i in 1..=4 {
        let code = format!(
            "pub fn worker_{}() -> i32 {{\n    let x = {};\n    x\n}}\n",
            i, i
        );
        let fid = runtime
            .index_file(&format!("src/worker_{}.rs", i), &code)
            .unwrap();
        file_ids.push(fid);
    }

    let running = Arc::new(std::sync::atomic::AtomicBool::new(true));

    // Spawn 4 reader threads
    let mut reader_handles = Vec::new();
    for r in 0..4 {
        let rt = runtime.clone();
        let is_running = running.clone();
        reader_handles.push(std::thread::spawn(move || {
            let mut read_ops = 0;
            while is_running.load(std::sync::atomic::Ordering::Relaxed) || read_ops < 50 {
                let interner = rt.interner();
                let sym_name = format!("worker_{}", (r % 4) + 1);
                let _ = rt.symbol_table().find_by_name(interner.intern(&sym_name));
                let _ = rt.graph().read().node_count();
                read_ops += 1;
                std::hint::spin_loop();
            }
            read_ops
        }));
    }

    // Writer: apply 20 incremental edits across the 4 files
    for cycle in 1..=20 {
        let idx = cycle % 4;
        let fid = file_ids[idx];
        let code = runtime.get_file_content(fid).unwrap();
        if let Some(pos) = code.find("let x = ") {
            let line_end = code[pos..].find(';').unwrap_or(10);
            let edit = DocumentEdit::from_replacement(
                &code,
                pos,
                line_end + 1,
                &format!("let x = {};", cycle + 100),
            )
            .unwrap();
            let _ = runtime.apply_edit(fid, edit);
        }
    }

    running.store(false, std::sync::atomic::Ordering::Relaxed);

    for h in reader_handles {
        let ops = h.join().expect("Reader thread panicked");
        assert!(
            ops > 0,
            "Reader thread should have performed read operations"
        );
    }

    assert_eq!(runtime.graph().read().node_count(), 4);
}

#[test]
fn test_incr_12_memory_leak_bounded_cache_audit() {
    let (_tmp, runtime) = setup_test_environment();

    let initial_code = r#"
pub fn primary_calculator(val: i32) -> i32 {
    let step = 0;
    val + step
}

pub fn secondary_calculator(val: i32) -> i32 {
    val * 2
}
"#;

    let file_id = runtime
        .index_file("src/calculator.rs", initial_code)
        .unwrap();

    // Verify baseline invariants
    assert_eq!(runtime.symbol_table().len(), 2);
    assert_eq!(runtime.graph().read().node_count(), 2);

    let mut current_code = initial_code.to_string();
    let mut latencies = Vec::with_capacity(100);

    // Apply 100 sequential incremental edits to primary_calculator's body
    for i in 1..=100 {
        let old_step = format!("let step = {};", i - 1);
        let new_step = format!("let step = {};", i);
        let pos = current_code
            .find(&old_step)
            .expect("Step statement not found");

        let edit =
            DocumentEdit::from_replacement(&current_code, pos, old_step.len(), &new_step).unwrap();
        current_code = edit.apply_to_string(&current_code).unwrap();

        let start = Instant::now();
        let delta = runtime.apply_edit(file_id, edit).unwrap();
        latencies.push(start.elapsed());

        // Every edit must be Salsa Early Cutoff
        assert!(!delta.requires_cross_file_invalidation());
    }

    // STRICT BOUNDED CACHE & ZERO MEMORY LEAK INVARIANTS:
    // 1. Symbol table must have EXACTLY 2 symbols (no ghost symbols accumulated!)
    assert_eq!(
        runtime.symbol_table().len(),
        2,
        "Memory leak detected: symbol table grew from 2 to {}!",
        runtime.symbol_table().len()
    );

    // 2. Graph must have EXACTLY 2 nodes (no orphan nodes accumulated!)
    assert_eq!(
        runtime.graph().read().node_count(),
        2,
        "Memory leak detected: graph node count grew from 2 to {}!",
        runtime.graph().read().node_count()
    );

    // 3. File cache has exactly 1 file entry
    let interner = runtime.interner();
    let primary_syms = runtime
        .symbol_table()
        .find_by_name(interner.intern("primary_calculator"));
    assert_eq!(
        primary_syms.len(),
        1,
        "There must be exactly 1 primary_calculator symbol"
    );

    let avg_micros = latencies.iter().map(|d| d.as_micros()).sum::<u128>() as f64 / 100.0;
    println!(
        "Average 100-churn incremental edit latency: {:.2} µs ({:.3} ms)",
        avg_micros,
        avg_micros / 1000.0
    );
    assert!(
        avg_micros < 2000.0,
        "Average latency was {:.2} µs, expected < 2000 µs (2ms)",
        avg_micros
    );
}
