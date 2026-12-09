use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());

    if let Some(git_dir) = resolve_git_dir(&manifest_dir) {
        let head_path = git_dir.join("HEAD");
        println!("cargo:rerun-if-changed={}", head_path.display());

        if let Ok(head) = fs::read_to_string(&head_path)
            && let Some(ref_rel) = head.trim().strip_prefix("ref:")
        {
            let ref_rel = ref_rel.trim();
            let ref_path = git_dir.join(ref_rel);
            if ref_path.exists() {
                println!("cargo:rerun-if-changed={}", ref_path.display());
            }
            let packed_refs = git_dir.join("packed-refs");
            if packed_refs.exists() {
                println!("cargo:rerun-if-changed={}", packed_refs.display());
            }
        }
    }

    let git_hash = git_short_hash(&manifest_dir);
    let version_label = match git_hash {
        Some(hash) => format!("{pkg_version} ({hash})"),
        None => pkg_version,
    };

    println!("cargo:rustc-env=YAP_VERSION_LABEL={version_label}");
}

fn resolve_git_dir(manifest_dir: &Path) -> Option<PathBuf> {
    let dot_git = manifest_dir.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file() {
        let text = fs::read_to_string(&dot_git).ok()?;
        let rest = text.trim().strip_prefix("gitdir:")?.trim();
        let path = PathBuf::from(rest);
        return Some(if path.is_absolute() {
            path
        } else {
            manifest_dir.join(path)
        });
    }
    None
}

fn git_short_hash(manifest_dir: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(manifest_dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let hash = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!hash.is_empty()).then_some(hash)
}
