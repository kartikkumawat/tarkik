mod capability;
mod diagnose;
mod installer;
mod spec_check;

use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tarkik_analyzer::{
    analyze_dead_code_sccs, AnalysisReport, DeadCodeReport, DiagnosticSeverity, StaticAnalyzer,
};
use tarkik_core::{FileId, Position, Span, SymbolId};
#[cfg(feature = "bundled-explorer")]
use tarkik_explorer::{ExplorerEngine, ExplorerServer};
use tarkik_graph::{detect_cycles, GraphBuilder, TarkikGraph};
use tarkik_impact::{
    build_review_pack, ControlPlanePolicy, ImpactAnalyzer, ProofFinding, ReviewProofBundle,
    SpecCheckEvidence, TestSliceConfidence,
};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_semantic::symbol_table::{
    confidence_from_u8, confidence_to_u8, symbol_kind_from_u8, symbol_kind_to_u8,
    visibility_from_u8, visibility_to_u8,
};
use tarkik_semantic::{
    DirtySourceFile, ProcessedFileReport, ScopeId, SemanticIngestionSummary, SemanticPipeline,
    SymbolRecord,
};
use tarkik_storage::{
    sync_git_history_incremental, DeltaEdgeRow, DeltaSymbolRow, IncrementalDbDelta,
    PersistedFileMeta, SnapshotMetadata, StorageEngine,
};

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Help,
    Version,
    BuildInfo,
    Symbols {
        target_dir: Option<PathBuf>,
        kinds: Vec<String>,
        limit: usize,
        json: bool,
    },
    ProfileReport {
        log_path: Option<PathBuf>,
    },
    TelemetryDump {
        file_path: Option<PathBuf>,
        top_slow: bool,
        top_mem: bool,
    },
    Audit {
        target_dir: Option<PathBuf>,
        json: bool,
        no_tests: bool,
        min_severity: Option<DiagnosticSeverity>,
        online: bool,
    },
    Flow {
        target: String,
        target_dir: Option<PathBuf>,
        dfg: bool,
        json: bool,
    },
    Pack {
        target: String,
        target_dir: Option<PathBuf>,
        budget: usize,
        session: Option<String>,
        reset_session: bool,
        cache_mode: tarkik_context::CacheMode,
        json: bool,
    },
    FindReusable {
        query: String,
        target_dir: Option<PathBuf>,
        json: bool,
    },
    ContextLint {
        target_dir: Option<PathBuf>,
        json: bool,
    },
    TraceImport {
        lcov_path: PathBuf,
        test_id: Option<String>,
        target_dir: Option<PathBuf>,
        json: bool,
    },
    ImpactTests {
        target: String,
        target_dir: Option<PathBuf>,
        tests_only: bool,
        json: bool,
    },
    ReviewPack {
        target_dir: Option<PathBuf>,
        diff_range: String,
        json: bool,
    },
    ReviewProof {
        target_dir: Option<PathBuf>,
        diff_range: String,
        fail_on_unverified: bool,
        strict_checkpoint: bool,
        json: bool,
    },
    Run {
        target_dir: Option<PathBuf>,
        impact_target: Option<String>,
        persist: bool,
        storage_quota_mb: Option<u64>,
        no_fts: bool,
        full_text: bool,
        json: bool,
    },
    Ui {
        target_dir: Option<PathBuf>,
        root_file: Option<String>,
        port: u16,
        depth: usize,
        no_open: bool,
        export_html: Option<PathBuf>,
        export_md: Option<PathBuf>,
        full_project: bool,
    },
    PluginDispatch {
        plugin: String,
        args: Vec<String>,
        yes: bool,
    },
    Mcp {
        target_dir: Option<PathBuf>,
        persist: bool,
        storage_quota_mb: Option<u64>,
        allow_writes: bool,
        emit_cursorrules: bool,
        emit_claude_md: bool,
        force: bool,
        compact: bool,
    },
    PluginInstall {
        name: String,
        version: Option<String>,
        yes: bool,
    },
    PluginList,
    LangInstall {
        lang: String,
        version: Option<String>,
        yes: bool,
    },
    LangList,
    LangSetActive {
        lang: String,
        active: bool,
    },
    Capability {
        subcommand: String,
        target_dir: Option<PathBuf>,
        strict: bool,
        json: bool,
    },
    Update(installer::UpdateOptions),
    DiagnoseTrace {
        trace_path: PathBuf,
        repo_dir: Option<PathBuf>,
    },
    CheckSpec {
        repo_dir: Option<PathBuf>,
        yes: bool,
    },
}

fn parse_severity(s: &str) -> Result<DiagnosticSeverity> {
    match s.to_ascii_lowercase().as_str() {
        "suggestion" | "info" => Ok(DiagnosticSeverity::Suggestion),
        "warning" | "warn" => Ok(DiagnosticSeverity::Warning),
        "error" | "err" => Ok(DiagnosticSeverity::Error),
        _ => bail!("Invalid severity '{s}'. Expected one of: suggestion, warning, error."),
    }
}

fn take_flag_value<I>(flag: &str, inline: Option<&str>, iter: &mut I) -> Result<String>
where
    I: Iterator<Item = String>,
{
    if let Some(val) = inline {
        if val.is_empty() {
            bail!("Missing value for option '{flag}'. Run 'tarkik --help' for usage.");
        }
        return Ok(val.to_string());
    }
    iter.next().ok_or_else(|| {
        anyhow::anyhow!("Missing value for option '{flag}'. Run 'tarkik --help' for usage.")
    })
}

fn parse_args<I>(args: I) -> Result<CliAction>
where
    I: IntoIterator<Item = String>,
{
    let args_vec: Vec<String> = args.into_iter().collect();
    let is_builtin_trace_import = args_vec.get(1).map(String::as_str) == Some("trace")
        && args_vec.get(2).is_some_and(|arg| {
            arg == "import"
                || arg == "--lcov"
                || arg.starts_with("--lcov=")
                || arg == "--test"
                || arg.starts_with("--test=")
        });
    let mut iter = args_vec.into_iter().peekable();
    let _program = iter.next();

    if !is_builtin_trace_import && matches!(iter.peek().map(String::as_str), Some("scip" | "trace"))
    {
        let plugin = iter.next().expect("peeked plugin name");
        let mut yes = false;
        let mut forwarded = Vec::new();
        for arg in iter {
            if arg == "--yes" || arg == "-y" {
                yes = true;
            } else {
                forwarded.push(arg);
            }
        }
        return Ok(CliAction::PluginDispatch {
            plugin,
            args: forwarded,
            yes,
        });
    }

    if iter.peek().map(String::as_str) == Some("mcp") {
        let _ = iter.next();
        let mut target_dir: Option<PathBuf> = None;
        let mut persist = false;
        let mut storage_quota_mb: Option<u64> = None;
        let mut allow_writes = false;
        let mut emit_cursorrules = false;
        let mut emit_claude_md = false;
        let mut force = false;
        let mut compact = false;
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "-h" | "--help" => return Ok(CliAction::Help),
                "-V" | "--version" => return Ok(CliAction::Version),
                "--persist" => persist = true,
                "--allow-writes" => allow_writes = true,
                "--emit-cursorrules" => emit_cursorrules = true,
                "--emit-claude-md" => emit_claude_md = true,
                "--force" => force = true,
                "--toolset" => {
                    let raw = take_flag_value("--toolset", None, &mut iter)?;
                    match raw.as_str() {
                        "compact" => compact = true,
                        "legacy" => compact = false,
                        other => {
                            bail!("Invalid --toolset '{other}'. Expected 'legacy' or 'compact'.")
                        }
                    }
                }
                _ if arg.starts_with("--toolset=") => {
                    let val = arg.strip_prefix("--toolset=").unwrap_or("");
                    let raw = take_flag_value("--toolset", Some(val), &mut iter)?;
                    match raw.as_str() {
                        "compact" => compact = true,
                        "legacy" => compact = false,
                        other => {
                            bail!("Invalid --toolset '{other}'. Expected 'legacy' or 'compact'.")
                        }
                    }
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
                    bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
                }
                _ => {
                    if target_dir.is_some() {
                        bail!("Unexpected argument '{arg}'. Run 'tarkik --help' for usage.");
                    }
                    target_dir = Some(PathBuf::from(arg));
                }
            }
        }
        return Ok(CliAction::Mcp {
            target_dir,
            persist,
            storage_quota_mb,
            allow_writes,
            emit_cursorrules,
            emit_claude_md,
            force,
            compact,
        });
    }

    if iter.peek().map(String::as_str) == Some("plugin") {
        let _ = iter.next();
        match iter.next().as_deref() {
            Some("list") => {
                if let Some(arg) = iter.next() {
                    if matches!(arg.as_str(), "-h" | "--help") {
                        return Ok(CliAction::Help);
                    }
                    bail!("Unexpected argument '{arg}' after 'tarkik plugin list'.");
                }
                return Ok(CliAction::PluginList);
            }
            Some("install") => {
                let mut name: Option<String> = None;
                let mut version: Option<String> = None;
                let mut yes = false;
                while let Some(arg) = iter.next() {
                    match arg.as_str() {
                        "-h" | "--help" => return Ok(CliAction::Help),
                        "-V" => return Ok(CliAction::Version),
                        "--yes" | "-y" => yes = true,
                        "--version" => {
                            version = Some(take_flag_value("--version", None, &mut iter)?);
                        }
                        _ if arg.starts_with("--version=") => {
                            let val = arg.strip_prefix("--version=").unwrap_or("");
                            version = Some(take_flag_value("--version", Some(val), &mut iter)?);
                        }
                        _ if arg.starts_with('-') => {
                            bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
                        }
                        _ => {
                            if name.is_some() {
                                bail!(
                                    "Unexpected argument '{arg}'. Run 'tarkik --help' for usage."
                                );
                            }
                            name = Some(arg);
                        }
                    }
                }
                let name = name.ok_or_else(|| {
                    anyhow::anyhow!("Missing plugin name. Usage: tarkik plugin install <NAME>")
                })?;
                return Ok(CliAction::PluginInstall { name, version, yes });
            }
            Some("-h" | "--help") => return Ok(CliAction::Help),
            Some(other) => {
                bail!("Unknown plugin subcommand '{other}'. Expected 'install' or 'list'.")
            }
            None => bail!("Missing plugin subcommand. Expected 'install' or 'list'."),
        }
    }

    if iter.peek().map(String::as_str) == Some("lang") {
        let _ = iter.next();
        match iter.next().as_deref() {
            Some("list") => {
                if let Some(arg) = iter.next() {
                    if matches!(arg.as_str(), "-h" | "--help") {
                        return Ok(CliAction::Help);
                    }
                    bail!("Unexpected argument '{arg}' after 'tarkik lang list'.");
                }
                return Ok(CliAction::LangList);
            }
            Some("install") => {
                let mut lang: Option<String> = None;
                let mut version: Option<String> = None;
                let mut yes = false;
                while let Some(arg) = iter.next() {
                    match arg.as_str() {
                        "-h" | "--help" => return Ok(CliAction::Help),
                        "-V" => return Ok(CliAction::Version),
                        "--yes" | "-y" => yes = true,
                        "--version" => {
                            version = Some(take_flag_value("--version", None, &mut iter)?);
                        }
                        _ if arg.starts_with("--version=") => {
                            let val = arg.strip_prefix("--version=").unwrap_or("");
                            version = Some(take_flag_value("--version", Some(val), &mut iter)?);
                        }
                        _ if arg.starts_with('-') => {
                            bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
                        }
                        _ => {
                            if lang.is_some() {
                                bail!(
                                    "Unexpected argument '{arg}'. Run 'tarkik --help' for usage."
                                );
                            }
                            lang = Some(arg);
                        }
                    }
                }
                let lang = lang.ok_or_else(|| {
                    anyhow::anyhow!("Missing language name. Usage: tarkik lang install <LANG>")
                })?;
                return Ok(CliAction::LangInstall { lang, version, yes });
            }
            Some("activate" | "enable") => {
                let mut lang: Option<String> = None;
                for arg in iter {
                    match arg.as_str() {
                        "-h" | "--help" => return Ok(CliAction::Help),
                        "-V" => return Ok(CliAction::Version),
                        _ if arg.starts_with('-') => {
                            bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
                        }
                        _ => {
                            if lang.is_some() {
                                bail!(
                                    "Unexpected argument '{arg}'. Run 'tarkik --help' for usage."
                                );
                            }
                            lang = Some(arg);
                        }
                    }
                }
                let lang = lang.ok_or_else(|| {
                    anyhow::anyhow!("Missing language name. Usage: tarkik lang activate <LANG>")
                })?;
                return Ok(CliAction::LangSetActive { lang, active: true });
            }
            Some("deactivate" | "disable") => {
                let mut lang: Option<String> = None;
                for arg in iter {
                    match arg.as_str() {
                        "-h" | "--help" => return Ok(CliAction::Help),
                        "-V" => return Ok(CliAction::Version),
                        _ if arg.starts_with('-') => {
                            bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
                        }
                        _ => {
                            if lang.is_some() {
                                bail!(
                                    "Unexpected argument '{arg}'. Run 'tarkik --help' for usage."
                                );
                            }
                            lang = Some(arg);
                        }
                    }
                }
                let lang = lang.ok_or_else(|| {
                    anyhow::anyhow!("Missing language name. Usage: tarkik lang deactivate <LANG>")
                })?;
                return Ok(CliAction::LangSetActive {
                    lang,
                    active: false,
                });
            }
            Some("-h" | "--help") => return Ok(CliAction::Help),
            Some(other) => {
                bail!("Unknown lang subcommand '{other}'. Expected 'install', 'list', 'activate', or 'deactivate'.")
            }
            None => bail!(
                "Missing lang subcommand. Expected 'install', 'list', 'activate', or 'deactivate'."
            ),
        }
    }

    if iter.peek().map(String::as_str) == Some("capability") {
        let _ = iter.next();
        let subcommand = match iter.next().as_deref() {
            Some("-h" | "--help") => return Ok(CliAction::Help),
            Some(
                sub @ ("audit" | "validate" | "matrix" | "constructs" | "languages" | "extensions"),
            ) => sub.to_string(),
            Some(other) => {
                bail!("Unknown capability subcommand '{other}'. Expected 'audit', 'validate', 'matrix', 'constructs', 'languages', or 'extensions'.")
            }
            None => {
                bail!("Missing capability subcommand. Expected 'audit', 'validate', 'matrix', 'constructs', 'languages', or 'extensions'.")
            }
        };
        let mut target_dir: Option<PathBuf> = None;
        let mut strict = false;
        let mut json = false;
        for arg in iter {
            match arg.as_str() {
                "-h" | "--help" => return Ok(CliAction::Help),
                "--strict" => strict = true,
                "--json" => json = true,
                _ if arg.starts_with('-') => {
                    bail!("Unknown option '{arg}' for 'tarkik capability {subcommand}'.");
                }
                _ => {
                    if target_dir.is_some() {
                        bail!("Unexpected argument '{arg}' for 'tarkik capability {subcommand}'.");
                    }
                    target_dir = Some(PathBuf::from(arg));
                }
            }
        }
        return Ok(CliAction::Capability {
            subcommand,
            target_dir,
            strict,
            json,
        });
    }

    if iter.peek().map(String::as_str) == Some("update") {
        let _ = iter.next();
        let mut check = false;
        let mut yes = false;
        let mut version: Option<String> = None;
        let mut allow_downgrade = false;
        let mut force = false;
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "-h" | "--help" => return Ok(CliAction::Help),
                "-V" => return Ok(CliAction::Version),
                "--check" => check = true,
                "--yes" | "-y" => yes = true,
                "--allow-downgrade" => allow_downgrade = true,
                "--force" => force = true,
                "--version" => {
                    version = Some(take_flag_value("--version", None, &mut iter)?);
                }
                _ if arg.starts_with("--version=") => {
                    let val = arg.strip_prefix("--version=").unwrap_or("");
                    version = Some(take_flag_value("--version", Some(val), &mut iter)?);
                }
                _ => bail!(
                    "Unknown option '{arg}' for 'tarkik update'. Run 'tarkik --help' for usage."
                ),
            }
        }
        return Ok(CliAction::Update(installer::UpdateOptions {
            check,
            yes,
            version,
            allow_downgrade,
            force,
        }));
    }

    if matches!(iter.peek().map(String::as_str), Some("ui" | "explorer")) {
        let _ = iter.next();
        let mut target_dir: Option<PathBuf> = None;
        let mut root_file: Option<String> = None;
        let mut port: u16 = 0;
        let mut depth: usize = 8;
        let mut no_open = false;
        let mut export_html: Option<PathBuf> = None;
        let mut export_md: Option<PathBuf> = None;
        let mut full_project = false;

        while let Some(arg) = iter.next() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--no-open" {
                no_open = true;
                continue;
            }
            if arg == "--project" || arg == "--all-modules" {
                full_project = true;
                continue;
            }
            if arg == "--profile" {
                continue;
            }
            if arg == "--root-file" || arg == "--main-file" {
                root_file = Some(take_flag_value(&arg, None, &mut iter)?);
                continue;
            }
            if let Some(val) = arg
                .strip_prefix("--root-file=")
                .or_else(|| arg.strip_prefix("--main-file="))
            {
                root_file = Some(take_flag_value("--root-file", Some(val), &mut iter)?);
                continue;
            }
            if arg == "--port" {
                let raw = take_flag_value("--port", None, &mut iter)?;
                port = raw
                    .parse::<u16>()
                    .with_context(|| format!("Invalid port '{raw}'. Expected integer 0..=65535"))?;
                continue;
            }
            if let Some(val) = arg.strip_prefix("--port=") {
                let raw = take_flag_value("--port", Some(val), &mut iter)?;
                port = raw
                    .parse::<u16>()
                    .with_context(|| format!("Invalid port '{raw}'. Expected integer 0..=65535"))?;
                continue;
            }
            if arg == "--depth" {
                let raw = take_flag_value("--depth", None, &mut iter)?;
                depth = raw
                    .parse::<usize>()
                    .with_context(|| format!("Invalid depth '{raw}'. Expected positive integer"))?;
                if depth == 0 {
                    bail!("Depth must be at least 1.");
                }
                continue;
            }
            if let Some(val) = arg.strip_prefix("--depth=") {
                let raw = take_flag_value("--depth", Some(val), &mut iter)?;
                depth = raw
                    .parse::<usize>()
                    .with_context(|| format!("Invalid depth '{raw}'. Expected positive integer"))?;
                if depth == 0 {
                    bail!("Depth must be at least 1.");
                }
                continue;
            }
            if arg == "--export-html" {
                export_html = Some(PathBuf::from(take_flag_value(
                    "--export-html",
                    None,
                    &mut iter,
                )?));
                continue;
            }
            if let Some(val) = arg.strip_prefix("--export-html=") {
                export_html = Some(PathBuf::from(take_flag_value(
                    "--export-html",
                    Some(val),
                    &mut iter,
                )?));
                continue;
            }
            if arg == "--export-md" {
                export_md = Some(PathBuf::from(take_flag_value(
                    "--export-md",
                    None,
                    &mut iter,
                )?));
                continue;
            }
            if let Some(val) = arg.strip_prefix("--export-md=") {
                export_md = Some(PathBuf::from(take_flag_value(
                    "--export-md",
                    Some(val),
                    &mut iter,
                )?));
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
            }
            if target_dir.is_some() {
                bail!("Unexpected argument '{arg}'. Run 'tarkik --help' for usage.");
            }
            target_dir = Some(PathBuf::from(arg));
        }

        return Ok(CliAction::Ui {
            target_dir,
            root_file,
            port,
            depth,
            no_open,
            export_html,
            export_md,
            full_project,
        });
    }

    if iter.peek().map(String::as_str) == Some("diagnose-trace") {
        let _ = iter.next();
        let mut trace_path: Option<PathBuf> = None;
        let mut repo_dir: Option<PathBuf> = None;
        for arg in iter.by_ref() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg.starts_with('-') {
                bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
            }
            if trace_path.is_none() {
                trace_path = Some(PathBuf::from(arg));
            } else if repo_dir.is_none() {
                repo_dir = Some(PathBuf::from(arg));
            } else {
                bail!("Unexpected argument '{arg}'. Run 'tarkik --help' for usage.");
            }
        }
        let trace_path = trace_path.ok_or_else(|| {
            anyhow::anyhow!("Missing <TRACE_OR_LOG_PATH>. Usage: tarkik diagnose-trace <TRACE_OR_LOG_PATH> [REPO]")
        })?;
        return Ok(CliAction::DiagnoseTrace {
            trace_path,
            repo_dir,
        });
    }

    if iter.peek().map(String::as_str) == Some("check-spec") {
        let _ = iter.next();
        let mut repo_dir: Option<PathBuf> = None;
        let mut yes = false;
        for arg in iter.by_ref() {
            match arg.as_str() {
                "-h" | "--help" => return Ok(CliAction::Help),
                "-V" | "--version" => return Ok(CliAction::Version),
                "--yes" | "-y" => yes = true,
                _ if arg.starts_with('-') => {
                    bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
                }
                _ => {
                    if repo_dir.is_none() {
                        repo_dir = Some(PathBuf::from(arg));
                    } else {
                        bail!("Unexpected argument '{arg}'. Run 'tarkik --help' for usage.");
                    }
                }
            }
        }
        return Ok(CliAction::CheckSpec { repo_dir, yes });
    }

    if iter.peek().map(String::as_str) == Some("review-proof") {
        let _ = iter.next();
        let mut target_dir: Option<PathBuf> = None;
        let mut diff_range = String::from("HEAD");
        let mut has_range = false;
        let mut fail_on_unverified = false;
        let mut strict_checkpoint = false;
        let mut json = false;
        for arg in iter.by_ref() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--json" {
                json = true;
                continue;
            }
            if arg == "--md" {
                json = false;
                continue;
            }
            if arg == "--fail-on-unverified" {
                fail_on_unverified = true;
                continue;
            }
            if arg == "--strict-checkpoint" {
                strict_checkpoint = true;
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown option '{arg}' for 'tarkik review-proof'.");
            }
            if !has_range
                && (arg.contains("..")
                    || arg == "HEAD"
                    || arg.starts_with("HEAD~")
                    || arg.starts_with("HEAD^"))
            {
                diff_range = arg;
                has_range = true;
            } else if target_dir.is_none() {
                target_dir = Some(PathBuf::from(arg));
            } else {
                bail!("Unexpected argument '{arg}' for 'tarkik review-proof'.");
            }
        }
        return Ok(CliAction::ReviewProof {
            target_dir,
            diff_range,
            fail_on_unverified,
            strict_checkpoint,
            json,
        });
    }

    if iter.peek().map(String::as_str) == Some("review-pack") {
        let _ = iter.next();
        let mut target_dir: Option<PathBuf> = None;
        let mut diff_range = String::from("HEAD~1..HEAD");
        let mut has_range = false;
        let mut json = false;
        for arg in iter.by_ref() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--json" {
                json = true;
                continue;
            }
            if arg == "--md" {
                json = false;
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
            }
            if !has_range && arg.contains("..") {
                diff_range = arg;
                has_range = true;
            } else if target_dir.is_none() {
                target_dir = Some(PathBuf::from(arg));
            } else {
                bail!("Unexpected argument '{arg}'. Run 'tarkik --help' for usage.");
            }
        }
        return Ok(CliAction::ReviewPack {
            target_dir,
            diff_range,
            json,
        });
    }

    if iter.peek().map(String::as_str) == Some("profile-report") {
        let _ = iter.next();
        let mut log_path: Option<PathBuf> = None;
        while let Some(arg) = iter.next() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--log" {
                log_path =
                    Some(PathBuf::from(iter.next().ok_or_else(|| {
                        anyhow::anyhow!("Missing path after --log")
                    })?));
                continue;
            }
            if let Some(val) = arg.strip_prefix("--log=") {
                log_path = Some(PathBuf::from(val));
                continue;
            }
            bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
        }
        return Ok(CliAction::ProfileReport { log_path });
    }

    if iter.peek().map(String::as_str) == Some("telemetry") {
        let _ = iter.next();
        match iter.next().as_deref() {
            Some("dump") => {
                let mut file_path: Option<PathBuf> = None;
                let mut top_slow = false;
                let mut top_mem = false;
                while let Some(arg) = iter.next() {
                    if matches!(arg.as_str(), "-h" | "--help") {
                        return Ok(CliAction::Help);
                    }
                    if matches!(arg.as_str(), "-V" | "--version") {
                        return Ok(CliAction::Version);
                    }
                    if arg == "--top-slow" {
                        top_slow = true;
                        continue;
                    }
                    if arg == "--top-mem" {
                        top_mem = true;
                        continue;
                    }
                    if arg == "--file" {
                        file_path = Some(PathBuf::from(take_flag_value("--file", None, &mut iter)?));
                        continue;
                    }
                    if let Some(val) = arg.strip_prefix("--file=") {
                        file_path = Some(PathBuf::from(take_flag_value("--file", Some(val), &mut iter)?));
                        continue;
                    }
                    if arg.starts_with('-') {
                        bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
                    }
                    if file_path.is_none() {
                        file_path = Some(PathBuf::from(arg));
                    } else {
                        bail!("Unexpected positional argument '{arg}'. Run 'tarkik --help' for usage.");
                    }
                }
                return Ok(CliAction::TelemetryDump {
                    file_path,
                    top_slow,
                    top_mem,
                });
            }
            Some("-h") | Some("--help") => return Ok(CliAction::Help),
            Some("-V") | Some("--version") => return Ok(CliAction::Version),
            Some(other) => bail!("Unknown telemetry subcommand '{other}'. Expected 'dump'."),
            None => bail!("Missing telemetry subcommand. Usage: tarkik telemetry dump [--top-slow] [--top-mem]"),
        }
    }

    if iter.peek().map(String::as_str) == Some("flow") {
        let _ = iter.next();
        let mut target: Option<String> = None;
        let mut target_dir: Option<PathBuf> = None;
        let mut dfg = false;
        let mut json = false;
        for arg in iter {
            match arg.as_str() {
                "-h" | "--help" => return Ok(CliAction::Help),
                "-V" | "--version" => return Ok(CliAction::Version),
                "--dfg" => dfg = true,
                "--json" => json = true,
                _ if arg.starts_with('-') => {
                    bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
                }
                _ if target.is_none() => target = Some(arg),
                _ if target_dir.is_none() => target_dir = Some(PathBuf::from(arg)),
                _ => bail!("Unexpected argument '{arg}'. Run 'tarkik --help' for usage."),
            }
        }
        let target =
            target.ok_or_else(|| anyhow::anyhow!("Missing <FILE_OR_SYMBOL> for 'tarkik flow'."))?;
        return Ok(CliAction::Flow {
            target,
            target_dir,
            dfg,
            json,
        });
    }

    if iter.peek().map(String::as_str) == Some("pack") {
        let _ = iter.next();
        let mut target: Option<String> = None;
        let mut target_dir: Option<PathBuf> = None;
        let mut budget: usize = 1000;
        let mut session: Option<String> = None;
        let mut reset_session = false;
        let mut cache_mode = tarkik_context::CacheMode::Append;
        let mut json = false;

        while let Some(arg) = iter.next() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--json" {
                json = true;
                continue;
            }
            if arg == "--reset-session" {
                reset_session = true;
                continue;
            }
            if let Some(val) = arg.strip_prefix("--budget=") {
                budget = val.parse::<usize>().context("Invalid --budget value")?;
                continue;
            }
            if arg == "--budget" {
                let val = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing value after --budget"))?;
                budget = val.parse::<usize>().context("Invalid --budget value")?;
                continue;
            }
            if let Some(val) = arg.strip_prefix("--session=") {
                session = Some(val.to_string());
                continue;
            }
            if arg == "--session" {
                let val = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing value after --session"))?;
                session = Some(val);
                continue;
            }
            if let Some(val) = arg.strip_prefix("--cache-mode=") {
                cache_mode = match val {
                    "append" => tarkik_context::CacheMode::Append,
                    "prune" => tarkik_context::CacheMode::Prune,
                    _ => bail!("Invalid --cache-mode '{val}': expected 'append' or 'prune'."),
                };
                continue;
            }
            if arg == "--cache-mode" {
                let val = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing value after --cache-mode"))?;
                cache_mode = match val.as_str() {
                    "append" => tarkik_context::CacheMode::Append,
                    "prune" => tarkik_context::CacheMode::Prune,
                    _ => bail!("Invalid --cache-mode '{val}': expected 'append' or 'prune'."),
                };
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown flag '{arg}' for 'tarkik pack'.");
            }
            if target.is_none() {
                target = Some(arg);
            } else if target_dir.is_none() {
                target_dir = Some(PathBuf::from(arg));
            } else {
                bail!("Unexpected argument '{arg}' for 'tarkik pack'.");
            }
        }
        let target =
            target.ok_or_else(|| anyhow::anyhow!("Missing <TARGET> for 'tarkik pack'."))?;
        return Ok(CliAction::Pack {
            target,
            target_dir,
            budget,
            session,
            reset_session,
            cache_mode,
            json,
        });
    }

    if iter.peek().map(String::as_str) == Some("find-reusable") {
        let _ = iter.next();
        let mut query: Option<String> = None;
        let mut target_dir: Option<PathBuf> = None;
        let mut json = false;
        for arg in iter.by_ref() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--json" {
                json = true;
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown flag '{arg}' for 'tarkik find-reusable'.");
            }
            if query.is_none() {
                query = Some(arg);
            } else if target_dir.is_none() {
                target_dir = Some(PathBuf::from(arg));
            } else {
                bail!("Unexpected argument '{arg}' for 'tarkik find-reusable'.");
            }
        }
        let query = query.ok_or_else(|| {
            anyhow::anyhow!("Missing <QUERY_OR_PATH> for 'tarkik find-reusable'.")
        })?;
        return Ok(CliAction::FindReusable {
            query,
            target_dir,
            json,
        });
    }

    if iter.peek().map(String::as_str) == Some("context-lint") {
        let _ = iter.next();
        let mut target_dir: Option<PathBuf> = None;
        let mut json = false;
        for arg in iter.by_ref() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--json" {
                json = true;
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown flag '{arg}' for 'tarkik context-lint'.");
            }
            if target_dir.is_none() {
                target_dir = Some(PathBuf::from(arg));
            } else {
                bail!("Unexpected argument '{arg}' for 'tarkik context-lint'.");
            }
        }
        return Ok(CliAction::ContextLint { target_dir, json });
    }

    if iter.peek().map(String::as_str) == Some("trace") {
        let _ = iter.next();
        if iter.peek().map(String::as_str) == Some("import") {
            let _ = iter.next();
        }
        let mut lcov_path: Option<PathBuf> = None;
        let mut test_id: Option<String> = None;
        let mut target_dir: Option<PathBuf> = None;
        let mut json = false;
        while let Some(arg) = iter.next() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--json" {
                json = true;
                continue;
            }
            if let Some(val) = arg.strip_prefix("--lcov=") {
                lcov_path = Some(PathBuf::from(val));
                continue;
            }
            if arg == "--lcov" {
                let val = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing file path after --lcov"))?;
                lcov_path = Some(PathBuf::from(val));
                continue;
            }
            if let Some(val) = arg.strip_prefix("--test=") {
                test_id = Some(val.to_string());
                continue;
            }
            if arg == "--test" {
                let val = iter
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing test identifier after --test"))?;
                test_id = Some(val);
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown flag '{arg}' for 'tarkik trace import'.");
            }
            if target_dir.is_none() {
                target_dir = Some(PathBuf::from(arg));
            } else {
                bail!("Unexpected argument '{arg}' for 'tarkik trace import'.");
            }
        }
        let lcov_path = lcov_path
            .ok_or_else(|| anyhow::anyhow!("Missing '--lcov <FILE>' for 'tarkik trace import'."))?;
        return Ok(CliAction::TraceImport {
            lcov_path,
            test_id,
            target_dir,
            json,
        });
    }

    if iter.peek().map(String::as_str) == Some("impact") {
        let _ = iter.next();
        let mut target: Option<String> = None;
        let mut target_dir: Option<PathBuf> = None;
        let mut tests_only = false;
        let mut json = false;
        let mut persist = false;
        let mut no_fts = false;
        let mut full_text = false;
        for arg in iter.by_ref() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--tests" {
                tests_only = true;
                continue;
            }
            if arg == "--json" {
                json = true;
                continue;
            }
            if arg == "--persist" {
                persist = true;
                continue;
            }
            if arg == "--no-fts" {
                no_fts = true;
                continue;
            }
            if arg == "--full-text" {
                full_text = true;
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown flag '{arg}' for 'tarkik impact'.");
            }
            if target.is_none() {
                target = Some(arg);
            } else if target_dir.is_none() {
                target_dir = Some(PathBuf::from(arg));
            } else {
                bail!("Unexpected argument '{arg}' for 'tarkik impact'.");
            }
        }
        let target =
            target.ok_or_else(|| anyhow::anyhow!("Missing <SYMBOL_OR_FILE> after 'impact'."))?;
        if tests_only {
            return Ok(CliAction::ImpactTests {
                target,
                target_dir,
                tests_only,
                json,
            });
        }
        return Ok(CliAction::Run {
            target_dir,
            impact_target: Some(target),
            persist,
            storage_quota_mb: None,
            no_fts,
            full_text,
            json,
        });
    }

    if iter.peek().map(String::as_str) == Some("audit")
        || iter.peek().map(String::as_str) == Some("analyze")
    {
        let _ = iter.next();
        let mut target_dir: Option<PathBuf> = None;
        let mut json = false;
        let mut no_tests = false;
        let mut online = false;
        let mut min_severity: Option<DiagnosticSeverity> = None;

        while let Some(arg) = iter.next() {
            if matches!(arg.as_str(), "-h" | "--help") {
                return Ok(CliAction::Help);
            }
            if matches!(arg.as_str(), "-V" | "--version") {
                return Ok(CliAction::Version);
            }
            if arg == "--json" {
                json = true;
                continue;
            }
            if arg == "--online" {
                online = true;
                continue;
            }
            if arg == "--no-tests" || arg == "--production-only" {
                no_tests = true;
                continue;
            }
            if arg == "--profile" {
                continue;
            }
            if arg == "--min-severity" {
                let val = take_flag_value("--min-severity", None, &mut iter)?;
                min_severity = Some(parse_severity(&val)?);
                continue;
            }
            if let Some(val) = arg.strip_prefix("--min-severity=") {
                min_severity = Some(parse_severity(val)?);
                continue;
            }
            if arg.starts_with('-') {
                bail!("Unknown option '{arg}'. Run 'tarkik --help' for usage.");
            }
            if target_dir.is_some() {
                bail!("Unexpected argument '{arg}'. Run 'tarkik --help' for usage.");
            }
            target_dir = Some(PathBuf::from(arg));
        }

        return Ok(CliAction::Audit {
            target_dir,
            json,
            no_tests,
            min_severity,
            online,
        });
    }

    if iter.peek().map(String::as_str) == Some("symbols") {
        let _ = iter.next();
        let mut target_dir: Option<PathBuf> = None;
        let mut kinds: Vec<String> = Vec::new();
        let mut limit: usize = 50;
        let mut json = false;
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "-h" | "--help" => return Ok(CliAction::Help),
                "-V" | "--version" => return Ok(CliAction::Version),
                "--build-info" => return Ok(CliAction::BuildInfo),
                "--json" => json = true,
                "--kind" => {
                    let raw = take_flag_value("--kind", None, &mut iter)?;
                    for part in raw.split(',') {
                        let norm = part.trim().to_ascii_lowercase();
                        if !norm.is_empty() && !kinds.contains(&norm) {
                            kinds.push(norm);
                        }
                    }
                }
                _ if arg.starts_with("--kind=") => {
                    let val = arg.strip_prefix("--kind=").unwrap_or("");
                    let raw = take_flag_value("--kind", Some(val), &mut iter)?;
                    for part in raw.split(',') {
                        let norm = part.trim().to_ascii_lowercase();
                        if !norm.is_empty() && !kinds.contains(&norm) {
                            kinds.push(norm);
                        }
                    }
                }
                "--limit" => {
                    let raw = take_flag_value("--limit", None, &mut iter)?;
                    limit = raw.parse::<usize>().with_context(|| {
                        format!("Invalid --limit '{raw}'. Expected non-negative integer")
                    })?;
                }
                _ if arg.starts_with("--limit=") => {
                    let val = arg.strip_prefix("--limit=").unwrap_or("");
                    let raw = take_flag_value("--limit", Some(val), &mut iter)?;
                    limit = raw.parse::<usize>().with_context(|| {
                        format!("Invalid --limit '{raw}'. Expected non-negative integer")
                    })?;
                }
                _ if arg.starts_with('-') => {
                    bail!(
                        "Unknown option '{arg}' for 'tarkik symbols'. Run 'tarkik --help' for usage."
                    );
                }
                _ => {
                    if target_dir.is_some() {
                        bail!(
                            "Unexpected argument '{arg}' for 'tarkik symbols'. Run 'tarkik --help' for usage."
                        );
                    }
                    target_dir = Some(PathBuf::from(arg));
                }
            }
        }
        return Ok(CliAction::Symbols {
            target_dir,
            kinds,
            limit,
            json,
        });
    }

    let mut persist = false;
    let mut no_fts = false;
    let mut full_text = false;
    let mut json = false;
    let mut storage_quota_mb: Option<u64> = None;
    let mut positionals: Vec<String> = Vec::new();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "-V" | "--version" => return Ok(CliAction::Version),
            "--build-info" => return Ok(CliAction::BuildInfo),
            "--persist" => persist = true,
            "--no-fts" => no_fts = true,
            "--full-text" => full_text = true,
            "--json" => json = true,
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
            storage_quota_mb,
            no_fts,
            full_text,
            json,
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
            storage_quota_mb,
            no_fts,
            full_text,
            json,
        })
    }
}

