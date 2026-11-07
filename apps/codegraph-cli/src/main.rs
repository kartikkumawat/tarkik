use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use anyhow::{Context, Result};
use codegraph_filesystem::RepositoryScanner;
use codegraph_language::LanguageRegistry;
use codegraph_parser::ParserPool;

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let args: Vec<String> = env::args().collect();
    let target_dir = if args.len() > 1 {
        PathBuf::from(&args[1])
    } else {
        env::current_dir().context("failed to determine current directory")?
    };

    println!("============================================================");
    println!(" CodeGraph Engine v{} - Syntax Parsing & Symbol Extraction", env!("CARGO_PKG_VERSION"));
    println!(" Target Repository: {}", target_dir.display());
    println!("============================================================");

    let start = Instant::now();

    let scanner = RepositoryScanner::new();
    let files = scanner
        .scan_repository(&target_dir)
        .context("failed to scan repository files")?;

    let scan_duration = start.elapsed();
    println!("Filesystem scan: {} files discovered and hashed in {:.2?}", files.len(), scan_duration);

    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));

    let parse_start = Instant::now();
    let mut parsed_files = 0;
    let mut total_symbols = 0;
    let mut total_imports = 0;
    let mut total_errors = 0;

    for file in &files {
        let full_path = target_dir.join(&file.relative_path);
        if let Some(adapter) = registry.get_for_path(&full_path) {
            let lang = adapter.language();
            if let Ok(source) = fs::read_to_string(&full_path) {
                if let Ok(parsed) = pool.parse_source(lang, &source) {
                    parsed_files += 1;
                    total_symbols += parsed.declarations.len();
                    total_imports += parsed.imports.len();
                    total_errors += parsed.syntax_errors.len();
                }
            }
        }
    }

    let parse_duration = parse_start.elapsed();
    println!("Parsing & extraction: {} source files parsed in {:.2?}", parsed_files, parse_duration);
    println!("Total symbols extracted: {}", total_symbols);
    println!("Total imports discovered: {}", total_imports);
    println!("Syntax errors encountered: {}", total_errors);
    println!("Total elapsed time: {:.2?}", start.elapsed());
    println!("============================================================");

    Ok(())
}
