//! Config, Environment & Deployment Parity Analysis (`READS_ENV` / `DECLARES_ENV` / `EXPOSES_PORT`).
//!
//! Scans `.env*`, `Dockerfile*`, `docker-compose*.yml`, `*.service`, and `.github/workflows/*.yml`
//! alongside Rust/Python source files to catch "works locally, dies in prod" mismatches:
//! - Undeclared required `std::env::var(...).unwrap()/.expect()/?`, `env!(...)`, or `os.environ[...]`
//! - `127.0.0.1` / `localhost` server binds inside containerized repositories (`Dockerfile` / `compose`)
//! - Ignores standard OS/runtime env prefixes (`RUST_*`, `CARGO_*`, `GITHUB_*`, `PATH`, `HOME`, etc.)
//!   and optional fallback reads (`if let Ok(...)`, `.ok()`, `option_env!`, `os.getenv(k, default)`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Severity of a config/deployment parity finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParitySeverity {
    /// Required env var missing from config/deploy manifests or container localhost bind.
    Error,
    /// Optional fallback env read or informational note (does not block).
    Info,
}

/// A single config/deployment parity finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigParityFinding {
    /// Rule identifier (`PARITY-ENV-01`, `PARITY-BIND-01`, `PARITY-ENV-OPT`).
    pub rule_id: String,
    /// Severity level.
    pub severity: ParitySeverity,
    /// Relative path where the issue was detected.
    pub file_path: String,
    /// 1-based line number.
    pub line: usize,
    /// Human-readable description.
    pub message: String,
}

/// Extracted environment/port facts from a repository's config and source files.
#[derive(Debug, Clone, Default)]
pub struct ConfigParityIndex {
    /// Declared env keys (`DECLARES_ENV`) -> declaring manifest file paths.
    pub declared_env: HashMap<String, Vec<String>>,
    /// Exposed ports (`EXPOSES_PORT`) -> declaring manifest file paths.
    pub exposed_ports: HashMap<u16, Vec<String>>,
    /// Required env reads (`READS_ENV`) -> `(file_path, line, key)`.
    pub required_env_reads: Vec<(String, usize, String)>,
    /// Optional/fallback env reads (`file_path, line, key`).
    pub optional_env_reads: Vec<(String, usize, String)>,
    /// `127.0.0.1` / `localhost` bind sites -> `(file_path, line, snippet)`.
    pub localhost_binds: Vec<(String, usize, String)>,
    /// Whether the repository contains container manifests (`Dockerfile*` or `docker-compose*.yml`).
    pub has_container_manifest: bool,
    /// Declared build/container binary targets (`Cargo.toml` `[[bin]]` / `package.name`, `Dockerfile` `COPY`/`ENTRYPOINT`) -> manifest paths.
    pub declared_binaries: HashMap<String, Vec<String>>,
    /// Systemd `*.service` `ExecStart=` entries -> `(file_path, line, raw_value, extracted_basename)`.
    pub service_exec_starts: Vec<(String, usize, String, String)>,
    /// Cross-cloud/cross-provider credential format mismatches -> `(file_path, line, key, detected_provider, expected_provider)`.
    pub credential_mismatches: Vec<(String, usize, String, String, String)>,
}

/// Returns `true` if `path` is a config/deployment manifest handled by [`ConfigParityIndex`].
pub fn is_config_manifest_path(rel_path: &str) -> bool {
    let norm = rel_path.replace('\\', "/");
    let fname = Path::new(&norm)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let lower = fname.to_ascii_lowercase();

    lower.starts_with(".env")
        || lower == "cargo.toml"
        || lower == "dockerfile"
        || lower.starts_with("dockerfile.")
        || (lower.starts_with("docker-compose")
            && (lower.ends_with(".yml") || lower.ends_with(".yaml")))
        || lower.ends_with(".service")
        || (norm.starts_with(".github/workflows/")
            && (lower.ends_with(".yml") || lower.ends_with(".yaml")))
}