fn print_help() {
    println!(
        "\
Tarkik Engine v{} - Repository Intelligence & Call Graph CLI

USAGE:
  tarkik [TARGET_DIRECTORY] [--persist]
  tarkik symbols [TARGET_DIRECTORY] [--kind <k1,k2,...>] [--limit <N>] [--json]
  tarkik flow <FILE_OR_SYMBOL> [TARGET_DIRECTORY] [--dfg] [--json]
  tarkik audit [TARGET_DIRECTORY] [--json] [--no-tests] [--min-severity <suggestion|warning|error>]
  tarkik impact <SYMBOL_OR_FILE> [TARGET_DIRECTORY] [--persist]
  tarkik ui [TARGET_DIRECTORY] [--root-file <PATH>] [--main-file <PATH>] [--port <PORT>] [--depth <N>] [--no-open] [--project] [--export-html <PATH>] [--export-md <PATH>]
  tarkik mcp [TARGET_DIRECTORY] [--persist] [--storage-quota-mb <MB>] [--allow-writes]
  tarkik scip|trace [ARGS...]
  tarkik plugin <install <NAME> [--version <VER>] [--yes] | list>
  tarkik lang <install <LANG> [--version <VER>] [--yes] | list>
  tarkik update [--check] [--yes] [--version <VER> [--allow-downgrade]] [--force]
  tarkik profile-report [--log <PATH>]
  tarkik telemetry dump [--top-slow] [--top-mem] [--file <PATH>]
  tarkik diagnose-trace <TRACE_OR_LOG_PATH> [REPO]
  tarkik check-spec [REPO] [--yes]
  tarkik review-proof [DIFF_RANGE] [TARGET_DIRECTORY] [--fail-on-unverified] [--strict-checkpoint] [--json]
  tarkik --build-info
  tarkik --help | -h
  tarkik --version | -V

ARGS:
  [TARGET_DIRECTORY]        Repository root to analyze (defaults to current directory)
  symbols                   List indexed or parsed symbols deterministically (read-only)
  flow <FILE_OR_SYMBOL>     Extract intra-procedural CFG (and optional --dfg) for a file or symbol
  audit [TARGET_DIRECTORY]  Run 12-rule static memory & performance optimization audit
  impact <SYMBOL_OR_FILE>   Analyze blast radius and affected tests for a symbol or file
  ui                        Launch interactive browser Workflow & Database Explorer
  profile-report            Generate resource utilization summary from persistent profiler logs

OPTIONS:
  --log <PATH>              Path to profiler NDJSON log file (default: %LOCALAPPDATA%/tarkik/tarkik-profile.jsonl)
  --json                    Output findings in structured machine-readable JSON format
  --kind <k1,k2,...>        Filter `tarkik symbols` by comma-separated lowercase symbol kinds
  --limit <N>               Maximum number of `tarkik symbols` rows to return (default: 50)
  --dfg                     Include data-flow def-use summaries in `tarkik flow` output
  --no-tests                Filter out test code findings (alias: --production-only)
  --min-severity <LEVEL>    Filter findings by minimum severity (suggestion, warning, error)
  --persist                 Persist graph, symbols, and Zstd snapshots to .tarkik/tarkik.db
  --storage-quota-mb <MB>   Maximum .tarkik storage quota in MiB (default: 256 or TARKIK_STORAGE_QUOTA_MB)
  --profile                 Enable SystemProfiler NDJSON disk writes (or set TARKIK_PROFILE=1)
  --root-file <PATH>        Set initial root file for Workflow Explorer (alias: --main-file)
  --port <PORT>             Bind HTTP UI server to loopback port (default: auto)
  --depth <N>               Default/export call traversal depth (default: 8)
  --no-open                 Start server without opening default web browser
  --project                 Include full-project entrypoints & all modules (alias: --all-modules)
  --export-html <PATH>      Export self-contained offline HTML workflow snapshot and exit
  --export-md <PATH>        Export detailed Markdown (.md) technical & workflow documentation and exit
  --build-info              Print JSON build attestation metadata (version, features, profile, git_sha)
  -h, --help                Print help information
  -V, --version             Print version information",
        env!("CARGO_PKG_VERSION")
    );
}

fn run_review_pack(target_dir: Option<PathBuf>, diff_range: String, json: bool) -> Result<()> {
    let target = match target_dir {
        Some(p) => p,
        None => env::current_dir().context("Failed to determine current directory")?,
    };
    let root = target
        .canonicalize()
        .context("Failed to canonicalize repository root")?;

    let diff_out = Command::new("git")
        .current_dir(&root)
        .args(["diff", "--name-only", &diff_range])
        .output();
    let mut modified_files: Vec<String> = match diff_out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.trim().replace('\\', "/"))
            .filter(|l| !l.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    modified_files.sort();
    modified_files.dedup();

    let registry = build_configured_registry();
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(&root)?;
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    let db_path = root.join(".tarkik").join("tarkik.db");
    let storage = if db_path.exists() {
        StorageEngine::open(&db_path)?
    } else {
        let s = StorageEngine::open_in_memory()?;
        let _ = s.upsert_files_batch(summary.files.iter().map(|f| {
            (
                f.semantic.file_id,
                f.relative_path.as_str(),
                f.revision.as_str(),
                f.size_bytes as usize,
                f.line_count,
                f.language.as_str(),
            )
        }));
        s
    };
    let _ = sync_git_history_incremental(&storage, &root);

    let modified_set: std::collections::HashSet<String> = modified_files.iter().cloned().collect();
    let mut modified_symbols = Vec::new();
    let mut file_paths_by_id = std::collections::HashMap::new();
    for f in &summary.files {
        file_paths_by_id.insert(f.semantic.file_id.as_u32(), f.relative_path.clone());
        if modified_set.contains(&f.relative_path) {
            for s in &f.semantic.symbols {
                modified_symbols.push(s.id);
            }
        }
    }

    let path_refs: Vec<&str> = modified_files.iter().map(String::as_str).collect();
    let file_churn = storage.query_file_churn(&path_refs).unwrap_or_default();
    let co_hits = storage
        .query_co_changes(&path_refs, 2, 10)
        .unwrap_or_default();
    let untouched_coupled: Vec<String> = co_hits
        .into_iter()
        .map(|h| h.coupled_file)
        .filter(|c| !modified_set.contains(c))
        .collect();

    let policy = ControlPlanePolicy::load(&root);
    let pack = build_review_pack(
        &diff_range,
        &graph,
        pipeline.interner(),
        &modified_files,
        &modified_symbols,
        &file_paths_by_id,
        &file_churn,
        untouched_coupled,
        0,
        &policy,
    );

    if json {
        println!("{}", serde_json::to_string_pretty(&pack)?);
    } else {
        print!("{}", pack.to_markdown());
    }
    Ok(())
}

