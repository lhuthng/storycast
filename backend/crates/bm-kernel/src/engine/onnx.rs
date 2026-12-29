//! Shared ONNX TTS runtime: maintains a process-wide pool of `bm-tts`
//! sidecars and caches resampled voice-pack clips under `.bm/cache/voices/`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};

use super::DriverError;

const SIDECAR_IDLE_TTL: Duration = Duration::from_secs(180);
const REAPER_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SidecarKey {
    engine_name: String,
    models_dir: PathBuf,
    voices_file: PathBuf,
}

struct PooledSidecar {
    child: Child,
    port: u16,
    last_used: Instant,
}

impl Drop for PooledSidecar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static SIDECAR_POOL: OnceLock<Mutex<HashMap<SidecarKey, PooledSidecar>>> = OnceLock::new();
static REAPER_STARTED: OnceLock<()> = OnceLock::new();
static VOICES_FILE_LOCK: Mutex<()> = Mutex::new(());

fn sidecar_pool() -> &'static Mutex<HashMap<SidecarKey, PooledSidecar>> {
    SIDECAR_POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn ensure_reaper() {
    REAPER_STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("bm-tts-reaper".to_owned())
            .spawn(|| loop {
                std::thread::sleep(REAPER_INTERVAL);
                if let Ok(mut pool) = sidecar_pool().lock() {
                    reap_expired(&mut pool);
                }
            });
    });
}

fn reap_expired(pool: &mut HashMap<SidecarKey, PooledSidecar>) {
    pool.retain(|_, sc| {
        sc.last_used.elapsed() < SIDECAR_IDLE_TTL && sc.child.try_wait().ok().flatten().is_none()
    });
}

/// Shuts down all pooled `bm-tts` sidecar processes immediately.
#[allow(dead_code)]
pub(crate) fn evict_sidecars() {
    if let Some(pool) = SIDECAR_POOL.get() {
        if let Ok(mut guard) = pool.lock() {
            guard.clear();
        }
    }
}

pub(super) struct OnnxDriver {
    engine_name: String,
    model_dir: PathBuf,
    cache_dir: PathBuf,
    languages: Vec<String>,
    client: reqwest::blocking::Client,
}

