//! Test linkage engine: discovers test symbols, maps call chains, and formats execution commands.

use std::collections::HashSet;
use std::path::Path;
use crate::types::{AffectedTest, TestFramework};

/// Identifies whether a given symbol is a test function or test class.
pub fn is_test_symbol(
    name: &str,
    file_path: &str,
    signature: Option<&str>,
    docstring: Option<&str>,
) -> bool {
    let lower_name = name.to_lowercase();
    let norm_path = file_path.replace('\\', "/").to_lowercase();

    // 1. Symbol name conventions
    if lower_name.starts_with("test_")
        || lower_name.ends_with("_test")
        || name.starts_with("Test")
        || lower_name == "test"
    {
        return true;
    }

    // 2. File path conventions
    if norm_path.contains("/tests/")
        || norm_path.starts_with("tests/")
        || norm_path.ends_with("_test.rs")
        || norm_path.ends_with("_test.py")
        || norm_path.contains("/test_")
    {
        // Inside test directories, functions starting with check_ or verify_ are also likely test helpers
        if lower_name.starts_with("check_") || lower_name.starts_with("verify_") {
            return true;
        }
    }

    // 3. Signature annotations / decorators
    if let Some(sig) = signature {
        if sig.contains("#[test]")
            || sig.contains("#[tokio::test]")
            || sig.contains("#[actix_rt::test]")
            || sig.contains("@pytest")
            || sig.contains("unittest.TestCase")
        {
            return true;
        }
    }

    // 4. Docstring assertions
    if let Some(doc) = docstring {
        if doc.contains("```rust") && doc.contains("assert") {
            // Doctests can also be considered
            return true;
        }
    }

    false
}

/// Detects the target testing framework from file characteristics.
pub fn detect_framework(file_path: &str) -> TestFramework {
    let path = Path::new(file_path);
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("rs") => TestFramework::CargoTest,
        Some("py") | Some("pyi") => TestFramework::PyTest,
        _ => TestFramework::Custom("test-runner".to_string()),
    }
}

/// Formats a single runnable CLI test execution command for an individual test.
pub fn format_run_command(framework: &TestFramework, file_path: &str, test_name: &str) -> String {
    let norm_path = file_path.replace('\\', "/");
    match framework {
        TestFramework::CargoTest => {
            if norm_path.contains("tests/") {
                let file_name = Path::new(&norm_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                format!("cargo test --test {} {}", file_name, test_name)
            } else {
                format!("cargo test {}", test_name)
            }
        }
        TestFramework::PyTest => {
            format!("pytest {}::{}", norm_path, test_name)
        }
        TestFramework::Custom(cmd) => {
            format!("{} {}", cmd, test_name)
        }
    }
}

/// Formats a single unified batch CLI command to execute all affected tests.
pub fn format_batch_command(tests: &[AffectedTest]) -> Option<String> {
    if tests.is_empty() {
        return None;
    }

    let mut cargo_tests: Vec<String> = Vec::new();
    let mut pytest_targets: Vec<String> = Vec::new();
    let mut custom_cmds: Vec<String> = Vec::new();

    let mut seen_cargo = HashSet::new();
    let mut seen_pytest = HashSet::new();

    for t in tests {
        match &t.framework {
            TestFramework::CargoTest => {
                if seen_cargo.insert(&t.test_name) {
                    cargo_tests.push(t.test_name.clone());
                }
            }
            TestFramework::PyTest => {
                let norm = t.file_path.replace('\\', "/");
                let target = format!("{}::{}", norm, t.test_name);
                if seen_pytest.insert(target.clone()) {
                    pytest_targets.push(target);
                }
            }
            TestFramework::Custom(_) => {
                custom_cmds.push(t.run_command.clone());
            }
        }
    }

    let mut parts = Vec::new();
    if !cargo_tests.is_empty() {
        parts.push(format!("cargo test {}", cargo_tests.join(" ")));
    }
    if !pytest_targets.is_empty() {
        parts.push(format!("pytest {}", pytest_targets.join(" ")));
    }
    for c in custom_cmds {
        parts.push(c);
    }

    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" && "))
    }
}