fn assemble_review_proof_bundle(root: &Path, diff_range: &str) -> Result<ReviewProofBundle> {
    if diff_range.starts_with('-') {
        bail!("Invalid diff range '{diff_range}': leading '-' is forbidden.");
    }

    let diff_out = Command::new("git")
        .current_dir(root)
        .args(["diff", "--name-only", diff_range])
        .output();
    let mut modified_files: Vec<String> = match diff_out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.trim().replace('\\', "/"))
            .filter(|l| !l.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    modified_files.sort();
    modified_files.dedup();

    let registry = build_configured_registry();
    let pipeline = SemanticPipeline::new(Arc::clone(&registry));
    let summary = pipeline.ingest_repository(root)?;
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    let db_path = root.join(".tarkik").join("tarkik.db");
    let storage = if db_path.exists() {
        StorageEngine::open(&db_path)?
    } else {
        let s = StorageEngine::open_in_memory()?;
        let _ = s.upsert_files_batch(summary.files.iter().map(|f| {
            (
                f.semantic.file_id,
                f.relative_path.as_str(),
                f.revision.as_str(),
                f.size_bytes as usize,
                f.line_count,
                f.language.as_str(),
            )
        }));
        s
    };
    let _ = sync_git_history_incremental(&storage, root);

    let modified_set: HashSet<String> = modified_files.iter().cloned().collect();
    let mut modified_symbols = Vec::new();
    let mut file_paths_by_id = HashMap::new();
    for f in &summary.files {
        file_paths_by_id.insert(f.semantic.file_id.as_u32(), f.relative_path.clone());
        if modified_set.contains(&f.relative_path) {
            for s in &f.semantic.symbols {
                modified_symbols.push(s.id);
            }
        }
    }

    let path_refs: Vec<&str> = modified_files.iter().map(String::as_str).collect();
    let file_churn = storage.query_file_churn(&path_refs).unwrap_or_default();
    let co_hits = storage
        .query_co_changes(&path_refs, 2, 10)
        .unwrap_or_default();
    let untouched_coupled: Vec<String> = co_hits
        .into_iter()
        .map(|h| h.coupled_file)
        .filter(|c| !modified_set.contains(c))
        .collect();

    let policy = ControlPlanePolicy::load(root);
    let pack = build_review_pack(
        diff_range,
        &graph,
        pipeline.interner(),
        &modified_files,
        &modified_symbols,
        &file_paths_by_id,
        &file_churn,
        untouched_coupled,
        0,
        &policy,
    );

    let trace_rows = storage
        .query_runtime_coverage_for_paths(&path_refs)
        .unwrap_or_default();
    let test_confidence = if trace_rows.is_empty() {
        TestSliceConfidence::StaticOnlyPartial
    } else {
        TestSliceConfidence::TraceBacked
    };
    let mut bundle = ReviewProofBundle::from_review_pack(pack, test_confidence);

    let mut before_sql: HashMap<String, String> = HashMap::new();
    let base_ref = diff_range.split("..").next().unwrap_or("HEAD");
    if !base_ref.starts_with('-') {
        for rel in &modified_files {
            let full = root.join(rel);
            let Ok(before_out) = Command::new("git")
                .current_dir(root)
                .args(["show", &format!("{base_ref}:{rel}")])
                .output()
            else {
                continue;
            };
            if !before_out.status.success() {
                continue;
            }
            if rel.to_ascii_lowercase().ends_with(".sql") {
                if let Ok(txt) = String::from_utf8(before_out.stdout.clone()) {
                    before_sql.insert(rel.clone(), txt);
                }
            }
            let Some(lang) = SupportedLanguage::from_path(&full) else {
                continue;
            };
            let Ok(after_bytes) = fs::read(&full) else {
                continue;
            };
            if let (Ok(before_cfgs), Ok(after_cfgs)) = (
                tarkik_parser::extract_function_cfgs(lang, &before_out.stdout),
                tarkik_parser::extract_function_cfgs(lang, &after_bytes),
            ) {
                for delta in tarkik_parser::diff_cfgs(&before_cfgs, &after_cfgs, &[]) {
                    bundle.cfg_deltas.push(ProofFinding {
                        file_path: rel.clone(),
                        symbol: Some(delta.key.fn_name),
                        kind: "cfg_delta".to_string(),
                        message: format!("control-flow change ({:?})", delta.markers),
                        confirmed_schema_breakage: false,
                    });
                }
            }
            if let (Ok(before_dfgs), Ok(after_dfgs)) = (
                tarkik_parser::extract_function_dfgs(lang, &before_out.stdout),
                tarkik_parser::extract_function_dfgs(lang, &after_bytes),
            ) {
                for dw in tarkik_parser::diff_dfgs(&before_dfgs, &after_dfgs) {
                    bundle.dfg_warnings.push(ProofFinding {
                        file_path: rel.clone(),
                        symbol: Some(dw.function),
                        kind: format!("{:?}", dw.kind),
                        message: dw.message,
                        confirmed_schema_breakage: false,
                    });
                }
            }
        }
    }

    for g in tarkik_analyzer::evaluate_order4_guardrails(root, &modified_files, &before_sql) {
        let confirmed_break = g.is_confirmed_schema_breakage();
        bundle.guardrail_findings.push(ProofFinding {
            file_path: g.file_path,
            symbol: g.symbol,
            kind: format!("{:?}", g.kind),
            message: g.message,
            confirmed_schema_breakage: confirmed_break,
        });
    }

    let all_paths: Vec<&str> = summary
        .files
        .iter()
        .map(|f| f.relative_path.as_str())
        .collect();
    let runtime_covered: HashSet<String> = storage
        .query_runtime_coverage_for_paths(&all_paths)
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.symbol_name)
        .collect();
    let dead_report = analyze_dead_code_sccs(
        root,
        &graph,
        pipeline.symbol_table(),
        pipeline.interner(),
        &file_paths_by_id,
        &runtime_covered,
        &registry,
    );
    for d in dead_report.findings {
        bundle.dead_code_sccs.push(ProofFinding {
            file_path: d.file_path,
            symbol: Some(d.root_symbol),
            kind: format!("{:?}", d.reason),
            message: format!(
                "{} unreachable symbols: {}",
                d.symbols.len(),
                d.symbols.join(", ")
            ),
            confirmed_schema_breakage: false,
        });
    }

    if let Ok(Some(spec_cfg)) = tarkik_storage::SpecConfig::load_from_repo(root) {
        if !spec_cfg.acceptance_checks.is_empty() {
            let current_hash =
                tarkik_storage::compute_workspace_diff_hash(root).unwrap_or_default();
            if let Ok(runs) = storage.get_spec_check_runs(&current_hash) {
                let recorded_by_name: HashMap<&str, &tarkik_storage::SpecCheckRun> =
                    runs.iter().map(|r| (r.check_name.as_str(), r)).collect();
                for chk in &spec_cfg.acceptance_checks {
                    if let Some(run) = recorded_by_name.get(chk.name.as_str()) {
                        bundle.spec_check_runs.push(SpecCheckEvidence {
                            name: run.check_name.clone(),
                            passed: run.exit_code == 0,
                            exit_code: run.exit_code,
                            stale: run.diff_hash != current_hash,
                        });
                    } else {
                        bundle.spec_check_runs.push(SpecCheckEvidence {
                            name: chk.name.clone(),
                            passed: false,
                            exit_code: -1,
                            stale: true,
                        });
                    }
                }
            }
        }
    }

    bundle.normalize_deterministic();
    Ok(bundle)
}

fn run_review_proof(
    target_dir: Option<PathBuf>,
    diff_range: String,
    fail_on_unverified: bool,
    strict_checkpoint: bool,
    json: bool,
) -> Result<()> {
    let target = match target_dir {
        Some(p) => p,
        None => env::current_dir().context("Failed to determine current directory")?,
    };
    let root = target
        .canonicalize()
        .context("Failed to canonicalize repository root")?;
    let bundle = assemble_review_proof_bundle(&root, &diff_range)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&bundle)?);
    } else {
        print!("{}", bundle.to_markdown());
    }
    if fail_on_unverified && bundle.should_fail_on_unverified(strict_checkpoint) {
        bail!("Review proof verification failed under --fail-on-unverified.");
    }
    Ok(())
}

fn run_audit(
    target_dir_opt: Option<PathBuf>,
    json_mode: bool,
    no_tests: bool,
    min_severity: Option<DiagnosticSeverity>,
    online: bool,
) -> Result<()> {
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

    let registry = build_configured_registry();
    let analyzer = StaticAnalyzer::with_registry(Arc::clone(&registry));
    let mut report = analyzer.analyze_repository(&target_dir)?;

    if no_tests {
        report.suggestions.retain(|s| !s.is_test);
    }
    if let Some(min_sev) = min_severity {
        report.suggestions.retain(|s| s.severity >= min_sev);
    }

    report.health_score =
        AnalysisReport::compute_health_score(&report.suggestions, report.lines_analyzed);
    report.category_counts.clear();
    for s in &report.suggestions {
        *report
            .category_counts
            .entry(s.category.to_string())
            .or_insert(0) += 1;
    }

    let dep_report = tarkik_analyzer::audit_workspace_dependencies(&target_dir);
    let (dead_code_report, audit_guardrails) =
        compute_audit_dead_code_and_guardrails(&target_dir, &registry);
    let online_warnings = if online {
        check_public_registries_online(&dep_report)
    } else {
        Vec::new()
    };

    if json_mode {
        let mut val = serde_json::to_value(&report)?;
        if let Some(obj) = val.as_object_mut() {
            if !dep_report.findings.is_empty() {
                obj.insert("dep_guard".to_string(), serde_json::to_value(&dep_report)?);
            }
            if !dead_code_report.findings.is_empty() {
                obj.insert(
                    "dead_code".to_string(),
                    serde_json::to_value(&dead_code_report)?,
                );
            }
            if !audit_guardrails.is_empty() {
                obj.insert(
                    "guardrails".to_string(),
                    serde_json::to_value(&audit_guardrails)?,
                );
            }
            if !online_warnings.is_empty() {
                obj.insert(
                    "dep_guard_online".to_string(),
                    serde_json::to_value(&online_warnings)?,
                );
            }
        }
        println!("{}", serde_json::to_string_pretty(&val)?);
        return Ok(());
    }

    println!("============================================================");
    println!(
        " Tarkik Static Code Analyzer v{} - Performance & Memory Audit",
        env!("CARGO_PKG_VERSION")
    );
    println!(" Target Repository: {}", target_dir.display());
    println!(" Rules Active:      12 Optimization & Safety Detectors");
    if no_tests {
        println!(" Scope:             Production Code Only (--no-tests active)");
    }
    if let Some(min_sev) = min_severity {
        println!(" Min Severity:      {} (--min-severity active)", min_sev);
    }
    println!("============================================================");

    println!(
        "Analyzed {} source files ({} lines) in {:.2}ms",
        report.files_analyzed, report.lines_analyzed, report.elapsed_ms
    );
    let no_applicable_rules =
        report.files_analyzed > 0 && !report.has_applicable_optimization_rules();
    if no_applicable_rules {
        println!("Optimization rules applicable: 0 (not applicable)");
    } else {
        println!("Code Health Score:   {:.1} / 100.0", report.health_score);
    }

    let test_count = report.suggestions.iter().filter(|s| s.is_test).count();
    let prod_count = report.suggestions.len() - test_count;
    println!(
        "Total Findings:      {} (Production: {}, Test Fixtures: {})",
        report.suggestions.len(),
        prod_count,
        test_count
    );
    println!("------------------------------------------------------------");
    println!("Findings by Optimization Category:");
    let mut sorted_cats: Vec<_> = report.category_counts.into_iter().collect();
    sorted_cats.sort_by_key(|item| std::cmp::Reverse(item.1));
    for (cat, count) in sorted_cats {
        println!(" - {cat}: {count}");
    }
    println!("------------------------------------------------------------");

    if report.suggestions.is_empty() {
        if no_applicable_rules {
            println!(
                "No optimization rules apply to the analyzed file types (currently Rust, Python, and SQL)."
            );
        } else {
            println!("No optimization issues detected for the analyzed rules.");
        }
    } else {
        let display_count = report.suggestions.len().min(15);
        println!("Optimization & Diagnostic Suggestions (Top {display_count}):");
        for (i, s) in report.suggestions.iter().take(display_count).enumerate() {
            let test_tag = if s.is_test { " [TEST]" } else { "" };
            println!(
                "\n[{}] [{}] {}{} (Line {}:{})",
                i + 1,
                s.severity,
                s.rule_id,
                test_tag,
                s.start_line,
                s.start_col
            );
            println!("    File:        {}", s.file_path);
            if let Some(ref sym) = s.enclosing_symbol {
                println!("    Function:    {sym}");
            }
            println!("    Issue:       {}", s.message);
            println!("    Suggestion:  {}", s.recommended_fix);
            if let Some(ref snip) = s.snippet {
                println!("    Snippet:     {snip}");
            }
        }
        if report.suggestions.len() > display_count {
            println!(
                "\n... and {} more suggestions across the codebase.",
                report.suggestions.len() - display_count
            );
        }
    }
    if !dep_report.findings.is_empty() {
        println!("------------------------------------------------------------");
        println!(
            "Dependency Guard: {} blocked ({} slopsquatting, {} unpinned), {} unsupported lockfiles",
            dep_report.blocked_count,
            dep_report.slopsquatting_count,
            dep_report.unpinned_count,
            dep_report.unsupported_lockfile_count,
        );
        for f in dep_report.findings.iter().take(10) {
            println!(
                " - [{}] {}: {}",
                f.ecosystem.as_str(),
                f.manifest_path,
                f.message
            );
        }
        for w in &online_warnings {
            println!(" - [online] {w}");
        }
    }
    if !dead_code_report.findings.is_empty() {
        println!("------------------------------------------------------------");
        println!(
            "Dead-Code SCC Archaeology: {} unreachable findings ({} exempted)",
            dead_code_report.findings.len(),
            dead_code_report.exempted_count
        );
        for d in dead_code_report.findings.iter().take(10) {
            println!(
                " - [{:?}] {}:{} -> {} ({} symbols)",
                d.reason,
                d.file_path,
                d.line,
                d.root_symbol,
                d.symbols.len()
            );
        }
    }
    if !audit_guardrails.is_empty() {
        println!("------------------------------------------------------------");
        println!("Static Guardrails: {} findings", audit_guardrails.len());
        for g in audit_guardrails.iter().take(10) {
            println!(
                " - [{:?}] {}:{}: {}",
                g.kind, g.file_path, g.line, g.message
            );
        }
    }
    println!("============================================================");
    Ok(())
}

fn compute_audit_dead_code_and_guardrails(
    target_dir: &Path,
    registry: &Arc<LanguageRegistry>,
) -> (DeadCodeReport, Vec<tarkik_analyzer::GuardrailFinding>) {
    let Ok(root) = target_dir.canonicalize() else {
        return (DeadCodeReport::default(), Vec::new());
    };
    let pipeline = SemanticPipeline::new(Arc::clone(registry));
    let Ok(summary) = pipeline.ingest_repository(&root) else {
        return (DeadCodeReport::default(), Vec::new());
    };
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
    let file_map: HashMap<u32, String> = summary
        .files
        .iter()
        .map(|f| (f.semantic.file_id.as_u32(), f.relative_path.clone()))
        .collect();
    let runtime_covered = collect_runtime_covered_symbols(&root, &summary);
    let dead_code = analyze_dead_code_sccs(
        &root,
        &graph,
        pipeline.symbol_table(),
        pipeline.interner(),
        &file_map,
        &runtime_covered,
        registry,
    );
    let all_rel: Vec<String> = summary
        .files
        .iter()
        .map(|f| f.relative_path.clone())
        .collect();
    let guardrails = tarkik_analyzer::evaluate_order4_guardrails(&root, &all_rel, &HashMap::new());
    (dead_code, guardrails)
}

fn collect_runtime_covered_symbols(
    root: &Path,
    summary: &SemanticIngestionSummary,
) -> HashSet<String> {
    let db_path = root.join(".tarkik").join("tarkik.db");
    if !db_path.is_file() {
        return HashSet::new();
    }
    let Ok(storage) = StorageEngine::open(&db_path) else {
        return HashSet::new();
    };
    let paths: Vec<&str> = summary
        .files
        .iter()
        .map(|f| f.relative_path.as_str())
        .collect();
    storage
        .query_runtime_coverage_for_paths(&paths)
        .unwrap_or_default()
        .into_iter()
        .map(|r| r.symbol_name)
        .collect()
}

/// Opt-in `--online` public registry verification for non-private dependencies only.
/// Enforces compliant `User-Agent`, 4s timeouts, and skips private/custom registries.
fn check_public_registries_online(report: &tarkik_analyzer::DepGuardReport) -> Vec<String> {
    let mut warnings = Vec::new();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(4)))
        .user_agent(format!(
            "tarkik/{} (https://github.com/kartikkumawat/tarkik)",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .into();

    for f in report
        .findings
        .iter()
        .filter(|f| {
            !f.is_private_or_custom && f.verdict != tarkik_analyzer::DepVerdict::LockfileUnsupported
        })
        .take(8)
    {
        match f.ecosystem {
            tarkik_analyzer::Ecosystem::Cargo => {
                let url = format!("https://crates.io/api/v1/crates/{}", f.normalized_name);
                if let Ok(mut resp) = agent.get(&url).call() {
                    if let Ok(body) = resp.body_mut().read_to_string() {
                        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
                            let recent = json["crate"]["recent_downloads"].as_u64().unwrap_or(0);
                            if recent < 13_000 {
                                warnings.push(format!(
                                    "crates.io '{}': low 90d downloads ({recent} < 13000)",
                                    f.raw_name
                                ));
                            }
                        }
                    }
                }
            }
            tarkik_analyzer::Ecosystem::Npm => {
                let encoded = f.normalized_name.replace('/', "%2F");
                let dl_url = format!("https://api.npmjs.org/downloads/point/last-week/{encoded}");
                if let Ok(mut resp) = agent.get(&dl_url).call() {
                    if let Ok(body) = resp.body_mut().read_to_string() {
                        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
                            let dl = json["downloads"].as_u64().unwrap_or(0);
                            if dl < 1_000 {
                                warnings.push(format!(
                                    "npm '{}': low weekly downloads ({dl} < 1000)",
                                    f.raw_name
                                ));
                            }
                        }
                    }
                }
            }
            tarkik_analyzer::Ecosystem::Python => {
                let url = format!("https://pypi.org/pypi/{}/json", f.normalized_name);
                if let Ok(mut resp) = agent.get(&url).call() {
                    if let Ok(body) = resp.body_mut().read_to_string() {
                        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) {
                            let release_count =
                                json["releases"].as_object().map(|m| m.len()).unwrap_or(0);
                            if release_count <= 1 {
                                warnings.push(format!(
                                    "PyPI '{}': single-release package (high slopsquatting risk)",
                                    f.raw_name
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    warnings
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SymbolCliRow {
    name: String,
    qualified_name: String,
    kind: String,
    file_path: String,
    line: u32,
}

fn build_info_json() -> serde_json::Value {
    let mut features: Vec<&'static str> = Vec::new();
    if cfg!(feature = "bundled-explorer") {
        features.push("bundled-explorer");
    }
    if cfg!(feature = "bundled-extra-langs") {
        features.push("bundled-extra-langs");
    }
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "features": features,
        "profile": env!("TARKIK_BUILD_PROFILE"),
        "git_sha": env!("TARKIK_GIT_SHA"),
    })
}

fn collect_symbols(
    root: &Path,
    kinds: &[String],
    limit: usize,
) -> Result<(Vec<SymbolCliRow>, usize)> {
    let db_path = root.join(".tarkik").join("tarkik.db");
    let mut rows: Vec<SymbolCliRow> = Vec::new();
    let mut loaded_from_db = false;

    if db_path.is_file() {
        if let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) {
            let sym_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
                .unwrap_or(0);
            if sym_count > 0 {
                let mut stmt = conn.prepare(
                    "SELECT s.name, s.qualified_name, s.kind, f.path, s.start_line \
                     FROM symbols s JOIN files f ON s.file_id = f.file_id",
                )?;
                let mapped = stmt.query_map([], |row| {
                    let name: String = row.get(0)?;
                    let qualified_name: String = row.get(1)?;
                    let kind_int: i64 = row.get(2)?;
                    let file_path: String = row.get(3)?;
                    let line: u32 = row.get(4)?;
                    Ok((name, qualified_name, kind_int, file_path, line))
                })?;
                for item in mapped {
                    let (name, qualified_name, kind_int, file_path, line) = item?;
                    let kind_u8 = u8::try_from(kind_int).unwrap_or(0);
                    let kind = symbol_kind_from_u8(kind_u8).as_str().to_string();
                    if !kinds.is_empty() && !kinds.iter().any(|k| k == &kind) {
                        continue;
                    }
                    rows.push(SymbolCliRow {
                        name,
                        qualified_name,
                        kind,
                        file_path: file_path.replace('\\', "/"),
                        line,
                    });
                }
                loaded_from_db = true;
            }
        }
    }

    if !loaded_from_db {
        let tarkik_dir = root.join(".tarkik");
        if let Ok(Some(manifest)) = tarkik_storage::CurrentManifest::load(&tarkik_dir) {
            let sym_path = tarkik_dir.join(format!("symbols.{}.jsonl", manifest.rev));
            if let Ok(file) = fs::File::open(&sym_path) {
                let mut reader = io::BufReader::with_capacity(64 * 1024, file);
                let mut line_buf = String::new();
                let mut total = 0usize;
                let mut valid = true;
                let unfiltered = kinds.is_empty();
                loop {
                    line_buf.clear();
                    let bytes_read = match reader.read_line(&mut line_buf) {
                        Ok(n) => n,
                        Err(_) => {
                            valid = false;
                            break;
                        }
                    };
                    if bytes_read == 0 {
                        break;
                    }
                    let trimmed = line_buf.trim_end();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if unfiltered && rows.len() >= limit {
                        total += 1;
                        continue;
                    }
                    let row: SymbolCliRow = match serde_json::from_str(trimmed) {
                        Ok(r) => r,
                        Err(_) => {
                            valid = false;
                            break;
                        }
                    };
                    if unfiltered || kinds.iter().any(|k| k == &row.kind) {
                        total += 1;
                        if rows.len() < limit {
                            rows.push(row);
                        }
                    }
                }
                if valid {
                    return Ok((rows, total));
                }
                rows.clear();
            }
        }
    }

    if !loaded_from_db {
        let registry = build_configured_registry();
        let pipeline = SemanticPipeline::new(registry);
        let summary = pipeline.ingest_repository(root)?;
        let symbol_table = pipeline.symbol_table();
        let interner = pipeline.interner();
        for f in &summary.files {
            let file_path = f.relative_path.replace('\\', "/");
            for sym in &f.semantic.symbols {
                let Some(hot) = symbol_table.get_hot(sym.id) else {
                    continue;
                };
                let kind = hot.symbol_kind().as_str().to_string();
                if !kinds.is_empty() && !kinds.iter().any(|k| k == &kind) {
                    continue;
                }
                let name = interner
                    .resolve_cow(hot.name_id())
                    .unwrap_or_default()
                    .into_owned();
                let qualified_name = interner
                    .resolve_cow(hot.qualified_name_id())
                    .unwrap_or_default()
                    .into_owned();
                rows.push(SymbolCliRow {
                    name,
                    qualified_name,
                    kind,
                    file_path: file_path.clone(),
                    line: sym.span.start.line,
                });
            }
        }
    }

    rows.sort_by(|a, b| {
        a.file_path
            .cmp(&b.file_path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.qualified_name.cmp(&b.qualified_name))
            .then_with(|| a.name.cmp(&b.name))
    });
    let total = rows.len();
    rows.truncate(limit);
    Ok((rows, total))
}

fn format_symbols_json(symbols: &[SymbolCliRow], total: usize, limit: usize) -> serde_json::Value {
    let truncated = symbols.len() < total;
    serde_json::json!({
        "symbols": symbols,
        "total": total,
        "truncated": truncated,
        "limit": limit,
    })
}

fn format_symbols_text(symbols: &[SymbolCliRow], total: usize) -> String {
    let truncated = symbols.len() < total;
    let mut out = format!("Symbols (showing {} of {}):\n", symbols.len(), total);
    for s in symbols {
        out.push_str(&format!(
            " - [{}] {} ({}:{})\n",
            s.kind, s.qualified_name, s.file_path, s.line
        ));
    }
    if truncated {
        out.push_str(&format!(
            "... truncated at {} of {} symbols (pass --limit {} to see more)\n",
            symbols.len(),
            total,
            total
        ));
    }
    out
}

fn run_symbols(
    target_dir_opt: Option<PathBuf>,
    kinds: Vec<String>,
    limit: usize,
    json_mode: bool,
) -> Result<()> {
    let root = resolve_target_dir(target_dir_opt)?;
    let (symbols, total) = collect_symbols(&root, &kinds, limit)?;
    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&format_symbols_json(&symbols, total, limit))?
        );
    } else {
        print!("{}", format_symbols_text(&symbols, total));
    }
    Ok(())
}

fn is_ts_declaration_file(path: &Path) -> bool {
    let lower = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    lower.ends_with(".d.ts") || lower.ends_with(".d.mts") || lower.ends_with(".d.cts")
}

fn flow_unsupported_language_payload(
    lang: SupportedLanguage,
    registry: Option<&LanguageRegistry>,
) -> serde_json::Value {
    let (msg, hint) = match lang {
        SupportedLanguage::Css | SupportedLanguage::Html => (
            format!(
                "CFG/DFG flow extraction is not supported for {} ({}); stylesheet/markup files do not contain executable control flow",
                lang.display_name(),
                lang.as_str()
            ),
            None,
        ),
        _ if registry.is_some_and(|r| r.is_disabled(lang)) => {
            let h = format!("tarkik lang activate {}", lang.as_str());
            (
                format!(
                    "CFG/DFG flow extraction is unavailable for {} ({}) because the grammar is deactivated. Run: {h}",
                    lang.display_name(),
                    lang.as_str()
                ),
                Some(h),
            )
        }
        _ if !lang.is_core_bundled() => {
            let h = format!("tarkik lang install {} --yes", lang.as_str());
            (
                format!(
                    "CFG/DFG flow extraction is unavailable for {} ({}) because the grammar is not installed. Run: {h}",
                    lang.display_name(),
                    lang.as_str()
                ),
                Some(h),
            )
        }
        _ => (
            format!(
                "CFG/DFG flow extraction is not supported for {} ({})",
                lang.display_name(),
                lang.as_str()
            ),
            None,
        ),
    };
    let mut payload = serde_json::json!({
        "error": "UnsupportedLanguage",
        "language": lang.as_str(),
        "message": msg,
    });
    if let (Some(h), Some(obj)) = (hint, payload.as_object_mut()) {
        obj.insert("hint".to_string(), serde_json::Value::String(h));
    }
    payload
}

#[cfg(test)]
fn flow_unsupported_language_json(lang: SupportedLanguage) -> serde_json::Value {
    flow_unsupported_language_payload(lang, None)
}

fn exit_flow_unsupported_language(
    lang: SupportedLanguage,
    registry: &LanguageRegistry,
    json_mode: bool,
) -> ! {
    let payload = flow_unsupported_language_payload(lang, Some(registry));
    if json_mode {
        println!("{}", payload);
    } else if let Some(msg) = payload.get("message").and_then(|v| v.as_str()) {
        eprintln!("Error: {msg}");
    }
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    std::process::exit(2);
}

fn contains_identifier(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let end = abs + needle.len();
        let left_ok = abs == 0 || !is_ident(bytes[abs - 1]);
        let right_ok = end == bytes.len() || !is_ident(bytes[end]);
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn find_unsupported_flow_target_language_with_registry(
    entries: &[(PathBuf, SupportedLanguage)],
    target: &str,
    registry: &LanguageRegistry,
) -> Option<SupportedLanguage> {
    for (path, lang) in entries {
        if is_ts_declaration_file(path) {
            continue;
        }
        if matches!(
            lang,
            SupportedLanguage::Python
                | SupportedLanguage::Rust
                | SupportedLanguage::TypeScript
                | SupportedLanguage::Tsx
                | SupportedLanguage::JavaScript
                | SupportedLanguage::Go
        ) && registry.get_for_path(path).is_some()
        {
            continue;
        }
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        if let Some(adapter) = registry.get(*lang) {
            if let Ok(mut parser) = tarkik_parser::TarkikParser::new(adapter) {
                if let Ok(parsed) = parser.parse_bytes(&bytes) {
                    if parsed
                        .declarations
                        .iter()
                        .any(|d| d.name == target || d.qualified_name == target)
                    {
                        return Some(*lang);
                    }
                    continue;
                }
            }
        }
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if contains_identifier(text, target) {
                return Some(*lang);
            }
        }
    }
    None
}

#[cfg(test)]
fn find_unsupported_flow_target_language(
    entries: &[(PathBuf, SupportedLanguage)],
    target: &str,
) -> Option<SupportedLanguage> {
    let registry = build_configured_registry();
    find_unsupported_flow_target_language_with_registry(entries, target, &registry)
}

fn run_flow(
    target: &str,
    target_dir_opt: Option<PathBuf>,
    dfg_mode: bool,
    json_mode: bool,
) -> Result<()> {
    let target_dir = resolve_target_dir(target_dir_opt)?;
    let direct_path = if Path::new(target).is_absolute() {
        PathBuf::from(target)
    } else {
        target_dir.join(target)
    };
    let registry = build_configured_registry();

    let mut matched_cfgs = Vec::new();
    let mut matched_dfgs = Vec::new();
    if direct_path.is_file() {
        if is_ts_declaration_file(&direct_path) {
            let msg = format!(
                "Skipped {}: TypeScript declaration files (.d.ts, .d.mts, .d.cts) contain type declarations only and no executable control flow.",
                direct_path.display()
            );
            if json_mode {
                let mut payload = serde_json::json!({
                    "skipped": true,
                    "reason": "TypeScriptDeclarationFile",
                    "path": direct_path.display().to_string(),
                    "message": msg,
                    "cfgs": [],
                });
                if dfg_mode {
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("dfgs".to_string(), serde_json::json!([]));
                    }
                }
                println!("{}", serde_json::to_string_pretty(&payload)?);
            } else {
                println!("{msg}");
            }
            return Ok(());
        }
        let lang = tarkik_language::SupportedLanguage::from_path(&direct_path)
            .ok_or_else(|| anyhow::anyhow!("Unsupported file type for CFG flow: {target}"))?;
        if matches!(lang, SupportedLanguage::Css | SupportedLanguage::Html) {
            exit_flow_unsupported_language(lang, &registry, json_mode);
        }
        let Some(adapter) = registry.get_for_path(&direct_path) else {
            exit_flow_unsupported_language(lang, &registry, json_mode);
        };
        let ts_lang = adapter.tree_sitter_language();
        let bytes = fs::read(&direct_path)?;
        matched_cfgs = match tarkik_parser::cfg::extract_function_cfgs_with_language(
            lang,
            ts_lang.clone(),
            &bytes,
        ) {
            Ok(cfgs) => cfgs,
            Err(tarkik_parser::ParserError::UnsupportedLanguage(_)) => {
                exit_flow_unsupported_language(lang, &registry, json_mode);
            }
            Err(e) => return Err(e.into()),
        };
        if dfg_mode {
            matched_dfgs = match tarkik_parser::dfg::extract_function_dfgs_with_language(
                lang, ts_lang, &bytes,
            ) {
                Ok(dfgs) => dfgs,
                Err(tarkik_parser::ParserError::UnsupportedLanguage(_)) => {
                    exit_flow_unsupported_language(lang, &registry, json_mode);
                }
                Err(e) => return Err(e.into()),
            };
        }
    } else {
        let entries =
            tarkik_filesystem::RepositoryScanner::new().scan_metadata_only(&target_dir)?;
        let mut unsupported_entries: Vec<(PathBuf, SupportedLanguage)> = Vec::new();
        for entry in entries {
            if is_ts_declaration_file(&entry.absolute_path) {
                continue;
            }
            let Some(lang) = tarkik_language::SupportedLanguage::from_path(&entry.absolute_path)
            else {
                continue;
            };
            if matches!(lang, SupportedLanguage::Css | SupportedLanguage::Html) {
                unsupported_entries.push((entry.absolute_path, lang));
                continue;
            }
            let Some(adapter) = registry.get_for_path(&entry.absolute_path) else {
                unsupported_entries.push((entry.absolute_path, lang));
                continue;
            };
            let ts_lang = adapter.tree_sitter_language();
            if let Ok(bytes) = fs::read(&entry.absolute_path) {
                if let Ok(cfgs) = tarkik_parser::cfg::extract_function_cfgs_with_language(
                    lang,
                    ts_lang.clone(),
                    &bytes,
                ) {
                    for cfg in cfgs {
                        let q = match &cfg.key.enclosing_type {
                            Some(t) => format!("{t}::{}", cfg.key.fn_name),
                            None => cfg.key.fn_name.clone(),
                        };
                        if cfg.key.fn_name == target || q == target {
                            matched_cfgs.push(cfg);
                        }
                    }
                }
                if dfg_mode {
                    if let Ok(dfgs) = tarkik_parser::dfg::extract_function_dfgs_with_language(
                        lang, ts_lang, &bytes,
                    ) {
                        for d in dfgs {
                            let q = match &d.key.enclosing_type {
                                Some(t) => format!("{t}::{}", d.key.fn_name),
                                None => d.key.fn_name.clone(),
                            };
                            if d.key.fn_name == target || q == target {
                                matched_dfgs.push(d);
                            }
                        }
                    }
                }
            }
        }
        if matched_cfgs.is_empty() && !unsupported_entries.is_empty() {
            if let Some(lang) = find_unsupported_flow_target_language_with_registry(
                &unsupported_entries,
                target,
                &registry,
            ) {
                exit_flow_unsupported_language(lang, &registry, json_mode);
            }
        }
    }

    if json_mode {
        if dfg_mode {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "cfgs": matched_cfgs,
                    "dfgs": matched_dfgs,
                }))?
            );
        } else {
            println!("{}", serde_json::to_string_pretty(&matched_cfgs)?);
        }
    } else {
        println!(
            "CFG Flow Analysis ({}): {} function(s) extracted",
            target,
            matched_cfgs.len()
        );
        for cfg in &matched_cfgs {
            let qual = match &cfg.key.enclosing_type {
                Some(t) => format!("{t}::{}", cfg.key.fn_name),
                None => cfg.key.fn_name.clone(),
            };
            println!(
                " - {} [lines {}-{}]: {} nodes, {} edges (branches={}, loops={}, err_exits={})",
                qual,
                cfg.key.start_line,
                cfg.key.end_line,
                cfg.nodes.len(),
                cfg.edges.len(),
                cfg.branch_count(),
                cfg.loop_count(),
                cfg.normalized_error_exit_count(),
            );
        }
        if dfg_mode {
            println!("DFG Def-Use Summary: {} function(s)", matched_dfgs.len());
            for d in &matched_dfgs {
                let qual = match &d.key.enclosing_type {
                    Some(t) => format!("{t}::{}", d.key.fn_name),
                    None => d.key.fn_name.clone(),
                };
                println!(
                    " - {} [lines {}-{}]: {} bindings, {} advisories",
                    qual,
                    d.key.start_line,
                    d.key.end_line,
                    d.bindings.len(),
                    d.advisories.len()
                );
                for adv in &d.advisories {
                    println!("   * [{:?}] L{}: {}", adv.kind, adv.line, adv.detail);
                }
            }
        }
    }
    Ok(())
}

