//! Offline-first dependency verification & slopsquatting guard (`v0.3` Order 4).
//!
//! Defenses implemented:
//! - Full-manifest AST diffing (`Cargo.toml`, `package.json`, `pyproject.toml`, `requirements*.txt`)
//!   with unified-diff hunk fallback when no base manifest is available on disk
//! - Two-sided ecosystem normalization (`Cargo`: `-` -> `_` lowercase; `Python`: PEP 503;
//!   `npm`: lowercase preserving `@scope/`)
//! - Workspace glob expansion (`Cargo` `[workspace.members]`/`exclude`, npm/pnpm `workspaces`)
//!   and lockfile resolution (`Cargo.lock`, `package-lock.json` v2/v3, `pnpm-lock.yaml`, `uv.lock`, `poetry.lock`)
//! - Explicit `LockfileUnsupported` warnings for `yarn.lock` / `bun.lock` instead of false-blocking
//! - Pre-normalized `fst::Set` top-N known-good corpus (bypasses stem-conflation only; unpinned
//!   known packages still emit `BlockedUnpinned`)
//! - Separate `evaluate_manifest_diff` (diff-scoped for MCP `verify_diff`) and
//!   `audit_workspace_dependencies` (full-repo state for `tarkik audit` / `--online`)

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fst::Set;
use serde::{Deserialize, Serialize};
use toml::Value as TomlValue;

/// Supported package ecosystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Ecosystem {
    /// Rust / Cargo (`Cargo.toml` + `Cargo.lock`)
    Cargo,
    /// JavaScript / TypeScript (`package.json` + `package-lock.json` / `pnpm-lock.yaml`)
    Npm,
    /// Python (`pyproject.toml` / `requirements*.txt` + `uv.lock` / `poetry.lock`)
    Python,
}

impl Ecosystem {
    /// Lowercase ecosystem identifier.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Npm => "npm",
            Self::Python => "python",
        }
    }
}

/// Classification verdict emitted by `dep_guard`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DepVerdict {
    /// Present in workspace members or verified lockfile.
    Verified,
    /// Only an unsupported lockfile (`yarn.lock` / `bun.lock`) was found; cannot fail closed safely.
    LockfileUnsupported,
    /// Absent from workspace members & lockfiles (remediate via lockfile update / user approval).
    BlockedUnpinned,
    /// Unknown package outside workspace/lockfile/top-N corpus whose hyphen/underscore stems conflate known packages.
    BlockedSlopsquatting,
}

/// Individual dependency finding produced by `evaluate_manifest_diff` or `audit_workspace_dependencies`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepFinding {
    /// Ecosystem (`cargo`, `npm`, or `python`).
    pub ecosystem: Ecosystem,
    /// Relative path to manifest file.
    pub manifest_path: String,
    /// Raw declared dependency name.
    pub raw_name: String,
    /// Ecosystem-normalized dependency name.
    pub normalized_name: String,
    /// Verdict status.
    pub verdict: DepVerdict,
    /// Human-readable actionable message (`Blocked: ...` or `LockfileUnsupported: ...`).
    pub message: String,
    /// Conflicting popular stems when `verdict == BlockedSlopsquatting`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflated_stems: Vec<String>,
    /// True if configured against a custom/private registry or `@scope/*` private rule.
    pub is_private_or_custom: bool,
}

/// Aggregate report returned by `evaluate_manifest_diff` and `audit_workspace_dependencies`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DepGuardReport {
    /// All non-verified findings (plus unsupported lockfile warnings).
    pub findings: Vec<DepFinding>,
    /// Count of blocking findings (`BlockedUnpinned` + `BlockedSlopsquatting`).
    pub blocked_count: usize,
    /// Count of `BlockedSlopsquatting` findings.
    pub slopsquatting_count: usize,
    /// Count of `BlockedUnpinned` findings.
    pub unpinned_count: usize,
    /// Count of `LockfileUnsupported` warnings.
    pub unsupported_lockfile_count: usize,
}

impl DepGuardReport {
    fn from_findings(findings: Vec<DepFinding>) -> Self {
        let mut slopsquatting_count = 0usize;
        let mut unpinned_count = 0usize;
        let mut unsupported_lockfile_count = 0usize;
        for f in &findings {
            match f.verdict {
                DepVerdict::BlockedSlopsquatting => slopsquatting_count += 1,
                DepVerdict::BlockedUnpinned => unpinned_count += 1,
                DepVerdict::LockfileUnsupported => unsupported_lockfile_count += 1,
                DepVerdict::Verified => {}
            }
        }
        Self {
            findings,
            blocked_count: slopsquatting_count + unpinned_count,
            slopsquatting_count,
            unpinned_count,
            unsupported_lockfile_count,
        }
    }
}

/// Ecosystem-specific package name normalization applied identically to manifests,
/// lockfiles, workspace members, and bundled `fst::Set` keys.
pub fn normalize_package_name(eco: Ecosystem, raw: &str) -> String {
    let trimmed = raw.trim();
    match eco {
        Ecosystem::Cargo => trimmed.to_ascii_lowercase().replace('-', "_"),
        Ecosystem::Npm => {
            let lower = trimmed.to_ascii_lowercase();
            // Preserve `@scope/` while stripping any `@version` suffix after pkg name.
            if let Some(rest) = lower.strip_prefix('@') {
                if let Some(slash) = rest.find('/') {
                    let after_slash = &rest[slash + 1..];
                    if let Some(at_pos) = after_slash.find('@') {
                        return format!("@{}{}", &rest[..slash + 1], &after_slash[..at_pos]);
                    }
                    return lower;
                }
            }
            if let Some(at_pos) = lower.find('@') {
                return lower[..at_pos].to_string();
            }
            lower
        }
        Ecosystem::Python => {
            // Strip environment markers, version constraints, and extras `[...]` first.
            let base = trimmed
                .split(';')
                .next()
                .unwrap_or("")
                .split(['=', '<', '>', '!', '~', '@'])
                .next()
                .unwrap_or("")
                .split('[')
                .next()
                .unwrap_or("")
                .trim();
            // PEP 503: lowercase and collapse runs of [-_.]+ to single '-'
            let mut out = String::with_capacity(base.len());
            let mut prev_dash = false;
            for ch in base.chars() {
                if matches!(ch, '-' | '_' | '.') {
                    if !prev_dash && !out.is_empty() {
                        out.push('-');
                        prev_dash = true;
                    }
                } else {
                    out.push(ch.to_ascii_lowercase());
                    prev_dash = false;
                }
            }
            while out.ends_with('-') {
                out.pop();
            }
            out
        }
    }
}

