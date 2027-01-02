//! A TTS engine: its manifest, its driver, and the voice registry. A voice
//! pack is a model-neutral origin that adds voices to the registry.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::keys::{Hash32, Key, KeyBuilder};
use crate::secrets::Secrets;

mod load;
mod onnx;
pub(crate) mod voice_pack;

pub(crate) use load::load_engine;
#[allow(unused_imports)]
pub(crate) use onnx::evict_sidecars;

/// One voice of the registry: the driver's own, or one of a voice pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voice {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub languages: Vec<String>,
    pub tags: Vec<String>,
}

/// The characters a second of a voice holds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rate {
    pub min: f64,
    pub max: f64,
}

impl Default for Rate {
    fn default() -> Rate {
        Rate {
            min: 1.0,
            max: 1000.0,
        }
    }
}

/// The voice material a driver accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Accepts {
    #[serde(default)]
    pub clips: bool,
    #[serde(default)]
    pub prompt: bool,
}

/// What the driver says it can do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Describe {
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub tokens: Vec<String>,
    #[serde(default = "empty_moods")]
    pub moods: Value,
    #[serde(default = "yes")]
    pub seed: bool,
    #[serde(default = "wav")]
    pub format: String,
    #[serde(default)]
    pub chars_per_second: Rate,
    #[serde(default)]
    pub accepts: Accepts,
}

fn empty_moods() -> Value {
    json!({})
}

fn yes() -> bool {
    true
}

fn wav() -> String {
    "wav".to_owned()
}

/// One clip of a packed voice, by its content hash and format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clip {
    pub hash: Hash32,
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The audio material of a packed voice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Material {
    Clips(Vec<(Clip, PathBuf)>),
    Prompt(String),
}

impl Material {
    /// The part of the material that fixes the engine key.
    pub fn key_json(&self) -> Value {
        match self {
            Material::Clips(clips) => json!({
                "clips": clips.iter().map(|(clip, _)| clip).collect::<Vec<_>>(),
            }),
            Material::Prompt(text) => json!({ "prompt": text }),
        }
    }

    fn request_json(&self) -> Result<Value, DriverError> {
        match self {
            Material::Clips(clips) => {
                let mut out = Vec::with_capacity(clips.len());
                for (clip, path) in clips {
                    let bytes = std::fs::read(path).map_err(|e| DriverError::Refused {
                        code: Some("bad_material".to_owned()),
                        message: format!("reading {}: {e}", path.display()),
                    })?;
                    let mut item = json!({
                        "hash": clip.hash,
                        "format": clip.format,
                        "audio": base64::engine::general_purpose::STANDARD.encode(&bytes),
                    });
                    if let Some(text) = &clip.text {
                        item["text"] = json!(text);
                    }
                    out.push(item);
                }
                Ok(json!({ "clips": out }))
            }
            Material::Prompt(text) => Ok(json!({ "prompt": text })),
        }
    }
}

/// Where an engine's model weights live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    HuggingFace,
    R2,
    Local,
}

/// One model file of a weight source, pinned by name (and optionally size/hash).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightFile {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// Declarative weight source on `model.lua`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeightSource {
    pub kind: SourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<WeightFile>,
}

/// Reads an engine's `model.lua` manifest as JSON without starting its driver.
pub(crate) fn manifest(path: &Path) -> Result<Value> {
    let at = path.display().to_string();
    let source = std::fs::read_to_string(path).with_context(|| format!("reading {at}"))?;
    let vm = crate::lua::Vm::new(crate::lua::Limits::default())
        .map_err(|error| anyhow!("{at}: {error}"))?;
    crate::host::globals(&vm).map_err(|error| anyhow!("{at}: {error}"))?;
    let chunk = vm.load(&at, &source).map_err(|error| anyhow!("{error}"))?;
    let value = vm
        .call(&chunk, vec![])
        .map_err(|error| anyhow!("{at}: {error}"))?
        .ok_or_else(|| anyhow!("{at}: the manifest returns a table"))?;
    vm.object_from_lua(&value)
        .map_err(|error| anyhow!("{at}: {error}"))
}