fn run_pack(
    target: &str,
    target_dir_opt: Option<PathBuf>,
    budget: usize,
    session: Option<String>,
    reset_session: bool,
    cache_mode: tarkik_context::CacheMode,
    json_mode: bool,
) -> Result<()> {
    if let Some(ref sid) = session {
        tarkik_context::validate_session_id(sid).map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    let root = resolve_target_dir(target_dir_opt)?;
    let tarkik_dir = root.join(".tarkik");
    if session.is_some() {
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = tarkik_storage::StorageQuotaManager::prune_expired_sessions(
            &tarkik_dir,
            now_s,
            tarkik_storage::DEFAULT_SESSION_TTL_SECS,
        );
    }

    let registry = build_configured_registry();
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(&root)?;
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    let norm_target = target.replace('\\', "/");
    let mut file_paths = HashMap::with_capacity(summary.files.len());
    let mut seed_ids = Vec::new();
    let mut seed_files = Vec::new();
    for f in &summary.files {
        file_paths.insert(f.semantic.file_id, f.relative_path.clone());
        let file_match =
            f.relative_path == norm_target || f.relative_path.ends_with(&format!("/{norm_target}"));
        for s in &f.semantic.symbols {
            let Some(node) = graph.get_node(s.id) else {
                continue;
            };
            let name_arc = pipeline.interner().resolve(node.name);
            let name = name_arc.as_deref().unwrap_or("");
            let qname_arc = pipeline.interner().resolve(node.qualified_name);
            let qname = qname_arc.as_deref().unwrap_or(name);
            if file_match || name == target || qname == target {
                seed_ids.push(s.id);
                seed_files.push(f.relative_path.clone());
            }
        }
    }
    if seed_ids.is_empty() {
        let lower = target.to_lowercase();
        for f in &summary.files {
            if f.relative_path.to_lowercase().contains(&lower) {
                for s in &f.semantic.symbols {
                    seed_ids.push(s.id);
                    seed_files.push(f.relative_path.clone());
                }
            }
        }
    }
    if seed_ids.is_empty() {
        bail!(
            "Target '{target}' matched no symbols or files in {}",
            root.display()
        );
    }

    let db_path = tarkik_dir.join("tarkik.db");
    let co_changes: Vec<tarkik_context::CoChangeEdge> = if db_path.exists() {
        if let Ok(storage) = StorageEngine::open(&db_path) {
            seed_files.sort();
            seed_files.dedup();
            let refs: Vec<&str> = seed_files.iter().map(String::as_str).collect();
            storage
                .query_co_changes(&refs, 1, 25)
                .unwrap_or_default()
                .into_iter()
                .map(|h| tarkik_context::CoChangeEdge {
                    file_a: h.source_file,
                    file_b: h.coupled_file,
                    weight: h.co_count,
                })
                .collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let mut ranked = tarkik_context::rank_graph_ppr(
        &graph,
        pipeline.interner(),
        &file_paths,
        &seed_ids,
        &co_changes,
        &tarkik_context::PprRankConfig::default(),
    );

    let mut needed_paths: HashSet<String> = ranked.iter().map(|r| r.rel_path.clone()).collect();
    if let Some(ref sid) = session {
        if let Ok(Some(ledger)) = tarkik_context::load_session_ledger(&tarkik_dir, sid) {
            for fp in ledger.frozen_files.keys() {
                needed_paths.insert(fp.clone());
            }
        }
    }
    let mut source_files = HashMap::with_capacity(needed_paths.len());
    for rel in needed_paths {
        let full = root.join(&rel);
        if let Ok(text) = fs::read_to_string(&full) {
            source_files.insert(rel, text);
        }
    }

    // Populate symbol_occ_hash lazily strictly for Hop 0 target anchors
    if ranked.iter().any(|n| n.hop == 0) {
        let occ_reg = build_configured_registry();
        let mut digest_cache: HashMap<String, Vec<tarkik_analyzer::SymbolOccDigest>> =
            HashMap::new();
        for node in ranked.iter_mut().filter(|n| n.hop == 0) {
            if !digest_cache.contains_key(&node.rel_path) {
                let d = source_files
                    .get(&node.rel_path)
                    .and_then(|s| {
                        tarkik_analyzer::extract_symbol_occ_digests_with_registry(
                            &occ_reg,
                            Path::new(&node.rel_path),
                            s.as_bytes(),
                        )
                        .ok()
                    })
                    .unwrap_or_default();
                digest_cache.insert(node.rel_path.clone(), d);
            }
            if let Some(digests) = digest_cache.get(&node.rel_path) {
                node.symbol_occ_hash = digests
                    .iter()
                    .find(|d| d.qualified_name == node.qualified_name || d.symbol_name == node.name)
                    .map(|d| d.blake3_16.clone());
            }
        }
    }

    let packed = tarkik_context::pack_context_ppr(
        &tarkik_dir,
        "cli",
        &ranked,
        &source_files,
        budget,
        session.as_deref(),
        reset_session,
        cache_mode,
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;

    if json_mode {
        println!("{}", serde_json::to_string_pretty(&packed)?);
    } else {
        print!("{}", packed.packed_markdown);
        println!(
            "\n--- Pack Summary: {} / {} tokens (cascaded={}) ---",
            packed.budget.estimated_tokens_used,
            packed.budget.budget_tokens,
            packed.budget.cascaded_tokens
        );
    }
    Ok(())
}

fn run_find_reusable(query: &str, target_dir_opt: Option<PathBuf>, json_mode: bool) -> Result<()> {
    let root = resolve_target_dir(target_dir_opt)?;
    let registry = build_configured_registry();
    let pipeline = SemanticPipeline::new(Arc::clone(&registry));
    let summary = pipeline.ingest_repository(&root)?;
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    let mut report =
        tarkik_analyzer::find_reusable(&root, query, &graph, pipeline.interner(), &registry)?;
    // Resolve `file_id:<id>` placeholders into workspace relative paths for FST/BM25 results.
    let mut id_to_path = HashMap::with_capacity(summary.files.len());
    for f in &summary.files {
        id_to_path.insert(
            format!("file_id:{}", f.semantic.file_id.as_u32()),
            f.relative_path.clone(),
        );
    }
    for m in &mut report.matches {
        if let Some(rel) = id_to_path.get(&m.matched_rel_path) {
            m.matched_rel_path = rel.clone();
        }
    }

    if json_mode {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Reusable Code Search ({}, routing={}): {} match(es)",
            report.query,
            report.routing,
            report.matches.len()
        );
        for m in &report.matches {
            match m.jaccard_similarity {
                Some(j) => println!(
                    " - {} [{}:{}-{}] (jaccard={:.2}, fan_in={})",
                    m.matched_function,
                    m.matched_rel_path,
                    m.matched_start_line,
                    m.matched_end_line,
                    j,
                    m.fan_in
                ),
                None => println!(
                    " - {} [{}:{}-{}] (fan_in={})",
                    m.matched_function,
                    m.matched_rel_path,
                    m.matched_start_line,
                    m.matched_end_line,
                    m.fan_in
                ),
            }
        }
    }
    Ok(())
}

fn run_context_lint(target_dir_opt: Option<PathBuf>, json_mode: bool) -> Result<()> {
    let root = resolve_target_dir(target_dir_opt)?;
    let registry = build_configured_registry();
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(&root)?;
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    let report = tarkik_analyzer::lint_context_files(&root, &graph, pipeline.interner())?;
    if json_mode {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "Context-Drift Lint ({} instruction file(s) scanned, {} finding(s))",
            report.scanned_files.len(),
            report.findings.len()
        );
        for f in &report.findings {
            println!(
                " - [{}:{}: {:?}] {}",
                f.instruction_file, f.line, f.kind, f.message
            );
        }
    }
    Ok(())
}

fn run_trace_import(
    lcov_path: &Path,
    test_id: Option<String>,
    target_dir_opt: Option<PathBuf>,
    json_mode: bool,
) -> Result<()> {
    let root = resolve_target_dir(target_dir_opt)?;
    let lcov_abs = if lcov_path.is_absolute() {
        lcov_path.to_path_buf()
    } else {
        root.join(lcov_path)
    };
    let lcov_text = fs::read_to_string(&lcov_abs)
        .with_context(|| format!("Failed to read LCOV file '{}'", lcov_abs.display()))?;

    let registry = build_configured_registry();
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(&root)?;
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    let mut spans = Vec::new();
    for f in &summary.files {
        for s in &f.semantic.symbols {
            if let Some(node) = graph.get_node(s.id) {
                let name = pipeline
                    .interner()
                    .resolve(node.qualified_name)
                    .or_else(|| pipeline.interner().resolve(node.name));
                if let Some(sym_name) = name {
                    spans.push(tarkik_impact::SymbolLineSpan {
                        rel_path: f.relative_path.clone(),
                        symbol_name: sym_name.to_string(),
                        start_line: node.span.start.line,
                        end_line: node.span.end.line,
                    });
                }
            }
        }
    }

    let imported = tarkik_impact::parse_lcov_to_runtime_coverage(
        &lcov_text,
        &root,
        &spans,
        test_id.as_deref(),
    )?;

    let tarkik_dir = root.join(".tarkik");
    fs::create_dir_all(&tarkik_dir)?;
    let storage = StorageEngine::open(tarkik_dir.join("tarkik.db"))?;
    let db_rows: Vec<tarkik_storage::RuntimeCoverageRow> = imported
        .links
        .iter()
        .map(|l| tarkik_storage::RuntimeCoverageRow {
            test_id: l.test_id.clone(),
            rel_path: l.rel_path.clone(),
            symbol_name: l.symbol_name.clone(),
            hit_count: l.hit_count,
        })
        .collect();
    let persisted = storage.upsert_runtime_coverage_batch(&db_rows)?;

    if json_mode {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "records_processed": imported.records_processed,
                "covered_lines_mapped": imported.covered_lines_mapped,
                "runtime_links_persisted": persisted,
                "links": imported.links,
            }))?
        );
    } else {
        println!(
            "LCOV Trace Import: {} SF record(s), {} covered line(s) mapped, {} RuntimeObserved row(s) persisted into tarkik.db",
            imported.records_processed, imported.covered_lines_mapped, persisted
        );
    }
    Ok(())
}

fn run_impact_tests(
    target: &str,
    target_dir_opt: Option<PathBuf>,
    tests_only: bool,
    json_mode: bool,
) -> Result<()> {
    let root = resolve_target_dir(target_dir_opt)?;
    let registry = build_configured_registry();
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(&root)?;
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(
        &graph,
        pipeline.symbol_table(),
        pipeline.interner(),
        &summary.files,
        &cycles,
    );

    let db_path = root.join(".tarkik").join("tarkik.db");
    let storage = if db_path.exists() {
        StorageEngine::open(&db_path).ok()
    } else {
        None
    };

    let norm_target = target.replace('\\', "/");
    if root.join(&norm_target).is_file() {
        let mut rep = analyzer.analyze_file(&norm_target, 5)?;
        rep.recommended_test_command =
            tarkik_impact::format_workspace_batch_command(Some(&root), &rep.affected_tests);
        if let Some(ref st) = storage {
            if let Ok(rows) = st.query_runtime_coverage_for_paths(&[rep.file_path.as_str()]) {
                let links: Vec<tarkik_impact::RuntimeCoverageLink> = rows
                    .into_iter()
                    .map(|r| tarkik_impact::RuntimeCoverageLink {
                        test_id: r.test_id,
                        rel_path: r.rel_path,
                        symbol_name: r.symbol_name,
                        hit_count: r.hit_count,
                    })
                    .collect();
                ImpactAnalyzer::apply_runtime_coverage_file(&mut rep, &links);
            }
        }
        if json_mode {
            println!("{}", serde_json::to_string_pretty(&rep)?);
        } else {
            println!(
                "Predictive Test Slice ({}, confidence={})",
                rep.file_path, rep.test_confidence
            );
            for t in &rep.affected_tests {
                println!(
                    " - {} [{}:{}] -> {}",
                    t.test_name,
                    t.file_path,
                    t.framework,
                    tarkik_impact::format_workspace_run_command(
                        Some(&root),
                        &t.framework,
                        &t.file_path,
                        &t.test_name,
                    )
                );
            }
            for rt in &rep.runtime_trace_links {
                println!(
                    " - [TRACE] {} -> {}::{} (hits={})",
                    rt.test_id, rt.rel_path, rt.symbol_name, rt.hit_count
                );
            }
            if let Some(cmd) = &rep.recommended_test_command {
                println!("Recommended batch command: {cmd}");
            }
            if !tests_only {
                println!("{}", rep.summary);
            }
        }
    } else {
        let mut rep = analyzer.analyze_symbol_by_name(target, 5)?;
        rep.recommended_test_command =
            tarkik_impact::format_workspace_batch_command(Some(&root), &rep.affected_tests);
        if let Some(ref st) = storage {
            if let Ok(rows) = st.query_runtime_coverage_for_paths(&[rep.target_file.as_str()]) {
                let links: Vec<tarkik_impact::RuntimeCoverageLink> = rows
                    .into_iter()
                    .map(|r| tarkik_impact::RuntimeCoverageLink {
                        test_id: r.test_id,
                        rel_path: r.rel_path,
                        symbol_name: r.symbol_name,
                        hit_count: r.hit_count,
                    })
                    .collect();
                ImpactAnalyzer::apply_runtime_coverage(&mut rep, &links);
            }
        }
        if json_mode {
            println!("{}", serde_json::to_string_pretty(&rep)?);
        } else {
            println!(
                "Predictive Test Slice ({} in {}, confidence={})",
                rep.target_qualified_name, rep.target_file, rep.test_confidence
            );
            for t in &rep.affected_tests {
                println!(
                    " - {} [{}:{}] -> {}",
                    t.test_name,
                    t.file_path,
                    t.framework,
                    tarkik_impact::format_workspace_run_command(
                        Some(&root),
                        &t.framework,
                        &t.file_path,
                        &t.test_name,
                    )
                );
            }
            for rt in &rep.runtime_trace_links {
                println!(
                    " - [TRACE] {} -> {}::{} (hits={})",
                    rt.test_id, rt.rel_path, rt.symbol_name, rt.hit_count
                );
            }
            if let Some(cmd) = &rep.recommended_test_command {
                println!("Recommended batch command: {cmd}");
            }
            if !tests_only {
                println!("{}", rep.summary);
            }
        }
    }
    Ok(())
}

fn parse_iso8601_epoch(s: &str) -> Option<u64> {
    let trimmed = s.trim();
    if trimmed.len() < 19 {
        return None;
    }
    let year: u64 = trimmed.get(0..4)?.parse().ok()?;
    let month: u64 = trimmed.get(5..7)?.parse().ok()?;
    let day: u64 = trimmed.get(8..10)?.parse().ok()?;
    let hour: u64 = trimmed.get(11..13)?.parse().ok()?;
    let min: u64 = trimmed.get(14..16)?.parse().ok()?;
    let sec: u64 = trimmed.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour >= 24
        || min >= 60
        || sec >= 60
    {
        return None;
    }

    let y = if month <= 2 {
        year.checked_sub(1)?
    } else {
        year
    };
    let m = if month <= 2 { month + 9 } else { month - 3 };
    let era = y / 400;
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = (era as i64) * 146_097 + (doe as i64) - 719_468;
    if days < 0 {
        return None;
    }
    let total_secs = (days as u64) * 86_400 + hour * 3_600 + min * 60 + sec;
    Some(total_secs)
}

