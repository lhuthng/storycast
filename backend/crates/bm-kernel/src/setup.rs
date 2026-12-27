//! `bm worker setup --engine <name>` and live engine installs: fetch the
//! engine's Hugging Face weights and the shared `bm-tts` runtime.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use crate::engine::{SourceKind, WeightFile, WeightSource};
use crate::update::{parse_sums, sha256_hex};

const CHATTERBOX_REPO: &str = "ResembleAI/chatterbox-turbo-ONNX";
const CHATTERBOX_REVISION: &str = "d21799bd0354adb85e348b8a0442a8405110a2cf";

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
    let needs_bm_tts = manifest_runtime_is_onnx(&dir.join("model.lua"));
    install_engine_with_source(root, origins, engine, None, needs_bm_tts, None)
}

/// Installs an engine's HF weights and/or `bm-tts`, returning a JSON summary.
pub fn install_engine_with_source(
    root: &Path,
    origins: &Path,
    engine: &str,
    release_tag: Option<&str>,
    needs_bm_tts: bool,
    source: Option<&WeightSource>,
) -> Result<String> {
    let declared = match source {
        Some(source) => Some(source.clone()),
        None => crate::engine::manifest(&origins.join("engines").join(engine).join("model.lua"))
            .ok()
            .and_then(|value| {
                value
                    .get("source")
                    .filter(|source| !source.is_null())
                    .cloned()
                    .and_then(|source| serde_json::from_value::<WeightSource>(source).ok())
            }),
    };
    let mut downloaded = 0usize;
    let mut weights = "none".to_owned();
    if let Some(source) = declared.filter(|source| source.kind == SourceKind::HuggingFace) {
        downloaded = install_hf_weights(origins, engine, &source)?;
        weights = if downloaded > 0 {
            format!("{downloaded} downloaded")
        } else {
            "present".to_owned()
        };
    }
    let bm_tts = if needs_bm_tts {
        install_bm_tts(root, release_tag)?
    } else {
        "skipped".to_owned()
    };
    Ok(serde_json::json!({
        "engine": engine,
        "capability": format!("tts:{engine}"),
        "bm_tts": bm_tts,
        "weights_downloaded": downloaded,
        "weights": weights,
        "models": origins.join("engines").join(engine).join("models").display().to_string(),
    })
    .to_string())
}

fn manifest_runtime_is_onnx(path: &Path) -> bool {
    crate::engine::manifest(path)
        .ok()
        .and_then(|value| value.get("runtime").cloned())
        .and_then(|runtime| serde_json::from_value::<crate::engine::EngineRuntime>(runtime).ok())
        .is_some_and(|runtime| runtime.kind == crate::engine::RuntimeKind::Onnx)
}

/// Downloads and unpacks `bm-tts` (plus neighbour libraries) into `.bm/bin/`.
pub fn install_bm_tts(root: &Path, release_tag: Option<&str>) -> Result<String> {
    if crate::capability::bm_tts_available_in(Some(root)) {
        return Ok("present".to_owned());
    }
    let target = crate::build_info::TARGET;
    let asset = if target.starts_with("windows") {
        format!("bm-tts-{target}.zip")
    } else {
        format!("bm-tts-{target}.tar.gz")
    };
    let tag = resolve_release_tag(release_tag, &asset)?;
    let base = format!(
        "https://github.com/{}/releases/download/{tag}",
        crate::build_info::REPO
    );
    let client = http_client()?;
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
    let bin_dir = root.join(".bm/bin");
    std::fs::create_dir_all(&bin_dir)?;
    extract_all(&bytes, &asset, &bin_dir)?;
    let dest = bin_dir.join("bm-tts");
    if !dest.is_file() {
        bail!("{asset} holds no bm-tts");
    }
    set_exec_permissions(&dest);
    Ok(dest.display().to_string())
}

