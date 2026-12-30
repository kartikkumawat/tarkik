//! `tsconfig.json` / `jsconfig.json` path alias and module specifier resolution.
//!
//! Parses `compilerOptions.baseUrl`, `compilerOptions.paths`, and local/package `extends` chains
//! (JSONC comments and trailing commas supported) with zero new dependencies.
//! All resolved targets are strictly constrained to repository-relative paths.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

/// Known JS/TS module extensions probed in deterministic order.
pub const JS_MODULE_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs", "d.ts", "d.mts", "d.cts",
];

const MAX_EXTENDS_DEPTH: usize = 16;

/// How a module specifier was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionSource {
    /// Relative `./` or `../` specifier.
    Relative,
    /// `compilerOptions.paths` alias rule.
    PathAlias,
    /// `compilerOptions.baseUrl` fallback.
    BaseUrl,
}

/// Why a non-external module specifier could not be resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedReason {
    /// No matching source or declaration file exists in the indexed repository.
    MissingFile,
    /// Malformed configuration or skipped inheritance chain prevented resolution.
    InvalidConfiguration,
    /// Path escaped the repository root or used an absolute/drive/UNC prefix.
    OutsideRepository,
}

/// Structured outcome of resolving a JS/TS module specifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleResolution {
    /// Resolved to a repository-relative path.
    Resolved {
        /// Actual repository-relative path from the known-path index.
        path: String,
        /// Mechanism that produced the match.
        source: ResolutionSource,
    },
    /// Bare package specifier (or `#` subpath import) not matched by any local alias.
    External {
        /// Cleaned specifier string.
        specifier: String,
    },
    /// Local or aliased specifier could not be resolved to an indexed file.
    Unresolved {
        /// Specific failure reason.
        reason: UnresolvedReason,
    },
}

/// A single `compilerOptions.paths` mapping rule.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PathAliasRule {
    /// Text before `*` (or the entire pattern if `suffix` is `None`).
    prefix: String,
    /// Text after `*` when the pattern is a wildcard rule.
    suffix: Option<String>,
    /// Target templates already normalized relative to the repository root.
    targets: Vec<String>,
}

impl PathAliasRule {
    fn parse(pattern: &str, targets: Vec<String>) -> Option<Self> {
        let star_count = pattern.chars().filter(|&c| c == '*').count();
        if star_count > 1 {
            return None;
        }
        let (prefix, suffix) = match pattern.split_once('*') {
            Some((pre, suf)) => (pre.to_string(), Some(suf.to_string())),
            None => (pattern.to_string(), None),
        };
        Some(Self {
            prefix,
            suffix,
            targets,
        })
    }

    fn match_specifier(&self, specifier: &str) -> Option<String> {
        match &self.suffix {
            None => (specifier == self.prefix).then(String::new),
            Some(suffix) => {
                let rest = specifier.strip_prefix(&self.prefix)?;
                let wildcard = rest.strip_suffix(suffix)?;
                Some(wildcard.to_string())
            }
        }
    }

    fn expand_targets(&self, wildcard: &str) -> (Vec<String>, bool) {
        let mut out = Vec::new();
        let mut saw_outside_repo = false;
        for tpl in &self.targets {
            let expanded = if self.suffix.is_some() {
                let star_count = tpl.chars().filter(|&c| c == '*').count();
                if star_count > 1 {
                    continue;
                }
                match tpl.split_once('*') {
                    Some((pre, suf)) => format!("{pre}{wildcard}{suf}"),
                    None => tpl.clone(),
                }
            } else {
                tpl.clone()
            };
            match normalize_repo_rel_path(&expanded) {
                Some(norm) => out.push(norm),
                None => saw_outside_repo = true,
            }
        }
        (out, saw_outside_repo)
    }
}

