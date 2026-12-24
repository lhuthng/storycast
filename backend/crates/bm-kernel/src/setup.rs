//! `bm worker setup --engine <name>`: check a box has the engine's model
//! weights and the shared `bm-tts` binary.

use anyhow::{bail, Context, Result};
use std::path::Path;
use std::time::Duration;

use crate::update::{extract_named, parse_sums, sha256_hex};

/// Verifies one TTS engine on this worker, fetching `bm-tts` when it is missing.
pub fn setup_engine(root: &Path, origins: &Path, engine: &str) -> Result<String> {
    let dir = origins.join("engines").join(engine);
    if !dir.is_dir() {
        bail!("engine {engine} is not installed under {}", dir.display());
    }
    let cap = format!("tts:{engine}");
    if !crate::capability::probe_engines(origins).contains(&cap) {
        bail!(
            "engine {engine} has no model weights under {}; pull its models first",
            dir.join("models").display()
        );
    }
    let tts = install_bm_tts(root)?;
    Ok(serde_json::json!({
        "engine": engine,
        "capability": cap,
        "bm_tts": tts,
        "models": dir.join("models").display().to_string(),
    })
    .to_string())
}

fn install_bm_tts(root: &Path) -> Result<String> {
    if crate::capability::bm_tts_available() {
        return Ok("present".to_owned());
    }
    let Some(tag) = crate::build_info::release_tag() else {
        bail!(
            "bm-tts is not on BM_TTS_BIN, .bm/bin/bm-tts or PATH; this is a dirty dev build, so place bm-tts yourself"
        );
    };
    let base = format!(
        "https://github.com/{}/releases/download/{tag}",
        crate::build_info::REPO
    );
    let target = crate::build_info::TARGET;
    let asset = format!("bm-tts-{target}.tar.gz");
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()?;
    let bytes = get(&client, &format!("{base}/{asset}"))
        .with_context(|| format!("no bm-tts asset for {target} in release {tag}"))?;
    let wanted = get(&client, &format!("{base}/SHA256SUMS"))
        .ok()
        .and_then(|sums| parse_sums(&String::from_utf8_lossy(&sums), &asset))
        .context("SHA256SUMS names the bm-tts asset")?;
    let got = sha256_hex(&bytes);
    if !crate::protocol::secret_matches(&got, &wanted.to_ascii_lowercase()) {
        bail!("checksum mismatch for {asset}: wanted {wanted}, got {got}");
    }
    let binary = extract_named(&bytes, &asset, "bm-tts")?;
    let bin_dir = root.join(".bm/bin");
    std::fs::create_dir_all(&bin_dir)?;
    let dest = bin_dir.join("bm-tts");
    std::fs::write(&dest, binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(dest.display().to_string())
}

fn get(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>> {
    let response = client.get(url).send()?;
    if !response.status().is_success() {
        bail!("{url} answered {}", response.status());
    }
    Ok(response.bytes()?.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_engine_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let error = setup_engine(dir.path(), dir.path(), "chatterbox").unwrap_err();
        assert!(error.to_string().contains("not installed"), "{error}");
    }

    #[test]
    fn an_engine_without_weights_fails_before_any_download() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("engines/chatterbox")).unwrap();
        let error = setup_engine(dir.path(), dir.path(), "chatterbox").unwrap_err();
        assert!(error.to_string().contains("no model weights"), "{error}");
    }
}
