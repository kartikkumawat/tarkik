use anyhow::{bail, Context, Result};
use std::env;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::info;

use tarkik_mcp::{McpServer, McpState, McpToolset};

#[derive(Debug, PartialEq, Eq)]
enum McpCliAction {
    Help,
    Version,
    PrintManifestHash {
        allow_writes: bool,
        toolset: McpToolset,
    },
    Serve {
        target_dir: Option<PathBuf>,
        persist: bool,
        storage_quota_mb: Option<u64>,
        allow_writes: bool,
        toolset: McpToolset,
    },
}

fn take_flag_value<I>(flag: &str, inline: Option<&str>, iter: &mut I) -> Result<String>
where
    I: Iterator<Item = String>,
{
    if let Some(val) = inline {
        if val.is_empty() {
            bail!("Missing value for option '{flag}'. Run 'tarkik-mcp --help' for usage.");
        }
        return Ok(val.to_string());
    }
    iter.next().ok_or_else(|| {
        anyhow::anyhow!("Missing value for option '{flag}'. Run 'tarkik-mcp --help' for usage.")
    })
}

fn parse_args<I>(args: I) -> Result<McpCliAction>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _program = iter.next();

    let mut persist = false;
    let mut allow_writes = false;
    let mut print_manifest_hash = false;
    let mut toolset = McpToolset::Legacy;
    let mut storage_quota_mb: Option<u64> = None;
    let mut target_dir: Option<PathBuf> = None;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(McpCliAction::Help),
            "-V" | "--version" => return Ok(McpCliAction::Version),
            "--print-manifest-hash" => print_manifest_hash = true,
            "--persist" => persist = true,
            "--allow-writes" => allow_writes = true,
            "--toolset" => {
                let raw = take_flag_value("--toolset", None, &mut iter)?;
                toolset = match raw.as_str() {
                    "legacy" => McpToolset::Legacy,
                    "compact" => McpToolset::Compact,
                    other => bail!("Invalid --toolset '{other}'. Expected 'legacy' or 'compact'."),
                };
            }
            _ if arg.starts_with("--toolset=") => {
                let val = arg.strip_prefix("--toolset=").unwrap_or("");
                let raw = take_flag_value("--toolset", Some(val), &mut iter)?;
                toolset = match raw.as_str() {
                    "legacy" => McpToolset::Legacy,
                    "compact" => McpToolset::Compact,
                    other => bail!("Invalid --toolset '{other}'. Expected 'legacy' or 'compact'."),
                };
            }
            "--profile" => {}
            "--storage-quota-mb" => {
                let raw = take_flag_value("--storage-quota-mb", None, &mut iter)?;
                let mb = raw.parse::<u64>().with_context(|| {
                    format!("Invalid --storage-quota-mb '{raw}'. Expected positive integer")
                })?;
                if mb == 0 {
                    bail!("--storage-quota-mb must be at least 1.");
                }
                storage_quota_mb = Some(mb);
            }
            _ if arg.starts_with("--storage-quota-mb=") => {
                let val = arg.strip_prefix("--storage-quota-mb=").unwrap_or("");
                let raw = take_flag_value("--storage-quota-mb", Some(val), &mut iter)?;
                let mb = raw.parse::<u64>().with_context(|| {
                    format!("Invalid --storage-quota-mb '{raw}'. Expected positive integer")
                })?;
                if mb == 0 {
                    bail!("--storage-quota-mb must be at least 1.");
                }
                storage_quota_mb = Some(mb);
            }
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

    if print_manifest_hash {
        return Ok(McpCliAction::PrintManifestHash {
            allow_writes,
            toolset,
        });
    }

    Ok(McpCliAction::Serve {
        target_dir,
        persist,
        storage_quota_mb,
        allow_writes,
        toolset,
    })
}

