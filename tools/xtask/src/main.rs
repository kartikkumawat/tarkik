//! Workspace build, CI parity, and verification task runner (`cargo xtask`).

use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy)]
struct VerifyCiOptions {
    offline: bool,
    skip_release: bool,
    skip_layer5: bool,
}

#[derive(Debug, Default, Clone, Copy)]
struct LibtestCounts {
    passed: u64,
    failed: u64,
    ignored: u64,
    suites: u64,
}

fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

fn workspace_root() -> Result<PathBuf> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .context("Failed to locate workspace root from CARGO_MANIFEST_DIR")?;
    Ok(root.to_path_buf())
}

fn parse_args<I>(args: I) -> Result<Option<VerifyCiOptions>>
where
    I: IntoIterator<Item = String>,
{
    let mut iter = args.into_iter();
    let _program = iter.next();

    let Some(subcmd) = iter.next() else {
        print_help();
        return Ok(None);
    };

    match subcmd.as_str() {
        "-h" | "--help" => {
            print_help();
            return Ok(None);
        }
        "verify-ci" => {}
        other => bail!("Unknown xtask subcommand '{other}'. Run 'cargo xtask --help' for usage."),
    }

    let mut opts = VerifyCiOptions {
        offline: false,
        skip_release: false,
        skip_layer5: false,
    };

    for arg in iter {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "--offline" => opts.offline = true,
            "--skip-release" => opts.skip_release = true,
            "--skip-layer5" => opts.skip_layer5 = true,
            other => bail!("Unknown option '{other}' for 'cargo xtask verify-ci'."),
        }
    }

    Ok(Some(opts))
}

fn print_help() {
    println!(
        "\
Tarkik Workspace xtask Runner

USAGE:
  cargo xtask verify-ci [--offline] [--skip-release] [--skip-layer5]

OPTIONS:
  --offline       Pass --offline to all child cargo commands
  --skip-release  Skip release binary build, size gate, and release self-dogfooding
  --skip-layer5   Skip Layer 5 E2E test lanes (tarkik-e2e)
  -h, --help      Print help information"
    );
}

fn run_checked(
    root: &Path,
    program: &str,
    args: &[&str],
    envs: &[(&str, &Path)],
    label: &str,
) -> Result<Output> {
    println!("==> [{label}] {program} {}", args.join(" "));
    let mut cmd = Command::new(program);
    cmd.current_dir(root).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let output = cmd
        .output()
        .with_context(|| format!("Failed to spawn '{program}' during '{label}'"))?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "Step '{label}' failed with exit code {:?}.\n--- STDOUT ---\n{}\n--- STDERR ---\n{}",
            output.status.code(),
            stdout,
            stderr
        );
    }
    Ok(output)
}

fn run_cargo_checked(
    root: &Path,
    args: &[&str],
    envs: &[(&str, &Path)],
    label: &str,
) -> Result<Output> {
    run_checked(root, "cargo", args, envs, label)
}

