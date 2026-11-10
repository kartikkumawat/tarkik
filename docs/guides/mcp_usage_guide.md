# CodeGraph MCP Server: Complete Integration & Tool Guide

**Binary:** `codegraph-mcp` / `codegraph-mcp.exe`  
**Crate:** `apps/codegraph-mcp`  
**Protocol:** Model Context Protocol (MCP) JSON-RPC 2.0 over `stdio`  
**Version:** 0.1.0  

---

## 1. Overview

`codegraph-mcp` implements the official **Model Context Protocol (MCP)** specification over standard input/output (`stdio`). It acts as a high-speed intelligence bridge between your local repository and AI coding assistants such as **Cursor**, **Claude Desktop**, **Windsurf**, and autonomous agents.

### Why MCP over Raw File Reading?
- **98.5% LLM Token Reduction:** Instead of forcing an AI assistant to read entire files into context, CodeGraph MCP returns precision symbol definitions, caller/callee graphs, and token-budgeted bundles.
- **Zero Hallucination:** All relationships (`CALLS`, `IMPORTS`, `INHERITS`) are backed by authoritative syntax trees and revision-aware BLAKE3 hashes.
- **Transitive Impact Safety:** AI agents can query the blast radius of a proposed edit before modifying any code.

---

## 2. Server Architecture & Connection Invariants

- **Standard I/O Transport:** Stdio handles line-delimited JSON-RPC 2.0 messages.
- **Diagnostic Logging Isolation:** All internal server logging (`tracing`) is strictly directed to `stderr`. `stdout` is reserved exclusively for valid JSON-RPC 2.0 frames.
- **High-Throughput 64 KB Buffering:** Stdio streams are wrapped in 64 KB `BufReader` and `BufWriter` instances, eliminating micro-syscall bottlenecks.
- **Connection Resilience:** The server loop gracefully handles `BrokenPipe`, `ConnectionReset`, and `EOF`, ensuring clean shutdown without hanging when a client disconnects.

---

## 3. Client Configuration (Cursor, Claude Desktop, Windsurf)

### Building the Server Binary
```bash
cargo build --release -p codegraph-mcp
# Binary located at: target/release/codegraph-mcp.exe (Windows) or target/release/codegraph-mcp (Linux/macOS)
```

### 3.1 Claude Desktop Configuration
Add the server entry to your `claude_desktop_config.json`:
- **Windows:** `%APPDATA%\Claude\claude_desktop_config.json`
- **macOS:** `~/Library/Application Support/Claude/claude_desktop_config.json`

```json
{
  "mcpServers": {
    "codegraph": {
      "command": "D:\\work\\codegraph-engine\\target\\release\\codegraph-mcp.exe",
      "args": [
        "D:\\work\\salon\\backend\\app",
        "--persist"
      ]
    }
  }
}
```

### 3.2 Cursor Configuration
In your project root, create or edit `.cursor/mcp.json`:

```json
{
  "mcpServers": {
    "codegraph": {
      "command": "D:\\work\\codegraph-engine\\target\\release\\codegraph-mcp.exe",
      "args": [
        "${workspaceFolder}",
        "--persist"
      ]
    }
  }
}
```

### 3.3 Windsurf Configuration
In `~/.codeium/windsurf/mcp_config.json`:

```json
{
  "mcpServers": {
    "codegraph": {
      "command": "/path/to/codegraph-engine/target/release/codegraph-mcp",
      "args": ["/path/to/my-project"]
    }
  }
}
```

---

## 4. Complete Tool Reference (11 Supported Tools)

### 1. `get_project_overview`
Returns high-level Level 1 architecture statistics, language breakdown, total lines, graph nodes, edges, and storage compression metrics.

- **Inputs:** None
- **Example Call:**
  ```json
  {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_project_overview", "arguments": {}}}
  ```
- **Example Response:**
  ```json
  {
    "total_files_discovered": 167,
    "source_files_analyzed": 123,
    "total_lines_analyzed": 26131,
    "total_symbols_indexed": 745,
    "graph_nodes": 745,
    "graph_edges": 1031,
    "confirmed_edges": 1005,
    "inferred_edges": 26,
    "recursive_cycles_count": 3,
    "storage_checkpoint": {
      "uncompressed_size_kb": "708.89 KB",
      "zstd_compressed_size_kb": "85.59 KB",
      "space_savings_percent": "88.0%"
    }
  }
  ```

---

### 2. `search_symbols`
Performs rapid symbol discovery supporting exact matching, substring queries, regular expressions, boolean `OR` / `AND` expressions, and docstring natural language searches.

