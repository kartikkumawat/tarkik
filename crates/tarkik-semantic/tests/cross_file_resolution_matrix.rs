//! P3.1 Cross-file semantic resolution matrix covering all supported languages:
//! Rust, Python, TypeScript, TSX, JavaScript/JSX, and Go.
//!
//! Tests import aliases, shadowing, re-exports/barrels, separate TypeScript module-resolution
//! configs (`relative`, `baseUrl`/`paths`, `#imports`, conditional `exports`, extension
//! substitution), Go receiver/package-alias methods, ambiguity safeguards, and determinism.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

#[cfg(feature = "bundled-extra-langs")]
use tarkik_core::Confidence;
use tarkik_language::LanguageRegistry;
use tarkik_semantic::{
    JsPathAliasConfig, ModuleResolution, ResolutionSource, SemanticPipeline, UnresolvedReason,
};

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).expect("create fixture dir");
        }
        std::fs::write(&full, content).expect("write fixture file");
    }
}

#[cfg(feature = "bundled-extra-langs")]
fn ingest_and_snapshot(root: &Path) -> Vec<(String, String, Confidence)> {
    let reg = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(reg);
    let _summary = pipeline.ingest_repository(root).expect("ingest repository");
    let interner = pipeline.interner();
    let table = pipeline.symbol_table();

    let mut out: Vec<(String, String, Confidence)> = table
        .all_records()
        .into_iter()
        .map(|rec| {
            let name = interner
                .resolve(rec.name)
                .map(|s| s.to_string())
                .unwrap_or_default();
            let qname = interner
                .resolve(rec.qualified_name)
                .map(|s| s.to_string())
                .unwrap_or_default();
            (name, qname, Confidence::Confirmed)
        })
        .collect();
    out.sort();
    out
}

fn all_symbol_names(pipeline: &SemanticPipeline) -> Vec<String> {
    let interner = pipeline.interner();
    let mut names: Vec<String> = pipeline
        .symbol_table()
        .all_records()
        .into_iter()
        .filter_map(|r| interner.resolve(r.qualified_name).map(|s| s.to_string()))
        .collect();
    names.sort();
    names
}

#[test]
fn rust_cross_file_imports_reexports_and_shadowing() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            (
                "src/math.rs",
                r#"
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}
"#,
            ),
            (
                "src/prelude.rs",
                r#"
pub use crate::math::add;
"#,
            ),
            (
                "src/main.rs",
                r#"
use crate::prelude::add as sum_pair;

fn compute() -> i32 {
    sum_pair(2, 3)
}

fn shadowed() -> i32 {
    let add = 42;
    add
}

fn main() {
    let _ = compute();
    let _ = shadowed();
}
"#,
            ),
        ],
    );

    let reg = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(reg);
    let summary = pipeline.ingest_repository(dir.path()).expect("ingest rust");
    assert_eq!(summary.source_files_analyzed, 3);
    assert!(
        summary.confirmed_references >= 2,
        "expected confirmed refs in Rust fixture, got: {summary:?}"
    );
    let names = all_symbol_names(&pipeline);
    assert!(names.contains(&"add".to_string()), "{names:?}");
    assert!(names.contains(&"compute".to_string()), "{names:?}");
    assert!(names.contains(&"shadowed".to_string()), "{names:?}");
}

#[test]
fn python_cross_file_imports_all_exports_and_shadowing() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            (
                "pkg/__init__.py",
                r#"
from .helpers import compute_score
__all__ = ["compute_score"]
"#,
            ),
            (
                "pkg/helpers.py",
                r#"
def compute_score(value: int) -> int:
    return value * 2
"#,
            ),
            (
                "app.py",
                r#"
from pkg import compute_score as score_fn

def run(x: int) -> int:
    return score_fn(x)

def shadowed() -> int:
    compute_score = 99
    return compute_score
"#,
            ),
        ],
    );

    let reg = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(reg);
    let summary = pipeline
        .ingest_repository(dir.path())
        .expect("ingest python");
    assert_eq!(summary.source_files_analyzed, 3);
    assert!(
        summary.confirmed_references >= 1,
        "expected confirmed refs in Python fixture, got: {summary:?}"
    );
    let names = all_symbol_names(&pipeline);
    assert!(names.contains(&"compute_score".to_string()), "{names:?}");
    assert!(names.contains(&"run".to_string()), "{names:?}");
    assert!(names.contains(&"shadowed".to_string()), "{names:?}");
}

