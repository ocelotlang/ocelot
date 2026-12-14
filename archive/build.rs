use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=OCELOT_COMMIT");

    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let git_dir = resolve_git_dir(&manifest);
    println!("cargo:rerun-if-changed={}", git_dir.join("HEAD").display());
    let head = fs::read_to_string(git_dir.join("HEAD")).unwrap_or_default();
    if let Some(reference) = head.trim().strip_prefix("ref: ") {
        println!(
            "cargo:rerun-if-changed={}",
            git_dir.join(reference).display()
        );
    }
    println!(
        "cargo:rerun-if-changed={}",
        git_dir.join("packed-refs").display()
    );

    let commit = std::env::var("OCELOT_COMMIT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| git_commit(&manifest))
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=OCELOT_COMMIT={}", commit.trim());
}

fn resolve_git_dir(manifest: &Path) -> PathBuf {
    let dot_git = manifest.join(".git");
    if dot_git.is_dir() {
        return dot_git;
    }
    let text = fs::read_to_string(&dot_git).unwrap_or_default();
    if let Some(path) = text.trim().strip_prefix("gitdir: ") {
        return manifest.join(path);
    }
    dot_git
}

fn git_commit(manifest: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(manifest)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let hash = String::from_utf8(output.stdout).ok()?;
    let hash = hash.trim();
    (!hash.is_empty()).then(|| hash.to_string())
}