fn compute_percentile(sorted: &[f64], pct: usize) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (sorted.len() * pct / 100).min(sorted.len().saturating_sub(1));
    sorted[idx]
}

fn default_profile_log_path() -> PathBuf {
    let base = env::var("LOCALAPPDATA")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("tarkik").join("tarkik-profile.jsonl")
}

fn run_profile_report(log_path: Option<PathBuf>) -> Result<()> {
    let resolved_path = log_path.unwrap_or_else(default_profile_log_path);

    if !resolved_path.exists() {
        println!("============================================================");
        println!(" Tarkik Profile Report");
        println!(" Log file: {}", resolved_path.display());
        println!("============================================================");
        println!("No profile log file found at this location.");
        println!("Telemetry is automatically written when running 'tarkik ui' or sessions with profiling active.");
        println!("============================================================");
        return Ok(());
    }

    let file = fs::File::open(&resolved_path).with_context(|| {
        format!(
            "Failed to open profile log file: {}",
            resolved_path.display()
        )
    })?;

    let reader = std::io::BufReader::new(file);

    let mut sessions_found: usize = 0;
    let mut total_samples: usize = 0;
    let mut rss_values: Vec<f64> = Vec::new();
    let mut cpu_values: Vec<f64> = Vec::new();
    let mut last_ts_epoch: Option<u64> = None;
    let mut detected_tier: Option<String> = None;
    let mut detected_cores: Option<usize> = None;
    let mut detected_ram: Option<u64> = None;

    for line_res in reader.lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let val: serde_json::Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let event = val.get("event").and_then(|e| e.as_str());
        let ts_epoch = val
            .get("ts")
            .and_then(|t| t.as_str())
            .and_then(parse_iso8601_epoch);

        if let Some(tier) = val.get("tier").and_then(|t| t.as_str()) {
            detected_tier = Some(tier.to_string());
        }
        if let Some(cores) = val.get("cpu_cores").and_then(|c| c.as_u64()) {
            detected_cores = Some(cores as usize);
        }
        if let Some(ram) = val.get("total_ram_mb").and_then(|r| r.as_u64()) {
            detected_ram = Some(ram);
        }

        if event == Some("start") {
            sessions_found += 1;
        } else if let Some(curr) = ts_epoch {
            match last_ts_epoch {
                Some(prev) => {
                    if curr.saturating_sub(prev) > 60 {
                        sessions_found += 1;
                    }
                }
                None => {
                    if sessions_found == 0 {
                        sessions_found = 1;
                    }
                }
            }
        }

        if let Some(curr) = ts_epoch {
            last_ts_epoch = Some(curr);
        }

        if let (Some(rss), Some(cpu)) = (
            val.get("rss_mb").and_then(|v| v.as_f64()),
            val.get("cpu_pct").and_then(|v| v.as_f64()),
        ) {
            rss_values.push(rss);
            cpu_values.push(cpu);
            total_samples += 1;
        }
    }

    if sessions_found == 0 && total_samples > 0 {
        sessions_found = 1;
    }

    rss_values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    cpu_values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let rss_p50 = compute_percentile(&rss_values, 50);
    let rss_p95 = compute_percentile(&rss_values, 95);
    let rss_p99 = compute_percentile(&rss_values, 99);
    let rss_peak = rss_values.last().copied().unwrap_or(0.0);

    let cpu_p50 = compute_percentile(&cpu_values, 50);
    let cpu_p95 = compute_percentile(&cpu_values, 95);
    let cpu_p99 = compute_percentile(&cpu_values, 99);
    let cpu_peak = cpu_values.last().copied().unwrap_or(0.0);

    let (resource_tier, cpu_cores, total_ram_mb) =
        match (detected_tier, detected_cores, detected_ram) {
            (Some(t), Some(c), Some(r)) => (t, c, r),
            (t_opt, c_opt, r_opt) => {
                let hw = tarkik_core::HardwareProfile::detect();
                let t = t_opt.unwrap_or_else(|| hw.resource_tier.as_str().to_string());
                let c = c_opt.unwrap_or(hw.cpu_cores);
                let r = r_opt.unwrap_or(hw.total_ram_mb);
                (t, c, r)
            }
        };

    let rss_regression = if rss_peak > 200.0 { "YES" } else { "NO" };
    let cpu_regression = if cpu_p95 > 50.0 { "YES" } else { "NO" };

    println!("============================================================");
    println!(" Tarkik Profile Report");
    println!(" Log file: {}", resolved_path.display());
    println!("============================================================");
    println!(" Sessions found: {}", sessions_found);
    println!(" Total samples:  {}", total_samples);
    println!("------------------------------------------------------------");
    println!(
        " RSS (MB):  p50={:.1}  p95={:.1}  p99={:.1}  peak={:.1}",
        rss_p50, rss_p95, rss_p99, rss_peak
    );
    println!(
        " CPU (%):   p50={:.1}  p95={:.1}  p99={:.1}  peak={:.1}",
        cpu_p50, cpu_p95, cpu_p99, cpu_peak
    );
    println!("------------------------------------------------------------");
    println!(" Resource Tier: {}", resource_tier);
    println!(" CPU Cores:     {}", cpu_cores);
    println!(" Total RAM:     {} MB", total_ram_mb);
    println!("------------------------------------------------------------");
    println!(" Regressions vs baseline:");
    println!("   - Peak RSS exceeds 200 MB threshold: {}", rss_regression);
    println!("   - CPU p95 exceeds 50%: {}", cpu_regression);
    println!("============================================================");

    Ok(())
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

fn dispatch_plugin(plugin: &str, forwarded_args: &[String], auto_yes: bool) -> Result<()> {
    let tarkik_home = installer::resolve_tarkik_home();
    let version = env!("CARGO_PKG_VERSION");

    let bin_path = match installer::verify_cached_plugin(&tarkik_home, version, plugin) {
        Ok(path) => path,
        Err(verify_err) => {
            let expected_path = installer::plugin_install_path(&tarkik_home, version, plugin);
            if expected_path.exists() {
                return Err(verify_err);
            }
            if !auto_yes {
                print!(
                    "Plugin '{}' (v{}) is not installed. Download and install now? [y/N]: ",
                    plugin, version
                );
                io::stdout().flush()?;
                let mut answer = String::new();
                io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                    bail!("Plugin '{}' is not installed. Run 'tarkik plugin install {}' to install it.", plugin, plugin);
                }
            }
            let opts = installer::InstallOptions {
                tarkik_home: tarkik_home.clone(),
                ..installer::InstallOptions::default()
            };
            installer::install_plugin(&opts, plugin, version)?;
            installer::verify_cached_plugin(&tarkik_home, version, plugin)?
        }
    };

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(&bin_path).args(forwarded_args).exec();
        bail!(
            "Failed to exec plugin '{}' at {}: {err}",
            plugin,
            bin_path.display()
        );
    }

    #[cfg(not(unix))]
    {
        let status = Command::new(&bin_path)
            .args(forwarded_args)
            .status()
            .with_context(|| {
                format!(
                    "Failed to spawn plugin '{}' at {}",
                    plugin,
                    bin_path.display()
                )
            })?;
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        Ok(())
    }
}

fn render_agent_directives(compact: bool) -> &'static str {
    if compact {
        "# Tarkik MCP Directives (Compact Mode)\n\
- Do NOT read entire source files blindly when exploring or locating logic.\n\
- Step 1 (Overview): Call `tarkik_explore(mode=\"overview\")` once at the start of a task.\n\
- Step 2 (Discovery): Call `tarkik_explore(mode=\"search\", query=\"...\", limit=5)`.\n\
- Step 3 (Context): Call `tarkik_expand(mode=\"symbol\", symbol_name=\"...\")` or `tarkik_expand(mode=\"source\", file_path=\"...\", start_line=1, end_line=60)`.\n\
- Step 4 (Pre-Edit Impact): Call `tarkik_verify(mode=\"impact\", symbol_name=\"...\", max_depth=3)` before modifying code.\n\
- After edits, run `tarkik_verify(mode=\"verify_diff\")` to check AST security rules and regression tests.\n"
    } else {
        "# Tarkik MCP Directives\n\
- Do NOT read entire source files blindly when exploring or locating logic.\n\
- Step 1 (Overview): Call `get_project_overview` once at the start of a task.\n\
- Step 2 (Discovery): Call `search_symbols` with `limit: 5` and explicit `kind` when known.\n\
- Step 3 (Context): Call `get_function_context` for signatures, callers, and callees; use `get_source_code` only with explicit `start_line` and `end_line`.\n\
- Step 4 (Pre-Edit Impact): ALWAYS call `analyze_change_impact` (with `max_depth: 3`) before modifying a symbol or file.\n\
- When assembling broader context, use `build_context` with `max_tokens: 2000` and `max_depth: 2`.\n\
- After edits, run the recommended test command from impact analysis (and `verify_diff` if available).\n"
    }
}

fn write_agent_config_atomic(
    root: &Path,
    filename: &str,
    content: &str,
    force: bool,
) -> Result<PathBuf> {
    let canonical_root = root
        .canonicalize()
        .context("Failed to canonicalize repository root")?;
    let dest = canonical_root.join(filename);
    if let Ok(meta) = fs::symlink_metadata(&dest) {
        if meta.file_type().is_symlink() {
            bail!(
                "Refusing to write '{}' because destination is a symlink (possible path escape).",
                dest.display()
            );
        }
        if !force {
            bail!(
                "'{}' already exists. Pass --force to overwrite it.",
                dest.display()
            );
        }
    }
    let tmp = canonical_root.join(format!(".{filename}.tarkik.tmp.{}", std::process::id()));
    let write_res = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp)
            .with_context(|| format!("Failed to create temp file '{}'", tmp.display()))?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &dest).with_context(|| {
            format!(
                "Failed to atomically replace '{}' from '{}'",
                dest.display(),
                tmp.display()
            )
        })?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res?;
    Ok(dest)
}

fn emit_agent_config_files(
    target_dir_opt: Option<PathBuf>,
    emit_cursorrules: bool,
    emit_claude_md: bool,
    force: bool,
    compact: bool,
) -> Result<()> {
    let target_dir = resolve_target_dir(target_dir_opt)?;
    let content = render_agent_directives(compact);
    if emit_cursorrules {
        let p = write_agent_config_atomic(&target_dir, ".cursorrules", content, force)?;
        println!("Emitted {}", p.display());
    }
    if emit_claude_md {
        let p = write_agent_config_atomic(&target_dir, "CLAUDE.md", content, force)?;
        println!("Emitted {}", p.display());
    }
    Ok(())
}

struct McpCommandOptions {
    target_dir_opt: Option<PathBuf>,
    persist_flag: bool,
    storage_quota_mb: Option<u64>,
    allow_writes: bool,
    emit_cursorrules: bool,
    emit_claude_md: bool,
    force: bool,
    compact: bool,
}

fn run_mcp(opts: McpCommandOptions) -> Result<()> {
    if opts.emit_cursorrules || opts.emit_claude_md {
        return emit_agent_config_files(
            opts.target_dir_opt,
            opts.emit_cursorrules,
            opts.emit_claude_md,
            opts.force,
            opts.compact,
        );
    }
    let target_dir = resolve_target_dir(opts.target_dir_opt)?;
    let persist_path = if opts.persist_flag {
        Some(target_dir.join(".tarkik").join("tarkik.db"))
    } else {
        None
    };
    let toolset = if opts.compact {
        tarkik_mcp::McpToolset::Compact
    } else {
        tarkik_mcp::McpToolset::Legacy
    };
    let state = tarkik_mcp::McpState::initialize_with_options(
        &target_dir,
        persist_path.as_deref(),
        opts.storage_quota_mb,
        opts.allow_writes,
    )
    .context("Failed to initialize Tarkik MCP state")?
    .with_toolset(toolset);
    reclaim_mimalloc_pages();

    let server = tarkik_mcp::McpServer::new(Arc::new(state));
    server.run_stdio().context("MCP stdio server error")?;
    Ok(())
}

fn run_plugin_install(name: &str, version_opt: Option<&str>, yes: bool) -> Result<()> {
    let version = version_opt.unwrap_or(env!("CARGO_PKG_VERSION"));
    if !yes {
        print!("Install plugin '{}' (v{})? [y/N]: ", name, version);
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            println!("Cancelled.");
            return Ok(());
        }
    }
    let opts = installer::InstallOptions::default();
    let installed = installer::install_plugin(&opts, name, version)?;
    let canonical = installer::normalize_plugin_name(name);
    if canonical != name {
        println!(
            "Installed plugin '{}' (alias for '{}') v{} at {}",
            name,
            canonical,
            version,
            installed.display()
        );
    } else {
        println!(
            "Installed plugin '{}' v{} at {}",
            name,
            version,
            installed.display()
        );
    }
    Ok(())
}

fn run_plugin_list() -> Result<()> {
    let tarkik_home = installer::resolve_tarkik_home();
    let plugins = installer::list_installed_plugins(&tarkik_home)?;
    if plugins.is_empty() {
        println!("No plugins installed in {}.", tarkik_home.display());
    } else {
        for (ver, name, path) in plugins {
            println!("{ver}\t{name}\t{}", path.display());
        }
    }
    Ok(())
}

fn run_lang_install(lang: &str, version_opt: Option<&str>, yes: bool) -> Result<()> {
    let version = version_opt.unwrap_or(env!("CARGO_PKG_VERSION"));
    if !yes {
        print!("Install grammar '{}' (v{})? [y/N]: ", lang, version);
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            println!("Cancelled.");
            return Ok(());
        }
    }
    let canonical = installer::normalize_lang_name(lang)?;
    let opts = installer::InstallOptions::default();
    let installed = installer::install_grammar(&opts, &canonical, version)?;
    println!(
        "Installed grammar '{}' v{} at {}",
        canonical,
        version,
        installed.display()
    );
    if canonical == "typescript" {
        let tsx_installed = installer::install_grammar(&opts, "tsx", version)?;
        println!(
            "Installed grammar 'tsx' (companion for .tsx files) v{} at {}",
            version,
            tsx_installed.display()
        );
    }
    Ok(())
}

fn build_configured_registry() -> Arc<LanguageRegistry> {
    let tarkik_home = installer::resolve_tarkik_home();
    let loader =
        tarkik_language::DynamicGrammarLoader::new(tarkik_home.clone(), env!("CARGO_PKG_VERSION"));
    let registry = Arc::new(LanguageRegistry::with_dynamic_loader(loader));
    registry.apply_disabled_names(installer::load_disabled_langs(&tarkik_home));
    registry
}

fn run_lang_set_active(lang: &str, active: bool) -> Result<()> {
    let tarkik_home = installer::resolve_tarkik_home();
    let (canonical, changed) = installer::set_lang_active(&tarkik_home, lang, active)?;
    let state = if active { "active" } else { "deactivated" };
    if changed {
        println!("Language '{canonical}' is now {state}.");
    } else {
        println!("Language '{canonical}' is already {state}.");
    }
    if canonical == "typescript" {
        let (_, tsx_changed) = installer::set_lang_active(&tarkik_home, "tsx", active)?;
        if tsx_changed {
            println!("Language 'tsx' (companion for .tsx files) is now {state}.");
        }
    }
    Ok(())
}

fn run_lang_list() -> Result<()> {
    let tarkik_home = installer::resolve_tarkik_home();
    let disabled = installer::load_disabled_langs(&tarkik_home);
    let installed = installer::list_installed_grammars(&tarkik_home)?;
    let version_dir = format!("v{}", env!("CARGO_PKG_VERSION"));

    let mut installed_map: std::collections::HashMap<String, (String, PathBuf)> =
        std::collections::HashMap::new();
    for (ver, lang, path) in installed {
        if ver == version_dir || !installed_map.contains_key(&lang) {
            installed_map.insert(lang, (ver, path));
        }
    }
    let manifest_dir = tarkik_home.join("manifests").join(&version_dir);
    let has_signed_manifest = manifest_dir.join("SHA256SUMS.txt").is_file()
        && manifest_dir.join("SHA256SUMS.txt.sig").is_file();

    let bundled = [
        ("rust", "bundled"),
        ("python", "bundled"),
        ("css", "bundled"),
        ("html", "bundled"),
    ];
    let dynamic = ["typescript", "tsx", "javascript", "go"];

    println!(
        "{:<13} {:<18} {:<10} LOCATION",
        "LANGUAGE", "STATUS", "SOURCE"
    );
    println!("{}", "-".repeat(76));

    for (lang, source) in bundled {
        let status = if disabled.contains(lang) {
            "deactivated"
        } else {
            "active"
        };
        println!("{lang:<13} {status:<18} {source:<10} built-in");
    }

    for lang in dynamic {
        let (status, location) = match installed_map.get(lang) {
            Some((ver, path)) => {
                if disabled.contains(lang) {
                    ("deactivated".to_string(), path.display().to_string())
                } else if ver != &version_dir {
                    (
                        format!("outdated ({ver})"),
                        format!("{} (run: tarkik lang install {lang} --yes)", path.display()),
                    )
                } else if !has_signed_manifest {
                    (
                        "unverified".to_string(),
                        format!("{} (missing manifest for {version_dir})", path.display()),
                    )
                } else {
                    ("active".to_string(), path.display().to_string())
                }
            }
            None => {
                let st = if disabled.contains(lang) {
                    "deactivated".to_string()
                } else {
                    "not-installed".to_string()
                };
                (st, format!("run: tarkik lang install {lang} --yes"))
            }
        };
        println!("{lang:<13} {status:<18} {:<10} {location}", "dynamic");
    }

    println!();
    println!("Tip: tarkik lang activate <lang> | tarkik lang deactivate <lang>");
    Ok(())
}

