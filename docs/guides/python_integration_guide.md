# Tarkik Python SDK: Developer & Integration Guide

**Package:** `tarkik`  
**Native Engine:** `crates/tarkik-python` (PyO3 0.22+)  
**Python Compatibility:** Python 3.10 – 3.14+ (Full PEP 703 Free-Threaded Support)  
**Type Stubs:** PEP 561 / PEP 695 (`tarkik.pyi`)  

---

## 1. Overview

The `tarkik` Python package provides zero-overhead native bindings to the Tarkik Engine. Compiled as a native C-extension using PyO3, it allows Python developers, data scientists, and AI pipelines to query repositories as structural knowledge graphs.

### Key Capabilities
- **Direct In-Memory Access:** Query 20,000+ line repositories in milliseconds without spawning subprocesses.
- **Python 3.13 Free-Threaded (PEP 703):** Scales linearly across CPU cores without Global Interpreter Lock (GIL) contention.
- **Incremental Salsa Runtime:** Perform sub-millisecond in-memory syntax updates with early-cutoff support.
- **Full Type Safety:** Includes rich `.pyi` type stubs for full auto-completion and mypy/pyright type checking.

---

## 2. Installation & Packaging

### Option A: Pre-Built Binary Wheel (Recommended — No Cargo / Rust Required)
Install the pre-compiled `.whl` package directly into any Python 3.10–3.14 environment without installing Cargo, Rust, or C/C++ compilers:

```bash
# Linux
pip install dist/tarkik-0.1.0-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist/tarkik-0.1.0-cp313-cp313-win_amd64.whl
```

### Option B: Direct Shared Library (`tarkik.so` / `tarkik.pyd`)
You can drop the pre-compiled shared library file directly into your Python project root or `site-packages`:
- **Linux / macOS:** `tarkik.so`
- **Windows:** `tarkik.pyd`

Then simply `import tarkik` in your Python scripts.

### Option C: Building from Source (Maintainers / Contributors)
**Prerequisites:** Python 3.10+, Rust 1.80+, and optionally `maturin` (`pip install maturin`).

From the **repository root** (configured via root `pyproject.toml`):

```bash
# Direct install via pip
pip install .

# Or build a wheel via maturin (if installed)
maturin develop --release
maturin build --release --out dist

# Or build standalone wheel cleanly on Windows without installing maturin
.\scripts\build_release.ps1 -SkipBinaries
```

---

## 3. Quick Start Example

```python
import tarkik

# 1. Initialize Tarkik Engine on a target repository
engine = tarkik.TarkikEngine.open("D:/work/salon/backend/app")

# 2. Retrieve Level 1 Project Architecture Overview
overview = engine.overview()
print(f"Analyzed {overview.source_files_analyzed} files ({overview.total_lines_analyzed} lines)")
print(f"Graph nodes: {overview.graph_nodes}, Edges: {overview.graph_edges}")

# 3. Perform BM25 Multi-Signal Symbol Search
matches = engine.search_symbols("login OR authenticate", limit=5)
for sym in matches:
    print(f"[{sym.kind}] {sym.qualified_name} -> {sym.file_path}:{sym.start_line}")

# 4. Traverse Call Graph
edges = engine.get_call_graph("create_app", direction="callees", max_depth=2)
for edge in edges:
    print(f"Hop: {edge.source_name} -> {edge.target_name} ({edge.relationship}, {edge.confidence})")
```

---

## 4. Complete API Reference

### 4.1 Initializing the Engine

```python
engine = tarkik.TarkikEngine.open(
    repo_root: str,
    persist_db: str | None = None
) -> TarkikEngine
```
- `repo_root`: Absolute or relative path to the repository root.
- `persist_db`: Optional path to an on-disk SQLite database (e.g. `".tarkik/tarkik.db"`). If omitted, runs in high-speed RAM mode.

---

### 4.2 Progressive Context & LLM Token Budgeting

Assemble multi-tier context bundles strictly bounded by token budgets:

```python
bundle = engine.build_context(
    query="salon appointment slot scheduling",
    max_tokens=2000,
    max_depth=2
)

# Budget accounting
print(f"Tokens used: {bundle.budget.estimated_tokens_used} / {bundle.budget.max_tokens}")
print(f"Truncated: {bundle.budget.is_truncated}")

# Export directly to compact JSON for LLMs
json_payload = bundle.to_json(pretty=False)
```

---

### 4.3 Transitive Change Impact Analysis

Determine the blast radius and risk score of a proposed code modification before making changes:

```python
report = engine.analyze_impact(symbol_name="User", max_depth=3)

print(f"Target: {report.target_name} ({report.target_file})")
print(f"Severity: {report.severity}")        # 'Local', 'Subsystem', or 'Breaking'
print(f"Risk Score: {report.risk_score}/100") # Calibrated float 0.0 - 100.0
print(f"Dependent Files: {len(report.downstream_files)}")

# Recommended minimal test command
if report.recommended_test_command:
    print(f"Run tests: {report.recommended_test_command}")

# Inspect impacted downstream files
for f in report.downstream_files[:5]:
    print(f" - {f.file_path} ({f.impacted_symbols_count} symbols affected)")
```

