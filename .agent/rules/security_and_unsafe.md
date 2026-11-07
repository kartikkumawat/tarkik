# Security & Unsafe Code Rules - CodeGraph Engine

CodeGraph Engine parses arbitrary, potentially untrusted source repositories from external users and third-party dependencies. Security is a mandatory engineering constraint.

---

## 1. Unsafe Rust Invariants

1. **Forbid Unsafe by Default:**
   - Every crate root (`lib.rs`) must include `#![forbid(unsafe_code)]` unless explicitly interfacing with native C libraries (Tree-sitter runtime, SQLite C-API) or Python C-API (PyO3).
2. **The Mandatory `// SAFETY:` Contract:**
   - Every `unsafe` block or function **MUST** be immediately preceded by a `// SAFETY:` doc comment that proves soundness:
     ```rust
     // SAFETY:
     // 1. `ptr` is non-null and guaranteed valid for the lifetime of the underlying Tree.
     // 2. Tree-sitter C runtime guarantees `ts_node_child` does not mutate memory.
     // 3. No other thread can mutate the AST while this reference is held.
     unsafe { ts_node_child(raw_node, index) }
     ```
3. **Encapsulation:**
   - Never expose unsafe functions in public crate APIs. Wrap all native C pointers in safe, RAII-governed Rust structs that implement `Drop`.
4. **Aliasing & Provenance:**
   - Never create duplicate mutable references (`&mut T`) to the same memory location, even transiently.
   - Run tests through `cargo test` and periodically verify FFI bridges with Miri (`cargo miri test`).

---

## 2. Threat Modeling & Defense Mechanisms

| Attack Surface | Vulnerability / Threat | Mandatory Mitigation |
| :--- | :--- | :--- |
| **AST Parsing** | Adversarial source files with thousands of nested brackets causing stack overflow. | Use iterative AST traversal with an explicit heap-allocated stack or bounded recursion limit counters. |
| **Path Traversal** | Malicious paths (e.g., `../../etc/passwd` or Windows ADS `file.txt:stream`). | Sanitize all paths with canonicalization; verify canonical path begins with repository root; reject relative escape components (`..`). |
| **Resource Exhaustion (DoS)** | Giant 50GB generated files or infinite loop symbolic structures. | Implement file-size ingestion caps (e.g., max 20MB per source file by default); enforce graph node and edge count quotas per module. |
| **Secret Leakage** | Storing `.env`, `.pem`, private keys, or credentials in graph or Tantivy search indexes. | Exclude secret file patterns automatically via `ignore`; redact detected credential patterns in error logs and MCP responses. |
| **MCP Tool Abuse** | Malicious code comments attempting prompt injection or unauthorized file access via MCP. | Treat all retrieved source code as untrusted data; sanitize context boundaries; strictly isolate MCP tool capabilities. |
| **FFI Boundaries** | Buffer overflows or use-after-free in Tree-sitter C grammar runtimes. | Isolate third-party language parsers; check all array and slice bounds before crossing native FFI boundaries. |
| **Python FFI & Free-Threading** | Data races and memory corruption when free-threaded Python (PEP 703) invokes Rust methods concurrently across threads without GIL protection. | Require `Send + Sync` on `#[pyclass]`; synchronize interior mutability with `parking_lot::RwLock`; catch and convert all panics into `PyResult` via `std::panic::catch_unwind`. |