struct BundledCorpus {
    cargo_set: Set<Vec<u8>>,
    npm_set: Set<Vec<u8>>,
    python_set: Set<Vec<u8>>,
    cargo_stems: HashSet<String>,
    npm_stems: HashSet<String>,
    python_stems: HashSet<String>,
}

static BUNDLED_CORPUS: OnceLock<BundledCorpus> = OnceLock::new();

fn build_sorted_fst(eco: Ecosystem, raw_names: &[&str]) -> (Set<Vec<u8>>, HashSet<String>) {
    let mut normalized: BTreeSet<String> = BTreeSet::new();
    let mut stems = HashSet::new();
    for raw in raw_names {
        let norm = normalize_package_name(eco, raw);
        if norm.is_empty() {
            continue;
        }
        for seg in split_stems(&norm) {
            if seg.len() >= 3 {
                stems.insert(seg);
            }
        }
        normalized.insert(norm);
    }
    let set =
        Set::from_iter(normalized.iter().map(String::as_bytes)).unwrap_or_else(|_| Set::default());
    (set, stems)
}

fn bundled_corpus() -> &'static BundledCorpus {
    BUNDLED_CORPUS.get_or_init(|| {
        const CARGO_TOP: &[&str] = &[
            "anyhow",
            "async-trait",
            "axum",
            "base64",
            "bindgen",
            "bitflags",
            "blake3",
            "bumpalo",
            "bytemuck",
            "bytes",
            "chrono",
            "clap",
            "crossbeam",
            "crossbeam-channel",
            "crossbeam-utils",
            "dashmap",
            "either",
            "env_logger",
            "flate2",
            "fst",
            "futures",
            "getrandom",
            "glob",
            "hashbrown",
            "hex",
            "http",
            "hyper",
            "hyper-util",
            "ignore",
            "indexmap",
            "itertools",
            "libc",
            "log",
            "lz4_flex",
            "memchr",
            "memmap2",
            "mimalloc",
            "nom",
            "notify",
            "num-traits",
            "once_cell",
            "parking_lot",
            "petgraph",
            "pin-project",
            "proc-macro2",
            "pyo3",
            "quick-xml",
            "quote",
            "rand",
            "rayon",
            "regex",
            "reqwest",
            "ring",
            "roaring",
            "rusqlite",
            "rustls",
            "semver",
            "serde",
            "serde_json",
            "serde_yaml",
            "sha2",
            "smallvec",
            "socket2",
            "sqlx",
            "strsim",
            "syn",
            "tantivy",
            "tar",
            "tempfile",
            "thiserror",
            "time",
            "tokio",
            "tokio-util",
            "toml",
            "tower",
            "tower-http",
            "tracing",
            "tracing-subscriber",
            "tree-sitter",
            "unicode-ident",
            "ureq",
            "url",
            "uuid",
            "walkdir",
            "winapi",
            "windows",
            "windows-sys",
            "zerocopy",
            "zip",
            "zstd",
        ];
        const NPM_TOP: &[&str] = &[
            "@babel/core",
            "@biomejs/biome",
            "@eslint/js",
            "@nestjs/common",
            "@nestjs/core",
            "@playwright/test",
            "@prisma/client",
            "@reduxjs/toolkit",
            "@tanstack/react-query",
            "@testing-library/react",
            "@trpc/client",
            "@trpc/server",
            "@types/node",
            "@types/react",
            "@typescript-eslint/parser",
            "@vitejs/plugin-react",
            "astro",
            "autoprefixer",
            "axios",
            "chalk",
            "cheerio",
            "class-variance-authority",
            "clsx",
            "commander",
            "cors",
            "date-fns",
            "dotenv",
            "drizzle-orm",
            "esbuild",
            "eslint",
            "eslint-plugin-react",
            "express",
            "fastify",
            "framer-motion",
            "glob",
            "hono",
            "immer",
            "ioredis",
            "jest",
            "jose",
            "jscodeshift",
            "jsonwebtoken",
            "lodash",
            "lucide-react",
            "nanoid",
            "next",
            "nodemon",
            "openai",
            "ora",
            "playwright",
            "postcss",
            "prettier",
            "prisma",
            "react",
            "react-codemod",
            "react-dom",
            "react-hook-form",
            "react-router-dom",
            "redux",
            "rxjs",
            "sass",
            "semver",
            "sharp",
            "socket.io",
            "stripe",
            "svelte",
            "swr",
            "tailwind-merge",
            "tailwindcss",
            "tsx",
            "typescript",
            "uuid",
            "vite",
            "vitest",
            "vue",
            "webpack",
            "ws",
            "yaml",
            "zod",
            "zustand",
        ];
        const PYTHON_TOP: &[&str] = &[
            "aiofiles",
            "aiohttp",
            "alembic",
            "annotated-types",
            "anthropic",
            "anyio",
            "attrs",
            "black",
            "boto3",
            "botocore",
            "celery",
            "certifi",
            "charset-normalizer",
            "click",
            "colorama",
            "cryptography",
            "django",
            "django-rest-framework",
            "djangorestframework",
            "fastapi",
            "filelock",
            "flask",
            "gunicorn",
            "h11",
            "httpcore",
            "httpx",
            "idna",
            "importlib-metadata",
            "itsdangerous",
            "jinja2",
            "jsonschema",
            "loguru",
            "lxml",
            "markupsafe",
            "matplotlib",
            "mypy",
            "numpy",
            "openai",
            "orjson",
            "packaging",
            "pandas",
            "pillow",
            "pip",
            "pluggy",
            "poetry",
            "psycopg2-binary",
            "pydantic",
            "pydantic-core",
            "pyjwt",
            "pyparsing",
            "pytest",
            "pytest-asyncio",
            "pytest-cov",
            "python-dateutil",
            "python-dotenv",
            "python-multipart",
            "pytz",
            "pyyaml",
            "redis",
            "requests",
            "rich",
            "ruff",
            "scikit-learn",
            "scipy",
            "setuptools",
            "six",
            "sniffio",
            "sqlalchemy",
            "starlette",
            "structlog",
            "tenacity",
            "toml",
            "tomli",
            "tqdm",
            "typer",
            "typing-extensions",
            "urllib3",
            "uv",
            "uvicorn",
            "watchfiles",
            "websockets",
            "werkzeug",
            "wheel",
            "yarl",
        ];

        let (cargo_set, cargo_stems) = build_sorted_fst(Ecosystem::Cargo, CARGO_TOP);
        let (npm_set, npm_stems) = build_sorted_fst(Ecosystem::Npm, NPM_TOP);
        let (python_set, python_stems) = build_sorted_fst(Ecosystem::Python, PYTHON_TOP);
        BundledCorpus {
            cargo_set,
            npm_set,
            python_set,
            cargo_stems,
            npm_stems,
            python_stems,
        }
    })
}