/// Which shared runtime executes an engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    /// Legacy or custom command array (`command = { ... }`).
    #[default]
    Command,
    /// Shared ONNX runtime (`bm-tts`) with lazy voice-ref caching.
    Onnx,
    /// Shared Python runtime (`python3 <entry>`).
    Python,
}

/// One backend entry in an engine manifest (`backends = { ... }` or legacy `runtime = { ... }`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineRuntime {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub kind: RuntimeKind,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weights: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precision: Option<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
}

impl EngineRuntime {
    /// Human-readable identifier for this backend.
    pub fn backend_id(&self) -> &str {
        if let Some(id) = self.id.as_deref().filter(|s| !s.trim().is_empty()) {
            return id;
        }
        match self.kind {
            RuntimeKind::Onnx => "onnx",
            RuntimeKind::Python => "python",
            RuntimeKind::Command => "command",
        }
    }

    /// Precision/quantization tier label for this backend (defaults to `"default"`).
    pub fn precision_id(&self) -> &str {
        self.precision
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
    }

    /// Directory containing this backend's model weights.
    pub fn weights_dir(&self, engine_dir: &Path) -> PathBuf {
        match self.weights.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(rel) => engine_dir.join(rel),
            None => engine_dir.to_path_buf(),
        }
    }
}

/// Returns whether `backend` matches the current OS/architecture filter.
pub(crate) fn backend_platform_ok(backend: &EngineRuntime) -> bool {
    if backend.platforms.is_empty() {
        return true;
    }
    let current = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    backend.platforms.iter().any(|p| {
        let p = p.trim().to_ascii_lowercase();
        p == "any"
            || p == current
            || p == std::env::consts::OS
            || (p == "macos-aarch64" && current == "macos-aarch64")
    })
}

/// Returns whether every CLI listed in `backend.requires` is available on `PATH`.
pub(crate) fn backend_requires_ok(backend: &EngineRuntime) -> bool {
    backend.requires.iter().all(|req| {
        let req = req.trim();
        req.is_empty() || crate::mix::resolve_bin(req).is_file() || has_on_path(req)
    })
}

fn has_on_path(bin: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(bin);
        candidate.is_file()
            || (cfg!(windows) && dir.join(format!("{bin}.exe")).is_file())
    })
}

/// Parses `backends = { ... }` from a `model.lua` manifest JSON object,
/// falling back to a single-element list from legacy `runtime = { ... }`.
pub(crate) fn parse_backends(object: &serde_json::Map<String, Value>) -> Result<Vec<EngineRuntime>> {
    if let Some(Value::Array(items)) = object.get("backends") {
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let rt: EngineRuntime = serde_json::from_value(item.clone())
                .map_err(|e| anyhow!("model.lua: backends[{i}]: {e}"))?;
            out.push(rt);
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }
    let runtime: EngineRuntime = serde_json::from_value(
        object
            .get("runtime")
            .cloned()
            .context("model.lua: an engine names its `runtime` or `backends`")?,
    )
    .map_err(|e| anyhow!("model.lua: runtime: {e}"))?;
    Ok(vec![runtime])
}

/// Picks the best runnable backend for this worker from `model.lua`.
/// Honors `preferred` (or `STORYCAST_BACKEND_<ENGINE>`) when provided.
pub(crate) fn select_backend(
    engine_name: &str,
    backends: &[EngineRuntime],
    dir: &Path,
    preferred: Option<&str>,
    has_bm_tts: bool,
) -> Result<EngineRuntime> {
    if backends.is_empty() {
        bail!("model.lua: engine {engine_name:?} defines no backends");
    }
    let env_key = format!(
        "STORYCAST_BACKEND_{}",
        engine_name.to_ascii_uppercase().replace('-', "_")
    );
    let env_pref = std::env::var(&env_key).ok();
    let want = preferred
        .filter(|s| !s.trim().is_empty())
        .or_else(|| env_pref.as_deref().filter(|s| !s.trim().is_empty()));
    if let Some(id) = want {
        return backends
            .iter()
            .find(|b| b.backend_id().eq_ignore_ascii_case(id))
            .cloned()
            .with_context(|| {
                let avail: Vec<&str> = backends.iter().map(EngineRuntime::backend_id).collect();
                format!(
                    "engine {engine_name:?} has no backend {id:?} (available: {})",
                    avail.join(", ")
                )
            });
    }
    if backends.len() == 1 {
        return Ok(backends[0].clone());
    }
    if let Some(found) = backends
        .iter()
        .find(|b| backend_runnable(b, dir, has_bm_tts))
    {
        return Ok(found.clone());
    }
    Ok(backends[0].clone())
}

