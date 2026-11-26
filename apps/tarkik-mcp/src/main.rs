use anyhow::{bail, Context, Result};
use std::env;
use std::io::{self, BufReader, BufWriter};
use std::path::PathBuf;
use std::sync::Arc;
use tracing::info;

use tarkik_mcp::{McpServer, McpState};

#[derive(Debug, PartialEq, Eq)]
enum McpCliAction {
    Help,
    Version,
    Serve {
        target_dir: Option<PathBuf>,
        persist: bool,
    },
}

fn parse_args<I>(args: I) -> Result<McpCliAction>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _program = iter.next();

    let mut persist = false;
    let mut target_dir: Option<PathBuf> = None;

    for arg in iter {
        match arg.as_str() {
            "-h" | "--help" => return Ok(McpCliAction::Help),
            "-V" | "--version" => return Ok(McpCliAction::Version),
            "--persist" => persist = true,
            _ if arg.starts_with('-') => {
                bail!("Unknown option '{arg}'. Run 'tarkik-mcp --help' for usage.");
            }
            _ => {
                if target_dir.is_some() {
                    bail!("Unexpected argument '{arg}'. Run 'tarkik-mcp --help' for usage.");
                }
                target_dir = Some(PathBuf::from(arg));
            }
        }
    }

    Ok(McpCliAction::Serve {
        target_dir,
        persist,
    })
}

fn print_help() {
    println!(
        "\
Tarkik MCP v{} - Model Context Protocol JSON-RPC 2.0 Stdio Server

USAGE:
  tarkik-mcp [TARGET_DIRECTORY] [--persist]
  tarkik-mcp --help | -h
  tarkik-mcp --version | -V

ARGS:
  [TARGET_DIRECTORY]   Repository root to index and serve (defaults to current directory)

OPTIONS:
  --persist            Persist graph and symbols to .tarkik/tarkik.db
  -h, --help           Print help information
  -V, --version        Print version information",
        env!("CARGO_PKG_VERSION")
    );
}

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

unsafe extern "C" fn ts_malloc(size: usize) -> *mut std::ffi::c_void {
    // SAFETY: Forward Tree-sitter C allocation to mimalloc.
    unsafe { libmimalloc_sys::mi_malloc(size) }
}

unsafe extern "C" fn ts_calloc(count: usize, size: usize) -> *mut std::ffi::c_void {
    // SAFETY: Forward Tree-sitter C zero-initialized allocation to mimalloc.
    unsafe { libmimalloc_sys::mi_calloc(count, size) }
}

unsafe extern "C" fn ts_realloc(ptr: *mut std::ffi::c_void, size: usize) -> *mut std::ffi::c_void {
    // SAFETY: Forward Tree-sitter C reallocation to mimalloc.
    unsafe { libmimalloc_sys::mi_realloc(ptr, size) }
}

unsafe extern "C" fn ts_free(ptr: *mut std::ffi::c_void) {
    // SAFETY: Forward Tree-sitter C deallocation to mimalloc.
    unsafe { libmimalloc_sys::mi_free(ptr) }
}

fn init_allocator() {
    // SAFETY: Called on the first line of main() before any Tree-sitter Parser or Tree exists.
    unsafe {
        tree_sitter::set_allocator(
            Some(ts_malloc),
            Some(ts_calloc),
            Some(ts_realloc),
            Some(ts_free),
        );
        // `mi_option_purge_delay` = 15 in mimalloc's `mi_option_e` enum (between `eager_commit_delay` = 14 and `use_numa_nodes` = 16).
        const MI_OPTION_PURGE_DELAY: libmimalloc_sys::mi_option_t = 15;
        libmimalloc_sys::mi_option_set(MI_OPTION_PURGE_DELAY, 100);
    }
}

fn reclaim_mimalloc_pages() {
    rayon::broadcast(|_| {
        // SAFETY: Force-reclaim thread-local mimalloc segments across all Rayon workers.
        unsafe { libmimalloc_sys::mi_collect(true) };
    });
    // SAFETY: Force-reclaim main-thread mimalloc segments.
    unsafe { libmimalloc_sys::mi_collect(true) };
}

fn main() -> Result<()> {
    init_allocator();
    let action = parse_args(env::args())?;
    let (target_dir_opt, persist_flag) = match action {
        McpCliAction::Help => {
            print_help();
            return Ok(());
        }
        McpCliAction::Version => {
            println!("tarkik-mcp {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        McpCliAction::Serve {
            target_dir,
            persist,
        } => (target_dir, persist),
    };

    // Direct all diagnostic logging to stderr via non-blocking appender so stdout is reserved for JSON-RPC 2.0 messages.
    // `_log_guard` is held until main() exits so buffered logs flush cleanly.
    let (non_blocking_stderr, _log_guard) = tracing_appender::non_blocking(io::stderr());
    tracing_subscriber::fmt()
        .with_writer(non_blocking_stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive(tracing::Level::INFO.into()),
        )
        .init();

    let target_dir = match target_dir_opt {
        Some(dir) => dir,
        None => env::current_dir().context("Failed to determine current directory")?,
    };
    if !target_dir.is_dir() {
        bail!(
            "Target directory does not exist or is not a directory: {}",
            target_dir.display()
        );
    }

    let persist_path = if persist_flag {
        let db_file = target_dir.join(".tarkik").join("tarkik.db");
        Some(db_file)
    } else {
        None
    };

    info!(
        "Starting Tarkik MCP server for repository: {}",
        target_dir.display()
    );

    let state = McpState::initialize(&target_dir, persist_path.as_deref())
        .context("Failed to initialize Tarkik analysis state")?;
    reclaim_mimalloc_pages();

    info!(
        "Tarkik MCP engine ready: {} files, {} symbols, {} edges",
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

#[cfg(test)]
mod tests {
    use super::*;

    fn to_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn test_mcp_cli_help_and_version() {
        assert_eq!(
            parse_args(to_args(&["tarkik-mcp", "--help"])).unwrap(),
            McpCliAction::Help
        );
        assert_eq!(
            parse_args(to_args(&["tarkik-mcp", "-V"])).unwrap(),
            McpCliAction::Version
        );
    }

    #[test]
    fn test_mcp_cli_serve_and_errors() {
        assert_eq!(
            parse_args(to_args(&["tarkik-mcp", "--persist", "."])).unwrap(),
            McpCliAction::Serve {
                target_dir: Some(PathBuf::from(".")),
                persist: true,
            }
        );
        assert!(parse_args(to_args(&["tarkik-mcp", "--unknown"])).is_err());
    }
}