- **Parameters:**
  - `query` *(string, required)*: Identifier, regex pattern, or boolean condition (e.g. `'save_.*snapshot'` or `'compress OR snapshot'`).
  - `kind` *(string, optional)*: Filter by symbol type (`function`, `method`, `class`, `struct`).
  - `is_regex` *(boolean, optional)*: Explicitly treat query as regular expression.
  - `search_docstrings` *(boolean, optional, default: true)*: Include docstrings and signatures in scoring.
  - `limit` *(integer, optional, default: 20)*: Maximum matches to return.
- **Example Call:**
  ```json
  {
    "name": "search_symbols",
    "arguments": {
      "query": "login OR auth",
      "kind": "function",
      "limit": 5
    }
  }
  ```

---

### 3. `get_file_context`
Returns Level 2 file structure, line count, language, declared symbols list, spans, and import dependencies.

- **Parameters:**
  - `file_path` *(string, required)*: Relative path from repository root (e.g. `'api/v1/endpoints/auth.py'`).
- **Example Call:**
  ```json
  {
    "name": "get_file_context",
    "arguments": {"file_path": "api/v1/endpoints/auth.py"}
  }
  ```

---

### 4. `get_function_context`
Returns Level 3 deep context for an individual symbol: signature, docstring, exact span, confidence, direct callers, and direct callees.

- **Parameters:**
  - `symbol_name` *(string, required)*: Unqualified or qualified symbol identifier (e.g. `'login'` or `'BookingIntervalTree.overlaps'`).
- **Example Call:**
  ```json
  {
    "name": "get_function_context",
    "arguments": {"symbol_name": "login"}
  }
  ```

---

### 5. `get_call_graph`
Traverses the directed Petgraph call graph returning multi-hop relationships up to a specified depth.

- **Parameters:**
  - `symbol_name` *(string, required)*: Root symbol to begin traversal.
  - `direction` *(string, default: "callees")*: `"callees"`, `"callers"`, or `"both"`.
  - `max_depth` *(integer, default: 2, range: 1..5)*: Traversal hop depth.
- **Example Call:**
  ```json
  {
    "name": "get_call_graph",
    "arguments": {
      "symbol_name": "create_app",
      "direction": "callees",
      "max_depth": 2
    }
  }
  ```

---

### 6. `get_dependencies`
Retrieves all outbound references, imported symbols, and dependent nodes invoked by a symbol.

- **Parameters:**
  - `symbol_name` *(string, required)*: Symbol identifier.
- **Example Call:**
  ```json
  {
    "name": "get_dependencies",
    "arguments": {"symbol_name": "BookingService"}
  }
  ```

---

### 7. `get_source_code`
Extracts line-bounded original source code protected by cryptographic BLAKE3 verification and path traversal barriers.

- **Parameters:**
  - `file_path` *(string, required)*: Relative path to source file.
  - `start_line` *(integer, optional)*: 1-indexed start line.
  - `end_line` *(integer, optional)*: 1-indexed end line.
- **Example Call:**
  ```json
  {
    "name": "get_source_code",
    "arguments": {
      "file_path": "api/v1/endpoints/auth.py",
      "start_line": 320,
      "end_line": 348
    }
  }
  ```

---

### 8. `build_context`
Assembles a progressive 5-tier context bundle strictly bounded by an LLM token budget.

- **Parameters:**
  - `query` *(string, required)*: Natural language task or topic (e.g. `'how does appointment scheduling work'`).
  - `max_tokens` *(integer, default: 4000, range: 50..16000)*: Hard token ceiling.
  - `max_depth` *(integer, default: 2)*: Call graph depth for context expansion.
- **Example Call:**
  ```json
  {
    "name": "build_context",
    "arguments": {
      "query": "salon booking interval tree slots",
      "max_tokens": 2000
    }
  }
  ```

---

### 9. `analyze_change_impact`
Performs transitive blast radius analysis for proposed modifications, calculating risk score ($0.0 \dots 100.0$), severity (`Local`, `Subsystem`, `Breaking`), dependent files, and minimal affected tests.

- **Parameters:**
  - `symbol_name` *(string, optional)*: Target symbol to evaluate.
  - `file_path` *(string, optional)*: Target file to evaluate.
  - `max_depth` *(integer, default: 5)*: Maximum reverse reachability depth.
- **Example Call:**
  ```json
  {
    "name": "analyze_change_impact",
    "arguments": {
      "symbol_name": "User",
      "max_depth": 3
    }
  }
  ```

---

### 10. `grep_source`
Executes multi-threaded regex or literal substring searches across analyzed files with line number coordinates.

- **Parameters:**
  - `pattern` *(string, required)*: Regex pattern or text.
  - `path_filter` *(string, optional)*: Substring path filter.
  - `case_sensitive` *(boolean, optional, default: false)*.
  - `max_matches` *(integer, optional, default: 50)*.

---

### 11. `get_analysis_status`
Returns freshness status, active Git/BLAKE3 revision hash, syntactic resolution rate percentage, and internal pipeline timings.
