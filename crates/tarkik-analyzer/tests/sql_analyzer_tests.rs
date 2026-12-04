use std::collections::HashMap;
use std::fs;

use tarkik_analyzer::{
    AnalyzerEngine, DdlCatalog, SqlAnalyzer, SqlCallGraph, SqlSeverity, SQL_TOUCHES_KIND_BITS,
};
use tarkik_core::{Confidence, RelationshipKind, SymbolId};
use tarkik_graph::{PackedEdgeMeta, SoaCsrGraph};
use tempfile::TempDir;

#[test]
fn test_natural_numeric_two_pass_ddl_and_sql01_sql04_cte_temp() {
    // Deliberately pass files out of order: 10_alter before 9_init, indexes.sql before schema.sql.
    let files = vec![
        (
            "migrations/10_alter.sql".to_string(),
            r#"
            ALTER TABLE users ADD COLUMN b VARCHAR(64);
            CREATE INDEX CONCURRENTLY idx_users_ab ON users (a, b);
            "#
            .to_string(),
        ),
        (
            "migrations/9_init.sql".to_string(),
            r#"
            CREATE TABLE "Users" (
                id BIGINT PRIMARY KEY,
                a VARCHAR(64)
            );
            "#
            .to_string(),
        ),
        (
            "ddl/indexes.sql".to_string(),
            r#"
            CREATE NONCLUSTERED INDEX idx_orders_email ON [dbo].[Orders] (email);
            CREATE INDEX idx_orders_temp ON [dbo].[Orders] (status);
            DROP INDEX idx_orders_temp ON [dbo].[Orders];
            "#
            .to_string(),
        ),
        (
            "ddl/schema.sql".to_string(),
            r#"
            CREATE TABLE [dbo].[Orders] (
                order_id INT PRIMARY KEY,
                email VARCHAR(128) UNIQUE,
                status VARCHAR(32),
                created_at TIMESTAMP
            );
            "#
            .to_string(),
        ),
    ];

    let catalog = DdlCatalog::from_sql_files(&files);
    assert!(catalog.tables.contains_key("users"));
    assert!(catalog.tables.contains_key("orders"));
    let orders = &catalog.tables["orders"];
    assert!(
        !orders.is_column_indexed("status"),
        "Dropped index must be removed"
    );
    assert!(
        orders.is_column_indexed("email"),
        "UNIQUE column must be indexed"
    );

    let analyzer = AnalyzerEngine::new().with_ddl_catalog(catalog);

    // 1. Passing queries: WHERE id = ?, WHERE a = ?, CTE WITH active AS (...), temp tables
    let passing_sql = r#"
        SELECT id, a FROM users WHERE id = 1;
        SELECT id, a FROM users WHERE a = 'foo';
        SELECT id, a FROM users WHERE a = 'foo' AND b = 'bar';
        WITH active AS (
            SELECT id, a FROM users WHERE a = 'ok'
        )
        SELECT id FROM active WHERE unindexed_cte_col = 42;
        SELECT id FROM #tmp WHERE anything = 1;
        SELECT id FROM _active_paths WHERE anything = 2;
    "#;
    let pass_findings = analyzer.analyze_sql_source("queries/ok.sql", passing_sql);
    assert!(
        pass_findings.is_empty(),
        "Expected passing queries to emit 0 findings, got: {pass_findings:?}"
    );

    // 2. Failing SQL-01: WHERE b = ? (b is second column of INDEX(a, b), not leading)
    let sql01_findings =
        analyzer.analyze_sql_source("queries/bad_idx.sql", "SELECT id FROM users WHERE b = 'x';");
    assert_eq!(sql01_findings.len(), 1);
    assert_eq!(sql01_findings[0].rule_id, "SQL-01");
    assert_eq!(sql01_findings[0].table_name.as_deref(), Some("users"));

    // 3. Failing SQL-04: WHERE LOWER(a) = ? (function wrapper on indexed column a)
    let sql04_findings = analyzer.analyze_sql_source(
        "queries/bad_sarg.sql",
        "SELECT id FROM users WHERE LOWER(a) = 'x';",
    );
    assert_eq!(sql04_findings.len(), 1);
    assert_eq!(sql04_findings[0].rule_id, "SQL-04");
    assert_eq!(sql04_findings[0].table_name.as_deref(), Some("users"));

    // 4. Failing SQL-04 with CAST on indexed column
    let cast_findings = analyzer.analyze_sql_source(
        "queries/bad_cast.sql",
        "SELECT order_id FROM orders WHERE CAST(email AS TEXT) = 'a@b.com';",
    );
    assert_eq!(cast_findings.len(), 1);
    assert_eq!(cast_findings[0].rule_id, "SQL-04");
}

