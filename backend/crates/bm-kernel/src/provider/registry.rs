//! `.bm/llm.json` provider configuration: load all providers, resolve one
//! legacy default, and serialize only referenced provider entries for workers.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::Value;

use super::{Auth, CallSpec, Capabilities, Cost, Endpoint, Limits, Policy, Provider, Reasoning, Runtime};
use crate::settings::Settings;

#[derive(Debug, Deserialize)]
struct LlmFile {
    #[serde(default)]
    providers: BTreeMap<String, LlmEntry>,
}

#[derive(Debug, Deserialize)]
struct LlmEntry {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    api_key_env: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    context: Option<u64>,
    #[serde(default = "default_enabled")]
    enabled: bool,
}

fn default_enabled() -> bool {
    true
}

fn llm_path(root: &Path) -> std::path::PathBuf {
    root.join(".bm").join("llm.json")
}

pub(crate) fn read_llm_doc(root: &Path) -> Result<Value> {
    let path = llm_path(root);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(serde_json::json!({ "providers": {} }))
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let doc: Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    if !doc.is_object() {
        bail!("{} is not a JSON object", path.display());
    }
    Ok(doc)
}

pub(crate) fn write_llm_doc(root: &Path, doc: &Value) -> Result<()> {
    let path = llm_path(root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = path.with_file_name(format!(
        ".llm.json.tmp-{}-{nonce}",
        std::process::id()
    ));
    let bytes = serde_json::to_vec_pretty(doc)?;
    std::fs::write(&temp, bytes).with_context(|| format!("writing {}", temp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&temp, &path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

pub(crate) fn provider_from_entry(id: &str, entry: &Value, at: &str) -> Result<Provider> {
    let parsed: LlmEntry = serde_json::from_value(entry.clone())
        .with_context(|| format!("{at}: provider {id:?} is not a provider object"))?;
    build_provider(id, &parsed, at)
}

pub(crate) fn entry_fingerprint(entry: &Value) -> String {
    let text = format!(
        "{}\0{}\0{}\0{}\0{}",
        entry.get("kind").and_then(Value::as_str).unwrap_or(""),
        entry.get("base_url").and_then(Value::as_str).unwrap_or(""),
        entry.get("api_key").and_then(Value::as_str).unwrap_or(""),
        entry.get("api_key_env").and_then(Value::as_str).unwrap_or(""),
        entry.get("context").and_then(Value::as_u64).unwrap_or(131_072),
    );
    crate::keys::sha256(text.as_bytes()).to_string()
}

fn build_provider(id: &str, entry: &LlmEntry, at: &str) -> Result<Provider> {
    let model = entry.model.trim();
    let base = entry.base_url.trim().trim_end_matches('/');
    if model.is_empty() || base.is_empty() {
        bail!("{at}: provider {id:?} needs a base_url and a model");
    }
    let base = match entry.kind.trim() {
        "gemini" if !base.ends_with("/openai") => format!("{base}/v1beta/openai"),
        "ollama" if !base.ends_with("/v1") => format!("{base}/v1"),
        _ => base.to_owned(),
    };
    let mut key = entry.api_key.trim().to_owned();
    if key.is_empty() {
        let env_name = entry.api_key_env.trim();
        if !env_name.is_empty() {
            key = std::env::var(env_name).unwrap_or_default().trim().to_owned();
        }
    }
    let endpoint = Endpoint {
        base: base.clone(),
        auth: (!key.is_empty()).then(|| Auth {
            secret: "llm.json".to_owned(),
        }),
    };
    let allow_private = reqwest::Url::parse(&base).ok().is_some_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some_and(|host| {
                let host = host.trim_end_matches('.').to_ascii_lowercase();
                matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1")
            })
    });
    let is_openrouter = base.to_ascii_lowercase().contains("openrouter.ai");
    let mut calls = BTreeMap::new();
    for (step, max_out, or_reasoning) in [
        ("digest.translate", 32768u32, 4096u32),
        ("digest.repair", 16384, 2048),
        ("digest.judge", 16384, 4096),
        ("digest.bible", 16384, 4096),
        ("digest.attribution", 16384, 2048),
        ("digest.staging", 16384, 2048),
        ("digest.sound", 16384, 2048),
    ] {
        calls.insert(
            step.to_owned(),
            CallSpec {
                max_out,
                reasoning: if is_openrouter { or_reasoning } else { 0 },
                ..CallSpec::default()
            },
        );
    }
    Ok(Provider {
        name: id.to_owned(),
        runtime: Runtime {
            kind: "http".to_owned(),
            wire: "openai-chat".to_owned(),
        },
        endpoint,
        models: vec![model.to_owned()],
        capabilities: Capabilities {
            json: "none".to_owned(),
            context: entry.context.unwrap_or(131_072),
            reasoning: Reasoning {
                max: 8000,
                default: 0,
            },
        },
        limits: Limits::default(),
        cost: Cost::default(),
        policy: Policy::default(),
        calls,
        allow_private,
        enabled: entry.enabled,
        api_key: (!key.is_empty()).then_some(key),
    })
}

pub(crate) fn load_providers(root: &Path) -> Result<BTreeMap<String, Provider>> {
    let path = llm_path(root);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let file: LlmFile = serde_json::from_slice(&bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    let mut providers = BTreeMap::new();
    for (id, entry) in &file.providers {
        providers.insert(id.clone(), build_provider(id, entry, &path.display().to_string())?);
    }
    Ok(providers)
}

/// The provider `models.default` or legacy `models.llm` names, with the same
/// missing/invalid errors the workspace has always reported.
pub(crate) fn default_provider(
    root: &Path,
    settings: &Settings,
    providers: &BTreeMap<String, Provider>,
) -> Result<Option<Provider>> {
    let explicit = settings
        .get("models.default")
        .filter(|value| !value.is_null())
        .and_then(|value| crate::models::ModelRef::parse(value, "models.default").ok())
        .map(|model| model.provider);
    let id = match explicit {
        Some(id) => id,
        None => {
            let Some(id) = settings
                .get("models.llm")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                return Ok(None);
            };
            id.to_owned()
        }
    };
    if let Some(provider) = providers.get(&id) {
        return Ok(Some(provider.clone()));
    }
    let path = llm_path(root);
    if !path.exists() {
        bail!("no LLM provider {id:?}: {} does not exist", path.display());
    }
    bail!("no LLM provider {id:?} in {}", path.display());
}

/// Serializes only provider entries referenced by workspace model settings.
pub(crate) fn referenced_llm_json(root: &Path, settings: &Settings) -> Result<Option<Vec<u8>>> {
    let ids = crate::models::referenced_providers(settings);
    if ids.is_empty() {
        return Ok(None);
    }
    let path = llm_path(root);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let doc: Value = serde_json::from_slice(&bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    let mut providers = serde_json::Map::new();
    for id in ids {
        if let Some(entry) = doc.get("providers").and_then(|p| p.get(&id)).cloned() {
            providers.insert(id, entry);
        }
    }
    if providers.is_empty() {
        return Ok(None);
    }
    Ok(Some(serde_json::to_vec(&serde_json::json!({
        "providers": providers,
    }))?))
}