impl OnnxDriver {
    pub(super) fn new(engine_name: String, model_dir: PathBuf, languages: Vec<String>) -> Self {
        let cache_dir = shared_voice_cache(&model_dir, &engine_name);
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(300))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self {
            engine_name,
            model_dir,
            cache_dir,
            languages,
            client,
        }
    }

    pub(super) fn exchange(&self, op: &str, body: &Value) -> Result<Value, DriverError> {
        match op {
            "describe" => Ok(self.describe()),
            "voices" => Ok(self.list_voices()),
            "prepare" => self.prepare(body),
            "status" => Ok(json!({
                "ok": true,
                "state": body.get("state").cloned().unwrap_or(Value::Null),
                "ready": true,
            })),
            "speak" => self.speak(body),
            other => Err(DriverError::Refused {
                code: Some("bad_request".to_owned()),
                message: format!("unknown op {other:?}"),
            }),
        }
    }

    fn describe(&self) -> Value {
        let langs = if !self.languages.is_empty() {
            self.languages.clone()
        } else if self.model_dir.join("models/sea_g2p.bin").is_file() {
            vec!["vi-VN".to_owned()]
        } else {
            vec!["en-US".to_owned()]
        };
        json!({
            "ok": true,
            "languages": langs,
            "tokens": [],
            "moods": {},
            "seed": true,
            "format": "wav",
            "chars_per_second": { "min": 1.0, "max": 1000.0 },
            "accepts": { "clips": true, "prompt": false },
        })
    }

    fn voices_file(&self) -> PathBuf {
        self.cache_dir.join("voices.json")
    }

    fn refs_dir(&self) -> PathBuf {
        self.cache_dir.join("refs")
    }

    fn list_voices(&self) -> Value {
        let path = self.model_dir.join("voices_tags.json");
        let mut listed = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let mut seen: BTreeSet<String> = listed
            .iter()
            .filter_map(|v| v.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect();
        for (id, entry) in self.load_model_presets() {
            if id.contains('/') {
                continue;
            }
            if seen.insert(id.clone()) {
                let mut tags = Vec::new();
                if let Some(gender) = entry
                    .get("gender")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|g| !g.is_empty())
                {
                    tags.push(gender.to_owned());
                }
                listed.push(json!({ "id": id, "name": id, "tags": tags }));
            }
        }
        json!({ "ok": true, "voices": listed })
    }

    fn load_model_presets(&self) -> BTreeMap<String, Value> {
        let models_dir = self.model_dir.join("models");
        let path = models_dir.join("voices.json");
        let Ok(bytes) = fs::read(&path) else {
            return BTreeMap::new();
        };
        let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
            return BTreeMap::new();
        };
        let mut out = BTreeMap::new();
        if let Some(map) = doc.get("presets").and_then(Value::as_object) {
            for (k, v) in map {
                let mut entry = v.clone();
                if let Some(rel) = entry.get("file").and_then(Value::as_str) {
                    let p = Path::new(rel);
                    if p.is_relative() {
                        let full = models_dir.join(p);
                        let abs = fs::canonicalize(&full).unwrap_or(full);
                        if let Some(obj) = entry.as_object_mut() {
                            obj.insert(
                                "file".to_owned(),
                                Value::String(abs.to_string_lossy().into_owned()),
                            );
                        }
                    }
                }
                out.insert(k.clone(), entry);
            }
        }
        out
    }

    fn load_presets(&self) -> BTreeMap<String, Value> {
        let mut presets = self.load_model_presets();
        let path = self.voices_file();
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(doc) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(map) = doc.get("presets").and_then(Value::as_object) {
                    for (k, v) in map {
                        presets.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        presets
    }

    fn save_presets(&self, presets: &BTreeMap<String, Value>) -> Result<(), String> {
        fs::create_dir_all(self.refs_dir()).map_err(|e| e.to_string())?;
        let target = self.voices_file();
        let mut tmp =
            tempfile::NamedTempFile::new_in(&self.cache_dir).map_err(|e| e.to_string())?;
        let bytes =
            serde_json::to_vec_pretty(&json!({ "presets": presets })).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut tmp, &bytes).map_err(|e| e.to_string())?;
        tmp.persist(&target).map_err(|e| e.error.to_string())?;
        Ok(())
    }

    fn ensure_ref_wav(&self, hash: &str, format: &str, raw: &[u8]) -> Result<PathBuf, String> {
        let refs = self.refs_dir();
        fs::create_dir_all(&refs).map_err(|e| e.to_string())?;
        let target = refs.join(format!("{hash}.wav"));
        if target.metadata().is_ok_and(|m| m.len() > 44) {
            return Ok(target);
        }
        let ext = if !format.is_empty() && format.chars().all(|c| c.is_ascii_alphanumeric()) {
            format
        } else {
            "wav"
        };
        let pid = std::process::id();
        let src = refs.join(format!(".tmp-{pid}-{hash}.{ext}"));
        let tmp_out = refs.join(format!(".tmp-{pid}-{hash}.out.wav"));
        fs::write(&src, raw).map_err(|e| format!("writing temp clip: {e}"))?;
        let ffmpeg = crate::mix::resolve_bin("ffmpeg");
        let output = Command::new(&ffmpeg)
            .args([
                "-y",
                "-v",
                "error",
                "-i",
                &src.to_string_lossy(),
                "-ar",
                "24000",
                "-ac",
                "1",
                "-c:a",
                "pcm_s16le",
                &tmp_out.to_string_lossy(),
            ])
            .output();
        let _ = fs::remove_file(&src);
        let output = match output {
            Ok(out) => out,
            Err(e) => {
                let _ = fs::remove_file(&tmp_out);
                return Err(format!("running ffmpeg for voice clip: {e}"));
            }
        };
        if !output.status.success() {
            let _ = fs::remove_file(&tmp_out);
            let err = String::from_utf8_lossy(&output.stderr);
            return Err(format!("ffmpeg resample failed: {}", err.trim()));
        }
        fs::rename(&tmp_out, &target).map_err(|e| format!("saving cached ref wav: {e}"))?;
        Ok(target)
    }

    fn prepare(&self, body: &Value) -> Result<Value, DriverError> {
        let voice = body
            .get("voice")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DriverError::Refused {
                code: Some("bad_request".to_owned()),
                message: "prepare needs a voice".to_owned(),
            })?;
        let clip = body
            .get("material")
            .and_then(|m| m.get("clips"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .ok_or_else(|| DriverError::Refused {
                code: Some("bad_material".to_owned()),
                message: "prepare needs at least one voice clip".to_owned(),
            })?;
        let hash = clip
            .get("hash")
            .and_then(Value::as_str)
            .ok_or_else(|| DriverError::Refused {
                code: Some("bad_material".to_owned()),
                message: "prepare clip needs hash".to_owned(),
            })?;
        let audio_b64 = clip
            .get("audio")
            .or_else(|| clip.get("bytes"))
            .and_then(Value::as_str)
            .ok_or_else(|| DriverError::Refused {
                code: Some("bad_material".to_owned()),
                message: "prepare clip needs base64 audio".to_owned(),
            })?;
        let format = clip.get("format").and_then(Value::as_str).unwrap_or("wav");
        let raw = base64::engine::general_purpose::STANDARD
            .decode(audio_b64)
            .map_err(|e| DriverError::Refused {
                code: Some("bad_material".to_owned()),
                message: format!("bad base64 audio: {e}"),
            })?;
        let ref_wav = self
            .ensure_ref_wav(hash, format, &raw)
            .map_err(|message| DriverError::Refused {
                code: Some("bad_material".to_owned()),
                message,
            })?;
        let abs = fs::canonicalize(&ref_wav).unwrap_or(ref_wav);
        let abs_str = abs.to_string_lossy().into_owned();
        let _guard = VOICES_FILE_LOCK.lock().ok();
        let mut presets = self.load_presets();
        let changed = presets
            .get(voice)
            .and_then(|v| v.get("file"))
            .and_then(Value::as_str)
            != Some(abs_str.as_str());
        if changed {
            presets.insert(
                voice.to_owned(),
                json!({
                    "description": format!("Cached clip {} for {voice}", &hash[..hash.len().min(12)]),
                    "file": abs_str,
                }),
            );
            self.save_presets(&presets)
                .map_err(|message| DriverError::Refused {
                    code: Some("bad_material".to_owned()),
                    message,
                })?;
        }
        Ok(json!({
            "ok": true,
            "state": { "voice": voice, "clip": hash },
            "ready": true,
        }))
    }

    fn resolved_voices_path(&self) -> PathBuf {
        let cached = self.voices_file();
        if cached.is_file() {
            return fs::canonicalize(&cached).unwrap_or(cached);
        }
        let _guard = VOICES_FILE_LOCK.lock().ok();
        if cached.is_file() {
            return fs::canonicalize(&cached).unwrap_or(cached);
        }
        let presets = self.load_presets();
        if self.save_presets(&presets).is_ok() {
            return fs::canonicalize(&cached).unwrap_or(cached);
        }
        let fallback = self.model_dir.join("models/voices.json");
        fs::canonicalize(&fallback).unwrap_or(fallback)
    }

    fn ensure_sidecar(&self) -> Result<(SidecarKey, u16), DriverError> {
        ensure_reaper();
        let models_dir = canonical_models_dir(&self.model_dir);
        let voices_path = self.resolved_voices_path();
        let key = SidecarKey {
            engine_name: self.engine_name.clone(),
            models_dir: models_dir.clone(),
            voices_file: voices_path.clone(),
        };
        let mut pool = sidecar_pool()
            .lock()
            .map_err(|_| DriverError::Transport("the onnx sidecar pool lock is poisoned".to_owned()))?;
        reap_expired(&mut pool);
        if let Some(sc) = pool.get_mut(&key) {
            if sc.child.try_wait().ok().flatten().is_none() {
                sc.last_used = Instant::now();
                return Ok((key, sc.port));
            }
            pool.remove(&key);
        }
        let bin = find_bm_tts(&self.model_dir).ok_or_else(|| {
            DriverError::Transport(format!(
                "shared ONNX runtime binary `bm-tts` not found for engine {:?}",
                self.engine_name
            ))
        })?;
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| DriverError::Transport(format!("picking sidecar port: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| DriverError::Transport(e.to_string()))?
            .port();
        drop(listener);
        let mut cmd = Command::new(&bin);
        let resolved = fs::canonicalize(&bin).unwrap_or_else(|_| bin.clone());
        if let Some(parent) = resolved.parent() {
            prepend_lib_path(&mut cmd, parent);
        }
        #[cfg(target_os = "linux")]
        cmd.env("MALLOC_ARENA_MAX", "2");
        cmd.env("BM_TTS_EXIT_ON_STDIN_EOF", "1");
        let threads = std::env::var("BM_TTS_THREADS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(|n| (n.get() / 2).clamp(1, 8))
                    .unwrap_or(4)
            });
        cmd.args([
            "--bind",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--models",
            &models_dir.to_string_lossy(),
            "--voices",
            &voices_path.to_string_lossy(),
            "--threads",
            &threads.to_string(),
        ]);
        let dict = models_dir.join("sea_g2p.bin");
        if dict.is_file() {
            cmd.args([
                "--codec",
                &models_dir.to_string_lossy(),
                "--dict",
                &dict.to_string_lossy(),
            ]);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| DriverError::Transport(format!("starting {}: {e}", bin.display())))?;
        let health_url = format!("http://127.0.0.1:{port}/health");
        let deadline = Instant::now() + Duration::from_secs(180);
        let probe = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(DriverError::Transport(format!(
                    "the bm-tts sidecar exited with {status}"
                )));
            }
            if probe
                .get(&health_url)
                .send()
                .is_ok_and(|r| r.status().is_success())
            {
                pool.insert(
                    key.clone(),
                    PooledSidecar {
                        child,
                        port,
                        last_used: Instant::now(),
                    },
                );
                return Ok((key, port));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let _ = child.kill();
        let _ = child.wait();
        Err(DriverError::Transport(
            "the bm-tts sidecar did not become ready in 180 s".to_owned(),
        ))
    }

    pub(super) fn speak_raw(
        &self,
        body: &Value,
    ) -> Result<(Vec<u8>, String, Option<f64>), DriverError> {
        let voice = body
            .get("voice")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| DriverError::Refused {
                code: Some("bad_request".to_owned()),
                message: "speak needs a voice".to_owned(),
            })?;
        let text = body
            .get("text")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| DriverError::Refused {
                code: Some("bad_request".to_owned()),
                message: "speak needs text".to_owned(),
            })?;
        let (key, port) = self.ensure_sidecar()?;
        let controls = body.get("controls").and_then(Value::as_object);
        let default_temperature = if self.engine_name == "chatterbox" {
            0.55
        } else {
            0.8
        };
        let temperature = controls
            .and_then(|c| c.get("temperature"))
            .and_then(Value::as_f64)
            .unwrap_or(default_temperature);
        let mut req = json!({
            "text": text,
            "voice": voice,
            "temperature": temperature,
        });
        if let Some(seed) = body.get("seed").and_then(Value::as_u64) {
            req["seed"] = json!(seed);
        }
        if let Some(expr) = controls
            .and_then(|c| c.get("expression"))
            .and_then(Value::as_array)
        {
            let tags: Vec<&str> = expr.iter().filter_map(Value::as_str).collect();
            req["expression"] = json!(tags);
        }
        let resp = self
            .client
            .post(format!("http://127.0.0.1:{port}/infer"))
            .json(&req)
            .send()
            .map_err(|e| DriverError::Transport(format!("bm-tts /infer: {e}")))?;
        let status = resp.status();
        let bytes = resp
            .bytes()
            .map_err(|e| DriverError::Transport(format!("reading bm-tts audio: {e}")))?;
        if let Ok(mut pool) = sidecar_pool().lock() {
            if let Some(sc) = pool.get_mut(&key) {
                sc.last_used = Instant::now();
            }
        }
        if !status.is_success() {
            let raw = String::from_utf8_lossy(&bytes);
            let message = serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| raw.into_owned());
            let code = if status.is_client_error() {
                "bad_request"
            } else {
                "bad_audio"
            };
            return Err(DriverError::Refused {
                code: Some(code.to_owned()),
                message,
            });
        }
        Ok((bytes.to_vec(), "wav".to_owned(), None))
    }

    fn speak(&self, body: &Value) -> Result<Value, DriverError> {
        let (bytes, format, _) = self.speak_raw(body)?;
        Ok(json!({
            "ok": true,
            "audio": base64::engine::general_purpose::STANDARD.encode(&bytes),
            "format": format,
        }))
    }
}

