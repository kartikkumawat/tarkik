#![no_main]

use std::collections::HashMap;
use std::fs;

use libfuzzer_sys::fuzz_target;
use tarkik_analyzer::check_schema_migration_drift;
use tempfile::tempdir;

fuzz_target!(|data: &[u8]| {
    let split_idx = data.iter().position(|&b| b == 0).unwrap_or(data.len() / 2);
    let before_raw = &data[..split_idx];
    let after_raw = data.get(split_idx + 1..).unwrap_or(data);

    let before_sql = String::from_utf8_lossy(before_raw).into_owned();
    let after_text = String::from_utf8_lossy(after_raw).into_owned();

    let Ok(dir) = tempdir() else {
        return;
    };
    let root = dir.path();
    let _ = fs::create_dir_all(root.join("migrations"));
    let _ = fs::create_dir_all(root.join("src"));

    let sql_rel = "migrations/0001_schema.sql".to_string();
    let py_rel = "migrations/0002_orm.py".to_string();
    let _ = fs::write(root.join(&sql_rel), after_text.as_bytes());
    let _ = fs::write(root.join(&py_rel), after_text.as_bytes());
    let _ = fs::write(
        root.join("src/queries.rs"),
        "pub const Q: &str = \"SELECT id, email FROM users\";\n",
    );

    let mut before_contents = HashMap::new();
    before_contents.insert(sql_rel.clone(), before_sql);

    let modified = vec![sql_rel, py_rel];
    let _ = check_schema_migration_drift(root, &modified, &before_contents);
});