/// Repository-level JS/TS module path alias configuration loaded from `tsconfig.json` /
/// `jsconfig.json`.
#[derive(Debug, Clone, Default)]
pub struct JsPathAliasConfig {
    /// Normalized repo-relative `baseUrl` (e.g. `""` for repo root, `"src"` for `./src`).
    base_url: Option<String>,
    /// Ordered rules: exact matches first, then longest wildcard prefix.
    rules: Vec<PathAliasRule>,
    /// Non-fatal diagnostics (malformed JSONC, unresolved `extends`, cycles).
    diagnostics: Vec<String>,
}

impl JsPathAliasConfig {
    /// Loads `tsconfig.json` (falling back to `jsconfig.json`) from `repo_root`.
    /// Returns an empty config when neither file exists.
    pub fn load(repo_root: &Path) -> Self {
        let candidate = ["tsconfig.json", "jsconfig.json"]
            .into_iter()
            .map(|name| repo_root.join(name))
            .find(|p| p.is_file());
        let Some(config_path) = candidate else {
            return Self::default();
        };
        let mut out = Self::default();
        let mut visited = HashSet::new();
        out.load_recursive(repo_root, &config_path, 0, &mut visited);
        out.rules.sort_by(|a, b| {
            let a_exact = a.suffix.is_none();
            let b_exact = b.suffix.is_none();
            b_exact
                .cmp(&a_exact)
                .then_with(|| b.prefix.len().cmp(&a.prefix.len()))
                .then_with(|| a.prefix.cmp(&b.prefix))
        });
        out
    }

    /// Returns `true` when at least one `paths` rule or `baseUrl` is configured.
    pub fn is_empty(&self) -> bool {
        self.base_url.is_none() && self.rules.is_empty()
    }

    /// Non-fatal configuration diagnostics collected while loading configs and `extends`.
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    fn load_recursive(
        &mut self,
        repo_root: &Path,
        config_path: &Path,
        depth: usize,
        visited: &mut HashSet<PathBuf>,
    ) {
        if depth > MAX_EXTENDS_DEPTH {
            self.diagnostics.push(format!(
                "tsconfig extends depth limit ({MAX_EXTENDS_DEPTH}) exceeded at {}",
                config_path.display()
            ));
            return;
        }
        let canon = config_path
            .canonicalize()
            .unwrap_or_else(|_| config_path.to_path_buf());
        if !visited.insert(canon) {
            self.diagnostics.push(format!(
                "tsconfig extends cycle detected at {}",
                config_path.display()
            ));
            return;
        }
        let Ok(raw) = std::fs::read_to_string(config_path) else {
            self.diagnostics.push(format!(
                "unable to read tsconfig file {}",
                config_path.display()
            ));
            return;
        };
        let stripped = strip_jsonc_comments_and_trailing_commas(&raw);
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&stripped) else {
            self.diagnostics.push(format!(
                "malformed JSONC in tsconfig file {}",
                config_path.display()
            ));
            return;
        };

        let config_dir = config_path.parent().unwrap_or(repo_root);
        let config_dir_rel = relative_posix_within(repo_root, config_dir).unwrap_or_default();

        // Child config values take precedence over `extends`, so load parent first.
        if let Some(extends_val) = json.get("extends") {
            let extends_list: Vec<&str> = match extends_val {
                serde_json::Value::String(s) => vec![s.as_str()],
                serde_json::Value::Array(arr) => arr.iter().filter_map(|v| v.as_str()).collect(),
                _ => Vec::new(),
            };
            for ext in extends_list {
                match resolve_extends_path(repo_root, config_dir, ext) {
                    Some(parent_path) => {
                        self.load_recursive(repo_root, &parent_path, depth + 1, visited);
                    }
                    None => {
                        self.diagnostics.push(format!(
                            "unresolved tsconfig extends '{ext}' from {}",
                            config_path.display()
                        ));
                    }
                }
            }
        }

        let Some(opts) = json.get("compilerOptions").and_then(|v| v.as_object()) else {
            return;
        };