fn resolve_release_tag(explicit: Option<&str>, asset: &str) -> Result<String> {
    if let Some(tag) = explicit.filter(|tag| !tag.is_empty()) {
        return Ok(tag.to_owned());
    }
    if let Some(tag) = crate::build_info::release_tag() {
        return Ok(tag);
    }
    let client = http_client()?;
    let url = format!(
        "https://api.github.com/repos/{}/releases?per_page=10",
        crate::build_info::REPO
    );
    let response = client
        .get(&url)
        .header("User-Agent", "storycast")
        .send()?;
    if !response.status().is_success() {
        bail!("{url} answered {}", response.status());
    }
    let releases: Vec<Value> = response.json()?;
    for release in releases {
        let tag = release
            .get("tag_name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if tag.is_empty() {
            continue;
        }
        let has_asset = release
            .get("assets")
            .and_then(Value::as_array)
            .is_some_and(|assets| {
                assets
                    .iter()
                    .any(|asset_entry| asset_entry.get("name").and_then(Value::as_str) == Some(asset))
            });
        if has_asset {
            return Ok(tag.to_owned());
        }
    }
    bail!("no GitHub release publishes {asset}")
}

fn http_client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3600))
        .build()?)
}

fn get(client: &reqwest::blocking::Client, url: &str) -> Result<Vec<u8>> {
    let response = client.get(url).send()?;
    if !response.status().is_success() {
        bail!("{url} answered {}", response.status());
    }
    Ok(response.bytes()?.to_vec())
}

/// Downloads a Hugging Face weight source, streaming each file to disk, and
/// returns how many files were newly fetched.
pub fn install_hf_weights(origins: &Path, engine: &str, source: &WeightSource) -> Result<usize> {
    let (repo, revision, files) = resolve_hf_source(engine, source)?;
    let dir = origins.join("engines").join(engine).join("models");
    std::fs::create_dir_all(&dir)?;
    let client = http_client()?;
    let token = std::env::var("HF_TOKEN").ok().filter(|token| !token.is_empty());
    let mut fresh = 0usize;
    for file in &files {
        let rel = safe_relative(Path::new(&file.name))?;
        let dest = dir.join(&rel);
        if destination_is_current(&dest, file.bytes) {
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let remote = file.remote.as_deref().unwrap_or(&file.name);
        let url = format!("https://huggingface.co/{repo}/resolve/{revision}/{remote}");
        let mut request = client.get(&url);
        if let Some(token) = &token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        let mut response = request.send()?;
        if !response.status().is_success() {
            bail!("{url} answered {}", response.status());
        }
        let mut part_name = dest.as_os_str().to_os_string();
        part_name.push(".part");
        let part = PathBuf::from(part_name);
        let result = stream_verified(&mut response, &part, file.sha256.as_deref(), &file.name);
        if let Err(error) = result {
            let _ = std::fs::remove_file(&part);
            return Err(error);
        }
        std::fs::rename(&part, &dest)?;
        fresh += 1;
    }
    Ok(fresh)
}

fn resolve_hf_source(
    engine: &str,
    source: &WeightSource,
) -> Result<(String, String, Vec<WeightFile>)> {
    if !source.files.is_empty() {
        let repo = source
            .repo
            .clone()
            .filter(|repo| !repo.trim().is_empty())
            .context("a weight source names a Hugging Face repo")?;
        let revision = source
            .revision
            .clone()
            .filter(|revision| !revision.trim().is_empty())
            .unwrap_or_else(|| "main".to_owned());
        return Ok((repo, revision, source.files.clone()));
    }
    let is_chatterbox = engine == "chatterbox"
        || source
            .repo
            .as_deref()
            .is_some_and(|repo| repo.to_ascii_lowercase().contains("chatterbox"));
    if !is_chatterbox {
        bail!("engine {engine}: weight source declares no files");
    }
    Ok((
        CHATTERBOX_REPO.to_owned(),
        CHATTERBOX_REVISION.to_owned(),
        chatterbox_files(),
    ))
}

fn chatterbox_files() -> Vec<WeightFile> {
    let file = |name: &str, remote: &str, bytes: u64, sha256: &str| WeightFile {
        name: name.to_owned(),
        remote: Some(remote.to_owned()),
        bytes: Some(bytes),
        sha256: Some(sha256.to_owned()),
    };
    vec![
        file(
            "speech_encoder.onnx",
            "onnx/speech_encoder.onnx",
            1_172_072,
            "4d66128037517dd51d370edc9b89ce36d42c75dcbd96e7216c7fb45dfae36045",
        ),
        file(
            "speech_encoder.onnx_data",
            "onnx/speech_encoder.onnx_data",
            1_044_712_832,
            "c9915ff6c529e7bb80983b525255e6744d6c39c7e35b12720925ba99ed0d0a2f",
        ),
        file(
            "embed_tokens.onnx",
            "onnx/embed_tokens.onnx",
            2_058,
            "27796e8252f36b463b0421cafdcc35b5f1e670ab0d96c9182f37ac6571c2f4bc",
        ),
        file(
            "embed_tokens.onnx_data",
            "onnx/embed_tokens.onnx_data",
            232_812_544,
            "a1c37edc6ec6adb655351f02e958da297221b50211c2c01b69312cb6f008a293",
        ),
        file(
            "language_model_q4.onnx",
            "onnx/language_model_q4.onnx",
            274_572,
            "b39d03d3f8b943b9e60c6fce3fb41191dbc1df4589f913291db1e214eef669b1",
        ),
        file(
            "language_model_q4.onnx_data",
            "onnx/language_model_q4.onnx_data",
            204_456_572,
            "2c029dc0acf48752473d8c74c72b5ceaaad76b9886fe106eaf2022142d5b5d5e",
        ),
        file(
            "conditional_decoder.onnx",
            "onnx/conditional_decoder.onnx",
            1_889_468,
            "8c43f3a1d0ddb1a86e226a244d7cda5396c67f5c6412789c23900c646e3ffc50",
        ),
        file(
            "conditional_decoder.onnx_data",
            "onnx/conditional_decoder.onnx_data",
            768_593_792,
            "05f162a519f3e9abaf0b7337ae037f4af8b2b30c4455d39b2c61ed3a9b2b5476",
        ),
        file(
            "tokenizer.json",
            "tokenizer.json",
            3_562_272,
            "3f04e34bea22f9144d1a19151154095bc9ce0430bf421304f5797e716288a906",
        ),
    ]
}

fn destination_is_current(path: &Path, bytes: Option<u64>) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    match bytes {
        Some(bytes) => meta.len() == bytes,
        None => meta.len() > 0,
    }
}