#[test]
fn test_sql02_antipatterns() {
    let analyzer = SqlAnalyzer::new();

    // 1. SELECT * (while COUNT(*) passes)
    let f_star = analyzer.analyze_sql_file("q1.sql", "SELECT * FROM users;");
    assert!(f_star.iter().any(|f| f.rule_id == "SQL-02"));

    let f_count = analyzer.analyze_sql_file("q1b.sql", "SELECT COUNT(*) FROM users;");
    assert!(f_count.is_empty(), "COUNT(*) must not trigger SELECT *");

    // 2. 50+ IN list (50 items fails, 49 passes)
    let items_50: Vec<String> = (1..=50).map(|i| i.to_string()).collect();
    let sql_in_50 = format!(
        "SELECT id FROM users WHERE id IN ({});",
        items_50.join(", ")
    );
    let f_in_50 = analyzer.analyze_sql_file("q2.sql", &sql_in_50);
    assert!(f_in_50
        .iter()
        .any(|f| f.rule_id == "SQL-02" && f.message.contains("50")));

    let items_49: Vec<String> = (1..=49).map(|i| i.to_string()).collect();
    let sql_in_49 = format!(
        "SELECT id FROM users WHERE id IN ({});",
        items_49.join(", ")
    );
    let f_in_49 = analyzer.analyze_sql_file("q2b.sql", &sql_in_49);
    assert!(f_in_49.is_empty());

    // 3. Nested subquery depth >= 3 (depth 2 passes, depth 3 fails)
    let depth_3 = "SELECT id FROM t1 WHERE id IN (SELECT a FROM t2 WHERE a IN (SELECT b FROM t3));";
    let f_depth3 = analyzer.analyze_sql_file("q3.sql", depth_3);
    assert!(f_depth3
        .iter()
        .any(|f| f.rule_id == "SQL-02" && f.message.contains("depth")));

    let depth_2 = "SELECT id FROM t1 WHERE id IN (SELECT a FROM t2);";
    let f_depth2 = analyzer.analyze_sql_file("q3b.sql", depth_2);
    assert!(f_depth2.is_empty());

    // 4. Un-WHEREd DELETE (Error) and un-WHEREd UPDATE (Error)
    let f_del = analyzer.analyze_sql_file("q4.sql", "DELETE FROM users;");
    assert_eq!(f_del.len(), 1);
    assert_eq!(f_del[0].rule_id, "SQL-02");
    assert_eq!(f_del[0].severity, SqlSeverity::Error);

    let f_upd = analyzer.analyze_sql_file("q5.sql", "UPDATE users SET active = 0;");
    assert_eq!(f_upd.len(), 1);
    assert_eq!(f_upd[0].rule_id, "SQL-02");
    assert_eq!(f_upd[0].severity, SqlSeverity::Error);

    let f_del_where = analyzer.analyze_sql_file("q6.sql", "DELETE FROM users WHERE id = 1;");
    assert!(f_del_where.is_empty());
}

#[test]
fn test_sql03_one_hop_graph_aware_n_plus_1_in_loop() {
    // Build a SoaCsrGraph:
    //   sym 1: process_users
    //   sym 2: load_profile  --(Calls)--> sym 3: db_fetch_profile --(SQL_TOUCHES)--> sym 4: table::profiles
    let sym_process = SymbolId::new(1);
    let sym_load = SymbolId::new(2);
    let sym_db = SymbolId::new(3);
    let sym_table = SymbolId::new(4);

    let calls_meta = PackedEdgeMeta::new(10, RelationshipKind::Calls, Confidence::Confirmed);
    let sql_touches_raw = 20u32 | ((SQL_TOUCHES_KIND_BITS as u32) << 24);
    let sql_touches_meta = PackedEdgeMeta::from_raw(sql_touches_raw);

    let csr = SoaCsrGraph::from_base(
        &[sym_process, sym_load, sym_db, sym_table],
        &[
            (0, 1, calls_meta),
            (1, 2, calls_meta),
            (2, 3, sql_touches_meta),
        ],
    );

    let mut names = HashMap::new();
    names.insert(sym_process, "process_users".to_string());
    names.insert(sym_load, "load_profile".to_string());
    names.insert(sym_db, "db_fetch_profile".to_string());
    names.insert(sym_table, "table::profiles".to_string());

    let call_graph = SqlCallGraph::new().with_soa_graph(&csr, names);
    let engine = AnalyzerEngine::new();

    let py_code = r#"
def process_users(user_ids):
    results = []
    for uid in user_ids:
        results.append(load_profile(uid))
    return results
"#;

    let findings = engine.analyze_sql_in_code("app/service.py", py_code, Some(&call_graph));
    assert!(
        findings
            .iter()
            .any(|f| f.rule_id == "SQL-03" && f.message.contains("load_profile")),
        "Expected SQL-03 1-hop N+1 finding for load_profile(uid), got: {findings:?}"
    );
}

#[test]
fn test_repository_end_to_end_sql_analysis() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();

    fs::create_dir_all(root.join("migrations")).unwrap();
    fs::write(
        root.join("migrations/9_init.sql"),
        "CREATE TABLE accounts (id BIGINT PRIMARY KEY, email TEXT);",
    )
    .unwrap();
    fs::write(
        root.join("migrations/10_idx.sql"),
        "CREATE INDEX idx_accounts_email ON accounts (email);",
    )
    .unwrap();
    fs::write(
        root.join("query.sql"),
        "SELECT id FROM accounts WHERE LOWER(email) = 'a@b.com';",
    )
    .unwrap();

    let engine = AnalyzerEngine::new();
    let report = engine.analyze_repository(root).expect("analyze repo");
    assert!(
        report.suggestions.iter().any(|s| s.rule_id == "SQL-04"),
        "Expected SQL-04 in repository analysis report, got: {:?}",
        report.suggestions
    );
}
