//! CLI entrypoint for the optional `tarkik-scip` plugin binary.
//!
//! Invoked directly or via `tarkik scip ...` Line-1 plugin dispatch.

use std::path::PathBuf;

use anyhow::{bail, Result};
use tarkik_scip::import_scip_file;

fn print_help() {
    println!(
        "tarkik-scip v{}\n\n\
         Optional SCIP compiler index importer plugin for Tarkik Engine.\n\n\
         USAGE:\n  \
           tarkik-scip import <index.scip> [REPO]\n  \
           tarkik-scip --help | -h\n  \
           tarkik-scip --version | -V\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_help();
        return Ok(());
    }

    match args[0].as_str() {
        "--help" | "-h" | "help" => {
            print_help();
            Ok(())
        }
        "--version" | "-V" | "version" => {
            println!("tarkik-scip {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "import" => {
            let Some(scip_arg) = args.get(1) else {
                bail!("Missing <index.scip> path. Usage: tarkik-scip import <index.scip> [REPO]");
            };
            if args.len() > 3 {
                bail!(
                    "Unexpected argument '{}'. Usage: tarkik-scip import <index.scip> [REPO]",
                    args[3]
                );
            }
            let scip_path = PathBuf::from(scip_arg);
            let repo_root = args
                .get(2)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let report = import_scip_file(&scip_path, &repo_root)?;
            println!(
                "SCIP import complete: seen={}, imported={}, unchanged={}, stale_or_missing={}, edges={}, revision={}",
                report.files_seen,
                report.files_imported,
                report.files_skipped_unchanged,
                report.files_skipped_stale_or_missing,
                report.edges_imported,
                report
                    .new_revision
                    .map(|r| r.to_string())
                    .unwrap_or_else(|| "none".to_string())
            );
            Ok(())
        }
        other => {
            bail!("Unknown subcommand '{other}'. Run 'tarkik-scip --help' for usage.");
        }
    }
}
