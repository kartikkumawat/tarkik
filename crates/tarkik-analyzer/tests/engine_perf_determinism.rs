use std::fs;

use tarkik_analyzer::{AnalysisReport, StaticAnalyzer};
use tempfile::TempDir;

fn normalize_suggestions(report: &AnalysisReport) -> Vec<(String, String, usize, usize, String)> {
    report
        .suggestions
        .iter()
        .map(|s| {
            (
                s.rule_id.clone(),
                s.file_path.clone(),
                s.start_line,
                s.start_col,
                s.message.clone(),
            )
        })
        .collect()
}

#[test]
fn test_sql_and_optimization_rules_do_not_duplicate_sql_findings() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();

    fs::create_dir_all(root.join("migrations")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();

    fs::write(
        root.join("migrations/01_init.sql"),
        "CREATE TABLE accounts (id BIGINT PRIMARY KEY, email TEXT);\nCREATE INDEX idx_accounts_email ON accounts (email);\n",
    )
    .unwrap();

    fs::write(
        root.join("src/repo.rs"),
        r#"
pub fn fetch_all(input: &String) -> String {
    let q = "SELECT * FROM accounts WHERE LOWER(email) = 'a@b.com';";
    let _ = q;
    input.clone()
}
"#,
    )
    .unwrap();

    let analyzer = StaticAnalyzer::new();
    let report = analyzer.analyze_repository(root).expect("analyze repo");

    // Optimization finding is preserved.
    let opt_count = report
        .suggestions
        .iter()
        .filter(|s| s.rule_id == "OPT002-EXCESSIVE-CLONING" && s.file_path == "src/repo.rs")
        .count();
    assert_eq!(
        opt_count, 1,
        "Expected exactly 1 OPT002-EXCESSIVE-CLONING finding, got: {:?}",
        report.suggestions
    );

    // SQL-02 (SELECT *) must be emitted once for src/repo.rs, NOT duplicated by repo_sql_analyzer.
    let sql02_count = report
        .suggestions
        .iter()
        .filter(|s| s.rule_id == "SQL-02" && s.file_path == "src/repo.rs")
        .count();
    assert_eq!(
        sql02_count, 1,
        "Expected exactly 1 SQL-02 finding in src/repo.rs, got: {:?}",
        report.suggestions
    );

    // SQL-04 (LOWER(email) on indexed column) must be emitted once for src/repo.rs.
    let sql04_count = report
        .suggestions
        .iter()
        .filter(|s| s.rule_id == "SQL-04" && s.file_path == "src/repo.rs")
        .count();
    assert_eq!(
        sql04_count, 1,
        "Expected exactly 1 SQL-04 finding in src/repo.rs, got: {:?}",
        report.suggestions
    );
}

#[test]
fn test_parallel_repository_analysis_is_deterministic() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();

    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("migrations")).unwrap();

    fs::write(
        root.join("migrations/schema.sql"),
        "CREATE TABLE users (id BIGINT PRIMARY KEY, name TEXT);\n",
    )
    .unwrap();

    for i in 0..12 {
        fs::write(
            root.join(format!("src/mod_{i:02}.rs")),
            format!(
                r#"
pub fn work_{i}(s: &String, items: &[i32]) -> String {{
    for idx in 0..items.len() {{
        let mut buf = Vec::new();
        buf.push(items[idx]);
    }}
    let _q = "SELECT * FROM users;";
    s.clone()
}}
"#
            ),
        )
        .unwrap();
    }

    for i in 0..6 {
        fs::write(
            root.join(format!("src/job_{i:02}.py")),
            r#"
def run(items):
    for i in range(len(items)):
        buf = list()
        buf.append(items[i])
"#,
        )
        .unwrap();
    }

    let analyzer = StaticAnalyzer::new();
    let baseline = analyzer.analyze_repository(root).expect("baseline run");
    let baseline_norm = normalize_suggestions(&baseline);
    assert!(
        !baseline_norm.is_empty(),
        "Expected non-empty suggestions for determinism check"
    );

    for run in 0..5 {
        let current = analyzer.analyze_repository(root).expect("repeat run");
        assert_eq!(
            current.files_analyzed, baseline.files_analyzed,
            "files_analyzed mismatch on run {run}"
        );
        assert_eq!(
            current.lines_analyzed, baseline.lines_analyzed,
            "lines_analyzed mismatch on run {run}"
        );
        assert_eq!(
            current.optimization_applicable_files, baseline.optimization_applicable_files,
            "optimization_applicable_files mismatch on run {run}"
        );
        assert_eq!(
            current.category_counts, baseline.category_counts,
            "category_counts mismatch on run {run}"
        );
        assert_eq!(
            normalize_suggestions(&current),
            baseline_norm,
            "Suggestions order or contents differed on run {run}"
        );
    }
}

#[test]
fn test_unsupported_language_go_skips_optimization_rules() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();

    fs::create_dir_all(root.join("pkg")).unwrap();
    fs::write(
        root.join("pkg/main.go"),
        r#"package main

func Process(items []int) int {
	sum := 0
	for i := 0; i < len(items); i++ {
		buf := make([]int, 0)
		buf = append(buf, items[i])
		sum += buf[0]
	}
	return sum
}
"#,
    )
    .unwrap();

    let analyzer = StaticAnalyzer::new();
    let report = analyzer.analyze_repository(root).expect("analyze go repo");

    assert_eq!(report.optimization_applicable_files, 0);
    assert!(
        report.suggestions.is_empty(),
        "Expected 0 optimization findings for Go-only repo, got: {:?}",
        report.suggestions
    );
    assert!(!report.has_applicable_optimization_rules());
}
