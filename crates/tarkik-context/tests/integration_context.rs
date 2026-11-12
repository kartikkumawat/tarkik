//! Integration test suite for Phase 8 Tantivy BM25 Search Index and Context Budget Engine.
//!
//! Validates:
//! - `TC-CTX-01`: Persistent on-disk Tantivy index initialization and reopening.
//! - `TC-CTX-02`: Multi-field BM25 scoring with weighted field boosts.
//! - `TC-CTX-03`: Natural language docstring semantic concept retrieval.
//! - `TC-CTX-04`: Multi-signal context ranking with confidence and topological proximity.
//! - `TC-CTX-05`: Incremental symbol updates and file-level purging ($O(1)$ deletions).
//! - `TC-CTX-06`: Code-aware BPE token estimation calibrated for LLMs.
//! - `TC-CTX-07`: Progressive 5-tier Context Bundle assembly (Levels 1–5).
//! - `TC-CTX-08`: Strict token budget boundary enforcement and truncation diagnostics.
//! - `TC-CTX-09`: Multi-threaded concurrent search and reader thread safety (PEP 703).
//! - `TC-CTX-10`: Live end-to-end repository indexing, graph linking, and context generation.

use std::collections::HashMap;
use std::sync::Arc;
use tempfile::tempdir;

use tarkik_context::{
    ContextBundleBuilder, ContextRanker, SearchDoc, SearchIndex, TokenBudgetEngine,
};
use tarkik_core::{
    Confidence, FileId, Position, RelationshipKind, Span, StringInterner, SymbolId, SymbolKind,
    Visibility,
};
use tarkik_graph::{GraphEdge, GraphNode, TarkikGraph};
use tarkik_semantic::{ScopeId, SymbolRecord, SymbolTable};

#[allow(clippy::too_many_arguments)]
fn create_sample_doc(
    id: u64,
    file_id: u32,
    name: &str,
    qname: &str,
    kind: &str,
    path: &str,
    docstring: Option<&str>,
    sig: Option<&str>,
    code: Option<&str>,
) -> SearchDoc {
    SearchDoc {
        symbol_id: SymbolId::new(id),
        file_id: FileId::new(file_id),
        name: name.to_string(),
        qualified_name: qname.to_string(),
        kind: kind.to_string(),
        file_path: path.to_string(),
        docstring: docstring.map(|s| s.to_string()),
        signature: sig.map(|s| s.to_string()),
        code_tokens: code.map(|s| s.to_string()),
        revision: "rev_main".to_string(),
    }
}

#[test]
fn test_ctx_01_persistent_disk_index_reopen() {
    let tmp = tempdir().unwrap();
    let index_path = tmp.path().join("tantivy_idx");

    // 1. Create persistent index and index 2 documents
    {
        let index = SearchIndex::create_in_dir(&index_path).unwrap();
        let doc1 = create_sample_doc(
            1,
            10,
            "init_database",
            "db::init_database",
            "Function",
            "src/db.rs",
            Some("Initializes SQLite pool"),
            None,
            None,
        );
        let doc2 = create_sample_doc(
            2,
            10,
            "query_user",
            "db::query_user",
            "Function",
            "src/db.rs",
            Some("Queries user by ID"),
            None,
            None,
        );
        index.index_symbol(&doc1).unwrap();
        index.index_symbol(&doc2).unwrap();
        index.commit().unwrap();
        assert_eq!(index.num_docs(), 2);
    }

    // 2. Re-open existing index from disk and verify documents persist
    {
        let index = SearchIndex::open_or_create(&index_path).unwrap();
        assert_eq!(index.num_docs(), 2);
        let hits = index.search("query_user", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].symbol_id, SymbolId::new(2));
    }
}

