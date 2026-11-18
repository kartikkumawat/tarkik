# Tokio Runtime Optimization & Asynchronous Architecture

**Document Version:** 1.0.0  
**Date:** 2026-11-18  
**Scope:** Architecture & Design Specification for Asynchronous I/O, Task Scheduling, and Resource Budgets across Tarkik Engine  

---

## 1. Motivation & Current Concurrency Deficiencies

Prior to this architectural modernization, Tarkik Engine relied on an uncoordinated mixture of raw OS threads and synchronous blocking loops:

1. **`tarkik-explorer` HTTP Loopback Server:**
   Currently implemented directly on `std::net::TcpListener` with a static pool of 12 operating system threads (`std::thread::spawn`). On a 2-core / 4-thread machine, 12 operating system threads consume 12 MB of stack space and incur constant thread-scheduling and context-switch latency.
2. **`tarkik-mcp` Stdio JSON-RPC Server:**
   Executes in a single blocking loop over `io::stdin().lock()`. Handling tool calls blocks the main thread, preventing concurrent query processing, cancellation, or asynchronous heartbeat notifications.
3. **`tarkik-filesystem` Watcher & Streaming:**
   File scanning and file change notifications spawn background threads that communicate through `crossbeam_channel::unbounded`. Unbounded channels under high file change velocity (e.g. `git checkout` or build artifact generation) present an unbounded memory expansion hazard.
4. **Lack of Cooperative Cancellation:**
   Long-running graph traversals, impact analyses, or exports cannot be cooperatively cancelled if an HTTP client disconnects or an MCP client sends a cancellation token.

---

## 2. Tokio Runtime Architecture Blueprint

### 2.1. Centralized Multi-Thread Runtime with Parallelism Awareness

Rather than spawning separate runtimes or raw threads in multiple crates, the application must utilize a unified, centrally configured Tokio runtime initialized at the application entry points (`apps/tarkik-cli`, `apps/tarkik-mcp`).

```rust
pub fn build_optimized_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    // Detect physical / available parallelism
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);

    // On mobile/dual-core machines (e.g., 2 cores, 4 threads), limit worker threads to 2
    // to preserve CPU time for Rayon compute workers and avoid core thrashing.
    let worker_threads = cpus.clamp(2, 8);

    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .thread_name("tarkik-async-worker")
        .enable_all()
        // Cap blocking pool to prevent unbounded thread explosion under I/O bursts
        .max_blocking_threads(16)
        .build()
}
```

### 2.2. Strict Separation of Asynchronous I/O and CPU-Bound Computation

In compliance with Principle 6 of the core architecture rules:
- **Async Tokio Workers:** Reserved exclusively for network socket polling, HTTP/SSE streaming, file change events, and JSON-RPC dispatch.
- **CPU Worker Pool (Rayon):** Dedicated to Tree-sitter parsing, semantic scope construction, Petgraph traversal, Tarjan SCC cycle detection, and Tantivy RAM indexing.
- **Bridge Pattern (`spawn_blocking`):** When an async handler receives a request requiring heavy CPU analysis, it offloads computation via:

```rust
let result = tokio::task::spawn_blocking(move || {
    // Executes on dedicated blocking pool or invokes Rayon
    engine.compute_heavy_workflow(...)
}).await??;
```

---

## 3. Backpressure & Bounded Queue Hierarchy

To prevent memory leaks and out-of-memory crashes on large repositories, all queues and channel communications must be strictly bounded:

```
[ Incoming Requests ]
         |
         v
+-------------------------------+
|  Bounded Request Channel      |  Capacity: 256 requests
|  (tokio::sync::mpsc::bounded) |  Backpressure: 429 Too Many Requests / 503 Overloaded
+---------------+---------------+
                |
                +------------------------------+
                |                              |
                v                              v
      [ Lightweight Async I/O ]       [ Heavy CPU Analysis ]
      - SSE broadcast: 64 buffered    - Offloaded via spawn_blocking
      - Static assets: direct stream  - Max in-flight tasks: 4
      - Health & stats: instant       - Cooperative cancellation via CancellationToken
```

---

## 4. Centralized Resource Management Subsystem

To coordinate shared resources across 15 crates without mutual starvation:

### 4.1. CPU Budget Controller
- **Interactive Priority:** User requests (HTTP queries, MCP tool execution) receive immediate CPU scheduling.
- **Background Maintenance:** Periodic file re-indexing or search index optimization runs with `rayon::yield_now()` or throttled concurrency (at most 1 background compute thread during active user queries).

### 4.2. Memory Budget Controller
- **Cache Budget:** Max memory for in-memory graph models and cached DP responses: 128 MB on 8GB machines, 512 MB on 32GB machines.
- **Dynamic Eviction:** When heap pressure triggers high watermark, LRU eviction flushes `workflow_cache` before essential graph nodes.

### 4.3. Workload Priorities
1. **Critical:** Graceful shutdown signal handling (`ctrl_c`, SIGTERM) and SQLite WAL checkpoint commit.
2. **Interactive High:** MCP tool responses, live HTTP workflow queries, search queries.
3. **Normal:** File discovery, live incremental re-parsing.
4. **Low / Deferred:** In-depth background blast radius re-scoring, cache pre-warming.

---

## 5. Graceful Shutdown & Cancellation Protocol

All long-running tasks and server loops take a `tokio_util::sync::CancellationToken`:

1. On `SIGINT` / `Ctrl+C`:
   - Parent cancellation token is triggered.
   - HTTP listener stops accepting new TCP connections.
   - Active in-flight queries are given a 3-second grace period to flush partial results.
   - Background file watchers close channels.
   - SQLite WAL files are safely checkpointed (`PRAGMA wal_checkpoint(TRUNCATE)`).
   - Clean termination without orphaned background threads or dangling file locks.