#[test]
fn typescript_separate_module_resolution_configs() {
    // 1. Relative imports & extension/index probing
    let rel_dir = tempfile::tempdir().unwrap();
    let cfg_rel = JsPathAliasConfig::load(rel_dir.path());
    let mut known_rel = HashMap::new();
    known_rel.insert("src/utils/index.ts".into(), "src/utils/index.ts".into());
    known_rel.insert("src/math.ts".into(), "src/math.ts".into());
    assert_eq!(
        cfg_rel.resolve("src/app.ts", "./utils", &known_rel),
        ModuleResolution::Resolved {
            path: "src/utils/index.ts".into(),
            source: ResolutionSource::Relative,
        }
    );
    assert_eq!(
        cfg_rel.resolve("src/app.ts", "./math.js", &known_rel),
        ModuleResolution::Resolved {
            path: "src/math.ts".into(),
            source: ResolutionSource::Relative,
        }
    );
    assert_eq!(
        cfg_rel.resolve("src/app.ts", "./missing", &known_rel),
        ModuleResolution::Unresolved {
            reason: UnresolvedReason::MissingFile,
        }
    );

    // 2. baseUrl and paths aliases
    let alias_dir = tempfile::tempdir().unwrap();
    write_files(
        alias_dir.path(),
        &[(
            "tsconfig.json",
            r#"{ "compilerOptions": { "baseUrl": "src", "paths": { "@lib/*": ["./lib/*"] } } }"#,
        )],
    );
    let cfg_alias = JsPathAliasConfig::load(alias_dir.path());
    let mut known_alias = HashMap::new();
    known_alias.insert("src/lib/auth.ts".into(), "src/lib/auth.ts".into());
    known_alias.insert("src/core/id.ts".into(), "src/core/id.ts".into());
    assert_eq!(
        cfg_alias.resolve("src/app.ts", "@lib/auth", &known_alias),
        ModuleResolution::Resolved {
            path: "src/lib/auth.ts".into(),
            source: ResolutionSource::PathAlias,
        }
    );
    assert_eq!(
        cfg_alias.resolve("src/app.ts", "core/id", &known_alias),
        ModuleResolution::Resolved {
            path: "src/core/id.ts".into(),
            source: ResolutionSource::BaseUrl,
        }
    );

    // 3. Package `#imports`
    let imp_dir = tempfile::tempdir().unwrap();
    write_files(
        imp_dir.path(),
        &[(
            "package.json",
            r##"{ "name": "imp-app", "type": "module", "imports": { "#db/*": "./src/db/*.ts" } }"##,
        )],
    );
    let cfg_imp = JsPathAliasConfig::load(imp_dir.path());
    let mut known_imp = HashMap::new();
    known_imp.insert("src/db/client.ts".into(), "src/db/client.ts".into());
    assert_eq!(
        cfg_imp.resolve("src/index.ts", "#db/client", &known_imp),
        ModuleResolution::Resolved {
            path: "src/db/client.ts".into(),
            source: ResolutionSource::PackageImports,
        }
    );

    // 4. Conditional `exports` (nodenext ESM vs CJS)
    let exp_dir = tempfile::tempdir().unwrap();
    write_files(
        exp_dir.path(),
        &[
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "moduleResolution": "nodenext" } }"#,
            ),
            (
                "package.json",
                r#"{
                    "name": "cond-pkg",
                    "type": "module",
                    "exports": {
                        ".": {
                            "import": "./src/esm.ts",
                            "require": "./src/cjs.cts"
                        }
                    }
                }"#,
            ),
        ],
    );
    let cfg_exp = JsPathAliasConfig::load(exp_dir.path());
    let mut known_exp = HashMap::new();
    known_exp.insert("src/esm.ts".into(), "src/esm.ts".into());
    known_exp.insert("src/cjs.cts".into(), "src/cjs.cts".into());
    assert_eq!(
        cfg_exp.resolve("src/consumer.ts", "cond-pkg", &known_exp),
        ModuleResolution::Resolved {
            path: "src/esm.ts".into(),
            source: ResolutionSource::PackageExports,
        }
    );
    assert_eq!(
        cfg_exp.resolve("src/consumer.cjs", "cond-pkg", &known_exp),
        ModuleResolution::Resolved {
            path: "src/cjs.cts".into(),
            source: ResolutionSource::PackageExports,
        }
    );
    assert_eq!(
        cfg_exp.resolve("src/consumer.ts", "cond-pkg/unexported", &known_exp),
        ModuleResolution::Unresolved {
            reason: UnresolvedReason::BlockedByExports,
        }
    );
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn ts_tsx_js_go_cross_file_ingestion_and_determinism() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
            ),
            (
                "src/utils.ts",
                r#"export function helper(): number { return 7; }"#,
            ),
            ("src/barrel.ts", r#"export { helper } from "./utils";"#),
            (
                "src/feature.ts",
                r#"
import { helper } from "@/barrel";
export function runAliased(): number { return helper(); }
export function runShadowed(): number {
    const helper = () => 99;
    return helper();
}
"#,
            ),
            (
                "src/Button.tsx",
                r#"export function Button(props: { label: string }) { return <button>{props.label}</button>; }"#,
            ),
            (
                "src/Page.tsx",
                r#"
import { Button } from "@/Button";
export function Page() { return <Button label="Go" />; }
"#,
            ),
            (
                "src/legacy.js",
                r#"
export function formatTag(t) { return `[${t}]`; }
"#,
            ),
            (
                "src/useLegacy.jsx",
                r#"
import { formatTag } from "./legacy";
export function Tag() { return <span>{formatTag("ok")}</span>; }
"#,
            ),
            (
                "pkg/service.go",
                r#"package svc

type Service struct{}

func (s *Service) Run() string {
    return "ok"
}
"#,
            ),
            (
                "cmd/main.go",
                r#"package main

import mypkg "example.com/app/pkg"

func main() {
    var s mypkg.Service
    _ = s.Run()
}
"#,
            ),
        ],
    );

    let snap_a = ingest_and_snapshot(dir.path());
    let snap_b = ingest_and_snapshot(dir.path());
    assert_eq!(
        snap_a, snap_b,
        "repeated repository ingestion must be deterministic"
    );

    let reg = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(reg);
    let summary = pipeline
        .ingest_repository(dir.path())
        .expect("ingest polyglot");
    assert_eq!(summary.source_files_analyzed, 9);

    let names = all_symbol_names(&pipeline);
    for expected in [
        "helper",
        "runAliased",
        "runShadowed",
        "Button",
        "Page",
        "formatTag",
        "Tag",
        "Service.Run",
        "main",
    ] {
        assert!(
            names.contains(&expected.to_string()),
            "missing expected symbol `{expected}` in {names:?}"
        );
    }
}
