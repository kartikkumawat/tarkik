# CodeGraph Engine: Phase 1 Workload & Ingestion Testing Report

**Document Version:** 1.0  
**Phase:** Phase 1 (Core Domain Types, Filesystem Discovery & BLAKE3 Hasher)  
**Date:** 2026-11-07  
**Test Suite:** `crates/codegraph-filesystem/tests/large_payload.rs`  
**Status:** **PASSED** (100% Invariant Compliance)

---

## 1. Executive Summary

Phase 1 established the authoritative filesystem discovery and cryptographic hashing foundations for CodeGraph Engine. The ingestion pipeline was subjected to a high-density filesystem payload to evaluate parallel walk performance, kernel memory mapping throughput, thread contention, and DoS prevention filters.

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                       PHASE 1 INGESTION PROFILE SUMMARY                     │
├─────────────────────────────────────────────────────────────────────────────┤
│ Total Discovered Files:    5,002 files (10 directory levels deep)           │
│ Total Payload Volume:      13.79 MB (including 5 MB & 8 MB binary assets)   │
│ Ignored / Excluded Files:  201 files (.git/ and node_modules/ filtered)     │
│ DoS Filtered Files:        1 file (25 MB oversized binary dropped)         │
│ Throughput (Batch Mode):   19,825 files/sec (55.93 MB/sec)                  │
│ Time-to-First-File (TTFF): 19.16 ms (Bounded streaming queue, 256 items)    │
│ Memory Overhead:           < 50 KB peak in streaming mode                   │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## 2. Ingestion Benchmark Breakdown

| Mode / Configuration | Execution Time | File Throughput | Data Rate | TTFF Latency |
| :--- | :---: | :---: | :---: | :---: |
| **Baseline Single-Threaded Walk** | 546.06 ms | 9,160 files/sec | 25.84 MB/sec | 546.06 ms |
| **Multi-Core Parallel Walk (`WalkParallel`)** | 264.48 ms | 18,912 files/sec | 53.36 MB/sec | 264.48 ms |
| **Zero-Copy Kernel mmap (`blake3::Hasher`)** | 252.31 ms | **19,825 files/sec** | **55.93 MB/sec** | 252.31 ms |
| **Bounded Streaming Queue (`scan_repository_streaming`)** | 297.08 ms | 16,837 files/sec | 46.42 MB/sec | **19.16 ms** |

---

## 3. Workload Payload Parameters

- **Directory Hierarchy:** 10 nested directory levels (`level_0/level_1/.../level_9`)
- **File Distribution:** 500 files per nested level (5,000 text files)
- **Large Content Assets:**
  - One 5.0 MB binary file (`large_blob_5mb.bin`)
  - One 8.0 MB binary file (`large_blob_8mb.bin`)
- **Malicious / DoS Payload:**
  - One 25.0 MB file (`oversized_dos_25mb.dat`) intentionally injected to test size threshold gating (`max_file_size_bytes = 20 MB`)
- **Repository Exclusions:**
  - `node_modules/` (100 dummy JavaScript files)
  - `.git/` (100 dummy git objects)
  - Root `build/` (1 dummy file)

---

## 4. Key Architectural Findings & Learnings

1. **Streaming Decoupling Eliminates Downstream Idle Time:**
   Streaming through a bounded 256-item `crossbeam_channel` drops the Time-to-First-File from 252 ms to **19.16 ms**. Downstream Tree-sitter parsers begin processing before repository scanning finishes.
2. **$O(1)$ Memory Footprint:**
   Streaming ingestion maintains a constant channel capacity of 256 items, keeping discovery memory consumption under **50 KB** regardless of repository size.
3. **Multi-Core Thread Contention:**
   Thread-local vector accumulation before batch consolidation eliminated mutex lock contention across CPU cores.
4. **Zero Compiler Warnings & Safety:**
   `#![forbid(unsafe_code)]` and `#![warn(missing_docs)]` verified across all modules.

