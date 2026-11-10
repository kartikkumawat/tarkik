use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use anyhow::{Context, Result};
use codegraph_graph::{detect_cycles, GraphBuilder};
use codegraph_impact::ImpactAnalyzer;
use codegraph_language::LanguageRegistry;
use codegraph_semantic::SemanticPipeline;
use codegraph_storage::StorageEngine;

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let args: Vec<String> = env::args().collect();

    // Check if impact subcommand was requested: `codegraph impact <target> [repo_path]`
    let impact_target = if args.len() > 1 && args[1] == "impact" {
        args.get(2).cloned()
    } else {
        None
    };

    let target_dir = if impact_target.is_some() {
        if args.len() > 3 && !args[3].starts_with("--") {
            PathBuf::from(&args[3])
        } else {
            env::current_dir().context("failed to determine current directory")?
        }
    } else if args.len() > 1 && !args[1].starts_with("--") {
        PathBuf::from(&args[1])
    } else {
        env::current_dir().context("failed to determine current directory")?
    };

    let persist_flag = args.iter().any(|a| a == "--persist");
    let db_path = if persist_flag {
        let default_db = target_dir.join(".codegraph").join("codegraph.db");
        Some(default_db)
    } else {
        None
    };

    println!("============================================================");
    println!(" CodeGraph Engine v{} - Full-Stack 5-Phase Pipeline", env!("CARGO_PKG_VERSION"));
    println!(" Target Repository: {}", target_dir.display());
    if let Some(ref path) = db_path {
        println!(" Storage Mode:      Persistent WAL SQLite -> {}", path.display());
    } else {
        println!(" Storage Mode:      In-Memory WAL Checkpoints (Zero Disk I/O)");
    }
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

    // Phase 5: Storage & History Layer (WAL SQLite, Zstandard Compression)
    let storage_start = Instant::now();
    let storage = if let Some(ref path) = db_path {
        StorageEngine::open(path).context("failed to open persistent database")?
    } else {
        StorageEngine::open_in_memory().context("failed to initialize in-memory storage")?
    };

    // Upsert discovered files in a single transaction
    storage.upsert_files_batch(summary.files.iter().map(|f| {
        (
            f.semantic.file_id,
            f.relative_path.as_str(),
            f.revision.as_str(),
            f.size_bytes as usize,
            f.line_count,
            f.language.as_str(),
        )
    })).context("failed to batch upsert files")?;

    // Sync relational symbols and graph edges
    let synced_symbols = storage
        .sync_symbols(pipeline.symbol_table(), pipeline.interner())
        .context("failed to sync symbol table")?;
    let synced_edges = storage
        .sync_graph_edges(&graph, Some("HEAD"))
        .context("failed to sync graph edges")?;

    // Create compressed checkpoint snapshot (Zstandard L7)
    let snapshot_meta = storage
        .save_snapshot("HEAD", &graph)
        .context("failed to save snapshot checkpoint")?;

    let storage_duration = storage_start.elapsed();

    println!("Phase 1 (Filesystem):  {} files discovered in {:.2?}", summary.total_scanned_files, summary.scan_duration);
    println!("Phase 2 (AST Parser):  {} source files parsed in {:.2?}", summary.source_files_analyzed, summary.parse_duration);
    println!("Phase 3 (Semantics):   references resolved in {:.2?}", summary.resolution_duration);
    println!("Phase 4 (Graph Engine):call graph built in {:.2?}", graph_duration);
    println!("Phase 5 (Storage/WAL): persisted in {:.2?}", storage_duration);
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
    println!("------------------------------------------------------------");
    println!("Storage Checkpoint:    {} nodes, {} edges", snapshot_meta.node_count, snapshot_meta.edge_count);
    println!(" - Uncompressed Graph: {:.2} KB", snapshot_meta.uncompressed_size as f64 / 1024.0);
    println!(" - Zstd Compressed L7: {:.2} KB ({:.1}% compression ratio)", snapshot_meta.compressed_size as f64 / 1024.0, snapshot_meta.compression_ratio() * 100.0);
    println!(" - Relational Entities:{} files, {} symbols, {} edges", summary.files.len(), synced_symbols, synced_edges);
    println!("Pipeline throughput:   {:.2} lines/sec ({:.2} files/sec)", summary.lines_per_second(), summary.files_per_second());
    println!("Total elapsed time:    {:.2?}", summary.total_duration + graph_duration + storage_duration);
    println!("============================================================");

    if let Some(target) = impact_target {
        println!("\n============================================================");
        println!(" CHANGE IMPACT ANALYSIS & BLAST RADIUS");
        println!(" Target Query:         {}", target);
        println!("============================================================");

        let analyzer = ImpactAnalyzer::new(
            &graph,
            pipeline.symbol_table(),
            pipeline.interner(),
            &summary.files,
            &cycles,
        );

        if target.contains('/') || target.contains('\\') || target.ends_with(".rs") || target.ends_with(".py") {
            match analyzer.analyze_file(&target, 5) {
                Ok(file_report) => {
                    println!("File Analyzed:         {}", file_report.file_path);
                    println!("Symbols Analyzed:      {}", file_report.symbols_analyzed);
                    println!("Blast Severity:        {}", file_report.severity);
                    println!("Risk Score:            {:.1} / 100.0", file_report.risk_score);
                    println!("Impacted Callers:      {}", file_report.all_callers.len());
                    println!("Downstream Files:      {}", file_report.downstream_files.len());
                    for df in &file_report.downstream_files {
                        println!(" - {} ({} symbol(s) affected)", df.file_path, df.impacted_symbols_count);
                    }
                    println!("Affected Tests:        {}", file_report.affected_tests.len());
                    for t in &file_report.affected_tests {
                        println!(" * [{}] {} (hop: {})", t.framework, t.test_name, t.hop_distance);
                    }
                    if let Some(cmd) = file_report.recommended_test_command {
                        println!("------------------------------------------------------------");
                        println!("RECOMMENDED TEST COMMAND:\n  > {}", cmd);
                    }
                }
                Err(e) => eprintln!("Impact analysis failed: {e}"),
            }
        } else {
            match analyzer.analyze_symbol_by_name(&target, 5) {
                Ok(report) => {
                    println!("Target Symbol:         {} ({})", report.target_name, report.target_kind);
                    println!("Qualified Name:        {}", report.target_qualified_name);
                    println!("Enclosing File:        {}", report.target_file);
                    println!("Declared Visibility:   {:?}", report.target_visibility);
                    println!("Blast Severity:        {}", report.severity);
                    println!("Risk Score:            {:.1} / 100.0", report.risk_score);
                    println!("Direct Callers (d=1):  {}", report.direct_callers.len());
                    for c in &report.direct_callers {
                        println!(" - {} ({}) in {}", c.name, c.relationship, c.file_path);
                    }
                    println!("Transitive Callers:    {}", report.transitive_callers.len());
                    for c in &report.transitive_callers {
                        println!(" - {} (depth: {}, in {})", c.name, c.depth, c.file_path);
                    }
                    println!("Affected Tests:        {}", report.affected_tests.len());
                    for t in &report.affected_tests {
                        println!(" * [{}] {} (command: {})", t.framework, t.test_name, t.run_command);
                    }
                    if let Some(cmd) = report.recommended_test_command {
                        println!("------------------------------------------------------------");
                        println!("RECOMMENDED TEST COMMAND:\n  > {}", cmd);
                    }
                }
                Err(e) => eprintln!("Impact analysis failed: {e}"),
            }
        }
        println!("============================================================");
    }

    Ok(())
}