        // Resolve `baseUrl` relative to this config file's directory.
        let local_base = opts
            .get("baseUrl")
            .and_then(|v| v.as_str())
            .and_then(|b| join_repo_rel(&config_dir_rel, b));
        if let Some(ref b) = local_base {
            self.base_url = Some(b.clone());
        }
        let effective_base = local_base
            .or_else(|| self.base_url.clone())
            .unwrap_or(config_dir_rel);

        if let Some(paths_obj) = opts.get("paths").and_then(|v| v.as_object()) {
            for (pattern, targets_val) in paths_obj {
                let Some(arr) = targets_val.as_array() else {
                    self.diagnostics
                        .push(format!("invalid paths entry for pattern '{pattern}'"));
                    continue;
                };
                let mut targets = Vec::new();
                for v in arr {
                    if let Some(t) = v.as_str() {
                        match join_repo_rel(&effective_base, t) {
                            Some(norm) => targets.push(norm),
                            None => self.diagnostics.push(format!(
                                "paths target '{t}' for '{pattern}' escapes repository root"
                            )),
                        }
                    }
                }
                if targets.is_empty() {
                    continue;
                }
                let Some(rule) = PathAliasRule::parse(pattern, targets) else {
                    self.diagnostics.push(format!(
                        "unsupported paths pattern '{pattern}' (multiple wildcards)"
                    ));
                    continue;
                };
                // Replace any inherited rule with the exact same pattern.
                self.rules
                    .retain(|r| !(r.prefix == rule.prefix && r.suffix == rule.suffix));
                self.rules.push(rule);
            }
        }
    }

    /// Expands a non-relative JS/TS module specifier into normalized repo-relative candidate
    /// paths using `paths` rules (first) and `baseUrl` (fallback).
    pub fn expand_specifier_candidates(&self, specifier: &str) -> Vec<String> {
        let clean = strip_specifier_query_hash(specifier);
        if clean.is_empty()
            || clean.starts_with("./")
            || clean.starts_with("../")
            || clean.starts_with('#')
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        for rule in &self.rules {
            if let Some(wildcard) = rule.match_specifier(clean) {
                let (cands, _) = rule.expand_targets(&wildcard);
                for cand in cands {
                    if !out.contains(&cand) {
                        out.push(cand);
                    }
                }
            }
        }
        if let Some(ref base) = self.base_url {
            if let Some(cand) = join_repo_rel(base, clean) {
                if !out.contains(&cand) {
                    out.push(cand);
                }
            }
        }
        out
    }

    /// Resolves a JS/TS module specifier into a structured [`ModuleResolution`] outcome.
    pub fn resolve(
        &self,
        from_rel: &str,
        specifier: &str,
        known_norm_paths: &HashMap<String, String>,
    ) -> ModuleResolution {
        let clean = strip_specifier_query_hash(specifier);
        if clean.is_empty() {
            return ModuleResolution::Unresolved {
                reason: UnresolvedReason::MissingFile,
            };
        }
        if has_windows_drive_or_unc_or_root(clean) {
            return ModuleResolution::Unresolved {
                reason: UnresolvedReason::OutsideRepository,
            };
        }
        if clean.starts_with('#') {
            return ModuleResolution::External {
                specifier: clean.to_string(),
            };
        }
        if clean.starts_with("./") || clean.starts_with("../") {
            let from_dir = Path::new(from_rel)
                .parent()
                .unwrap_or_else(|| Path::new(""));
            let from_dir_str = from_dir.to_string_lossy().replace('\\', "/");
            let Some(joined) = join_repo_rel(&from_dir_str, clean) else {
                return ModuleResolution::Unresolved {
                    reason: UnresolvedReason::OutsideRepository,
                };
            };
            return match probe_known_module(&joined, known_norm_paths) {
                Some(path) => ModuleResolution::Resolved {
                    path,
                    source: ResolutionSource::Relative,
                },
                None => ModuleResolution::Unresolved {
                    reason: UnresolvedReason::MissingFile,
                },
            };
        }

        let mut matched_alias = false;
        let mut saw_outside_repo = false;
        for rule in &self.rules {
            if let Some(wildcard) = rule.match_specifier(clean) {
                matched_alias = true;
                let (cands, outside) = rule.expand_targets(&wildcard);
                saw_outside_repo |= outside;
                for cand in cands {
                    if let Some(path) = probe_known_module(&cand, known_norm_paths) {
                        return ModuleResolution::Resolved {
                            path,
                            source: ResolutionSource::PathAlias,
                        };
                    }
                }
            }
        }

        if let Some(ref base) = self.base_url {
            if let Some(cand) = join_repo_rel(base, clean) {
                if let Some(path) = probe_known_module(&cand, known_norm_paths) {
                    return ModuleResolution::Resolved {
                        path,
                        source: ResolutionSource::BaseUrl,
                    };
                }
            }
        }

        if matched_alias {
            return ModuleResolution::Unresolved {
                reason: if saw_outside_repo {
                    UnresolvedReason::OutsideRepository
                } else {
                    UnresolvedReason::MissingFile
                },
            };
        }

        ModuleResolution::External {
            specifier: clean.to_string(),
        }
    }

    /// Resolves a JS/TS module specifier (relative `./`/`../`, `tsconfig` `paths` alias,
    /// or `baseUrl`) against `known_norm_paths` (lowercased POSIX repo-relative path ->
    /// actual repo-relative path).
    pub fn resolve_module_specifier(
        &self,
        from_rel: &str,
        specifier: &str,
        known_norm_paths: &HashMap<String, String>,
    ) -> Option<String> {
        match self.resolve(from_rel, specifier, known_norm_paths) {
            ModuleResolution::Resolved { path, .. } => Some(path),
            _ => None,
        }
    }

    /// Resolves a JS/TS module specifier to lowercase POSIX extensionless stems (matching
    /// `pipeline.rs` default-export lookup keys).
    pub fn resolve_to_stem(&self, from_rel: &str, specifier: &str) -> Vec<String> {
        let clean = strip_specifier_query_hash(specifier);
        if clean.is_empty() || clean.starts_with('#') || has_windows_drive_or_unc_or_root(clean) {
            return Vec::new();
        }
        if clean.starts_with("./") || clean.starts_with("../") {
            let from_dir = Path::new(from_rel)
                .parent()
                .unwrap_or_else(|| Path::new(""));
            let from_dir_str = from_dir.to_string_lossy().replace('\\', "/");
            return join_repo_rel(&from_dir_str, clean)
                .map(|p| vec![strip_js_extension_lower(&p)])
                .unwrap_or_default();
        }
        self.expand_specifier_candidates(clean)
            .into_iter()
            .map(|p| strip_js_extension_lower(&p))
            .collect()
    }
}

