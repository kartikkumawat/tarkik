# Performance Baseline: Tarkik Engine Workspace

**Document Version:** 1.0.0  
**Baseline Date:** 2026-11-18  
**Authoritative Environment:**  
- **OS:** Microsoft Windows NT 10.0.19045.0 (Windows 10 Pro 64-bit)  
- **Processor:** Intel(R) Core(TM) i7-4600U CPU @ 2.10GHz (2 Cores, 4 Logical Processors, Haswell Mobile)  
- **System Memory:** 7.88 GB Physical RAM  
- **Rust Toolchain:** rustc 1.98.1 (48a229cea 2026-09-01), cargo 1.98.1  
- **Default Profile Tested:** `profile.dev` (with `opt-level = 1`, dependencies `opt-level = 2`)  

---

## 1. Baseline Benchmark Methodology

All benchmarks in this report were measured empirically on the host hardware using reproducible PowerShell measurement harnesses and process introspection (`Measure-Command`, `System.Diagnostics.Process::WorkingSet64`).

Workloads tested:
1. **Micro-Startup (`tarkik --version`):** Measures cold binary loading, dynamic linker resolution, and CLI parsing.
2. **Targeted Subsystem Pipeline (`tarkik crates/tarkik-explorer`):** Analyzes 11 files, 7 source files, 6,878 lines of code.
3. **Full Workspace Pipeline (`tarkik .`):** Full 5-phase analysis over 195 discovered files, 125 analyzed source files, 37,469 lines of code, 1,189 symbols, 3,296 graph edges.
4. **Static Performance & Memory Audit (`tarkik audit .`):** Runs 12 optimization detectors over 125 source files.
5. **Full Explorer Initialization & Markdown Doc Export (`tarkik ui . --no-open --export-md`):** Complete repository scan, AST parse, Petgraph call-graph build, Tantivy RAM index commit, dynamic programming critical path traversal, DB schema correlation, and comprehensive markdown document export.

---

## 2. Latency & Execution Time Baseline

| Workload | Executable & Arguments | Measured Latency (ms) | Target Latency Goal |
| :--- | :--- | :--- | :--- |
| **CLI Version / Startup** | `tarkik.exe --version` | **110.8 ms** | < 50 ms |
| **Single Crate Pipeline** | `tarkik.exe crates/tarkik-explorer` | **129.4 ms** | < 100 ms |
| **Full Workspace Pipeline** | `tarkik.exe .` | **474.0 ms** | < 350 ms |
| **Static Code Audit** | `tarkik.exe audit .` | **333.0 ms** | < 250 ms |
| **Explorer UI & Markdown Export**| `tarkik.exe ui . --no-open --export-md` | **1,249.7 ms** | < 800 ms |

### Phase Breakdown for Full Workspace Pipeline (`tarkik .`)
- **Phase 1 (Filesystem Walk):** 338.04 ms (195 files discovered)
- **Phase 2 (AST Parser):** 337.98 ms (125 source files parsed)
- **Phase 3 (Semantic Resolution):** 29.76 ms (14,003 references processed, 2,259 confirmed, 1,047 inferred)
- **Phase 4 (Graph Construction):** 3.09 ms (1,189 nodes, 3,296 edges, 66 SCC cycles)
- **Phase 5 (Storage & WAL Checkpoint):** 96.77 ms (125 files, 1,189 symbols, 3,296 edges synced; Zstd L7 compressed: 157.46 KB)
- **Pipeline Throughput:** **101,838 lines/sec** (339.7 files/sec)

---

## 3. Resident Memory (Working Set / RSS) Baseline

Measurements represent the maximum peak working set (`WorkingSet64`) recorded during active workload execution:

| Workload | Peak RSS (MB) | Steady-State RSS (MB) | Target Peak RSS |
| :--- | :--- | :--- | :--- |
| **CLI Version / Help** | **< 12.0 MB** | 0.0 MB (exits) | < 10 MB |
| **Single Crate Pipeline** | **13.36 MB** | 0.0 MB (exits) | < 12 MB |
| **Full Workspace Pipeline** | **26.98 MB** | 0.0 MB (exits) | < 20 MB |
| **Static Code Audit** | **14.67 MB** | 0.0 MB (exits) | < 12 MB |
| **Explorer UI & Doc Export** | **56.49 MB** | 0.0 MB (exits) | < 45 MB |

> **Note on Historical Comparison:** Prior to the recent lazy source loading and ephemeral AST scope tree pruning fixes, full-workspace initialization consumed multiple gigabytes (> 5 GB) on large repositories due to permanent `Arc<str>` source retention and unbounded AST scope maps. Resident memory has now been constrained to ~56 MB peak on this codebase.

---

## 4. Binary Sizes & Compilation Baseline

### Compiled Debug Executables (`target/debug/`)

| Artifact | File Size (MB) | Role |
| :--- | :--- | :--- |
| `target/debug/tarkik.exe` | **13.21 MB** | Main CLI application binary |
| `target/debug/tarkik-mcp.exe` | **11.61 MB** | MCP JSON-RPC 2.0 stdio server |
| `target/debug/deps/tarkik_explorer-*.exe` | **11.09 MB** | Unit test executable |
| `target/debug/deps/fuzzy_tests-*.exe` | **10.95 MB** | Explorer fuzzy test suite |

---

## 5. Static Code Quality & Optimization Findings

The built-in static performance and memory auditor (`tarkik audit .`) generated the following baseline findings:

- **Total Analyzed:** 125 source files, 37,469 lines.
- **Code Health Score:** 89.6 / 100.0.
- **Total Findings:** 377 (Production: 353, Test Fixtures: 24).
- **Category Distribution:**
  - **Excessive Cloning (OPT-002):** 329 findings
  - **Memory Allocation in Loops (OPT-001):** 19 findings
  - **Slow Functions (OPT-004):** 16 findings
  - **Dynamic Dispatch (OPT-005):** 6 findings
  - **Excessive Synchronization (OPT-006):** 4 findings
  - **Excessive Copying (OPT-003):** 2 findings
  - **Slow Loops (OPT-007):** 1 finding

---

## 6. Target Modernization Thresholds

| Area | Current Baseline | Target Milestone |
| :--- | :--- | :--- |
| **Allocation in Loops** | 19 findings | **0 findings** |
| **Full Workspace Pipeline** | 474 ms | **< 350 ms** |
| **Explorer UI Doc Export** | 1,249 ms | **< 800 ms** |
| **Explorer UI Peak RSS** | 56.49 MB | **< 45 MB** |
| **HTTP Thread Pool** | 12 raw OS threads | **Tokio cooperative event loop** |
| **Observability** | Ad-hoc `tracing_subscriber::fmt` | **Production JSON + rolling file + OpenTelemetry + metrics** |
