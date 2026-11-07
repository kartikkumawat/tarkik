# Security Policy - CodeGraph Engine

## 1. Scope & Vulnerability Reporting

CodeGraph Engine is a high-performance software intelligence platform that indexes, analyzes, and executes graph queries over arbitrary, third-party source repositories. We treat security as a first-class engineering invariant.

If you identify a potential security vulnerability, **please do not open a public issue.** Report it privately:
- **Security Contact:** `security@codegraph.dev`
- **Response Commitment:** Acknowledgment within 24 hours; status updates within 72 hours.
- **Coordinated Disclosure:** We adhere to standard 90-day coordinated vulnerability disclosure practices.

---

## 2. Threat Model for CodeGraph Engine

As defined in the technical specifications ([`code_flow.md`](file:///d:/work/codegraph-engine/docs/code_flow.md) & [`code_flow_tech.md`](file:///d:/work/codegraph-engine/docs/code_flow_tech.md)), CodeGraph operates in environments where source code and queries may be adversarial.

| Threat Class | Specific Risk | Technical Countermeasure |
| :--- | :--- | :--- |
| **Adversarial Syntax Inputs** | Tree-sitter C runtime bugs or buffer overflows triggered by malicious syntax edge-cases. | Isolate parser worker threads; apply strict input boundaries; run automated fuzzing (`cargo-fuzz`) on custom grammar extensions. |
| **AST Recursion Bombs** | Deeply nested expressions (e.g., 5,000+ parentheses or bracket trees) triggering stack overflow. | Prohibit unbounded recursion in AST visitors. Traversal must be iterative with an explicit heap-allocated stack or bounded recursion counter (`depth <= 256`). |
| **Filesystem & Path Traversal** | Repositories with symlinks or relative paths attempting directory escape (e.g., `../../etc/passwd` or Windows ADS). | Canonicalize all paths relative to the repository root. Strictly reject relative `..` parent references and Windows `\\?\` bypass vectors. |
| **Resource Exhaustion (DoS)** | Giant 50GB generated files, infinite loop graph structures, or unbounded channel memory consumption. | Default file ingestion size limit (max 20MB per file); graph node and edge quotas; bounded pipeline queues (`crossbeam::channel::bounded`). |
| **Secret & Credential Leakage** | Caching API keys, passwords, or `.env` files into Tantivy search indexes or AI context responses. | Automatic exclusion via `.ignore` rules; credential pattern redaction in error messages and MCP responses. |
| **MCP Injection & Tool Privilege** | Prompt injection attacks embedded in source code comments attempting unauthorized operations. | Strict capability isolation on MCP tools; treat all retrieved source code as untrusted text data; progressive token budgeting. |
| **FFI Memory Corruption** | Dangling pointers or data races across Tree-sitter (C) or Python (PyO3) boundaries. | RAII encapsulation wrappers; rigorous pointer provenance checks; continuous Miri and AddressSanitizer (ASan) CI testing. |

---

## 3. Unsafe Rust Soundness Policy

CodeGraph Engine enforces a strict zero-undefined-behavior policy:

1. **Forbid by Default:** All crates must declare `#![forbid(unsafe_code)]` unless explicitly wrapping FFI primitives.
2. **Mandatory Soundness Documentation:** Every `unsafe` block must be preceded by a formal `// SAFETY:` comment stating:
   - Why pointers or handles are guaranteed non-null and valid.
   - Proof that no data races can occur.
   - Proof that lifetimes and borrow rules (aliasing XOR mutability) are preserved.
3. **Safe Abstraction Boundaries:** Unsafe code must never leak into public APIs.
4. **Miri Cleanliness:** Undefined behavior detected by Miri is treated as a critical P0 bug.

---

## 4. Supply Chain Security

- Automated dependency audits via `cargo audit` against the RustSec Advisory Database.
- Strict license vetting and banned crate enforcement via `cargo deny`.
- BLAKE3 cryptographic hashing for all content-addressed revision deduplication.
