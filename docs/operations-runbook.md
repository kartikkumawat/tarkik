# Tarkik Engine - Production Operations Runbook

## 1. System Overview & Architecture Summary

Tarkik Engine is a high-performance code graph analysis engine written in pure Rust. It operates as both a developer CLI and a loopback HTTP/SSE inspection server (`tarkik-explorer`).

### Core Runtime Components:
- **TCP Acceptor Thread:** Accepts loopback connections non-blockingly and submits streams to a bounded 256-slot channel.
- **Worker Thread Pool:** 4 worker threads handling HTTP requests, compression (gzip), and JSON serialization.
- **FS Watcher Thread:** Real-time incremental file changes watcher debounced at 120ms/180ms.
- **Rayon Thread Pool:** CPU-bound parallel parsing (capped at 4 threads).
- **In-Memory Graph:** Petgraph-backed call graph and Tantivy search index.

---

## 2. Standard Operational Commands

### Check Service Health
```bash
curl -f -s http://127.0.0.1:8080/health | jq .
```
Expected output: `"is_alive": true, "is_ready": true` with HTTP status `200 OK`.

### Inspect Real-Time Metrics
```bash
curl -f -s http://127.0.0.1:8080/metrics | jq .
```

### Trigger Standalone Code Health Audit
```bash
tarkik audit .
```
Evaluates static code health, allocation-in-loops count, cyclomatic complexity, and documentation completeness. Target Code Health Score: $\ge 90.0 / 100.0$.

---

## 3. Incident Triage & Troubleshooting Guide

### Incident 1: Resident Memory Exceeds 200 MB

#### Symptoms:
Container RSS climbs steadily above 200 MB during long-running sessions.

#### Possible Causes:
1. **Unbounded Workflow Cache:** The query cache accumulated excessive entries without eviction.
2. **AST Memory Leakage:** Parsed `tree_sitter::Tree` or `SemanticFileSummary` retained after graph construction.

#### Remediation:
1. Query `/metrics` to check `cache_hits` and `cache_misses`.
2. Verify that the LRU/half-eviction rule in `ExplorerEngine` is triggering (cap 256 entries).
3. Confirm that `entry.semantic` and `entry.tree` are set to `None` after `rebuild_derived_store`.
4. If necessary, trigger an incremental reload by touching any tracked source file or restarting the process.

---

### Incident 2: "Explorer HTTP queue saturated; dropping connection"

#### Symptoms:
`WARN` logs stating the request queue is saturated. Upstream clients receive connection resets or 503 errors.

#### Possible Causes:
Burst of simultaneous client requests exceeding `REQUEST_QUEUE_CAPACITY` (256) while workers are occupied by heavy export operations (`/api/export-md` or full project workflows).

#### Remediation:
1. Verify whether client scripts or browser extensions are hammering the API concurrently.
2. Ensure long-running exports use streaming or client-side caching.
3. For multi-tenant or multi-client environments, deploy an Nginx or Envoy reverse proxy in front of Tarkik with a rate limiter (`limit_req_zone`).

---

### Incident 3: High CPU Utilization While Idle (> 5% CPU)

#### Symptoms:
`tarkik` uses noticeable CPU even when no queries are being made.

#### Possible Causes:
1. **Filesystem Watcher Thrashing:** A background process (e.g., build tool, watcher, or temporary test runner) is constantly writing files to the repo directory.
2. **Thread Oversubscription:** Too many worker threads spinning on locks.

#### Remediation:
1. Inspect the repository for unignored directories (e.g., `target/`, `node_modules/`, `.git/`, temporary logs). Ensure `.gitignore` and `is_ignored_path()` exclude these folders.
2. Check thread count using `ps -T -p <PID>` (Linux) or Process Explorer (Windows). The engine should have no more than 6-8 total threads.

---

### Incident 4: Cyclic Dependencies Cause Graph Traversal Hang

#### Symptoms:
`/api/workflow` takes $> 500\text{ ms}$ or returns truncated graphs.

#### Possible Causes:
Deep recursive call cycles in user code (e.g., mutual recursion between functions).

#### Remediation:
1. Query `GET /api/analysis/scc` to identify strongly connected components.
2. Tarkik Engine automatically caps workflow recursion at `max_depth = 12` and memoizes visited nodes. Confirm that the client request passes a reasonable `depth` parameter ($\le 8$).

---

## 4. Graceful Shutdown & Recovery

Tarkik Engine handles `SIGINT` (Ctrl+C) and `SIGTERM` gracefully:
1. Sets atomic `shutdown` flag to `true`.
2. Stops accepting new TCP connections.
3. Allows in-flight worker requests to complete within a 5-second write timeout.
4. Cleanly flushes Tantivy search index commits and joins all background threads.
