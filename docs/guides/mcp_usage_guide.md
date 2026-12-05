# Tarkik MCP Server: Complete Integration & Tool Guide

**Binary:** `tarkik-mcp` / `tarkik-mcp.exe`  
**Crate:** `apps/tarkik-mcp`  
**Protocol:** Model Context Protocol (MCP) JSON-RPC 2.0 over `stdio`  
**Version:** 0.2.0  

> [!NOTE]
> For the full `v0.2.0` MCP tool catalog (`13` read-only tools + `edit_lines` via `--allow-writes`), `--print-manifest-hash`, `verify_diff` (`.tarkik/spec.toml` & `DYNAMIC_UNKNOWN`), and zero-trust path/secret/nonce defenses, see [Capabilities & Feature Reference](../capabilities_and_reference.md#5-ai-agent-mcp-server-tarkik-mcp).

---

## 1. Overview

`tarkik-mcp` implements the official **Model Context Protocol (MCP)** specification over standard input/output (`stdio`). It acts as a high-speed intelligence bridge between your local repository and AI coding assistants such as **Cursor**, **Claude Desktop**, **Windsurf**, and autonomous agents.

### Why MCP over Raw File Reading?
- **98.5% LLM Token Reduction:** Instead of forcing an AI assistant to read entire files into context, Tarkik MCP returns precision symbol definitions, caller/callee graphs, and token-budgeted bundles.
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

### Option A: Standalone Binary (Zero Cargo / Zero Rust Required)
Use the pre-compiled `tarkik-mcp` binary:
- **Linux / macOS:** Run `./scripts/install_local.sh` to install to `~/.local/bin/tarkik-mcp` (or `/usr/local/bin/tarkik-mcp`).
- **Windows:** Run `.\scripts\install_local.ps1` or point directly to `tarkik-mcp.exe`. It is statically linked (`+crt-static`) with zero external runtime or DLL dependencies.

### Option B: Building from Source (Contributors Only)
```bash
cargo build --release -p tarkik-mcp
# Binary located at target/release/tarkik-mcp (Linux/macOS) or target/release/tarkik-mcp.exe (Windows)
```

### 3.1 Claude Desktop Configuration
Add the server entry to your `claude_desktop_config.json`:
- **Linux:** `~/.config/Claude/claude_desktop_config.json`
- **macOS:** `~/Library/Application Support/Claude/claude_desktop_config.json`
- **Windows:** `%APPDATA%\Claude\claude_desktop_config.json`

#### Linux / macOS:
```json
{
  "mcpServers": {
    "tarkik": {
      "command": "/usr/local/bin/tarkik-mcp",
      "args": [
        "/path/to/your/project",
        "--persist"
      ]
    }
  }
}
```

#### Windows:
```json
{
  "mcpServers": {
    "tarkik": {
      "command": "C:\\Users\\YourUser\\AppData\\Local\\Programs\\tarkik\\bin\\tarkik-mcp.exe",
      "args": [
        "D:\\path\\to\\project",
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
    "tarkik": {
      "command": "tarkik-mcp",
      "args": [
        "${workspaceFolder}",
        "--persist"
      ]
    }
  }
}
```
```

### 3.3 Windsurf Configuration
In `~/.codeium/windsurf/mcp_config.json`:

```json
{
  "mcpServers": {
    "tarkik": {
      "command": "/path/to/tarkik/target/release/tarkik-mcp",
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

- **Inputs:** None
- **Example Call:**
  ```json
  {"name": "get_analysis_status", "arguments": {}}
  ```

---

## 5. AI Agent Optimization Guide & Parameter Tuning

Autonomous coding agents (Cursor, Claude Code, Windsurf, Devin, ReAct agents) operate under strict token budgets and cognitive context boundaries. When an AI agent is forced to read whole source files into its context window, two critical failures occur:
1. **Context Window Saturation & Cost:** Reading 5–10 large files consumes 40,000–80,000 tokens per interaction roundtrip, quickly exhausting rate limits and incurring massive API costs.
2. **"Lost in the Middle" Attention Degradation:** Large language models suffer sharp reasoning degradation when relevant logic is buried inside thousands of lines of boilerplate.

Tarkik Engine solves this by providing **hierarchical, progressive context retrieval (Levels 1–5)**. By tuning MCP parameters, agents can retrieve exact syntax definitions, caller/callee graphs, and blast-radius impact analysis in **under 1,500 tokens total**—a **98.5% token reduction**.

---

### 5.1 Parameter Optimization Matrix for AI Agents

The table below specifies the exact parameter settings recommended for autonomous AI agents to achieve optimal precision while minimizing token burn:

| Tool Name | Parameter | Default | Agent Optimized Value | Token Cost | Rationale & Anti-Pattern Warnings |
| :--- | :--- | :---: | :---: | :---: | :--- |
| `get_project_overview` | *None* | `{}` | `{}` | **~100 tokens** | **Always call first.** Gives instant comprehension of repository size, languages, architecture, and recursive cycles without reading any code files. |
| `search_symbols` | `query` | *Required* | Concise identifier or boolean | **~250 tokens** | Use boolean `OR` for synonyms (e.g. `"login OR auth"`). Avoid long conversational prompts. |
| | `limit` | `20` | **`5` to `8`** | Low | **Anti-Pattern:** Using default `20` dumps too many candidates into the context window. 5–8 high-confidence matches are ideal. |
| | `kind` | `None` | `"function"` \| `"class"` \| `"struct"` | Low | Always specify `kind` when looking for specific constructs to avoid matching unrelated identifiers. |
| | `search_docstrings` | `true` | **`true`** (concept) / **`false`** (symbol) | Low | Keep `true` for conceptual searches ("jwt token verification"); set `false` for exact symbol lookups to increase speed and precision. |
| `get_file_context` | `file_path` | *Required* | Relative path | **~200–500 tokens** | Returns structural declaration summary (classes, functions, line spans) without the raw source code body. Ideal for module orientation. |
| `get_function_context`| `symbol_name` | *Required* | Qualified name (e.g. `AuthService.login`) | **~250 tokens** | Delivers signature, docstring, line span, and direct callers/callees. Replaces reading the surrounding file. |
| `get_call_graph` | `direction` | `"callees"` | `"callees"` \| `"callers"` | **~300–600 tokens** | Use `"callees"` to understand execution flow; use `"callers"` to inspect incoming invocation paths. |
| | `max_depth` | `2` | **`1` to `2`** | Low | **Caution:** Setting `max_depth >= 4` on highly connected hubs can return hundreds of edges. Keep at `2` for local reasoning. |
| `get_dependencies` | `symbol_name` | *Required* | Symbol identifier | **~200 tokens** | Inspects outbound module imports and function calls. |
| `get_source_code` | `file_path` | *Required* | Relative path | **~100–400 tokens** | **Always supply `start_line` and `end_line`!** Never fetch full files. Extract only the lines identified via `get_function_context`. |
| | `start_line`, `end_line` | `None` | Exact span from Level 3 | Low | Restricting lines enforces cryptographic BLAKE3 verification and saves thousands of prompt tokens. |
| `build_context` | `query` | *Required* | Targeted task prompt | **~1,200–2,500 tokens** | Perfect for autonomous agents facing complex multi-file tasks. Generates a balanced 5-tier context pack. |
| | `max_tokens` | `4000` | **`1500` to `2500`** | Controlled | Set to `1500` for standard fixes; `2500` for architectural refactoring. Prevents prompt blowout. |
| | `max_depth` | `2` | **`2`** | Controlled | Depth 2 covers caller $\to$ target $\to$ callee relationships cleanly. |
| `analyze_change_impact`| `symbol_name` \| `file_path` | *Required* | Modified symbol | **~350 tokens** | **Mandatory before editing code.** Computes blast radius, severity (`Local`, `Subsystem`, `Breaking`), and minimal test command. |
| | `max_depth` | `5` | **`3` to `5`** | Low | Traces transitive callers up to 5 hops to catch cross-module breaking changes. |
| `grep_source` | `pattern` | *Required* | Exact string / regex | **~200–400 tokens** | Fallback for non-symbol text (error messages, config keys). Set `max_matches: 10` to avoid buffer overflows. |
| | `max_matches` | `50` | **`10` to `15`** | Low | Restricts result volume. |

---

### 5.2 Agent Operational Playbooks

#### Playbook 1: Repository Reconnaissance & Onboarding
*Objective:* Orient the AI assistant in an unfamiliar codebase with minimal token expenditure.

1. **Call `get_project_overview`:**
   ```json
   {"name": "get_project_overview", "arguments": {}}
   ```
   *Yields:* Total lines (e.g. 26,131 LOC), source files (123 files), active languages, recursive cycles (SCCs). Context cost: **~100 tokens**.
2. **Call `search_symbols`** to locate entrypoints:
   ```json
   {"name": "search_symbols", "arguments": {"query": "main OR create_app OR run", "kind": "function", "limit": 5}}
   ```
   *Yields:* Exact files and line coordinates of application bootstrap logic. Context cost: **~150 tokens**.

#### Playbook 2: Bug Investigation & Root-Cause Tracing
*Objective:* Pinpoint the root cause of an error or logic defect without blind searching.

1. **Locate suspect symbol:**
   ```json
   {"name": "search_symbols", "arguments": {"query": "authenticate_user", "limit": 3}}
   ```
2. **Inspect callers and callees:**
   ```json
   {"name": "get_function_context", "arguments": {"symbol_name": "authenticate_user"}}
   ```
   *Yields:* Exact callers, callees, and docstrings.
3. **Trace execution graph:**
   ```json
   {"name": "get_call_graph", "arguments": {"symbol_name": "authenticate_user", "direction": "callees", "max_depth": 2}}
   ```
4. **Fetch targeted source lines:**
   ```json
   {"name": "get_source_code", "arguments": {"file_path": "api/v1/auth.py", "start_line": 45, "end_line": 78}}
   ```
   *Total interaction cost:* **< 850 tokens** (compared to 35,000+ tokens if files were opened directly).

#### Playbook 3: Safe Refactoring & Pre-Flight Blast Radius Audit
*Objective:* Modify a shared function or type safely with zero unintended side effects.

1. **Before modifying any code**, analyze the blast radius:
   ```json
   {"name": "analyze_change_impact", "arguments": {"symbol_name": "StorageEngine::save_snapshot", "max_depth": 5}}
   ```
2. **Review impact report:**
   - **Severity:** If `breaking` or `subsystem`, proceed with extreme caution.
   - **Transitive Callers:** Note all upstream functions that must be updated.
   - **Recommended Test Command:** Extract the exact minimal test command to verify the change (e.g. `cargo test -p tarkik-storage test_snapshot_roundtrip`).
3. **Execute code edit.**
4. **Run recommended test suite** to confirm zero regressions.

---

### 5.3 Recommended System Prompt Rules for AI Coding Assistants

Copy and paste this directive block into your AI agent's configuration (e.g. `.cursorrules`, `CLAUDE.md`, `.windsurfrules`, or custom agent system prompt):

```markdown
# Tarkik AI Agent Directives

You have access to the Tarkik MCP server, which indexes this codebase into an authoritative, revision-aware knowledge graph.

## Mandatory Tool Usage Rules:
1. NEVER read entire source files blindly when searching for logic or symbols.
2. To explore or orient yourself: Call `get_project_overview` once first (< 150 tokens).
3. To find functions, classes, or types: Call `search_symbols` with `limit: 5-8` and explicit `kind` ('function', 'class', etc.).
4. To inspect a function's logic and dependencies: Call `get_function_context` (< 300 tokens) rather than opening the file.
5. To view implementation code: Always call `get_source_code` with explicit `start_line` and `end_line` obtained from `get_function_context`.
6. BEFORE refactoring or editing any symbol: ALWAYS call `analyze_change_impact` to assess blast radius, transitive callers, and obtain the recommended test command.
7. For complex multi-file feature development: Call `build_context` with `max_tokens: 2000` to receive a token-budgeted 5-tier context pack.
```

---

### 5.4 Edge Cases & Principle 5 "Unknown Remains Unknown"

- **`Unresolved` References:** If a symbol's confidence is `Unresolved`, Tarkik has authoritatively confirmed that the identifier belongs to an external dependency (e.g. standard library, PyPI, or Cargo dependency) or dynamic runtime evaluation. **Do not attempt to search for it in local project files.**
- **Strongly Connected Components (SCCs):** When `get_project_overview` reports `recursive_cycles_count > 0`, circular import dependencies exist in the repository. Exercise care when re-ordering module imports.
- **Path Canonicalization:** Always pass relative forward-slash paths (e.g. `crates/tarkik-storage/src/db.rs`). Tarkik automatically handles Windows backslash normalization internally.


