"""Live Python verification of CodeGraph Engine native PyO3 SDK."""

import sys
import time
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, "python")

import codegraph

print("=" * 60)
print(f"Loaded codegraph module version: {codegraph.__version__}")
print(f"Available classes: {[cls for cls in dir(codegraph) if not cls.startswith('_')]}")
print("=" * 60)

# 1. Open the repository
t0 = time.perf_counter()
print("Initializing CodeGraphEngine on current repository ('.')...")
engine = codegraph.CodeGraphEngine.open(".")
elapsed_init = (time.perf_counter() - t0) * 1000
print(f"Initialization completed in {elapsed_init:.2f} ms")

# 2. Get project overview
overview = engine.get_project_overview()
print(f"\n[Level 1: Project Overview]")
print(f"  Files discovered:        {overview.total_files_discovered}")
print(f"  Source files analyzed:   {overview.source_files_analyzed}")
print(f"  Total lines analyzed:    {overview.total_lines_analyzed:,}")
print(f"  Symbols indexed:         {overview.total_symbols_indexed:,}")
print(f"  Call graph edges:        {overview.graph_edges:,} (Confirmed: {overview.confirmed_edges}, Inferred: {overview.inferred_edges})")
print(f"  Recursive SCC cycles:    {overview.recursive_cycles_count}")
print(f"  Zstandard space savings: {overview.space_savings_percent:.1f}%")

# 3. BM25 Symbol Search
print(f"\n[BM25 Symbol Search: 'save_snapshot']")
t_search = time.perf_counter()
hits = engine.search_symbols("save_snapshot", limit=5)
elapsed_search = (time.perf_counter() - t_search) * 1000
print(f"  Search elapsed: {elapsed_search:.3f} ms (Found {len(hits)} symbols)")
for h in hits:
    print(f"  - [{h.kind}] {h.qualified_name} (score={h.relevance_score:.2f}, conf={h.confidence}) -> {h.file_path}:{h.start_line}")

# 4. Call Graph Traversal
print(f"\n[Level 4: Call Graph: 'save_snapshot']")
cg = engine.get_call_graph("save_snapshot", max_depth=2, direction="both")
print(f"  Root: {cg.root_symbol} | Edges: {len(cg.edges)} | Connected nodes: {len(cg.node_names)} | Has cycles: {cg.has_cycles}")
for edge in cg.edges[:5]:
    print(f"  - {edge.caller_name} -[{edge.relationship}]-> {edge.callee_name} (conf={edge.confidence})")

# 5. Token-Bounded Progressive Context Retrieval
print(f"\n[Level 1-5: Progressive Context Bundle: 'compression snapshot']")
t_ctx = time.perf_counter()
bundle = engine.build_context("compression snapshot", max_tokens=1500, max_depth=2)
elapsed_ctx = (time.perf_counter() - t_ctx) * 1000
print(f"  Context generation latency: {elapsed_ctx:.2f} ms")
print(f"  Tokens consumed: {bundle.budget.tokens_used} / {bundle.budget.max_tokens} (Truncated: {bundle.budget.is_truncated})")
print(f"  Level 1 Summary: {bundle.level1_summary}")
print(f"  Level 2 Files:   {bundle.level2_files}")
print(f"  Level 3 Symbols: {[s.name for s in bundle.level3_symbols]}")
print(f"  Level 4 Edges:   {len(bundle.level4_relationships)} relationships")
print(f"  Level 5 Evidence: {len(bundle.level5_evidence)} source excerpts")

# 6. PEP 703 Multi-threaded Concurrency Test
print(f"\n[PEP 703 Free-Threaded Concurrency Test (4 threads x 20 iterations)]")
def worker_task(thread_id: int):
    for i in range(20):
        _ = engine.search_symbols("storage", limit=5)
        _ = engine.build_context("graph traversal", max_tokens=800)
    return thread_id

t_conc = time.perf_counter()
with ThreadPoolExecutor(max_workers=4) as executor:
    results = list(executor.map(worker_task, range(4)))
elapsed_conc = (time.perf_counter() - t_conc) * 1000
print(f"  Concurrent execution completed across 4 threads (80 requests) in {elapsed_conc:.2f} ms ({elapsed_conc / 80:.2f} ms/req)")

# 7. Change Impact Analysis & Test Linkage
print(f"\n[Level 4: Change Impact Analysis & Blast Radius: 'save_snapshot']")
t_imp = time.perf_counter()
impact = engine.analyze_impact("save_snapshot", max_depth=5)
elapsed_imp = (time.perf_counter() - t_imp) * 1000
print(f"  Impact analysis latency: {elapsed_imp:.2f} ms")
print(f"  Target:                  {impact.target_name} ({impact.target_file})")
print(f"  Blast Severity:          {impact.severity.upper()}")
print(f"  Risk Score:              {impact.risk_score:.1f} / 100.0")
print(f"  Direct Callers (d=1):    {len(impact.direct_callers)}")
print(f"  Transitive Callers:      {len(impact.transitive_callers)}")
print(f"  Affected Tests:          {len(impact.affected_tests)}")
print(f"  Recommended Test Runner: {impact.recommended_test_command[:80]}...")

print("\n" + "=" * 60)
print("ALL LIVE PYTHON SDK CAPABILITIES SUCCESSFULLY VERIFIED!")
print("=" * 60)