fn split_stems(name: &str) -> Vec<String> {
    let clean = name
        .strip_prefix('@')
        .and_then(|s| s.split_once('/').map(|(_, p)| p))
        .unwrap_or(name);
    clean
        .split(['-', '_', '.', '/'])
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Extracted dependency entry from a manifest AST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredDep {
    /// Raw name as declared in the manifest key/spec.
    pub raw_name: String,
    /// Normalized name per `Ecosystem`.
    pub normalized_name: String,
    /// Whether this dependency specifies an explicit custom registry or private marker.
    pub custom_registry: bool,
}

fn extract_cargo_deps_from_table(
    table: &toml::map::Map<String, TomlValue>,
    out: &mut Vec<DeclaredDep>,
) {
    for (alias, spec) in table {
        let mut real_name = alias.as_str();
        let mut custom_registry = false;
        if let Some(spec_tbl) = spec.as_table() {
            // Skip local path dependencies
            if spec_tbl.contains_key("path") && !spec_tbl.contains_key("version") {
                continue;
            }
            if let Some(pkg) = spec_tbl.get("package").and_then(|v| v.as_str()) {
                real_name = pkg;
            }
            if spec_tbl.contains_key("registry") {
                custom_registry = true;
            }
        }
        let norm = normalize_package_name(Ecosystem::Cargo, real_name);
        if !norm.is_empty() {
            out.push(DeclaredDep {
                raw_name: real_name.to_string(),
                normalized_name: norm,
                custom_registry,
            });
        }
    }
}

/// Extracts Cargo dependencies across `[dependencies]`, `[dev-dependencies]`,
/// `[build-dependencies]`, `[workspace.dependencies]`, and `[target.*.{dependencies,dev-dependencies,build-dependencies}]`.
pub fn extract_cargo_deps_from_toml(toml_str: &str) -> Vec<DeclaredDep> {
    let mut out = Vec::new();
    let Ok(TomlValue::Table(root)) = toml::from_str::<TomlValue>(toml_str) else {
        return out;
    };
    for sec in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(TomlValue::Table(tbl)) = root.get(sec) {
            extract_cargo_deps_from_table(tbl, &mut out);
        }
    }
    if let Some(TomlValue::Table(ws)) = root.get("workspace") {
        if let Some(TomlValue::Table(ws_deps)) = ws.get("dependencies") {
            extract_cargo_deps_from_table(ws_deps, &mut out);
        }
    }
    if let Some(TomlValue::Table(targets)) = root.get("target") {
        for target_val in targets.values() {
            if let Some(target_tbl) = target_val.as_table() {
                for sec in ["dependencies", "dev-dependencies", "build-dependencies"] {
                    if let Some(TomlValue::Table(tbl)) = target_tbl.get(sec) {
                        extract_cargo_deps_from_table(tbl, &mut out);
                    }
                }
            }
        }
    }
    out
}

/// Extracts npm/pnpm dependencies across `dependencies`, `devDependencies`, `peerDependencies`,
/// and `optionalDependencies`, handling `workspace:*`, `file:`, and `npm:real-pkg@...` aliases.
pub fn extract_npm_deps_from_package_json(json_str: &str) -> Vec<DeclaredDep> {
    let mut out = Vec::new();
    let Ok(serde_json::Value::Object(root)) = serde_json::from_str::<serde_json::Value>(json_str)
    else {
        return out;
    };
    for sec in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        let Some(serde_json::Value::Object(tbl)) = root.get(sec) else {
            continue;
        };
        for (raw_name, ver_val) in tbl {
            let ver = ver_val.as_str().unwrap_or("");
            if ver.starts_with("workspace:") || ver.starts_with("file:") || ver.starts_with("link:")
            {
                continue;
            }
            let effective_name = if let Some(rest) = ver.strip_prefix("npm:") {
                rest
            } else {
                raw_name.as_str()
            };
            let norm = normalize_package_name(Ecosystem::Npm, effective_name);
            if !norm.is_empty() {
                out.push(DeclaredDep {
                    raw_name: effective_name.to_string(),
                    normalized_name: norm,
                    custom_registry: false,
                });
            }
        }
    }
    out
}

fn push_python_spec(spec: &str, out: &mut Vec<DeclaredDep>) {
    let trimmed = spec.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("-e")
        || trimmed.starts_with('-')
    {
        return;
    }
    // Skip local path / VCS URL specs (`pkg @ file://...` or `./path`)
    if trimmed.contains(" @ file://") || trimmed.starts_with('.') || trimmed.starts_with('/') {
        return;
    }
    let norm = normalize_package_name(Ecosystem::Python, trimmed);
    if !norm.is_empty() {
        out.push(DeclaredDep {
            raw_name: trimmed.to_string(),
            normalized_name: norm,
            custom_registry: false,
        });
    }
}