/// Strips query (`?...`) and URL fragment (`#...`) suffixes while preserving a leading `#`
/// used by Node.js package `imports` specifiers (e.g. `#internal/database`).
fn strip_specifier_query_hash(specifier: &str) -> &str {
    let s = specifier.trim();
    let s = s.split_once('?').map_or(s, |(left, _)| left);
    if let Some(rest) = s.strip_prefix('#') {
        // Keep leading `#`; only strip a second `#fragment` if present.
        return match rest.find('#') {
            Some(idx) => &s[..1 + idx],
            None => s,
        };
    }
    s.split_once('#').map_or(s, |(left, _)| left)
}

fn strip_js_extension_lower(path: &str) -> String {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    for ext in JS_MODULE_EXTENSIONS {
        let dot_ext = format!(".{ext}");
        if let Some(stripped) = lower.strip_suffix(&dot_ext) {
            return stripped.to_string();
        }
    }
    lower
}

fn probe_known_module(
    repo_rel: &str,
    known_norm_paths: &HashMap<String, String>,
) -> Option<String> {
    let base = repo_rel.replace('\\', "/").to_ascii_lowercase();
    if let Some(actual) = known_norm_paths.get(&base) {
        return Some(actual.clone());
    }
    for ext in JS_MODULE_EXTENSIONS {
        let cand = format!("{base}.{ext}");
        if let Some(actual) = known_norm_paths.get(&cand) {
            return Some(actual.clone());
        }
    }
    for ext in JS_MODULE_EXTENSIONS {
        let cand = format!("{base}/index.{ext}");
        if let Some(actual) = known_norm_paths.get(&cand) {
            return Some(actual.clone());
        }
    }
    None
}