fn canonical_models_dir(model_dir: &Path) -> PathBuf {
    let models = model_dir.join("models");
    fs::canonicalize(&models).unwrap_or(models)
}

/// Shared host voice-reference cache: `<root>/.bm/cache/voices/<engine>/`.
fn shared_voice_cache(model_dir: &Path, engine_name: &str) -> PathBuf {
    // Follow the symlinked `models` dir in worker job temp roots back to the
    // persistent worker root so sidecars and cached ref WAVs survive across jobs.
    let models = canonical_models_dir(model_dir);
    if let Some(root) = models
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        return root.join(".bm/cache/voices").join(engine_name);
    }
    if let Some(root) = model_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        return root.join(".bm/cache/voices").join(engine_name);
    }
    std::env::temp_dir().join("bm-voice-cache").join(engine_name)
}

/// Prepends `dir` to the dynamic loader path so libraries beside `bm-tts`
/// (`libonnxruntime.so.1` / `libonnxruntime.dylib`) are always found.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn prepend_lib_path(cmd: &mut Command, dir: &Path) {
    #[cfg(target_os = "linux")]
    let var = "LD_LIBRARY_PATH";
    #[cfg(target_os = "macos")]
    let var = "DYLD_LIBRARY_PATH";
    let mut paths = vec![dir.to_path_buf()];
    if let Some(existing) = std::env::var_os(var) {
        paths.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        cmd.env(var, joined);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn prepend_lib_path(_cmd: &mut Command, _dir: &Path) {}

/// Locates the shared `bm-tts` binary: `BM_TTS_BIN` env, `.bm/bin/bm-tts`,
/// `PATH`, or fallback `<model_dir>/runtime/bm-tts`.
fn find_bm_tts(model_dir: &Path) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("BM_TTS_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(root) = model_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
    {
        let shared = root.join(".bm/bin/bm-tts");
        if shared.is_file() {
            return Some(shared);
        }
    }
    if let Some(home) = std::env::var_os("BM_HOME") {
        if !home.is_empty() {
            let candidate = Path::new(&home).join(".bm/bin/bm-tts");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            let candidate = Path::new(&home).join(".storycast/.bm/bin/bm-tts");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let on_path = crate::mix::resolve_bin("bm-tts");
    if on_path.is_file() {
        return Some(on_path);
    }
    let direct = model_dir.join("bm-tts");
    if direct.is_file() {
        return Some(direct);
    }
    let legacy = model_dir.join("runtime/bm-tts");
    if legacy.is_file() {
        return Some(legacy);
    }
    None
}
