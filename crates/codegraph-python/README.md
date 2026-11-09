# codegraph: High-Performance Python Code Intelligence SDK

`codegraph` is the official Python SDK and native native binding for **CodeGraph Engine**, built in Rust with PyO3.
It provides ultra-low latency incremental AST parsing, semantic symbol indexing, directed call graphs, Tantivy BM25 lexical search, and token-budgeted progressive context generation for AI coding agents.

## Features
- **Python 3.13+ Free-Threaded (PEP 703) Support:** Thread-safe Rust state allowing true multi-core concurrent queries without GIL bottlenecking.
- **Progressive Context Retrieval:** Hierarchical 5-tier context bundles strictly bounded by token budgets.
- **Tantivy BM25 Full-Text Search:** Sub-millisecond code and docstring retrieval.
- **Sub-Millisecond Incremental Invalidation:** Incremental file updates powered by Tree-sitter dirty subtrees and Salsa early-cutoff invalidation.

