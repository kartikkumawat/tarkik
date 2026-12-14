//! Build script for `tarkik-cli` emitting `TARKIK_GIT_SHA` and `TARKIK_BUILD_PROFILE`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PROFILE");

    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    let git_sha = resolve_git_sha(&manifest_dir).unwrap_or_else(|| "unknown".to_string());
    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown".to_string());

    println!("cargo:rustc-env=TARKIK_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=TARKIK_BUILD_PROFILE={profile}");
}

fn find_git_dir(start_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    for dir in start_dir.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some((dir.to_path_buf(), dot_git));
        }
        if dot_git.is_file() {
            let content = fs::read_to_string(&dot_git).ok()?;
            for line in content.lines() {
                if let Some(rest) = line.strip_prefix("gitdir:") {
                    let raw = rest.trim();
                    if raw.is_empty() {
                        return None;
                    }
                    let p = Path::new(raw);
                    let resolved = if p.is_relative() {
                        dir.join(p)
                    } else {
                        p.to_path_buf()
                    };
                    return Some((dir.to_path_buf(), resolved));
                }
            }
            return None;
        }
    }
    None
}

fn resolve_commondir(gitdir: &Path) -> PathBuf {
    let commondir_file = gitdir.join("commondir");
    if let Ok(raw) = fs::read_to_string(&commondir_file) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = Path::new(trimmed);
            return if p.is_relative() {
                gitdir.join(p)
            } else {
                p.to_path_buf()
            };
        }
    }
    gitdir.to_path_buf()
}

fn short_hex_sha(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() >= 7 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed[..7].to_ascii_lowercase())
    } else {
        None
    }
}

fn read_packed_ref(packed_refs_path: &Path, ref_path: &str) -> Option<String> {
    let content = fs::read_to_string(packed_refs_path).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('^') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(sha), Some(name)) = (parts.next(), parts.next()) {
            if name == ref_path {
                if let Some(short) = short_hex_sha(sha) {
                    return Some(short);
                }
            }
        }
    }
    None
}

fn git_rev_parse_short(repo_root: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .current_dir(repo_root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    let trimmed = stdout.trim();
    if (7..=12).contains(&trimmed.len()) && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

fn resolve_git_sha(manifest_dir: &Path) -> Option<String> {
    let Some((repo_root, gitdir)) = find_git_dir(manifest_dir) else {
        return git_rev_parse_short(manifest_dir);
    };

    let commondir = resolve_commondir(&gitdir);
    let head_path = gitdir.join("HEAD");
    println!("cargo:rerun-if-changed={}", head_path.display());

    if let Ok(head_raw) = fs::read_to_string(&head_path) {
        let head = head_raw.trim();
        if let Some(rest) = head.strip_prefix("ref:") {
            let ref_path = rest.trim();
            let git_ref_file = gitdir.join(ref_path);
            let common_ref_file = commondir.join(ref_path);
            let git_packed_refs = gitdir.join("packed-refs");
            let common_packed_refs = commondir.join("packed-refs");

            if commondir == gitdir {
                println!("cargo:rerun-if-changed={}", git_ref_file.display());
                println!("cargo:rerun-if-changed={}", git_packed_refs.display());
            } else {
                println!("cargo:rerun-if-changed={}", common_ref_file.display());
                println!("cargo:rerun-if-changed={}", common_packed_refs.display());
                if git_ref_file.exists() {
                    println!("cargo:rerun-if-changed={}", git_ref_file.display());
                }
            }

            if let Ok(sha_raw) = fs::read_to_string(&git_ref_file) {
                if let Some(short) = short_hex_sha(&sha_raw) {
                    return Some(short);
                }
            }
            if common_ref_file != git_ref_file {
                if let Ok(sha_raw) = fs::read_to_string(&common_ref_file) {
                    if let Some(short) = short_hex_sha(&sha_raw) {
                        return Some(short);
                    }
                }
            }
            if let Some(short) = read_packed_ref(&git_packed_refs, ref_path) {
                return Some(short);
            }
            if common_packed_refs != git_packed_refs {
                if let Some(short) = read_packed_ref(&common_packed_refs, ref_path) {
                    return Some(short);
                }
            }
        } else if let Some(short) = short_hex_sha(head) {
            return Some(short);
        }
    }

    git_rev_parse_short(&repo_root)
}
