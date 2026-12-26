# AI Agent Quickstart (Tarkik MCP)

Connect Cursor, Claude Code, Windsurf, VS Code / GitHub Copilot, Gemini CLI, Cline / Roo Code, Codex CLI, Zed, or custom MCP clients to Tarkik's local MCP server so your assistant fetches precise symbol context, call graphs, and blast-radius impact instead of reading entire source files.

---

## 1. Prerequisites

Make sure `tarkik-mcp` is installed and on your `PATH` (or note its absolute path).

- On Windows: e.g. `C:\Users\<you>\AppData\Local\Programs\tarkik\bin\tarkik-mcp.exe`
- On macOS / Linux: e.g. `~/.local/bin/tarkik-mcp`

Verify:
```bash
tarkik-mcp --version
```

> **Tip:** You can also use the embedded server via `tarkik mcp <repo> --persist`. Use `tarkik-mcp` if you want `--toolset compact` or `--print-manifest-hash`.

---

## 2. Client Setup

Each example launches `tarkik-mcp <repo> --persist` over stdio in **read-only mode** (13 standard tools). Replace `/path/to/your/repo` with your repository's absolute path.

### Cursor

Add an entry to `~/.cursor/mcp.json` (global) or `.cursor/mcp.json` (project):

```json
{
  "mcpServers": {
    "tarkik": {
      "command": "tarkik-mcp",
      "args": ["/path/to/your/repo", "--persist"]
    }
  }
}
```

Restart Cursor (or reload MCP servers in **Settings → MCP**) and verify `tarkik` shows as connected with 13 tools.

### Claude Code

Add Tarkik from your shell:

```bash
claude mcp add tarkik -- tarkik-mcp /path/to/your/repo --persist
```

Or check/configure it in your `.mcp.json` at the repo root:

```json
{
  "mcpServers": {
    "tarkik": {
      "command": "tarkik-mcp",
      "args": ["/path/to/your/repo", "--persist"]
    }
  }
}
```

### Windsurf

Add an entry to `~/.codeium/windsurf/mcp_config.json`:

```json
{
  "mcpServers": {
    "tarkik": {
      "command": "tarkik-mcp",
      "args": ["/path/to/your/repo", "--persist"]
    }
  }
}
```

Reload MCP servers in Windsurf (**Settings → Cascade → MCP**) to confirm `tarkik` is active.

### VS Code / GitHub Copilot

Add an entry to `.vscode/mcp.json` (workspace) or your user MCP config — note VS Code uses **`"servers"`** and `"type": "stdio"`:

```json
{
  "servers": {
    "tarkik": {
      "type": "stdio",
      "command": "tarkik-mcp",
      "args": ["/path/to/your/repo", "--persist"]
    }
  }
}
```

### Gemini CLI

Add an entry to `~/.gemini/settings.json` (or `.gemini/settings.json` in the repo):

```json
{
  "mcpServers": {
    "tarkik": {
      "command": "tarkik-mcp",
      "args": ["/path/to/your/repo", "--persist"]
    }
  }
}
```

### Cline / Roo Code

Open **MCP Servers → Configure MCP Servers** in Cline or Roo Code and add:

```json
{
  "mcpServers": {
    "tarkik": {
      "command": "tarkik-mcp",
      "args": ["/path/to/your/repo", "--persist"],
      "disabled": false
    }
  }
}
```

### OpenAI Codex CLI

Add an entry to `~/.codex/config.toml`:

```toml
[mcp_servers.tarkik]
command = "tarkik-mcp"
args = ["/path/to/your/repo", "--persist"]
```

### Zed

Add an entry under `context_servers` in Zed's `settings.json`:

```json
{
  "context_servers": {
    "tarkik": {
      "command": {
        "path": "tarkik-mcp",
        "args": ["/path/to/your/repo", "--persist"]
      }
    }
  }
}
```

### Optional Flags

- `--toolset compact` *(standalone `tarkik-mcp`)*: Reduces the advertised catalog from 13 tools to **3 read-only facade tools** (`tarkik_explore`, `tarkik_expand`, `tarkik_verify`) to save system-prompt tokens.
- `--allow-writes`: Opts in to the mutating `edit_lines` tool (or `tarkik_edit` in compact mode) for hash-guarded atomic line edits.
- `--storage-quota-mb <MB>`: Caps `.tarkik/` disk usage (default: `256` MiB).

