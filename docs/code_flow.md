I recommend treating this as a formal product and technical architecture specification, rather than just a description of JSON formats. The document below covers the complete CodeGraph context architecture, data representation, database design, storage optimization, real-world engineering problems, solutions, MCP integration, security, performance and implementation roadmap.

# CodeGraph Engine

## Context Intelligence, Code Representation & Historical Analysis Architecture

**Document Type:** Product & Technical Architecture Specification\
**Version:** 1.0\
**Status:** Proposed Architecture\
**Primary Technology:** Rust\
**Integration:** Python SDK, MCP, VS Code and other development tools

---

# 1. Executive Summary

CodeGraph Engine is a software intelligence platform designed to analyze, understand, represent and track software systems over time.

Its primary objective is to transform large software repositories into structured, searchable and revision-aware knowledge graphs that AI assistants can understand without repeatedly reading entire source-code repositories.

Traditional AI-assisted development relies heavily on searching files, reading source code and reconstructing relationships manually. This approach becomes inefficient when working with large applications containing thousands of functions, complex dependencies, asynchronous operations, database interactions and multiple execution paths.

CodeGraph addresses this problem by maintaining a continuously updated representation of software.

The engine analyzes source code and produces structured information about:

- Projects, modules and files.
- Functions, classes, methods and variables.
- Parameters, return values and data types.
- Function calls and dependencies.
- Control-flow graphs (CFG).
- Data-flow graphs (DFG).
- Database tables, queries and models.
- API endpoints and request flows.
- Configuration variables and their usage.
- Execution paths and error-handling mechanisms.
- Historical code changes.
- Change impact and affected components.
- Source-code evidence and analysis confidence.

The resulting information is exposed through structured APIs and Model Context Protocol (MCP) tools.

AI assistants can first retrieve a compact project overview, then progressively request function details, execution paths, dependencies and exact source code.

The platform must also support incremental analysis, historical revisions, bounded local storage and efficient retrieval.

## 1.1 Core Design Objectives

| Objective                 | Expected capability                                        |
| ------------------------- | ---------------------------------------------------------- |
| Software understanding    | Represent application architecture and code relationships  |
| Context optimization      | Return relevant code information instead of entire files   |
| Incremental analysis      | Update only affected components                            |
| Real-time synchronization | Analyze unsaved editor changes                             |
| Historical intelligence   | Compare previous and current code states                   |
| Execution understanding   | Represent CFG, DFG and call relationships                  |
| Storage efficiency        | Avoid duplicating unchanged source and graph data          |
| AI integration            | Expose structured context through MCP                      |
| Language extensibility    | Support multiple programming languages                     |
| Reliability               | Distinguish confirmed, inferred and unresolved information |

---

# 2. Problem Statement

Large software repositories contain substantially more information than an AI assistant needs for an individual development task.

For example, answering a question about a backup restoration function may require understanding:

1. Which API invokes the restoration process.
2. Which service function performs restoration.
3. Which functions retrieve backup metadata.
4. How chunks are downloaded.
5. Whether chunks are compressed or encrypted.
6. Which database models are accessed.
7. Where the restored file is written.
8. Which exceptions can interrupt the process.
9. Which configuration values affect execution.
10. Which other components depend on the restoration function.

A conventional file-search workflow requires the AI to discover these relationships repeatedly.

This produces several problems.

## 2.1 Major Problems

| Problem                     | Consequence                                 |
| --------------------------- | ------------------------------------------- |
| Large repository size       | High context consumption                    |
| Repeated source inspection  | Increased response latency                  |
| Missing relationships       | Incorrect understanding of execution        |
| Dynamic function invocation | Incomplete call graphs                      |
| Complex control flow        | Incorrect assumptions about execution paths |
| Historical code changes     | AI may analyze outdated implementations     |
| Repeated indexing           | Excessive CPU and disk consumption          |
| Duplicate historical data   | Database growth                             |
| Unstructured AI context     | Difficult retrieval and interpretation      |
| Incomplete analysis         | AI may receive misleading information       |

## 2.2 Proposed Solution

Create a centralized software intelligence engine that:

1. Parses source code.
2. Builds structured code representations.
3. Resolves symbols and dependencies.
4. Constructs execution and data-flow graphs.
5. Maintains historical graph revisions.
6. Updates affected components incrementally.
7. Stores reusable analysis results.
8. Generates task-specific context bundles.
9. Exposes context through MCP.
10. Provides exact source evidence when necessary.

The engine becomes an intermediate intelligence layer between the source repository and AI assistants.

---

# 3. Overall System Architecture

The platform should be divided into independent processing layers.

## 3.1 Architecture Overview

```
                SOURCE REPOSITORY
             GitHub / GitLab / Local Git
                        |
                        |
              IDE / Editor Integration
                        |
                        |
               Change Event Processor
                        |
                        v
              RUST CODEGRAPH ENGINE
                        |
       +----------------+----------------+
       |                |                |
       v                v                v
   Parser          Semantic          History
   Engine          Analyzer          Manager
       |                |                |
       v                v                v
   AST / CST      Symbol Graph     Revision Graph
       |                |                |
       +----------------+----------------+
                        |
                        v
               GRAPH ANALYSIS ENGINE
                        |
        +---------------+----------------+
        |               |                |
        v               v                v
       CFG             DFG           Dependencies
        |               |                |
        +---------------+----------------+
                        |
                        v
                CONTEXT ENGINE
                        |
        +---------------+----------------+
        |               |                |
        v               v                v
    Context           Search           Impact
    Builder           Engine           Analysis
        |               |                |
        +---------------+----------------+
                        |
                        v
                 PERSISTENCE LAYER
                        |
        +---------------+----------------+
        |               |                |
        v               v                v
    Current DB       History DB       Source Cache
                        |
                        v
                  MCP SERVER
                        |
              +---------+---------+
              |                   |
              v                   v
           AI Client           Python SDK
              |
              v
         Developer Interface
```

## 3.2 Architecture Principles

The following principles should govern implementation.

**Principle 1: Source code is authoritative.**

Generated descriptions, graph data and summaries must never replace the original source code.

**Principle 2: Analysis must be revision-aware.**

Every graph result must identify the code revision from which it was generated.

**Principle 3: Analysis must be incremental.**

A change in one function should not trigger complete repository analysis unless dependencies require it.

**Principle 4: Derived data should be rebuildable.**

AST caches, search indexes and generated summaries should be considered derived data.

**Principle 5: Unknown information must remain unknown.**

The engine must not invent relationships when static analysis cannot resolve them.

