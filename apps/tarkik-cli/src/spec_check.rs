use anyhow::{bail, Context, Result};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use tarkik_storage::{compute_workspace_diff_hash, SpecCheckRun, SpecConfig, StorageEngine};

pub fn run_check_spec(target_dir: Option<&Path>, auto_yes: bool) -> Result<()> {
    let repo_root = match target_dir {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir().context("Failed to determine current directory")?,
    };
    let runs = execute_spec_checks(&repo_root, auto_yes)?;
    for run in &runs {
        println!(
            "[check-spec] {} -> exit_code={} diff_hash={}",
            run.check_name, run.exit_code, run.diff_hash
        );
    }
    Ok(())
}

pub fn execute_spec_checks(repo_root: &Path, auto_yes: bool) -> Result<Vec<SpecCheckRun>> {
    if !repo_root.is_dir() {
        bail!(
            "Repository path does not exist or is not a directory: {}",
            repo_root.display()
        );
    }
    let canonical = repo_root
        .canonicalize()
        .with_context(|| format!("Failed to canonicalize {}", repo_root.display()))?;

    let Some(cfg) = SpecConfig::load_from_repo(&canonical)? else {
        bail!("No .tarkik/spec.toml found in {}", canonical.display());
    };

    if cfg.acceptance_checks.is_empty() {
        println!(
            "No acceptance_checks configured in {}/.tarkik/spec.toml.",
            canonical.display()
        );
        return Ok(Vec::new());
    }

    println!("Acceptance checks in {}:", canonical.display());
    for check in &cfg.acceptance_checks {
        if check.cmd.is_empty() {
            bail!("Acceptance check '{}' has an empty cmd array", check.name);
        }
        println!("  - [{}] {}", check.name, check.cmd.join(" "));
    }

    if !auto_yes {
        print!("Execute these acceptance checks? [y/N]: ");
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        let norm = answer.trim().to_ascii_lowercase();
        if norm != "y" && norm != "yes" {
            bail!("Aborted check-spec execution.");
        }
    }

    let before_hash = compute_workspace_diff_hash(&canonical)?;

    let mut runs = Vec::with_capacity(cfg.acceptance_checks.len());
    for check in &cfg.acceptance_checks {
        let status = Command::new(&check.cmd[0])
            .args(&check.cmd[1..])
            .current_dir(&canonical)
            .status()
            .with_context(|| {
                format!(
                    "Failed to execute acceptance check '{}' ({})",
                    check.name, check.cmd[0]
                )
            })?;
        let exit_code = status.code().unwrap_or(-1);
        let timestamp_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        runs.push(SpecCheckRun {
            diff_hash: before_hash.clone(),
            check_name: check.name.clone(),
            exit_code,
            timestamp_unix,
        });
    }

    let after_hash = compute_workspace_diff_hash(&canonical)?;
    if before_hash != after_hash {
        bail!(
            "Post-check workspace drift detected: diff_hash changed during execution ({before_hash} -> {after_hash}); refusing to attest spec_check_runs"
        );
    }

    let tarkik_dir = canonical.join(".tarkik");
    fs::create_dir_all(&tarkik_dir)?;
    let storage = StorageEngine::open(&tarkik_dir.join("tarkik.db"))?;
    for run in &runs {
        storage.record_spec_check_run(
            &run.diff_hash,
            &run.check_name,
            run.exit_code,
            run.timestamp_unix,
        )?;
    }

    let failed: Vec<&str> = runs
        .iter()
        .filter(|r| r.exit_code != 0)
        .map(|r| r.check_name.as_str())
        .collect();
    if !failed.is_empty() {
        bail!("Acceptance checks failed: {}", failed.join(", "));
    }

    Ok(runs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn write_spec_toml(repo: &Path, body: &str) {
        let dir = repo.join(".tarkik");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("spec.toml"), body).unwrap();
    }

    #[cfg(windows)]
    fn passing_argv_cmd() -> &'static str {
        r#"["powershell", "-NoProfile", "-Command", "exit 0"]"#
    }

    #[cfg(not(windows))]
    fn passing_argv_cmd() -> &'static str {
        r#"["true"]"#
    }

    #[cfg(windows)]
    fn drift_argv_cmd() -> &'static str {
        r#"["powershell", "-NoProfile", "-Command", "Set-Content -Path drift.txt -Value mutated"]"#
    }

    #[cfg(not(windows))]
    fn drift_argv_cmd() -> &'static str {
        r#"["sh", "-c", "echo mutated > drift.txt"]"#
    }

    #[test]
    fn test_check_spec_argv_execution_and_sqlite_attestation() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("lib.rs"), "pub fn ok() {}\n").unwrap();
        let spec = format!(
            "[[acceptance_checks]]\nname = \"unit\"\ncmd = {}\n",
            passing_argv_cmd()
        );
        write_spec_toml(tmp.path(), &spec);

        let runs = execute_spec_checks(tmp.path(), true).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].check_name, "unit");
        assert_eq!(runs[0].exit_code, 0);

        let storage = StorageEngine::open(&tmp.path().join(".tarkik").join("tarkik.db")).unwrap();
        let stored = storage.get_spec_check_runs(&runs[0].diff_hash).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].check_name, "unit");
        assert_eq!(stored[0].exit_code, 0);
    }

    #[test]
    fn test_check_spec_rejects_post_check_diff_hash_drift() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("lib.rs"), "pub fn ok() {}\n").unwrap();
        let spec = format!(
            "[[acceptance_checks]]\nname = \"mutator\"\ncmd = {}\n",
            drift_argv_cmd()
        );
        write_spec_toml(tmp.path(), &spec);

        let before_hash = compute_workspace_diff_hash(tmp.path()).unwrap();
        let err = execute_spec_checks(tmp.path(), true).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("drift"), "unexpected error: {msg}");

        let db_path = tmp.path().join(".tarkik").join("tarkik.db");
        if db_path.exists() {
            let storage = StorageEngine::open(&db_path).unwrap();
            assert!(storage
                .get_spec_check_runs(&before_hash)
                .unwrap()
                .is_empty());
        }
    }
}
