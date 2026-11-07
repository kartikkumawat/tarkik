# CodeGraph Engine: Master Performance & Workload Benchmark Reports

**Document Version:** 2.0  
**Updated:** 2026-11-08  
**Architecture:** Google Antigravity Advanced Agentic Coding Specification

---

## 1. Workload Testing Directory Structure

As CodeGraph Engine expands, every architecture phase maintains an isolated, reproducible testing report in its dedicated directory under [`docs/testing/`](file:///d:/work/codegraph-engine/docs/testing):

```
docs/testing/
├── task_and_test_matrix.md                  # Central project dashboard & 33-task status tracker
├── workload_testing_report.md               # Master summary & index of all workload benchmarks
├── phase_1/
│   └── phase_1_workload_testing_report.md   # Filesystem scanner & BLAKE3 hasher (5,002 files, 10 levels)
└── phase_2/
    └── phase_2_parsing_stress_report.md     # Tree-sitter AST & 25,000+ line monolith stress tests
```

---

## 2. Summary of Phase Benchmark Reports

### Phase 1: Filesystem Discovery & Cryptographic Hashing
- **Report:** [Phase 1 Workload Testing Report](file:///d:/work/codegraph-engine/docs/testing/phase_1/phase_1_workload_testing_report.md)
- **Workload:** 5,002 files across 10 nested directory levels (including 5 MB & 8 MB binary assets, 25 MB DoS filter, and excluded `.git` / `node_modules`).
- **Throughput:** **19,825 files/sec** (55.93 MB/sec) via parallel `ignore::WalkParallel` and zero-copy kernel memory mapping.
- **Streaming Latency:** **19.16 ms Time-to-First-File (TTFF)** with constant $O(1)$ memory consumption (< 50 KB).

### Phase 2: Tree-sitter Syntax Parsing & Large-Codebase Stress Testing
- **Report:** [Phase 2 Parsing & Large-Codebase Stress Report](file:///d:/work/codegraph-engine/docs/testing/phase_2/phase_2_parsing_stress_report.md)
- **Workload:**
  - **Live Multi-Crate Workspace:** 48 files scanned in 14.90ms; 31 source files parsed and 166 symbols extracted in 67.27ms (Total: 82.48ms).
  - **Rust 25,000+ Lines Monolith:** 25,118 lines, 3,044 extracted declarations parsed in 371.05ms (**67,694 lines/sec**).
  - **Python 25,000+ Lines Monolith:** 25,100 lines, 4,780 extracted declarations parsed in 475.64ms (**52,771 lines/sec**).
  - **Incremental Re-Parsing:** 177.89ms on 25k-line file using Tree-sitter `InputEdit` delta updates.
- **Safety Invariant:** Zero native call stack recursion (heap-allocated traversal stack with depth guard at 256).

---

## 3. Test Suites Matrix Overview

Refer to [Task Status & Test Cases Matrix](file:///d:/work/codegraph-engine/docs/testing/task_and_test_matrix.md) for the complete list of 29 passing unit, integration, and stress tests.