---

### 4.4 File-Level Impact Analysis

```python
file_report = engine.analyze_file_impact("models/booking.py", max_depth=3)
print(f"Highest Severity: {file_report.max_severity}")
print(f"Max Risk: {file_report.max_risk_score}")
```

---

### 4.5 Sub-Millisecond Incremental Updates

Apply in-memory edits during interactive typing churn:

```python
# Modifying a function body triggers Salsa early-cutoff
report = engine.update_file(
    file_path="models/user.py",
    new_content=updated_python_source_code
)

print(f"Modified symbols: {report.modified_symbols}")
print(f"Early cutoff achieved: {report.early_cutoff}") # True if interface unchanged
print(f"Update latency: {report.duration_ms:.2f} ms")
```

---

### 4.6 Cryptographic Source Code Retrieval

```python
excerpt = engine.get_source_code(
    file_path="api/v1/endpoints/auth.py",
    start_line=320,
    end_line=348
)

print(f"BLAKE3 Hash: {excerpt.content_hash}")
print(f"Source:\n{excerpt.source}")
```

---

## 5. Python 3.13+ Free-Threaded (PEP 703) Parallelism

Tarkik Engine is built from the ground up for true multi-threaded parallel execution. Heavy operations (repository indexing, Tantivy searches, graph traversals, and SQLite transactions) release the Python GIL cooperatively via `py.allow_threads`.

```python
from concurrent.futures import ThreadPoolExecutor
import tarkik

engine = tarkik.TarkikEngine.open("D:/work/salon/backend/app")

queries = ["login", "booking", "salon", "payment", "invoice", "staff", "coupon", "review"]

def run_search(q):
    return engine.search_symbols(q, limit=10)

# Executes across all CPU cores simultaneously without GIL serialization
with ThreadPoolExecutor(max_workers=8) as executor:
    results = list(executor.map(run_search, queries))

for q, res in zip(queries, results):
    print(f"Query '{q}' returned {len(res)} symbols")
```

---

## 6. Pre-Commit / CI Automation Script Example

A complete script to enforce change impact policies in CI/CD pipelines:

```python
#!/usr/bin/env python3
"""CI check: Fail if PR introduces high-risk breaking changes without tests."""

import sys
import tarkik

def check_pr_impact(modified_files: list[str]):
    engine = tarkik.TarkikEngine.open(".")
    has_violation = False

    for path in modified_files:
        report = engine.analyze_file_impact(path, max_depth=3)
        print(f"File {path}: Severity={report.max_severity}, Risk={report.max_risk_score}")

        if report.max_severity == "breaking" and report.max_risk_score > 80.0:
            if not report.recommended_test_command:
                print(f"ERROR: {path} has Breaking impact with 0 linked tests!")
                has_violation = True

    if has_violation:
        sys.exit(1)
    print("Tarkik Impact Check: PASSED")

if __name__ == "__main__":
    check_pr_impact(["models/user.py"])
```

---

## 7. AI Agent Framework Integration & Parameter Tuning

`tarkik` is designed for seamless integration with Python AI agent frameworks (such as **LangChain**, **LlamaIndex**, and custom **ReAct** agent loops). Instead of building custom AST parsers or embedding full repositories into vector databases, you can expose native Tarkik methods directly as agent tools.

### 7.1 Parameter Tuning Strategy for LLMs

When wrapping `TarkikEngine` for LLM agents, apply these tuned parameters to avoid blowing token limits:

| Engine Method | Recommended Agent Parameter | LLM Token Budget | Rationale |
| :--- | :--- | :---: | :--- |
| `overview()` | *No arguments* | **~100 tokens** | Run once at agent bootstrap to provide repo size, file count, and SCC cycles. |
| `search_symbols()` | `limit=5` (not default 20) | **~200 tokens** | Restricts candidate list so agent context is not flooded with matches. |
| `build_context()` | `max_tokens=2000, max_depth=2` | **~1,500–2,000 tokens** | Strictly bounds context package to fit inside prompt limits alongside instructions. |
| `get_call_graph()` | `max_depth=2, direction="callees"` | **~300 tokens** | Prevents exponential fan-out in dense codebases while providing 2-hop causality. |
| `analyze_impact()` | `max_depth=3` | **~350 tokens** | Traces upstream callers and returns `recommended_test_command` before code changes. |

### 7.2 LangChain Custom Tool Integration Example

