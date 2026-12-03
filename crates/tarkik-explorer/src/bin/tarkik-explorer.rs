#![forbid(unsafe_code)]

//! Standalone Tarkik Explorer binary (`tarkik-explorer`).
//!
//! Launches the interactive browser Workflow & Database Explorer server for a repository.
//! By default, opens any existing `.tarkik/tarkik.db` read-only (`PRAGMA query_only = ON`)
//! and keeps live UI/watcher state in RAM (falling back to `StorageEngine::open_in_memory()`
//! on unscanned repositories). Pass `--persist` to write index and live updates to SQLite.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use tarkik_core::telemetry::TelemetryRecorder;
use tarkik_explorer::{ExplorerEngine, ExplorerServer, ExplorerStorageMode};

struct CliOptions {
    target_dir: Option<PathBuf>,
    root_file: Option<String>,
    port: u16,
    depth: usize,
    no_open: bool,
    persist: bool,
    export_html: Option<PathBuf>,
    export_md: Option<PathBuf>,
    full_project: bool,
    show_help: bool,
    show_version: bool,
}

impl Default for CliOptions {
    fn default() -> Self {
        Self {
            target_dir: None,
            root_file: None,
            port: 0,
            depth: 4,
            no_open: false,
            persist: false,
            export_html: None,
            export_md: None,
            full_project: false,
            show_help: false,
            show_version: false,
        }
    }
}

fn print_help() {
    println!(
        "tarkik-explorer {} - Standalone Interactive Workflow & DB Explorer

USAGE:
    tarkik-explorer [OPTIONS] [PATH]

ARGS:
    [PATH]                    Repository directory to explore (default: current directory)

OPTIONS:
    --root-file <PATH>        Set initial root file for Workflow Explorer (alias: --main-file)
    --port <PORT>             Loopback HTTP port to bind (default: 0 for ephemeral port)
    --no-open                 Do not automatically open the browser
    --persist                 Write index and live watcher updates to .tarkik/tarkik.db
                              (default: read-only on existing DB / in-memory on unscanned repo)
    --export-html <FILE>      Export standalone single-file HTML workflow snapshot and exit
    --export-md <FILE>        Export GitHub-Flavored Markdown documentation and exit
    --depth <N>               Max workflow call depth for exports (default: 4)
    --project                 Export full-project workflow scope instead of single-file scope
    -h, --help                Print help information
    -V, --version             Print version information",
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_args() -> Result<CliOptions, String> {
    let mut opts = CliOptions::default();
    let mut args = env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                opts.show_help = true;
                return Ok(opts);
            }
            "-V" | "--version" => {
                opts.show_version = true;
                return Ok(opts);
            }
            "--no-open" => opts.no_open = true,
            "--persist" => opts.persist = true,
            "--project" => opts.full_project = true,
            "--root-file" | "--main-file" => {
                let val = args
                    .next()
                    .ok_or_else(|| format!("missing value for {arg}"))?;
                opts.root_file = Some(val);
            }
            "--port" => {
                let val = args.next().ok_or("missing value for --port")?;
                opts.port = val
                    .parse::<u16>()
                    .map_err(|_| format!("invalid --port value: '{val}'"))?;
            }
            "--depth" => {
                let val = args.next().ok_or("missing value for --depth")?;
                opts.depth = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --depth value: '{val}'"))?;
            }
            "--export-html" => {
                let val = args.next().ok_or("missing value for --export-html")?;
                opts.export_html = Some(PathBuf::from(val));
            }
            "--export-md" => {
                let val = args.next().ok_or("missing value for --export-md")?;
                opts.export_md = Some(PathBuf::from(val));
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option: '{other}'"));
            }
            positional => {
                if opts.target_dir.is_some() {
                    return Err(format!("unexpected positional argument: '{positional}'"));
                }
                opts.target_dir = Some(PathBuf::from(positional));
            }
        }
    }

    Ok(opts)
}

fn resolve_target_dir(opt: Option<PathBuf>) -> Result<PathBuf, String> {
    let dir = match opt {
        Some(p) => p,
        None => env::current_dir().map_err(|e| format!("failed to get current directory: {e}"))?,
    };
    if !dir.is_dir() {
        return Err(format!("'{}' is not an existing directory", dir.display()));
    }
    dir.canonicalize()
        .map_err(|e| format!("failed to resolve '{}': {e}", dir.display()))
}

fn validate_loopback_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("http://127.0.0.1:")
        .or_else(|| url.strip_prefix("http://localhost:"))
        .ok_or_else(|| format!("refusing to open non-loopback URL: {url}"))?;
    let port_str = rest.split('/').next().unwrap_or("");
    if port_str.is_empty() || !port_str.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("refusing to open malformed URL: {url}"));
    }
    Ok(())
}

fn open_in_browser(url: &str) -> Result<(), String> {
    validate_loopback_url(url)?;

    #[cfg(target_os = "windows")]
    {
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map_err(|e| format!("failed to launch browser via rundll32.exe: {e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("failed to launch browser via open: {e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("failed to launch browser via xdg-open: {e}"))?;
    }
    Ok(())
}

fn write_export_file(export_path: &Path, content: &str, label: &str) -> Result<(), String> {
    if let Some(parent) = export_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "failed to create export parent directory {}: {e}",
                    parent.display()
                )
            })?;
        }
    }
    fs::write(export_path, content.as_bytes())
        .map_err(|e| format!("failed to write {label} to {}: {e}", export_path.display()))
}