**Principle 6: Context must be progressive.**

AI should retrieve more information only when necessary.

---

# 4. Code Context Representation Architecture

The most important design decision is establishing a common representation of software.

All analyzer modules must produce information compatible with a standardized context schema.

## 4.1 Context Levels

The engine should expose five levels.

### Level 1: Project Context

Contains:

- Project name and description.
- Programming languages.
- Frameworks.
- Main entry points.
- Architectural components.
- Major workflows.
- External dependencies.
- Database technologies.
- Deployment configuration.

Purpose: Give AI an initial understanding of the application.

### Level 2: Module and File Context

Contains:

- File path.
- Module responsibility.
- Imports.
- Classes and functions.
- Public interfaces.
- Dependencies.
- Related files.
- Source revision.

Purpose: Identify the correct area of the repository.

### Level 3: Function and Class Context

Contains:

- Symbol identity.
- Qualified name.
- Signature.
- Parameters.
- Return values.
- Function responsibility.
- Callers and callees.
- Side effects.
- Database operations.
- Configuration usage.
- Exception behavior.

Purpose: Explain individual code components.

### Level 4: Execution Context

Contains:

- Control-flow graph.
- Data-flow graph.
- Branch conditions.
- Loop behavior.
- Exception paths.
- Function invocation order.
- Data transformations.
- Cross-function data propagation.

Purpose: Understand how the application actually executes.

### Level 5: Source and Historical Evidence

Contains:

- Exact source code.
- Line ranges.
- Content hashes.
- Git commit information.
- Previous implementations.
- Revision differences.
- Change impact.
- Analysis confidence.

Purpose: Verify conclusions and investigate changes.

## 4.2 Progressive Retrieval

The engine should not return all context levels automatically.

Example:

A user asks:

"Explain how file restoration works."

The context engine should:

1. Identify the restoration entry point.
2. Retrieve the main function and relevant callers.
3. Identify dependent services.
4. Retrieve CFG information if execution behavior matters.
5. Retrieve DFG information if data transformations matter.
6. Retrieve exact source only where necessary.

This avoids unnecessary context consumption.

---

# 5. Standard Context Schema

## 5.1 Format Selection

JSON should be the primary interchange format between:

- Rust engine.
- Python SDK.
- MCP server.
- External AI clients.
- Developer tools.

However, JSON should not be the mandatory internal storage format.

Recommended separation:

| Layer                  | Format                          |
| ---------------------- | ------------------------------- |
| Rust processing        | Typed Rust structures           |
| Database               | Normalized relational records   |
| Graph operations       | Node IDs and edge IDs           |
| Historical events      | Compact event records           |
| Python SDK             | Python objects and dictionaries |
| MCP responses          | Structured JSON                 |
| Human-readable output  | Markdown                        |
| Visualization          | Mermaid or graph JSON           |
| Exact source retrieval | Original source text            |

Every serialized record must contain a schema version.

Example:

```
{
  "schema_version": "1.0",
  "context_type": "project_overview",
  "project_id": "project_001",
  "graph_revision": 125,
  "analysis_status": "complete"
}
```

## 5.2 Common Metadata

Every major context object should support:

| Field              | Description                            |
| ------------------ | -------------------------------------- |
| `schema_version`   | Schema compatibility                   |
| `project_id`       | Project identity                       |
| `entity_id`        | Stable entity identity                 |
| `graph_revision`   | Analyzed project revision              |
| `document_version` | Editor document version, if applicable |
| `source_file`      | Source location                        |
| `content_hash`     | Source content identity                |
| `analysis_status`  | Analysis completeness                  |
| `evidence`         | Supporting source information          |
| `resolution`       | How the result was established         |

Not every field is mandatory for every entity. For example, a project-level record does not require a source line range.

---

# 6. Project and Module Context

## 6.1 Project Context Example

```
{
  "schema_version": "1.0",
  "context_type": "project_overview",

  "project": {
    "id": "project_001",
    "name": "ExampleBackup",
    "description": "Backup and restore application",
    "languages": ["Python", "JavaScript"],
    "frameworks": ["Flask", "React", "SQLAlchemy"]
  },

  "entry_points": [
    "server.py",
    "views.py",
    "client/src/index.js"
  ],

  "components": [
    {
      "id": "backend",
      "name": "Backend Server",
      "responsibility": "API and backup operations"
    },
    {
      "id": "storage",
      "name": "Storage Providers",
      "responsibility": "File storage and retrieval"
    }
  ],

  "workflows": [
    {
      "id": "backup_workflow",
      "name": "Backup execution",
      "entry_symbol": "create_backup_job"
    },
    {
      "id": "restore_workflow",
      "name": "Restore execution",
      "entry_symbol": "restore_file"
    }
  ]
}
```

## 6.2 File Context

Each file should have:

- File ID.
- Path.
- Language.
- Content hash.
- Line count.
- Module responsibility.
- Imports.
- Exports.
- Symbol list.
- Incoming and outgoing dependencies.

Example:

```
{
  "context_type": "file",

  "file": {
    "id": "file_101",
    "path": "apna/restore_service.py",
    "language": "python",
    "content_hash": "sha256:abc123"
  },

  "responsibility": "Backup restoration service",

  "symbols": [
    {
      "id": "symbol_101",
      "name": "restore_file",
      "kind": "function",
      "start_line": 100,
      "end_line": 220
    }
  ],

  "imports": [
    "apna.database",
    "apna.storage",
    "apna.encryption"
  ]
}
```

---

# 7. Function and Class Intelligence

Function-level analysis is the core of the system.

## 7.1 Function Metadata

Each function should be represented using the following categories.

| Category     | Information                              |
| ------------ | ---------------------------------------- |
| Identity     | Symbol ID, name, qualified name          |
| Location     | File and source range                    |
| Signature    | Parameters and return type               |
| Purpose      | Function responsibility                  |
| Inputs       | Parameter origins and values             |
| Outputs      | Return values                            |
| Calls        | Functions invoked                        |
| Callers      | Functions that invoke it                 |
| Control flow | Conditions, loops and exceptions         |
| Data flow    | Variable definitions and transformations |
| Side effects | Database, filesystem, network, process   |
| Dependencies | Modules, configuration and services      |
| Evidence     | Source locations and confidence          |

## 7.2 Function Context Example

