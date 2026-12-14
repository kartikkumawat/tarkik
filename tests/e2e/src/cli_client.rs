use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::SystemTime;

static MAX_SOURCE_MTIME: OnceLock<(SystemTime, PathBuf)> = OnceLock::new();
static VERIFIED_BUILD_INFO: OnceLock<()> = OnceLock::new();

fn workspace_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(&manifest_dir)
        .to_path_buf()
}

fn is_ci_env() -> bool {
    std::env::var("CI")
        .ok()
        .is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

fn require_ci_env_var(var_name: &str) -> PathBuf {
    let raw = std::env::var(var_name).unwrap_or_else(|_| {
        panic!(
            "CI=true requires {var_name} to be set explicitly so E2E tests cannot silently target stale or wrong binaries."
        )
    });
    if raw.trim().is_empty() {
        panic!("CI=true requires {var_name} to be non-empty.");
    }
    let path = PathBuf::from(&raw);
    if !path.is_file() {
        panic!(
            "CI=true requires {var_name}={:?} to point to an existing binary file.",
            path
        );
    }
    path
}

fn is_tracked_freshness_ext(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "toml" | "lock" | "scm" | "sql" | "json" | "html" | "js" | "css"
    )
}

fn collect_max_mtime_in_dir(dir: &Path, best: &mut Option<(SystemTime, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() {
            if matches!(
                name_str.as_ref(),
                "target" | ".git" | ".tarkik" | "node_modules" | "__pycache__"
            ) {
                continue;
            }
            collect_max_mtime_in_dir(&path, best);
        } else if path.is_file() && is_tracked_freshness_ext(&path) {
            if let Ok(meta) = fs::metadata(&path) {
                if let Ok(mtime) = meta.modified() {
                    if best.as_ref().is_none_or(|(prev, _)| mtime > *prev) {
                        *best = Some((mtime, path));
                    }
                }
            }
        }
    }
}

fn workspace_max_source_mtime() -> &'static (SystemTime, PathBuf) {
    MAX_SOURCE_MTIME.get_or_init(|| {
        let ws_root = workspace_root();
        let mut best: Option<(SystemTime, PathBuf)> = None;

        for root_file in ["Cargo.toml", "Cargo.lock"] {
            let p = ws_root.join(root_file);
            if let Ok(meta) = fs::metadata(&p) {
                if let Ok(mtime) = meta.modified() {
                    if best.as_ref().is_none_or(|(prev, _)| mtime > *prev) {
                        best = Some((mtime, p));
                    }
                }
            }
        }

        for sub in ["apps", "crates"] {
            collect_max_mtime_in_dir(&ws_root.join(sub), &mut best);
        }

        best.unwrap_or((SystemTime::UNIX_EPOCH, ws_root))
    })
}

fn enforce_binary_freshness(bin_path: &Path) {
    if std::env::var("TARKIK_E2E_ALLOW_STALE").ok().as_deref() == Some("1") {
        return;
    }
    let bin_meta = fs::metadata(bin_path).unwrap_or_else(|e| {
        panic!(
            "E2E binary {:?} does not exist or cannot be stat'd ({e}). Build workspace binaries first.",
            bin_path
        )
    });
    let Ok(bin_mtime) = bin_meta.modified() else {
        return;
    };
    let (max_src_mtime, newest_src) = workspace_max_source_mtime();
    if *max_src_mtime > bin_mtime {
        panic!(
            "Stale E2E binary {:?} (older than workspace source {:?}). \
             Rebuild binaries (`cargo build -p tarkik-cli --features bundled-explorer` and `cargo build -p tarkik-mcp`) \
             or opt out explicitly with TARKIK_E2E_ALLOW_STALE=1.",
            bin_path, newest_src
        );
    }
}

fn ensure_tarkik_build_info(bin_path: &Path) {
    VERIFIED_BUILD_INFO.get_or_init(|| {
        let output = Command::new(bin_path)
            .arg("--build-info")
            .output()
            .unwrap_or_else(|e| panic!("Failed to run {:?} --build-info: {e}", bin_path));
        assert!(
            output.status.success(),
            "{:?} --build-info exited with {:?}.\nSTDOUT:\n{}\nSTDERR:\n{}",
            bin_path,
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let info: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
            panic!(
                "{:?} --build-info did not return strict raw JSON on stdout ({e}).\nRAW STDOUT:\n{}",
                bin_path,
                String::from_utf8_lossy(&output.stdout)
            )
        });

        let features = info
            .get("features")
            .and_then(|v| v.as_array())
            .unwrap_or_else(|| {
                panic!(
                    "{:?} --build-info JSON missing `features` array: {}",
                    bin_path, info
                )
            });

        let has_extra_langs = features
            .iter()
            .any(|v| v.as_str() == Some("bundled-extra-langs"));

        #[cfg(feature = "bundled-extra-langs")]
        assert!(
            has_extra_langs,
            "tarkik-e2e was compiled with `--features bundled-extra-langs`, \
             but {:?} --build-info reported features={:?} without `bundled-extra-langs`!",
            bin_path, features
        );

        #[cfg(not(feature = "bundled-extra-langs"))]
        assert!(
            !has_extra_langs,
            "tarkik-e2e was compiled WITHOUT `bundled-extra-langs`, \
             but {:?} --build-info reported features={:?} which includes `bundled-extra-langs`!",
            bin_path, features
        );
    });
}