fn print_help() {
    println!(
        "\
Tarkik MCP v{} - Model Context Protocol JSON-RPC 2.0 Stdio Server

USAGE:
  tarkik-mcp [TARGET_DIRECTORY] [--persist] [--storage-quota-mb <MB>] [--profile] [--allow-writes]
  tarkik-mcp --print-manifest-hash [--allow-writes]
  tarkik-mcp --help | -h
  tarkik-mcp --version | -V

ARGS:
  [TARGET_DIRECTORY]        Repository root to index and serve (defaults to current directory)

OPTIONS:
  --persist                 Persist graph and symbols to .tarkik/tarkik.db
  --storage-quota-mb <MB>   Maximum .tarkik storage quota in MiB (default: 256 or TARKIK_STORAGE_QUOTA_MB)
  --profile                 Enable SystemProfiler NDJSON disk writes (or set TARKIK_PROFILE=1)
  --allow-writes            Enable edit_lines mutating tool
  --print-manifest-hash     Print deterministic SHA-256 hex digest of registered tool catalog and exit
  -h, --help                Print help information
  -V, --version             Print version information",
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

fn default_profile_log_path() -> PathBuf {
    let base = env::var("LOCALAPPDATA")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("tarkik").join("tarkik-profile.jsonl")
}

fn main() -> Result<()> {
    init_allocator();
    let action = parse_args(env::args())?;
    let (target_dir_opt, persist_flag, storage_quota_mb, allow_writes, toolset) = match action {
        McpCliAction::Help => {
            print_help();
            return Ok(());
        }
        McpCliAction::Version => {
            println!("tarkik-mcp {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        McpCliAction::PrintManifestHash {
            allow_writes,
            toolset,
        } => {
            println!(
                "{}",
                tarkik_mcp::manifest_hash_for_toolset(allow_writes, toolset)
            );
            return Ok(());
        }
        McpCliAction::Serve {
            target_dir,
            persist,
            storage_quota_mb,
            allow_writes,
            toolset,
        } => (target_dir, persist, storage_quota_mb, allow_writes, toolset),
    };

    let hw = tarkik_core::HardwareProfile::global();
    let _profiler = tarkik_core::SystemProfiler::new(default_profile_log_path(), hw.clone());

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

    let state = McpState::initialize_with_options(
        &target_dir,
        persist_path.as_deref(),
        storage_quota_mb,
        allow_writes,
    )
    .context("Failed to initialize Tarkik analysis state")?
    .with_toolset(toolset);
    reclaim_mimalloc_pages();

    info!(
        "Tarkik MCP engine ready: {} files, {} symbols, {} edges",
        state.summary.source_files_analyzed,
        state.summary.total_symbols_indexed,
        state.graph.edge_count()
    );

    let server = McpServer::new(Arc::new(state));

    #[cfg(feature = "async-server")]
    {
        let adaptive = tarkik_core::AdaptiveConfig::from_tier(hw.resource_tier);
        let runtime = tarkik_core::build_runtime(&adaptive)
            .context("Failed to build Tokio runtime for MCP")?;

        let run_result = runtime.block_on(async {
            let shutdown = tokio_util::sync::CancellationToken::new();
            let sd = shutdown.clone();

            tokio::spawn(async move {
                #[cfg(unix)]
                {
                    use tokio::signal::unix::{signal, SignalKind};
                    let mut sigterm = signal(SignalKind::terminate()).ok();
                    tokio::select! {
                        res = tokio::signal::ctrl_c() => {
                            if res.is_ok() {
                                info!("Received Ctrl+C, shutting down MCP server...");
                                sd.cancel();
                            }
                        }
                        _ = async {
                            if let Some(ref mut s) = sigterm {
                                s.recv().await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        } => {
                            info!("Received SIGTERM, shutting down MCP server...");
                            sd.cancel();
                        }
                    }
                }
                #[cfg(not(unix))]
                {
                    if tokio::signal::ctrl_c().await.is_ok() {
                        info!("Received Ctrl+C, shutting down MCP server...");
                        sd.cancel();
                    }
                }
            });

            let stdin = tokio::io::BufReader::with_capacity(65536, tokio::io::stdin());
            let stdout = tokio::io::BufWriter::with_capacity(65536, tokio::io::stdout());

            server.run_async(stdin, stdout, shutdown).await
        });

        // Shutdown runtime in background so an outstanding blocking `tokio::io::stdin()` read
        // cannot hang process exit after cooperative CancellationToken shutdown.
        runtime.shutdown_background();
        run_result?;
    }

    #[cfg(not(feature = "async-server"))]
    {
        server.run_stdio()?;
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
    fn test_mcp_cli_help_and_version() {
        assert_eq!(
            parse_args(to_args(&["tarkik-mcp", "--help"])).unwrap(),
            McpCliAction::Help
        );
        assert_eq!(
            parse_args(to_args(&["tarkik-mcp", "-V"])).unwrap(),
            McpCliAction::Version
        );
        assert_eq!(
            parse_args(to_args(&["tarkik-mcp", "--print-manifest-hash"])).unwrap(),
            McpCliAction::PrintManifestHash {
                allow_writes: false,
                toolset: McpToolset::Legacy,
            }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik-mcp",
                "--print-manifest-hash",
                "--toolset=compact"
            ]))
            .unwrap(),
            McpCliAction::PrintManifestHash {
                allow_writes: false,
                toolset: McpToolset::Compact,
            }
        );
    }

    #[test]
    fn test_mcp_cli_serve_and_errors() {
        assert_eq!(
            parse_args(to_args(&["tarkik-mcp", "--persist", "."])).unwrap(),
            McpCliAction::Serve {
                target_dir: Some(PathBuf::from(".")),
                persist: true,
                storage_quota_mb: None,
                allow_writes: false,
                toolset: McpToolset::Legacy,
            }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik-mcp",
                "--persist",
                "--storage-quota-mb",
                "128",
                "--toolset",
                "compact",
                "--profile",
                "."
            ]))
            .unwrap(),
            McpCliAction::Serve {
                target_dir: Some(PathBuf::from(".")),
                persist: true,
                storage_quota_mb: Some(128),
                allow_writes: false,
                toolset: McpToolset::Compact,
            }
        );
        assert!(parse_args(to_args(&["tarkik-mcp", "--toolset=invalid"])).is_err());
        assert!(parse_args(to_args(&["tarkik-mcp", "--unknown"])).is_err());
    }
}