fn main() -> Result<()> {
    init_allocator();
    let raw_args: Vec<String> = env::args().collect();
    let action = parse_args(raw_args.iter().cloned())?;

    // Line-1 Plugin Dispatch right after parse_args (before SQLite/sysinfo/LanguageRegistry/telemetry).
    match &action {
        CliAction::PluginDispatch { plugin, args, yes } => {
            return dispatch_plugin(plugin, args, *yes);
        }
        #[cfg(not(feature = "bundled-explorer"))]
        CliAction::Ui { .. } => {
            let forwarded: Vec<String> = raw_args.iter().skip(2).cloned().collect();
            let yes = forwarded.iter().any(|a| a == "--yes" || a == "-y");
            let clean_args: Vec<String> = forwarded
                .into_iter()
                .filter(|a| a != "--yes" && a != "-y")
                .collect();
            return dispatch_plugin("ui", &clean_args, yes);
        }
        _ => {}
    }

    match action {
        CliAction::Help => {
            print_help();
            Ok(())
        }
        CliAction::Version => {
            println!("tarkik {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        CliAction::BuildInfo => {
            println!("{}", serde_json::to_string(&build_info_json())?);
            Ok(())
        }
        CliAction::Symbols {
            target_dir,
            kinds,
            limit,
            json,
        } => run_symbols(target_dir, kinds, limit, json),
        CliAction::PluginDispatch { .. } => unreachable!("handled in Line-1 Plugin Dispatch"),
        CliAction::Mcp {
            target_dir,
            persist,
            storage_quota_mb,
            allow_writes,
            emit_cursorrules,
            emit_claude_md,
            force,
            compact,
        } => run_mcp(McpCommandOptions {
            target_dir_opt: target_dir,
            persist_flag: persist,
            storage_quota_mb,
            allow_writes,
            emit_cursorrules,
            emit_claude_md,
            force,
            compact,
        }),
        CliAction::PluginInstall { name, version, yes } => {
            run_plugin_install(&name, version.as_deref(), yes)
        }
        CliAction::PluginList => run_plugin_list(),
        CliAction::LangInstall { lang, version, yes } => {
            run_lang_install(&lang, version.as_deref(), yes)
        }
        CliAction::LangList => run_lang_list(),
        CliAction::LangSetActive { lang, active } => run_lang_set_active(&lang, active),
        CliAction::Capability {
            subcommand,
            target_dir,
            strict,
            json,
        } => {
            let root = resolve_target_dir(target_dir)?;
            capability::run_capability_command(&subcommand, &root, strict, json)
        }
        CliAction::Update(opts) => installer::run_update(opts),
        CliAction::DiagnoseTrace {
            trace_path,
            repo_dir,
        } => diagnose::run_diagnose_trace(&trace_path, repo_dir.as_deref()),
        CliAction::CheckSpec { repo_dir, yes } => {
            spec_check::run_check_spec(repo_dir.as_deref(), yes)
        }
        CliAction::ProfileReport { log_path } => run_profile_report(log_path),
        CliAction::TelemetryDump {
            file_path,
            top_slow,
            top_mem,
        } => run_telemetry_dump(file_path, top_slow, top_mem),
        CliAction::Audit {
            target_dir,
            json,
            no_tests,
            min_severity,
            online,
        } => run_audit(target_dir, json, no_tests, min_severity, online),
        CliAction::Flow {
            target,
            target_dir,
            dfg,
            json,
        } => run_flow(&target, target_dir, dfg, json),
        CliAction::Pack {
            target,
            target_dir,
            budget,
            session,
            reset_session,
            cache_mode,
            json,
        } => run_pack(
            &target,
            target_dir,
            budget,
            session,
            reset_session,
            cache_mode,
            json,
        ),
        CliAction::FindReusable {
            query,
            target_dir,
            json,
        } => run_find_reusable(&query, target_dir, json),
        CliAction::ContextLint { target_dir, json } => run_context_lint(target_dir, json),
        CliAction::TraceImport {
            lcov_path,
            test_id,
            target_dir,
            json,
        } => run_trace_import(&lcov_path, test_id, target_dir, json),
        CliAction::ImpactTests {
            target,
            target_dir,
            tests_only,
            json,
        } => run_impact_tests(&target, target_dir, tests_only, json),
        CliAction::ReviewPack {
            target_dir,
            diff_range,
            json,
        } => run_review_pack(target_dir, diff_range, json),
        CliAction::ReviewProof {
            target_dir,
            diff_range,
            fail_on_unverified,
            strict_checkpoint,
            json,
        } => run_review_proof(
            target_dir,
            diff_range,
            fail_on_unverified,
            strict_checkpoint,
            json,
        ),
        #[cfg(feature = "bundled-explorer")]
        CliAction::Ui {
            target_dir,
            root_file,
            port,
            depth,
            no_open,
            export_html,
            export_md,
            full_project,
        } => run_ui(
            target_dir,
            root_file,
            port,
            depth,
            no_open,
            export_html,
            export_md,
            full_project,
        ),
        #[cfg(not(feature = "bundled-explorer"))]
        CliAction::Ui { .. } => unreachable!("handled in Line-1 Plugin Dispatch"),
        CliAction::Run {
            target_dir,
            impact_target,
            persist,
            storage_quota_mb,
            no_fts,
            full_text,
            json,
        } => run_pipeline(
            target_dir,
            impact_target,
            persist,
            storage_quota_mb,
            no_fts,
            full_text,
            json,
        ),
    }
}

struct ProfileScanStats {
    files: usize,
    symbols: usize,
    edges: usize,
    cycles: usize,
    blob_cache_hits: usize,
    files_parsed: usize,
    blake3_rehashes: usize,
}

fn build_profile_json_payload_with_stats(
    target_dir: &Path,
    persist: bool,
    incremental: bool,
    stats: ProfileScanStats,
) -> serde_json::Value {
    let metrics = tarkik_core::profiler::sample_process_metrics();
    let peak_rss_bytes = tarkik_core::profiler::peak_rss_bytes();
    serde_json::json!({
        "target_dir": target_dir.display().to_string(),
        "persist": persist,
        "incremental": incremental,
        "files": stats.files,
        "symbols": stats.symbols,
        "edges": stats.edges,
        "cycles": stats.cycles,
        "blob_cache_hits": stats.blob_cache_hits,
        "files_parsed": stats.files_parsed,
        "blake3_rehashes": stats.blake3_rehashes,
        "rss_bytes": metrics.rss_bytes,
        "peak_rss_bytes": peak_rss_bytes,
        "commit_bytes": metrics.commit_bytes,
        "page_faults": metrics.page_faults,
        "elapsed_msecs": metrics.elapsed_msecs,
    })
}

fn build_profile_json_payload(
    target_dir: &Path,
    persist: bool,
    incremental: bool,
    files: usize,
    symbols: usize,
    edges: usize,
    cycles: usize,
) -> serde_json::Value {
    build_profile_json_payload_with_stats(
        target_dir,
        persist,
        incremental,
        ProfileScanStats {
            files,
            symbols,
            edges,
            cycles,
            blob_cache_hits: 0,
            files_parsed: files,
            blake3_rehashes: files,
        },
    )
}

fn run_pipeline(
    target_dir_opt: Option<PathBuf>,
    impact_target: Option<String>,
    persist_flag: bool,
    storage_quota_mb: Option<u64>,
    no_fts: bool,
    full_text: bool,
    json: bool,
) -> Result<()> {
    tracing_subscriber::fmt::init();

    let hw = tarkik_core::HardwareProfile::global();
    let _adaptive = tarkik_core::AdaptiveConfig::from_tier(hw.resource_tier);
    let _profiler = tarkik_core::SystemProfiler::new(default_profile_log_path(), hw.clone());

    let target_dir = resolve_target_dir(target_dir_opt)?;
    let db_path = if persist_flag {
        Some(target_dir.join(".tarkik").join("tarkik.db"))
    } else {
        None
    };

    if !json {
        println!("============================================================");
        println!(
            " Tarkik Engine v{} - Full-Stack 5-Phase Pipeline",
            env!("CARGO_PKG_VERSION")
        );
        println!(" Target Repository: {}", target_dir.display());
        if let Some(ref path) = db_path {
            println!(
                " Storage Mode:      Persistent WAL SQLite -> {}",
                path.display()
            );
        } else {
            println!(" Storage Mode:      In-Memory WAL Checkpoints (Zero Disk I/O)");
        }
        println!("============================================================");
    }

    let registry = build_configured_registry();
    let mut pipeline = SemanticPipeline::new(Arc::clone(&registry));

    if impact_target.is_none() && persist_flag {
        if !full_text
            && try_incremental_slab_persist(&target_dir, &registry, storage_quota_mb, json)?
        {
            reclaim_mimalloc_pages();
            return Ok(());
        }
        if let Some(ref path) = db_path {
            if path.exists()
                && try_incremental_persist(&target_dir, path, storage_quota_mb, &pipeline, json)?
            {
                reclaim_mimalloc_pages();
                return Ok(());
            }
        }
    }

    let cold_scan_start_unix_ns = tarkik_storage::current_unix_ns();
    // Phases 1-3: Streaming Ingestion, Parsing & Semantic Resolution
    let summary = pipeline
        .ingest_repository(&target_dir)
        .context("failed to ingest repository")?;
    reclaim_mimalloc_pages();

    // Phase 4: Graph Models & Call Graph Construction
    let graph_start = Instant::now();
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
    let graph_duration = graph_start.elapsed();

    // Graph Intelligence: Detect cycles & recursive loops
    let cycles = detect_cycles(&graph);

    // Phase 5: Storage & History Layer (default persistent hot path: GraphSlab + SearchFst;
    // `--full-text` opts into full SQLite FTS5 / Tantivy indexing)
    let storage_start = Instant::now();
    let (synced_symbols, synced_edges, snapshot_meta) = if persist_flag && !full_text {
        let tarkik_dir = target_dir.join(".tarkik");
        let lock = tarkik_storage::SlabWriteLock::acquire(&tarkik_dir)
            .context("failed to acquire .tarkik/write.lock")?;
        let csr = graph.build_soa_csr();
        let node_count = csr.total_node_count();
        let edge_count = csr.raw_base_slices().2.len();
        let rev_id = format!("r{}", summary.files.len());
        tarkik_storage::write_graph_slab(&tarkik_dir, &rev_id, &csr, &lock)
            .context("failed to write graph.<rev>.slab")?;
        if !no_fts {
            let interner = pipeline.interner();
            let mut fst_docs: Vec<(u32, String)> = Vec::new();
            let _ = pipeline
                .symbol_table()
                .try_for_each_record(|sym| -> Result<()> {
                    let name = interner.resolve_cow(sym.name).unwrap_or_default();
                    let qname = interner.resolve_cow(sym.qualified_name).unwrap_or_default();
                    if let Ok(id32) = u32::try_from(sym.id.0) {
                        fst_docs.push((id32, format!("{name} {qname}")));
                    }
                    Ok(())
                });
            tarkik_storage::write_search_fst_segment(
                &tarkik_dir,
                &rev_id,
                fst_docs.iter().map(|(id, text)| (*id, text.as_str())),
                &lock,
            )
            .context("failed to write search.<rev>.fst")?;
        }
        if let Ok(Some(mut manifest)) = tarkik_storage::CurrentManifest::load(&tarkik_dir) {
            manifest.scan_start_unix_ns = cold_scan_start_unix_ns;
            let _ = manifest.publish_locked(&tarkik_dir, &lock);
        }
        {
            let interner = pipeline.interner();
            let symbol_table = pipeline.symbol_table();
            let mut sym_rows: Vec<SymbolCliRow> = Vec::with_capacity(summary.total_symbols_indexed);
            for f in &summary.files {
                let file_path = f.relative_path.replace('\\', "/");
                for sym in &f.semantic.symbols {
                    let Some(hot) = symbol_table.get_hot(sym.id) else {
                        continue;
                    };
                    let kind = hot.symbol_kind().as_str().to_string();
                    let name = interner
                        .resolve_cow(hot.name_id())
                        .unwrap_or_default()
                        .into_owned();
                    let qualified_name = interner
                        .resolve_cow(hot.qualified_name_id())
                        .unwrap_or_default()
                        .into_owned();
                    sym_rows.push(SymbolCliRow {
                        name,
                        qualified_name,
                        kind,
                        file_path: file_path.clone(),
                        line: sym.span.start.line,
                    });
                }
            }
            sym_rows.sort_by(|a, b| {
                a.file_path
                    .cmp(&b.file_path)
                    .then_with(|| a.line.cmp(&b.line))
                    .then_with(|| a.qualified_name.cmp(&b.qualified_name))
                    .then_with(|| a.name.cmp(&b.name))
            });
            let tmp_sym_path = tarkik_dir.join(format!("symbols.{rev_id}.jsonl.tmp"));
            let final_sym_path = tarkik_dir.join(format!("symbols.{rev_id}.jsonl"));
            if let Ok(f) = fs::File::create(&tmp_sym_path) {
                let mut writer = io::BufWriter::with_capacity(128 * 1024, f);
                let mut ok = true;
                for row in &sym_rows {
                    if serde_json::to_writer(&mut writer, row).is_err()
                        || writer.write_all(b"\n").is_err()
                    {
                        ok = false;
                        break;
                    }
                }
                if ok && writer.flush().is_ok() {
                    drop(writer);
                    let _ = fs::rename(&tmp_sym_path, &final_sym_path);
                } else {
                    drop(writer);
                    let _ = fs::remove_file(&tmp_sym_path);
                }
            }
        }
        let mut stat_entries = HashMap::with_capacity(summary.files.len());
        for f in &summary.files {
            if let Ok(meta) = fs::metadata(target_dir.join(&f.relative_path)) {
                let posix = tarkik_storage::normalize_rel_path_posix(&f.relative_path);
                stat_entries.insert(posix, tarkik_storage::StatFingerprint::from_metadata(&meta));
            }
        }
        let stat_cache = tarkik_storage::StatCache {
            scan_start_unix_ns: cold_scan_start_unix_ns,
            entries: stat_entries,
        };
        let _ = stat_cache.save_locked(&tarkik_dir, &lock);
        let quota_cfg = if let Some(mb) = storage_quota_mb {
            tarkik_storage::StorageQuotaConfig {
                total_quota_bytes: mb.max(1).saturating_mul(1024 * 1024),
                ..tarkik_storage::StorageQuotaConfig::default()
            }
        } else {
            tarkik_storage::StorageQuotaConfig::default()
        };
        let active_gen = tarkik_storage::CurrentManifest::load(&tarkik_dir)
            .ok()
            .flatten()
            .and_then(|m| m.blob_gens.last().copied());
        let _ = tarkik_storage::StorageQuotaManager::enforce_tarkik_dir_blob_pack_quota(
            &tarkik_dir,
            active_gen,
            &quota_cfg,
        );
        drop(lock);
        if let Some(ref path) = db_path {
            let _ = StorageEngine::open(path).context("failed to initialize metadata db")?;
        }

        let slab_bytes = tarkik_dir
            .join(format!("graph.{rev_id}.slab"))
            .metadata()
            .map(|m| m.len() as usize)
            .unwrap_or(0);
        pipeline.symbol_table().evict_cold_metadata();
        reclaim_mimalloc_pages();
        (
            node_count,
            edge_count,
            SnapshotMetadata {
                revision_id: rev_id,
                uncompressed_size: slab_bytes,
                compressed_size: slab_bytes,
                node_count,
                edge_count,
                created_at: 0,
            },
        )
    } else {
        let mut storage = if let Some(ref path) = db_path {
            StorageEngine::open(path).context("failed to open persistent database")?
        } else {
            StorageEngine::open_in_memory().context("failed to initialize in-memory storage")?
        };

        if let Some(quota_mb) = storage_quota_mb {
            let quota_cfg = tarkik_storage::StorageQuotaConfig {
                total_quota_bytes: quota_mb.max(1).saturating_mul(1024 * 1024),
                ..tarkik_storage::StorageQuotaConfig::default()
            };
            storage.set_quota_config(quota_cfg);
        }

        // Upsert discovered files in a single transaction
        storage
            .upsert_files_batch(summary.files.iter().map(|f| {
                (
                    f.semantic.file_id,
                    f.relative_path.as_str(),
                    f.revision.as_str(),
                    f.size_bytes as usize,
                    f.line_count,
                    f.language.as_str(),
                )
            }))
            .context("failed to batch upsert files")?;

        let active_paths: Vec<&str> = summary
            .files
            .iter()
            .map(|f| f.relative_path.as_str())
            .collect();
        let _ = storage.prune_stale_files(&active_paths);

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
        let _ = storage.enforce_quota();

        if db_path.is_some() {
            let cache_dir = target_dir.join(".tarkik").join("cache");
            let _ = tarkik_storage::DerivedSnapshotCache::cleanup_stale_temps(&cache_dir);
            let csr = graph.build_soa_csr();
            let _ = tarkik_storage::DerivedSnapshotCache::write_soa_slab_atomic(
                &cache_dir,
                snapshot_meta.created_at,
                tarkik_storage::DERIVED_SCHEMA_HASH,
                &csr,
            );
            let _ = tarkik_storage::DerivedSnapshotCache::prune_old_revisions(
                &cache_dir,
                3,
                Some(snapshot_meta.created_at),
            );

            let cold_dir = target_dir.join(".tarkik").join("cold");
            let _ = pipeline.freeze_and_evict_cold(&cold_dir, snapshot_meta.created_at);
        } else {
            pipeline.symbol_table().evict_cold_metadata();
        }
        reclaim_mimalloc_pages();
        (synced_symbols, synced_edges, snapshot_meta)
    };

    let storage_duration = storage_start.elapsed();

    if json {
        let payload = build_profile_json_payload(
            &target_dir,
            persist_flag,
            false,
            summary.files.len(),
            synced_symbols,
            synced_edges,
            cycles.len(),
        );
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        print_pipeline_summary(&PipelineStats {
            summary: &summary,
            graph: &graph,
            cycles_count: cycles.len(),
            snapshot_meta: &snapshot_meta,
            synced_symbols,
            synced_edges,
            graph_duration,
            storage_duration,
        });

        if let Some(target) = impact_target {
            run_impact_reporting(&graph, &pipeline, &summary.files, &cycles, &target);
        }
    }

    Ok(())
}

/// Fast incremental Slab+FST path using Stage-1 `StatFingerprint` (2s racy-git check
/// against `prev_scan_start_time`), Stage-2 `BlobPackReader` / `append_relocatable_blobs`,
/// `delta.<rev>.log`, and atomic `(pack, idx)` quota GC.
fn try_incremental_slab_persist(
    target_dir: &Path,
    registry: &Arc<LanguageRegistry>,
    storage_quota_mb: Option<u64>,
    json: bool,
) -> Result<bool> {
    use std::io::Read;

    let tarkik_dir = target_dir.join(".tarkik");
    let Some(mut manifest) = tarkik_storage::CurrentManifest::load(&tarkik_dir)? else {
        return Ok(false);
    };
    if !tarkik_dir.join("stats.json").exists() {
        return Ok(false);
    }

    let prev_stats = tarkik_storage::StatCache::load(&tarkik_dir);
    let prev_scan_start_ns = if manifest.scan_start_unix_ns != 0 {
        manifest.scan_start_unix_ns
    } else {
        prev_stats.scan_start_unix_ns
    };
    let now_ns = tarkik_storage::current_unix_ns();

    let entries = tarkik_filesystem::RepositoryScanner::new()
        .scan_metadata_only(target_dir)
        .context("failed metadata-only incremental discovery")?;

    let blob_reader = tarkik_storage::BlobPackReader::open_from_current(&tarkik_dir)
        .context("failed to open blob pack reader")?;
    let pool = tarkik_parser::ParserPool::new(Arc::clone(registry));

    const MAX_READ_BYTES: u64 = 20 * 1024 * 1024;
    let mut next_entries: HashMap<String, tarkik_storage::StatFingerprint> =
        HashMap::with_capacity(entries.len());
    let mut dirty_files: Vec<String> = Vec::new();
    let mut new_blobs: Vec<([u8; 32], tarkik_storage::RelocatableFileSummary)> = Vec::new();
    let mut blob_cache_hits = 0usize;
    let mut files_parsed = 0usize;
    let mut blake3_rehashes = 0usize;
    let mut buf = Vec::<u8>::with_capacity(64 * 1024);

    for entry in &entries {
        let Some(adapter) = registry.get_for_path(&entry.absolute_path) else {
            continue;
        };
        let rel_posix = tarkik_storage::normalize_rel_path_posix(&entry.relative_path);
        let new_stat = tarkik_storage::StatFingerprint::from_metadata(&entry.metadata);

        if let Some(prev_stat) = prev_stats.entries.get(&rel_posix) {
            if new_stat.is_clean_hit_at(prev_stat, prev_scan_start_ns, now_ns) {
                next_entries.insert(rel_posix, new_stat);
                continue;
            }
        }

        let Ok(file) = fs::File::open(&entry.absolute_path) else {
            continue;
        };
        let Ok(meta) = file.metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_READ_BYTES {
            continue;
        }
        buf.clear();
        buf.reserve(meta.len() as usize + 1);
        let Ok(n) = file.take(MAX_READ_BYTES + 1).read_to_end(&mut buf) else {
            continue;
        };
        if n > MAX_READ_BYTES as usize {
            buf.clear();
            buf.shrink_to(256 * 1024);
            continue;
        }
        if std::str::from_utf8(&buf).is_err() {
            buf.clear();
            continue;
        }

        let lang = adapter.language();
        let ts_lang = adapter.tree_sitter_language();
        let grammar_ver = (ts_lang.version() as u32) ^ ((ts_lang.node_kind_count() as u32) << 8);
        let cache_key = tarkik_storage::compute_blob_cache_key(
            &buf,
            lang as u32,
            tarkik_storage::EXTRACTOR_SCHEMA_VERSION,
            grammar_ver,
        );

        if blob_reader.get(&cache_key)?.is_some() {
            blob_cache_hits += 1;
            blake3_rehashes += 1;
            next_entries.insert(rel_posix.clone(), new_stat);
            dirty_files.push(rel_posix);
        } else {
            let source_cow = String::from_utf8_lossy(&buf);
            if let Ok(parsed) = pool.parse_source(lang, &source_cow) {
                blake3_rehashes += 1;
                files_parsed += 1;
                next_entries.insert(rel_posix.clone(), new_stat);
                dirty_files.push(rel_posix);
                let mut local_strings = Vec::with_capacity(parsed.declarations.len());
                let mut symbols = Vec::with_capacity(parsed.declarations.len());
                for (idx, decl) in parsed.declarations.iter().enumerate() {
                    local_strings.push(decl.name.clone());
                    symbols.push(tarkik_storage::RelocatableSymbol {
                        name_idx: idx as u32,
                        kind: symbol_kind_to_u8(decl.kind) as u8,
                        visibility: visibility_to_u8(decl.visibility) as u8,
                        start_line: decl.span.start.line,
                        end_line: decl.span.end.line,
                    });
                }
                new_blobs.push((
                    cache_key,
                    tarkik_storage::RelocatableFileSummary {
                        local_strings,
                        symbols,
                        local_edges: Vec::new(),
                    },
                ));
            }
        }

        buf.clear();
        if buf.capacity() > 512 * 1024 {
            buf.shrink_to(256 * 1024);
        }
    }

    if files_parsed > 512 && files_parsed * 2 > next_entries.len() {
        return Ok(false);
    }

    let mut removed_files = Vec::new();
    for old_path in prev_stats.entries.keys() {
        if !next_entries.contains_key(old_path) {
            removed_files.push(old_path.clone());
        }
    }

    // Release reader handles before acquiring lock / rotating pack files on Windows.
    drop(blob_reader);

    let lock = tarkik_storage::SlabWriteLock::acquire(&tarkik_dir)
        .context("failed to acquire .tarkik/write.lock")?;
    let quota_cfg = if let Some(mb) = storage_quota_mb {
        tarkik_storage::StorageQuotaConfig {
            total_quota_bytes: mb.max(1).saturating_mul(1024 * 1024),
            ..tarkik_storage::StorageQuotaConfig::default()
        }
    } else {
        tarkik_storage::StorageQuotaConfig::default()
    };

    if !new_blobs.is_empty() {
        let max_pack_bytes = tarkik_storage::blob_pack::MAX_BLOB_PACK_BYTES
            .min((quota_cfg.total_quota_bytes / 2).max(1024 * 1024));
        let gens = tarkik_storage::append_relocatable_blobs(
            &tarkik_dir,
            &new_blobs,
            max_pack_bytes,
            &lock,
        )
        .context("failed to append relocatable blobs")?;
        manifest.blob_gens = gens;
    }

    if !dirty_files.is_empty() || !removed_files.is_empty() {
        let mut frame_dirty = dirty_files.clone();
        frame_dirty.extend(removed_files);
        let frame = tarkik_storage::SlabDeltaFrame {
            dirty_files: frame_dirty,
            deleted_symbol_ids: Vec::new(),
            updated_outgoing: Vec::new(),
        };
        tarkik_storage::append_delta_frame(&tarkik_dir, &manifest.rev, &frame, &lock)
            .context("failed to append delta frame")?;
        let _ = fs::remove_file(tarkik_dir.join(format!("symbols.{}.jsonl", manifest.rev)));
    }

    manifest.scan_start_unix_ns = now_ns;
    manifest.publish_locked(&tarkik_dir, &lock)?;
    let next_cache = tarkik_storage::StatCache {
        scan_start_unix_ns: now_ns,
        entries: next_entries.clone(),
    };
    next_cache.save_locked(&tarkik_dir, &lock)?;
    let _ = tarkik_storage::StorageQuotaManager::enforce_tarkik_dir_blob_pack_quota(
        &tarkik_dir,
        manifest.blob_gens.last().copied(),
        &quota_cfg,
    );
    drop(lock);

    if json {
        let payload = build_profile_json_payload_with_stats(
            target_dir,
            true,
            true,
            ProfileScanStats {
                files: next_entries.len(),
                symbols: 0,
                edges: 0,
                cycles: 0,
                blob_cache_hits,
                files_parsed,
                blake3_rehashes,
            },
        );
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!(
            "Incremental Slab+FST: files={}, dirty={}, blob_hits={}, parsed={}, blake3={}",
            next_entries.len(),
            dirty_files.len(),
            blob_cache_hits,
            files_parsed,
            blake3_rehashes,
        );
    }
    Ok(true)
}

/// Fast incremental `--persist` delta path: hashes files in parallel, skips re-parsing all
/// unchanged files when `<= 25%` (and `<= 256` files) changed, and applies an atomic SQLite delta.
/// Returns `Ok(true)` if handled incrementally, or `Ok(false)` to fall back to the full pipeline.
fn try_incremental_persist(
    target_dir: &Path,
    db_path: &Path,
    storage_quota_mb: Option<u64>,
    pipeline: &SemanticPipeline,
    json: bool,
) -> Result<bool> {
    let total_start = Instant::now();
    let mut storage =
        StorageEngine::open(db_path).context("failed to open existing persistent database")?;
    if let Some(quota_mb) = storage_quota_mb {
        let quota_cfg = tarkik_storage::StorageQuotaConfig {
            total_quota_bytes: quota_mb.max(1).saturating_mul(1024 * 1024),
            ..tarkik_storage::StorageQuotaConfig::default()
        };
        storage.set_quota_config(quota_cfg);
    }

    let persisted_files = storage.list_persisted_files()?;
    if persisted_files.is_empty() || storage.symbol_count()? == 0 {
        return Ok(false);
    }

    let mut existing_hashes: HashMap<String, String> =
        HashMap::with_capacity(persisted_files.len());
    let mut existing_by_path: HashMap<&str, &PersistedFileMeta> =
        HashMap::with_capacity(persisted_files.len());
    for f in &persisted_files {
        existing_hashes.insert(f.path.clone(), f.content_hash.clone());
        existing_by_path.insert(f.path.as_str(), f);
    }

    let discovery = pipeline
        .discover_incremental_changes(target_dir, &existing_hashes)
        .context("failed incremental discovery")?;

    let active_set: HashSet<&str> = discovery
        .active_supported_paths
        .iter()
        .map(String::as_str)
        .collect();
    let mut removed_paths = Vec::new();
    let mut removed_file_ids = HashSet::new();
    for f in &persisted_files {
        if !active_set.contains(f.path.as_str()) {
            removed_paths.push(f.path.clone());
            removed_file_ids.insert(f.file_id);
        }
    }

    let dirty_count = discovery.dirty_files.len();
    if dirty_count > 256 || (dirty_count * 4 > persisted_files.len() && persisted_files.len() >= 10)
    {
        return Ok(false);
    }

    let storage_start = Instant::now();
    let mut parse_duration = Duration::ZERO;
    let mut resolution_duration = Duration::ZERO;
    let mut synced_symbols = 0usize;
    let mut synced_edges = 0usize;

    if dirty_count == 0 && removed_paths.is_empty() {
        let _ = storage.enforce_quota();
    } else if dirty_count == 0 {
        storage
            .apply_incremental_delta(IncrementalDbDelta {
                deleted_file_paths: removed_paths,
                ..Default::default()
            })
            .context("failed to prune removed files")?;
        let _ = storage.enforce_quota();
    } else {
        let (max_fid, max_sid) = storage.max_persisted_ids()?;
        pipeline.ensure_file_id_at_least(max_fid.saturating_add(1));
        pipeline
            .symbol_table()
            .ensure_counter_at_least(max_sid.saturating_add(1));

        let mut dirty_inputs_meta: Vec<(FileId, DirtySourceFile)> = Vec::with_capacity(dirty_count);
        let mut dirty_file_ids: HashSet<u32> = HashSet::with_capacity(dirty_count);
        for src in discovery.dirty_files {
            let fid = existing_by_path
                .get(src.relative_path.as_str())
                .map(|m| FileId::new(m.file_id))
                .unwrap_or_else(|| pipeline.allocate_file_id());
            dirty_file_ids.insert(fid.as_u32());
            dirty_inputs_meta.push((fid, src));
        }

        let persisted_syms = storage.load_persisted_symbol_refs()?;
        let interner = pipeline.interner();
        let sym_table = pipeline.symbol_table();
        let mut existing_by_dirty_fid: HashMap<u32, Vec<SymbolRecord>> =
            HashMap::with_capacity(dirty_count);

        for ps in persisted_syms {
            if removed_file_ids.contains(&ps.file_id) {
                continue;
            }
            let rec = SymbolRecord {
                id: SymbolId::new(ps.symbol_id),
                name: interner.intern(&ps.name),
                qualified_name: interner.intern(&ps.qualified_name),
                kind: symbol_kind_from_u8(ps.kind),
                visibility: visibility_from_u8(ps.visibility),
                file_id: FileId::new(ps.file_id),
                scope_id: ScopeId::new(0),
                span: Span::new(
                    Position::new(ps.start_line, ps.start_col, ps.start_byte),
                    Position::new(ps.end_line, ps.end_col, ps.end_byte),
                ),
                confidence: confidence_from_u8(ps.confidence),
                is_async: ps.is_async,
                signature: None,
                docstring: None,
            };
            if dirty_file_ids.contains(&ps.file_id) {
                existing_by_dirty_fid
                    .entry(ps.file_id)
                    .or_default()
                    .push(rec);
            } else {
                sym_table.insert(rec);
            }
        }

        let dirty_inputs: Vec<(FileId, DirtySourceFile, Vec<SymbolRecord>)> = dirty_inputs_meta
            .into_iter()
            .map(|(fid, src)| {
                let existing = existing_by_dirty_fid
                    .remove(&fid.as_u32())
                    .unwrap_or_default();
                (fid, src, existing)
            })
            .collect();

        let proc_res = pipeline.process_dirty_files(dirty_inputs);
        parse_duration = proc_res.parse_duration;
        resolution_duration = proc_res.resolution_duration;

        let mut delta = IncrementalDbDelta {
            deleted_symbol_ids: proc_res
                .deleted_symbol_ids
                .into_iter()
                .map(|id| id.as_u64())
                .collect(),
            deleted_file_paths: removed_paths,
            revision_id: Some("HEAD".to_string()),
            ..Default::default()
        };

        for report in &proc_res.reports {
            delta.upserted_files.push((
                report.semantic.file_id.as_u32(),
                report.relative_path.clone(),
                report.revision.as_str().to_string(),
                report.size_bytes as usize,
                report.line_count,
                report.language.as_str().to_string(),
            ));

            for sym_span in &report.semantic.symbols {
                if let Some(rec) = sym_table.get(sym_span.id) {
                    let name = interner
                        .resolve_cow(rec.name)
                        .unwrap_or_default()
                        .into_owned();
                    let qualified_name = interner
                        .resolve_cow(rec.qualified_name)
                        .unwrap_or_default()
                        .into_owned();
                    delta.upserted_symbols.push(DeltaSymbolRow {
                        id: rec.id.as_u64() as i64,
                        name,
                        qualified_name,
                        kind: symbol_kind_to_u8(rec.kind) as i32,
                        visibility: visibility_to_u8(rec.visibility) as i32,
                        file_id: rec.file_id.as_u32(),
                        start_line: rec.span.start.line,
                        start_col: rec.span.start.column,
                        start_byte: rec.span.start.byte_offset,
                        end_line: rec.span.end.line,
                        end_col: rec.span.end.column,
                        end_byte: rec.span.end.byte_offset,
                        confidence: confidence_to_u8(rec.confidence) as i32,
                        is_async: rec.is_async as i32,
                        signature: rec.signature,
                        docstring: rec.docstring,
                    });
                }
            }

            let file_edges = GraphBuilder::extract_edges_slice(
                &report.revision,
                &report.semantic.symbols,
                &report.semantic.references,
            );
            for (src, tgt, edge) in file_edges {
                let (cs_start, cs_end) = edge
                    .call_site_span
                    .map(|s| {
                        (
                            Some(s.start.byte_offset as i64),
                            Some(s.end.byte_offset as i64),
                        )
                    })
                    .unwrap_or((None, None));
                delta.upserted_edges.push(DeltaEdgeRow {
                    source_id: src.as_u64() as i64,
                    target_id: tgt.as_u64() as i64,
                    relationship: edge.relationship as u8 as i32,
                    confidence: confidence_to_u8(edge.confidence) as i32,
                    call_site_start_byte: cs_start,
                    call_site_end_byte: cs_end,
                });
            }
        }

        synced_symbols = delta.upserted_symbols.len();
        synced_edges = delta.upserted_edges.len();
        storage
            .apply_incremental_delta(delta)
            .context("failed to apply incremental storage delta")?;
        let _ = storage.enforce_quota();
    }

    let cache_dir = target_dir.join(".tarkik").join("cache");
    let _ = tarkik_storage::DerivedSnapshotCache::cleanup_stale_temps(&cache_dir);
    let storage_duration = storage_start.elapsed();

    let total_files = storage.file_count().unwrap_or(0);
    let total_symbols = storage.symbol_count().unwrap_or(0);
    let total_edges = storage.edge_count().unwrap_or(0);

    if json {
        let payload = build_profile_json_payload(
            target_dir,
            true,
            true,
            total_files,
            total_symbols,
            total_edges,
            0,
        );
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(true);
    }

    println!(
        "Phase 1 (Filesystem):  {} files discovered in {:.2?} (incremental: {} unchanged, {} dirty)",
        discovery.total_scanned_files,
        discovery.scan_duration,
        discovery.unchanged_files,
        dirty_count
    );
    println!(
        "Phase 2 (AST Parser):  {} dirty files parsed in {:.2?}",
        dirty_count, parse_duration
    );
    println!(
        "Phase 3 (Semantics):   delta references resolved in {:.2?}",
        resolution_duration
    );
    println!("Phase 4 (Graph Engine):delta edges updated cleanly");
    println!(
        "Phase 5 (Storage/WAL): incremental delta persisted in {:.2?} ({} sym, {} edge synced)",
        storage_duration, synced_symbols, synced_edges
    );
    println!("------------------------------------------------------------");
    println!(
        "Relational Entities:   {} files, {} symbols, {} edges (total elapsed {:.2?})",
        total_files,
        total_symbols,
        total_edges,
        total_start.elapsed()
    );
    println!("============================================================");

    Ok(true)
}

struct PipelineStats<'a> {
    summary: &'a SemanticIngestionSummary,
    graph: &'a TarkikGraph,
    cycles_count: usize,
    snapshot_meta: &'a SnapshotMetadata,
    synced_symbols: usize,
    synced_edges: usize,
    graph_duration: Duration,
    storage_duration: Duration,
}

