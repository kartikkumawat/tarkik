use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use anyhow::{bail, Context, Result};
use tarkik_graph::{detect_cycles, GraphBuilder};
use tarkik_impact::ImpactAnalyzer;
use tarkik_language::LanguageRegistry;
use tarkik_semantic::SemanticPipeline;
use tarkik_storage::StorageEngine;

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Help,
    Version,
    Run {
        target_dir: Option<PathBuf>,
        impact_target: Option<String>,
        persist: bool,
    },
}

fn parse_args<I>(args: I) -> Result<CliAction>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _program = iter.next();

    let mut persist = false;
    let mut positionals: Vec<String> = Vec::new();

    for arg in iter {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--persist" => persist = true,
            _ if arg.starts_with('-') => {
                bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
            }
            _ => positionals.push(arg),
        }
    }

    if positionals.first().map(String::as_str) == Some("impact") {
        let impact_target = positionals.get(1).cloned().ok_or_else(|| {
            anyhow::anyhow!(
                "Missing <SYMBOL_OR_FILE> after 'impact'. Run 'tarkik --help' for usage."
            )
        })?;
        if positionals.len() > 3 {
            bail!(
                "Unexpected argument '{}'. Run 'tarkik --help' for usage.",
                positionals[3]
            );
        }
        let target_dir = positionals.get(2).map(PathBuf::from);
        Ok(CliAction::Run {
            target_dir,
            impact_target: Some(impact_target),
            persist,
        })
    } else {
        if positionals.len() > 1 {
            bail!(
                "Unexpected argument '{}'. Run 'tarkik --help' for usage.",
                positionals[1]
            );
        }
        let target_dir = positionals.into_iter().next().map(PathBuf::from);
        Ok(CliAction::Run {
            target_dir,
            impact_target: None,
            persist,
        })
    }
}

fn print_help() {
    println!(
        "\
Tarkik Engine v{} - Repository Intelligence & Call Graph CLI

USAGE:
  tarkik [TARGET_DIRECTORY] [--persist]
  tarkik impact <SYMBOL_OR_FILE> [TARGET_DIRECTORY] [--persist]
  tarkik --help | -h
  tarkik --version | -V

ARGS:
  [TARGET_DIRECTORY]        Repository root to analyze (defaults to current directory)
  impact <SYMBOL_OR_FILE>   Analyze blast radius and affected tests for a symbol or file

OPTIONS:
  --persist                 Persist graph, symbols, and Zstd snapshots to .tarkik/tarkik.db
  -h, --help                Print help information
  -V, --version             Print version information",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() -> Result<()> {
    let action = parse_args(env::args())?;

    let (target_dir_opt, impact_target, persist_flag) = match action {
        CliAction::Help => {
            print_help();
            return Ok(());
        }
        CliAction::Version => {
            println!("tarkik {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        CliAction::Run {
            target_dir,
            impact_target,
            persist,
        } => (target_dir, impact_target, persist),
    };

    tracing_subscriber::fmt::init();

    let target_dir = match target_dir_opt {
        Some(dir) => dir,
        None => env::current_dir().context("failed to determine current directory")?,
    };
    if !target_dir.is_dir() {
        bail!(
            "Target directory does not exist or is not a directory: {}",
            target_dir.display()
        );
    }

    let db_path = if persist_flag {
        let default_db = target_dir.join(".tarkik").join("tarkik.db");
        Some(default_db)
    } else {
        None
    };

    println!("============================================================");
    println!(" Tarkik Engine v{} - Full-Stack 5-Phase Pipeline", env!("CARGO_PKG_VERSION"));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn to_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn test_cli_help_and_version_flags() {
        assert_eq!(parse_args(to_args(&["tarkik", "--help"])).unwrap(), CliAction::Help);
        assert_eq!(parse_args(to_args(&["tarkik", "-h"])).unwrap(), CliAction::Help);
        assert_eq!(parse_args(to_args(&["tarkik", "--version"])).unwrap(), CliAction::Version);
        assert_eq!(parse_args(to_args(&["tarkik", "-V"])).unwrap(), CliAction::Version);
    }

    #[test]
    fn test_cli_default_and_persist_any_position() {
        assert_eq!(
            parse_args(to_args(&["tarkik", "--persist", "D:\\repo"])).unwrap(),
            CliAction::Run {
                target_dir: Some(PathBuf::from("D:\\repo")),
                impact_target: None,
                persist: true,
            }
        );
    }

    #[test]
    fn test_cli_impact_and_errors() {
        assert_eq!(
            parse_args(to_args(&["tarkik", "impact", "save_snapshot", "."])).unwrap(),
            CliAction::Run {
                target_dir: Some(PathBuf::from(".")),
                impact_target: Some("save_snapshot".to_string()),
                persist: false,
            }
        );
        assert!(parse_args(to_args(&["tarkik", "impact"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "--bogus"])).is_err());
    }
}