#[test]
fn test_ctx_02_multi_field_bm25_weighted_scoring() {
    let index = SearchIndex::create_in_ram().unwrap();

    // doc_exact: exact identifier match
    let doc_exact = create_sample_doc(
        1,
        1,
        "authenticate_user",
        "auth::authenticate_user",
        "Function",
        "src/auth.rs",
        Some("Verifies user credentials"),
        Some("pub fn authenticate_user(token: &str) -> bool"),
        None,
    );

    // doc_docstring: identifier is generic, but docstring matches query
    let doc_docstring = create_sample_doc(
        2,
        1,
        "verify",
        "auth::verify",
        "Function",
        "src/auth.rs",
        Some("Authenticates user session and token"),
        Some("pub fn verify()"),
        None,
    );

    // doc_token: keyword only in code tokens
    let doc_token = create_sample_doc(
        3,
        1,
        "session_check",
        "auth::session_check",
        "Function",
        "src/auth.rs",
        Some("Generic check"),
        None,
        Some("call authenticate_user here"),
    );

    index
        .index_symbols_batch(&[doc_exact, doc_docstring, doc_token])
        .unwrap();
    index.commit().unwrap();

    let hits = index.search("authenticate_user", 10).unwrap();
    println!("Hits count: {}, hits: {:?}", hits.len(), hits);
    assert!(
        hits.len() >= 2,
        "Expected at least 2 hits, got {}",
        hits.len()
    );

    // Exact name match should have highest BM25 score due to 4.0x field boost
    assert_eq!(hits[0].symbol_id, SymbolId::new(1));
    assert!(hits[0].score > hits[1].score);
}

#[test]
fn test_ctx_03_natural_language_docstring_concept_search() {
    let index = SearchIndex::create_in_ram().unwrap();

    let doc = create_sample_doc(
        42, 2, "evict_oldest_chunks", "cache::evict_oldest_chunks", "Function", "src/cache.rs",
        Some("Reclaims storage space by deleting least recently used cache entries when quota is exceeded"),
        Some("pub fn evict_oldest_chunks(quota_bytes: usize) -> usize"),
        None,
    );

    index.index_symbol(&doc).unwrap();
    index.commit().unwrap();

    // Query uses concepts from docstring that don't appear in the function name
    let hits = index
        .search("reclaims storage space quota exceeded", 5)
        .unwrap();
    assert!(!hits.is_empty());
    assert_eq!(hits[0].symbol_id, SymbolId::new(42));
    assert_eq!(hits[0].name, "evict_oldest_chunks");
}