```python
from langchain.tools import tool
import tarkik

# Initialize engine once (persisted or in-memory)
engine = tarkik.TarkikEngine.open("D:/work/salon/backend/app")

@tool
def get_codebase_map() -> str:
    """Returns high-level architecture overview, total files, lines, and recursive cycles."""
    ov = engine.overview()
    return f"Codebase has {ov.source_files_analyzed} files ({ov.total_lines_analyzed} lines), {ov.graph_nodes} symbols."

@tool
def find_symbol_definitions(query: str) -> str:
    """Searches for functions, methods, or classes matching the query. Returns top 5 symbols with file paths."""
    matches = engine.search_symbols(query, limit=5)
    if not matches:
        return "No symbols found."
    return "\n".join(f"- [{s.kind}] {s.qualified_name} at {s.file_path}:{s.start_line}" for s in matches)

@tool
def inspect_function_flow(symbol_name: str) -> str:
    """Inspects a function's direct callers, callees, and docstring signature without reading full files."""
    try:
        ctx = engine.get_function_context(symbol_name)
        return (
            f"Symbol: {ctx.name} (File: {ctx.file_path}:{ctx.start_line}-{ctx.end_line})\n"
            f"Docstring: {ctx.docstring or 'None'}\n"
            f"Callers: {', '.join(ctx.callers) or 'None'}\n"
            f"Callees: {', '.join(ctx.callees) or 'None'}"
        )
    except Exception as e:
        return f"Error resolving symbol '{symbol_name}': {e}"

@tool
def verify_change_safety(symbol_name: str) -> str:
    """Checks transitive blast radius and returns minimal test suite command prior to editing code."""
    try:
        impact = engine.analyze_impact(symbol_name, max_depth=3)
        return (
            f"Severity: {impact.severity.upper()} | Risk Score: {impact.risk_score:.1f}/100.0\n"
            f"Transitive Callers: {len(impact.transitive_callers)}\n"
            f"Recommended Test Command: {impact.recommended_test_command or 'None'}"
        )
    except Exception as e:
        return f"Error analyzing impact for '{symbol_name}': {e}"

---

## 8. Deep Static Code & Memory Audit (`audit_code_quality`)

`TarkikEngine` exposes direct repository auditing with automatic health scoring ($0.0 \dots 100.0$) and 12 compiler optimization rules:

```python
import tarkik

engine = tarkik.TarkikEngine.open(".")

# 1. Execute static code & memory audit (GIL released during scan)
report = engine.audit_code_quality()

print(f"Health Score: {report.health_score:.1f} / 100.0")
print(f"Files: {report.files_analyzed}, Lines: {report.lines_analyzed} in {report.elapsed_ms:.2f}ms")
print(f"Category Findings: {dict(report.category_counts)}")

# 2. Inspect specific suggestions
for s in report.suggestions[:5]:
    print(f"[{s.severity}] {s.rule_id} ({s.file_path}:{s.start_line}): {s.issue}")
    print(f" -> Recommended Fix: {s.recommended_fix}")

# 3. Export structured JSON report
json_payload = report.to_json(pretty=True)
```

### Supported Diagnostic Rules

| Rule ID | Optimization Category | Description |
|---|---|---|
| `OPT001-ALLOC-IN-LOOP` | Memory Allocation | Repeated `Vec::new()`, `String::new()`, or `vec![]` in loop bodies. Recommends buffer hoisting and `.clear()`. |
| `OPT002-EXCESSIVE-CLONING` | Excessive Cloning | Redundant `.clone()` calls. Recommends borrowing (`&T`) or `Cow<'a, T>`. |
| `OPT003-UNNECESSARY-HEAP` | Heap Allocation | Primitive boxing via `Box::new()`. Recommends stack storage or `SmallVec`. |
| `OPT004-INDEXED-LOOP` | Slow Loops | Indexed loops (`0..v.len()`) causing bounds check overhead. Recommends direct iterator. |
| `OPT005-REPEATED-CALC` | Repeated Calculations | Redundant pure accessor expressions in scope. Recommends local binding. |
| `OPT006-PASS-BY-VALUE` | Excessive Copying | Function parameters taking `Vec<T>` or `String` by value. Recommends borrowed slices `&[T]` or `&str`. |
| `OPT007-POINTER-INDIRECTION` | Cache Locality | Nested pointer indirection (`Box<Box<T>>`). Recommends flattened data layouts. |
| `OPT008-DYNAMIC-DISPATCH` | Dynamic Dispatch | `dyn Trait` references. Recommends static dispatch via generics / `impl Trait`. |
| `OPT009-MUTEX-CONTENTION` | Excessive Synchronization | Exclusive `Mutex` on read-heavy structures. Recommends `RwLock` or `ArcSwap`. |
| `OPT010-MEM-LEAKS` | Memory Leaks | `Box::leak` or `mem::forget`. Recommends scoped RAII guards. |
| `OPT011-SLOW-FUNCTIONS` | Slow Functions | Recursive SCC cycles and high cyclomatic complexity. |
| `OPT012-MONOMORPHIZATION` | Code Generation | Over-generic functions without `#[inline]` thresholds. |

```