fn join_repo_rel(base_dir: &str, raw: &str) -> Option<String> {
    if has_windows_drive_or_unc_or_root(raw) {
        return None;
    }
    let combined = if base_dir.is_empty() || base_dir == "." {
        raw.to_string()
    } else {
        format!("{}/{}", base_dir.trim_end_matches('/'), raw)
    };
    normalize_repo_rel_path(&combined)
}

/// Cross-platform check rejecting POSIX root paths, UNC paths, and Windows drive prefixes
/// even when running on Linux or macOS.
fn has_windows_drive_or_unc_or_root(raw: &str) -> bool {
    let s = raw.trim();
    if s.starts_with('/') || s.starts_with('\\') {
        return true;
    }
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Normalizes a relative POSIX path and rejects escapes above the repository root (`..`)
/// and any platform-specific absolute/drive/UNC path.
fn normalize_repo_rel_path(raw: &str) -> Option<String> {
    if has_windows_drive_or_unc_or_root(raw) {
        return None;
    }
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for comp in Path::new(&trimmed).components() {
        match comp {
            Component::Normal(s) => {
                let seg = s.to_string_lossy();
                if !seg.is_empty() {
                    parts.push(seg.into_owned());
                }
            }
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            // Reject absolute paths and drive prefixes.
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.join("/"))
}

fn relative_posix_within(repo_root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(repo_root).ok()?;
    let s = rel.to_string_lossy().replace('\\', "/");
    Some(s.trim_matches('/').to_string())
}

fn resolve_extends_path(repo_root: &Path, config_dir: &Path, ext: &str) -> Option<PathBuf> {
    let base = if ext.starts_with("./") || ext.starts_with("../") {
        config_dir.join(ext)
    } else if !has_windows_drive_or_unc_or_root(ext) {
        // Support package-based `extends` inside repo-local `node_modules`.
        repo_root.join("node_modules").join(ext)
    } else {
        return None;
    };
    let candidate = if base.is_file() {
        base
    } else if base.with_extension("json").is_file() {
        base.with_extension("json")
    } else if base.join("tsconfig.json").is_file() {
        base.join("tsconfig.json")
    } else {
        return None;
    };
    // Enforce repository boundary check.
    let canon_root = repo_root.canonicalize().ok()?;
    let canon_cand = candidate.canonicalize().ok()?;
    canon_cand.starts_with(&canon_root).then_some(canon_cand)
}

/// Strips JSONC `//` line comments, `/* ... */` block comments, and trailing commas
/// outside of string literals so `serde_json` can parse real-world `tsconfig.json` files.
fn strip_jsonc_comments_and_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escape = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            no_comments.push(b);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            no_comments.push(b);
            i += 1;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            no_comments.push(b);
            i += 1;
        }
    }

    // Remove trailing commas immediately before `}` or `]` outside strings.
    let mut out = Vec::with_capacity(no_comments.len());
    in_string = false;
    escape = false;
    let mut j = 0;
    while j < no_comments.len() {
        let b = no_comments[j];
        if in_string {
            out.push(b);
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_string = false;
            }
            j += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push(b);
            j += 1;
        } else if b == b',' {
            let mut k = j + 1;
            while k < no_comments.len() && no_comments[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < no_comments.len() && (no_comments[k] == b'}' || no_comments[k] == b']') {
                j += 1;
                continue;
            }
            out.push(b);
            j += 1;
        } else {
            out.push(b);
            j += 1;
        }
    }

    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jsonc_paths_and_resolves_aliases() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("tsconfig.json"),
            r#"{
                // Next.js style config with trailing commas
                "compilerOptions": {
                    "baseUrl": ".",
                    /* wildcard alias */
                    "paths": {
                        "@/*": ["./src/*"],
                        "@ui": ["./src/components/ui/index.ts"],
                        "~hooks/*": ["src/hooks/*"],
                        "@multi/*": ["./missing/*", "./src/fallback/*"],
                    },
                },
            }"#,
        )
        .unwrap();

        let cfg = JsPathAliasConfig::load(dir.path());
        assert!(!cfg.is_empty());
        assert!(cfg.diagnostics().is_empty(), "{:?}", cfg.diagnostics());

        let mut known = HashMap::new();
        known.insert(
            "src/components/browser.tsx".to_string(),
            "src/components/Browser.tsx".to_string(),
        );
        known.insert(
            "src/components/ui/index.ts".to_string(),
            "src/components/ui/index.ts".to_string(),
        );
        known.insert(
            "src/hooks/usechecklist.ts".to_string(),
            "src/hooks/useChecklist.ts".to_string(),
        );
        known.insert(
            "src/fallback/mod.d.ts".to_string(),
            "src/fallback/mod.d.ts".to_string(),
        );

        assert_eq!(
            cfg.resolve("src/app/page.tsx", "@/components/Browser", &known),
            ModuleResolution::Resolved {
                path: "src/components/Browser.tsx".to_string(),
                source: ResolutionSource::PathAlias,
            }
        );
        assert_eq!(
            cfg.resolve_module_specifier("src/app/page.tsx", "@ui", &known)
                .as_deref(),
            Some("src/components/ui/index.ts")
        );
        assert_eq!(
            cfg.resolve_module_specifier("src/app/page.tsx", "~hooks/useChecklist?raw", &known)
                .as_deref(),
            Some("src/hooks/useChecklist.ts")
        );
        // Multiple fallback targets + `.d.ts` probing
        assert_eq!(
            cfg.resolve_module_specifier("src/app/page.tsx", "@multi/mod", &known)
                .as_deref(),
            Some("src/fallback/mod.d.ts")
        );
        assert_eq!(
            cfg.resolve("src/app/page.tsx", "../components/Browser", &known),
            ModuleResolution::Resolved {
                path: "src/components/Browser.tsx".to_string(),
                source: ResolutionSource::Relative,
            }
        );
        assert_eq!(
            cfg.resolve("src/app/page.tsx", "react", &known),
            ModuleResolution::External {
                specifier: "react".to_string(),
            }
        );
    }

    #[test]
    fn rejects_windows_drive_unc_and_root_paths_cross_platform() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = JsPathAliasConfig::load(dir.path());
        let known = HashMap::new();
        for bad in [
            "C:/Windows/System32/cmd",
            "c:\\Windows\\System32\\cmd",
            "\\\\server\\share\\mod",
            "//server/share/mod",
            "/etc/passwd",
            "\\etc\\passwd",
        ] {
            assert_eq!(
                normalize_repo_rel_path(bad),
                None,
                "must reject absolute/drive/UNC path: {bad}"
            );
            assert_eq!(
                cfg.resolve("src/app.ts", bad, &known),
                ModuleResolution::Unresolved {
                    reason: UnresolvedReason::OutsideRepository,
                },
                "resolve must classify {bad} as OutsideRepository"
            );
        }
    }

    #[test]
    fn preserves_leading_hash_package_imports() {
        assert_eq!(
            strip_specifier_query_hash("#internal/database"),
            "#internal/database"
        );
        assert_eq!(
            strip_specifier_query_hash("#internal/database?raw#frag"),
            "#internal/database"
        );
        let dir = tempfile::tempdir().unwrap();
        let cfg = JsPathAliasConfig::load(dir.path());
        let known = HashMap::new();
        assert_eq!(
            cfg.resolve("src/app.ts", "#internal/database", &known),
            ModuleResolution::External {
                specifier: "#internal/database".to_string(),
            }
        );
    }

    #[test]
    fn resolves_package_extends_detects_cycles_and_records_diagnostics() {
        let dir = tempfile::tempdir().unwrap();
        let pkg_cfg_dir = dir.path().join("node_modules/@tsconfig/base");
        std::fs::create_dir_all(&pkg_cfg_dir).unwrap();
        std::fs::write(
            pkg_cfg_dir.join("tsconfig.json"),
            r#"{ "compilerOptions": { "paths": { "@pkg/*": ["./src/pkg/*"] } } }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("tsconfig.json"),
            r#"{ "extends": "@tsconfig/base/tsconfig.json" }"#,
        )
        .unwrap();

        let cfg = JsPathAliasConfig::load(dir.path());
        assert_eq!(
            cfg.expand_specifier_candidates("@pkg/util"),
            vec!["src/pkg/util".to_string()]
        );

        // Cycle detection + unresolved extends diagnostic
        let cyc = tempfile::tempdir().unwrap();
        std::fs::write(
            cyc.path().join("a.json"),
            r#"{ "extends": "./tsconfig.json" }"#,
        )
        .unwrap();
        std::fs::write(
            cyc.path().join("tsconfig.json"),
            r#"{ "extends": ["./a.json", "./missing.json"] }"#,
        )
        .unwrap();
        let cyc_cfg = JsPathAliasConfig::load(cyc.path());
        assert!(
            cyc_cfg.diagnostics().iter().any(|d| d.contains("cycle")),
            "{:?}",
            cyc_cfg.diagnostics()
        );
        assert!(
            cyc_cfg
                .diagnostics()
                .iter()
                .any(|d| d.contains("missing.json")),
            "{:?}",
            cyc_cfg.diagnostics()
        );
    }

    #[test]
    fn records_malformed_jsonc_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tsconfig.json"), "{ invalid json").unwrap();
        let cfg = JsPathAliasConfig::load(dir.path());
        assert!(cfg.is_empty());
        assert!(
            cfg.diagnostics().iter().any(|d| d.contains("malformed")),
            "{:?}",
            cfg.diagnostics()
        );
    }

    #[test]
    fn resolves_extends_and_blocks_traversal() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("tsconfig.base.json"),
            r#"{
                "compilerOptions": {
                    "paths": {
                        "@shared/*": ["./packages/shared/*"],
                        "@escape/*": ["../../../etc/*"]
                    }
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("tsconfig.json"),
            r#"{
                "extends": "./tsconfig.base.json",
                "compilerOptions": {
                    "paths": {
                        "@app/*": ["./src/*"]
                    }
                }
            }"#,
        )
        .unwrap();

        let cfg = JsPathAliasConfig::load(dir.path());
        assert_eq!(
            cfg.expand_specifier_candidates("@shared/util"),
            vec!["packages/shared/util".to_string()]
        );
        assert_eq!(
            cfg.expand_specifier_candidates("@app/index"),
            vec!["src/index".to_string()]
        );
        assert!(cfg.expand_specifier_candidates("@escape/passwd").is_empty());
    }

    #[test]
    fn falls_back_to_jsconfig_and_base_url() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("jsconfig.json"),
            r#"{ "compilerOptions": { "baseUrl": "src" } }"#,
        )
        .unwrap();

        let cfg = JsPathAliasConfig::load(dir.path());
        let mut known = HashMap::new();
        known.insert("src/lib/api.js".to_string(), "src/lib/api.js".to_string());
        assert_eq!(
            cfg.resolve("src/App.jsx", "lib/api", &known),
            ModuleResolution::Resolved {
                path: "src/lib/api.js".to_string(),
                source: ResolutionSource::BaseUrl,
            }
        );
    }
}
