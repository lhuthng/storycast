//! Engine model state: one check every screen and worker reads.
//!
//! The manifest pins the weights; the Hugging Face declaration pins where a
//! missing tree comes from. Workers fetch public files themselves; gated files
//! travel through a short-lived host grant that never exposes the HF token.

use crate::artifact::{self, manifest_hash};
use crate::voices::{self, HfFile, HfSource, VoiceStore};
use crate::Layout;
use bm_proto::{ModelState, ModelStatus};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The marker a render failure carries when a worker lost its model mid-run.
pub const REFUSAL_MARKER: &str = "model not ready";

#[derive(Debug)]
pub enum ModelError {
    Unauthorized(String),
    Unreachable(String),
    Corrupt(String),
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelError::Unauthorized(m) => write!(f, "Hugging Face login needed: {m}"),
            ModelError::Unreachable(m) => write!(f, "model source unreachable: {m}"),
            ModelError::Corrupt(m) => write!(f, "model files do not verify: {m}"),
        }
    }
}

impl std::error::Error for ModelError {}

impl Layout {
    /// Cheap disk state: manifest, file presence and sizes, voice store.
    pub fn model_status(&self) -> ModelStatus {
        status_at(&self.models_dir(), &self.engine)
    }

    /// The host's view, including a missing Hugging Face login.
    pub fn host_model_status(&self) -> ModelStatus {
        let disk = self.model_status();
        let release = crate::config::Settings::load(&self.settings()).models_release;
        host_view(disk, &release, hf_token().is_some())
    }

    /// Full verification of every manifest file's hash.
    pub fn verify_model(&self) -> ModelStatus {
        verify_model(self)
    }
}

/// The models directory under a worker root.
pub fn models_dir_in(root: &Path, engine: &str) -> std::path::PathBuf {
    root.join(crate::paths::ENGINES_DIR)
        .join(engine)
        .join("models")
}

/// Cheap state check for an engine's model directory.
pub fn status_at(models_dir: &Path, engine: &str) -> ModelStatus {
    if voices::store_kind(engine) == VoiceStore::None {
        return ModelStatus::ready(engine, None);
    }
    if !models_dir.is_dir() {
        return ModelStatus::new(engine, ModelState::Missing).with_missing("models/");
    }
    let doc = match read_manifest(models_dir) {
        Ok(doc) => doc,
        Err(_) => {
            return ModelStatus::new(engine, ModelState::Missing).with_missing("manifest.json")
        }
    };
    let Some(files) = doc.get("files").and_then(Value::as_object) else {
        return ModelStatus::new(engine, ModelState::Broken)
            .with_missing("manifest.json")
            .with_detail("manifest has no files list");
    };
    let hash = manifest_hash(&doc).ok();
    for (name, entry) in files {
        let path = models_dir.join(name);
        let Ok(meta) = std::fs::metadata(&path) else {
            return ModelStatus {
                hash,
                ..ModelStatus::new(engine, ModelState::Broken).with_missing(name.clone())
            };
        };
        if let Some(want) = entry.get("bytes").and_then(Value::as_u64) {
            if meta.len() != want {
                return ModelStatus {
                    hash,
                    ..ModelStatus::new(engine, ModelState::Broken)
                        .with_missing(name.clone())
                        .with_detail(format!(
                            "{name}: {want} bytes expected, {} found",
                            meta.len()
                        ))
                };
            }
        }
    }
    if !models_dir.join("voices.json").is_file() {
        return ModelStatus {
            hash,
            ..ModelStatus::new(engine, ModelState::Broken).with_missing("voices.json")
        };
    }
    let Some(hash) = hash else {
        return ModelStatus::new(engine, ModelState::Broken)
            .with_detail("manifest has no file hashes");
    };
    if let Some(expected) = expected_manifest_hash(engine) {
        if hash != expected {
            return ModelStatus {
                hash: Some(hash.clone()),
                ..ModelStatus::new(engine, ModelState::Outdated).with_detail(format!(
                    "manifest {} is not the pinned {}",
                    &hash[..12.min(hash.len())],
                    &expected[..12.min(expected.len())]
                ))
            };
        }
    }
    ModelStatus::ready(engine, Some(hash))
}