pub(crate) fn select_backend_for_precision(
    engine_name: &str,
    backends: &[EngineRuntime],
    dir: &Path,
    preferred: Option<&str>,
    precision: Option<&str>,
    has_bm_tts: bool,
) -> Result<EngineRuntime> {
    if preferred.is_none() {
        let env_key = format!(
            "STORYCAST_BACKEND_{}",
            engine_name.to_ascii_uppercase().replace('-', "_")
        );
        let has_env = std::env::var(&env_key).is_ok_and(|v| !v.trim().is_empty());
        if !has_env {
            if let Some(prec) = precision
                .map(str::trim)
                .filter(|p| !p.is_empty() && *p != "default")
            {
                if let Some(found) = backends.iter().find(|b| {
                    b.precision_id().eq_ignore_ascii_case(prec)
                        && backend_runnable(b, dir, has_bm_tts)
                }) {
                    return Ok(found.clone());
                }
            }
        }
    }
    select_backend(engine_name, backends, dir, preferred, has_bm_tts)
}

pub(crate) fn backend_runnable(backend: &EngineRuntime, dir: &Path, has_bm_tts: bool) -> bool {
    if !backend_platform_ok(backend) || !backend_requires_ok(backend) {
        return false;
    }
    let weights_ok = backend.weights.is_none() || backend.weights_dir(dir).is_dir();
    if !weights_ok {
        return false;
    }
    match backend.kind {
        RuntimeKind::Onnx => has_bm_tts,
        RuntimeKind::Python => backend
            .entry
            .as_deref()
            .is_some_and(|e| dir.join(e).is_file()),
        RuntimeKind::Command => backend
            .command
            .first()
            .is_some_and(|prog| !prog.trim().is_empty()),
    }
}

/// How a driver call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    /// The process could not be started or did not answer with JSON.
    Transport(String),
    /// The driver answered `{"ok": false, ...}`.
    Refused {
        code: Option<String>,
        message: String,
    },
}

impl DriverError {
    pub fn message(&self) -> String {
        match self {
            DriverError::Transport(message) => message.clone(),
            DriverError::Refused { message, .. } => message.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ProcessKey {
    command: Vec<String>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
}

type SharedProcess = Arc<Mutex<Option<Process>>>;
type ProcessPoolMap = std::collections::HashMap<ProcessKey, SharedProcess>;

static PROCESS_POOL: std::sync::OnceLock<Mutex<ProcessPoolMap>> = std::sync::OnceLock::new();

fn pooled_process(command: &[String], cwd: &Path, env: &[(String, String)]) -> SharedProcess {
    if cfg!(test) {
        return Arc::new(Mutex::new(None));
    }
    let pool = PROCESS_POOL.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let key = ProcessKey {
        command: command.to_vec(),
        cwd: cwd.to_path_buf(),
        env: env.to_vec(),
    };
    let mut map = pool.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|k, _| k.cwd.is_dir());
    map.entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(None)))
        .clone()
}

/// One language of the driver protocol: JSON lines on stdin and stdout.
struct ProcessDriver {
    command: Vec<String>,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    process: Arc<Mutex<Option<Process>>>,
}

