use std::collections::HashMap;
use std::fs;

use proptest::prelude::*;
use tarkik_analyzer::check_schema_migration_drift;
use tempfile::tempdir;

fn prop_config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(128);
    let max_shrink_iters = std::env::var("PROPTEST_MAX_SHRINK_ITERS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(256);
    ProptestConfig {
        cases,
        max_shrink_iters,
        ..ProptestConfig::default()
    }
}

fn sql_or_arbitrary_utf8() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        prop::string::string_regex(
            "(ALTER TABLE [a-z_]{1,12} (DROP|RENAME) COLUMN [a-z_]{1,12}( TO [a-z_]{1,12})?;?\n?|CREATE TABLE [a-z_]{1,12} \\(([a-z_]{1,12} INT,? ?){0,4}\\);?\n?|op\\.(drop|alter)_column\\('[a-z_]{1,10}', '[a-z_]{1,10}'\\)\n?|migrations\\.RemoveField\\('[a-z_]{1,10}', '[a-z_]{1,10}'\\)\n?|.{0,40}){1,6}"
        )
        .expect("valid regex"),
    ]
}

proptest! {
    #![proptest_config(prop_config())]

    #[test]
    fn prop_check_schema_migration_drift_no_panic_and_deterministic(
        before_sql in sql_or_arbitrary_utf8(),
        after_sql in sql_or_arbitrary_utf8(),
        after_py in sql_or_arbitrary_utf8(),
        live_rs in sql_or_arbitrary_utf8(),
    ) {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("migrations")).expect("mkdir migrations");
        fs::create_dir_all(root.join("src")).expect("mkdir src");

        let mig_sql = "migrations/0002_update.sql".to_string();
        let mig_py = "migrations/0003_orm.py".to_string();
        fs::write(root.join(&mig_sql), after_sql.as_bytes()).expect("write sql");
        fs::write(root.join(&mig_py), after_py.as_bytes()).expect("write py");
        fs::write(root.join("src/repo.rs"), live_rs.as_bytes()).expect("write live");

        let modified = vec![mig_sql.clone(), mig_py];
        let mut before_contents = HashMap::new();
        before_contents.insert(mig_sql, before_sql);

        let first = check_schema_migration_drift(root, &modified, &before_contents);
        let second = check_schema_migration_drift(root, &modified, &before_contents);

        prop_assert_eq!(first, second, "check_schema_migration_drift must be deterministic");
    }
}