```
{
  "schema_version": "1.0",
  "context_type": "function",

  "symbol": {
    "id": "symbol_101",
    "name": "restore_file",
    "qualified_name": "RestoreService.restore_file",
    "file": "apna/restore_service.py",
    "start_line": 100,
    "end_line": 220
  },

  "signature": {
    "parameters": [
      {
        "name": "file_id",
        "type": "str",
        "required": true
      },
      {
        "name": "destination",
        "type": "str",
        "required": true
      }
    ],
    "return_type": "bool"
  },

  "description": {
    "summary": "Restores a file from stored backup chunks"
  },

  "calls": [
    {
      "target": "get_backup_chunks",
      "resolution": "resolved"
    },
    {
      "target": "decrypt_chunk",
      "resolution": "resolved"
    },
    {
      "target": "write_chunk",
      "resolution": "resolved"
    }
  ],

  "side_effects": [
    {
      "type": "filesystem_write"
    },
    {
      "type": "database_read"
    }
  ],

  "analysis": {
    "status": "complete",
    "source_grounded": true
  }
}
```

## 7.3 Class Context

Classes must also capture:

- Inheritance.
- Implemented protocols and interfaces.
- Methods.
- Class attributes.
- Instance attributes.
- Constructors.
- Object creation sites.
- Method invocation relationships.
- Overrides.
- Dependency injection.
- Lifecycle methods.

This is important for object-oriented applications.

## 7.4 Symbol Identity

Do not identify symbols only by their names.

A function called `save_file` may exist in multiple modules.

Use stable internal identities, based on:

- Project ID.
- File identity.
- Qualified symbol name.
- Symbol kind.
- Signature information.
- Identity lineage.

A rename should be represented as a rename or lineage transition where the engine can establish continuity, not automatically as an unrelated new function.

---

# 8. Control-Flow Graph Architecture

A Control-Flow Graph represents possible execution paths within a function.

The engine must identify:

- Entry and exit nodes.
- Sequential operations.
- Conditions.
- Branches.
- Loops.
- Loop exits.
- Return statements.
- Exceptions.
- Exception handlers.
- Finally blocks.
- Break and continue statements.
- Generator and coroutine suspension points.

## 8.1 CFG Node Types

Recommended types:

| Node type     | Purpose                  |
| ------------- | ------------------------ |
| `ENTRY`       | Function entry           |
| `EXIT`        | Function exit            |
| `CONDITION`   | Conditional expression   |
| `CALL`        | Function invocation      |
| `ASSIGNMENT`  | Variable assignment      |
| `LOOP_HEADER` | Loop entry               |
| `LOOP_EXIT`   | Loop completion          |
| `RETURN`      | Return operation         |
| `THROW`       | Exception generation     |
| `CATCH`       | Exception handling       |
| `MERGE`       | Control-flow convergence |
| `YIELD`       | Generator suspension     |
| `AWAIT`       | Asynchronous suspension  |

## 8.2 CFG Edge Types

- `NORMAL`
- `TRUE`
- `FALSE`
- `LOOP_BODY`
- `LOOP_BACK`
- `LOOP_EXIT`
- `EXCEPTION`
- `RETURN`
- `BREAK`
- `CONTINUE`

CFG must be generated from actual control-flow semantics, not inferred solely from function descriptions.

## 8.3 CFG Validation

The engine should verify:

- Reachability of nodes.
- Valid edge references.
- Correct entry and exit nodes.
- Consistent branch relationships.
- Correct exception-flow representation.
- Consistency with the source revision.

---

# 9. Data-Flow Graph Architecture

A Data-Flow Graph represents how values move through code.

It should identify:

1. Variable definitions.
2. Variable reads.
3. Variable updates.
4. Function arguments.
5. Function return values.
6. Object mutations.
7. Data transformations.
8. Cross-function data dependencies.
9. Database read/write propagation.
10. Configuration propagation.

Example:

```
chunk = download_chunk(chunk_id)
decompressed = decompress(chunk)
decrypted = decrypt(decompressed)
write_file(decrypted, destination)
```

Representation:

```
chunk_id
   |
   v
download_chunk
   |
   v
chunk
   |
   v
decompress
   |
   v
decompressed
   |
   v
decrypt
   |
   v
decrypted
   |
   v
write_file
```

DFG should also distinguish:

- Definite assignment.
- Possible assignment.
- Reassignment.
- Mutation.
- Unknown value.
- External input.

A data-flow graph must not assume that a variable has one immutable value throughout a function.

---

# 10. Software Relationship Model

The complete application should be represented as a typed graph.

## 10.1 Node Categories

- Project.
- Package.
- Module.
- File.
- Class.
- Function.
- Method.
- Variable.
- Parameter.
- API endpoint.
- Database table.
- Database model.
- Configuration.
- Storage provider.
- External service.
- Test.
- Event.
- Scheduler job.

## 10.2 Relationship Categories

| Relationship         | Description                            |
| -------------------- | -------------------------------------- |
| `CALLS`              | Function invokes another function      |
| `IMPORTS`            | Module imports another module          |
| `INHERITS`           | Class inherits from another class      |
| `IMPLEMENTS`         | Class implements interface or protocol |
| `READS_FROM`         | Reads a database entity                |
| `WRITES_TO`          | Writes a database entity               |
| `USES_CONFIGURATION` | Reads configuration                    |
| `PUBLISHES`          | Publishes event                        |
| `SUBSCRIBES_TO`      | Receives event                         |
| `DEPENDS_ON`         | General dependency                     |
| `TESTED_BY`          | Has associated tests                   |
| `ROUTES_TO`          | API routes to handler                  |
| `SCHEDULES`          | Scheduler invokes job                  |

Every relationship must contain:

- Source entity.
- Target entity.
- Relationship type.
- Source evidence.
- Resolution status.
- Revision.
- Analysis method.

---

# 11. Database, API and Configuration Intelligence

Function analysis alone is insufficient for understanding real applications.

The engine must also model application-level resources.

## 11.1 Database Intelligence

Extract:

- SQLAlchemy models.
- Table names.
- Column names.
- Foreign keys.
- Relationships.
- Query locations.
- Insert, update and delete operations.
- Transactions.
- Session lifecycle.
- Connection pool usage.
- Raw SQL statements.
- Database migrations.

Example:

```
{
  "context_type": "database_operation",

  "symbol_id": "restore_file",

  "operations": [
    {
      "operation": "SELECT",
      "entity": "BackupFile",
      "source_line": 115
    },
    {
      "operation": "UPDATE",
      "entity": "BackupMain",
      "source_line": 190
    }
  ]
}
```

The analyzer should distinguish a model reference from an actual executed query.

## 11.2 API Intelligence