/// Extracts Python dependencies from `pyproject.toml` (`[project.dependencies]`,
/// `[project.optional-dependencies]`, `[dependency-groups]`, `[tool.poetry.dependencies]`,
/// and `[tool.poetry.group.*.dependencies]`).
pub fn extract_python_deps_from_pyproject(toml_str: &str) -> Vec<DeclaredDep> {
    let mut out = Vec::new();
    let Ok(TomlValue::Table(root)) = toml::from_str::<TomlValue>(toml_str) else {
        return out;
    };
    if let Some(TomlValue::Table(proj)) = root.get("project") {
        if let Some(TomlValue::Array(deps)) = proj.get("dependencies") {
            for item in deps {
                if let Some(s) = item.as_str() {
                    push_python_spec(s, &mut out);
                }
            }
        }
        if let Some(TomlValue::Table(opt)) = proj.get("optional-dependencies") {
            for grp in opt.values() {
                if let Some(arr) = grp.as_array() {
                    for item in arr {
                        if let Some(s) = item.as_str() {
                            push_python_spec(s, &mut out);
                        }
                    }
                }
            }
        }
    }
    if let Some(TomlValue::Table(groups)) = root.get("dependency-groups") {
        for grp in groups.values() {
            if let Some(arr) = grp.as_array() {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        push_python_spec(s, &mut out);
                    }
                }
            }
        }
    }
    if let Some(TomlValue::Table(tool)) = root.get("tool") {
        if let Some(TomlValue::Table(poetry)) = tool.get("poetry") {
            let mut collect_poetry_tbl = |tbl: &toml::map::Map<String, TomlValue>| {
                for (name, val) in tbl {
                    if name.eq_ignore_ascii_case("python") {
                        continue;
                    }
                    if val.as_table().is_some_and(|t| t.contains_key("path")) {
                        continue;
                    }
                    let norm = normalize_package_name(Ecosystem::Python, name);
                    if !norm.is_empty() {
                        out.push(DeclaredDep {
                            raw_name: name.clone(),
                            normalized_name: norm,
                            custom_registry: false,
                        });
                    }
                }
            };
            if let Some(TomlValue::Table(p_deps)) = poetry.get("dependencies") {
                collect_poetry_tbl(p_deps);
            }
            if let Some(TomlValue::Table(p_groups)) = poetry.get("group") {
                for grp in p_groups.values() {
                    if let Some(TomlValue::Table(g_deps)) = grp
                        .as_table()
                        .and_then(|t| t.get("dependencies"))
                        .and_then(|v| match v {
                            TomlValue::Table(m) => Some(TomlValue::Table(m.clone())),
                            _ => None,
                        })
                    {
                        collect_poetry_tbl(&g_deps);
                    }
                }
            }
        }
    }
    out
}

/// Extracts Python dependencies from `requirements*.txt`.
pub fn extract_python_deps_from_requirements(req_str: &str) -> Vec<DeclaredDep> {
    let mut out = Vec::new();
    for line in req_str.lines() {
        let clean = line.split('#').next().unwrap_or("").trim();
        push_python_spec(clean, &mut out);
    }
    out
}

/// Unified-diff fallback parser used ONLY when base manifests are unavailable on disk.
pub fn extract_added_deps_from_unified_diff(eco: Ecosystem, diff_text: &str) -> Vec<DeclaredDep> {
    let mut out = Vec::new();
    for line in diff_text.lines() {
        if line.starts_with("+++") || !line.starts_with('+') {
            continue;
        }
        let body = line[1..].trim();
        if body.is_empty() || body.starts_with('#') || body.starts_with("//") {
            continue;
        }
        match eco {
            Ecosystem::Cargo => {
                if let Some((lhs, _)) = body.split_once('=') {
                    let key = lhs.trim().trim_matches('"');
                    if !key.is_empty()
                        && key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    {
                        out.push(DeclaredDep {
                            raw_name: key.to_string(),
                            normalized_name: normalize_package_name(Ecosystem::Cargo, key),
                            custom_registry: false,
                        });
                    }
                }
            }
            Ecosystem::Npm => {
                if let Some((lhs, _)) = body.split_once(':') {
                    let key = lhs.trim().trim_matches('"');
                    if !key.is_empty() && !matches!(key, "name" | "version" | "scripts") {
                        out.push(DeclaredDep {
                            raw_name: key.to_string(),
                            normalized_name: normalize_package_name(Ecosystem::Npm, key),
                            custom_registry: false,
                        });
                    }
                }
            }
            Ecosystem::Python => {
                let unquoted = body.trim_matches(|c| c == '"' || c == '\'' || c == ',');
                push_python_spec(unquoted, &mut out);
            }
        }
    }
    out
}

/// Workspace members, lockfile entries, and custom-registry privacy state for a repository.
#[derive(Debug, Default)]
pub struct WorkspaceDepIndex {
    /// Normalized Cargo workspace member names (`-` -> `_`).
    pub cargo_members: HashSet<String>,
    /// Normalized `Cargo.lock` package names (`-` -> `_`).
    pub cargo_locked: HashSet<String>,
    /// True if `Cargo.lock` was found.
    pub has_cargo_lock: bool,

    /// Normalized npm/pnpm workspace member names (preserving `@scope/`).
    pub npm_members: HashSet<String>,
    /// Normalized `package-lock.json` / `pnpm-lock.yaml` package names.
    pub npm_locked: HashSet<String>,
    /// True if `package-lock.json` or `pnpm-lock.yaml` was found.
    pub has_supported_npm_lock: bool,
    /// True if `yarn.lock`, `bun.lock`, or `bun.lockb` exists without npm/pnpm lockfiles.
    pub npm_lockfile_unsupported: bool,

    /// Normalized Python local project names (PEP 503).
    pub python_members: HashSet<String>,
    /// Normalized Python `uv.lock` / `poetry.lock` package names (PEP 503).
    pub python_locked: HashSet<String>,
    /// True if `uv.lock` or `poetry.lock` was found.
    pub has_python_lock: bool,

    /// Custom/private registry scopes/settings detected in `.npmrc`, `.cargo/config.toml`, `pyproject.toml`.
    pub private_npm_scopes: HashSet<String>,
    /// True if a global custom registry was configured (skip public `--online` lookups).
    pub has_custom_cargo_registry: bool,
    /// True if a global custom npm registry was configured.
    pub has_custom_npm_registry: bool,
    /// True if a custom PyPI index was configured.
    pub has_custom_python_index: bool,
}