fn stream_verified(
    response: &mut reqwest::blocking::Response,
    part: &Path,
    wanted: Option<&str>,
    name: &str,
) -> Result<()> {
    let mut file = std::fs::File::create(part)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = response.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        file.write_all(&buf[..read])?;
    }
    file.sync_all()?;
    drop(file);
    if let Some(wanted) = wanted {
        let got: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if !got.eq_ignore_ascii_case(wanted) {
            bail!("checksum mismatch for {name}: wanted {wanted}, got {got}");
        }
    }
    Ok(())
}

fn safe_relative(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("archive entry {} escapes the target directory", path.display());
            }
        }
    }
    if out.as_os_str().is_empty() {
        bail!("archive entry has an empty path");
    }
    Ok(out)
}

fn extract_all(bytes: &[u8], asset: &str, dir: &Path) -> Result<()> {
    if asset.ends_with(".zip") {
        extract_zip(bytes, dir)
    } else {
        extract_tar(bytes, dir)
    }
}

fn extract_tar(bytes: &[u8], dir: &Path) -> Result<()> {
    let decoder = flate2::read::GzDecoder::new(Cursor::new(bytes));
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries().context("reading tar")? {
        let mut entry = entry?;
        let rel = safe_relative(&entry.path()?)?;
        let dest = dir.join(&rel);
        let kind = entry.header().entry_type();
        match kind {
            tar::EntryType::Directory => std::fs::create_dir_all(&dest)?,
            tar::EntryType::Symlink | tar::EntryType::Link => {
                let target = entry
                    .link_name()?
                    .ok_or_else(|| anyhow!("archive link {} has no target", rel.display()))?;
                let target = safe_relative(&target)?;
                make_symlink(&dest, &target)?;
            }
            _ if kind.is_file() => {
                write_file(&dest, &mut entry, &rel)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn extract_zip(bytes: &[u8], dir: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).context("opening zip")?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let rel = safe_relative(Path::new(entry.name()))?;
        let dest = dir.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&dest)?;
            continue;
        }
        let symlink = entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000);
        if symlink {
            let mut target = String::new();
            entry.read_to_string(&mut target)?;
            let target = safe_relative(Path::new(&target))?;
            make_symlink(&dest, &target)?;
        } else {
            write_file(&dest, &mut entry, &rel)?;
        }
    }
    Ok(())
}

fn write_file(dest: &Path, reader: &mut impl Read, rel: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(dest)?;
    std::io::copy(reader, &mut file)?;
    drop(file);
    set_exec_permissions_if_artifact(dest, rel);
    Ok(())
}

fn make_symlink(dest: &Path, target: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(dest);
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, dest)?;
    #[cfg(not(unix))]
    {
        let _ = (dest, target);
    }
    Ok(())
}