fn run(opts: CliOptions) -> Result<(), String> {
    tracing_subscriber::fmt::init();

    let target_dir = resolve_target_dir(opts.target_dir)?;
    let started = Instant::now();
    let storage_mode = if opts.persist {
        ExplorerStorageMode::Persist
    } else {
        ExplorerStorageMode::ReadOnlyOrMemory
    };

    let telemetry = if env::var_os("TARKIK_TELEMETRY").is_some() {
        TelemetryRecorder::new(target_dir.join(".tarkik/telemetry.bin"), 256)
            .ok()
            .map(Arc::new)
    } else {
        None
    };

    let engine = ExplorerEngine::open_with_options(
        &target_dir,
        opts.root_file.as_deref(),
        telemetry,
        storage_mode,
    )
    .map_err(|e| {
        format!(
            "failed to initialize Tarkik Explorer for {}: {e}",
            target_dir.display()
        )
    })?;

    let overview = engine.get_overview();
    let active_root = overview.active_root_file.as_deref().unwrap_or("(auto)");

    if opts.export_html.is_some() || opts.export_md.is_some() {
        let scope = if opts.full_project { "project" } else { "file" };
        println!("============================================================");
        println!(
            " Tarkik Explorer v{} - Documentation & Workflow Export",
            env!("CARGO_PKG_VERSION")
        );
        println!(
            " Repository:    {} ({})",
            overview.repo_name,
            target_dir.display()
        );
        println!(" Active Root:   {} (scope: {scope})", active_root);
        println!(
            " Coverage:      {} files, {} symbols, {} edges, {} schemas, {} DB ops",
            overview.total_files,
            overview.total_symbols,
            overview.total_edges,
            overview.total_schemas,
            overview.total_db_operations
        );

        if let Some(export_path) = opts.export_html {
            let html = engine
                .export_standalone_html_with_scope(opts.root_file.as_deref(), opts.depth, scope)
                .map_err(|e| format!("failed to export standalone HTML snapshot: {e}"))?;
            write_export_file(&export_path, &html, "HTML snapshot")?;
            println!(
                " Exported HTML: {} ({:.1} KB in {:.2?})",
                export_path.display(),
                html.len() as f64 / 1024.0,
                started.elapsed()
            );
        }

        if let Some(md_path) = opts.export_md {
            let md = engine
                .export_markdown_docs(opts.root_file.as_deref(), opts.depth, opts.full_project)
                .map_err(|e| format!("failed to export Markdown documentation: {e}"))?;
            write_export_file(&md_path, &md, "Markdown documentation")?;
            println!(
                " Exported Docs: {} ({:.1} KB in {:.2?})",
                md_path.display(),
                md.len() as f64 / 1024.0,
                started.elapsed()
            );
        }

        println!("============================================================");
        return Ok(());
    }

    let server = ExplorerServer::start(Arc::clone(&engine), opts.port)
        .map_err(|e| format!("failed to start Tarkik Explorer loopback HTTP server: {e}"))?;
    let url = server.url();

    let storage_label = if engine.is_persisting() {
        "Persistent (.tarkik/tarkik.db)"
    } else if engine.has_read_only_db() {
        "Read-only (.tarkik/tarkik.db, PRAGMA query_only = ON) + RAM live state"
    } else {
        "In-memory RAM (no .tarkik/tarkik.db; pass --persist to write)"
    };

    println!("============================================================");
    println!(
        " Tarkik Explorer v{} - Interactive Workflow & DB UI",
        env!("CARGO_PKG_VERSION")
    );
    println!(
        " Repository:    {} ({})",
        overview.repo_name,
        target_dir.display()
    );
    println!(" Active Root:   {}", active_root);
    println!(" Storage Mode:  {}", storage_label);
    println!(
        " Coverage:      {} files, {} symbols, {} edges, {} schemas, {} DB ops",
        overview.total_files,
        overview.total_symbols,
        overview.total_edges,
        overview.total_schemas,
        overview.total_db_operations
    );
    println!(" Explorer URL:  {}", url);
    println!(" Startup Time:  {:.2?}", started.elapsed());
    if server.is_watcher_active() {
        println!(" Live Reload:   Enabled (file edits refresh browser automatically)");
    } else {
        println!(" Live Reload:   Disabled (constrained hardware tier or TARKIK_ENABLE_WATCHER=0)");
    }
    println!("------------------------------------------------------------");
    println!(" Press Ctrl+C to stop the Tarkik Explorer server.");
    println!("============================================================");

    if !opts.no_open {
        if let Err(err) = open_in_browser(&url) {
            eprintln!("Warning: could not auto-open browser ({err}). Open {url} manually.");
        }
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to build Tokio signal runtime: {e}"))?;

    rt.block_on(async {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sigterm = signal(SignalKind::terminate()).ok();
            tokio::select! {
                res = tokio::signal::ctrl_c() => {
                    if let Err(e) = res {
                        eprintln!("Warning: Ctrl+C signal listener failed: {e}");
                    }
                }
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
            }
        }
        #[cfg(not(unix))]
        {
            if let Err(e) = tokio::signal::ctrl_c().await {
                eprintln!("Warning: Ctrl+C signal listener failed: {e}");
            }
        }
        println!("\nShutdown signal received. Stopping Tarkik Explorer gracefully...");
    });

    server.stop();

    if opts.persist {
        let db_path = target_dir.join(".tarkik").join("tarkik.db");
        if db_path.exists() {
            if let Ok(conn) = Connection::open(&db_path) {
                let _ = conn.busy_timeout(Duration::from_millis(2000));
                if let Err(e) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
                    eprintln!("Warning: WAL checkpoint failed: {e}");
                }
            }
        }
    }

    Ok(())
}

fn main() -> ExitCode {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            eprintln!("Run 'tarkik-explorer --help' for usage.");
            return ExitCode::FAILURE;
        }
    };

    if opts.show_help {
        print_help();
        return ExitCode::SUCCESS;
    }

    if opts.show_version {
        println!("tarkik-explorer {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    match run(opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
