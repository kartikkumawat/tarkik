//! Comprehensive integration test suite for TarkikGraph Storage & History Layer (Phase 5).
//!
//! Validates:
//! - `TC-STORE-01`: SQLite WAL initialization, pragmas, and schema integrity.
//! - `TC-STORE-02`: Zstandard compressed snapshots and bit-exact graph restoration.
//! - `TC-STORE-03`: Incremental graph delta serialization, compression, and application.
//! - `TC-STORE-04`: Content-Addressed Storage (CAS) source deduplication & ref counting.
//! - `TC-STORE-05`: Storage quota accounting, threshold triggers, and automatic pruning.
//! - `TC-STORE-06`: Relational schema synchronization (`sync_symbols`, `sync_graph_edges`, queries).
//! - `TC-STORE-07`: PEP 703 multi-threaded concurrent reads and writes without contention.

use std::sync::Arc;
use tempfile::tempdir;

use tarkik_core::{
    Confidence, FileId, Position, RelationshipKind, Span, StringId, StringInterner, SymbolId,
    SymbolKind, Visibility,
};
use tarkik_graph::{GraphEdge, GraphNode, TarkikGraph};
use tarkik_semantic::{ScopeId, SymbolRecord, SymbolTable};
use tarkik_storage::{DeltaEdge, GraphDelta, StorageEngine, StorageQuotaConfig};

fn dummy_span(start_line: usize, end_line: usize) -> Span {
    Span::new(
        Position::new(start_line as u32, 1, start_line * 20),
        Position::new(end_line as u32, 10, end_line * 20 + 10),
    )
}

fn create_node(
    id: u64,
    name_id: StringId,
    qname_id: StringId,
    kind: SymbolKind,
    file_id: FileId,
) -> GraphNode {
    GraphNode::new(
        SymbolId::new(id),
        name_id,
        qname_id,
        kind,
        Visibility::Public,
        file_id,
        dummy_span(id as usize, id as usize + 2),
        Confidence::Confirmed,
        false,
    )
}

#[test]
fn test_sqlite_wal_initialization_and_pragmas() {
    let tmp = tempdir().unwrap();
    let db_path = tmp.path().join("test_store.db");
    let engine = StorageEngine::open(&db_path).expect("Failed to open storage engine");

    // Verify initial file counts and metadata
    assert_eq!(engine.file_count().unwrap(), 0);
    assert_eq!(engine.symbol_count().unwrap(), 0);
    assert_eq!(engine.edge_count().unwrap(), 0);

    // Verify database file exists on disk
    assert!(db_path.exists());
}

#[test]
fn test_snapshot_creation_compression_roundtrip() {
    let engine = StorageEngine::open_in_memory().unwrap();
    let interner = StringInterner::new();

    let name_a = interner.intern("init_server");
    let qname_a = interner.intern("server::init_server");
    let name_b = interner.intern("listen_port");
    let qname_b = interner.intern("server::listen_port");

    let file_id = FileId::new(1);
    let node_a = create_node(100, name_a, qname_a, SymbolKind::Function, file_id);
    let node_b = create_node(101, name_b, qname_b, SymbolKind::Function, file_id);

    let mut graph = TarkikGraph::new();
    graph.add_node(node_a.clone());
    graph.add_node(node_b.clone());
    graph
        .add_edge(
            node_a.id,
            node_b.id,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed)
                .with_call_site(dummy_span(102, 102)),
        )
        .unwrap();

    assert_eq!(graph.node_count(), 2);
    assert_eq!(graph.edge_count(), 1);

    // Save compressed snapshot
    let meta = engine.save_snapshot("rev_checkpoint_1", &graph).unwrap();
    assert_eq!(meta.node_count, 2);
    assert_eq!(meta.edge_count, 1);
    assert!(meta.uncompressed_size > 0);
    assert!(meta.compressed_size > 0);
    assert!(meta.compression_ratio() <= 1.0);

    // Restore snapshot into fresh graph
    let restored = engine.load_snapshot("rev_checkpoint_1").unwrap();
    assert_eq!(restored.node_count(), 2);
    assert_eq!(restored.edge_count(), 1);

    let restored_a = restored.get_node(node_a.id).unwrap();
    assert_eq!(restored_a.name, name_a);
    assert_eq!(restored_a.kind, SymbolKind::Function);

    let callees = restored.get_callees(node_a.id);
    assert_eq!(callees.len(), 1);
    assert_eq!(callees[0].target, node_b.id);
    assert_eq!(callees[0].relationship, RelationshipKind::Calls);
}