---

## 3. Recommended Parameter Defaults

Keep responses small and focused to avoid crowding the model's context window:

| Tool | Recommended Defaults | Why |
| :--- | :--- | :--- |
| `get_project_overview` | `{}` | Call once per session (~100 tokens) to learn repo size, languages, and cycles. |
| `search_symbols` | `limit: 5`, explicit `kind` (e.g. `"function"`) | Default `limit` is `20` (max `100`). Keeping it at `5` avoids candidate bloat. |
| `get_function_context` | `symbol_name: "..."` | Returns signature, span, docstring, callers, and callees without opening the file. |
| `get_call_graph` | `direction: "callees"`, `max_depth: 2` | Max allowed is `5`; depths `1–2` prevent exponential fan-out in dense graphs. |
| `get_source_code` | Always pass `start_line` and `end_line` | Avoids pulling entire files into context. |
| `build_context` | `max_tokens: 2000`, `max_depth: 2` | Default `max_tokens` is `4000` (max `16000`). `2000` is usually enough for targeted tasks. |
| `grep_source` | `max_matches: 20`, plus `path_filter` | Default `max_matches` is `50` (max `200`). Scoping by path keeps matches sharp. |
| `analyze_change_impact` | `max_depth: 3` | Default is `5` (max `20`). Depth `3` catches key callers and affected tests quickly. |

---

## 4. The 4-Step Agent Workflow

Follow this loop before making code edits:

1. **Overview** — Call `get_project_overview` once to orient on languages, file count, symbols, and call-graph health.
2. **Symbol Discovery** — Call `search_symbols` with `limit: 5` (and `kind` when known) to locate the target symbol.
3. **Function Context** — Call `get_function_context` (and bounded `get_source_code` with `start_line`/`end_line` if you need implementation lines) to inspect signatures, callers, and callees.
4. **Pre-Edit Impact** — Call `analyze_change_impact` before editing to check blast radius, risk score, and the minimal test suite to run.

After editing, optionally run `verify_diff` for pre-commit AST security (`SEC-01..04`) and regression test discovery, or `export_handoff` when switching to a fresh context window.

---

## 5. Copy-Paste Agent Directives (`.cursorrules` / `CLAUDE.md`)

Paste this snippet into your repository's `.cursorrules` or `CLAUDE.md`:

```markdown
# Tarkik MCP Directives
- Do NOT read entire source files blindly when exploring or locating logic.
- Step 1 (Overview): Call `get_project_overview` once at the start of a task.
- Step 2 (Discovery): Call `search_symbols` with `limit: 5` and explicit `kind` when known.
- Step 3 (Context): Call `get_function_context` for signatures, callers, and callees; use `get_source_code` only with explicit `start_line` and `end_line`.
- Step 4 (Pre-Edit Impact): ALWAYS call `analyze_change_impact` (with `max_depth: 3`) before modifying a symbol or file.
- When assembling broader context, use `build_context` with `max_tokens: 2000` and `max_depth: 2`.
- After edits, run the recommended test command from impact analysis (and `verify_diff` if available).
```

### Compact Mode Directives (`--toolset compact`)

If you launch `tarkik-mcp <repo> --persist --toolset compact`, use this smaller directive snippet:

```markdown
# Tarkik MCP Directives (Compact Mode)
- Do NOT read entire source files blindly when exploring or locating logic.
- Step 1 (Overview): Call `tarkik_explore(mode="overview")` once at the start of a task.
- Step 2 (Discovery): Call `tarkik_explore(mode="search", query="...", limit=5)`.
- Step 3 (Context): Call `tarkik_expand(mode="symbol", symbol_name="...")` or `tarkik_expand(mode="source", file_path="...", start_line=1, end_line=60)`.
- Step 4 (Pre-Edit Impact): Call `tarkik_verify(mode="impact", symbol_name="...", max_depth=3)` before modifying code.
- After edits, run `tarkik_verify(mode="verify_diff")` to check AST security rules and regression tests.
```

### Custom Stdio MCP Clients (`structuredContent`)

Starting in `v0.2.3`, every successful `tools/call` response includes **both**:
- `result.content[0].text` — compact JSON string (backwards-compatible with older MCP clients), and
- `result.structuredContent` — native typed JSON object (no double `JSON.parse` needed in custom Python, Node, or Rust clients).

---

## 6. Worked Token-Reduction Example