For Flask, FastAPI, Django and other supported frameworks, identify:

- HTTP methods.
- URL patterns.
- Handler functions.
- Request parameters.
- Request body schemas.
- Authentication.
- Authorization.
- Middleware.
- Response structures.
- Downstream service calls.
- Error responses.

Represent API-to-function relationships explicitly.

## 11.3 Configuration Intelligence

Identify:

- Environment variables.
- Configuration files.
- Global constants.
- Runtime configuration.
- Job-level configuration.
- Default values.
- Overrides.
- Configuration consumers.

For example, an AI query should be able to answer:

"Which functions use CHUNK_SIZE_DEFAULT_BYTES?"

The engine should return exact references and distinguish direct reads from indirect configuration propagation.

Secrets and credential values must be redacted by default.

---

# 12. Historical Analysis and Revision Management

Historical analysis must be a first-class component.

The engine should maintain two distinct histories.

## 12.1 Editor History

Represents:

- Open documents.
- Unsaved modifications.
- Document versions.
- Temporary analysis states.
- Editor buffer synchronization.

Editor history should be retained according to a configurable policy.

## 12.2 Durable Project History

Represents:

- Saved file states.
- Git commits.
- Branches.
- Tags.
- Graph revisions.
- Analysis checkpoints.

Git should remain the authoritative source for committed source-code history.

CodeGraph should maintain a corresponding history of derived code intelligence.

## 12.3 Revision Model

Use:

- `document_version`: Version of one editor document.
- `graph_revision`: Project analysis revision.
- `git_commit`: Source repository commit identifier.
- `content_hash`: Identity of source content.

These values serve different purposes and must never be treated as interchangeable.

## 12.4 Snapshot and Delta Strategy

Do not store complete copies of the entire graph after every change.

Use:

1. Initial graph snapshot.
2. Incremental graph changes.
3. Periodic checkpoints.
4. Content-addressed source storage.
5. Historical lineage mappings.

Example:

```
Revision 100: Full graph snapshot
       |
       v
Revision 101: Function modification
       |
       v
Revision 102: New function call
       |
       v
Revision 103: CFG update
       |
       v
Revision 104: Full graph checkpoint
```

A historical revision is reconstructed by loading the nearest checkpoint and replaying the required changes.

## 12.5 Historical Diff Operations

Support:

- Symbol added.
- Symbol removed.
- Symbol modified.
- Function renamed.
- Signature changed.
- Call relationship added or removed.
- Dependency changed.
- CFG changed.
- DFG changed.
- API behavior potentially changed.
- Database usage changed.

Every historical query must be pinned to the requested revision.

---

# 13. Context Builder and AI Retrieval Engine

The Context Builder is the central interface between CodeGraph and AI.

It must transform a natural-language question into a bounded, evidence-backed context bundle.

## 13.1 Retrieval Pipeline

```
AI QUESTION
    |
    v
Query Classification
    |
    v
Symbol and Semantic Search
    |
    v
Relevant Entity Identification
    |
    v
Graph Traversal
    |
    v
Dependency and Execution Analysis
    |
    v
Source Evidence Retrieval
    |
    v
Relevance Ranking
    |
    v
Token Budget Allocation
    |
    v
Context Bundle Generation
    |
    v
AI RESPONSE
```

## 13.2 Context Retrieval Modes

| Mode                     | Purpose                                  |
| ------------------------ | ---------------------------------------- |
| `QUICK_SEARCH`           | Find symbols and files                   |
| `FUNCTION_UNDERSTANDING` | Explain function behavior                |
| `EXECUTION_FLOW`         | Trace application execution              |
| `BUG_INVESTIGATION`      | Identify relevant code and failure paths |
| `IMPACT_ANALYSIS`        | Evaluate code changes                    |
| `ARCHITECTURE_ANALYSIS`  | Understand application structure         |
| `DATABASE_ANALYSIS`      | Investigate database operations          |
| `HISTORICAL_ANALYSIS`    | Compare previous revisions               |

## 13.3 Context Ranking

Rank context using:

- Exact symbol match.
- Semantic relevance.
- Call-graph distance.
- Dependency relevance.
- Source evidence.
- Historical relevance.
- User-selected scope.
- Test coverage relationships.

Do not retrieve every caller or dependency without a depth and size limit.

## 13.4 Token Budget Management

The user or AI client should be able to specify a maximum context budget.

Example:

```
{
  "query": "Explain restore execution",
  "max_tokens": 8000,
  "max_depth": 4,
  "revision": "latest"
}
```

The engine should prioritize:

1. Relevant entry points.
2. Core functions.
3. Direct dependencies.
4. Important control flow.
5. Relevant data flow.
6. Exact source excerpts.

Return a token estimate, truncation information and expansion options.

Token estimation should be language/model aware where possible. Character counts alone are not sufficient.

---

# 14. MCP API Architecture

MCP should expose separate tools rather than one oversized response.

## 14.1 Recommended MCP Tools

| Tool                      | Responsibility                          |
| ------------------------- | --------------------------------------- |
| `get_project_overview`    | Retrieve project architecture           |
| `search_symbols`          | Search functions, classes and variables |
| `get_file_context`        | Retrieve file structure                 |
| `get_function_context`    | Retrieve function metadata              |
| `get_control_flow`        | Retrieve CFG                            |
| `get_data_flow`           | Retrieve DFG                            |
| `get_call_graph`          | Retrieve callers and callees            |
| `get_dependencies`        | Retrieve dependencies                   |
| `get_database_usage`      | Retrieve database relationships         |
| `get_api_context`         | Retrieve API information                |
| `get_configuration_usage` | Find configuration consumers            |
| `get_source_code`         | Retrieve exact source                   |
| `get_function_history`    | Retrieve historical changes             |
| `get_impact_analysis`     | Analyze affected components             |
| `build_context`           | Generate task-specific context          |
| `expand_context`          | Retrieve more detail                    |
| `get_analysis_status`     | Check revision freshness                |

## 14.2 Primary API: build_context

Example request:

```
{
  "query": "Explain the complete file restoration workflow",

  "options": {
    "include_architecture": true,
    "include_functions": true,
    "include_call_graph": true,
    "include_control_flow": true,
    "include_data_flow": false,
    "include_database": true,
    "include_source": false,
    "include_history": false
  },

  "revision": "latest",
  "max_tokens": 8000,
  "max_depth": 4
}
```

Example response:

```
{
  "context_id": "ctx_1001",
  "schema_version": "1.0",

  "project_id": "project_001",
  "graph_revision": 125,

  "context": {
    "summary": "The restoration workflow begins at the restore API.",

    "entry_points": [
      "api_restore"
    ],

    "functions": [
      {
        "symbol_id": "symbol_101",
        "name": "restore_file"
      },
      {
        "symbol_id": "symbol_102",
        "name": "decrypt_chunk"
      }
    ],

    "relationships": [
      {
        "source": "api_restore",
        "target": "restore_file",
        "type": "CALLS"
      }
    ]
  },

  "provenance": {
    "analysis_status": "complete",
    "source_revision": 125,
    "missing_context": []
  },

  "token_estimate": 2100,

  "expansion": {
    "available": [
      "control_flow",
      "data_flow",
      "source_code",
      "function_history"
    ]
  }
}
```

## 14.3 Context Expansion

Every context bundle should have an identifier.

AI can use that identifier to request additional information without repeating the entire initial query.

Example:

```
{
  "context_id": "ctx_1001",
  "expand": [
    {
      "symbol_id": "symbol_101",
      "include": [
        "control_flow",
        "data_flow",
        "source_code"
      ]
    }
  ]
}
```

Context IDs must be revision-bound and scoped to the relevant project and user permissions.

---

# 15. Storage Architecture and Disk Management

Storage growth is a major risk because the product maintains both code intelligence and historical analysis.

A full graph copy for every revision is not acceptable.

## 15.1 Recommended Storage Components

| Component              | Responsibility                    |
| ---------------------- | --------------------------------- |
| Current graph database | Current symbols and relationships |
| History database       | Revisions, deltas and snapshots   |
| Source cache           | Content-addressed source versions |
| Search index           | Symbol and text search            |
| Analysis cache         | Reusable AST, CFG and summaries   |
| Runtime trace store    | Optional execution observations   |

## 15.2 Technology Selection

| Component              | Initial recommendation                          |
| ---------------------- | ----------------------------------------------- |
| Core engine            | Rust                                            |
| Local database         | SQLite                                          |
| Search index           | Tantivy                                         |
| Source storage         | Content-addressed filesystem                    |
| Graph computation      | Rust structures / petgraph                      |
| Python bindings        | PyO3                                            |
| Editor integration     | VS Code extension and LSP-style synchronization |
| Remote source history  | GitHub, GitLab or local Git                     |
| Optional remote backup | Encrypted object storage                        |

SQLite is suitable for an initial local deployment. It does not eliminate concurrency problems automatically; use explicit transaction boundaries, bounded connection pools and an appropriate writer architecture.

For multi-user centralized deployments, evaluate PostgreSQL.

## 15.3 Content-Addressed Storage

Store source content using a cryptographic hash.

```
source_cache/
    sha256/
        ab/
            ab123456...
        cd/
            cd123456...
```

When the same source content appears in multiple revisions, store it once and reference the hash.

Use a database reference count or equivalent reachability mechanism to determine whether cached content is still needed.

## 15.4 Snapshot and Delta Storage

Recommended policy:

- Save graph changes as compact deltas.
- Create checkpoints periodically.
- Create checkpoints when delta size exceeds a threshold.
- Use immutable revision records.
- Retain Git commit mappings.
- Compact historical deltas.
- Remove expired transient editor states.

A starting checkpoint policy could be every 50–100 durable graph revisions, but this must be adjusted based on graph size, delta volume and historical query latency.

## 15.5 Storage Quota

Provide a user-configurable project storage quota.

Illustrative 5 GB allocation:

| Component                  | Allocation |
| -------------------------- | ---------- |
| Current graph and analysis | 2 GB       |
| Historical data            | 1 GB       |
| Source cache               | 800 MB     |
| Search index               | 500 MB     |
| Temporary reserve          | 700 MB     |
| Total                      | 5 GB       |

These are planning allocations, not measured storage guarantees.

## 15.6 Storage Management Policies

Implement:

- Hard storage quota.
- Configurable retention periods.
- Automatic cache eviction.
- Delta compaction.
- Unreferenced blob cleanup.
- Search-index rebuild.
- Historical snapshot cleanup.
- Temporary-file cleanup.
- Storage usage reporting.

Never silently delete original source files or Git history.

If historical derived data is pruned, clearly indicate which revisions can no longer be reconstructed from CodeGraph's own stored data.

---

# 16. Real-World Engineering Problems and Solutions

This section identifies issues expected in actual repositories and the required handling strategy.

## 16.1 Dynamic Function Calls

**Problem**

Python and JavaScript allow dynamic invocation.

Examples:

```
getattr(service, method_name)()
```

```
callback = registry[event_name]
callback(data)
```

A static analyzer may not know which function will execute.

**Solution**

- Resolve direct calls statically.
- Track registries and callback assignments.
- Analyze constant strings and known references.
- Use type information where available.
- Represent unresolved targets explicitly.
- Optionally collect runtime traces.

Never report a possible target as a confirmed call.

## 16.2 Reflection and Monkey Patching

**Problem**

Runtime code can replace methods or modify classes.

Static call graphs can become outdated or incomplete.

**Solution**

- Detect common reflection patterns.
- Mark affected symbols as dynamically modified.
- Maintain separate static and runtime relationship types.
- Invalidate relevant analysis when dynamic registrations change.

## 16.3 Decorators and Metaprogramming

**Problem**

Decorators may wrap functions, alter signatures and change execution behavior.

**Solution**

Track:

- Original function.
- Decorator function.
- Wrapped function.
- Registration side effects.
- Resolved callable identity.

Preserve both source-level and effective callable relationships where possible.

## 16.4 Dependency Injection

**Problem**

A function may receive an object whose implementation is selected at runtime.

**Solution**

Track:

- Constructor injection.
- Factory functions.
- Interface or protocol implementation.
- Configuration-based provider selection.
- Known dependency bindings.

If implementation resolution is incomplete, report the possible implementation set.

## 16.5 Asynchronous and Concurrent Execution

**Problem**

Traditional sequential call graphs cannot adequately represent:

- Threads.
- Processes.
- Async tasks.
- Futures.
- Event callbacks.
- Queues.
- Named pipes.
- Inter-process communication.

**Solution**

Add execution relationship types:

- `SPAWNS_THREAD`
- `SPAWNS_PROCESS`
- `CREATES_TASK`
- `SENDS_MESSAGE`
- `RECEIVES_MESSAGE`
- `WAITS_FOR`
- `PUBLISHES_EVENT`
- `SUBSCRIBES_TO`

Represent asynchronous execution separately from ordinary direct calls.

