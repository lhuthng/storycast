//! The build's identity: version, commit, target, release tag and dev flag.

/// The crate version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The short commit hash of the build, or `unknown`.
pub const GIT_SHA: &str = env!("BM_GIT_SHA");
/// Whether the working tree had uncommitted changes at build time.
pub const DIRTY: bool = option_env!("BM_DIRTY").is_some();
/// The normalized asset target of this build.
pub const TARGET: &str = env!("BM_TARGET");
/// The release tag CI built this binary for, when there is one.
pub const RELEASE_TAG: Option<&str> = option_env!("BM_RELEASE_TAG");
/// The GitHub repository that publishes releases.
pub const REPO: &str = match option_env!("BM_REPO") {
    Some(repo) => repo,
    None => "lhuthng/storycast",
};
/// A dev build may use remote-build provisioning and dev-only paths.
pub const IS_DEV: bool = cfg!(any(debug_assertions, feature = "dev-provision"));

/// The release tag to fetch or advertise: the CI tag, or `v<version>` when clean.
pub fn release_tag() -> Option<String> {
    if let Some(tag) = RELEASE_TAG {
        return Some(tag.to_owned());
    }
    (!DIRTY).then(|| format!("v{VERSION}"))
}

/// Maps a rustc target triple to the normalized release asset target.
#[cfg(test)]
pub fn normalize_target(triple: &str) -> &'static str {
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

/// The version as one line of text.
pub fn text() -> String {
    let dirty = if DIRTY { "-dirty" } else { "" };
    let tag = RELEASE_TAG.map(|tag| format!(" tag {tag}")).unwrap_or_default();
    format!(
        "bm {VERSION} ({GIT_SHA}{dirty}) {TARGET}{tag} interface {}",
        crate::INTERFACE
    )
}

/// The version as a JSON object.
pub fn json() -> serde_json::Value {
    serde_json::json!({
        "version": VERSION,
        "git_sha": GIT_SHA,
        "dirty": DIRTY,
        "target": TARGET,
        "release_tag": RELEASE_TAG,
        "is_dev": IS_DEV,
        "interface": crate::INTERFACE,
    })
}

#[cfg(test)]
mod tests;