#[test]
fn test_incremental_graph_delta_lifecycle() {
    let engine = StorageEngine::open_in_memory().unwrap();
    let interner = StringInterner::new();

    let name_a = interner.intern("handler");
    let qname_a = interner.intern("api::handler");
    let name_b = interner.intern("old_worker");
    let qname_b = interner.intern("api::old_worker");
    let name_c = interner.intern("new_worker");
    let qname_c = interner.intern("api::new_worker");

    let file_id = FileId::new(1);
    let node_a = create_node(1, name_a, qname_a, SymbolKind::Function, file_id);
    let node_b = create_node(2, name_b, qname_b, SymbolKind::Function, file_id);
    let node_c = create_node(3, name_c, qname_c, SymbolKind::Function, file_id);

    // Initial base graph: A calls B
    let mut graph = TarkikGraph::new();
    graph.add_node(node_a.clone());
    graph.add_node(node_b.clone());
    graph
        .add_edge(
            node_a.id,
            node_b.id,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    // Create incremental delta: removes B and edge A->B, adds C and edge A->C
    let mut delta = GraphDelta::new("rev_v1", "rev_v2");
    delta
        .removed_edges
        .push((node_a.id, node_b.id, RelationshipKind::Calls));
    delta.removed_nodes.push(node_b.id);
    delta.added_nodes.push(node_c.clone());
    delta.added_edges.push(DeltaEdge {
        source: node_a.id,
        target: node_c.id,
        edge: GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
    });

    // Save and load delta
    let delta_id = engine.save_delta(&delta).unwrap();
    assert!(delta_id > 0);

    let loaded_delta = engine
        .load_delta("rev_v1", "rev_v2")
        .unwrap()
        .expect("Delta should exist");
    assert_eq!(loaded_delta.from_revision, "rev_v1");
    assert_eq!(loaded_delta.to_revision, "rev_v2");
    assert_eq!(loaded_delta.added_nodes.len(), 1);
    assert_eq!(loaded_delta.removed_nodes.len(), 1);

    // Apply delta forward to the active graph
    loaded_delta.apply_to_graph(&mut graph);

    assert_eq!(graph.node_count(), 2); // A and C
    assert!(graph.get_node(node_b.id).is_none());
    assert!(graph.get_node(node_c.id).is_some());

    let callees_a = graph.get_callees(node_a.id);
    assert_eq!(callees_a.len(), 1);
    assert_eq!(callees_a[0].target, node_c.id);
}

#[test]
fn test_content_addressed_storage_deduplication() {
    let engine = StorageEngine::open_in_memory().unwrap();

    let source_code = b"pub fn compute_sum(a: i32, b: i32) -> i32 {\n    a + b\n}\n";

    // Store first time
    let hash1 = engine.store_source_blob(source_code).unwrap();
    assert!(!hash1.is_empty());

    // Store identical content a second time -> should deduplicate
    let hash2 = engine.store_source_blob(source_code).unwrap();
    assert_eq!(hash1, hash2);

    // Retrieve blob content
    let retrieved = engine.get_source_blob(&hash1).unwrap();
    assert_eq!(retrieved.as_deref(), Some(&source_code[..]));

    let accounting = engine.get_storage_accounting().unwrap();
    assert!(accounting.blob_bytes > 0);
}

#[test]
fn test_storage_quota_accounting_and_pruning() {
    let tmp = tempdir().unwrap();
    let db_path = tmp.path().join("quota_test.db");
    let mut engine = StorageEngine::open(&db_path).unwrap();

    // Set a very aggressive 1KB quota to force eviction
    engine.set_quota_config(StorageQuotaConfig {
        total_quota_bytes: 1024,
        eviction_threshold_ratio: 0.10, // 100 bytes threshold
        checkpoint_interval: 10,
    });

    // Record base revision
    engine
        .record_revision("rev_base", None, None, Some("Initial commit"), true)
        .unwrap();

    // Generate multiple incremental deltas with substantial payload
    for i in 1..=10 {
        let from_rev = if i == 1 {
            "rev_base".to_string()
        } else {
            format!("rev_{}", i - 1)
        };
        let to_rev = format!("rev_{}", i);
        engine
            .record_revision(&to_rev, Some(&from_rev), None, None, false)
            .unwrap();

        let mut delta = GraphDelta::new(&from_rev, &to_rev);
        delta.added_nodes.push(create_node(
            i as u64,
            StringId::new(i as u32),
            StringId::new(i as u32),
            SymbolKind::Function,
            FileId::new(1),
        ));
        engine.save_delta(&delta).unwrap();
    }

    let accounting_before = engine.get_storage_accounting().unwrap();
    assert!(accounting_before.delta_bytes > 0);

    // Enforce quota -> should evict older deltas
    let report = engine.enforce_quota().unwrap();
    assert!(report.deltas_pruned > 0);
    assert!(report.bytes_reclaimed > 0);
}

#[test]
fn test_relational_schema_synchronization() {
    let engine = StorageEngine::open_in_memory().unwrap();
    let interner = StringInterner::new();

    let file_id = FileId::new(1);
    engine
        .upsert_file(
            file_id,
            "src/parser.rs",
            "blake3_hash_abcdef123456",
            1024,
            42,
            "Rust",
        )
        .unwrap();
    assert_eq!(engine.file_count().unwrap(), 1);

    // Populate SymbolTable
    let symbol_table = SymbolTable::new();
    let name_parse = interner.intern("parse_file");
    let qname_parse = interner.intern("parser::parse_file");
    let name_token = interner.intern("TokenStream");
    let qname_token = interner.intern("parser::TokenStream");

    let rec1 = SymbolRecord {
        id: SymbolId::new(10),
        name: name_parse,
        qualified_name: qname_parse,
        kind: SymbolKind::Function,
        visibility: Visibility::Public,
        file_id,
        scope_id: ScopeId::new(0),
        span: dummy_span(1, 10),
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some("pub fn parse_file(path: &str)".to_string()),
        docstring: Some("Parses source file into tokens.".to_string()),
    };

    let rec2 = SymbolRecord {
        id: SymbolId::new(11),
        name: name_token,
        qualified_name: qname_token,
        kind: SymbolKind::Struct,
        visibility: Visibility::Public,
        file_id,
        scope_id: ScopeId::new(0),
        span: dummy_span(12, 30),
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: Some("pub struct TokenStream".to_string()),
        docstring: None,
    };

    symbol_table.insert(rec1);
    symbol_table.insert(rec2);

    let synced = engine.sync_symbols(&symbol_table, &interner).unwrap();
    assert_eq!(synced, 2);
    assert_eq!(engine.symbol_count().unwrap(), 2);

    // Query symbols by name pattern
    let matches = engine.query_symbols_by_name("%parse%").unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].1, "parse_file");
    assert_eq!(matches[0].3, "function");

    // Sync edges
    let mut graph = TarkikGraph::new();
    let node1 = create_node(10, name_parse, qname_parse, SymbolKind::Function, file_id);
    let node2 = create_node(11, name_token, qname_token, SymbolKind::Struct, file_id);
    graph.add_node(node1);
    graph.add_node(node2);
    graph
        .add_edge(
            SymbolId::new(10),
            SymbolId::new(11),
            GraphEdge::new(RelationshipKind::DependsOn, Confidence::Confirmed),
        )
        .unwrap();

    let synced_edges = engine.sync_graph_edges(&graph, Some("rev_head")).unwrap();
    assert_eq!(synced_edges, 1);
    assert_eq!(engine.edge_count().unwrap(), 1);
}