Do not assume that execution order between concurrent operations is deterministic.

## 16.6 Exception Handling

**Problem**

A function may contain multiple exception paths, finally blocks and propagated exceptions.

**Solution**

Build explicit exception edges in CFG.

Track:

- Exception origin.
- Exception type, where resolvable.
- Catching handler.
- Propagation path.
- Cleanup behavior.

## 16.7 Large Functions

**Problem**

Some functions contain thousands of lines and multiple logical operations.

Returning the complete function consumes unnecessary context.

**Solution**

Create internal code regions or basic blocks.

Support retrieval of:

- Function overview.
- Individual execution blocks.
- Relevant branches.
- Specific line ranges.
- Complete source on demand.

Never lose the relationship between a code block and its parent function.

## 16.8 Dynamic Imports and Plugin Systems

**Problem**

Applications may load modules through configuration, import hooks or plugin discovery.

**Solution**

Track:

- Static imports.
- Conditional imports.
- Dynamic import expressions.
- Plugin registries.
- Entry-point metadata.
- Configuration-controlled module selection.

Unknown modules should be reported as unresolved dependencies.

## 16.9 Generated Source and Build Artifacts

**Problem**

Generated files may duplicate source information or create large indexes.

**Solution**

- Detect generated directories and files.
- Support configurable exclusion rules.
- Index generated source only when required.
- Associate generated files with their generators where possible.
- Avoid treating build outputs as independent source-of-truth files.

## 16.10 Stale Analysis

**Problem**

An AI assistant may receive graph data generated before a source file was modified.

**Solution**

Every context result must include:

- Graph revision.
- Relevant document versions.
- Content hashes.
- Analysis status.
- Pending-change indicators.

Never label partially updated analysis as complete.

## 16.11 Renamed and Moved Symbols

**Problem**

A function may move to another file or change its name.

A simple path-based ID would incorrectly treat it as deleted and recreated.

**Solution**

Use symbol lineage detection based on:

- Previous identity.
- Signature similarity.
- AST structure.
- Content similarity.
- Call relationships.
- File movement.

Record confidence for inferred rename relationships.

## 16.12 Storage Explosion

**Problem**

Frequent changes generate many historical graph versions.

**Solution**

- Content-addressed source storage.
- Delta-based graph history.
- Periodic snapshots.
- Cache eviction.
- Configurable retention.
- Compact binary records.
- Deduplication.
- Rebuildable derived data.

## 16.13 Concurrent Database Writes

**Problem**

Multiple editor events, analyzers and MCP queries can access the same local database.

**Solution**

- Use bounded write concurrency.
- Batch graph updates.
- Separate read and write responsibilities.
- Use short transactions.
- Publish completed graph revisions atomically.
- Avoid exposing partially committed revisions.

## 16.14 Incomplete Type Information

**Problem**

Dynamic languages may not provide sufficient information to resolve variable and function types.

**Solution**

Combine:

- AST information.
- Type annotations.
- Type inference.
- Framework-specific rules.
- Optional external type checkers.
- Runtime observations.

Always distinguish declared, inferred and unknown types.

## 16.15 AI Hallucination From Incorrect Summaries

**Problem**

A generated function summary might incorrectly describe behavior.

**Solution**

- Keep generated summaries separate from source facts.
- Attach evidence to factual claims.
- Prefer exact source and graph relationships over summaries.
- Validate summaries against the current revision.
- Regenerate stale summaries.
- Expose confidence and uncertainty.

## 16.16 Token Budget Exceeded

**Problem**

A graph traversal may return too many connected functions.

**Solution**

- Limit traversal depth.
- Rank relationships.
- Limit source excerpts.
- Deduplicate repeated information.
- Prioritize direct dependencies.
- Return expansion handles for omitted information.

## 16.17 Branches and Merge Conflicts

**Problem**

Different Git branches can contain different implementations of the same function.

**Solution**

Treat each branch and commit as a separate revision lineage.

Support:

- Branch identity.
- Commit identity.
- Merge-base comparisons.
- Branch-specific graph snapshots.
- Revision-specific source retrieval.

Do not combine relationships from different branches into one supposedly authoritative graph.

---

# 17. Real-World Example: Backup Software Analysis

The system should be validated against an actual complex application, not only small example repositories.

Consider a backup and restoration application.

Its architecture may contain:

```
Flask API
   |
   v
Backup Job Scheduler
   |
   v
Backup Service
   |
   +------> File Scanner
   |
   +------> Chunk Processor
   |
   +------> Compression
   |
   +------> Encryption
   |
   +------> Storage Provider
                 |
       +---------+---------+
       |         |         |
      NAS       S3       Azure
```

The restoration workflow may be:

```
Restore API
    |
    v
Restore Service
    |
    v
Read Backup Metadata
    |
    v
Retrieve Backup Chunks
    |
    v
Download Chunk
    |
    v
Decompress / Decrypt
    |
    v
Write Destination File
    |
    v
Update Restore Status
```

The graph should capture the actual implementation, including conditional provider selection and error handling.

## 17.1 Example Real-World Questions

The system should answer:

**Question 1:** Which functions execute during restoration?

Expected result:

- API endpoint.
- Service functions.
- Chunk retrieval.
- Storage provider calls.
- Encryption and decompression.
- Destination writing.

**Question 2:** Which database tables are involved in restoration?

Expected result:

- Models and tables accessed.
- Query locations.
- Read/write operations.
- Relevant transactions.

**Question 3:** What happens if decryption fails?

Expected result:

- Exact CFG exception path.
- Relevant exception handlers.
- Error propagation.
- Restore status updates.
- Related cleanup operations.

**Question 4:** Which functions are affected if the chunk-size configuration changes?

Expected result:

- Direct configuration consumers.
- Indirect parameter propagation.
- Chunk-processing functions.
- Related tests.
- Potentially affected workflows.

**Question 5:** What changed between two revisions?

Expected result:

- Modified functions.
- Changed signatures.
- Added or removed calls.
- CFG differences.
- DFG differences.
- Potentially affected callers and tests.

These questions form an initial validation suite.

---

# 18. Real-Time Editor Synchronization

CodeGraph must support unsaved editor changes.

## 18.1 Event Model

Recommended events:

```
DocumentOpened
DocumentChanged
DocumentSaved
GitCommitCreated
GitBranchChanged
GitCheckout
AnalysisStarted
AnalysisCompleted
SymbolAdded
SymbolUpdated
SymbolRemoved
GraphSnapshotCreated
```

Example document event:

