//! Link the clang runtime on macOS when ONNX Runtime's static archive needs it.
//!
//! The prebuilt `ort` archive is built with a newer Apple clang that emits
//! calls to `___isPlatformVersionAtLeast` from its CoreML objects. Rust links
//! with `-nodefaultlibs`, so `libclang_rt.osx.a` must be named explicitly or
//! the final binary link fails with an undefined symbol on macOS.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let resource_dir = ["clang", "/usr/bin/clang"]
        .into_iter()
        .find_map(|cc| {
            Command::new(cc)
                .arg("--print-resource-dir")
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string()))
        });
    let Some(lib_dir) = resource_dir.map(|dir| dir.join("lib/darwin")) else {
        return;
    };
    if !lib_dir.join("libclang_rt.osx.a").is_file() {
        return;
    }
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-arg=-lclang_rt.osx");
}
