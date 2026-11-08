# CodeGraph Engine: Phase 2 Parsing & Large-Codebase Stress Testing Report

**Document Version:** 2.0  
**Phase:** Phase 2 (Tree-sitter Parser Engine, Language Grammars, Unified Ingestion Pipeline, & Real-World Sandboxes)  
**Date:** 2026-11-08  
**Test Suites:**
- Unit Tests: `crates/codegraph-language/src/lib.rs` (6 tests)
- Parser Tests: `crates/codegraph-parser/src/lib.rs` (6 tests)
- Integration Pipeline: `crates/codegraph-parser/tests/pipeline_parse.rs` (3 tests)
- 25,000+ Lines Monolith Stress Test: `crates/codegraph-parser/tests/stress_large_file.rs` (2 tests)
- Polyglot Sandbox & Error Recovery: `crates/codegraph-parser/tests/real_world_sandbox.rs` (2 tests)  
**Status:** **PASSED** (19/19 Phase 2 Tests Passing, 0 Failures, 0 Compiler Warnings)

---

## 1. Executive Summary

Phase 2 establishes the syntactic parsing, language dispatch, and declaration extraction foundations for CodeGraph Engine. To validate production robustness on complex real-world codebases, the system was benchmarked against:
1. **Unified Phase 1 + Phase 2 Ingestion Pipeline** running live across the multi-crate workspace.
2. **25,000+ Lines Monolithic Rust File Stress Test** (3,044 symbols, 761 structs, 2,283 functions/methods).
3. **25,000+ Lines Monolithic Python File Stress Test** (4,780 symbols, 1,195 classes, 3,585 functions/methods).
4. **Real-World Polyglot Sandbox Repository** with FastAPI-style routes, Pydantic DTOs, async handlers, Rust traits, generics, enums, macros, and relative imports.
5. **Adversarial Error Tolerance & Recovery** on syntactically malformed source files.

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                      PHASE 2 PARSING & STRESS SUMMARY                       │
├─────────────────────────────────────────────────────────────────────────────┤
│ Monolithic Test Files:     50,218 total lines across 2 massive modules      │
│ Total Extracted Symbols:   7,824 authoritative declarations (Confirmed)     │
│ Rust Ingestion Speed:      67,694.65 lines/sec (371.05 ms parse + extract)  │
│ Python Ingestion Speed:    52,771.41 lines/sec (475.64 ms parse + extract)  │
│ Pipeline Throughput:       110,422.76 lines/sec (Live workspace benchmark)  │
│ Sandbox Ingestion TTFF:    18.77 ms (10 scanned, 8 parsed in sandbox)       │
│ Memory Safety Invariant:   Zero native call-stack recursion (Heap stack)    │
│ Traversal Recursion Guard: Configurable depth limit (Default: 256)          │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## 2. 25,000+ Line Monolithic File Stress Benchmarks

Monolithic single-file architectures (such as generated protobuf models, large AST compilers, or enterprise service hubs with 25k+ lines) frequently cause stack overflows or severe parser slowdowns in traditional static analysis tools. CodeGraph Engine was benchmarked against synthetic yet fully functional 25,000+ line modules:

### 2.1 Benchmark Results Table

| Language | Total Lines | Payload Size | Extracted Declarations | Full Parse + Extract | Line Throughput | Data Rate | Incremental Re-Parse |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **Rust** | **25,118 lines** | 588.06 KB | 3,044 symbols (761 structs, 2,283 fns) | **371.05 ms** | **67,694 lines/sec** | **1.51 MB/sec** | **177.89 ms** |
| **Python** | **25,100 lines** | 795.43 KB | 4,780 symbols (1,195 classes, 3,585 fns) | **475.64 ms** | **52,771 lines/sec** | **1.59 MB/sec** | N/A (Full re-read) |
| **Combined** | **50,218 lines** | **1.35 MB** | **7,824 symbols** | **846.69 ms** | **59,307 lines/sec** | **1.55 MB/sec** | — |

---

## 3. Real-World Polyglot Sandbox Benchmark