```
{
  "event_type": "DocumentChanged",
  "project_id": "project_001",
  "file": "apna/restore_service.py",
  "document_version": 42,
  "changes": [
    {
      "start_line": 145,
      "end_line": 150,
      "change_type": "modified"
    }
  ]
}
```

## 18.2 Incremental Processing

For every edit:

1. Receive document change.
2. Update the incremental syntax tree.
3. Identify changed source regions.
4. Identify affected symbols.
5. Recompute affected symbol metadata.
6. Recompute CFG and DFG where necessary.
7. Invalidate dependent graph information.
8. Publish a new complete graph revision when consistency requirements are met.

Use Tree-sitter incremental parsing as the syntax foundation.

Tree-sitter does not independently provide complete semantic resolution, call graphs or data-flow analysis. Those must be implemented in additional analyzer modules.

## 18.3 Analysis Freshness

Expose explicit statuses:

- `PENDING`
- `SYNTAX_UPDATED`
- `SEMANTIC_ANALYSIS_PENDING`
- `PARTIAL`
- `COMPLETE`
- `FAILED`

The AI context engine must report these statuses.

---

# 19. Security and Privacy

CodeGraph analyzes potentially sensitive proprietary source code.

Security must be part of the architecture.

## 19.1 Local-First Operation

Default operation should not require uploading source code to a remote server.

## 19.2 MCP Security

- Read-only tools by default.
- Project-level authorization.
- Explicit tool permissions.
- Authentication for remote MCP.
- Request validation.
- Rate limiting.
- Audit logging.
- Path traversal protection.
- Sensitive-data redaction.

## 19.3 Source-Code Privacy

- Never transmit source code to cloud storage without consent.
- Encrypt remote backups.
- Use scoped credentials.
- Support complete project-data deletion.
- Avoid storing secrets in context summaries.
- Exclude credentials and private keys from indexing.

## 19.4 Safe Analysis

Indexing must not execute arbitrary project code.

Projects should be treated as untrusted input.

Runtime tracing, if enabled, should run through a separate controlled mechanism with explicit user authorization.

---

# 20. Performance and Scalability

The engine must be designed for large repositories.

## 20.1 Performance Requirements

Initial engineering targets, to be validated through benchmarking:

| Operation                          | Proposed target |
| ---------------------------------- | --------------- |
| Cached symbol lookup               | Under 50 ms     |
| Typical function-context retrieval | Under 100 ms    |
| Small-file incremental parsing     | Under 100 ms    |
| Context bundle generation          | Under 500 ms    |
| Graph query                        | Under 200 ms    |
| Small edit propagation             | Under 1 second  |

These are design targets, not guaranteed performance figures.

Performance should be measured on representative hardware and repositories.

## 20.2 Optimization Strategies

- Incremental parsing.
- Content hashing.
- Stable symbol IDs.
- Compact graph identifiers.
- Lazy source retrieval.
- Bounded graph traversal.
- Batched database operations.
- Search indexing.
- Cached summaries.
- Parallel analysis of independent files.
- Incremental invalidation.
- Memory-bounded graph loading.

## 20.3 Benchmark Metrics

Track:

- Initial indexing time.
- Incremental indexing time.
- CPU consumption.
- Peak memory.
- Disk usage.
- Database size.
- Graph traversal latency.
- Context retrieval latency.
- MCP response size.
- Token consumption.
- Symbol resolution accuracy.
- CFG correctness.
- DFG correctness.
- Historical reconstruction time.

---

# 21. Proposed Rust Module Architecture

The Rust engine should be modular.

```
codegraph/
│
├── crates/
│   │
│   ├── codegraph-core/
│   │   ├── ids.rs
│   │   ├── revisions.rs
│   │   └── errors.rs
│   │
│   ├── codegraph-parser/
│   │   ├── parser.rs
│   │   ├── incremental.rs
│   │   └── language_registry.rs
│   │
│   ├── codegraph-semantic/
│   │   ├── symbols.rs
│   │   ├── scopes.rs
│   │   ├── references.rs
│   │   └── resolution.rs
│   │
│   ├── codegraph-control-flow/
│   │   ├── cfg.rs
│   │   ├── branches.rs
│   │   ├── loops.rs
│   │   └── exceptions.rs
│   │
│   ├── codegraph-data-flow/
│   │   ├── dfg.rs
│   │   ├── variables.rs
│   │   └── propagation.rs
│   │
│   ├── codegraph-dependency/
│   │   ├── calls.rs
│   │   ├── imports.rs
│   │   └── dependencies.rs
│   │
│   ├── codegraph-history/
│   │   ├── revisions.rs
│   │   ├── snapshots.rs
│   │   └── graph_diff.rs
│   │
│   ├── codegraph-impact/
│   │   ├── impact.rs
│   │   └── affected_tests.rs
│   │
│   ├── codegraph-storage/
│   │   ├── database.rs
│   │   ├── source_cache.rs
│   │   ├── compaction.rs
│   │   └── quota.rs
│   │
│   ├── codegraph-context/
│   │   ├── schema.rs
│   │   ├── builder.rs
│   │   ├── ranking.rs
│   │   └── token_budget.rs
│   │
│   ├── codegraph-runtime/
│   │   ├── file_watcher.rs
│   │   ├── event_processor.rs
│   │   └── scheduler.rs
│   │
│   └── codegraph-python/
│       └── bindings.rs
│
└── apps/
    ├── codegraph-mcp/
    └── codegraph-cli/
```

The architecture should keep parsing, analysis, persistence and context generation independent.

---

# 22. Technology Recommendations

| Technology                          | Purpose                     |
| ----------------------------------- | --------------------------- |
| Rust                                | Core processing             |
| Tree-sitter                         | Incremental parsing         |
| Rayon                               | Parallel processing         |
| petgraph or custom graph structures | Graph operations            |
| Serde                               | Serialization               |
| SQLite                              | Local persistence           |
| Tantivy                             | Full-text and symbol search |
| PyO3                                | Python bindings             |
| maturin                             | Python package building     |
| notify                              | Filesystem event monitoring |
| VS Code API                         | Editor integration          |
| MCP SDK                             | AI tool integration         |
| React                               | Developer interface         |
| Cytoscape.js                        | Graph visualization         |

Do not introduce a distributed graph database, message broker or vector database in the initial version without evidence that the simpler architecture is insufficient.

---

# 23. Implementation Roadmap

Implementation should prioritize correctness and data contracts before interface development.

## Phase 1: Context Schema and Core Identity

Deliverables:

