use std::path::Path;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn normalized_target(triple: &str) -> &'static str {
    if triple.starts_with("x86_64-unknown-linux") || triple.starts_with("x86_64-linux") {
        "linux-x86_64"
    } else if triple.starts_with("aarch64-unknown-linux") || triple.starts_with("aarch64-linux") {
        "linux-arm64"
    } else if triple == "aarch64-apple-darwin" {
        "darwin-arm64"
    } else if triple == "x86_64-apple-darwin" {
        "darwin-x86_64"
    } else if triple.starts_with("x86_64-pc-windows") {
        "windows-x86_64"
    } else {
        "unknown"
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=BM_RELEASE_TAG");
    println!("cargo:rerun-if-env-changed=BM_REPO");
    let triple = std::env::var("TARGET").unwrap_or_default();
    println!("cargo:rustc-env=BM_TARGET={}", normalized_target(&triple));
    println!("cargo:rustc-env=BM_TARGET_TRIPLE={triple}");

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .map(Path::to_path_buf);
    if let Some(root) = root {
        let head = root.join(".git/HEAD");
        if head.exists() {
            println!("cargo:rerun-if-changed={}", head.display());
        }
        let index = root.join(".git/index");
        if index.exists() {
            println!("cargo:rerun-if-changed={}", index.display());
        }
    }
    let sha = git(&["rev-parse", "--short", "HEAD"]).filter(|s| !s.is_empty());
    println!(
        "cargo:rustc-env=BM_GIT_SHA={}",
        sha.as_deref().unwrap_or("unknown")
    );
    let dirty = git(&["status", "--porcelain"]).is_some_and(|status| !status.is_empty());
    if dirty {
        println!("cargo:rustc-env=BM_DIRTY=1");
    }
}