/// Verifies `tarkik --build-info` matches the compiled `bundled-extra-langs` feature lane once per process.
pub fn verify_tarkik_build_info() {
    let _ = find_binary("tarkik");
}

/// Locates a binary executable within the workspace or target directories.
pub fn find_binary(bin_name: &str) -> PathBuf {
    if is_ci_env() {
        let _ = require_ci_env_var("CARGO_BIN_EXE_tarkik");
        let _ = require_ci_env_var("CARGO_BIN_EXE_tarkik-mcp");
        if matches!(bin_name, "tarkik" | "tarkik-mcp") {
            let env_var_name = format!("CARGO_BIN_EXE_{bin_name}");
            let p = require_ci_env_var(&env_var_name);
            enforce_binary_freshness(&p);
            if bin_name == "tarkik" {
                ensure_tarkik_build_info(&p);
            }
            return p;
        }
    }

    let env_var_name = format!("CARGO_BIN_EXE_{bin_name}");
    if let Ok(path) = std::env::var(&env_var_name) {
        let p = PathBuf::from(path);
        if p.exists() {
            enforce_binary_freshness(&p);
            if bin_name == "tarkik" {
                ensure_tarkik_build_info(&p);
            }
            return p;
        }
    }

    let exe_name = if cfg!(windows) {
        format!("{bin_name}.exe")
    } else {
        bin_name.to_string()
    };

    let mut resolved: Option<PathBuf> = None;

    // Check directory of the currently running test executable
    if let Ok(curr) = std::env::current_exe() {
        if let Some(target_dir) = curr.parent() {
            let candidate = target_dir.join(&exe_name);
            if candidate.exists() {
                resolved = Some(candidate);
            } else if let Some(parent) = target_dir.parent() {
                let candidate = parent.join(&exe_name);
                if candidate.exists() {
                    resolved = Some(candidate);
                }
            }
        }
    }

    // Check workspace root target directories
    if resolved.is_none() {
        let ws_root = workspace_root();
        let debug_path = ws_root.join("target").join("debug").join(&exe_name);
        if debug_path.exists() {
            resolved = Some(debug_path);
        } else {
            let release_path = ws_root.join("target").join("release").join(&exe_name);
            if release_path.exists() {
                resolved = Some(release_path);
            }
        }
    }

    let bin_path = resolved.unwrap_or_else(|| PathBuf::from(exe_name));
    enforce_binary_freshness(&bin_path);
    if bin_name == "tarkik" {
        ensure_tarkik_build_info(&bin_path);
    }
    bin_path
}

/// Captured output from a CLI execution.
#[derive(Debug, Clone)]
pub struct CliOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stdout_bytes: Vec<u8>,
    pub stderr: String,
    pub success: bool,
}

impl CliOutput {
    /// Asserts that the command exited with status 0.
    pub fn assert_success(&self) -> &Self {
        assert!(
            self.success,
            "Expected command success (exit code 0), got exit code {}.\nSTDOUT:\n{}\nSTDERR:\n{}",
            self.exit_code, self.stdout, self.stderr
        );
        self
    }

    /// Asserts that the command exited with a non-zero status.
    pub fn assert_failure(&self) -> &Self {
        assert!(
            !self.success,
            "Expected command failure (non-zero exit code), got exit code 0.\nSTDOUT:\n{}\nSTDERR:\n{}",
            self.stdout, self.stderr
        );
        self
    }

    /// Asserts that the command exited with the specified exit code.
    pub fn assert_exit_code(&self, expected: i32) -> &Self {
        assert_eq!(
            self.exit_code, expected,
            "Expected exit code {}, got {}.\nSTDOUT:\n{}\nSTDERR:\n{}",
            expected, self.exit_code, self.stdout, self.stderr
        );
        self
    }