- Context Schema v1.0.
- Project and file representation.
- Symbol identity.
- Function and class metadata.
- Source evidence.
- Revision metadata.
- JSON serialization.

Acceptance criteria:

- Correct symbol identification.
- Correct file and line mapping.
- Stable identity across unchanged revisions.
- Valid schema output.

## Phase 2: Parser and Semantic Analysis

Deliverables:

- Python parser.
- JavaScript parser.
- Symbol extraction.
- Scope analysis.
- Import resolution.
- Reference analysis.
- Initial call graph.

Acceptance criteria:

- Correct function extraction.
- Correct class extraction.
- Resolved direct function calls.
- Explicit unresolved references.

## Phase 3: CFG and DFG

Deliverables:

- CFG generation.
- Branch and loop modeling.
- Exception-flow analysis.
- Variable definitions and uses.
- Data-flow propagation.
- Cross-function parameter mapping.

Acceptance criteria:

- Correct basic block construction.
- Correct branch and loop edges.
- Valid data dependencies.
- Explicit unsupported or uncertain cases.

## Phase 4: Storage and Historical Revisions

Deliverables:

- SQLite schema.
- Source content-addressed storage.
- Graph snapshots.
- Graph deltas.
- Revision reconstruction.
- Storage quota manager.
- Compaction.

Acceptance criteria:

- Historical reconstruction.
- No unnecessary duplicate source storage.
- Consistent graph revision reads.
- Storage quota enforcement.

## Phase 5: Incremental Editor Synchronization

Deliverables:

- File watcher.
- Editor document synchronization.
- Document version management.
- Incremental parser updates.
- Dependency invalidation.
- Analysis status reporting.

Acceptance criteria:

- Unsaved changes reflected in analysis.
- No full-repository rebuild for ordinary edits.
- No stale graph presented as complete.

## Phase 6: Context Retrieval Engine

Deliverables:

- Symbol search.
- Graph traversal.
- Context ranking.
- Token budget management.
- Context bundles.
- Context expansion.
- Source evidence retrieval.

Acceptance criteria:

- Relevant functions retrieved for representative questions.
- Context budget respected.
- Source evidence available.
- Incomplete context reported.

## Phase 7: MCP and Python SDK

Deliverables:

- Python package.
- MCP server.
- MCP tools.
- Project initialization.
- Query APIs.
- Revision-aware responses.

Acceptance criteria:

- AI clients can discover tools.
- Tools return structured results.
- Project isolation works.
- Read-only operation is the default.

## Phase 8: Impact Analysis and Developer Interface

Deliverables:

- Historical comparisons.
- Change impact analysis.
- Affected tests.
- Graph visualization.
- Context inspector.
- Storage monitoring.
- Analysis freshness interface.

Acceptance criteria:

- Changes can be traced through dependencies.
- Potential impacts are distinguishable from confirmed impacts.
- Developers can inspect exactly what AI receives.

---

# 24. Testing and Validation Strategy

The system must be validated against real code, not only synthetic examples.

## 24.1 Test Categories

**Parser tests**

- Functions.
- Classes.
- Decorators.
- Generators.
- Async functions.
- Nested functions.
- Dynamic imports.

**Semantic tests**

- Direct calls.
- Imported calls.
- Method overrides.
- Inheritance.
- Closures.
- Dynamic dispatch.

**CFG tests**

- If/else.
- Nested conditions.
- Loops.
- Exceptions.
- Finally blocks.
- Returns.
- Break and continue.

**DFG tests**

- Assignments.
- Reassignments.
- Parameter propagation.
- Return-value propagation.
- Mutation.
- Branch-dependent values.

**History tests**

- Function modification.
- Function rename.
- File move.
- Branch checkout.
- Merge.
- Historical reconstruction.

**Storage tests**

- Quota enforcement.
- Deduplication.
- Compaction.
- Recovery after interruption.
- Database corruption handling.
- Concurrent readers and writers.

**MCP tests**

- Tool discovery.
- Context generation.
- Context expansion.
- Revision consistency.
- Authorization.
- Token budget enforcement.

## 24.2 Ground-Truth Validation

For selected repository workflows, manually establish the correct:

- Call relationships.
- Execution paths.
- Data transformations.
- Database operations.
- Dependencies.
- Historical changes.

Compare CodeGraph output against that ground truth.

Measure precision and recall for relationships, CFG correctness, DFG correctness, context retrieval relevance and source-evidence accuracy.

---

# 25. Final Architecture Decisions

The following architecture is recommended for the initial product.

| Area                    | Decision                                  |
| ----------------------- | ----------------------------------------- |
| Core                    | Rust                                      |
| Primary interchange     | Versioned JSON                            |
| Internal representation | Typed Rust models                         |
| Graph representation    | Typed nodes and edges                     |
| Source authority        | User's original repository                |
| History                 | Git history plus CodeGraph revisions      |
| Local database          | SQLite                                    |
| Source deduplication    | Content-addressed storage                 |
| Historical storage      | Snapshots and deltas                      |
| Editor support          | VS Code first                             |
| Semantic analysis       | Static analysis with explicit uncertainty |
| Runtime analysis        | Optional                                  |
| Python integration      | PyO3                                      |
| AI integration          | MCP                                       |
| Context strategy        | Progressive retrieval                     |
| Storage policy          | Configurable quota and retention          |
| Security                | Local-first and read-only MCP by default  |

---

# 26. Conclusion

CodeGraph should not be designed as merely a source-code search engine or a function dependency visualizer.

Its actual purpose is to maintain a structured, revision-aware understanding of an evolving software system.

The most important architectural components are:

1. A standardized context schema.
2. Accurate source and symbol identity.
3. Semantic analysis.
4. Control-flow and data-flow representation.
5. Typed software relationships.
6. Historical revision management.
7. Incremental processing.
8. Storage lifecycle management.
9. Context retrieval and token optimization.
10. MCP integration.

The quality of AI responses will depend on the accuracy of the underlying representation.

A smaller but accurate context is more valuable than a large context containing incomplete or incorrect relationships.

**Recommended first engineering milestone:** implement Context Schema v1.0, project/file/function records, stable symbol identities, evidence metadata and revision references. Validate those structures against a real Python application before implementing the complete graph and historical analysis pipeline.

This establishes the data contract that every subsequent component must follow.

Recommended next step: turn this architecture into an implementation-ready technical specification with the actual SQLite DDL, Rust structs, JSON Schema files, MCP tool input/output contracts and storage lifecycle algorithms. That will make it directly usable as the development blueprint.