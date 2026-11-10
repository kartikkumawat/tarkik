use std::env;
use std::io::{self, BufReader, BufWriter};
use std::path::PathBuf;
use std::sync::Arc;
use anyhow::{Context, Result};
use tracing::info;

use codegraph_mcp::{McpServer, McpState};

fn main() -> Result<()> {
    // Direct all diagnostic logging to stderr so stdout is reserved for JSON-RPC 2.0 messages
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive(tracing::Level::INFO.into()),
        )
        .init();

    let args: Vec<String> = env::args().collect();
    let target_dir = if args.len() > 1 && !args[1].starts_with("--") {
        PathBuf::from(&args[1])
    } else {
        env::current_dir().context("Failed to determine current directory")?
    };

    let persist_flag = args.iter().any(|a| a == "--persist");
    let persist_path = if persist_flag {
        let db_file = target_dir.join(".codegraph").join("codegraph.db");
        Some(db_file)
    } else {
        None
    };

    info!(
        "Starting CodeGraph MCP server for repository: {}",
        target_dir.display()
    );

    let state = McpState::initialize(&target_dir, persist_path.as_deref())
        .context("Failed to initialize CodeGraph analysis state")?;

    info!(
        "CodeGraph MCP engine ready: {} files, {} symbols, {} edges",
        state.summary.source_files_analyzed,
        state.summary.total_symbols_indexed,
        state.graph.edge_count()
    );

    let server = McpServer::new(Arc::new(state));
    let stdin = io::stdin();
    let stdout = io::stdout();

    let reader = BufReader::with_capacity(65536, stdin.lock());
    let writer = BufWriter::with_capacity(65536, stdout.lock());

    server.run(reader, writer)?;

    Ok(())
}