/// Full content verification: every manifest file's sha256, the voice store,
/// and the pinned manifest hash.
pub fn verify_model(layout: &Layout) -> ModelStatus {
    let engine = layout.engine.as_str();
    if voices::store_kind(engine) == VoiceStore::None {
        return ModelStatus::ready(engine, None);
    }
    let dir = layout.models_dir();
    let base = status_at(&dir, engine);
    if base.state == ModelState::Missing {
        return base;
    }
    if base.state == ModelState::Broken && base.hash.is_none() {
        return base;
    }
    let Ok(doc) = read_manifest(&dir) else {
        return ModelStatus::new(engine, ModelState::Broken).with_missing("manifest.json");
    };
    let Some(files) = doc.get("files").and_then(Value::as_object) else {
        return ModelStatus::new(engine, ModelState::Broken).with_missing("manifest.json");
    };
    for (name, entry) in files {
        let Some(want) = entry.get("sha256").and_then(Value::as_str) else {
            return ModelStatus::new(engine, ModelState::Broken)
                .with_missing(name.clone())
                .with_detail(format!("{name}: manifest has no sha256"));
        };
        let path = dir.join(name);
        let got = match artifact::sha256_file(&path) {
            Ok(g) => g,
            Err(_) => {
                return ModelStatus::new(engine, ModelState::Broken).with_missing(name.clone())
            }
        };
        if got != want {
            return ModelStatus::new(engine, ModelState::Broken)
                .with_missing(name.clone())
                .with_detail(format!("{name}: sha256 does not match the manifest"));
        }
    }
    if !layout.tts_voices().is_file() {
        return ModelStatus::new(engine, ModelState::Broken).with_missing("voices.json");
    }
    let hash = manifest_hash(&doc).ok();
    if let (Some(have), Some(want)) = (&hash, expected_manifest_hash(engine)) {
        if *have != want {
            return ModelStatus {
                hash,
                ..ModelStatus::new(engine, ModelState::Outdated)
            };
        }
    }
    ModelStatus::ready(engine, hash)
}

/// The host overlays `NeedsLogin` on a missing gated model until it has a
/// token or a release bundle that needs no HF login.
pub fn host_view(disk: ModelStatus, release: &str, has_token: bool) -> ModelStatus {
    let gated = voices::hf_source(&disk.engine).is_some_and(|s| s.gated);
    if disk.state == ModelState::Missing && gated && release.trim().is_empty() && !has_token {
        return ModelStatus {
            state: ModelState::NeedsLogin,
            ..disk
        };
    }
    disk
}

/// A worker cannot sign in itself: a missing gated model asks the host for a
/// downloadable grant instead.
pub fn worker_view(disk: ModelStatus) -> ModelStatus {
    let gated = voices::hf_source(&disk.engine).is_some_and(|s| s.gated);
    if gated
        && matches!(
            disk.state,
            ModelState::Missing | ModelState::Broken | ModelState::Outdated
        )
    {
        return ModelStatus {
            state: ModelState::NeedsGrant,
            ..disk
        };
    }
    disk
}

/// The worker's model state from its root and engine.
pub fn worker_status_at(root: &Path, engine: &str) -> ModelStatus {
    worker_view(status_at(&models_dir_in(root, engine), engine))
}