/// Returns `true` for standard OS/runtime environment variables that never need `.env.example` declaration.
pub fn is_standard_runtime_env(key: &str) -> bool {
    const EXACT: &[&str] = &[
        "PATH",
        "HOME",
        "USER",
        "USERNAME",
        "LOGNAME",
        "SHELL",
        "PWD",
        "OLDPWD",
        "CI",
        "TZ",
        "LANG",
        "LC_ALL",
        "TERM",
        "COLORTERM",
        "NO_COLOR",
        "TEMP",
        "TMP",
        "TMPDIR",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "PYTHONPATH",
        "PYTHONHOME",
        "VIRTUAL_ENV",
        "CONDA_PREFIX",
        "LD_LIBRARY_PATH",
        "DYLD_LIBRARY_PATH",
        "PKG_CONFIG_PATH",
        "OUT_DIR",
        "TARGET",
        "HOST",
        "PROFILE",
        "OPT_LEVEL",
        "DEBUG",
    ];
    if EXACT.contains(&key) {
        return true;
    }
    key.starts_with("RUST_")
        || key.starts_with("CARGO_")
        || key.starts_with("GITHUB_")
        || key.starts_with("TARKIK_")
        || key.starts_with("PYO3_")
        || key.starts_with("XDG_")
        || key.starts_with("LC_")
}

fn is_test_path(rel_path: &str) -> bool {
    let lower = rel_path.replace('\\', "/").to_ascii_lowercase();
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.ends_with("_test.py")
        || lower.starts_with("test_")
        || lower.contains("/test_")
        || lower.ends_with("_test.rs")
}

impl ConfigParityIndex {
    /// Ingests a config/deployment manifest file into `declared_env` and `exposed_ports`.
    pub fn ingest_manifest(&mut self, rel_path: &str, content: &str) {
        let norm = rel_path.replace('\\', "/");
        let fname = Path::new(&norm)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if fname == "dockerfile"
            || fname.starts_with("dockerfile.")
            || fname.starts_with("docker-compose")
        {
            self.has_container_manifest = true;
        }

        if fname == "cargo.toml" {
            self.ingest_cargo_toml(&norm, content);
            return;
        }

        if fname.starts_with(".env") {
            for (idx, line) in content.lines().enumerate() {
                let line_no = idx + 1;
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                let t = t.strip_prefix("export ").unwrap_or(t).trim();
                if let Some((k, v)) = t.split_once('=') {
                    let key = k.trim();
                    if is_valid_env_key(key) {
                        self.record_declared_env(&norm, line_no, key, Some(v));
                    }
                }
            }
            return;
        }

        if fname == "dockerfile" || fname.starts_with("dockerfile.") {
            for (idx, line) in content.lines().enumerate() {
                let line_no = idx + 1;
                let t = line.trim();
                if let Some(rest) = t.strip_prefix("ENV ") {
                    for token in rest.split_whitespace() {
                        if let Some((k, v)) = token.split_once('=') {
                            if is_valid_env_key(k) {
                                self.record_declared_env(&norm, line_no, k, Some(v));
                            }
                        } else if is_valid_env_key(token) {
                            self.record_declared_env(&norm, line_no, token, None);
                            break;
                        }
                    }
                } else if let Some(rest) = t.strip_prefix("EXPOSE ") {
                    for token in rest.split_whitespace() {
                        let port_str = token.split('/').next().unwrap_or("");
                        if let Ok(port) = port_str.parse::<u16>() {
                            self.exposed_ports
                                .entry(port)
                                .or_default()
                                .push(norm.clone());
                        }
                    }
                } else if let Some(rest) = t.strip_prefix("COPY ") {
                    self.ingest_dockerfile_copy(&norm, rest);
                } else if let Some(rest) = t.strip_prefix("ENTRYPOINT ") {
                    self.ingest_dockerfile_entrypoint(&norm, rest);
                }
            }
            return;
        }

        if fname.ends_with(".service") {
            for (idx, line) in content.lines().enumerate() {
                let line_no = idx + 1;
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
                    continue;
                }
                if let Some(rest) = t.strip_prefix("Environment=") {
                    let cleaned = rest.trim().trim_matches('"').trim_matches('\'');
                    if let Some((k, v)) = cleaned.split_once('=') {
                        let key = k.trim();
                        if is_valid_env_key(key) {
                            self.record_declared_env(&norm, line_no, key, Some(v));
                        }
                    }
                } else if let Some(rest) = t.strip_prefix("ExecStart=") {
                    let raw = rest.trim();
                    if !raw.is_empty() {
                        let basename = extract_systemd_exec_basename(raw).unwrap_or_default();
                        self.service_exec_starts.push((
                            norm.clone(),
                            line_no,
                            raw.to_string(),
                            basename,
                        ));
                    }
                }
            }
            return;
        }

