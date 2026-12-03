# Tarkik Engine — Cross-OS Stress, Resource & Concurrency Test Report

**GitHub Actions Run:** `46938701551` (`Hard Stress, Resource & Concurrency Tests`)
**Status:** All 7 jobs passed (`0` failures across `windows-latest`, `ubuntu-22.04`, and `macos-latest`)
**Companion CI Run:** `46938701471` (`CI` — passed)

---

## 1. Test Suite Matrix Summary

| OS | Workspace Suite | Isolated Idle-CPU | Release Opt-3 Stress | 5,000-File Torture |
|---|---|---|---|---|
| `windows-latest` | **356 passed, 0 failed** | **1 passed** | **161 passed, 0 failed** | **Passed** |
| `ubuntu-22.04` | **356 passed, 0 failed** | **1 passed** | **161 passed, 0 failed** | **Passed** |
| `macos-latest` | **356 passed, 0 failed** | **1 passed** | — | — |

---

## 2. 5,000-File Disk, WAL, Cascade & Concurrent-Lock Torture Results

Executed against `--release` (`opt-level = 3`, `lto = "fat"`) on a 5,000-file polyglot repository (2,500 Python + 2,500 Rust files) with `--storage-quota-mb 16`.

| Metric / Assertion | `windows-latest` | `ubuntu-22.04` |
|---|---|---|
| **Initial 5,000-file scan + parse + persist** | `402.31 ms` (`21,235 files/sec`) | `316.93 ms` (`26,837 files/sec`) |
| **Phase 1–2 (Discover + AST Parse)** | `234.01 ms` | `184.62 ms` |
| **Phase 3 (Semantic Resolution)** | `238.40 µs` | `205.19 µs` |
| **Phase 4 (Graph Build)** | `1.22 ms` | `1.88 ms` |
| **Phase 5 (SQLite WAL Persist)** | `165.63 ms` | `128.74 ms` |
| **SQLite DB size (`tarkik.db`)** | `3,428,352 B` (~3.27 MiB) | `3,100,672 B` (~2.96 MiB) |
| **WAL / SHM bytes after exit** | **`0 B` / `0 B`** | **`0 B` / `0 B`** |
| **Telemetry file (`telemetry.bin`)** | `0 B` | `0 B` |
| **SQLite `auto_vacuum` / `journal_mode`** | `2` (`INCREMENTAL`) / `wal` | `2` (`INCREMENTAL`) / `wal` |
| **SQLite `freelist_count` (post-delete)** | `321` pages (reusable below 90% quota) | `285` pages (reusable below 90% quota) |
| **Files / Symbols after deleting 500 files** | `4,500` / `4,500` | `4,500` / `4,500` |
| **Orphaned symbols / edges / stale FTS5 hits** | **`0` / `0` / `0`** | **`0` / `0` / `0`** |
| **4× Concurrent RO SQLite + `mmap` scans** | **Passed** (`0` sharing/lock errors) | **Passed** |
| **Retained `snap_*.rkyv` files** | `4` (3 recent + 1 pinned/dummy) | `4` (3 recent + 1 pinned/dummy) |
| **Profiler disabled by default / enabled w/ `--profile`** | **Passed** (`8186 MB`, `2 cores`) | **Passed** |

---

## 3. Observations & Follow-Up Opportunities

1. **`freelist_count` (`321` / `285`) is expected:** `enforce_quota` triggers `PRAGMA incremental_vacuum(2000)` only above 90% of the configured quota (`14.4 MiB` for `--storage-quota-mb 16`); below that threshold, SQLite reuses freed pages without extra `truncate` syscalls.
2. **Future Torture Test Enhancements (in `.github/workflows/hard-tests.yml`):**
   - Add cross-file imports/calls to the 5,000-file synthetic generator so `edges` cascade pruning is exercised alongside `symbols` and `symbols_fts`.
   - Record Peak RSS (`PeakWorkingSet64` / `ru_maxrss`) in `torture-report.json` to track memory regressions across commits.