/// Read `HF_TOKEN` or the standard Hugging Face CLI token file.
pub fn hf_token() -> Option<String> {
    if let Ok(token) = std::env::var("HF_TOKEN") {
        let t = token.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    for rel in [".cache/huggingface/token", ".huggingface/token"] {
        if let Ok(text) = std::fs::read_to_string(home.join(rel)) {
            let t = text.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

/// The manifest hash a declaration pins, over the same fields a bake records.
pub fn expected_manifest_hash(engine: &str) -> Option<String> {
    let source = voices::hf_source(engine)?;
    manifest_hash(&manifest_doc(source)).ok()
}

/// The manifest a downloaded HF tree gets, matching the bake's shape.
pub fn manifest_doc(source: &HfSource) -> Value {
    let mut files = serde_json::Map::new();
    for f in source.files {
        files.insert(
            f.name.to_string(),
            json!({ "bytes": f.bytes, "sha256": f.sha256 }),
        );
    }
    json!({
        "_note": "Pinned Hugging Face model files.",
        "files": files,
    })
}

/// The direct download URL for one declared file.
pub fn hf_url(source: &HfSource, file: &HfFile) -> String {
    format!(
        "https://huggingface.co/{}/resolve/{}/{}",
        source.repo, source.revision, file.remote
    )
}

/// Download a public model directly from Hugging Face, or a gated one with the
/// host's token. The caller supplies the token only on the host.
pub fn download_hf_model(
    layout: &Layout,
    token: Option<&str>,
    mut progress: impl FnMut(&str, u64, Option<u64>),
) -> Result<ModelStatus, ModelError> {
    let engine = layout.engine.as_str();
    let source = voices::hf_source(engine)
        .ok_or_else(|| ModelError::Unreachable(format!("{engine} has no Hugging Face source")))?;
    download_source(
        layout,
        source,
        |file| hf_url(source, file),
        token,
        &mut progress,
    )
}

/// Fetch a model tree through an inductor grant proxy. The proxy adds the host
/// token upstream; the worker sends no credentials.
pub fn fetch_from_base(
    layout: &Layout,
    base: &str,
    mut progress: impl FnMut(&str, u64, Option<u64>),
) -> Result<ModelStatus, ModelError> {
    let engine = layout.engine.as_str();
    let source = voices::hf_source(engine)
        .ok_or_else(|| ModelError::Unreachable(format!("{engine} has no Hugging Face source")))?;
    let base = base.trim_end_matches('/');
    download_source(
        layout,
        source,
        |file| format!("{base}/{}", file.name),
        None,
        &mut progress,
    )
}

fn download_source(
    layout: &Layout,
    source: &HfSource,
    url_for: impl Fn(&HfFile) -> String,
    token: Option<&str>,
    progress: &mut dyn FnMut(&str, u64, Option<u64>),
) -> Result<ModelStatus, ModelError> {
    let dir = layout.models_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| ModelError::Unreachable(format!("{}: {e}", dir.display())))?;
    for file in source.files {
        let dest = dir.join(file.name);
        let url = url_for(file);
        fetch_file(
            &url,
            token,
            &dest,
            file.sha256,
            file.bytes,
            &mut |done, total| progress(file.name, done, total),
        )?;
    }
    write_hf_manifest(layout, source)?;
    crate::pool::ensure_voice_store(layout);
    let status = verify_model(layout);
    if status.state != ModelState::Ready {
        return Err(ModelError::Corrupt(status.headline()));
    }
    Ok(status)
}

/// Write the pinned manifest beside the downloaded files.
pub fn write_hf_manifest(layout: &Layout, source: &HfSource) -> Result<(), ModelError> {
    let text = serde_json::to_string_pretty(&manifest_doc(source))
        .map_err(|e| ModelError::Corrupt(e.to_string()))?;
    crate::atomic_write(&layout.models_dir().join("manifest.json"), &text)
        .map_err(|e| ModelError::Corrupt(e.to_string()))
}

/// Stream one file to `dest`, verify its size and sha256, then rename it in.
pub fn fetch_file(
    url: &str,
    token: Option<&str>,
    dest: &Path,
    expected_sha: &str,
    expected_bytes: u64,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), ModelError> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(1800))
        .build()
        .map_err(|e| ModelError::Unreachable(e.to_string()))?;
    let mut req = client.get(url);
    if let Some(t) = token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(t);
    }
    let mut resp = req
        .send()
        .map_err(|e| ModelError::Unreachable(format!("{url}: {e}")))?;
    if matches!(resp.status().as_u16(), 401 | 403) {
        return Err(ModelError::Unauthorized(format!(
            "{url}: HTTP {}",
            resp.status().as_u16()
        )));
    }
    if !resp.status().is_success() {
        return Err(ModelError::Unreachable(format!(
            "{url}: HTTP {}",
            resp.status().as_u16()
        )));
    }
    let total = resp.content_length();
    let parent = dest.parent().unwrap_or(Path::new("."));
    let _ = std::fs::create_dir_all(parent);
    let tmp = dest.with_extension(format!("part-{}", std::process::id()));
    let mut file = std::fs::File::create(&tmp)
        .map_err(|e| ModelError::Unreachable(format!("{}: {e}", tmp.display())))?;
    let mut buf = vec![0u8; 1 << 20];
    let mut done: u64 = 0;
    loop {
        let n = match resp.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ModelError::Unreachable(format!("{url}: {e}")));
            }
        };
        if n == 0 {
            break;
        }
        if let Err(e) = file.write_all(&buf[..n]) {
            let _ = std::fs::remove_file(&tmp);
            return Err(ModelError::Unreachable(format!("{}: {e}", tmp.display())));
        }
        done += n as u64;
        on_progress(done, total);
    }
    if let Err(e) = file.flush() {
        let _ = std::fs::remove_file(&tmp);
        return Err(ModelError::Unreachable(format!("{}: {e}", tmp.display())));
    }
    drop(file);
    if done != expected_bytes {
        let _ = std::fs::remove_file(&tmp);
        return Err(ModelError::Corrupt(format!(
            "{url}: {done} bytes, expected {expected_bytes}"
        )));
    }
    match artifact::sha256_file(&tmp) {
        Ok(got) if got == expected_sha => {}
        Ok(got) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(ModelError::Corrupt(format!(
                "{url}: sha256 {got}, expected {expected_sha}"
            )));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(ModelError::Corrupt(format!("{}: {e}", tmp.display())));
        }
    }
    std::fs::rename(&tmp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        ModelError::Unreachable(format!("{}: {e}", dest.display()))
    })
}

/// A random enough session id for a one-model download grant.
pub fn new_grant_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.update(nanos.to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(SEQ.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    h.finalize()[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_manifest(models_dir: &Path) -> Result<Value, ()> {
    let text = std::fs::read_to_string(models_dir.join("manifest.json")).map_err(|_| ())?;
    serde_json::from_str(&text).map_err(|_| ())
}

#[cfg(test)]
mod tests;
