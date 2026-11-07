# CodeGraph Engine

**High-Performance Code Intelligence and Knowledge Graph Engine**

CodeGraph Engine is a high-performance software intelligence platform designed to understand, index, analyze, and track large software repositories.

Built primarily in Rust, with Python bindings and Model Context Protocol (MCP) integration, CodeGraph Engine transforms source code into a structured, queryable knowledge graph that captures software architecture, symbols, dependencies, function relationships, control flow, data flow, database interactions, API execution paths, and code evolution.

Its primary objective is to provide developers and AI systems with accurate, structured, and revision-aware understanding of complex codebases without repeatedly processing entire repositories or consuming excessive context tokens.

## Core Capabilities

- **Repository Intelligence:** Index and understand large codebases, modules, packages, files, classes, and functions.
- **Symbol Analysis:** Extract function signatures, parameters, return types, class definitions, imports, references, and symbol relationships.
- **Dependency Graph:** Build relationships between functions, modules, classes, APIs, database models, and external services.
- **Control Flow Analysis:** Represent branches, loops, conditions, returns, exceptions, and execution paths.
- **Data Flow Analysis:** Track variable definitions, assignments, mutations, function arguments, return values, and data propagation.
- **Incremental Analysis:** Reanalyze only the affected portions of a repository when source files change.
- **Historical Intelligence:** Track code changes across editor states, saved revisions, Git commits, and branches.
- **Impact Analysis:** Identify potentially affected functions, modules, dependencies, and tests when code changes.
- **AI Context Retrieval:** Generate focused, token-efficient context for AI assistants based on the actual repository structure and relationships.
- **MCP Integration:** Expose code intelligence through structured MCP tools for AI clients and development environments.
- **Editor Integration:** Support real-time analysis of saved files and unsaved editor changes.

## Technology Stack

- **Core Engine:** Rust
- **Python Integration:** PyO3 and Maturin
- **Syntax Analysis:** Tree-sitter
- **Incremental Computation:** Salsa
- **Parallel Processing:** Rayon
- **Search Indexing:** Tantivy
- **Graph Processing:** Petgraph
- **Content Hashing:** BLAKE3
- **Persistence:** SQLite
- **Compression:** Zstandard
- **Version Control:** Git integration
- **AI Integration:** Model Context Protocol (MCP)

## Documentation & Testing Reports

- **Architecture Specification:** [docs/code_flow.md](docs/code_flow.md)
- **Technical Design & Library Integration:** [docs/code_flow_tech.md](docs/code_flow_tech.md)
- **Comprehensive Systems & Operational Workflows:** [docs/workflow.md](docs/workflow.md)
- **Task Status & Test Cases Matrix:** [docs/testing/task_and_test_matrix.md](docs/testing/task_and_test_matrix.md)
- **Master Benchmark & Testing Index:** [docs/testing/workload_testing_report.md](docs/testing/workload_testing_report.md)
  - **Phase 1 Ingestion Report (5,000+ files):** [docs/testing/phase_1/phase_1_workload_testing_report.md](docs/testing/phase_1/phase_1_workload_testing_report.md)
  - **Phase 2 Parser Stress Report (25,000+ lines):** [docs/testing/phase_2/phase_2_parsing_stress_report.md](docs/testing/phase_2/phase_2_parsing_stress_report.md)

## Design Principles

1. Performance-first architecture with Rust-based processing.
2. Incremental analysis instead of repeated full repository indexing.
3. Evidence-based code relationships with source locations and confidence levels.
4. Revision-aware graph storage and historical traceability.
5. Memory-efficient processing for large repositories.
6. Language-independent graph representation with language-specific analysis.
7. Progressive context retrieval to minimize AI token consumption.
8. Cross-platform compatibility for Windows and Linux.
9. Separation of source facts, static analysis results, runtime observations, and AI-generated summaries.

## Project Vision

CodeGraph Engine aims to become a reusable software intelligence layer between source repositories and AI systems.

Instead of asking an AI assistant to repeatedly read thousands of files, the engine provides structured knowledge about how a software system is organized, how its components interact, how data moves through it, and how its architecture evolves over time.

The result is more efficient repository understanding, deeper code analysis, faster impact assessment, and more reliable AI-assisted software engineering.

**Status:** Under Active Development