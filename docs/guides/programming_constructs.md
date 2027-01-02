# Programming Constructs & Code Intelligence Support Matrix

> Generated from [capability/constructs.toml](../../capability/constructs.toml) and [capability/construct_support.toml](../../capability/construct_support.toml) via `tarkik capability constructs`.
> See [verification_policy.md](../development/verification_policy.md) and [construct_testing.md](../development/construct_testing.md) for status definitions and testing rules.

Tracking issue: [#30](https://github.com/kartikkumawat/tarkik/issues/30)

> **Recent P0 Executable Verification Suites (PRs #38–#45):**
> - **OOP & Go Implicit Interfaces (#42):** `tarkik-semantic::oop` (strict value vs. pointer receiver method sets, real 1-based declaration lines, `ProcessedFileReport::oop_relations`, `GraphEdge::source_line` into `SoaCsrGraph`).
> - **Interprocedural & Cross-File DFG (#43):** `crates/tarkik-semantic/tests/conformance_interproc_dfg.rs` (Rust, Python, JS, TS, TSX, Go — cross-file propagation, shadowing guard, mutual recursion termination, sanitizer barriers).
> - **Taint-Backed Security Rules (#44):** `crates/tarkik-analyzer/tests/taint_security_matrix.rs` (`SEC-01`, `SEC-02a`, `SEC-02b`, `SEC-05`, `SEC-06`, `SEC-08` across all 6 executable languages).
> - **Remaining Constructs & Grammar Inventory (#45):** `crates/tarkik-semantic/tests/conformance_p08_constructs.rs` (`ScopeKind::{Package, Namespace, Closure}`, destructuring, Rust ownership/borrowing basics, TS `abstract_method_signature`, per-node grammar mapping inventory across all 8 bundled grammars).
>
> *Note: Matrix cells below reflect the conservative TOML baseline until promoted individually with per-case `manifest.toml` evidence.*

| Construct | Domain | rust | python | javascript | typescript | tsx | go | css | html |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `decl.variables` | declarations | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `decl.constants` | declarations | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `decl.static_class_instance` | declarations | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable | not_applicable |
| `decl.parameters_defaults` | declarations | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | partial (not_tested) | partial (unit_verified) | not_applicable | not_applicable |
| `decl.variadic_optional` | declarations | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `decl.destructuring` | declarations | missing (not_tested) | missing (not_tested) | missing (not_tested) | missing (not_tested) | missing (not_tested) | not_applicable | not_applicable | not_applicable |
| `decl.type_annotations` | declarations | untracked (not_tested) | untracked (not_tested) | not_applicable | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `decl.shadowing` | declarations | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `decl.unused_uninitialized` | declarations | partial (unit_verified) | missing (not_tested) | missing (not_tested) | missing (not_tested) | missing (not_tested) | missing (not_tested) | not_applicable | not_applicable |
| `decl.reassignment` | declarations | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `scope.global_module_package` | scopes | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | partial (unit_verified) | not_applicable | not_applicable |
| `scope.function_block_nested` | scopes | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `scope.class_struct` | scopes | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `scope.namespace` | scopes | untracked (not_tested) | not_applicable | not_applicable | partial (unit_verified) | untracked (not_tested) | not_applicable | not_applicable | not_applicable |
| `scope.visibility_modifiers` | scopes | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `scope.closure_capture` | scopes | missing (not_tested) | missing (not_tested) | missing (not_tested) | missing (not_tested) | missing (not_tested) | missing (not_tested) | not_applicable | not_applicable |
| `loop.for_foreach_range` | loops | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | not_applicable | not_applicable |
| `loop.while_dowhile` | loops | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `loop.break_continue_return` | loops | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `loop.nested` | loops | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `loop.infinite_detection` | loops | missing (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `loop.async_generator` | loops | untracked (not_tested) | untracked (not_tested) | supported (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `loop.carried_dependency` | loops | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `fn.declaration_method` | functions | supported (integration_verified) | supported (integration_verified) | supported (e2e_verified) | supported (e2e_verified) | supported (e2e_verified) | supported (e2e_verified) | not_applicable | not_applicable |
| `fn.arrow_lambda_anonymous` | functions | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `fn.async_generator` | functions | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable | not_applicable |
| `fn.recursion` | functions | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `fn.ctor_dtor_modifiers` | functions | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable | not_applicable |
| `fn.getters_setters_overloads` | functions | not_applicable | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable | not_applicable |
| `fn.callbacks_hof_chaining` | functions | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `fn.purity` | functions | missing (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `oop.type_declarations` | oop | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `oop.instantiation` | oop | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `oop.inheritance` | oop | not_applicable | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | untracked (not_tested) | not_applicable | not_applicable | not_applicable |
| `oop.interface_trait_impl` | oop | supported (unit_verified) | untracked (not_tested) | not_applicable | supported (unit_verified) | untracked (not_tested) | missing (not_tested) | not_applicable | not_applicable |
| `oop.composition_embedding` | oop | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | supported (unit_verified) | not_applicable | not_applicable |
| `oop.decorators_annotations` | oop | untracked (not_tested) | untracked (not_tested) | not_applicable | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable | not_applicable |
| `cf.if_else_nested` | control_flow | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `cf.switch_match_pattern` | control_flow | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | supported (unit_verified) | not_applicable | not_applicable |
| `cf.ternary_null_shortcircuit` | control_flow | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `cf.guard_early_return` | control_flow | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `cf.goto_fallthrough` | control_flow | not_applicable | not_applicable | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | supported (unit_verified) | not_applicable | not_applicable |
| `cf.select_concurrency` | control_flow | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | supported (unit_verified) | not_applicable | not_applicable |
| `err.try_catch_finally` | errors | not_applicable | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | supported (unit_verified) | not_applicable | not_applicable | not_applicable |
| `err.throw_raise` | errors | not_applicable | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable | not_applicable |
| `err.result_option_propagation` | errors | supported (unit_verified) | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable |
| `err.error_return_values` | errors | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | untracked (not_tested) | not_applicable | not_applicable |
| `err.panic_recover_defer` | errors | untracked (not_tested) | not_applicable | not_applicable | not_applicable | not_applicable | supported (unit_verified) | not_applicable | not_applicable |
| `err.swallowed_unhandled` | errors | not_applicable | missing (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `sec.sql_injection` | security | partial (unit_verified) | partial (unit_verified) | partial (unit_verified) | partial (unit_verified) | partial (unit_verified) | partial (unit_verified) | not_applicable | not_applicable |
| `sec.command_injection` | security | partial (not_tested) | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `sec.path_traversal` | security | partial (not_tested) | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `sec.hardcoded_secrets` | security | partial (not_tested) | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `sec.missing_auth_guard` | security | partial (not_tested) | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `sec.xss_unsafe_html` | security | not_applicable | untracked (not_tested) | partial (unit_verified) | untracked (not_tested) | partial (unit_verified) | untracked (not_tested) | not_applicable | untracked (not_tested) |
| `sec.ssrf` | security | untracked (not_tested) | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `sec.weak_crypto_rng` | security | untracked (not_tested) | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `sec.unsafe_deserialization` | security | untracked (not_tested) | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `sec.csrf_cors` | security | untracked (not_tested) | untracked (not_tested) | partial (unit_verified) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `adv.modules_imports_exports` | advanced | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) |
| `adv.concurrency_async` | advanced | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `adv.database_orm_sql` | advanced | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `adv.http_routes_middleware` | advanced | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `adv.jsx_components` | advanced | not_applicable | not_applicable | untracked (not_tested) | not_applicable | supported (unit_verified) | not_applicable | not_applicable | not_applicable |
| `adv.generics_constraints` | advanced | untracked (not_tested) | untracked (not_tested) | not_applicable | untracked (not_tested) | untracked (not_tested) | untracked (not_tested) | not_applicable | not_applicable |
| `adv.ownership_borrowing` | advanced | missing (not_tested) | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable |
| `adv.css_keyframes_selectors` | advanced | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | supported (integration_verified) | not_applicable |
| `adv.html_elements_resources` | advanced | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | not_applicable | supported (unit_verified) |