    /// Asserts that stdout contains the specified substring.
    pub fn assert_stdout_contains(&self, substr: &str) -> &Self {
        assert!(
            self.stdout.contains(substr),
            "Expected stdout to contain {:?}, but it did not.\nSTDOUT:\n{}",
            substr,
            self.stdout
        );
        self
    }

    /// Asserts that stderr contains the specified substring.
    pub fn assert_stderr_contains(&self, substr: &str) -> &Self {
        assert!(
            self.stderr.contains(substr),
            "Expected stderr to contain {:?}, but it did not.\nSTDERR:\n{}",
            substr,
            self.stderr
        );
        self
    }

    /// Deserializes full raw stdout bytes as strict JSON via `serde_json::from_slice`.
    pub fn try_raw_json<T: serde::de::DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_slice(&self.stdout_bytes)
    }

    /// Deserializes full raw stdout bytes as strict JSON, panicking with full stdout/stderr on failure.
    pub fn raw_json<T: serde::de::DeserializeOwned>(&self) -> T {
        self.try_raw_json().unwrap_or_else(|e| {
            panic!(
                "Failed to parse full stdout as strict JSON ({e}).\nExit code: {}\nSTDOUT:\n{}\nSTDERR:\n{}",
                self.exit_code, self.stdout, self.stderr
            )
        })
    }

    /// Deserializes stdout as JSON.
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        self.try_raw_json()
    }
}

/// Runner for the `tarkik` CLI binary.
pub struct TarkikCliRunner {
    bin_path: PathBuf,
}

impl Default for TarkikCliRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl TarkikCliRunner {
    /// Creates a new `TarkikCliRunner` pointing to the built `tarkik` executable.
    pub fn new() -> Self {
        Self::for_binary("tarkik")
    }

    /// Creates a new `TarkikCliRunner` pointing to the named workspace binary.
    pub fn for_binary(bin_name: &str) -> Self {
        let bin_path = find_binary(bin_name);
        Self { bin_path }
    }

    /// Returns the resolved path to the `tarkik` binary.
    pub fn bin_path(&self) -> &Path {
        &self.bin_path
    }

    /// Executes `tarkik` with the given arguments in the current working directory.
    pub fn run<I, S>(&self, args: I) -> CliOutput
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let output = Command::new(&self.bin_path)
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("Failed to execute {:?}: {e}", self.bin_path));

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let exit_code = output.status.code().unwrap_or(-1);
        let success = output.status.success();

        CliOutput {
            exit_code,
            stdout,
            stdout_bytes: output.stdout,
            stderr,
            success,
        }
    }

    /// Executes `tarkik` with the given arguments inside a specific working directory.
    pub fn run_in_dir<I, S, P>(&self, dir: P, args: I) -> CliOutput
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
        P: AsRef<Path>,
    {
        let output = Command::new(&self.bin_path)
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("Failed to execute {:?}: {e}", self.bin_path));

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let exit_code = output.status.code().unwrap_or(-1);
        let success = output.status.success();

        CliOutput {
            exit_code,
            stdout,
            stdout_bytes: output.stdout,
            stderr,
            success,
        }
    }

    /// Spawns `tarkik ui <dir> --port 0 --no-open`, reads the URL from stdout, and returns the child handle and port.
    pub fn spawn_ui(&self, target_dir: &Path) -> (Child, u16) {
        self.spawn_ui_with_env(target_dir, &[])
    }

    /// Spawns `tarkik ui <dir> --port 0 --no-open` with extra environment variables, returning the child handle and port.
    pub fn spawn_ui_with_env(&self, target_dir: &Path, envs: &[(&str, &str)]) -> (Child, u16) {
        let mut cmd = Command::new(&self.bin_path);
        cmd.arg("ui")
            .arg(target_dir)
            .arg("--port")
            .arg("0")
            .arg("--no-open")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().expect("failed to spawn tarkik ui");

        let stdout = child.stdout.take().expect("failed to capture stdout");
        let (tx, rx) = std::sync::mpsc::channel();

        std::thread::Builder::new()
            .name("tarkik-ui-stdout-drain".to_string())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line_res in reader.lines() {
                    if let Ok(line) = line_res {
                        if line.contains("Explorer URL:") {
                            if let Some(pos) = line.rfind(':') {
                                let port_str = line[pos + 1..].trim().trim_end_matches('/');
                                if let Ok(parsed) = port_str.parse::<u16>() {
                                    let _ = tx.send(parsed);
                                }
                            }
                        }
                    } else {
                        break;
                    }
                }
            })
            .expect("failed to spawn stdout drain thread");

        let port = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("failed to discover ephemeral port from tarkik ui output");
        assert!(port > 0, "discovered port must be non-zero");

        std::thread::sleep(std::time::Duration::from_millis(150));
        (child, port)
    }
}