Implemented in [`crates/codegraph-parser/tests/real_world_sandbox.rs`](file:///d:/work/codegraph-engine/crates/codegraph-parser/tests/real_world_sandbox.rs), this benchmark provisions a temporary multi-tier application architecture simulating a production backend:

### 3.1 Sandbox Architecture Setup
- **Rust Backend:**
  - `models/user.rs`: Serde-annotated struct, builder methods, visibility variations (`pub`, `pub(crate)`).
  - `models/auth.rs`: Complex enums with struct/tuple variants, type alias `pub type AuthToken = String;`, trait `Authenticable` with default methods.
  - `services/auth_service.rs`: Asynchronous methods (`pub async fn authenticate_user`), generic bounds `<T: Authenticable>`.
  - `utils/crypto.rs`: Constants (`pub const SALT_LEN: usize = 32;`), macro definitions (`macro_rules! verify_or_fail`).
- **Python Microservice:**
  - `services/api/models.py`: `@dataclass` classes, property getters (`@property`), typed optional fields.
  - `services/api/main.py`: FastAPI-style route decorators (`@app.get("/users")`), async handlers, relative imports (`from .models import UserDTO`).
  - `services/workers/tasks.py`: Background tasks, generator functions.
- **Peripheral / Filtered Files:**
  - `node_modules/react/index.js` (Must be ignored by Phase 1 scanner)
  - `.git/objects/dummy` (Must be ignored by Phase 1 scanner)
  - `assets/banner.png` (Binary file: scanned & hashed, skipped by parser)
  - `README.md` (Markdown: scanned & hashed, skipped by parser)

### 3.2 Sandbox Benchmark Metrics

```
=== Polyglot Sandbox Ingestion Metrics ===
Scanned Files:      10 (4 non-source assets + 8 source files, ignored node_modules/.git)
Parsed Files:       8 (5 Rust + 3 Python)
Total Declarations: 24 (Structs, classes, enums, traits, functions, methods, type aliases)
Total Imports:      9 (Including relative imports)
Total Source Lines: 141
Scan Latency:       12.35 ms
Parse Latency:      6.34 ms
Total Latency:      18.77 ms
Throughput:         22,237.99 lines/sec (1,261.73 files/sec)
===========================================
```

### 3.3 Error Tolerance & Partial AST Recovery
In `test_real_world_sandbox_error_recovery`, a severely malformed Python file with unclosed parenthesized expressions was introduced. The engine verified:
1. Valid functions preceding the syntax error were successfully extracted.
2. The exact syntax error byte span was isolated without aborting execution.
3. All other healthy files across the repository were parsed without interruption.

---

## 4. Live Multi-Crate Workspace Pipeline Benchmark

The developer CLI tool (`codegraph-cli`) executed live against the complete CodeGraph Engine repository utilizing the unified [`IngestionPipeline`](file:///d:/work/codegraph-engine/crates/codegraph-parser/src/pipeline.rs):

```
============================================================
 CodeGraph Engine v0.1.0 - End-to-End Ingestion Pipeline
 Target Repository: .
============================================================
Filesystem scan:       53 files discovered in 13.03ms
Parallel parse:        34 source files parsed in 39.61ms
Total lines analyzed:  4,374
Symbols extracted:     197
Imports discovered:    174
Syntax errors:         0
Pipeline throughput:   110,422.76 lines/sec (858.34 files/sec)
Total elapsed time:    52.73ms
============================================================
```

- **Filesystem Traversal & BLAKE3 Content Hashing:** 13.03 ms for 53 files.
- **Tree-sitter AST Generation & Rayon Parallel Extraction:** 39.61 ms for 34 multi-crate source files.
- **Total Pipeline Latency:** **52.73 ms** for end-to-end repository readiness.

---

## 5. Architectural Improvements After Combining Phase 1 & 2

1. **Integrated `IngestionPipeline`:**
   Eliminated intermediate serialization by streaming `DiscoveredFile` instances directly into Rayon worker threads through a bounded `crossbeam_channel`.
2. **Multi-Core Worker Pool with Reusable `ParserPool`:**
   Rayon worker threads checkout warm parsers from `ParserPool` in $O(1)$ time, eliminating per-file Tree-sitter C memory allocation overhead and avoiding thread lock contention.
3. **Advanced Syntactic Extraction:**
   - **Async Detection:** Rust and Python `async fn` / `async def` declarations are identified.
   - **Decorator / Attribute Capture:** Outer attributes in Rust (`#[derive(...)]`) and Python decorators (`@app.get(...)`, `@property`) are attached directly to declarations.
   - **Generics:** Generic parameter clauses (e.g. `<T: Authenticable>`) are retained for signature precision.
   - **Relative Imports:** Relative module paths (`from .models import ...`) are resolved.
   - **Expanded Categories:** Type aliases, constants, and macro definitions are indexed as first-class symbols.
4. **Deterministic Ordering:**
   Parsed files and extracted declarations are deterministically sorted by path, ensuring reproducible graph generation across runs.

---

## 6. Security & Invariant Verification Checklist

- [x] **25k+ Lines Monolith Stability:** Handled 25,118 lines (Rust) and 25,100 lines (Python) with 0 panics and 0 memory leaks.
- [x] **Zero Stack-Overflow Risk:** Traversal executed exclusively on the heap via `walk_ast_iterative` with recursion guard (limit 256).
- [x] **Confirmed Confidence (Principle 5):** Direct AST declarations explicitly tagged as `Confidence::Confirmed`.
- [x] **Exact Source Mapping (Principle 1):** Spans include 1-indexed line/column and byte offset coordinates.
- [x] **Compiler Hygiene:** `#![forbid(unsafe_code)]` preserved; 0 warnings on `cargo check --workspace --all-targets`.
