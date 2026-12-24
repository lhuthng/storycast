//! `bm update`: fetch this target's release binary, verify its SHA-256, and
//! swap it in place.

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What `bm update` changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updated {
    pub tag: String,
    pub target: String,
    pub path: PathBuf,
}

/// Updates the running binary to `tag` (default: this build's release tag).
pub fn update(root: &Path, tag: Option<&str>, repo: Option<&str>) -> Result<Updated> {
    let _ = root;
    let tag = match tag {
        Some(tag) => tag.to_owned(),
        None => crate::build_info::release_tag()
            .context("this is a dirty dev build; name a release tag with --tag")?,
    };
    let repo = repo.unwrap_or(crate::build_info::REPO);
    let base = format!("https://github.com/{repo}/releases/download/{tag}");
    let target = crate::build_info::TARGET.to_owned();
    let exe = std::env::current_exe().context("finding this executable")?;
    install_update(&base, &target, &exe)?;
    Ok(Updated {
        tag,
        target,
        path: exe,
    })
}

/// The file name of this target's release asset.
pub fn asset_name(target: &str) -> String {
    if target.starts_with("windows") {
        format!("bm-{target}.zip")
    } else {
        format!("bm-{target}.tar.gz")
    }
}

/// Downloads and verifies the asset from one release, then swaps `exe`.
pub(crate) fn install_update(base: &str, target: &str, exe: &Path) -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()?;
    let asset = asset_name(target);
    let (url, wanted) = match fetch(&client, &format!("{base}/manifest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|manifest| {
            let entry = manifest.get("assets")?.get(target)?.clone();
            let sha = entry.get("sha256")?.as_str()?.to_owned();
            let url = entry
                .get("url")
                .and_then(|value| value.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{base}/{asset}"));
            Some((url, sha))
        }) {
        Some(found) => found,
        None => {
            let sums = fetch(&client, &format!("{base}/SHA256SUMS"))
                .context("fetching manifest.json or SHA256SUMS")?;
            let sha = parse_sums(&String::from_utf8_lossy(&sums), &asset)
                .with_context(|| format!("{asset} is in SHA256SUMS"))?;
            (format!("{base}/{asset}"), sha)
        }
    };
    let url = if url.starts_with('/') {
        format!("{base}{url}")
    } else {
        url
    };
    let bytes = fetch(&client, &url).with_context(|| format!("downloading {url}"))?;
    let got = sha256_hex(&bytes);
    if !crate::protocol::secret_matches(&got, &wanted.to_ascii_lowercase()) {
        bail!("checksum mismatch for {asset}: wanted {wanted}, got {got}");
    }
    let dir = exe
        .parent()
        .context("the executable has a parent directory")?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".bm-update-")
        .tempfile_in(dir)?;
    let binary = extract_binary(&bytes, &asset)?;
    tmp.write_all(&binary)?;
    tmp.flush()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o755))?;
    }
    let (file, tmp_path) = tmp.keep()?;
    drop(file);
    swap(&tmp_path, exe)?;
    Ok(())
}

fn swap(new: &Path, exe: &Path) -> Result<()> {
    #[cfg(windows)]
    if exe.exists() {
        let old = exe.with_extension("old.exe");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(exe, &old).with_context(|| format!("moving {} aside", exe.display()))?;
    }
    std::fs::rename(new, exe).with_context(|| format!("replacing {}", exe.display()))
}

fn fetch(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>> {
    let response = client.get(url).send()?;
    if !response.status().is_success() {
        bail!("{url} answered {}", response.status());
    }
    Ok(response.bytes()?.to_vec())
}

/// The hash of `file` in a `SHA256SUMS` text, if listed.
pub(crate) fn parse_sums(text: &str, file: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == file).then(|| hash.to_owned())
    })
}

/// The SHA-256 of `bytes`, in lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Finds the `bm` binary inside a release archive.
pub(crate) fn extract_binary(bytes: &[u8], asset: &str) -> Result<Vec<u8>> {
    let wanted = if asset.ends_with(".zip") { "bm.exe" } else { "bm" };
    extract_named(bytes, asset, wanted)
}

/// Finds one named file inside a release archive.
pub(crate) fn extract_named(bytes: &[u8], asset: &str, wanted: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    if asset.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).context("opening zip")?;
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index)?;
            if entry.is_file()
                && Path::new(entry.name())
                    .file_name()
                    .is_some_and(|name| name == wanted)
            {
                std::io::Read::read_to_end(&mut entry, &mut out)?;
                return Ok(out);
            }
        }
    } else {
        let decoder = flate2::read::GzDecoder::new(Cursor::new(bytes));
        let mut archive = tar::Archive::new(decoder);
        for entry in archive.entries().context("reading tar")? {
            let mut entry = entry?;
            if entry.header().entry_type().is_file()
                && entry
                    .path()
                    .ok()
                    .and_then(|path| path.file_name().map(|name| name == wanted))
                    .unwrap_or(false)
            {
                std::io::Read::read_to_end(&mut entry, &mut out)?;
                return Ok(out);
            }
        }
    }
    bail!("{asset} holds no {wanted}")
}

/// Replaces this process with the executable at the current path, same arguments.
pub fn reexec() -> Result<()> {
    let exe = std::env::current_exe()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new(&exe).args(&args).exec();
        Err(error).with_context(|| format!("re-executing {}", exe.display()))
    }
    #[cfg(not(unix))]
    {
        let status = std::process::Command::new(&exe).args(&args).status()?;
        std::process::exit(status.code().unwrap_or(0));
    }
}

#[cfg(test)]
mod tests;
