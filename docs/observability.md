# Tarkik Engine - Production Observability & Metrics Architecture

## 1. Observability Architecture Overview

Tarkik Engine provides first-class production observability designed for cloud-native orchestration platforms (Kubernetes, Nomad, Docker Swarm, Systemd) and modern telemetry systems (Prometheus, Datadog, Grafana, OpenTelemetry).

All metrics in Tarkik Engine are built using lock-free, cacheline-aligned atomic primitives (`AtomicU64`, `AtomicUsize`) located in `crates/tarkik-core/src/telemetry.rs`. This guarantees:
- **Zero Lock Contention:** High-throughput query pipelines record metrics without taking `Mutex` or `RwLock` locks.
- **Predictable Constant Latency ($O(1)$):** Metric updates require only single CPU instructions (`lock inc` on x86_64).
- **Point-in-Time Consistent Snapshots:** Snapshot collection (`EngineMetrics::snapshot`) reads counters non-destructively for monitoring scrapers.

---

## 2. Health & Readiness Probes

The HTTP server (`crates/tarkik-explorer/src/server.rs`) exposes standard RFC-compliant probe endpoints:

### 1. `GET /health` (or `GET /api/health`)

Used by container orchestrators as both **Liveness** and **Readiness** probes.

#### Status Codes:
- `200 OK`: Subsystem is alive, initial repository scan and AST indexing are complete, and queries can be served.
- `503 Service Unavailable`: Subsystem is starting up or re-indexing and not yet ready to process incoming requests.

#### Response Body Schema:
```json
{
  "is_alive": true,
  "is_ready": true,
  "uptime_seconds": 1420,
  "version": "0.1.0",
  "profile": "production",
  "metrics": {
    "total_queries": 4580,
    "cache_hits": 3982,
    "cache_misses": 598,
    "total_errors": 0,
    "files_indexed": 342,
    "symbols_indexed": 4812,
    "active_tasks": 0,
    "cache_hit_ratio": 0.8694
  }
}
```

---

## 3. Metrics Taxonomy

### 1. `GET /metrics` (or `GET /api/metrics`)

Returns real-time point-in-time metrics:

| Metric Name | Type | Description | Alerting Threshold |
|---|---|---|---|
| `total_queries` | Counter | Total count of API queries and pipeline requests evaluated | Monotonic increase |
| `cache_hits` | Counter | Total workflow graph and query cache hits | High relative to misses |
| `cache_misses` | Counter | Total cache misses requiring graph re-computation | Normal on fresh queries |
| `cache_hit_ratio` | Gauge ($0.0 - 1.0$) | Efficiency of the workflow cache (`hits / (hits + misses)`) | Alert if $< 0.65$ under steady state |
| `total_errors` | Counter | Unhandled internal errors across all endpoints | Alert if rate $> 0.1\%$ of queries |
| `files_indexed` | Gauge | Authoritative count of tracked source files | Stable across revisions |
| `symbols_indexed` | Gauge | Authoritative count of registered definitions in `SymbolTable` | Stable across revisions |
| `active_tasks` | Gauge | Current number of concurrently running background tasks | Alert if $> 32$ for dual-core host |

---

## 4. Performance Budgets & Service Level Objectives (SLOs)

| Metric | Target (SLO) | Degradation Warning | Critical Alert |
|---|---|---|---|
| Startup Time (`tarkik --version`) | $< 120\text{ ms}$ | $> 250\text{ ms}$ | $> 500\text{ ms}$ |
| Full Workspace Scan (37k LoC) | $< 600\text{ ms}$ | $> 1.0\text{ s}$ | $> 2.5\text{ s}$ |
| Resident Set Size (RSS) Initial | $< 35\text{ MB}$ | $> 60\text{ MB}$ | $> 120\text{ MB}$ |
| Resident Set Size (RSS) Peak | $< 70\text{ MB}$ | $> 150\text{ MB}$ | $> 350\text{ MB}$ |
| Workflow API Latency P50 | $< 5\text{ ms}$ | $> 15\text{ ms}$ | $> 50\text{ ms}$ |
| Workflow API Latency P99 | $< 35\text{ ms}$ | $> 75\text{ ms}$ | $> 200\text{ ms}$ |
| Cache Hit Ratio (Steady State) | $> 80\%$ | $< 65\%$ | $< 40\%$ |

---

## 5. Kubernetes Deployment Manifest Example

```yaml
apiVersion: apps/v1
kind: Deployment
metadata:
  name: tarkik-engine
  labels:
    app: tarkik-engine
spec:
  replicas: 2
  selector:
    matchLabels:
      app: tarkik-engine
  template:
    metadata:
      labels:
        app: tarkik-engine
    spec:
      containers:
      - name: tarkik
        image: tarkik-engine:latest
        command: ["/usr/local/bin/tarkik", "explore", "--port", "8080"]
        ports:
        - containerPort: 8080
          name: http
        livenessProbe:
          httpGet:
            path: /health
            port: 8080
          initialDelaySeconds: 2
          periodSeconds: 10
        readinessProbe:
          httpGet:
            path: /health
            port: 8080
          initialDelaySeconds: 1
          periodSeconds: 5
        resources:
          limits:
            cpu: "2000m"
            memory: "512Mi"
          requests:
            cpu: "250m"
            memory: "64Mi"
```