        // docker-compose*.yml / .github/workflows/*.yml
        let mut in_env_block = false;
        let mut env_indent = 0usize;
        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            if trimmed == "env:" || trimmed == "environment:" {
                in_env_block = true;
                env_indent = indent;
                continue;
            }
            if in_env_block {
                if indent <= env_indent && !trimmed.starts_with('-') {
                    in_env_block = false;
                } else {
                    let entry = trimmed.strip_prefix('-').unwrap_or(trimmed).trim();
                    let (key, val) = entry
                        .split_once(':')
                        .or_else(|| entry.split_once('='))
                        .map(|(k, v)| {
                            (
                                k.trim().trim_matches('"').trim_matches('\''),
                                Some(v.trim()),
                            )
                        })
                        .unwrap_or(("", None));
                    if is_valid_env_key(key) {
                        self.record_declared_env(&norm, line_no, key, val);
                    }
                }
            }
        }
    }

    fn record_declared_env(
        &mut self,
        file_path: &str,
        line_no: usize,
        key: &str,
        raw_value: Option<&str>,
    ) {
        self.declared_env
            .entry(key.to_string())
            .or_default()
            .push(file_path.to_string());

        if let Some(val) = raw_value {
            let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
            if !cleaned.is_empty()
                && !cleaned.starts_with('$')
                && !cleaned.starts_with('<')
                && !cleaned.starts_with("{{")
            {
                if let (Some(expected), Some(detected)) = (
                    expected_provider_for_key(key),
                    detect_credential_provider(cleaned),
                ) {
                    if expected != detected {
                        self.credential_mismatches.push((
                            file_path.to_string(),
                            line_no,
                            key.to_string(),
                            detected.to_string(),
                            expected.to_string(),
                        ));
                    }
                }
            }
        }
    }

    fn ingest_cargo_toml(&mut self, norm_path: &str, content: &str) {
        #[derive(PartialEq, Eq)]
        enum Section {
            Other,
            Package,
            Bin,
        }
        let mut section = Section::Other;
        for line in content.lines() {
            let t = line.split('#').next().unwrap_or("").trim();
            if t.is_empty() {
                continue;
            }
            if t.starts_with('[') {
                if t == "[package]" {
                    section = Section::Package;
                } else if t == "[[bin]]" {
                    section = Section::Bin;
                } else {
                    section = Section::Other;
                }
                continue;
            }
            if matches!(section, Section::Package | Section::Bin) {
                if let Some((k, v)) = t.split_once('=') {
                    if k.trim() == "name" {
                        let name = v.trim().trim_matches('"').trim_matches('\'').trim();
                        if !name.is_empty() {
                            self.declared_binaries
                                .entry(name.to_string())
                                .or_default()
                                .push(norm_path.to_string());
                        }
                    }
                }
            }
        }
    }

    fn ingest_dockerfile_copy(&mut self, norm_path: &str, rest: &str) {
        let trimmed = rest.trim();
        let args: Vec<String> = if trimmed.starts_with('[') && trimmed.ends_with(']') {
            parse_json_string_array(trimmed)
        } else {
            trimmed
                .split_whitespace()
                .filter(|tok| !tok.starts_with("--"))
                .map(|s| s.trim_matches('"').trim_matches('\'').to_string())
                .collect()
        };
        if args.len() < 2 {
            return;
        }
        let dst = &args[args.len() - 1];
        let src = &args[args.len() - 2];
        let target_candidate =
            if dst.ends_with('/') || dst.ends_with('\\') || dst == "." || dst == "./" {
                extract_path_basename(src)
            } else {
                extract_path_basename(dst)
            };
        if let Some(bin) = target_candidate {
            if !matches!(bin.as_str(), "." | ".." | "*") {
                self.declared_binaries
                    .entry(bin)
                    .or_default()
                    .push(norm_path.to_string());
            }
        }
    }

    fn ingest_dockerfile_entrypoint(&mut self, norm_path: &str, rest: &str) {
        let trimmed = rest.trim();
        let first_arg = if trimmed.starts_with('[') && trimmed.ends_with(']') {
            parse_json_string_array(trimmed).into_iter().next()
        } else {
            split_first_shell_token(trimmed)
        };
        if let Some(arg) = first_arg {
            if let Some(bin) = extract_path_basename(&arg) {
                self.declared_binaries
                    .entry(bin)
                    .or_default()
                    .push(norm_path.to_string());
            }
        }
    }

    /// Scans Rust or Python source for `READS_ENV` and `127.0.0.1` / `localhost` bind patterns.
    pub fn ingest_source(&mut self, rel_path: &str, content: &str) {
        let norm = rel_path.replace('\\', "/");
        if is_test_path(&norm) {
            return;
        }
        let is_rust = norm.ends_with(".rs");
        let is_py = norm.ends_with(".py");
        if !is_rust && !is_py {
            return;
        }

        let mut in_cfg_test = false;
        for (idx, line) in content.lines().enumerate() {
            let line_no = idx + 1;
            let trimmed = line.trim();
            if is_rust && trimmed.starts_with("#[cfg(test)]") {
                in_cfg_test = true;
            }
            if in_cfg_test {
                continue;
            }

            if is_rust {
                for key in extract_quoted_args(trimmed, "env::var(") {
                    if is_standard_runtime_env(&key) {
                        continue;
                    }
                    let is_required = trimmed.contains(".unwrap()")
                        || trimmed.contains(".expect(")
                        || trimmed.contains(")?");
                    if is_required {
                        self.required_env_reads.push((norm.clone(), line_no, key));
                    } else {
                        self.optional_env_reads.push((norm.clone(), line_no, key));
                    }
                }
                for key in extract_quoted_args(trimmed, "env!(") {
                    if !is_standard_runtime_env(&key) {
                        self.required_env_reads.push((norm.clone(), line_no, key));
                    }
                }
                for key in extract_quoted_args(trimmed, "option_env!(") {
                    if !is_standard_runtime_env(&key) {
                        self.optional_env_reads.push((norm.clone(), line_no, key));
                    }
                }
            } else if is_py {
                for key in extract_quoted_args(trimmed, "os.environ[") {
                    if !is_standard_runtime_env(&key) {
                        self.required_env_reads.push((norm.clone(), line_no, key));
                    }
                }
                for key in extract_quoted_args(trimmed, "os.getenv(")
                    .into_iter()
                    .chain(extract_quoted_args(trimmed, "os.environ.get("))
                {
                    if !is_standard_runtime_env(&key) {
                        self.optional_env_reads.push((norm.clone(), line_no, key));
                    }
                }
            }

            // Detect explicit server bind to 127.0.0.1 / localhost
            if (trimmed.contains("bind(")
                || trimmed.contains("TcpListener::bind")
                || trimmed.contains("app.run(")
                || trimmed.contains("uvicorn.run("))
                && (trimmed.contains("127.0.0.1") || trimmed.contains("\"localhost\""))
            {
                self.localhost_binds
                    .push((norm.clone(), line_no, trimmed.to_string()));
            }
        }
    }

    /// Evaluates parity findings across the collected manifests and source files.
    pub fn evaluate(&self, only_files: Option<&HashSet<String>>) -> Vec<ConfigParityFinding> {
        let mut findings = Vec::new();
        let has_any_env_manifest = !self.declared_env.is_empty();

        for (file, line, key) in &self.required_env_reads {
            if let Some(filter) = only_files {
                if !filter.contains(file) {
                    continue;
                }
            }
            if has_any_env_manifest && !self.declared_env.contains_key(key) {
                findings.push(ConfigParityFinding {
                    rule_id: "PARITY-ENV-01".to_string(),
                    severity: ParitySeverity::Error,
                    file_path: file.clone(),
                    line: *line,
                    message: format!(
                        "Required environment variable '{key}' is read here but not declared in .env*, Dockerfile, compose, systemd, or CI workflow manifests."
                    ),
                });
            }
        }

        if self.has_container_manifest {
            for (file, line, _snippet) in &self.localhost_binds {
                if let Some(filter) = only_files {
                    if !filter.contains(file) {
                        continue;
                    }
                }
                findings.push(ConfigParityFinding {
                    rule_id: "PARITY-BIND-01".to_string(),
                    severity: ParitySeverity::Error,
                    file_path: file.clone(),
                    line: *line,
                    message: "Server binds to 127.0.0.1/localhost in a containerized repo; bind 0.0.0.0 so container port forwarding works in production.".to_string(),
                });
            }
        }

        if !self.declared_binaries.is_empty() {
            for (file, line, raw_exec, bin_name) in &self.service_exec_starts {
                if let Some(filter) = only_files {
                    if !filter.contains(file) {
                        continue;
                    }
                }
                if bin_name.is_empty() || !self.declared_binaries.contains_key(bin_name) {
                    let mut known: Vec<&str> =
                        self.declared_binaries.keys().map(String::as_str).collect();
                    known.sort_unstable();
                    findings.push(ConfigParityFinding {
                        rule_id: "PARITY-SVC-01".to_string(),
                        severity: ParitySeverity::Error,
                        file_path: file.clone(),
                        line: *line,
                        message: format!(
                            "Systemd ExecStart '{raw_exec}' targets binary '{bin_name}' which is not in workspace Cargo.toml [[bin]]/package.name or Dockerfile COPY/ENTRYPOINT targets ({}).",
                            known.join(", ")
                        ),
                    });
                }
            }
        }

        for (file, line, key, detected_provider, expected_provider) in &self.credential_mismatches {
            if let Some(filter) = only_files {
                if !filter.contains(file) {
                    continue;
                }
            }
            findings.push(ConfigParityFinding {
                rule_id: "PARITY-CRED-01".to_string(),
                severity: ParitySeverity::Error,
                file_path: file.clone(),
                line: *line,
                message: format!(
                    "Cross-provider credential mismatch: '{key}' expects {expected_provider} credentials, but its value matches a {detected_provider} token format."
                ),
            });
        }

        findings
    }
}

