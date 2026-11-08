use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use anyhow::{Context, Result};
use codegraph_graph::{detect_cycles, GraphBuilder};
use codegraph_language::LanguageRegistry;
use codegraph_semantic::SemanticPipeline;

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let args: Vec<String> = env::args().collect();
    let target_dir = if args.len() > 1 {
        PathBuf::from(&args[1])
    } else {
        env::current_dir().context("failed to determine current directory")?
    };

    println!("============================================================");
    println!(" CodeGraph Engine v{} - Full-Stack 4-Phase Pipeline", env!("CARGO_PKG_VERSION"));
    println!(" Target Repository: {}", target_dir.display());
    println!("============================================================");

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);

    // Phases 1-3: Streaming Ingestion, Parsing & Semantic Resolution
    let summary = pipeline
        .ingest_repository(&target_dir)
        .context("failed to ingest repository")?;

    // Phase 4: Graph Models & Call Graph Construction
    let graph_start = Instant::now();
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
    let graph_duration = graph_start.elapsed();

    // Graph Intelligence: Detect cycles & recursive loops
    let cycles = detect_cycles(&graph);

    println!("Phase 1 (Filesystem):  {} files discovered in {:.2?}", summary.total_scanned_files, summary.scan_duration);
    println!("Phase 2 (AST Parser):  {} source files parsed in {:.2?}", summary.source_files_analyzed, summary.parse_duration);
    println!("Phase 3 (Semantics):   references resolved in {:.2?}", summary.resolution_duration);
    println!("Phase 4 (Graph Engine):call graph built in {:.2?}", graph_duration);
    println!("------------------------------------------------------------");
    println!("Total lines analyzed:  {} ({:.2} MB)", summary.total_source_lines, summary.total_source_bytes as f64 / 1_048_576.0);
    println!("Symbols indexed:       {} authoritative symbols", summary.total_symbols_indexed);
    println!("Lexical scopes:        {} scopes across {} trees", summary.total_scopes_created, summary.source_files_analyzed);
    println!("Syntactic references:  {} total extracted", summary.total_references);
    println!(" - Confirmed:          {} (unambiguous lexical/import match)", summary.confirmed_references);
    println!(" - Inferred:           {} (single project candidate)", summary.inferred_references);
    println!(" - Unresolved:         {} (external/unknown, Principle 5)", summary.unresolved_references);
    println!("Resolution rate:       {:.2}%", summary.resolution_rate() * 100.0);
    println!("Syntax errors:         {}", summary.total_syntax_errors);
    println!("------------------------------------------------------------");
    println!("Graph Nodes:           {}", graph.node_count());
    println!("Graph Directed Edges:  {} total connections", graph.edge_count());
    println!(" - Confirmed Edges:    {}", graph.confirmed_edge_count());
    println!(" - Inferred Edges:     {}", graph.inferred_edge_count());
    println!("Recursive Cycles:      {} strongly connected components", cycles.len());
    println!("Pipeline throughput:   {:.2} lines/sec ({:.2} files/sec)", summary.lines_per_second(), summary.files_per_second());
    println!("Total elapsed time:    {:.2?}", summary.total_duration + graph_duration);
    println!("============================================================");

    Ok(())
}