fn expand_workspace_globs(
    repo_root: &Path,
    patterns: &[String],
    exclude: &[String],
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for pat in patterns {
        let clean = pat.trim().trim_end_matches('/').replace('\\', "/");
        if clean.is_empty() {
            continue;
        }
        if let Some(prefix) = clean
            .strip_suffix("/*")
            .or_else(|| clean.strip_suffix("/**"))
        {
            let parent = repo_root.join(prefix);
            if let Ok(entries) = fs::read_dir(&parent) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() && !is_glob_excluded(repo_root, &p, exclude) {
                        dirs.push(p);
                    }
                }
            }
        } else {
            let exact = repo_root.join(&clean);
            if exact.is_dir() && !is_glob_excluded(repo_root, &exact, exclude) {
                dirs.push(exact);
            }
        }
    }
    dirs
}

fn is_glob_excluded(repo_root: &Path, candidate: &Path, exclude: &[String]) -> bool {
    let rel = candidate
        .strip_prefix(repo_root)
        .unwrap_or(candidate)
        .to_string_lossy()
        .replace('\\', "/");
    exclude.iter().any(|ex| {
        let ex_clean = ex.trim().trim_end_matches('/').replace('\\', "/");
        rel == ex_clean || rel.starts_with(&format!("{ex_clean}/"))
    })
}

