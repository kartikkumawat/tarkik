use std::env;
use std::path::PathBuf;
use anyhow::{Context, Result};
use codegraph_filesystem::RepositoryScanner;

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let args: Vec<String> = env::args().collect();
    let target_dir = if args.len() > 1 {
        PathBuf::from(&args[1])
    } else {
        env::current_dir().context("failed to determine current directory")?
    };

    println!("CodeGraph Engine v{}", env!("CARGO_PKG_VERSION"));
    println!("Scanning target repository: {}", target_dir.display());

    let scanner = RepositoryScanner::new();
    let files = scanner
        .scan_repository(&target_dir)
        .context("failed to scan repository files")?;

    println!("Discovered and hashed {} source files.", files.len());
    for file in files.iter().take(10) {
        println!(" - [{}] {} ({} bytes)", file.revision, file.relative_path, file.size_bytes);
    }

    if files.len() > 10 {
        println!(" ... and {} more files.", files.len() - 10);
    }

    Ok(())
}