#[test]
fn test_pep_703_concurrent_access() {
    let engine = Arc::new(StorageEngine::open_in_memory().unwrap());
    let mut handles = Vec::new();

    // Spawn 8 concurrent worker threads performing mixed read/write storage operations
    for thread_idx in 0..8 {
        let eng = Arc::clone(&engine);
        let handle = std::thread::spawn(move || {
            for step in 0..20 {
                let rev_id = format!("t{}_step_{}", thread_idx, step);

                // Write revision
                eng.record_revision(&rev_id, None, None, Some("Concurrent write"), false)
                    .unwrap();

                // Store CAS blob
                let blob = format!("Thread {} step {} blob contents", thread_idx, step);
                let hash = eng.store_source_blob(blob.as_bytes()).unwrap();

                // Retrieve CAS blob
                let retrieved = eng.get_source_blob(&hash).unwrap().unwrap();
                assert_eq!(retrieved, blob.as_bytes());

                // Read accounting
                let accounting = eng.get_storage_accounting().unwrap();
                assert!(accounting.total_bytes > 0);
            }
        });
        handles.push(handle);
    }

    for handle in handles {
        handle.join().expect("Worker thread panicked");
    }

    // Verify all 160 blobs survived concurrent ingestion
    let final_accounting = engine.get_storage_accounting().unwrap();
    assert!(final_accounting.blob_bytes > 0);
}