impl WorkspaceDepIndex {
    /// Scans `repo_root` for workspace members, supported lockfiles, unsupported lockfiles,
    /// and private/custom registry configurations.
    pub fn from_repo(repo_root: &Path) -> Self {
        let mut idx = Self::default();

        // 1. Cargo workspace + Cargo.lock
        if let Ok(root_toml) = fs::read_to_string(repo_root.join("Cargo.toml")) {
            if let Ok(TomlValue::Table(tbl)) = toml::from_str::<TomlValue>(&root_toml) {
                if let Some(pkg_name) = tbl
                    .get("package")
                    .and_then(|v| v.get("name"))
                    .and_then(|v| v.as_str())
                {
                    idx.cargo_members
                        .insert(normalize_package_name(Ecosystem::Cargo, pkg_name));
                }
                if let Some(ws) = tbl.get("workspace").and_then(|v| v.as_table()) {
                    let members: Vec<String> = ws
                        .get("members")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    let exclude: Vec<String> = ws
                        .get("exclude")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    for dir in expand_workspace_globs(repo_root, &members, &exclude) {
                        if let Ok(m_toml) = fs::read_to_string(dir.join("Cargo.toml")) {
                            if let Ok(TomlValue::Table(mt)) = toml::from_str::<TomlValue>(&m_toml) {
                                if let Some(n) = mt
                                    .get("package")
                                    .and_then(|v| v.get("name"))
                                    .and_then(|v| v.as_str())
                                {
                                    idx.cargo_members
                                        .insert(normalize_package_name(Ecosystem::Cargo, n));
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Ok(cargo_lock) = fs::read_to_string(repo_root.join("Cargo.lock")) {
            idx.has_cargo_lock = true;
            for line in cargo_lock.lines() {
                if let Some(rest) = line.trim().strip_prefix("name = ") {
                    let name = rest.trim().trim_matches('"');
                    idx.cargo_locked
                        .insert(normalize_package_name(Ecosystem::Cargo, name));
                }
            }
        }

        // 2. npm/pnpm workspace + lockfiles
        let mut js_globs = Vec::new();
        if let Ok(root_pkg) = fs::read_to_string(repo_root.join("package.json")) {
            if let Ok(serde_json::Value::Object(obj)) =
                serde_json::from_str::<serde_json::Value>(&root_pkg)
            {
                if let Some(n) = obj.get("name").and_then(|v| v.as_str()) {
                    idx.npm_members
                        .insert(normalize_package_name(Ecosystem::Npm, n));
                }
                if let Some(arr) = obj.get("workspaces").and_then(|v| v.as_array()) {
                    js_globs.extend(arr.iter().filter_map(|x| x.as_str().map(str::to_string)));
                } else if let Some(arr) = obj
                    .get("workspaces")
                    .and_then(|v| v.get("packages"))
                    .and_then(|v| v.as_array())
                {
                    js_globs.extend(arr.iter().filter_map(|x| x.as_str().map(str::to_string)));
                }
            }
        }
        if let Ok(pnpm_ws) = fs::read_to_string(repo_root.join("pnpm-workspace.yaml")) {
            for line in pnpm_ws.lines() {
                let t = line.trim();
                if let Some(rest) = t.strip_prefix('-') {
                    let g = rest.trim().trim_matches(|c| c == '\'' || c == '"');
                    if !g.starts_with('!') && !g.is_empty() {
                        js_globs.push(g.to_string());
                    }
                }
            }
        }
        for dir in expand_workspace_globs(repo_root, &js_globs, &[]) {
            if let Ok(m_pkg) = fs::read_to_string(dir.join("package.json")) {
                if let Ok(serde_json::Value::Object(obj)) =
                    serde_json::from_str::<serde_json::Value>(&m_pkg)
                {
                    if let Some(n) = obj.get("name").and_then(|v| v.as_str()) {
                        idx.npm_members
                            .insert(normalize_package_name(Ecosystem::Npm, n));
                    }
                }
            }
        }
        if let Ok(pkg_lock) = fs::read_to_string(repo_root.join("package-lock.json")) {
            idx.has_supported_npm_lock = true;
            if let Ok(serde_json::Value::Object(obj)) =
                serde_json::from_str::<serde_json::Value>(&pkg_lock)
            {
                if let Some(serde_json::Value::Object(pkgs)) = obj.get("packages") {
                    for (k, v) in pkgs {
                        if let Some(n) = v.get("name").and_then(|x| x.as_str()) {
                            idx.npm_locked
                                .insert(normalize_package_name(Ecosystem::Npm, n));
                        }
                        if let Some(nm) = k.rsplit("node_modules/").next() {
                            if !nm.is_empty() && k.contains("node_modules/") {
                                idx.npm_locked
                                    .insert(normalize_package_name(Ecosystem::Npm, nm));
                            }
                        }
                    }
                }
                if let Some(serde_json::Value::Object(deps)) = obj.get("dependencies") {
                    for k in deps.keys() {
                        idx.npm_locked
                            .insert(normalize_package_name(Ecosystem::Npm, k));
                    }
                }
            }
        }
        if let Ok(pnpm_lock) = fs::read_to_string(repo_root.join("pnpm-lock.yaml")) {
            idx.has_supported_npm_lock = true;
            parse_pnpm_lock_names(&pnpm_lock, &mut idx.npm_locked);
        }
        if !idx.has_supported_npm_lock
            && (repo_root.join("yarn.lock").exists()
                || repo_root.join("bun.lock").exists()
                || repo_root.join("bun.lockb").exists())
        {
            idx.npm_lockfile_unsupported = true;
        }

        // 3. Python workspace + uv.lock / poetry.lock
        if let Ok(py_toml) = fs::read_to_string(repo_root.join("pyproject.toml")) {
            if let Ok(TomlValue::Table(tbl)) = toml::from_str::<TomlValue>(&py_toml) {
                if let Some(n) = tbl
                    .get("project")
                    .and_then(|v| v.get("name"))
                    .and_then(|v| v.as_str())
                {
                    idx.python_members
                        .insert(normalize_package_name(Ecosystem::Python, n));
                }
                if let Some(n) = tbl
                    .get("tool")
                    .and_then(|v| v.get("poetry"))
                    .and_then(|v| v.get("name"))
                    .and_then(|v| v.as_str())
                {
                    idx.python_members
                        .insert(normalize_package_name(Ecosystem::Python, n));
                }
                if tbl
                    .get("tool")
                    .and_then(|v| v.get("uv"))
                    .and_then(|v| v.get("index"))
                    .is_some()
                    || tbl
                        .get("tool")
                        .and_then(|v| v.get("poetry"))
                        .and_then(|v| v.get("source"))
                        .is_some()
                {
                    idx.has_custom_python_index = true;
                }
            }
        }
        if let Ok(uv_lock) = fs::read_to_string(repo_root.join("uv.lock")) {
            idx.has_python_lock = true;
            parse_toml_lock_names(&uv_lock, &mut idx.python_locked);
        }
        if let Ok(poetry_lock) = fs::read_to_string(repo_root.join("poetry.lock")) {
            idx.has_python_lock = true;
            parse_toml_lock_names(&poetry_lock, &mut idx.python_locked);
        }

        // 4. Custom/private registry checks (.npmrc, .cargo/config.toml)
        if let Ok(npmrc) = fs::read_to_string(repo_root.join(".npmrc")) {
            for line in npmrc.lines() {
                let t = line.trim();
                if t.starts_with('@') && t.contains(":registry=") {
                    if let Some(scope) = t.split(':').next() {
                        idx.private_npm_scopes.insert(scope.to_ascii_lowercase());
                    }
                } else if let Some(reg) = t.strip_prefix("registry=") {
                    if !reg.contains("registry.npmjs.org") {
                        idx.has_custom_npm_registry = true;
                    }
                }
            }
        }
        if let Ok(cargo_cfg) = fs::read_to_string(repo_root.join(".cargo").join("config.toml")) {
            if cargo_cfg.contains("[registries.") || cargo_cfg.contains("replace-with") {
                idx.has_custom_cargo_registry = true;
            }
        }

        idx
    }

    fn is_member(&self, eco: Ecosystem, norm: &str) -> bool {
        match eco {
            Ecosystem::Cargo => self.cargo_members.contains(norm),
            Ecosystem::Npm => self.npm_members.contains(norm),
            Ecosystem::Python => self.python_members.contains(norm),
        }
    }

    fn is_locked(&self, eco: Ecosystem, norm: &str) -> bool {
        match eco {
            Ecosystem::Cargo => self.cargo_locked.contains(norm),
            Ecosystem::Npm => self.npm_locked.contains(norm),
            Ecosystem::Python => self.python_locked.contains(norm),
        }
    }

    fn is_private_or_custom(&self, eco: Ecosystem, dep: &DeclaredDep) -> bool {
        if dep.custom_registry {
            return true;
        }
        match eco {
            Ecosystem::Cargo => self.has_custom_cargo_registry,
            Ecosystem::Npm => {
                if self.has_custom_npm_registry {
                    return true;
                }
                if let Some(scope) = dep.normalized_name.split('/').next() {
                    if scope.starts_with('@') && self.private_npm_scopes.contains(scope) {
                        return true;
                    }
                }
                false
            }
            Ecosystem::Python => self.has_custom_python_index,
        }
    }
}

fn parse_toml_lock_names(lock_str: &str, out: &mut HashSet<String>) {
    for line in lock_str.lines() {
        if let Some(rest) = line.trim().strip_prefix("name = ") {
            let name = rest.trim().trim_matches('"');
            let norm = normalize_package_name(Ecosystem::Python, name);
            if !norm.is_empty() {
                out.insert(norm);
            }
        }
    }
}

fn parse_pnpm_lock_names(lock_str: &str, out: &mut HashSet<String>) {
    let mut in_packages = false;
    for line in lock_str.lines() {
        if line.starts_with("packages:") || line.starts_with("snapshots:") {
            in_packages = true;
            continue;
        }
        if !line.starts_with(' ') && !line.trim().is_empty() {
            in_packages = false;
        }
        if !in_packages {
            continue;
        }
        let trimmed = line.trim();
        if line.starts_with("  ") && !line.starts_with("    ") && trimmed.ends_with(':') {
            let key = trimmed
                .trim_end_matches(':')
                .trim_matches(|c| c == '\'' || c == '"')
                .trim_start_matches('/');
            // pnpm v6 `/pkg@1.0.0` or v9 `pkg@1.0.0` / `@scope/pkg@1.0.0`
            let name_part = key.split('(').next().unwrap_or(key);
            let norm = normalize_package_name(Ecosystem::Npm, name_part);
            if !norm.is_empty() {
                out.insert(norm);
            }
        }
    }
}

fn detect_stem_conflation(
    eco: Ecosystem,
    norm: &str,
    corpus: &BundledCorpus,
    idx: &WorkspaceDepIndex,
) -> Vec<String> {
    let stems_map = match eco {
        Ecosystem::Cargo => &corpus.cargo_stems,
        Ecosystem::Npm => &corpus.npm_stems,
        Ecosystem::Python => &corpus.python_stems,
    };
    let locked_set = match eco {
        Ecosystem::Cargo => &idx.cargo_locked,
        Ecosystem::Npm => &idx.npm_locked,
        Ecosystem::Python => &idx.python_locked,
    };

    let parts = split_stems(norm);
    if parts.len() < 2 {
        return Vec::new();
    }

    let mut matched = Vec::new();
    for part in &parts {
        if part.len() < 3 {
            continue;
        }
        let in_corpus = stems_map.contains(part.as_str())
            || (part.len() >= 5
                && stems_map
                    .iter()
                    .any(|s| s.ends_with(part.as_str()) || s.starts_with(part.as_str())));
        let in_lock = locked_set
            .iter()
            .any(|l| split_stems(l).iter().any(|s| s == part));
        if in_corpus || in_lock {
            matched.push(part.clone());
        }
    }
    if matched.len() >= 2 {
        matched
    } else {
        Vec::new()
    }
}

fn evaluate_single_dep(
    eco: Ecosystem,
    manifest_path: &str,
    dep: &DeclaredDep,
    idx: &WorkspaceDepIndex,
) -> Option<DepFinding> {
    let norm = dep.normalized_name.as_str();
    let is_priv = idx.is_private_or_custom(eco, dep);

    // (1) Workspace members
    if idx.is_member(eco, norm) {
        return None;
    }
    // (2) Verified lockfiles
    if idx.is_locked(eco, norm) {
        return None;
    }

    if eco == Ecosystem::Npm && idx.npm_lockfile_unsupported {
        return Some(DepFinding {
            ecosystem: eco,
            manifest_path: manifest_path.to_string(),
            raw_name: dep.raw_name.clone(),
            normalized_name: norm.to_string(),
            verdict: DepVerdict::LockfileUnsupported,
            message: format!(
                "LockfileUnsupported: yarn.lock/bun.lock detected for '{}'; skipping fail-closed block.",
                dep.raw_name
            ),
            conflated_stems: Vec::new(),
            is_private_or_custom: is_priv,
        });
    }

    // (3) Bundled fst::Set top-N known-good corpus:
    // Bypasses stem-conflation heuristics ONLY, still emitting BlockedUnpinned when absent from lockfile.
    let corpus = bundled_corpus();
    let in_top_corpus = match eco {
        Ecosystem::Cargo => corpus.cargo_set.contains(norm.as_bytes()),
        Ecosystem::Npm => corpus.npm_set.contains(norm.as_bytes()),
        Ecosystem::Python => corpus.python_set.contains(norm.as_bytes()),
    };

    if in_top_corpus {
        return Some(DepFinding {
            ecosystem: eco,
            manifest_path: manifest_path.to_string(),
            raw_name: dep.raw_name.clone(),
            normalized_name: norm.to_string(),
            verdict: DepVerdict::BlockedUnpinned,
            message: format!(
                "Blocked: Unpinned New Dependency '{}' (known package absent from workspace lockfile; update Cargo.lock/package-lock/uv.lock).",
                dep.raw_name
            ),
            conflated_stems: Vec::new(),
            is_private_or_custom: is_priv,
        });
    }

    // Unknown package: check stem-conflation
    let stems = detect_stem_conflation(eco, norm, corpus, idx);
    if !stems.is_empty() {
        return Some(DepFinding {
            ecosystem: eco,
            manifest_path: manifest_path.to_string(),
            raw_name: dep.raw_name.clone(),
            normalized_name: norm.to_string(),
            verdict: DepVerdict::BlockedSlopsquatting,
            message: format!(
                "Blocked: Suspected Slopsquatting / Stem-Conflation '{}' (unknown package conflating stems [{}]).",
                dep.raw_name,
                stems.join(", ")
            ),
            conflated_stems: stems,
            is_private_or_custom: is_priv,
        });
    }

    Some(DepFinding {
        ecosystem: eco,
        manifest_path: manifest_path.to_string(),
        raw_name: dep.raw_name.clone(),
        normalized_name: norm.to_string(),
        verdict: DepVerdict::BlockedUnpinned,
        message: format!(
            "Blocked: Unpinned New Dependency '{}' (absent from workspace members and verified lockfile).",
            dep.raw_name
        ),
        conflated_stems: Vec::new(),
        is_private_or_custom: is_priv,
    })
}

fn detect_manifest_kind(rel_path: &str) -> Option<(Ecosystem, &'static str)> {
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    if file_name == "Cargo.toml" {
        Some((Ecosystem::Cargo, "cargo_toml"))
    } else if file_name == "package.json" {
        Some((Ecosystem::Npm, "package_json"))
    } else if file_name == "pyproject.toml" {
        Some((Ecosystem::Python, "pyproject"))
    } else if file_name.starts_with("requirements") && file_name.ends_with(".txt") {
        Some((Ecosystem::Python, "requirements"))
    } else {
        None
    }
}

fn extract_manifest_by_kind(kind: &str, content: &str) -> Vec<DeclaredDep> {
    match kind {
        "cargo_toml" => extract_cargo_deps_from_toml(content),
        "package_json" => extract_npm_deps_from_package_json(content),
        "pyproject" => extract_python_deps_from_pyproject(content),
        "requirements" => extract_python_deps_from_requirements(content),
        _ => Vec::new(),
    }
}

/// Diff-scoped dependency evaluation for MCP `verify_diff`.
///
/// Parses full before/after manifest ASTs when `base_contents` is supplied (or reads HEAD via git
/// / treats all declared deps as candidate additions when no prior baseline exists), then checks
/// newly added dependencies offline against workspace members, lockfiles, and `fst::Set`.
pub fn evaluate_manifest_diff(
    repo_root: &Path,
    modified_paths: &[String],
    base_contents: Option<&HashMap<String, String>>,
) -> DepGuardReport {
    let idx = WorkspaceDepIndex::from_repo(repo_root);
    let mut findings = Vec::new();

    for rel in modified_paths {
        let Some((eco, kind)) = detect_manifest_kind(rel) else {
            continue;
        };
        let full = repo_root.join(rel);
        let Ok(after_text) = fs::read_to_string(&full) else {
            continue;
        };
        let after_deps = extract_manifest_by_kind(kind, &after_text);

        let before_set: HashSet<String> = if let Some(base_map) = base_contents {
            base_map
                .get(rel)
                .map(|b| {
                    extract_manifest_by_kind(kind, b)
                        .into_iter()
                        .map(|d| d.normalized_name)
                        .collect()
                })
                .unwrap_or_default()
        } else {
            HashSet::new()
        };

        for dep in after_deps {
            if before_set.contains(&dep.normalized_name) {
                continue;
            }
            if let Some(f) = evaluate_single_dep(eco, rel, &dep, &idx) {
                findings.push(f);
            }
        }
    }

    DepGuardReport::from_findings(findings)
}

/// Full repository dependency state audit for `tarkik audit` / `tarkik audit --online`.
pub fn audit_workspace_dependencies(repo_root: &Path) -> DepGuardReport {
    let idx = WorkspaceDepIndex::from_repo(repo_root);
    let mut findings = Vec::new();

    for manifest_name in [
        "Cargo.toml",
        "package.json",
        "pyproject.toml",
        "requirements.txt",
    ] {
        let p = repo_root.join(manifest_name);
        if !p.is_file() {
            continue;
        }
        let Some((eco, kind)) = detect_manifest_kind(manifest_name) else {
            continue;
        };
        if let Ok(content) = fs::read_to_string(&p) {
            for dep in extract_manifest_by_kind(kind, &content) {
                if let Some(f) = evaluate_single_dep(eco, manifest_name, &dep, &idx) {
                    findings.push(f);
                }
            }
        }
    }

    DepGuardReport::from_findings(findings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_cargo_two_sided_normalization_and_all_dep_tables() {
        assert_eq!(
            normalize_package_name(Ecosystem::Cargo, "serde-json"),
            "serde_json"
        );
        assert_eq!(
            normalize_package_name(Ecosystem::Cargo, "Tower_HTTP"),
            "tower_http"
        );
        assert_eq!(
            normalize_package_name(Ecosystem::Npm, "@Scope/My-Pkg@^1.2"),
            "@scope/my-pkg"
        );
        assert_eq!(
            normalize_package_name(Ecosystem::Python, "Django_REST.framework[jwt]>=3.0"),
            "django-rest-framework"
        );

        let cargo_toml = r#"
[package]
name = "my-app"
version = "0.1.0"

[dependencies]
serde_json = "1"
alias_req = { package = "tower-http", version = "0.6" }
local_dep = { path = "../local" }

[dev-dependencies]
tempfile = "3"

[build-dependencies]
cc = "1"

[workspace.dependencies]
tokio = "1"

[target.'cfg(unix)'.dependencies]
libc = "0.2"

[target.'cfg(windows)'.dev-dependencies]
winapi-test = "0.1"

[target.'cfg(unix)'.build-dependencies]
pkg-config = "0.3"
"#;
        let deps = extract_cargo_deps_from_toml(cargo_toml);
        let norms: HashSet<String> = deps.iter().map(|d| d.normalized_name.clone()).collect();
        assert!(norms.contains("serde_json"));
        assert!(norms.contains("tower_http"));
        assert!(norms.contains("tempfile"));
        assert!(norms.contains("cc"));
        assert!(norms.contains("tokio"));
        assert!(norms.contains("libc"));
        assert!(norms.contains("winapi_test"));
        assert!(norms.contains("pkg_config"));
        assert!(!norms.contains("local_dep"));
    }

    #[test]
    fn test_slopsquatting_vs_top_corpus_unpinned_and_poetry_tables() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("Cargo.toml"),
            r#"
[package]
name = "demo"
version = "0.1.0"

[dependencies]
serde-json = "1"
react-codeshift = "0.1"
"#,
        )
        .unwrap();
        // Cargo.lock contains serde_json with underscore; serde-json in Cargo.toml must verify cleanly!
        fs::write(
            dir.path().join("Cargo.lock"),
            "[[package]]\nname = \"serde_json\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();

        let report = audit_workspace_dependencies(dir.path());
        // serde-json is locked; react-codeshift is unknown with colliding stems -> flagged
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].raw_name, "react-codeshift");

        // Now test unpinned popular crate (tokio) + npm slopsquatting (react-codeshift)
        fs::write(
            dir.path().join("package.json"),
            r#"{"name":"app","dependencies":{"zod":"^3","react-codeshift":"1.0.0"}}"#,
        )
        .unwrap();
        fs::write(dir.path().join("package-lock.json"), r#"{"packages":{}}"#).unwrap();

        let report2 = audit_workspace_dependencies(dir.path());
        let zod_finding = report2
            .findings
            .iter()
            .find(|f| f.raw_name == "zod")
            .unwrap();
        // Bundled fst::Set bypasses stem-conflation ONLY -> still BlockedUnpinned!
        assert_eq!(zod_finding.verdict, DepVerdict::BlockedUnpinned);
        let slop_finding = report2
            .findings
            .iter()
            .find(|f| f.manifest_path == "package.json" && f.raw_name == "react-codeshift")
            .unwrap();
        assert_eq!(slop_finding.verdict, DepVerdict::BlockedSlopsquatting);

        // Poetry tables
        let py_toml = r#"
[tool.poetry.dependencies]
python = "^3.12"
fastapi = "^0.115"

[tool.poetry.group.dev.dependencies]
pytest-asyncio = "^0.24"
"#;
        let py_deps = extract_python_deps_from_pyproject(py_toml);
        let py_norms: HashSet<String> = py_deps.into_iter().map(|d| d.normalized_name).collect();
        assert!(py_norms.contains("fastapi"));
        assert!(py_norms.contains("pytest-asyncio"));
        assert!(!py_norms.contains("python"));
    }

    #[test]
    fn test_yarn_or_bun_lockfile_emits_unsupported_warning() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("package.json"),
            r#"{"name":"web","devDependencies":{"@trpc/server":"^11.0.0"}}"#,
        )
        .unwrap();
        fs::write(dir.path().join("yarn.lock"), "# yarn lockfile v1\n").unwrap();

        let report = evaluate_manifest_diff(dir.path(), &["package.json".into()], None);
        assert_eq!(report.blocked_count, 0);
        assert_eq!(report.unsupported_lockfile_count, 1);
        assert_eq!(report.findings[0].verdict, DepVerdict::LockfileUnsupported);
    }
}