fn print_pipeline_summary(stats: &PipelineStats<'_>) {
    let summary = stats.summary;
    let graph = stats.graph;
    let snapshot_meta = stats.snapshot_meta;
    let cycles_count = stats.cycles_count;
    let synced_symbols = stats.synced_symbols;
    let synced_edges = stats.synced_edges;
    let graph_duration = stats.graph_duration;
    let storage_duration = stats.storage_duration;
    if summary.scan_duration == summary.parse_duration {
        println!(
            "Phase 1+2 (Scan+Parse):{} files discovered, {} parsed in {:.2?}",
            summary.total_scanned_files, summary.source_files_analyzed, summary.parse_duration
        );
    } else {
        println!(
            "Phase 1 (Filesystem):  {} files discovered in {:.2?}",
            summary.total_scanned_files, summary.scan_duration
        );
        println!(
            "Phase 2 (AST Parser):  {} source files parsed in {:.2?}",
            summary.source_files_analyzed, summary.parse_duration
        );
    }
    println!(
        "Phase 3 (Semantics):   references resolved in {:.2?}",
        summary.resolution_duration
    );
    println!(
        "Phase 4 (Graph Engine):call graph built in {:.2?}",
        graph_duration
    );
    println!(
        "Phase 5 (Storage/WAL): persisted in {:.2?}",
        storage_duration
    );
    println!("------------------------------------------------------------");
    println!(
        "Total lines analyzed:  {} ({:.2} MB)",
        summary.total_source_lines,
        summary.total_source_bytes as f64 / 1_048_576.0
    );
    println!(
        "Symbols indexed:       {} authoritative symbols",
        summary.total_symbols_indexed
    );
    println!(
        "Lexical scopes:        {} scopes across {} trees",
        summary.total_scopes_created, summary.source_files_analyzed
    );
    println!(
        "Syntactic references:  {} total extracted",
        summary.total_references
    );
    println!(
        " - Confirmed:          {} (unambiguous lexical/import match)",
        summary.confirmed_references
    );
    println!(
        " - Inferred:           {} (single project candidate)",
        summary.inferred_references
    );
    println!(
        " - Unresolved:         {} (external/unknown, Principle 5)",
        summary.unresolved_references
    );
    if summary.external_references > 0 {
        let internal_app = summary.internal_applicable_references();
        let internal_unres = summary.internal_unresolved_references();
        println!(
            "   - External pkgs:    {} (bare-package imports; internal unresolved: {})",
            summary.external_references, internal_unres
        );
        println!(
            "   - Internal applic.: {} (reconciled: {} + {} = {})",
            internal_app, internal_app, summary.external_references, summary.total_references
        );
        println!(
            "   - Internal R_strict/R_inclusive: {:.2}% / {:.2}%",
            summary.internal_strict_resolution_rate() * 100.0,
            summary.internal_resolution_rate() * 100.0
        );
    }
    println!(
        "Resolution rate:       {:.2}%",
        summary.resolution_rate() * 100.0
    );
    println!("Syntax errors:         {}", summary.total_syntax_errors);
    if summary.total_syntax_errors > 0 {
        let mut files_with_errors: Vec<(&str, usize)> = summary
            .files
            .iter()
            .filter(|f| f.syntax_errors_count > 0)
            .map(|f| (f.relative_path.as_str(), f.syntax_errors_count))
            .collect();
        files_with_errors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let shown = files_with_errors.len().min(5);
        for (path, count) in files_with_errors.iter().take(shown) {
            println!(" - {path}: {count} error(s)");
        }
        if files_with_errors.len() > shown {
            println!(
                " - ... and {} more file(s) with syntax errors",
                files_with_errors.len() - shown
            );
        }
    }
    println!("------------------------------------------------------------");
    println!("Graph Nodes:           {}", graph.node_count());
    println!(
        "Graph Directed Edges:  {} total connections",
        graph.edge_count()
    );
    println!(" - Confirmed Edges:    {}", graph.confirmed_edge_count());
    println!(" - Inferred Edges:     {}", graph.inferred_edge_count());
    println!(
        "Recursive Cycles:      {} strongly connected components",
        cycles_count
    );
    println!("------------------------------------------------------------");
    println!(
        "Storage Checkpoint:    {} nodes, {} edges",
        snapshot_meta.node_count, snapshot_meta.edge_count
    );
    if snapshot_meta.compressed_size == snapshot_meta.uncompressed_size
        && snapshot_meta.compressed_size > 0
    {
        println!(
            " - On-Disk Graph Slab: {:.2} KB (uncompressed mmap)",
            snapshot_meta.compressed_size as f64 / 1024.0
        );
    } else {
        println!(
            " - Uncompressed Graph: {:.2} KB",
            snapshot_meta.uncompressed_size as f64 / 1024.0
        );
        println!(
            " - Zstd Compressed L7: {:.2} KB ({:.1}% compression ratio)",
            snapshot_meta.compressed_size as f64 / 1024.0,
            snapshot_meta.compression_ratio() * 100.0
        );
    }
    println!(
        " - Relational Entities:{} files, {} symbols, {} edges",
        summary.files.len(),
        synced_symbols,
        synced_edges
    );
    println!(
        "Pipeline throughput:   {:.2} lines/sec ({:.2} files/sec)",
        summary.lines_per_second(),
        summary.files_per_second()
    );
    println!(
        "Total elapsed time:    {:.2?}",
        summary.total_duration + graph_duration + storage_duration
    );
    println!("============================================================");
}

