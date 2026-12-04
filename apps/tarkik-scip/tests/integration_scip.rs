use std::path::Path;
use std::time::{Duration, SystemTime};

use protobuf::{EnumOrUnknown, Message};
use scip::types::{Document, Index, Occurrence, PositionEncoding, SymbolRole};
use tarkik_core::{
    Confidence, EdgeProvenance, FileId, Position, RelationshipKind, Span, StringInterner, SymbolId,
    SymbolKind, Visibility,
};
use tarkik_scip::{
    import_scip_bytes, is_scip_file_fresh, line_col_to_byte_offset, normalize_scip_path,
    resolve_workspace_path,
};
use tarkik_semantic::{ScopeId, SymbolRecord, SymbolTable};
use tarkik_storage::{DerivedSnapshotCache, StorageEngine, DERIVED_SCHEMA_HASH};

fn seed_file_and_symbols(
    engine: &StorageEngine,
    file_id: FileId,
    rel_path: &str,
    content: &str,
    symbols: &[(SymbolId, &str, usize, usize)],
) {
    let hash = blake3::hash(content.as_bytes()).to_hex().to_string();
    let lines = content.lines().count().max(1);
    engine
        .upsert_file(file_id, rel_path, &hash, content.len(), lines, "rust")
        .unwrap();

    let interner = StringInterner::new();
    let table = SymbolTable::new();
    for &(sid, name, start_byte, end_byte) in symbols {
        let interned = interner.intern(name);
        table.insert(SymbolRecord {
            id: sid,
            name: interned,
            qualified_name: interned,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id,
            scope_id: ScopeId::new(0),
            span: Span::new(
                Position::new(1, 1, start_byte),
                Position::new(1, 1, end_byte),
            ),
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
    }
    engine.sync_symbols(&table, &interner).unwrap();
}

fn make_occurrence(range: Vec<i32>, symbol: &str, roles: i32) -> Occurrence {
    let mut occ = Occurrence::new();
    occ.range = range;
    occ.symbol = symbol.to_string();
    occ.symbol_roles = roles;
    occ
}

#[test]
fn test_position_encoding_utf8_utf16_utf32_non_ascii_offsets() {
    // Line 0: "// 🦀 café\n"
    // Bytes:   "/"(1) "/"(1) " "(1) "🦀"(4) " "(1) "c"(1) "a"(1) "f"(1) "é"(2) "\n"(1)
    // "fn_target" on line 1: "fn 🦀_target() {}"
    //   "fn "(3 bytes, 3 utf16, 3 utf32)
    //   "🦀"(4 bytes, 2 utf16, 1 utf32)
    //   "_target" starts at:
    //     UTF-8 col = 7
    //     UTF-16 col = 5
    //     UTF-32 col = 4
    let source = "// 🦀 café\nfn 🦀_target() {}\n";
    let line1_start = "// 🦀 café\n".len();
    let expected_byte = line1_start + "fn 🦀".len();

    assert_eq!(
        line_col_to_byte_offset(
            source,
            1,
            7,
            PositionEncoding::UTF8CodeUnitOffsetFromLineStart
        ),
        Some(expected_byte)
    );
    assert_eq!(
        line_col_to_byte_offset(
            source,
            1,
            5,
            PositionEncoding::UTF16CodeUnitOffsetFromLineStart
        ),
        Some(expected_byte)
    );
    assert_eq!(
        line_col_to_byte_offset(
            source,
            1,
            4,
            PositionEncoding::UTF32CodeUnitOffsetFromLineStart
        ),
        Some(expected_byte)
    );
}

#[test]
fn test_synthetic_scip_import_with_all_position_encodings() {
    let dir = tempfile::tempdir().unwrap();
    let repo_root = dir.path();
    std::fs::create_dir_all(repo_root.join(".tarkik")).unwrap();
    std::fs::create_dir_all(repo_root.join("src")).unwrap();

    // Three files, each encoded with a different SCIP PositionEncoding and multi-byte non-ASCII chars.
    let utf8_src = "fn 🦀_callee() {}\n";
    let utf16_src = "fn é_caller() { 🦀_callee(); }\n";
    let utf32_src = "fn 🚀_caller2() { 🦀_callee(); }\n";

    std::fs::write(repo_root.join("src/utf8_mod.rs"), utf8_src).unwrap();
    std::fs::write(repo_root.join("src/utf16_mod.rs"), utf16_src).unwrap();
    std::fs::write(repo_root.join("src/utf32_mod.rs"), utf32_src).unwrap();

    let db_path = repo_root.join(".tarkik").join("tarkik.db");
    let engine = StorageEngine::open(&db_path).unwrap();

    let sid_callee = SymbolId::new(10);
    let sid_caller_16 = SymbolId::new(20);
    let sid_caller_32 = SymbolId::new(30);

    seed_file_and_symbols(
        &engine,
        FileId::new(1),
        "src/utf8_mod.rs",
        utf8_src,
        &[(sid_callee, "callee", 0, utf8_src.len())],
    );
    seed_file_and_symbols(
        &engine,
        FileId::new(2),
        "src/utf16_mod.rs",
        utf16_src,
        &[(sid_caller_16, "caller16", 0, utf16_src.len())],
    );
    seed_file_and_symbols(
        &engine,
        FileId::new(3),
        "src/utf32_mod.rs",
        utf32_src,
        &[(sid_caller_32, "caller32", 0, utf32_src.len())],
    );

    let scip_sym = "rust-analyzer cargo demo 0.1.0 `🦀_callee`().";

    // Doc 1: UTF-8 encoding, definition of `🦀_callee` at col 3..14 (bytes)
    let mut doc_utf8 = Document::new();
    doc_utf8.relative_path = "src/utf8_mod.rs".to_string();
    doc_utf8.position_encoding =
        EnumOrUnknown::new(PositionEncoding::UTF8CodeUnitOffsetFromLineStart);
    doc_utf8.occurrences.push(make_occurrence(
        vec![0, 3, 14],
        scip_sym,
        SymbolRole::Definition as i32,
    ));

    // Doc 2: UTF-16 encoding, reference to `🦀_callee` in "fn é_caller() { 🦀_callee(); }"
    // UTF-16 offset of "🦀_callee": "fn é_caller() { " has 16 UTF-16 units.
    let mut doc_utf16 = Document::new();
    doc_utf16.relative_path = "./src/utf16_mod.rs".to_string();
    doc_utf16.position_encoding =
        EnumOrUnknown::new(PositionEncoding::UTF16CodeUnitOffsetFromLineStart);
    doc_utf16.occurrences.push(make_occurrence(
        vec![0, 16, 25],
        scip_sym,
        0, // reference -> RelationshipKind::Calls
    ));

    // Doc 3: UTF-32 encoding, reference to `🦀_callee` in "fn 🚀_caller2() { 🦀_callee(); }"
    // UTF-32 offset of "🦀_callee": "fn 🚀_caller2() { " has 17 Unicode scalars.
    let mut doc_utf32 = Document::new();
    doc_utf32.relative_path = "src\\utf32_mod.rs".to_string();
    doc_utf32.position_encoding =
        EnumOrUnknown::new(PositionEncoding::UTF32CodeUnitOffsetFromLineStart);
    doc_utf32
        .occurrences
        .push(make_occurrence(vec![0, 17, 25], scip_sym, 0));

    let mut index = Index::new();
    index.documents = vec![doc_utf8, doc_utf16, doc_utf32];
    let bytes = index.write_to_bytes().unwrap();

    let report = import_scip_bytes(&bytes, repo_root, &engine, &db_path).unwrap();
    assert_eq!(report.files_seen, 3);
    assert_eq!(report.files_imported, 3);
    assert_eq!(report.edges_imported, 2);
    assert_eq!(report.new_revision, Some(1));

    let rev_edges = engine.query_reverse_edges(sid_callee).unwrap();
    assert_eq!(rev_edges.len(), 2);
    assert!(rev_edges.contains(&(sid_caller_16, RelationshipKind::Calls as u8, 0)));
    assert!(rev_edges.contains(&(sid_caller_32, RelationshipKind::Calls as u8, 0)));

    // Verify EdgeProvenance::Compiler is persisted in SQLite.
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let prov: i64 = conn
        .query_row(
            "SELECT provenance FROM edges WHERE source_id = ?1 AND target_id = ?2",
            rusqlite::params![sid_caller_16.as_u64() as i64, sid_callee.as_u64() as i64],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(prov, EdgeProvenance::Compiler.as_u8() as i64);
}

#[test]
fn test_posix_path_normalization_cross_platform() {
    assert_eq!(normalize_scip_path("./src/lib.rs"), "src/lib.rs");
    assert_eq!(
        normalize_scip_path("src\\sub//mod_a.rs"),
        "src/sub/mod_a.rs"
    );
    assert_eq!(normalize_scip_path("/crates/a/./b.rs"), "crates/a/b.rs");

    let root = Path::new("/workspace/repo");
    let resolved = resolve_workspace_path(root, "src/sub/mod_a.rs").unwrap();
    assert_eq!(resolved, root.join("src").join("sub").join("mod_a.rs"));
}

#[test]
fn test_git_mtime_touch_vs_content_edit_blake3_freshness() {
    let dir = tempfile::tempdir().unwrap();
    let repo_root = dir.path();
    std::fs::create_dir_all(repo_root.join(".tarkik")).unwrap();
    std::fs::create_dir_all(repo_root.join("src")).unwrap();

    let file_path = repo_root.join("src/lib.rs");
    let initial_src = "pub fn target() {}\npub fn caller() { target(); }\n";
    std::fs::write(&file_path, initial_src).unwrap();

    let db_path = repo_root.join(".tarkik").join("tarkik.db");
    let engine = StorageEngine::open(&db_path).unwrap();
    let sid_target = SymbolId::new(1);
    let sid_caller = SymbolId::new(2);
    seed_file_and_symbols(
        &engine,
        FileId::new(1),
        "src/lib.rs",
        initial_src,
        &[
            (sid_target, "target", 0, 18),
            (sid_caller, "caller", 19, initial_src.len()),
        ],
    );

    let mut doc = Document::new();
    doc.relative_path = "src/lib.rs".to_string();
    doc.position_encoding = EnumOrUnknown::new(PositionEncoding::UTF8CodeUnitOffsetFromLineStart);
    doc.occurrences.push(make_occurrence(
        vec![0, 7, 13],
        "scip-sym target",
        SymbolRole::Definition as i32,
    ));
    doc.occurrences
        .push(make_occurrence(vec![1, 18, 24], "scip-sym target", 0));
    let mut index = Index::new();
    index.documents = vec![doc];
    let bytes = index.write_to_bytes().unwrap();

    let r1 = import_scip_bytes(&bytes, repo_root, &engine, &db_path).unwrap();
    assert_eq!(r1.files_imported, 1);
    assert_eq!(r1.edges_imported, 1);
    assert!(is_scip_file_fresh(&engine, repo_root, "src/lib.rs").unwrap());

    // Simulate `git checkout` / `touch`: advance mtime without changing file content.
    {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(&file_path)
            .unwrap();
        let future = SystemTime::now() + Duration::from_secs(120);
        f.set_modified(future).unwrap();
    }
    // BLAKE3 is unchanged -> SCIP edges remain valid, and re-import skips unchanged file.
    assert!(is_scip_file_fresh(&engine, repo_root, "src/lib.rs").unwrap());
    let r2 = import_scip_bytes(&bytes, repo_root, &engine, &db_path).unwrap();
    assert_eq!(r2.files_skipped_unchanged, 1);
    assert_eq!(r2.files_imported, 0);
    assert_eq!(r2.new_revision, None);

    // Edit file content -> BLAKE3 changes -> SCIP is stale so live Tree-sitter wins.
    std::fs::write(
        &file_path,
        "pub fn target() {}\npub fn caller() { /* edited */ }\n",
    )
    .unwrap();
    assert!(!is_scip_file_fresh(&engine, repo_root, "src/lib.rs").unwrap());
}

#[test]
fn test_transactional_revision_bump_invalidates_stale_snapshot_mmap() {
    let dir = tempfile::tempdir().unwrap();
    let repo_root = dir.path();
    let tarkik_dir = repo_root.join(".tarkik");
    let cache_dir = tarkik_dir.join("cache");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::create_dir_all(repo_root.join("src")).unwrap();

    let src = "pub fn a() {}\npub fn b() { a(); }\n";
    std::fs::write(repo_root.join("src/main.rs"), src).unwrap();

    let db_path = tarkik_dir.join("tarkik.db");
    let engine = StorageEngine::open(&db_path).unwrap();
    seed_file_and_symbols(
        &engine,
        FileId::new(1),
        "src/main.rs",
        src,
        &[
            (SymbolId::new(101), "a", 0, 13),
            (SymbolId::new(102), "b", 14, src.len()),
        ],
    );

    let old_rev = engine.current_db_revision().unwrap();
    assert_eq!(old_rev, 0);

    // Write a derived snapshot for old_rev (aligned 16-byte payload).
    let payload = [0u8; 32];
    DerivedSnapshotCache::write_atomic(&cache_dir, old_rev, DERIVED_SCHEMA_HASH, &payload).unwrap();
    assert!(
        DerivedSnapshotCache::open_mmap_fast(&cache_dir, old_rev, DERIVED_SCHEMA_HASH)
            .unwrap()
            .is_some()
    );

    let mut doc = Document::new();
    doc.relative_path = "src/main.rs".to_string();
    doc.position_encoding = EnumOrUnknown::new(PositionEncoding::UTF8CodeUnitOffsetFromLineStart);
    doc.occurrences.push(make_occurrence(
        vec![0, 7, 8],
        "scip-sym a",
        SymbolRole::Definition as i32,
    ));
    doc.occurrences
        .push(make_occurrence(vec![1, 13, 14], "scip-sym a", 0));
    let mut index = Index::new();
    index.documents = vec![doc];
    let bytes = index.write_to_bytes().unwrap();

    let report = import_scip_bytes(&bytes, repo_root, &engine, &db_path).unwrap();
    let new_rev = engine.current_db_revision().unwrap();
    assert_eq!(report.new_revision, Some(new_rev));
    assert_eq!(new_rev, old_rev + 1);

    // Old snap_<old_rev>.rkyv is stale for new_rev -> open_mmap_fast returns Ok(None),
    // forcing rebuild from SQLite.
    assert!(
        DerivedSnapshotCache::open_mmap_fast(&cache_dir, new_rev, DERIVED_SCHEMA_HASH)
            .unwrap()
            .is_none()
    );
}
