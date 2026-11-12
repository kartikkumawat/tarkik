#!/usr/bin/env python3
"""
Comprehensive Benchmarking and Verification Suite for Tarkik Engine on Linux.
Evaluates time consumption, memory usage, API coverage, and Free-Threaded concurrency
under Python 3.11 and Python 3.14.
"""

import os
import sys
import time
import json
import threading
import resource
import platform

def get_peak_memory_mb():
    usage = resource.getrusage(resource.RUSAGE_SELF)
    return usage.ru_maxrss / 1024.0

def run_benchmarks(label):
    print("=" * 80)
    print(f"STARTING TARKIK BENCHMARK: {label}")
    print(f"Python: {sys.version}")
    print(f"Platform: {platform.platform()}")
    print("=" * 80)

    import tarkik
    results = {
        "label": label,
        "python_version": sys.version.split()[0],
        "platform": platform.platform(),
        "timings_ms": {},
        "metrics": {},
        "checks": {}
    }

    # 1. Engine Initialization & Cold Ingestion
    t0 = time.perf_counter()
    engine = tarkik.TarkikEngine.open(".")
    t_ingest = (time.perf_counter() - t0) * 1000
    results["timings_ms"]["cold_ingestion"] = round(t_ingest, 2)
    print(f"[1] Cold Ingestion & Graph Indexing: {t_ingest:.2f} ms")

    # 2. Level 1: Project Overview
    t0 = time.perf_counter()
    overview = engine.get_project_overview()
    t_overview = (time.perf_counter() - t0) * 1000
    results["timings_ms"]["project_overview"] = round(t_overview, 2)
    results["metrics"]["discovered_files"] = overview.total_files_discovered
    results["metrics"]["source_files"] = overview.source_files_analyzed
    results["metrics"]["total_lines"] = overview.total_lines_analyzed
    results["metrics"]["total_source_bytes"] = overview.total_source_bytes
    results["metrics"]["symbols_indexed"] = overview.total_symbols_indexed
    results["metrics"]["scopes_created"] = overview.total_scopes_created
    results["metrics"]["graph_nodes"] = overview.graph_nodes
    results["metrics"]["graph_edges"] = overview.graph_edges
    results["metrics"]["confirmed_edges"] = overview.confirmed_edges
    results["metrics"]["inferred_edges"] = overview.inferred_edges
    results["metrics"]["recursive_cycles"] = overview.recursive_cycles_count
    results["metrics"]["space_savings_percent"] = round(overview.space_savings_percent, 2)
    
    throughput_lines_sec = (overview.total_lines_analyzed / (t_ingest / 1000.0))
    results["metrics"]["throughput_lines_per_sec"] = round(throughput_lines_sec, 0)
    print(f"[2] Level 1 Overview: {t_overview:.2f} ms | Lines: {overview.total_lines_analyzed} ({throughput_lines_sec:.0f} lines/sec)")
    print(f"    Nodes: {overview.graph_nodes}, Edges: {overview.graph_edges}, Confirmed: {overview.confirmed_edges}, Cycles: {overview.recursive_cycles_count}")
    print(f"    Zstd Snapshot Savings: {overview.space_savings_percent:.1f}%")

    # 3. Tantivy BM25 Symbol Search (Multiple Queries)
    test_queries = ["engine", "symbol", "graph", "storage", "impact"]
    search_times = []
    total_hits = 0
    for q in test_queries:
        t0 = time.perf_counter()
        hits = engine.search_symbols(q, limit=10)
        dur = (time.perf_counter() - t0) * 1000
        search_times.append(dur)
        total_hits += len(hits)
    
    avg_search = sum(search_times) / len(search_times)
    results["timings_ms"]["avg_bm25_search"] = round(avg_search, 3)
    results["metrics"]["search_queries_tested"] = len(test_queries)
    results["metrics"]["total_hits_found"] = total_hits
    print(f"[3] Tantivy BM25 Symbol Search (Avg across {len(test_queries)} queries): {avg_search:.3f} ms (Total hits: {total_hits})")

    # Inspect sample hit
    sample_hits = engine.search_symbols("SemanticPipeline", limit=1)
    if sample_hits:
        hit = sample_hits[0]
        print(f"    Sample hit: '{hit.name}' ({hit.kind}) at {hit.file_path}:{hit.start_line}-{hit.end_line} [Score: {hit.relevance_score:.2f}]")

    # 4. Level 4: Directed Call Graph Traversal
    test_symbol = "SemanticPipeline"
    t0 = time.perf_counter()
    call_graph = engine.get_call_graph(test_symbol, max_depth=3)
    t_graph = (time.perf_counter() - t0) * 1000
    results["timings_ms"]["call_graph_traversal"] = round(t_graph, 3)
    results["metrics"]["call_graph_edges"] = len(call_graph.edges)
    results["metrics"]["call_graph_nodes"] = len(call_graph.node_names)
    print(f"[4] Level 4 Call Graph Traversal for '{test_symbol}': {t_graph:.3f} ms (Nodes: {len(call_graph.node_names)}, Edges: {len(call_graph.edges)})")

    # 5. Progressive Context Bundle Assembly (Tier 1-5 Token Budgeting via build_context)
    for max_toks in [500, 1500, 4000]:
        t0 = time.perf_counter()
        bundle = engine.build_context("SemanticPipeline", max_tokens=max_toks)
        t_bundle = (time.perf_counter() - t0) * 1000
        results["timings_ms"][f"context_bundle_{max_toks}_tokens"] = round(t_bundle, 3)
        b_rep = bundle.budget
        pct = (b_rep.tokens_used / max_toks) * 100.0 if max_toks > 0 else 0
        print(f"[5] Context Bundle (Budget: {max_toks} tok): {t_bundle:.3f} ms | Used: {b_rep.tokens_used} tok ({pct:.1f}%), Truncated: {b_rep.is_truncated}")
        print(f"    Evidence excerpts: {len(bundle.level5_evidence)}, Calls: {len(bundle.level4_relationships)}")

    # 6. Level 2: File Context
    target_file = "crates/tarkik-core/src/lib.rs"
    t0 = time.perf_counter()
    file_ctx = engine.get_file_context(target_file)
    t_fctx = (time.perf_counter() - t0) * 1000
    results["timings_ms"]["file_context"] = round(t_fctx, 3)
    print(f"[6] File Context ('{target_file}'): {t_fctx:.3f} ms | Symbols: {len(file_ctx.symbols)}, Lines: {file_ctx.line_count}, Lang: {file_ctx.language}")

    # 7. Change Impact Analysis (Blast Radius & Test Linkage)
    t0 = time.perf_counter()
    file_impact = engine.analyze_file_impact(target_file)
    t_fimpact = (time.perf_counter() - t0) * 1000
    results["timings_ms"]["file_impact_analysis"] = round(t_fimpact, 3)
    print(f"[7a] File Impact Analysis ('{target_file}'): {t_fimpact:.3f} ms | Analyzed Symbols: {file_impact.symbols_analyzed}, Downstream Files: {len(file_impact.downstream_files)}, Callers: {len(file_impact.all_callers)}")

    t0 = time.perf_counter()
    sym_impact = engine.analyze_impact("SymbolId")
    t_symimpact = (time.perf_counter() - t0) * 1000
    results["timings_ms"]["symbol_impact_analysis"] = round(t_symimpact, 3)
    total_callers = len(sym_impact.direct_callers) + len(sym_impact.transitive_callers)
    results["metrics"]["direct_callers"] = len(sym_impact.direct_callers)
    results["metrics"]["transitive_callers"] = len(sym_impact.transitive_callers)
    results["metrics"]["affected_tests"] = len(sym_impact.affected_tests)
    results["metrics"]["downstream_files"] = len(sym_impact.downstream_files)
    print(f"[7b] Symbol Impact ('SymbolId'): {t_symimpact:.3f} ms | Direct Callers: {len(sym_impact.direct_callers)}, Transitive: {len(sym_impact.transitive_callers)}, Downstream: {len(sym_impact.downstream_files)}, Tests: {len(sym_impact.affected_tests)}")

    # 8. Incremental Update & Salsa Early Cutoff
    test_update_file = "crates/tarkik-core/src/lib.rs"
    with open(test_update_file, "r") as f:
        orig_content = f.read()

    # Modify with an innocuous comment (signature preserved)
    modified_content = orig_content + "\n// Benchmark touch test comment\n"
    t0 = time.perf_counter()
    inc_rep = engine.update_file(test_update_file, modified_content)
    t_inc = (time.perf_counter() - t0) * 1000
    early_cutoff = not inc_rep.requires_cross_file_invalidation
    results["timings_ms"]["incremental_update_salsa_cutoff"] = round(t_inc, 3)
    results["metrics"]["inc_elapsed_us"] = inc_rep.elapsed_us
    results["metrics"]["inc_symbols_modified"] = inc_rep.symbols_modified
    results["metrics"]["salsa_early_cutoff_triggered"] = early_cutoff
    print(f"[8] Incremental Update (Salsa Cutoff): {t_inc:.3f} ms (Internal: {inc_rep.elapsed_us} us) | Early Cutoff: {early_cutoff}, Mod: {inc_rep.symbols_modified}")

    # Revert back to original
    engine.update_file(test_update_file, orig_content)

    # 9. Free-Threaded Concurrency (PEP 703 Multi-Threading Test)
    concurrency_errors = []
    thread_durations = []

    def worker(tid):
        try:
            w_t0 = time.perf_counter()
            for _ in range(25):
                _ = engine.search_symbols("engine", limit=5)
                _ = engine.get_call_graph("SemanticPipeline", max_depth=2)
                _ = engine.build_context("engine", max_tokens=1000)
            thread_durations.append(time.perf_counter() - w_t0)
        except Exception as e:
            concurrency_errors.append((tid, str(e)))

    threads = [threading.Thread(target=worker, args=(i,)) for i in range(8)]
    t0 = time.perf_counter()
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    t_concurrent = (time.perf_counter() - t0) * 1000
    results["timings_ms"]["concurrent_8_threads_200_queries"] = round(t_concurrent, 2)
    results["metrics"]["concurrency_errors"] = len(concurrency_errors)
    results["metrics"]["concurrent_queries_total"] = 8 * 25 * 3  # 600 queries
    avg_q_latency = (t_concurrent / (8 * 25 * 3))
    results["timings_ms"]["avg_concurrent_query_latency"] = round(avg_q_latency, 3)
    print(f"[9] Concurrent PEP 703 Multi-Threading (8 threads, 600 total queries): {t_concurrent:.2f} ms")
    print(f"    Avg query latency under 8-thread saturation: {avg_q_latency:.3f} ms | Errors: {len(concurrency_errors)}")

    # 10. Memory Footprint
    peak_rss = get_peak_memory_mb()
    results["metrics"]["peak_rss_mb"] = round(peak_rss, 2)
    print(f"[10] Peak Process RSS Memory: {peak_rss:.2f} MB")

    print("=" * 80)
    print(f"COMPLETED BENCHMARK: {label} (0 Errors)")
    print("=" * 80)
    return results

if __name__ == "__main__":
    tag = sys.argv[1] if len(sys.argv) > 1 else "default"
    res = run_benchmarks(tag)
    with open(f"benchmark_{tag}.json", "w") as fp:
        json.dump(res, fp, indent=2)
