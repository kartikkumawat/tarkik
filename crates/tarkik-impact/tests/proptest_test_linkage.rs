use std::path::Path;

use proptest::prelude::*;
use tarkik_core::{Confidence, SymbolId};
use tarkik_impact::{
    format_workspace_batch_command, parse_lcov_to_runtime_coverage, AffectedTest, SymbolLineSpan,
    TestFramework,
};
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

fn lcov_or_arbitrary_utf8() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        prop::string::string_regex(
            "(TN:[a-zA-Z0-9_.-]{0,20}\n|SF:[a-zA-Z0-9_./\\\\-]{1,30}\n|DA:[0-9]{1,4},[0-9]{1,3}\n|end_of_record\n|.{0,30}\n){1,10}"
        )
        .expect("valid regex"),
    ]
}

fn framework_strategy() -> impl Strategy<Value = TestFramework> {
    prop_oneof![
        Just(TestFramework::CargoTest),
        Just(TestFramework::PyTest),
        Just(TestFramework::Vitest),
        any::<String>().prop_map(TestFramework::Custom),
    ]
}

fn affected_test_strategy() -> impl Strategy<Value = AffectedTest> {
    (
        any::<u64>(),
        any::<String>(),
        any::<String>(),
        framework_strategy(),
        any::<String>(),
        1usize..=5,
    )
        .prop_map(
            |(id, test_name, file_path, framework, run_command, hop_distance)| AffectedTest {
                symbol_id: SymbolId::new(id),
                test_name,
                file_path,
                framework,
                confidence: Confidence::Confirmed,
                hop_distance,
                run_command,
            },
        )
}

proptest! {
    #![proptest_config(prop_config())]

    #[test]
    fn prop_parse_lcov_to_runtime_coverage_no_panic_and_deterministic(
        lcov_text in lcov_or_arbitrary_utf8(),
        explicit_test in prop::option::of(any::<String>()),
        rel_path in "[a-z_/]{1,20}\\.(rs|py)",
        sym_name in "[a-z_]{1,15}",
        start_line in 1u32..50,
        span_len in 0u32..40,
    ) {
        let dir = tempdir().expect("tempdir");
        let spans = vec![SymbolLineSpan {
            rel_path,
            symbol_name: sym_name,
            start_line,
            end_line: start_line.saturating_add(span_len),
        }];

        let r1 = parse_lcov_to_runtime_coverage(
            &lcov_text,
            dir.path(),
            &spans,
            explicit_test.as_deref(),
        );
        let r2 = parse_lcov_to_runtime_coverage(
            &lcov_text,
            dir.path(),
            &spans,
            explicit_test.as_deref(),
        );

        match (r1, r2) {
            (Ok(s1), Ok(s2)) => prop_assert_eq!(s1, s2),
            (Err(e1), Err(e2)) => prop_assert_eq!(e1.to_string(), e2.to_string()),
            _ => prop_assert!(false, "parse_lcov_to_runtime_coverage must be deterministic"),
        }
    }

    #[test]
    fn prop_format_workspace_batch_command_no_panic_and_deterministic(
        tests in prop::collection::vec(affected_test_strategy(), 0..=40),
        use_root in any::<bool>(),
    ) {
        let root_opt = if use_root { Some(Path::new(".")) } else { None };
        let c1 = format_workspace_batch_command(root_opt, &tests);
        let c2 = format_workspace_batch_command(root_opt, &tests);
        prop_assert_eq!(c1, c2, "format_workspace_batch_command must be deterministic");
    }
}