struct Process {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl ProcessDriver {
    fn exchange(&self, request: &Value) -> Result<Value, DriverError> {
        let op = request.get("op").and_then(Value::as_str).unwrap_or("?");
        let mut line =
            serde_json::to_string(request).map_err(|e| DriverError::Transport(e.to_string()))?;
        line.push('\n');
        let mut guard = self
            .process
            .lock()
            .map_err(|_| DriverError::Transport("the engine driver lock is poisoned".to_owned()))?;
        if guard.is_none() {
            *guard = Some(self.start().map_err(DriverError::Transport)?);
        }
        let process = guard.as_mut().expect("a driver process");
        let result = (|| {
            process
                .stdin
                .write_all(line.as_bytes())
                .map_err(|e| DriverError::Transport(format!("the engine driver stdin: {e}")))?;
            process
                .stdin
                .flush()
                .map_err(|e| DriverError::Transport(format!("the engine driver stdin: {e}")))?;
            let mut answer = String::new();
            let read = process
                .stdout
                .read_line(&mut answer)
                .map_err(|e| DriverError::Transport(format!("the engine driver stdout: {e}")))?;
            if read == 0 {
                return Err(DriverError::Transport(format!(
                    "the engine driver stopped before answering {op}"
                )));
            }
            let value: Value = serde_json::from_str(&answer).map_err(|e| {
                DriverError::Transport(format!(
                    "the engine driver answered {op} with bad JSON: {e}"
                ))
            })?;
            if value.get("ok").and_then(Value::as_bool) == Some(true) {
                return Ok(value);
            }
            Err(DriverError::Refused {
                code: value.get("code").and_then(Value::as_str).map(str::to_owned),
                message: value
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("the engine driver refused the call")
                    .to_owned(),
            })
        })();
        if result.is_err() {
            *guard = None;
        }
        result
    }

