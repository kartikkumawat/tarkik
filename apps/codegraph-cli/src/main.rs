use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use anyhow::{Context, Result};
use codegraph_language::LanguageRegistry;
use codegraph_parser::IngestionPipeline;

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let args: Vec<String> = env::args().collect();
    let target_dir = if args.len() > 1 {
        PathBuf::from(&args[1])
    } else {
        env::current_dir().context("failed to determine current directory")?
    };

    println!("============================================================");
    println!(" CodeGraph Engine v{} - End-to-End Ingestion Pipeline", env!("CARGO_PKG_VERSION"));
    println!(" Target Repository: {}", target_dir.display());
    println!("============================================================");

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = IngestionPipeline::new(registry);

    let summary = pipeline
        .ingest_repository(&target_dir)
        .context("failed to ingest repository")?;

    println!("Filesystem scan:       {} files discovered in {:.2?}", summary.total_scanned_files, summary.scan_duration);
    println!("Parallel parse:        {} source files parsed in {:.2?}", summary.source_files_parsed, summary.parse_duration);
    println!("Total lines analyzed:  {}", summary.total_source_lines);
    println!("Symbols extracted:     {}", summary.total_declarations);
    println!("Imports discovered:    {}", summary.total_imports);
    println!("Syntax errors:         {}", summary.total_syntax_errors);
    println!("Pipeline throughput:   {:.2} lines/sec ({:.2} files/sec)", summary.lines_per_second(), summary.files_per_second());
    println!("Total elapsed time:    {:.2?}", summary.total_duration);
    println!("============================================================");

    Ok(())
}