fn parse_libtest_counts(stdout: &str) -> LibtestCounts {
    let mut totals = LibtestCounts::default();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("test result:") {
            continue;
        }
        let Some(after_colon) = trimmed.split_once(':').map(|(_, rhs)| rhs) else {
            continue;
        };
        let mut parsed_any = false;
        for part in after_colon.split(['.', ';']) {
            let tokens: Vec<&str> = part.split_whitespace().collect();
            if tokens.len() == 2 {
                if let Ok(n) = tokens[0].parse::<u64>() {
                    match tokens[1] {
                        "passed" => {
                            totals.passed += n;
                            parsed_any = true;
                        }
                        "failed" => {
                            totals.failed += n;
                            parsed_any = true;
                        }
                        "ignored" => {
                            totals.ignored += n;
                            parsed_any = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        if parsed_any {
            totals.suites += 1;
        }
    }
    totals
}

fn sha256_file(path: &Path) -> Result<String> {
    let bytes =
        fs::read(path).with_context(|| format!("Failed to read {} for SHA-256", path.display()))?;
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

fn copy_binary(src: &Path, dst_dir: &Path, file_name: &str) -> Result<(PathBuf, String)> {
    if !src.is_file() {
        bail!("Expected built binary at {} does not exist", src.display());
    }
    fs::create_dir_all(dst_dir)
        .with_context(|| format!("Failed to create directory {}", dst_dir.display()))?;
    let dst = dst_dir.join(file_name);
    fs::copy(src, &dst)
        .with_context(|| format!("Failed to copy {} -> {}", src.display(), dst.display()))?;
    let hash = sha256_file(&dst)?;
    Ok((dst, hash))
}

fn collect_workflow_files(root: &Path) -> Result<Vec<PathBuf>> {
    let workflows_dir = root.join(".github").join("workflows");
    if !workflows_dir.is_dir() {
        bail!(
            "Workflows directory does not exist: {}",
            workflows_dir.display()
        );
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(&workflows_dir)? {
        let path = entry?.path();
        if path.is_file() {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if ext.eq_ignore_ascii_case("yml") || ext.eq_ignore_ascii_case("yaml") {
                    files.push(path);
                }
            }
        }
    }
    files.sort();
    if files.is_empty() {
        bail!(
            "No workflow YAML files found in {}",
            workflows_dir.display()
        );
    }
    Ok(files)
}

fn validate_workflows_and_repos(root: &Path) -> Result<(usize, usize)> {
    let workflow_files = collect_workflow_files(root)?;
    let workflow_strs: Vec<String> = workflow_files
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    let actionlint_args: Vec<&str> = workflow_strs.iter().map(String::as_str).collect();

    println!(
        "==> [workflows] Validating {} workflow file(s)",
        workflow_files.len()
    );

    match Command::new("actionlint")
        .current_dir(root)
        .args(&actionlint_args)
        .output()
    {
        Ok(out) => {
            if !out.status.success() {
                bail!(
                    "actionlint failed (exit {:?}):\n{}\n{}",
                    out.status.code(),
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            println!("    Validated workflows via actionlint.");
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let py_script = concat!(
                "import glob, sys, yaml\n",
                "files = sorted(glob.glob('.github/workflows/*.yml') + glob.glob('.github/workflows/*.yaml'))\n",
                "assert files, 'No workflow YAML files found'\n",
                "for p in files:\n",
                "    with open(p, 'r', encoding='utf-8') as f:\n",
                "        doc = yaml.safe_load(f)\n",
                "        assert isinstance(doc, dict), f'{p} did not parse as mapping'\n",
                "print(f'Validated {len(files)} workflow file(s) via PyYAML')\n",
            );

            let mut py_ok = false;
            let mut last_err = String::new();
            for py_bin in ["python", "python3"] {
                match Command::new(py_bin)
                    .current_dir(root)
                    .args(["-c", py_script])
                    .output()
                {
                    Ok(out) if out.status.success() => {
                        print!("    {}", String::from_utf8_lossy(&out.stdout));
                        py_ok = true;
                        break;
                    }
                    Ok(out) => {
                        bail!(
                            "Workflow YAML validation via '{py_bin}' failed (exit {:?}):\n{}\n{}",
                            out.status.code(),
                            String::from_utf8_lossy(&out.stdout),
                            String::from_utf8_lossy(&out.stderr)
                        );
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        last_err = format!("{py_bin}: {e}");
                    }
                    Err(e) => {
                        bail!("Failed to execute '{py_bin}' for workflow validation: {e}");
                    }
                }
            }
            if !py_ok {
                bail!(
                    "Neither 'actionlint' nor 'python'/'python3' (with PyYAML) is installed; \
                     cannot validate .github/workflows/*.yml ({last_err})"
                );
            }
        }
        Err(err) => {
            bail!("Failed to execute 'actionlint': {err}");
        }
    }

    let repos_path = root.join("ci").join("real-world-repos.json");
    let repos_bytes = fs::read(&repos_path)
        .with_context(|| format!("Failed to read {}", repos_path.display()))?;
    let repos_json: Value = serde_json::from_slice(&repos_bytes)
        .with_context(|| format!("Invalid JSON in {}", repos_path.display()))?;
    let repos = repos_json
        .get("repos")
        .and_then(|v| v.as_array())
        .context("ci/real-world-repos.json must contain a non-empty 'repos' array")?;
    if repos.is_empty() {
        bail!("ci/real-world-repos.json 'repos' array is empty");
    }
    for (idx, repo) in repos.iter().enumerate() {
        let name = repo
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .with_context(|| format!("ci/real-world-repos.json repos[{idx}] missing 'name'"))?;
        let sha_a = repo
            .get("sha_a")
            .and_then(|v| v.as_str())
            .filter(|s| s.len() == 40)
            .with_context(|| format!("repo '{name}' missing 40-char 'sha_a'"))?;
        let sha_b = repo
            .get("sha_b")
            .and_then(|v| v.as_str())
            .filter(|s| s.len() == 40)
            .with_context(|| format!("repo '{name}' missing 40-char 'sha_b'"))?;
        if sha_a == sha_b {
            bail!("repo '{name}' has identical sha_a and sha_b ({sha_a})");
        }
    }
    println!(
        "    Validated {} pinned repo(s) in ci/real-world-repos.json.",
        repos.len()
    );

    Ok((workflow_files.len(), repos.len()))
}

fn with_offline<'a>(base: &[&'a str], offline: bool) -> Vec<&'a str> {
    let mut args = base.to_vec();
    if offline {
        args.push("--offline");
    }
    args
}

fn with_offline_before_sep<'a>(base: &[&'a str], offline: bool) -> Vec<&'a str> {
    if !offline {
        return base.to_vec();
    }
    let mut args = Vec::with_capacity(base.len() + 1);
    let mut inserted = false;
    for &arg in base {
        if arg == "--" && !inserted {
            args.push("--offline");
            inserted = true;
        }
        args.push(arg);
    }
    if !inserted {
        args.push("--offline");
    }
    args
}

fn resolve_git_sha(root: &Path) -> String {
    Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

fn main() -> Result<()> {
    let Some(opts) = parse_args(env::args())? else {
        return Ok(());
    };
    let root = workspace_root()?;
    let tarkik_exe = exe_name("tarkik");
    let mcp_exe = exe_name("tarkik-mcp");
    let explorer_exe = exe_name("tarkik-explorer");

    // (a) Validate workflows and ci/real-world-repos.json
    let (workflow_count, repo_count) = validate_workflows_and_repos(&root)?;

    // (b) Format & Clippy checks (default + bundled-extra-langs)
    run_cargo_checked(&root, &["fmt", "--all", "--", "--check"], &[], "fmt")?;

    let clippy_default = with_offline_before_sep(
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--exclude",
            "xtask",
            "--",
            "-D",
            "warnings",
        ],
        opts.offline,
    );
    run_cargo_checked(&root, &clippy_default, &[], "clippy-default")?;

    let clippy_extra = with_offline_before_sep(
        &[
            "clippy",
            "-p",
            "tarkik-language",
            "-p",
            "tarkik-parser",
            "-p",
            "tarkik-semantic",
            "-p",
            "tarkik-analyzer",
            "-p",
            "tarkik-cli",
            "-p",
            "tarkik-mcp",
            "-p",
            "tarkik-e2e",
            "--features",
            "bundled-extra-langs",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
        opts.offline,
    );
    run_cargo_checked(&root, &clippy_extra, &[], "clippy-extra-langs")?;

    // (c) Build default binaries and copy to target/e2e-bins/default/
    let build_default_cli = with_offline(
        &[
            "build",
            "-p",
            "tarkik-cli",
            "--features",
            "bundled-explorer",
        ],
        opts.offline,
    );
    run_cargo_checked(&root, &build_default_cli, &[], "build-default-cli")?;

    let build_default_mcp = with_offline(&["build", "-p", "tarkik-mcp"], opts.offline);
    run_cargo_checked(&root, &build_default_mcp, &[], "build-default-mcp")?;

    let build_default_explorer = with_offline(&["build", "-p", "tarkik-explorer"], opts.offline);
    run_cargo_checked(
        &root,
        &build_default_explorer,
        &[],
        "build-default-explorer",
    )?;

    let debug_dir = root.join("target").join("debug");
    let default_bin_dir = root.join("target").join("e2e-bins").join("default");
    let (default_tarkik_bin, default_tarkik_sha) =
        copy_binary(&debug_dir.join(&tarkik_exe), &default_bin_dir, &tarkik_exe)?;
    let (default_mcp_bin, default_mcp_sha) =
        copy_binary(&debug_dir.join(&mcp_exe), &default_bin_dir, &mcp_exe)?;
    let (default_explorer_bin, default_explorer_sha) = copy_binary(
        &debug_dir.join(&explorer_exe),
        &default_bin_dir,
        &explorer_exe,
    )?;

    // (d) Build bundled-extra-langs binaries in same target/ and copy to target/e2e-bins/extra-langs/
    let build_extra_cli = with_offline(
        &[
            "build",
            "-p",
            "tarkik-cli",
            "--features",
            "bundled-explorer,bundled-extra-langs",
        ],
        opts.offline,
    );
    run_cargo_checked(&root, &build_extra_cli, &[], "build-extra-cli")?;

    let build_extra_mcp = with_offline(
        &[
            "build",
            "-p",
            "tarkik-mcp",
            "--features",
            "bundled-extra-langs",
        ],
        opts.offline,
    );
    run_cargo_checked(&root, &build_extra_mcp, &[], "build-extra-mcp")?;

    let extra_bin_dir = root.join("target").join("e2e-bins").join("extra-langs");
    let (extra_tarkik_bin, extra_tarkik_sha) =
        copy_binary(&debug_dir.join(&tarkik_exe), &extra_bin_dir, &tarkik_exe)?;
    let (extra_mcp_bin, extra_mcp_sha) =
        copy_binary(&debug_dir.join(&mcp_exe), &extra_bin_dir, &mcp_exe)?;

    // (e) Run workspace unit & integration tests (excluding xtask, tarkik-e2e, and isolated telemetry test)
    let ws_tests = with_offline_before_sep(
        &[
            "test",
            "--workspace",
            "--exclude",
            "xtask",
            "--exclude",
            "tarkik-e2e",
            "--",
            "--skip",
            "test_telemetry_clean_drop_flush_and_idle_cpu",
        ],
        opts.offline,
    );
    let ws_out = run_cargo_checked(&root, &ws_tests, &[], "workspace-tests")?;
    let ws_counts = parse_libtest_counts(&String::from_utf8_lossy(&ws_out.stdout));
    if ws_counts.failed > 0 || ws_counts.passed == 0 {
        bail!(
            "Workspace test count assertion failed: passed={}, failed={}",
            ws_counts.passed,
            ws_counts.failed
        );
    }

    // (f) Isolated idle-CPU telemetry test MUST parse exact 1 passed; 0 failed; 0 ignored
    let telemetry_cmd = with_offline_before_sep(
        &[
            "test",
            "-p",
            "tarkik-core",
            "--lib",
            "telemetry::tests::test_telemetry_clean_drop_flush_and_idle_cpu",
            "--",
            "--exact",
            "--test-threads=1",
        ],
        opts.offline,
    );
    let telemetry_out = run_cargo_checked(&root, &telemetry_cmd, &[], "telemetry-isolated")?;
    let telemetry_stdout = String::from_utf8_lossy(&telemetry_out.stdout);
    let telemetry_counts = parse_libtest_counts(&telemetry_stdout);
    if telemetry_counts.passed != 1 || telemetry_counts.failed != 0 || telemetry_counts.ignored != 0
    {
        bail!(
            "Isolated telemetry test MUST report `1 passed; 0 failed; 0 ignored`, got passed={}, failed={}, ignored={}.\n{}",
            telemetry_counts.passed,
            telemetry_counts.failed,
            telemetry_counts.ignored,
            telemetry_stdout
        );
    }

    // (g) Default E2E verification (tier5 + existing tier1..4)
    let mut default_tier5_counts = LibtestCounts::default();
    let mut existing_e2e_counts = LibtestCounts::default();
    let mut extra_tier5_counts = LibtestCounts::default();

    if !opts.skip_layer5 {
        let default_envs = [
            ("CARGO_BIN_EXE_tarkik", default_tarkik_bin.as_path()),
            ("CARGO_BIN_EXE_tarkik-mcp", default_mcp_bin.as_path()),
            (
                "CARGO_BIN_EXE_tarkik-explorer",
                default_explorer_bin.as_path(),
            ),
        ];
        let mut tier5_default = with_offline(
            &[
                "test",
                "-p",
                "tarkik-e2e",
                "--test",
                "tier5_v05_verification",
            ],
            opts.offline,
        );
        let mut cmd = Command::new("cargo");
        cmd.current_dir(&root)
            .args(&tier5_default)
            .env("CI", "true");
        for (k, v) in &default_envs {
            cmd.env(k, v);
        }
        println!("==> [e2e-default-tier5] cargo {}", tier5_default.join(" "));
        let out = cmd.output().context("Failed to spawn default tier5 E2E")?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            bail!(
                "Default tier5_v05_verification failed (exit {:?}):\n{stdout}\n{stderr}",
                out.status.code()
            );
        }
        default_tier5_counts = parse_libtest_counts(&stdout);
        if default_tier5_counts.passed != 6 || default_tier5_counts.failed != 0 {
            bail!(
                "Default tier5_v05_verification must report `6 passed; 0 failed`, got passed={}, failed={}\n{stdout}",
                default_tier5_counts.passed,
                default_tier5_counts.failed
            );
        }
        if !stdout.contains("test_e2e_default_build_graceful_on_extra_langs ... ok") {
            bail!(
                "Default tier5_v05_verification output missing `test_e2e_default_build_graceful_on_extra_langs ... ok`:\n{stdout}"
            );
        }

        // Run existing tier1..tier4 E2E suites against default binaries
        tier5_default.clear();
        tier5_default.extend_from_slice(&[
            "test",
            "-p",
            "tarkik-e2e",
            "--test",
            "tier1_feature_coverage",
            "--test",
            "tier2_boundary_corner_cases",
            "--test",
            "tier3_cross_feature_combinations",
            "--test",
            "tier4_real_world_scenarios",
        ]);
        if opts.offline {
            tier5_default.push("--offline");
        }
        let mut e2e_cmd = Command::new("cargo");
        e2e_cmd
            .current_dir(&root)
            .args(&tier5_default)
            .env("CI", "true");
        for (k, v) in &default_envs {
            e2e_cmd.env(k, v);
        }
        println!("==> [e2e-tiers-1-4] cargo {}", tier5_default.join(" "));
        let e2e_out = e2e_cmd
            .output()
            .context("Failed to spawn tier1..4 E2E suites")?;
        let e2e_stdout = String::from_utf8_lossy(&e2e_out.stdout);
        let e2e_stderr = String::from_utf8_lossy(&e2e_out.stderr);
        if !e2e_out.status.success() {
            bail!(
                "Existing tarkik-e2e tiers failed (exit {:?}):\n{e2e_stdout}\n{e2e_stderr}",
                e2e_out.status.code()
            );
        }
        existing_e2e_counts = parse_libtest_counts(&e2e_stdout);
        if existing_e2e_counts.failed > 0 || existing_e2e_counts.passed == 0 {
            bail!(
                "Existing tarkik-e2e tiers assertion failed: passed={}, failed={}",
                existing_e2e_counts.passed,
                existing_e2e_counts.failed
            );
        }
    } else {
        println!("==> [e2e-default] Skipped (--skip-layer5)");
    }

    // (h) Extra-langs unit/integration tests + E2E verification
    let extra_unit_args = with_offline(
        &[
            "test",
            "-p",
            "tarkik-language",
            "-p",
            "tarkik-parser",
            "-p",
            "tarkik-semantic",
            "-p",
            "tarkik-analyzer",
            "--features",
            "bundled-extra-langs",
        ],
        opts.offline,
    );
    let extra_unit_out = run_cargo_checked(&root, &extra_unit_args, &[], "extra-langs-tests")?;
    let extra_unit_counts = parse_libtest_counts(&String::from_utf8_lossy(&extra_unit_out.stdout));
    if extra_unit_counts.failed > 0 || extra_unit_counts.passed == 0 {
        bail!(
            "Extra-langs unit test assertion failed: passed={}, failed={}",
            extra_unit_counts.passed,
            extra_unit_counts.failed
        );
    }

    if !opts.skip_layer5 {
        let extra_envs = [
            ("CARGO_BIN_EXE_tarkik", extra_tarkik_bin.as_path()),
            ("CARGO_BIN_EXE_tarkik-mcp", extra_mcp_bin.as_path()),
        ];
        let tier5_extra = with_offline(
            &[
                "test",
                "-p",
                "tarkik-e2e",
                "--features",
                "bundled-extra-langs",
                "--test",
                "tier5_v05_verification",
            ],
            opts.offline,
        );
        let mut cmd = Command::new("cargo");
        cmd.current_dir(&root).args(&tier5_extra).env("CI", "true");
        for (k, v) in &extra_envs {
            cmd.env(k, v);
        }
        println!(
            "==> [e2e-extra-langs-tier5] cargo {}",
            tier5_extra.join(" ")
        );
        let out = cmd
            .output()
            .context("Failed to spawn extra-langs tier5 E2E")?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            bail!(
                "Extra-langs tier5_v05_verification failed (exit {:?}):\n{stdout}\n{stderr}",
                out.status.code()
            );
        }
        extra_tier5_counts = parse_libtest_counts(&stdout);
        if extra_tier5_counts.passed != 6 || extra_tier5_counts.failed != 0 {
            bail!(
                "Extra-langs tier5_v05_verification must report `6 passed; 0 failed`, got passed={}, failed={}\n{stdout}",
                extra_tier5_counts.passed,
                extra_tier5_counts.failed
            );
        }
        if !stdout.contains("test_e2e_extra_langs_cli_parse_and_impact ... ok") {
            bail!(
                "Extra-langs tier5_v05_verification output missing `test_e2e_extra_langs_cli_parse_and_impact ... ok`:\n{stdout}"
            );
        }
    } else {
        println!("==> [e2e-extra-langs] Skipped (--skip-layer5)");
    }

    // (i) Release build + size gate + raw-stdout JSON self-dogfooding + receipt
    let mut release_info = json!({ "skipped": true });
    let mut dogfood_metrics = json!({ "skipped": true });

    if !opts.skip_release {
        let release_build = with_offline(&["build", "--release", "-p", "tarkik-cli"], opts.offline);
        run_cargo_checked(&root, &release_build, &[], "build-release-cli")?;

        let release_bin = root.join("target").join("release").join(&tarkik_exe);
        let meta = fs::metadata(&release_bin)
            .with_context(|| format!("Missing release binary at {}", release_bin.display()))?;
        let size_bytes = meta.len();
        let max_bytes: u64 = if cfg!(windows) {
            12 * 1024 * 1024
        } else {
            10 * 1024 * 1024
        };
        if size_bytes >= max_bytes {
            bail!(
                "Release binary {} size ({} bytes) exceeds limit ({} bytes)",
                release_bin.display(),
                size_bytes,
                max_bytes
            );
        }
        let release_sha = sha256_file(&release_bin)?;

        let build_info_out = run_checked(
            &root,
            release_bin.to_str().context("Non-UTF8 release bin path")?,
            &["--build-info"],
            &[],
            "release-build-info",
        )?;
        let build_info_json: Value = serde_json::from_slice(&build_info_out.stdout)
            .context("Release `tarkik --build-info` did not emit strict raw JSON on stdout")?;

        // Dogfood 1: review-proof HEAD . --fail-on-unverified --json
        let rp_out = run_checked(
            &root,
            release_bin.to_str().context("Non-UTF8 release bin path")?,
            &[
                "review-proof",
                "HEAD",
                ".",
                "--fail-on-unverified",
                "--json",
            ],
            &[],
            "dogfood-review-proof",
        )?;
        let rp_json: Value = serde_json::from_slice(&rp_out.stdout)
            .context("`review-proof --json` did not emit strict raw JSON on stdout")?;
        let hard_errors = rp_json
            .get("hard_errors")
            .and_then(|v| v.as_u64())
            .context("`review-proof --json` missing integer `hard_errors`")?;
        if hard_errors != 0 {
            bail!("Self-dogfood `review-proof` reported hard_errors={hard_errors} != 0");
        }

        // Dogfood 2: context-lint . --json
        let cl_out = run_checked(
            &root,
            release_bin.to_str().context("Non-UTF8 release bin path")?,
            &["context-lint", ".", "--json"],
            &[],
            "dogfood-context-lint",
        )?;
        let cl_json: Value = serde_json::from_slice(&cl_out.stdout)
            .context("`context-lint --json` did not emit strict raw JSON on stdout")?;
        let scanned_files = cl_json
            .get("scanned_files")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .context("`context-lint --json` missing `scanned_files` array")?;
        let lint_findings = cl_json
            .get("findings")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .context("`context-lint --json` missing `findings` array")?;

        // Dogfood 3: flow apps/tarkik-cli/src/main.rs . --dfg --json
        let flow_out = run_checked(
            &root,
            release_bin.to_str().context("Non-UTF8 release bin path")?,
            &[
                "flow",
                "apps/tarkik-cli/src/main.rs",
                ".",
                "--dfg",
                "--json",
            ],
            &[],
            "dogfood-flow-dfg",
        )?;
        let flow_json: Value = serde_json::from_slice(&flow_out.stdout)
            .context("`flow --dfg --json` did not emit strict raw JSON on stdout")?;
        let cfgs = flow_json
            .get("cfgs")
            .and_then(|v| v.as_array())
            .context("`flow --dfg --json` missing `cfgs` array")?;
        if cfgs.is_empty() {
            bail!("Self-dogfood `flow --dfg --json` returned empty `cfgs` array");
        }
        let first_cfg_nodes = cfgs[0]
            .get("nodes")
            .and_then(|v| v.as_array().map(|a| a.len() as u64).or_else(|| v.as_u64()))
            .unwrap_or(0);
        if first_cfg_nodes == 0 {
            bail!("Self-dogfood `flow --dfg --json` cfgs[0][\"nodes\"] must be > 0");
        }
        let dfgs_count = flow_json
            .get("dfgs")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);

        release_info = json!({
            "skipped": false,
            "binary": release_bin.display().to_string(),
            "size_bytes": size_bytes,
            "max_bytes": max_bytes,
            "sha256": release_sha,
            "build_info": build_info_json,
        });
        dogfood_metrics = json!({
            "skipped": false,
            "review_proof_hard_errors": hard_errors,
            "context_lint_scanned_files": scanned_files,
            "context_lint_findings": lint_findings,
            "flow_cfgs_count": cfgs.len(),
            "flow_first_cfg_nodes": first_cfg_nodes,
            "flow_dfgs_count": dfgs_count,
        });
    } else {
        println!("==> [release-dogfood] Skipped (--skip-release)");
    }

    let git_sha = resolve_git_sha(&root);
    let receipt = json!({
        "schema_version": 1,
        "git_sha": git_sha,
        "workflows_validated": workflow_count,
        "real_world_repos_validated": repo_count,
        "features": {
            "default_lane": ["bundled-explorer"],
            "extra_langs_lane": ["bundled-explorer", "bundled-extra-langs"],
        },
        "binary_sha256s": {
            "default": {
                "tarkik": default_tarkik_sha,
                "tarkik_mcp": default_mcp_sha,
                "tarkik_explorer": default_explorer_sha,
            },
            "extra_langs": {
                "tarkik": extra_tarkik_sha,
                "tarkik_mcp": extra_mcp_sha,
            },
            "release": release_info,
        },
        "counts": {
            "workspace": {
                "passed": ws_counts.passed,
                "failed": ws_counts.failed,
                "ignored": ws_counts.ignored,
            },
            "telemetry_isolated": {
                "passed": telemetry_counts.passed,
                "failed": telemetry_counts.failed,
                "ignored": telemetry_counts.ignored,
            },
            "extra_langs_crates": {
                "passed": extra_unit_counts.passed,
                "failed": extra_unit_counts.failed,
                "ignored": extra_unit_counts.ignored,
            },
            "e2e_default_tier5": {
                "skipped": opts.skip_layer5,
                "passed": default_tier5_counts.passed,
                "failed": default_tier5_counts.failed,
            },
            "e2e_existing_tiers": {
                "skipped": opts.skip_layer5,
                "passed": existing_e2e_counts.passed,
                "failed": existing_e2e_counts.failed,
            },
            "e2e_extra_langs_tier5": {
                "skipped": opts.skip_layer5,
                "passed": extra_tier5_counts.passed,
                "failed": extra_tier5_counts.failed,
            },
        },
        "dogfood_metrics": dogfood_metrics,
    });

    let receipt_path = root.join("target").join("verify-ci-receipt.json");
    if let Some(parent) = receipt_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&receipt_path, serde_json::to_string_pretty(&receipt)?)
        .with_context(|| format!("Failed to write {}", receipt_path.display()))?;
    println!("==> Wrote verification receipt: {}", receipt_path.display());

    Ok(())
}