fn set_exec_permissions_if_artifact(dest: &Path, rel: &Path) {
    let Some(name) = rel.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    if is_executable_artifact(name) {
        set_exec_permissions(dest);
    }
}

fn is_executable_artifact(name: &str) -> bool {
    name == "bm-tts"
        || name.ends_with(".so")
        || name.contains(".so.")
        || name.ends_with(".dylib")
}

#[cfg(unix)]
fn set_exec_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

#[cfg(not(unix))]
fn set_exec_permissions(_path: &Path) {}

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

    #[test]
    fn chatterbox_falls_back_to_the_pinned_manifest() {
        let source = WeightSource {
            kind: SourceKind::HuggingFace,
            repo: Some("ResembleAI/chatterbox".to_owned()),
            revision: None,
            url: None,
            path: None,
            files: Vec::new(),
        };
        let (repo, revision, files) = resolve_hf_source("chatterbox", &source).unwrap();
        assert_eq!(repo, CHATTERBOX_REPO);
        assert_eq!(revision, CHATTERBOX_REVISION);
        assert_eq!(files.len(), 9);
        assert!(files.iter().any(|file| file.name == "tokenizer.json"
            && file.remote.as_deref() == Some("tokenizer.json")));
        let other = WeightSource {
            kind: SourceKind::HuggingFace,
            repo: Some("someone/else".to_owned()),
            revision: None,
            url: None,
            path: None,
            files: Vec::new(),
        };
        assert!(resolve_hf_source("vieneu", &other).is_err());
    }

    fn gzipped_tar(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let encoder = flate2::write::GzEncoder::new(&mut out, flate2::Compression::default());
            let mut builder = tar::Builder::new(encoder);
            for (name, data, symlink) in entries {
                let mut header = tar::Header::new_gnu();
                if *symlink {
                    header.set_entry_type(tar::EntryType::Symlink);
                    header.set_size(0);
                    header.set_mode(0o777);
                    builder
                        .append_link(&mut header, Path::new(name), Path::new(
                            std::str::from_utf8(data).unwrap(),
                        ))
                        .unwrap();
                } else {
                    header.set_entry_type(tar::EntryType::Regular);
                    header.set_size(data.len() as u64);
                    header.set_mode(0o644);
                    builder
                        .append_data(&mut header, Path::new(name), *data)
                        .unwrap();
                }
            }
            builder.into_inner().unwrap().finish().unwrap();
        }
        out
    }

    #[test]
    fn extracts_all_entries_with_symlinks_and_exec_bits() {
        let archive = gzipped_tar(&[
            ("bm-tts", b"binary", false),
            ("libonnxruntime.so.1.2", b"shared", false),
            ("libonnxruntime.so.1", b"libonnxruntime.so.1.2", true),
        ]);
        let dir = tempfile::tempdir().unwrap();
        extract_all(&archive, "bm-tts-test.tar.gz", dir.path()).unwrap();
        assert_eq!(std::fs::read(dir.path().join("bm-tts")).unwrap(), b"binary");
        assert_eq!(
            std::fs::read(dir.path().join("libonnxruntime.so.1.2")).unwrap(),
            b"shared"
        );
        let link = std::fs::read_link(dir.path().join("libonnxruntime.so.1")).unwrap();
        assert_eq!(link, PathBuf::from("libonnxruntime.so.1.2"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("bm-tts"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111);
        }
    }

    #[test]
    fn path_traversal_entries_are_rejected() {
        assert!(safe_relative(Path::new("../escape")).is_err());
        assert!(safe_relative(Path::new("/etc/passwd")).is_err());
        assert_eq!(
            safe_relative(Path::new("./bm-tts")).unwrap(),
            PathBuf::from("bm-tts")
        );

        let mut raw = Vec::new();
        {
            let encoder = flate2::write::GzEncoder::new(&mut raw, flate2::Compression::default());
            let mut builder = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            {
                let gnu = header.as_gnu_mut().unwrap();
                let name = b"../escape";
                gnu.name[..name.len()].copy_from_slice(name);
            }
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(4);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, &b"evil"[..]).unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let error = extract_all(&raw, "evil.tar.gz", dir.path()).unwrap_err();
        assert!(error.to_string().contains("escapes"), "{error}");
        assert!(!dir.path().parent().unwrap().join("escape").exists());
    }
}