    fn start(&self) -> Result<Process, String> {
        let Some(program) = self.command.first().filter(|name| !name.trim().is_empty()) else {
            return Err("the engine runtime has no command".to_owned());
        };
        let mut command = Command::new(program);
        command
            .args(&self.command[1..])
            .current_dir(&self.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (name, value) in &self.env {
            command.env(name, value);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("starting the engine driver {program:?}: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "the engine driver has no stdin".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "the engine driver has no stdout".to_owned())?;
        Ok(Process {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }
}

#[derive(Clone, Debug)]
struct Prepared {
    state: Value,
    ready: bool,
}

enum Driver {
    Process(ProcessDriver),
    Onnx(onnx::OnnxDriver),
}

impl Driver {
    fn exchange(&self, op: &str, body: &Value) -> Result<Value, DriverError> {
        match self {
            Driver::Process(p) => p.exchange(&request(op, body)),
            Driver::Onnx(o) => o.exchange(op, body),
        }
    }

    fn speak_raw(
        &self,
        body: &Value,
        default_format: &str,
    ) -> Result<(Vec<u8>, String, Option<f64>), DriverError> {
        match self {
            Driver::Onnx(o) => o.speak_raw(body),
            Driver::Process(p) => {
                let response = p.exchange(&request("speak", body))?;
                let audio = response
                    .get("audio")
                    .and_then(Value::as_str)
                    .ok_or_else(|| DriverError::Refused {
                        code: Some("bad_audio".to_owned()),
                        message: "the engine's answer has no audio".to_owned(),
                    })?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(audio)
                    .map_err(|e| DriverError::Refused {
                        code: Some("bad_audio".to_owned()),
                        message: format!("the engine's audio is not base64: {e}"),
                    })?;
                let format = response
                    .get("format")
                    .and_then(Value::as_str)
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or(default_format)
                    .to_owned();
                let duration = response.get("duration").and_then(Value::as_f64);
                Ok((bytes, format, duration))
            }
        }
    }
}

/// One TTS engine, as its `model.lua` says and its driver answers.
#[derive(Clone)]
pub struct Engine {
    pub name: String,
    pub runtime: EngineRuntime,
    pub source: Option<WeightSource>,
    pub describe: Describe,
    /// Every voice a cast may name: the driver's own and the accepted packs'.
    pub voices: Vec<Voice>,
    /// The manifest as JSON, for `ctx.model` in render steps.
    pub manifest: Value,
    materials: BTreeMap<String, Material>,
    prepared: Arc<Mutex<BTreeMap<String, Prepared>>>,
    driver: Arc<Driver>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("name", &self.name)
            .field("voices", &self.voices.len())
            .finish()
    }
}

fn request(op: &str, body: &Value) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("op".to_owned(), Value::String(op.to_owned()));
    if let Some(map) = body.as_object() {
        for (key, value) in map {
            object.insert(key.clone(), value.clone());
        }
    }
    Value::Object(object)
}

impl Engine {
    /// Reads an engine manifest, starts its driver and asks it to describe
    /// itself and list its voices.
    pub fn load(json: Value, dir: &Path, secrets: &Secrets) -> Result<Engine> {
        Self::load_with_precision(json, dir, secrets, None)
    }

    pub fn load_with_precision(
        json: Value,
        dir: &Path,
        secrets: &Secrets,
        precision: Option<&str>,
    ) -> Result<Engine> {
        let object = json
            .as_object()
            .ok_or_else(|| anyhow!("model.lua: the manifest returns a table"))?;
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .context("model.lua: the manifest names itself (`name`)")?
            .to_owned();
        let backends = parse_backends(object)?;
        let runtime = select_backend_for_precision(
            &name,
            &backends,
            dir,
            None,
            precision,
            crate::capability::bm_tts_available(),
        )?;
        let source: Option<WeightSource> = match object.get("source") {
            None | Some(Value::Null) => None,
            Some(val) => Some(
                serde_json::from_value(val.clone())
                    .map_err(|e| anyhow!("model.lua: source: {e}"))?,
            ),
        };
        let mut env = Vec::new();
        for secret in &runtime.secrets {
            let value = secrets.get(secret).with_context(|| {
                format!(
                    "model.lua: the engine wants the secret {secret:?} and the workspace has none"
                )
            })?;
            env.push((secret.clone(), value));
        }
        let driver = match runtime.kind {
            RuntimeKind::Onnx => Arc::new(Driver::Onnx(onnx::OnnxDriver::new(
                name.clone(),
                runtime.weights_dir(dir),
                runtime.languages.clone(),
                runtime.precision_id().to_owned(),
            ))),
            RuntimeKind::Python => {
                let entry = runtime
                    .entry
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .context("model.lua: python runtime needs `entry`")?;
                let mut command = vec!["python3".to_owned(), entry.to_owned()];
                command.extend(runtime.command.iter().cloned());
                let process = pooled_process(&command, dir, &env);
                Arc::new(Driver::Process(ProcessDriver {
                    command,
                    cwd: dir.to_path_buf(),
                    env,
                    process,
                }))
            }
            RuntimeKind::Command => {
                if runtime.command.is_empty() || runtime.command[0].trim().is_empty() {
                    bail!("model.lua: runtime.command names the driver program");
                }
                let process = pooled_process(&runtime.command, dir, &env);
                Arc::new(Driver::Process(ProcessDriver {
                    command: runtime.command.clone(),
                    cwd: dir.to_path_buf(),
                    env,
                    process,
                }))
            }
        };
        let described = driver
            .exchange("describe", &json!({}))
            .map_err(|e| anyhow!("model.lua: engine {name:?}: describe: {}", e.message()))?;
        let describe: Describe = serde_json::from_value(described)
            .map_err(|e| anyhow!("model.lua: engine {name:?}: describe: {e}"))?;
        if describe.format.trim().is_empty() {
            bail!("engine {name:?}: describe.format is a name");
        }
        let rate = describe.chars_per_second;
        if !(rate.min.is_finite() && rate.max.is_finite() && rate.min > 0.0 && rate.max >= rate.min)
        {
            bail!("engine {name:?}: describe.chars_per_second needs 0 < min <= max");
        }
        let listed = driver
            .exchange("voices", &json!({}))
            .map_err(|e| anyhow!("model.lua: engine {name:?}: voices: {}", e.message()))?;
        let voices = driver_voices(&listed, &describe)?;
        let mut seen = std::collections::BTreeSet::new();
        for voice in &voices {
            if !seen.insert(voice.id.clone()) {
                bail!("engine {name:?} lists voice {:?} twice", voice.id);
            }
        }
        Ok(Engine {
            name,
            runtime,
            source,
            describe,
            voices,
            manifest: json,
            materials: BTreeMap::new(),
            prepared: Arc::new(Mutex::new(BTreeMap::new())),
            driver,
        })
    }

    /// Adds the voices of one voice pack that the driver accepts.
    pub fn add_voice_pack(&mut self, voices: Vec<(Voice, Material)>) -> Result<()> {
        for (new_voice, material) in voices {
            if !self.accepts(&material) {
                continue;
            }
            if self.voices.iter().any(|voice| voice.id == new_voice.id) {
                bail!("voice {:?} is listed twice", new_voice.id);
            }
            self.voices.push(new_voice.clone());
            self.materials.insert(new_voice.id, material);
        }
        self.voices.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(())
    }

    fn accepts(&self, material: &Material) -> bool {
        match material {
            Material::Clips(_) => self.describe.accepts.clips,
            Material::Prompt(_) => self.describe.accepts.prompt,
        }
    }

    /// The engine's identity: its id alone, not its scripts or voices.
    pub fn key(&self) -> Key {
        KeyBuilder::new().text("Engine").text(&self.name).finish()
    }

    /// Sends one op to the driver with the fields of `body`.
    pub(crate) fn exchange(&self, op: &str, body: &Value) -> Result<Value, DriverError> {
        self.driver.exchange(op, body)
    }

    /// Calls the driver's `speak` op with one prepared request.
    pub fn speak(&self, body: &Value) -> Result<Value, DriverError> {
        self.exchange("speak", body)
    }

    /// Calls `speak` and returns raw audio bytes, format, and optional duration
    /// without a base64 round-trip for the native ONNX driver.
    pub fn speak_raw(
        &self,
        body: &Value,
    ) -> Result<(Vec<u8>, String, Option<f64>), DriverError> {
        self.driver.speak_raw(body, &self.describe.format)
    }

    /// Clip hashes required for `voice`, if `voice` is known to this engine.
    pub(crate) fn voice_clip_hashes(
        &self,
        voice: &str,
    ) -> Option<std::collections::BTreeSet<String>> {
        match self.materials.get(voice) {
            Some(Material::Clips(clips)) => Some(
                clips
                    .iter()
                    .map(|(clip, _)| clip.hash.to_string())
                    .collect(),
            ),
            Some(Material::Prompt(_)) => Some(std::collections::BTreeSet::new()),
            None => self.voice(voice).map(|_| std::collections::BTreeSet::new()),
        }
    }

    /// The driver's state for a packed voice, preparing it first when needed.
    /// `None` means the driver owns this voice and needs no preparation.
    pub fn voice_state(&self, voice: &str) -> Result<Option<Value>, DriverError> {
        let Some(material) = self.materials.get(voice) else {
            return Ok(None);
        };
        let cached = self
            .prepared
            .lock()
            .map_err(|_| DriverError::Transport("the engine state lock is poisoned".to_owned()))?
            .get(voice)
            .cloned();
        if let Some(prepared) = &cached {
            if prepared.ready {
                return Ok(Some(prepared.state.clone()));
            }
        }
        let (state, ready) = match cached {
            None => {
                let material_json = material.request_json()?;
                let answer = self.exchange(
                    "prepare",
                    &json!({ "voice": voice, "material": material_json }),
                )?;
                let state = answer.get("state").cloned().unwrap_or(Value::Null);
                let ready = answer.get("ready").and_then(Value::as_bool).unwrap_or(true);
                (state, ready)
            }
            Some(prepared) => {
                let answer = self.exchange(
                    "status",
                    &json!({ "voice": voice, "state": prepared.state }),
                )?;
                let state = answer.get("state").cloned().unwrap_or(prepared.state);
                let ready = answer.get("ready").and_then(Value::as_bool).unwrap_or(true);
                (state, ready)
            }
        };
        self.prepared
            .lock()
            .map_err(|_| DriverError::Transport("the engine state lock is poisoned".to_owned()))?
            .insert(
                voice.to_owned(),
                Prepared {
                    state: state.clone(),
                    ready,
                },
            );
        if ready {
            Ok(Some(state))
        } else {
            Err(DriverError::Refused {
                code: Some("not_ready".to_owned()),
                message: format!("the voice {voice:?} is not ready yet"),
            })
        }
    }

    pub fn voice(&self, id: &str) -> Option<&Voice> {
        self.voices.iter().find(|voice| voice.id == id)
    }

    /// The voices that speak `target`, sorted by id.
    pub fn eligible(&self, target: &str) -> Vec<&Voice> {
        self.voices
            .iter()
            .filter(|voice| speaks(voice, target))
            .collect()
    }

    /// The tag matcher for voices: a positive wish needs at least one shared
    /// tag and the most overlap; no positive wish takes every eligible voice.
    /// Rolls by `seed` after sorting by id.
    pub fn pick<'a>(
        &'a self,
        target: &str,
        tags: &[String],
        avoid: &[String],
        seed: u64,
    ) -> Option<&'a Voice> {
        let base = self.eligible(target);
        if base.is_empty() {
            return None;
        }
        let mut found: Vec<&Voice> = Vec::new();
        if tags.is_empty() {
            found = base.clone();
        } else {
            let mut best = 0usize;
            for voice in &base {
                if voice.tags.iter().any(|tag| avoid.contains(tag)) {
                    continue;
                }
                let shared = voice.tags.iter().filter(|tag| tags.contains(tag)).count();
                if shared == 0 {
                    continue;
                }
                if shared > best {
                    best = shared;
                    found.clear();
                }
                if shared == best {
                    found.push(voice);
                }
            }
        }
        if found.is_empty() {
            found = base;
        }
        Some(found[(seed % found.len() as u64) as usize])
    }

    /// The voices that fit an anonymous profile: they carry every `+` tag
    /// and none of the avoided tags.
    pub fn fits<'a>(&'a self, target: &str, profile: &str, avoid: &[String]) -> Vec<&'a Voice> {
        let required = profile_tags(profile);
        self.eligible(target)
            .into_iter()
            .filter(|voice| {
                required.iter().all(|tag| voice.tags.contains(tag))
                    && !voice.tags.iter().any(|tag| avoid.contains(tag))
            })
            .collect()
    }
}

