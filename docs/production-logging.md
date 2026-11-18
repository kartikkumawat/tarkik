# Tarkik Engine - Production Logging Architecture & Standards

## 1. Overview and Operational Philosophy

In modern production systems, logs are not merely debug text dumped to standard error; they are high-frequency, structured operational event streams ingested by aggregators (e.g., Datadog, Grafana Loki, AWS CloudWatch, Elasticsearch).

Tarkik Engine implements a high-performance, structured logging subsystem centered around the Rust `tracing` ecosystem, adhering to the following strict requirements:
1. **Machine-Parseable JSON by Default:** In production, every log line is serialized as a single-line, compact JSON object containing timestamp, severity level, target module, span context, and typed fields.
2. **Zero Allocation on Inactive Levels:** Tracing macros evaluate arguments lazily; when a level is disabled, no strings are allocated or formatted.
3. **Mandatory Secret Redaction:** All diagnostic traces and error reports pass through `SecretRedactor` to prevent accidental credential, token, or connection string leakage.
4. **Contextual Span Tracing:** High-level workflows (pipeline runs, AST extractions, graph re-indexing) create spans, allowing downstream log aggregators to trace execution causality across asynchronous tasks.

---

## 2. Observability Profiles

Tarkik Engine supports three primary runtime observability profiles via `ObservabilityProfile` defined in `crates/tarkik-core/src/telemetry.rs`:

| Profile | Output Format | Default Filter | Ansi Colors | Redaction Active | Primary Use Case |
|---|---|---|---|---|---|
| `Production` | JSON Lines (`application/x-ndjson`) | `INFO`, warnings & errors only | Disabled | Yes (Strict) | Production server, daemon, CI/CD pipelines, containerized environments |
| `Diagnostic` | Structured text with span context | `DEBUG` | Enabled (TTY) | Yes | Deep troubleshooting, profiling bottlenecks, reproduction of edge cases |
| `Development` | Human-readable compact format | `DEBUG` / `TRACE` | Enabled | Optional | Local CLI usage, interactive exploration, day-to-day hacking |

---

## 3. Structured Event Schema

In `Production` profile, log records are output according to the standardized schema below:

```json
{
  "timestamp": "2026-11-18T03:15:00.123456Z",
  "level": "INFO",
  "target": "tarkik_explorer::server",
  "message": "Tarkik Explorer HTTP server started",
  "fields": {
    "addr": "127.0.0.1:8080",
    "worker_pool_size": 4,
    "queue_capacity": 256,
    "repo_root": "/workspace/project",
    "files_indexed": 342,
    "symbols_indexed": 4812
  },
  "span": {
    "name": "server_start",
    "id": 1
  }
}
```

### Log Levels & Ingestion Guidelines

- **`ERROR`**: Unrecoverable operation failures, persistent I/O faults, data corruption, or panic catches. Triggers immediate pager/alert notification in production monitoring.
- **`WARN`**: Transient failures, rate-limiting, connection pool exhaustion, queue saturation (e.g. dropping connection when request queue hits 256 items), or degraded fallbacks.
- **`INFO`**: Key lifecycle state transitions: startup, graceful shutdown, incremental re-index batches, CLI pipeline completion milestones.
- **`DEBUG`**: Internal decisions: cache hit/miss details, query routing, parser pool allocation, Tantivy commit timings.
- **`TRACE`**: Exhaustive AST traversal tokens, raw byte offsets, individual lock acquisition diagnostics (strictly disabled in production).

---

## 4. Secret Redaction Architecture

Tarkik Engine includes an automated, low-overhead redaction utility: `SecretRedactor` (`crates/tarkik-core/src/telemetry.rs`).

### Redaction Rules

Any log field, query string, or error message containing sensitive keywords is sanitized:
- `password`
- `secret`
- `token` / `bearer`
- `api_key` / `apikey`
- `private_key`
- `credential`
- `authorization`

#### Example Behavior

```
Input:  "Connecting to postgresql://user:MySecretPassword123@db.internal:5432/app"
Output: "Connecting to postgresql://user:[REDACTED]@db.internal:5432/app"

Input:  "Authorization: Bearer ghp_9948274a8b7c6d5e4f3a2b1c"
Output: "Authorization: Bearer [REDACTED]"
```

Redaction occurs *before* writing to the underlying transport or file buffer.

---

## 5. Performance Guidelines for Developers

To maintain sub-second startup times and high throughput (100k+ lines/sec), follow these rules when writing code:

### 1. Never Format in Macro Arguments
```rust
// BAD: Allocates a String even if DEBUG level is disabled!
debug!("Processed file {}", format!("{}:{}", path, line_no));

// GOOD: Zero allocation if disabled, structured field serialization if enabled
debug!(path = %path, line = line_no, "Processed file");
```

### 2. Guard Heavy Diagnostic Computations
```rust
// BAD: Computes complex debug representations eagerly
debug!("Graph representation: {:?}", graph.expensive_debug_dump());

// GOOD: Evaluates only when DEBUG is enabled
if tracing::enabled!(tracing::Level::DEBUG) {
    debug!(graph = ?graph.expensive_debug_dump());
}
```

### 3. Log Rotation & Disk Retention
- **Max File Size:** 50 MB per log segment.
- **Rotation Frequency:** Daily or upon reaching 50 MB.
- **Retention Count:** 7 compressed archives (`.json.gz`).
- **Disk Cap:** Maximum 350 MB total log storage on disk. Any surplus logs are purged oldest-first.