#[test]
fn test_ctx_04_multi_signal_context_ranking() {
    let mut graph = TarkikGraph::new();
    let symbol_table = SymbolTable::new();
    let interner = StringInterner::new();

    let sym1 = SymbolId::new(10); // Target function
    let sym2 = SymbolId::new(20); // Caller 1
    let sym3 = SymbolId::new(30); // Caller 2

    let dummy_span = Span::new(Position::new(1, 0, 0), Position::new(5, 0, 100));

    // Register symbols in symbol table
    symbol_table.insert(SymbolRecord {
        id: sym1,
        name: interner.intern("checkout"),
        qualified_name: interner.intern("Billing::checkout"),
        kind: SymbolKind::Function,
        visibility: Visibility::Public,
        file_id: FileId::new(1),
        scope_id: ScopeId::new(0),
        span: dummy_span,
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some("pub fn checkout()".to_string()),
        docstring: None,
    });

    // Ingest into graph
    let node1 = GraphNode::new(
        sym1,
        interner.intern("checkout"),
        interner.intern("Billing::checkout"),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(1),
        dummy_span,
        Confidence::Confirmed,
        false,
    );
    let node2 = GraphNode::new(
        sym2,
        interner.intern("ui_handler"),
        interner.intern("ui::ui_handler"),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(2),
        dummy_span,
        Confidence::Confirmed,
        false,
    );
    let node3 = GraphNode::new(
        sym3,
        interner.intern("api_handler"),
        interner.intern("api::api_handler"),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(3),
        dummy_span,
        Confidence::Confirmed,
        false,
    );

    graph.add_node(node1);
    graph.add_node(node2);
    graph.add_node(node3);

    // Callers: ui_handler -> checkout, api_handler -> checkout (in-degree = 2)
    graph
        .add_edge(
            sym2,
            sym1,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            sym3,
            sym1,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    let index = SearchIndex::create_in_ram().unwrap();
    index
        .index_symbol(&create_sample_doc(
            10,
            1,
            "checkout",
            "Billing::checkout",
            "Function",
            "src/billing.rs",
            Some("Processes order checkout"),
            None,
            None,
        ))
        .unwrap();
    index
        .index_symbol(&create_sample_doc(
            20,
            2,
            "ui_handler",
            "ui::ui_handler",
            "Function",
            "src/ui.rs",
            Some("UI checkout button handler"),
            None,
            None,
        ))
        .unwrap();
    index.commit().unwrap();

    let hits = index.search("checkout", 10).unwrap();
    let ranked = ContextRanker::rank("checkout", hits, Some(&graph), Some(&symbol_table), &[sym2]);

    assert!(!ranked.is_empty());
    // checkout should rank #1 due to exact match bonus + high in-degree
    assert_eq!(ranked[0].symbol_id, sym1);
    assert_eq!(ranked[0].in_degree, 2);
    assert!(ranked[0].composite_score > 0.8);
}

#[test]
fn test_ctx_05_file_level_incremental_purging() {
    let index = SearchIndex::create_in_ram().unwrap();

    let doc_file1_a = create_sample_doc(
        1,
        10,
        "func_1a",
        "mod1::func_1a",
        "Function",
        "src/mod1.rs",
        None,
        None,
        None,
    );
    let doc_file1_b = create_sample_doc(
        2,
        10,
        "func_1b",
        "mod1::func_1b",
        "Function",
        "src/mod1.rs",
        None,
        None,
        None,
    );
    let doc_file2 = create_sample_doc(
        3,
        20,
        "func_2",
        "mod2::func_2",
        "Function",
        "src/mod2.rs",
        None,
        None,
        None,
    );

    index
        .index_symbols_batch(&[doc_file1_a, doc_file1_b, doc_file2])
        .unwrap();
    index.commit().unwrap();
    assert_eq!(index.num_docs(), 3);

    // Purge all symbols declared in file 10 (mod1.rs)
    index.remove_file_symbols(FileId::new(10)).unwrap();
    index.commit().unwrap();

    assert_eq!(index.num_docs(), 1);
    let hits1 = index.search("func_1a", 5).unwrap();
    assert!(hits1.is_empty(), "Purged file symbols must yield zero hits");

    let hits2 = index.search("func_2", 5).unwrap();
    assert_eq!(hits2.len(), 1, "Unrelated file symbols must remain intact");
}

#[test]
fn test_ctx_06_bpe_token_estimator() {
    // 1. Whitespace & indentation
    let indent_code = "    let x = 10;\n    let y = 20;\n";
    let count1 = TokenBudgetEngine::estimate_tokens(indent_code);
    assert!(count1 > 5 && count1 < 20);

    // 2. camelCase sub-word tokenization
    let camel = "processPaymentTransactionWithStripe";
    let count2 = TokenBudgetEngine::estimate_tokens(camel);
    // Should split into ~5 sub-words
    assert!(count2 >= 5);

    // 3. Syntactic punctuation
    let punct = "{ ( [ :: -> ; , = + - * / ] ) }";
    let count3 = TokenBudgetEngine::estimate_tokens(punct);
    assert_eq!(count3, 17);
}

#[test]
fn test_ctx_07_08_progressive_context_assembly_and_budget_truncation() {
    let index = SearchIndex::create_in_ram().unwrap();
    let mut graph = TarkikGraph::new();
    let symbol_table = SymbolTable::new();
    let interner = StringInterner::new();

    let dummy_span = Span::new(Position::new(1, 0, 0), Position::new(10, 0, 200));

    // Seed 5 symbols across 2 files
    let mut sources = HashMap::new();
    sources.insert(
        "src/payment.rs".to_string(),
        "pub fn process_order(id: u64) -> bool {\n    validate(id);\n    charge(id);\n    true\n}\n".to_string(),
    );
    sources.insert(
        "src/bank.rs".to_string(),
        "pub fn charge(id: u64) -> bool {\n    println!(\"charging {}\", id);\n    true\n}\n"
            .to_string(),
    );

    let sym_order = SymbolId::new(1);
    let sym_charge = SymbolId::new(2);

    symbol_table.insert(SymbolRecord {
        id: sym_order,
        name: interner.intern("process_order"),
        qualified_name: interner.intern("payment::process_order"),
        kind: SymbolKind::Function,
        visibility: Visibility::Public,
        file_id: FileId::new(1),
        scope_id: ScopeId::new(0),
        span: dummy_span,
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some("pub fn process_order(id: u64) -> bool".to_string()),
        docstring: Some("Processes customer order and charges payment".to_string()),
    });

    symbol_table.insert(SymbolRecord {
        id: sym_charge,
        name: interner.intern("charge"),
        qualified_name: interner.intern("bank::charge"),
        kind: SymbolKind::Function,
        visibility: Visibility::Public,
        file_id: FileId::new(2),
        scope_id: ScopeId::new(0),
        span: dummy_span,
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some("pub fn charge(id: u64) -> bool".to_string()),
        docstring: Some("Executes payment charge".to_string()),
    });

    let n1 = GraphNode::new(
        sym_order,
        interner.intern("process_order"),
        interner.intern("payment::process_order"),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(1),
        dummy_span,
        Confidence::Confirmed,
        false,
    );
    let n2 = GraphNode::new(
        sym_charge,
        interner.intern("charge"),
        interner.intern("bank::charge"),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(2),
        dummy_span,
        Confidence::Confirmed,
        false,
    );
    graph.add_node(n1);
    graph.add_node(n2);
    graph
        .add_edge(
            sym_order,
            sym_charge,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    index
        .index_symbol(&create_sample_doc(
            1,
            1,
            "process_order",
            "payment::process_order",
            "Function",
            "src/payment.rs",
            Some("Processes customer order and charges payment"),
            Some("pub fn process_order(id: u64) -> bool"),
            None,
        ))
        .unwrap();
    index
        .index_symbol(&create_sample_doc(
            2,
            2,
            "charge",
            "bank::charge",
            "Function",
            "src/bank.rs",
            Some("Executes payment charge"),
            Some("pub fn charge(id: u64) -> bool"),
            None,
        ))
        .unwrap();
    index.commit().unwrap();

    // 1. Ample Budget: verify all 5 levels populate
    let builder_ample = ContextBundleBuilder::new("process_order", 4000);
    let bundle = builder_ample.build(&index, &graph, &symbol_table, &interner, &sources);

    assert!(bundle.level1_overview.is_some());
    assert!(!bundle.level2_files.is_empty());
    assert!(!bundle.level3_symbols.is_empty());
    assert!(!bundle.level4_relationships.is_empty());
    assert!(!bundle.level5_evidence.is_empty());
    assert!(!bundle.budget_report.is_truncated);
    assert!(bundle.budget_report.tokens_used <= 4000);

    // 2. Strict Budget Boundary: verify graceful truncation
    let builder_tight = ContextBundleBuilder::new("process_order", 50);
    let tight_bundle = builder_tight.build(&index, &graph, &symbol_table, &interner, &sources);

    assert!(
        tight_bundle.budget_report.tokens_used <= 50,
        "Tokens used was {} > 50",
        tight_bundle.budget_report.tokens_used
    );
    assert!(tight_bundle.budget_report.is_truncated);
}

#[test]
fn test_ctx_09_concurrent_search_pep703() {
    let index = Arc::new(SearchIndex::create_in_ram().unwrap());

    // Index 10 seed documents
    for i in 1..=10 {
        let doc = create_sample_doc(
            i,
            1,
            &format!("worker_fn_{}", i),
            &format!("workers::worker_fn_{}", i),
            "Function",
            "src/workers.rs",
            Some(&format!("Worker background process {}", i)),
            None,
            None,
        );
        index.index_symbol(&doc).unwrap();
    }
    index.commit().unwrap();

    let mut handles = Vec::new();

    // Spawn 4 parallel reader threads executing BM25 queries concurrently
    for thread_id in 0..4 {
        let idx = index.clone();
        handles.push(std::thread::spawn(move || {
            let mut hit_count = 0;
            for q in 1..=20 {
                let query = format!("worker_fn_{}", (q % 10) + 1);
                let hits = idx.search(&query, 5).expect("Concurrent search failed");
                hit_count += hits.len();
                std::hint::spin_loop();
            }
            (thread_id, hit_count)
        }));
    }

    for h in handles {
        let (id, count) = h.join().expect("Thread panicked");
        assert!(count > 0, "Thread {} should have found search hits", id);
    }
}

#[test]
fn test_ctx_10_end_to_end_polyglot_repository_sandbox() {
    let index = SearchIndex::create_in_ram().unwrap();
    let mut graph = TarkikGraph::new();
    let symbol_table = SymbolTable::new();
    let interner = StringInterner::new();

    let dummy_span = Span::new(Position::new(1, 0, 0), Position::new(15, 0, 300));

    let mut sources = HashMap::new();
    sources.insert(
        "services/auth.rs".to_string(),
        r#"
pub fn authenticate_user(token: &str) -> bool {
    let valid = verify_jwt(token);
    read_blob(token);
    valid
}

pub fn verify_jwt(token: &str) -> bool {
    !token.is_empty()
}
"#
        .to_string(),
    );

    sources.insert(
        "services/billing.py".to_string(),
        r#"
class BillingEngine:
    """Core billing engine for processing payments and recurring subscriptions."""
    def process_invoice(self, user_token: str, amount: float) -> bool:
        auth_ok = authenticate_user(user_token)
        return auth_ok and amount > 0
"#
        .to_string(),
    );

    sources.insert(
        "services/storage.rs".to_string(),
        r#"
pub fn read_blob(key: &str) -> Vec<u8> {
    println!("reading blob {}", key);
    vec![1, 2, 3]
}
"#
        .to_string(),
    );

    let sym_auth = SymbolId::new(100);
    let sym_jwt = SymbolId::new(101);
    let sym_billing = SymbolId::new(200);
    let sym_storage = SymbolId::new(300);

    // Register symbols in table
    symbol_table.insert(SymbolRecord {
        id: sym_auth,
        name: interner.intern("authenticate_user"),
        qualified_name: interner.intern("auth::authenticate_user"),
        kind: SymbolKind::Function,
        visibility: Visibility::Public,
        file_id: FileId::new(1),
        scope_id: ScopeId::new(0),
        span: dummy_span,
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some("pub fn authenticate_user(token: &str) -> bool".to_string()),
        docstring: Some("Validates security tokens and verifies credentials".to_string()),
    });

    symbol_table.insert(SymbolRecord {
        id: sym_jwt,
        name: interner.intern("verify_jwt"),
        qualified_name: interner.intern("auth::verify_jwt"),
        kind: SymbolKind::Function,
        visibility: Visibility::Public,
        file_id: FileId::new(1),
        scope_id: ScopeId::new(0),
        span: dummy_span,
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some("pub fn verify_jwt(token: &str) -> bool".to_string()),
        docstring: None,
    });

    symbol_table.insert(SymbolRecord {
        id: sym_billing,
        name: interner.intern("process_invoice"),
        qualified_name: interner.intern("BillingEngine::process_invoice"),
        kind: SymbolKind::Method,
        visibility: Visibility::Public,
        file_id: FileId::new(2),
        scope_id: ScopeId::new(0),
        span: dummy_span,
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some(
            "def process_invoice(self, user_token: str, amount: float) -> bool".to_string(),
        ),
        docstring: Some(
            "Processes recurring customer invoice and validates authorization".to_string(),
        ),
    });

    symbol_table.insert(SymbolRecord {
        id: sym_storage,
        name: interner.intern("read_blob"),
        qualified_name: interner.intern("storage::read_blob"),
        kind: SymbolKind::Function,
        visibility: Visibility::Public,
        file_id: FileId::new(3),
        scope_id: ScopeId::new(0),
        span: dummy_span,
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some("pub fn read_blob(key: &str) -> Vec<u8>".to_string()),
        docstring: Some("Reads persistent blob storage data".to_string()),
    });

    // Ingest nodes & directed edges in Tarkik
    let n1 = GraphNode::new(
        sym_auth,
        interner.intern("authenticate_user"),
        interner.intern("auth::authenticate_user"),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(1),
        dummy_span,
        Confidence::Confirmed,
        false,
    );
    let n2 = GraphNode::new(
        sym_jwt,
        interner.intern("verify_jwt"),
        interner.intern("auth::verify_jwt"),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(1),
        dummy_span,
        Confidence::Confirmed,
        false,
    );
    let n3 = GraphNode::new(
        sym_billing,
        interner.intern("process_invoice"),
        interner.intern("BillingEngine::process_invoice"),
        SymbolKind::Method,
        Visibility::Public,
        FileId::new(2),
        dummy_span,
        Confidence::Confirmed,
        false,
    );
    let n4 = GraphNode::new(
        sym_storage,
        interner.intern("read_blob"),
        interner.intern("storage::read_blob"),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(3),
        dummy_span,
        Confidence::Confirmed,
        false,
    );

    graph.add_node(n1);
    graph.add_node(n2);
    graph.add_node(n3);
    graph.add_node(n4);

    // Call edges: process_invoice -> authenticate_user -> read_blob, authenticate_user -> verify_jwt
    graph
        .add_edge(
            sym_billing,
            sym_auth,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            sym_auth,
            sym_storage,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            sym_auth,
            sym_jwt,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    // Index documents into Tantivy
    let docs = vec![
        create_sample_doc(
            100,
            1,
            "authenticate_user",
            "auth::authenticate_user",
            "Function",
            "services/auth.rs",
            Some("Validates security tokens and verifies credentials"),
            Some("pub fn authenticate_user(token: &str) -> bool"),
            Some("verify_jwt read_blob"),
        ),
        create_sample_doc(
            101,
            1,
            "verify_jwt",
            "auth::verify_jwt",
            "Function",
            "services/auth.rs",
            None,
            Some("pub fn verify_jwt(token: &str) -> bool"),
            None,
        ),
        create_sample_doc(
            200,
            2,
            "process_invoice",
            "BillingEngine::process_invoice",
            "Method",
            "services/billing.py",
            Some("Processes recurring customer invoice and validates authorization"),
            Some("def process_invoice(self, user_token: str, amount: float) -> bool"),
            Some("authenticate_user"),
        ),
        create_sample_doc(
            300,
            3,
            "read_blob",
            "storage::read_blob",
            "Function",
            "services/storage.rs",
            Some("Reads persistent blob storage data"),
            Some("pub fn read_blob(key: &str) -> Vec<u8>"),
            None,
        ),
    ];
    index.index_symbols_batch(&docs).unwrap();
    index.commit().unwrap();

    // Query with Natural Language: "How does invoice billing authenticate users?"
    let start = std::time::Instant::now();
    let builder = ContextBundleBuilder::new("invoice billing authenticate users", 2500);
    let bundle = builder.build(&index, &graph, &symbol_table, &interner, &sources);
    let elapsed = start.elapsed();

    println!(
        "Context generation latency: {:.3} ms",
        elapsed.as_secs_f64() * 1000.0
    );
    assert!(
        elapsed.as_millis() < 50,
        "Context assembly took too long: {:?}",
        elapsed
    );

    // Verify all 5 context tiers populated
    assert!(bundle.level1_overview.is_some());
    assert!(!bundle.level2_files.is_empty());
    assert!(!bundle.level3_symbols.is_empty());
    assert!(!bundle.level4_relationships.is_empty());
    assert!(!bundle.level5_evidence.is_empty());

    // Verify token budget was respected
    assert!(bundle.budget_report.tokens_used <= 2500);
    assert!(!bundle.budget_report.is_truncated);

    // Verify top candidates match query intent
    let top_sym = &bundle.level3_symbols[0];
    assert!(
        top_sym.name == "process_invoice" || top_sym.name == "authenticate_user",
        "Top symbol should be process_invoice or authenticate_user, got: {}",
        top_sym.name
    );

    // Verify JSON serialization for AI tool response
    let json_str = serde_json::to_string_pretty(&bundle).unwrap();
    assert!(!json_str.is_empty());
}