/// Strips leading systemd `ExecStart=` prefixes (`-`, `@`, `+`, `!`, `!!`),
/// splits shell quoting/whitespace, and returns the executable basename.
pub fn extract_systemd_exec_basename(raw_exec: &str) -> Option<String> {
    let stripped = raw_exec
        .trim_start()
        .trim_start_matches(['-', '@', '+', '!'])
        .trim_start();
    let first_tok = split_first_shell_token(stripped)?;
    extract_path_basename(&first_tok)
}

fn split_first_shell_token(s: &str) -> Option<String> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    match chars.peek().copied() {
        Some(q @ ('"' | '\'')) => {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                } else if c == q {
                    break;
                } else {
                    out.push(c);
                }
            }
        }
        _ => {
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                } else if c.is_ascii_whitespace() {
                    break;
                } else {
                    out.push(c);
                }
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn extract_path_basename(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_json_string_array(s: &str) -> Vec<String> {
    let inner = s.trim().trim_start_matches('[').trim_end_matches(']');
    inner
        .split(',')
        .map(|part| part.trim().trim_matches('"').trim_matches('\'').to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn expected_provider_for_key(key: &str) -> Option<&'static str> {
    if key.starts_with("AWS_") {
        Some("AWS")
    } else if key.starts_with("AZURE_")
        || key.contains("AZURE_BLOB")
        || key.contains("AZURE_STORAGE")
    {
        Some("Azure")
    } else if key.starts_with("GCP_")
        || key.starts_with("GOOGLE_")
        || key.starts_with("GCLOUD_")
        || key.starts_with("GCS_")
    {
        Some("GCP")
    } else if key.starts_with("GITHUB_") || key.starts_with("GH_") {
        Some("GitHub")
    } else if key.starts_with("STRIPE_") {
        Some("Stripe")
    } else {
        None
    }
}

fn detect_credential_provider(val: &str) -> Option<&'static str> {
    if (val.starts_with("AKIA") || val.starts_with("ASIA"))
        && val.len() >= 16
        && val.chars().all(|c| c.is_ascii_alphanumeric())
    {
        Some("AWS")
    } else if val.starts_with("sk_live_")
        || val.starts_with("sk_test_")
        || val.starts_with("pk_live_")
        || val.starts_with("pk_test_")
        || val.starts_with("rk_live_")
        || val.starts_with("rk_test_")
    {
        Some("Stripe")
    } else if val.starts_with("ghp_")
        || val.starts_with("gho_")
        || val.starts_with("ghu_")
        || val.starts_with("ghs_")
        || val.starts_with("ghr_")
        || val.starts_with("github_pat_")
    {
        Some("GitHub")
    } else if val.starts_with("AIza") && val.len() >= 20 {
        Some("GCP")
    } else if val.contains("DefaultEndpointsProtocol=") || val.contains("AccountKey=") {
        Some("Azure")
    } else if val.starts_with("xoxb-")
        || val.starts_with("xoxp-")
        || val.starts_with("xoxa-")
        || val.starts_with("xoxr-")
    {
        Some("Slack")
    } else {
        None
    }
}

fn is_valid_env_key(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
}

fn extract_quoted_args(line: &str, needle: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(pos) = rest.find(needle) {
        let after = &rest[pos + needle.len()..];
        let trimmed = after.trim_start();
        if let Some(q) = trimmed.chars().next().filter(|&c| c == '"' || c == '\'') {
            let inner = &trimmed[1..];
            if let Some(end) = inner.find(q) {
                let candidate = &inner[..end];
                if is_valid_env_key(candidate) {
                    out.push(candidate.to_string());
                }
            }
        }
        rest = after;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_parity_undeclared_required_env_and_optional_allowlist() {
        let mut idx = ConfigParityIndex::default();
        idx.ingest_manifest(".env.example", "DATABASE_URL=postgres://localhost/db\n");
        idx.ingest_source(
            "src/config.rs",
            r#"
            pub fn load() {
                let db = std::env::var("DATABASE_URL").unwrap();
                let missing = std::env::var("STRIPE_SECRET_KEY").expect("missing key");
                let opt = std::env::var("OPTIONAL_FLAG").ok();
                let rust_log = std::env::var("RUST_LOG").unwrap();
            }
            "#,
        );
        let findings = idx.evaluate(None);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule_id, "PARITY-ENV-01");
        assert!(findings[0].message.contains("STRIPE_SECRET_KEY"));
    }

    #[test]
    fn test_localhost_bind_only_flagged_with_container_manifest() {
        let mut idx = ConfigParityIndex::default();
        idx.ingest_source("src/server.rs", r#"TcpListener::bind("127.0.0.1:8080");"#);
        assert!(
            idx.evaluate(None).is_empty(),
            "No container manifest -> no false positive"
        );

        idx.ingest_manifest("Dockerfile", "FROM rust:1.80\nEXPOSE 8080\n");
        let findings = idx.evaluate(None);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule_id, "PARITY-BIND-01");
    }

    #[test]
    fn test_systemd_exec_start_prefix_and_quoted_paths_match_targets() {
        let mut idx = ConfigParityIndex::default();
        idx.ingest_manifest(
            "Cargo.toml",
            r#"
[package]
name = "tarkik"
version = "0.1.0"

[[bin]]
name = "tarkik-worker"
path = "src/worker.rs"
"#,
        );
        idx.ingest_manifest(
            "Dockerfile",
            "FROM debian:bookworm-slim\nCOPY target/release/tarkik-api /usr/local/bin/tarkik-api\nENTRYPOINT [\"/opt/app/bin/tarkik-entry\", \"--serve\"]\n",
        );
        idx.ingest_manifest(
            "deploy/tarkik.service",
            r#"
[Service]
ExecStart=-/opt/app/bin/tarkik --port 8080
"#,
        );
        idx.ingest_manifest(
            "deploy/quoted.service",
            r#"
[Service]
ExecStart=!!"/opt/my app/bin/tarkik-worker" --workers 4
"#,
        );
        idx.ingest_manifest(
            "deploy/docker-copy.service",
            r#"
[Service]
ExecStart=@+/usr/local/bin/tarkik-api
"#,
        );
        idx.ingest_manifest(
            "deploy/entrypoint.service",
            r#"
[Service]
ExecStart='C:\Program Files\App\tarkik-entry' --flag
"#,
        );

        let findings = idx.evaluate(None);
        assert!(
            findings.is_empty(),
            "Expected all ExecStart binaries to match declared targets, got: {findings:?}"
        );
    }

    #[test]
    fn test_systemd_exec_start_missing_or_mismatched_binary() {
        let mut idx = ConfigParityIndex::default();
        idx.ingest_manifest(
            "Cargo.toml",
            r#"
[package]
name = "tarkik"
version = "0.1.0"
"#,
        );
        idx.ingest_manifest(
            "deploy/bad.service",
            "[Service]\nExecStart=-/opt/app/bin/tarkik-old --port 8080\n",
        );

        let findings = idx.evaluate(None);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule_id, "PARITY-SVC-01");
        assert_eq!(findings[0].severity, ParitySeverity::Error);
        assert_eq!(findings[0].file_path, "deploy/bad.service");
        assert_eq!(findings[0].line, 2);
        assert!(findings[0].message.contains("tarkik-old"));
    }

    #[test]
    fn test_cross_cloud_credential_format_mismatches() {
        let mut idx = ConfigParityIndex::default();
        idx.ingest_manifest(
            ".env.prod",
            r#"
AZURE_BLOB_KEY=AKIAIOSFODNN7EXAMPLE
GCP_SERVICE_ACCOUNT_KEY=AKIA1234567890ABCDEF
AWS_ACCESS_KEY_ID=sk_live_51H8abcdef123456
AWS_SECRET_ACCESS_KEY=ghp_1234567890abcdef1234567890abcdef
AWS_VALID_KEY=AKIAIOSFODNN7REALKEY
AZURE_STORAGE_CONNECTION_STRING="DefaultEndpointsProtocol=https;AccountName=test;AccountKey=abc=="
"#,
        );

        let findings = idx.evaluate(None);
        assert_eq!(
            findings.len(),
            4,
            "Expected 4 mismatches, got: {findings:?}"
        );
        for f in &findings {
            assert_eq!(f.rule_id, "PARITY-CRED-01");
            assert_eq!(f.severity, ParitySeverity::Error);
        }
        assert!(findings[0].message.contains("AZURE_BLOB_KEY"));
        assert!(findings[0].message.contains("AWS"));
        assert!(findings[1].message.contains("GCP_SERVICE_ACCOUNT_KEY"));
        assert!(findings[2].message.contains("AWS_ACCESS_KEY_ID"));
        assert!(findings[2].message.contains("Stripe"));
        assert!(findings[3].message.contains("AWS_SECRET_ACCESS_KEY"));
        assert!(findings[3].message.contains("GitHub"));
    }
}