Suppose you ask an agent: *"Before changing `save_snapshot`, explain what calls it and which tests I should run."*

- **Brute-force file reading (without Tarkik):**
  Opening the storage module, database implementation, CLI caller, MCP caller, and related test files easily consumes **25,000–75,000+ tokens** depending on repository size.
- **Tarkik 4-step workflow:**
  1. `get_project_overview()` → **~100 tokens**
  2. `search_symbols(query="save_snapshot", kind="method", limit=5)` → **~200 tokens**
  3. `get_function_context(symbol_name="StorageEngine::save_snapshot")` → **~250 tokens**
  4. `analyze_change_impact(symbol_name="save_snapshot", max_depth=3)` → **~350 tokens**
  - **Total: ~900 tokens** (with exact file paths, line spans, callers, risk score, and minimal test command) — typically a **95%–98%+ reduction** in input tokens.

*(Token counts are illustrative estimates and vary with symbol names, docstring length, and caller fan-out.)*

---

## 7. Troubleshooting & FAQ

### Windows PowerShell pipes fail with JSON parse error (`-32700`)
Current versions of `tarkik-mcp` strip a leading **UTF-8 BOM** (`\u{feff}`) on the first line of the stdio stream (in both sync and async modes), so PowerShell 5.1 piping a BOM-prefixed first request no longer triggers `-32700 Parse error`.

If you are running an older release (such as `v0.2.0` / `v0.2.1`) and see `-32700`:
- **Upgrade** to a newer `tarkik-mcp` release, or
- Send raw UTF-8 without BOM (e.g., via `cmd /c`, Python `subprocess`, or setting `[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)` in PowerShell).

*(Note: MCP clients such as Cursor, Claude Code, and Windsurf spawn the binary directly with raw UTF-8 stdio and are unaffected. A BOM on lines after line 1 is still rejected with `-32700`.)*

### `tarkik update` / `tarkik plugin install` fails with a signature verification error
Tarkik verifies downloaded release manifests (`SHA256SUMS.txt` + `.sig`) offline using its pinned Minisign Ed25519 public key (`RELEASE_PUBKEY` in `crates/tarkik-core/src/verify.rs`) and requires an exact `tarkik:v<version>` trusted comment.

- If you are running a **development build** or pointing at an **unsigned/unreleased** build where the release signing key does not match (or `.sig` is missing), verification intentionally fails to protect you from tampered downloads.
- **Fix:** Use an official signed release binary, or build from source locally with Cargo instead of running `tarkik update` against an unsigned artifact.
- **Upgrading from `v0.2.0` to `v0.2.3+`:** The Minisign signing keypair was rotated in `v0.2.3`. Older `v0.2.0` binaries embed the previous public key and intentionally refuse `v0.2.3`'s new signature (`"signature was created with a different key than the one provided"`). Perform a **one-time manual download/replace** from [Releases](https://github.com/kartikkumawat/tarkik/releases/tag/v0.2.3); subsequent updates from `v0.2.3+` will verify automatically.

### Why did a tool error return `isError: true` instead of JSON-RPC `-32602`?
Tarkik follows the MCP 2025-11-25 error classification:
- **JSON-RPC `-32602` (`Invalid params`)** (preserving request `id`) is returned for **unknown tool names** and malformed `tools/call` structure (missing `params`, missing `name`, or non-object `arguments`).
- **`CallToolResult` with `"isError": true`** (and a human-readable message in `content[0].text`) is returned for **tool-level failures**: input-schema validation errors (missing required arguments, wrong types, enum/range violations, unknown arguments rejected by `additionalProperties: false`), business-logic failures (e.g. calling `edit_lines`/`tarkik_edit` without `--allow-writes`), and execution failures.

This matches MCP client expectations so the model can see tool-level validation messages and correct its next call, while protocol-level misuse fails loudly as JSON-RPC errors.

### The server starts but Cursor / Claude Code shows 0 tools or hangs
- Make sure diagnostics are not mixed into stdout — `tarkik-mcp` always writes logs to **stderr** and reserves **stdout** strictly for JSON-RPC 2.0.
- Confirm the repository path passed to `tarkik-mcp` exists and is a directory; otherwise the process exits immediately on startup.
- On the first run against a large repo, wait for initial indexing to finish; subsequent runs with `--persist` reuse `.tarkik/tarkik.db`.