/// The tags a profile name stands for, `female+young` -> female, young.
pub fn profile_tags(profile: &str) -> Vec<String> {
    profile
        .split('+')
        .filter(|tag| !tag.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether a voice speaks a target language.
pub fn base_tag(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

pub(crate) fn speaks(voice: &Voice, target: &str) -> bool {
    if target.is_empty() {
        return true;
    }
    voice
        .languages
        .iter()
        .any(|language| language == target || base_tag(language) == base_tag(target))
}

fn driver_voices(value: &Value, describe: &Describe) -> Result<Vec<Voice>> {
    let list = value
        .get("voices")
        .and_then(Value::as_array)
        .context("engine voices: the answer has a `voices` list")?;
    let mut voices = Vec::with_capacity(list.len());
    for (index, item) in list.iter().enumerate() {
        let at = format!("engine voices entry {}", index + 1);
        let object = item
            .as_object()
            .ok_or_else(|| anyhow!("{at}: not a table"))?;
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow!("{at}: `id` is a non-empty string"))?
            .to_owned();
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let tags = tag_list(object.get("tags")).map_err(|e| anyhow!("{at}: {e}"))?;
        let languages = match object.get("languages") {
            Some(Value::Array(_)) => {
                tag_list(object.get("languages")).map_err(|e| anyhow!("{at}: {e}"))?
            }
            None | Some(Value::Null) => describe.languages.clone(),
            Some(_) => return Err(anyhow!("{at}: `languages` is a list of names")),
        };
        voices.push(Voice {
            id,
            name,
            languages,
            tags,
        });
    }
    voices.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(voices)
}

/// A list of tag names; a missing or empty table is an empty list.
pub(crate) fn tag_list(value: Option<&Value>) -> Result<Vec<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(tag) if !tag.trim().is_empty() => out.push(tag.to_owned()),
                    _ => return Err("a list of tag names".to_owned()),
                }
            }
            Ok(out)
        }
        Some(Value::Object(map)) if map.is_empty() => Ok(Vec::new()),
        Some(_) => Err("a list of tag names".to_owned()),
    }
}

/// The key naming one voice of the given engine.
pub fn voice_key(id: &str, engine: &Key) -> Key {
    KeyBuilder::new()
        .text("Voice")
        .text(id)
        .field(engine.as_bytes())
        .finish()
}

#[cfg(test)]
mod tests;
