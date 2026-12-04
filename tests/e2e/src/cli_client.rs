use std::ffi::OsStr;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Locates a binary executable within the workspace or target directories.
pub fn find_binary(bin_name: &str) -> PathBuf {
    let env_var_name = format!("CARGO_BIN_EXE_{}", bin_name);
    if let Ok(path) = std::env::var(&env_var_name) {
        let p = PathBuf::from(path);
        if p.exists() {
            return p;
        }
    }

    let exe_name = if cfg!(windows) {
        format!("{bin_name}.exe")
    } else {
        bin_name.to_string()
    };

    // Check directory of the currently running test executable
    if let Ok(curr) = std::env::current_exe() {
        if let Some(target_dir) = curr.parent() {
            let candidate = target_dir.join(&exe_name);
            if candidate.exists() {
                return candidate;
            }
            if let Some(parent) = target_dir.parent() {
                let candidate = parent.join(&exe_name);
                if candidate.exists() {
                    return candidate;
                }
            }
        }
    }

    // Check workspace root target directories
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ws_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(&manifest_dir);

    let debug_path = ws_root.join("target").join("debug").join(&exe_name);
    if debug_path.exists() {
        return debug_path;
    }

    let release_path = ws_root.join("target").join("release").join(&exe_name);
    if release_path.exists() {
        return release_path;
    }

    // Fall back to exe_name in PATH
    PathBuf::from(exe_name)
}

/// Captured output from a CLI execution.
#[derive(Debug, Clone)]
pub struct CliOutput {
    pub exit_code: i32,
    pub stdout: String,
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

    /// Deserializes stdout as JSON.
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_str(&self.stdout)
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
