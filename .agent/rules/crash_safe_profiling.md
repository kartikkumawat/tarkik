# Crash-Safe Profiling and Hardware Adaptation Rules

1. **Survive Hard Power-Offs:**
   - Telemetry and profiler logs must use append-only file handles with immediate OS-level buffer flushes (`flush()`) on every sample line.
   - Never buffer profile samples in memory without periodic synchronization to disk.

2. **Hardware-Aware Concurrency Bounds:**
   - Rayon thread pool must never exceed physical core count.
   - Tokio async worker count must adapt to `ResourceTier` (2 for Constrained, 4 for Standard, 6-8 for High).

3. **Binary Protocol Content Negotiation:**
   - When serving large graph payloads over HTTP, provide binary serialization (e.g. MessagePack) alongside gzip JSON with fallback support.