fn run_impact_reporting(
    graph: &TarkikGraph,
    pipeline: &SemanticPipeline,
    files: &[ProcessedFileReport],
    cycles: &[Vec<SymbolId>],
    target: &str,
) {
    println!("\n============================================================");
    println!(" CHANGE IMPACT ANALYSIS & BLAST RADIUS");
    println!(" Target Query:         {}", target);
    println!("============================================================");

    let analyzer = ImpactAnalyzer::new(
        graph,
        pipeline.symbol_table(),
        pipeline.interner(),
        files,
        cycles,
    );

    if target.contains('/')
        || target.contains('\\')
        || target.ends_with(".rs")
        || target.ends_with(".py")
    {
        match analyzer.analyze_file(target, 5) {
            Ok(file_report) => {
                println!("File Analyzed:         {}", file_report.file_path);
                println!("Symbols Analyzed:      {}", file_report.symbols_analyzed);
                println!("Blast Severity:        {}", file_report.severity);
                println!(
                    "Risk Score:            {:.1} / 100.0",
                    file_report.risk_score
                );
                println!("Impacted Callers:      {}", file_report.all_callers.len());
                println!(
                    "Downstream Files:      {}",
                    file_report.downstream_files.len()
                );
                for df in &file_report.downstream_files {
                    println!(
                        " - {} ({} symbol(s) affected)",
                        df.file_path, df.impacted_symbols_count
                    );
                }
                println!(
                    "Affected Tests:        {}",
                    file_report.affected_tests.len()
                );
                for t in &file_report.affected_tests {
                    println!(
                        " * [{}] {} (hop: {})",
                        t.framework, t.test_name, t.hop_distance
                    );
                }
                if let Some(cmd) = file_report.recommended_test_command {
                    println!("------------------------------------------------------------");
                    println!("RECOMMENDED TEST COMMAND:\n  > {}", cmd);
                }
            }
            Err(e) => eprintln!("Impact analysis failed: {e}"),
        }
    } else {
        match analyzer.analyze_symbol_by_name(target, 5) {
            Ok(report) => {
                println!(
                    "Target Symbol:         {} ({})",
                    report.target_name, report.target_kind
                );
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
                    println!(
                        " * [{}] {} (command: {})",
                        t.framework, t.test_name, t.run_command
                    );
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

fn resolve_target_dir(target_dir_opt: Option<PathBuf>) -> Result<PathBuf> {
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
    Ok(target_dir)
}

#[cfg(any(test, feature = "bundled-explorer"))]
fn validate_loopback_url(url: &str) -> Result<()> {
    if !url.starts_with("http://127.0.0.1:") {
        bail!("Refusing to open non-loopback URL '{url}'");
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("Refusing to open malformed URL");
    }
    Ok(())
}

#[cfg(feature = "bundled-explorer")]
fn open_in_browser(url: &str) -> Result<()> {
    validate_loopback_url(url)?;

    #[cfg(target_os = "windows")]
    {
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .context("failed to launch browser via rundll32.exe")?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(url)
            .spawn()
            .context("failed to launch browser via open")?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(url)
            .spawn()
            .context("failed to launch browser via xdg-open")?;
    }
    Ok(())
}

#[cfg(feature = "bundled-explorer")]
fn write_export_file(export_path: &Path, content: &str, label: &str) -> Result<()> {
    if let Some(parent) = export_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).with_context(|| {
                format!(
                    "failed to create export parent directory {}",
                    parent.display()
                )
            })?;
        }
    }
    fs::write(export_path, content.as_bytes())
        .with_context(|| format!("failed to write {label} to {}", export_path.display()))
}

#[cfg(feature = "bundled-explorer")]
#[allow(clippy::too_many_arguments)]
fn run_ui(
    target_dir_opt: Option<PathBuf>,
    root_file: Option<String>,
    port: u16,
    depth: usize,
    no_open: bool,
    export_html: Option<PathBuf>,
    export_md: Option<PathBuf>,
    full_project: bool,
) -> Result<()> {
    tracing_subscriber::fmt::init();

    let hw = tarkik_core::HardwareProfile::global();
    let _adaptive = tarkik_core::AdaptiveConfig::from_tier(hw.resource_tier);
    let _profiler = tarkik_core::SystemProfiler::new(default_profile_log_path(), hw.clone());

    let target_dir = resolve_target_dir(target_dir_opt)?;
    let started = Instant::now();
    let telemetry =
        tarkik_core::TelemetryRecorder::new(target_dir.join(".tarkik/telemetry.bin"), 256)
            .ok()
            .map(Arc::new);
    let engine = ExplorerEngine::open_with_telemetry(&target_dir, root_file.as_deref(), telemetry)
        .with_context(|| {
            format!(
                "failed to initialize Tarkik Explorer for {}",
                target_dir.display()
            )
        })?;
    let overview = engine.get_overview();
    let active_root = overview.active_root_file.as_deref().unwrap_or("(auto)");

    if export_html.is_some() || export_md.is_some() {
        let scope = if full_project { "project" } else { "file" };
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

        if let Some(export_path) = export_html {
            let html = engine
                .export_standalone_html_with_scope(root_file.as_deref(), depth, scope)
                .context("failed to export standalone HTML workflow snapshot")?;
            write_export_file(&export_path, &html, "HTML snapshot")?;
            println!(
                " Exported HTML: {} ({:.1} KB in {:.2?})",
                export_path.display(),
                html.len() as f64 / 1024.0,
                started.elapsed()
            );
        }

        if let Some(md_path) = export_md {
            let md = engine
                .export_markdown_docs(root_file.as_deref(), depth, full_project)
                .context("failed to export Markdown technical documentation")?;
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

    let server = ExplorerServer::start(Arc::clone(&engine), port)
        .context("failed to start Tarkik Explorer loopback HTTP server")?;
    let url = server.url();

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
    println!(
        " Root Matches:  {} detected entrypoints",
        overview.root_candidates.len()
    );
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

    if !no_open {
        if let Err(err) = open_in_browser(&url) {
            eprintln!("Warning: could not auto-open browser ({err}). Open {url} manually.");
        }
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build Tokio signal runtime")?;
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

    // Flush and checkpoint SQLite WAL if database file exists
    let db_path = target_dir.join(".tarkik").join("tarkik.db");
    if db_path.exists() {
        if let Ok(conn) = rusqlite::Connection::open(&db_path) {
            let _ = conn.busy_timeout(Duration::from_millis(2000));
            if let Err(e) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
                eprintln!("Warning: WAL checkpoint failed: {e}");
            }
        }
    }

    Ok(())
}

fn format_telemetry_dump(
    frames: &[tarkik_core::TelemetryFrame],
    top_slow: bool,
    top_mem: bool,
    limit: usize,
) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "Telemetry frames: {}", frames.len());
    if frames.is_empty() {
        return out;
    }

    let mut sorted = frames.to_vec();
    if top_slow {
        sorted.sort_by_key(|f| std::cmp::Reverse(f.duration_ns));
        let _ = writeln!(out, "Mode: --top-slow (sorted by duration_ns desc)");
    } else if top_mem {
        sorted.sort_by_key(|f| std::cmp::Reverse((f.rss_bytes, f.commit_bytes)));
        let _ = writeln!(out, "Mode: --top-mem (sorted by rss_bytes desc)");
    } else {
        let _ = writeln!(out, "Mode: chronological");
    }

    for (idx, f) in sorted.iter().take(limit).enumerate() {
        let _ = writeln!(
            out,
            "[{idx:>2}] entity={} phase={} dur_ns={} rss_bytes={} commit_bytes={} faults={} cpu_ms={} flags={:#x}",
            f.entity_id,
            f.phase_id,
            f.duration_ns,
            f.rss_bytes,
            f.commit_bytes,
            f.page_faults,
            f.cpu_ms,
            f.flags
        );
    }
    out
}

fn run_telemetry_dump(file_path: Option<PathBuf>, top_slow: bool, top_mem: bool) -> Result<()> {
    let path = file_path.unwrap_or_else(|| PathBuf::from(".tarkik/telemetry.bin"));
    let frames = tarkik_core::read_telemetry_frames(&path)
        .with_context(|| format!("Failed to read telemetry file '{}'", path.display()))?;
    print!("{}", format_telemetry_dump(&frames, top_slow, top_mem, 20));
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
        assert_eq!(
            parse_args(to_args(&["tarkik", "--help"])).unwrap(),
            CliAction::Help
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "-h"])).unwrap(),
            CliAction::Help
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "--version"])).unwrap(),
            CliAction::Version
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "-V"])).unwrap(),
            CliAction::Version
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "ui", "--help"])).unwrap(),
            CliAction::Help
        );
    }

    #[test]
    fn test_cli_default_and_persist_any_position() {
        assert_eq!(
            parse_args(to_args(&["tarkik", "--persist", "D:\\repo"])).unwrap(),
            CliAction::Run {
                target_dir: Some(PathBuf::from("D:\\repo")),
                impact_target: None,
                persist: true,
                storage_quota_mb: None,
                no_fts: false,
                full_text: false,
                json: false,
            }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "--persist",
                "--storage-quota-mb=512",
                "--profile",
                "D:\\repo"
            ]))
            .unwrap(),
            CliAction::Run {
                target_dir: Some(PathBuf::from("D:\\repo")),
                impact_target: None,
                persist: true,
                storage_quota_mb: Some(512),
                no_fts: false,
                full_text: false,
                json: false,
            }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "--persist",
                "--profile",
                "--json",
                "D:\\repo"
            ]))
            .unwrap(),
            CliAction::Run {
                target_dir: Some(PathBuf::from("D:\\repo")),
                impact_target: None,
                persist: true,
                storage_quota_mb: None,
                no_fts: false,
                full_text: false,
                json: true,
            }
        );
    }

    #[test]
    fn test_profile_json_payload_contains_os_native_peak_rss_bytes() {
        let payload = build_profile_json_payload(Path::new("."), true, false, 10, 20, 30, 0);
        let peak_rss = payload
            .get("peak_rss_bytes")
            .and_then(|v| v.as_u64())
            .expect("peak_rss_bytes must be a u64 in --profile --json output");
        assert!(peak_rss > 0, "expected peak_rss_bytes > 0, got {peak_rss}");
        assert_eq!(payload.get("persist").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(payload.get("files").and_then(|v| v.as_u64()), Some(10));
    }

    #[test]
    fn test_cli_impact_and_errors() {
        assert_eq!(
            parse_args(to_args(&["tarkik", "impact", "save_snapshot", "."])).unwrap(),
            CliAction::Run {
                target_dir: Some(PathBuf::from(".")),
                impact_target: Some("save_snapshot".to_string()),
                persist: false,
                storage_quota_mb: None,
                no_fts: false,
                full_text: false,
                json: false,
            }
        );
        assert!(parse_args(to_args(&["tarkik", "impact"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "--bogus"])).is_err());
    }

    #[test]
    fn test_cli_ui_subcommand_flags_and_validation() {
        assert_eq!(
            parse_args(to_args(&["tarkik", "ui"])).unwrap(),
            CliAction::Ui {
                target_dir: None,
                root_file: None,
                port: 0,
                depth: 8,
                no_open: false,
                export_html: None,
                export_md: None,
                full_project: false,
            }
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "explorer"])).unwrap(),
            parse_args(to_args(&["tarkik", "ui"])).unwrap()
        );

        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "ui",
                "D:\\proj",
                "--root-file",
                "src/main.py",
                "--port=7432",
                "--depth",
                "12",
                "--no-open",
                "--project",
                "--export-html",
                "out/workflow.html",
                "--export-md=out/docs.md",
            ]))
            .unwrap(),
            CliAction::Ui {
                target_dir: Some(PathBuf::from("D:\\proj")),
                root_file: Some("src/main.py".to_string()),
                port: 7432,
                depth: 12,
                no_open: true,
                export_html: Some(PathBuf::from("out/workflow.html")),
                export_md: Some(PathBuf::from("out/docs.md")),
                full_project: true,
            }
        );

        assert_eq!(
            parse_args(to_args(&["tarkik", "ui", "--main-file=app/entry.py", ".",])).unwrap(),
            CliAction::Ui {
                target_dir: Some(PathBuf::from(".")),
                root_file: Some("app/entry.py".to_string()),
                port: 0,
                depth: 8,
                no_open: false,
                export_html: None,
                export_md: None,
                full_project: false,
            }
        );

        assert!(parse_args(to_args(&["tarkik", "ui", "--root-file"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "ui", "--export-md"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "ui", "--port", "not-a-number"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "ui", "--depth", "0"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "ui", "--unknown"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "ui", "a", "b"])).is_err());
    }

    #[test]
    fn test_cli_audit_subcommand() {
        assert_eq!(
            parse_args(to_args(&["tarkik", "audit"])).unwrap(),
            CliAction::Audit {
                target_dir: None,
                json: false,
                no_tests: false,
                min_severity: None,
                online: false,
            }
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "audit", "crates/tarkik-core"])).unwrap(),
            CliAction::Audit {
                target_dir: Some(PathBuf::from("crates/tarkik-core")),
                json: false,
                no_tests: false,
                min_severity: None,
                online: false,
            }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "audit",
                "--json",
                "--no-tests",
                "--online",
                "--min-severity=warning",
                "crates/tarkik-core"
            ]))
            .unwrap(),
            CliAction::Audit {
                target_dir: Some(PathBuf::from("crates/tarkik-core")),
                json: true,
                no_tests: true,
                min_severity: Some(DiagnosticSeverity::Warning),
                online: true,
            }
        );
        assert!(parse_args(to_args(&["tarkik", "audit", "--unknown-flag"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "audit", "a", "b"])).is_err());
    }

    #[test]
    fn test_validate_loopback_url_security() {
        assert!(validate_loopback_url("http://127.0.0.1:7432/").is_ok());
        assert!(validate_loopback_url("https://evil.example/").is_err());
        assert!(validate_loopback_url("http://127.0.0.1:7432/ & calc.exe").is_err());
    }

    #[test]
    fn test_cli_profile_report_args() {
        assert_eq!(
            parse_args(to_args(&["tarkik", "profile-report"])).unwrap(),
            CliAction::ProfileReport { log_path: None }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "profile-report",
                "--log",
                "custom-profile.jsonl"
            ]))
            .unwrap(),
            CliAction::ProfileReport {
                log_path: Some(PathBuf::from("custom-profile.jsonl")),
            }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "profile-report",
                "--log=custom-profile.jsonl"
            ]))
            .unwrap(),
            CliAction::ProfileReport {
                log_path: Some(PathBuf::from("custom-profile.jsonl")),
            }
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "profile-report", "--help"])).unwrap(),
            CliAction::Help
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "profile-report", "-V"])).unwrap(),
            CliAction::Version
        );
        assert!(parse_args(to_args(&["tarkik", "profile-report", "--log"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "profile-report", "--bogus"])).is_err());
    }

    #[test]
    fn test_parse_iso8601_epoch() {
        let t1 = parse_iso8601_epoch("2026-11-18T22:00:00Z").expect("valid timestamp");
        let t2 = parse_iso8601_epoch("2026-11-18T22:01:05Z").expect("valid timestamp");
        assert_eq!(t2 - t1, 65);
        assert!(parse_iso8601_epoch("invalid").is_none());
    }

    #[test]
    fn test_compute_percentile() {
        let vals: Vec<f64> = (0..100).map(|x| x as f64).collect();
        assert_eq!(compute_percentile(&vals, 50), 50.0);
        assert_eq!(compute_percentile(&vals, 95), 95.0);
        assert_eq!(compute_percentile(&vals, 99), 99.0);
        assert_eq!(compute_percentile(&[], 50), 0.0);
    }

    #[test]
    fn test_run_profile_report_synthetic() {
        let temp_dir = std::env::temp_dir();
        let test_log = temp_dir.join("test-tarkik-profile.jsonl");

        let lines = [
            r#"{"event":"start","ts":"2026-11-18T22:00:00Z","tier":"standard","cpu_cores":4,"total_ram_mb":7876}"#,
            r#"{"ts":"2026-11-18T22:00:05Z","cpu_pct":3.1,"rss_mb":56.4,"total_ram_mb":7876,"cpu_cores":4,"gpu":"integrated","tier":"standard","pid":1234}"#,
            r#"{"ts":"2026-11-18T22:00:10Z","cpu_pct":18.4,"rss_mb":98.2,"total_ram_mb":7876,"cpu_cores":4,"gpu":"integrated","tier":"standard","pid":1234}"#,
            r#"{"event":"stop","ts":"2026-11-18T22:00:15Z"}"#,
            r#"{"event":"start","ts":"2026-11-18T23:00:00Z","tier":"standard","cpu_cores":4,"total_ram_mb":7876}"#,
            r#"{"ts":"2026-11-18T23:00:05Z","cpu_pct":35.2,"rss_mb":120.1,"total_ram_mb":7876,"cpu_cores":4,"gpu":"integrated","tier":"standard","pid":1234}"#,
        ];

        std::fs::write(&test_log, lines.join("\n")).expect("failed to write test log");

        let result = run_profile_report(Some(test_log.clone()));
        assert!(result.is_ok());

        let _ = std::fs::remove_file(test_log);
    }

    #[test]
    fn test_reclaim_mimalloc_pages_across_rayon() {
        use rayon::prelude::*;

        // Allocate and drop transient buffers across Rayon worker threads
        (0..64).into_par_iter().for_each(|_| {
            let v: Vec<u8> = vec![42; 64 * 1024];
            std::hint::black_box(&v);
        });

        // Reclaim dirty pages across all Rayon threads and main thread
        reclaim_mimalloc_pages();

        let metrics = tarkik_core::profiler::sample_process_metrics();
        assert!(metrics.rss_bytes > 0);
    }

    #[test]
    fn test_cli_telemetry_dump_args_and_formatting() {
        assert_eq!(
            parse_args(to_args(&["tarkik", "telemetry", "dump"])).unwrap(),
            CliAction::TelemetryDump {
                file_path: None,
                top_slow: false,
                top_mem: false,
            }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "telemetry",
                "dump",
                "--top-slow",
                "--file",
                "out.bin"
            ]))
            .unwrap(),
            CliAction::TelemetryDump {
                file_path: Some(PathBuf::from("out.bin")),
                top_slow: true,
                top_mem: false,
            }
        );
        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "telemetry",
                "dump",
                "--top-mem",
                "--file=mem.bin"
            ]))
            .unwrap(),
            CliAction::TelemetryDump {
                file_path: Some(PathBuf::from("mem.bin")),
                top_slow: false,
                top_mem: true,
            }
        );
        assert!(parse_args(to_args(&["tarkik", "telemetry"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "telemetry", "bogus"])).is_err());

        // Write synthetic binary telemetry file and test --top-slow / --top-mem dump
        let temp_dir = std::env::temp_dir();
        let bin_path = temp_dir.join("test-tarkik-telemetry-dump.bin");
        {
            let rec = tarkik_core::TelemetryRecorder::new(&bin_path, 16).unwrap();
            rec.record(tarkik_core::TelemetryFrame {
                timestamp_ns: 1,
                duration_ns: 100,
                entity_id: 11,
                rss_bytes: 5_000_000,
                commit_bytes: 6_000_000,
                page_faults: 1,
                cpu_ms: 1,
                phase_id: 1,
                flags: 0,
                _pad: 0,
            });
            rec.record(tarkik_core::TelemetryFrame {
                timestamp_ns: 2,
                duration_ns: 9_000,
                entity_id: 22,
                rss_bytes: 1_000_000,
                commit_bytes: 2_000_000,
                page_faults: 2,
                cpu_ms: 2,
                phase_id: 2,
                flags: 0,
                _pad: 0,
            });
            rec.record(tarkik_core::TelemetryFrame {
                timestamp_ns: 3,
                duration_ns: 500,
                entity_id: 33,
                rss_bytes: 9_000_000,
                commit_bytes: 10_000_000,
                page_faults: 3,
                cpu_ms: 3,
                phase_id: 3,
                flags: 0,
                _pad: 0,
            });
        }

        let frames = tarkik_core::read_telemetry_frames(&bin_path).unwrap();
        assert_eq!(frames.len(), 3);

        let slow_out = format_telemetry_dump(&frames, true, false, 10);
        assert!(slow_out.contains("Mode: --top-slow"));
        let first_slow_line = slow_out.lines().nth(2).unwrap();
        assert!(first_slow_line.contains("entity=22") && first_slow_line.contains("dur_ns=9000"));

        let mem_out = format_telemetry_dump(&frames, false, true, 10);
        assert!(mem_out.contains("Mode: --top-mem"));
        let first_mem_line = mem_out.lines().nth(2).unwrap();
        assert!(
            first_mem_line.contains("entity=33") && first_mem_line.contains("rss_bytes=9000000")
        );

        assert!(run_telemetry_dump(Some(bin_path.clone()), true, false).is_ok());
        let _ = std::fs::remove_file(bin_path);
    }

    #[test]
    fn test_cli_new_subcommands_parse() {
        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "mcp",
                ".",
                "--persist",
                "--storage-quota-mb=128",
                "--allow-writes"
            ]))
            .unwrap(),
            CliAction::Mcp {
                target_dir: Some(PathBuf::from(".")),
                persist: true,
                storage_quota_mb: Some(128),
                allow_writes: true,
                emit_cursorrules: false,
                emit_claude_md: false,
                force: false,
                compact: false,
            }
        );

        let dir = tempfile::tempdir().unwrap();
        emit_agent_config_files(Some(dir.path().to_path_buf()), true, true, false, false)
            .expect("emit both files");
        assert!(dir.path().join(".cursorrules").exists());
        assert!(dir.path().join("CLAUDE.md").exists());
        // No-clobber without --force
        assert!(
            emit_agent_config_files(Some(dir.path().to_path_buf()), true, false, false, true)
                .is_err()
        );
        // Overwrite with --force succeeds atomically and switches to compact template
        emit_agent_config_files(Some(dir.path().to_path_buf()), true, false, true, true)
            .expect("overwrite with --force");
        let updated = std::fs::read_to_string(dir.path().join(".cursorrules")).unwrap();
        assert!(updated.contains("tarkik_explore"));
        assert!(!updated.contains("get_project_overview"));

        assert_eq!(
            parse_args(to_args(&["tarkik", "scip", "--yes", "--out", "index.scip"])).unwrap(),
            CliAction::PluginDispatch {
                plugin: "scip".to_string(),
                args: vec!["--out".to_string(), "index.scip".to_string()],
                yes: true,
            }
        );

        assert_eq!(
            parse_args(to_args(&["tarkik", "trace", "--depth=4"])).unwrap(),
            CliAction::PluginDispatch {
                plugin: "trace".to_string(),
                args: vec!["--depth=4".to_string()],
                yes: false,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "tarkik", "trace", "import", "--lcov", "cov.info", "--test", "t1", "--json"
            ]))
            .unwrap(),
            CliAction::TraceImport {
                lcov_path: PathBuf::from("cov.info"),
                test_id: Some("t1".to_string()),
                target_dir: None,
                json: true,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "plugin",
                "install",
                "ui",
                "--version=0.2.0",
                "-y"
            ]))
            .unwrap(),
            CliAction::PluginInstall {
                name: "ui".to_string(),
                version: Some("0.2.0".to_string()),
                yes: true,
            }
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "plugin", "list"])).unwrap(),
            CliAction::PluginList
        );

        assert_eq!(
            parse_args(to_args(&["tarkik", "lang", "install", "go", "--yes"])).unwrap(),
            CliAction::LangInstall {
                lang: "go".to_string(),
                version: None,
                yes: true,
            }
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "lang", "list"])).unwrap(),
            CliAction::LangList
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "lang", "activate", "typescript"])).unwrap(),
            CliAction::LangSetActive {
                lang: "typescript".to_string(),
                active: true,
            }
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "lang", "enable", "go"])).unwrap(),
            CliAction::LangSetActive {
                lang: "go".to_string(),
                active: true,
            }
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "lang", "deactivate", "tsx"])).unwrap(),
            CliAction::LangSetActive {
                lang: "tsx".to_string(),
                active: false,
            }
        );
        assert_eq!(
            parse_args(to_args(&["tarkik", "lang", "disable", "python"])).unwrap(),
            CliAction::LangSetActive {
                lang: "python".to_string(),
                active: false,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "update",
                "--check",
                "--version=0.1.0",
                "--allow-downgrade",
                "--force"
            ]))
            .unwrap(),
            CliAction::Update(installer::UpdateOptions {
                check: true,
                yes: false,
                version: Some("0.1.0".to_string()),
                allow_downgrade: true,
                force: true,
            })
        );

        assert_eq!(
            parse_args(to_args(&["tarkik", "diagnose-trace", "trace.ndjson", "."])).unwrap(),
            CliAction::DiagnoseTrace {
                trace_path: PathBuf::from("trace.ndjson"),
                repo_dir: Some(PathBuf::from(".")),
            }
        );

        assert_eq!(
            parse_args(to_args(&["tarkik", "check-spec", "./repo", "--yes"])).unwrap(),
            CliAction::CheckSpec {
                repo_dir: Some(PathBuf::from("./repo")),
                yes: true,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "impact",
                "FastAPI",
                "./repo",
                "--persist"
            ]))
            .unwrap(),
            CliAction::Run {
                target_dir: Some(PathBuf::from("./repo")),
                impact_target: Some("FastAPI".to_string()),
                persist: true,
                storage_quota_mb: None,
                no_fts: false,
                full_text: false,
                json: false,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "impact",
                "FastAPI",
                "./repo",
                "--persist"
            ]))
            .unwrap(),
            CliAction::Run {
                target_dir: Some(PathBuf::from("./repo")),
                impact_target: Some("FastAPI".to_string()),
                persist: true,
                storage_quota_mb: None,
                no_fts: false,
                full_text: false,
                json: false,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "review-proof",
                "main..HEAD",
                "./repo",
                "--fail-on-unverified",
                "--strict-checkpoint",
                "--json"
            ]))
            .unwrap(),
            CliAction::ReviewProof {
                target_dir: Some(PathBuf::from("./repo")),
                diff_range: "main..HEAD".to_string(),
                fail_on_unverified: true,
                strict_checkpoint: true,
                json: true,
            }
        );
        assert!(
            parse_args(to_args(&["tarkik", "review-proof", "-c", "diff"])).is_err(),
            "leading-dash diff_range must be rejected to prevent git option injection"
        );

        assert_eq!(
            parse_args(to_args(&["tarkik", "--build-info"])).unwrap(),
            CliAction::BuildInfo
        );

        assert_eq!(
            parse_args(to_args(&["tarkik", "symbols"])).unwrap(),
            CliAction::Symbols {
                target_dir: None,
                kinds: Vec::new(),
                limit: 50,
                json: false,
            }
        );

        assert_eq!(
            parse_args(to_args(&[
                "tarkik",
                "symbols",
                "./repo",
                "--kind",
                "Function,Class,Interface",
                "--limit=10",
                "--json"
            ]))
            .unwrap(),
            CliAction::Symbols {
                target_dir: Some(PathBuf::from("./repo")),
                kinds: vec![
                    "function".to_string(),
                    "class".to_string(),
                    "interface".to_string(),
                ],
                limit: 10,
                json: true,
            }
        );
        assert!(parse_args(to_args(&["tarkik", "symbols", "--limit", "abc"])).is_err());
        assert!(parse_args(to_args(&["tarkik", "symbols", "--unknown"])).is_err());

        assert_eq!(
            parse_args(to_args(&[
                "tarkik", "flow", "main.go", "./repo", "--dfg", "--json"
            ]))
            .unwrap(),
            CliAction::Flow {
                target: "main.go".to_string(),
                target_dir: Some(PathBuf::from("./repo")),
                dfg: true,
                json: true,
            }
        );
    }

    #[test]
    fn test_build_info_json_contract() {
        let info = build_info_json();
        assert_eq!(
            info.get("version").and_then(|v| v.as_str()),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert!(info.get("features").and_then(|v| v.as_array()).is_some());
        let profile = info.get("profile").and_then(|v| v.as_str()).unwrap_or("");
        assert!(!profile.is_empty());
        let git_sha = info.get("git_sha").and_then(|v| v.as_str()).unwrap_or("");
        assert!(!git_sha.is_empty());
    }

    #[test]
    fn test_symbols_db_and_pipeline_deterministic_sort_and_filter() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(
            src_dir.join("b.py"),
            "class Beta:\n    def m(self):\n        pass\n\ndef z_func():\n    pass\n",
        )
        .unwrap();
        fs::write(src_dir.join("a.py"), "def a_func():\n    pass\n").unwrap();

        // 1. Fresh directory without .tarkik/tarkik.db -> runs read-only SemanticPipeline
        let (rows, total) = collect_symbols(
            dir.path(),
            &["function".to_string(), "class".to_string()],
            50,
        )
        .unwrap();
        assert!(
            !dir.path().join(".tarkik").exists(),
            "symbols must be read-only"
        );
        assert_eq!(total, 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].file_path, "src/a.py");
        assert_eq!(rows[0].name, "a_func");
        assert_eq!(rows[1].file_path, "src/b.py");
        assert_eq!(rows[1].name, "Beta");
        assert_eq!(rows[2].file_path, "src/b.py");
        assert_eq!(rows[2].name, "z_func");

        // 2. --limit truncation preserves total count
        let (limited, lim_total) = collect_symbols(
            dir.path(),
            &["function".to_string(), "class".to_string()],
            1,
        )
        .unwrap();
        assert_eq!(lim_total, 3);
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].name, "a_func");

        // 3. With populated .tarkik/tarkik.db -> queries SQLite symbols + files directly
        let registry = build_configured_registry();
        let pipeline = SemanticPipeline::new(registry);
        let summary = pipeline.ingest_repository(dir.path()).unwrap();
        let tarkik_dir = dir.path().join(".tarkik");
        fs::create_dir_all(&tarkik_dir).unwrap();
        let storage = StorageEngine::open(tarkik_dir.join("tarkik.db")).unwrap();
        storage
            .upsert_files_batch(summary.files.iter().map(|f| {
                (
                    f.semantic.file_id,
                    f.relative_path.as_str(),
                    f.revision.as_str(),
                    f.size_bytes as usize,
                    f.line_count,
                    f.language.as_str(),
                )
            }))
            .unwrap();
        storage
            .sync_symbols(pipeline.symbol_table(), pipeline.interner())
            .unwrap();
        drop(storage);

        let (db_rows, db_total) = collect_symbols(
            dir.path(),
            &["function".to_string(), "class".to_string()],
            50,
        )
        .unwrap();
        assert_eq!(db_total, 3);
        assert_eq!(db_rows, rows);
    }

    #[test]
    fn test_flow_unsupported_language_json_payload_and_symbol_detection() {
        let payload = flow_unsupported_language_json(SupportedLanguage::Go);
        assert_eq!(
            payload.get("error").and_then(|v| v.as_str()),
            Some("UnsupportedLanguage")
        );
        assert_eq!(payload.get("language").and_then(|v| v.as_str()), Some("go"));
        assert!(payload
            .get("message")
            .and_then(|v| v.as_str())
            .is_some_and(|m| m.contains("Go")));

        let dir = tempfile::tempdir().unwrap();
        let go_path = dir.path().join("handler.go");
        fs::write(&go_path, "package main\nfunc HandleOrder() {}\n").unwrap();
        let detected = find_unsupported_flow_target_language(
            &[(go_path, SupportedLanguage::Go)],
            "HandleOrder",
        );
        assert_eq!(detected, Some(SupportedLanguage::Go));
        assert_eq!(
            find_unsupported_flow_target_language(
                &[(dir.path().join("handler.go"), SupportedLanguage::Go)],
                "Handle",
            ),
            None
        );

        assert!(is_ts_declaration_file(Path::new("types.d.ts")));
        assert!(is_ts_declaration_file(Path::new("pkg/index.d.mts")));
        assert!(is_ts_declaration_file(Path::new("cjs/mod.d.cts")));
        assert!(is_ts_declaration_file(Path::new("GLOBAL.D.TS")));
        assert!(!is_ts_declaration_file(Path::new("app.ts")));
        assert!(!is_ts_declaration_file(Path::new("view.tsx")));

        let empty_reg = LanguageRegistry::empty();
        let install_payload =
            flow_unsupported_language_payload(SupportedLanguage::TypeScript, Some(&empty_reg));
        assert_eq!(
            install_payload.get("hint").and_then(|v| v.as_str()),
            Some("tarkik lang install typescript --yes")
        );

        empty_reg.disable(SupportedLanguage::TypeScript);
        let activate_payload =
            flow_unsupported_language_payload(SupportedLanguage::TypeScript, Some(&empty_reg));
        assert_eq!(
            activate_payload.get("hint").and_then(|v| v.as_str()),
            Some("tarkik lang activate typescript")
        );

        let css_payload =
            flow_unsupported_language_payload(SupportedLanguage::Css, Some(&empty_reg));
        assert!(css_payload.get("hint").is_none());
    }

    #[test]
    fn test_symbols_truncation_json_and_text() {
        let make_row = |name: &str, line: u32| SymbolCliRow {
            name: name.to_string(),
            qualified_name: name.to_string(),
            kind: "function".to_string(),
            file_path: "src/app.js".to_string(),
            line,
        };

        // 1. Empty repository (0 of 0 -> truncated: false)
        let empty_json = format_symbols_json(&[], 0, 50);
        assert_eq!(empty_json["total"], 0);
        assert_eq!(empty_json["truncated"], false);
        assert_eq!(empty_json["limit"], 50);
        assert_eq!(empty_json["symbols"].as_array().unwrap().len(), 0);
        let empty_text = format_symbols_text(&[], 0);
        assert!(empty_text.contains("Symbols (showing 0 of 0):"));
        assert!(!empty_text.contains("truncated"));

        // 2. Exact match (2 of 2 -> truncated: false)
        let two = vec![make_row("alpha", 1), make_row("beta", 2)];
        let exact_json = format_symbols_json(&two, 2, 2);
        assert_eq!(exact_json["total"], 2);
        assert_eq!(exact_json["truncated"], false);
        assert_eq!(exact_json["limit"], 2);
        assert_eq!(exact_json["symbols"].as_array().unwrap().len(), 2);
        let exact_text = format_symbols_text(&two, 2);
        assert!(exact_text.contains("Symbols (showing 2 of 2):"));
        assert!(!exact_text.contains("truncated"));

        // 3. Truncated (2 of 3 -> truncated: true)
        let trunc_json = format_symbols_json(&two, 3, 2);
        assert_eq!(trunc_json["total"], 3);
        assert_eq!(trunc_json["truncated"], true);
        assert_eq!(trunc_json["limit"], 2);
        assert_eq!(trunc_json["symbols"].as_array().unwrap().len(), 2);
        let trunc_text = format_symbols_text(&two, 3);
        assert!(trunc_text.contains("Symbols (showing 2 of 3):"));
        assert!(trunc_text.contains("... truncated at 2 of 3 symbols (pass --limit 3 to see more)"));

        // 4. --limit 0 (0 of 3 -> truncated: true)
        let zero_json = format_symbols_json(&[], 3, 0);
        assert_eq!(zero_json["total"], 3);
        assert_eq!(zero_json["truncated"], true);
        assert_eq!(zero_json["limit"], 0);
        assert_eq!(zero_json["symbols"].as_array().unwrap().len(), 0);
        let zero_text = format_symbols_text(&[], 3);
        assert!(zero_text.contains("Symbols (showing 0 of 3):"));
        assert!(zero_text.contains("... truncated at 0 of 3 symbols (pass --limit 3 to see more)"));
    }
}
