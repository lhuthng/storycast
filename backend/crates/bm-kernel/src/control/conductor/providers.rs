//! Conductor endpoints for provider keys, tests, model discovery, and health flags.

use super::*;
use crate::provider::{registry, Provider};
use crate::steps::StepId;
use serde::Deserialize;
use std::path::Path;
use std::time::Instant;

#[derive(Debug, Clone, Default)]
pub(super) struct CachedModels {
    pub fingerprint: String,
    pub fetched_at: u64,
    pub models: Vec<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ProviderUpsert {
    kind: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    clear_key: Option<bool>,
    api_key_env: Option<String>,
    context: Option<u64>,
    enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct TestRequest {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ModelsQuery {
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    refresh: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct DraftModelsRequest {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    clear_key: bool,
    #[serde(default)]
    api_key_env: Option<String>,
    #[serde(default)]
    context: Option<u64>,
    #[serde(default)]
    q: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ForceQuery {
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ClearHealthRequest {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn key_hint(entry: &Value) -> Option<String> {
    let key = entry.get("api_key").and_then(Value::as_str).unwrap_or("");
    if key.is_empty() {
        return None;
    }
    if key.len() <= 8 {
        return Some("••••".to_owned());
    }
    Some(format!("••••{}", &key[key.len() - 4..]))
}

fn health_view(health: &crate::health::ModelHealth, id: &str, enabled: bool) -> Value {
    let now = crate::models::now_ms();
    let Some(entry) = health.entry(id) else {
        return json!({
            "disabled": !enabled,
            "key": crate::health::KeyHealth::default(),
            "models": {},
        });
    };
    let mut key = entry.key.clone();
    if matches!(key.state.as_str(), "cooling" | "breaker")
        && key.until_ms.is_none_or(|until| until <= now)
    {
        key.state.clear();
        key.until_ms = None;
    }
    let models: BTreeMap<String, crate::health::ModelHealthEntry> = entry
        .models
        .iter()
        .filter(|(_, model)| {
            !(model.state == "cooling" && model.until_ms.is_none_or(|until| until <= now))
        })
        .map(|(name, model)| (name.clone(), model.clone()))
        .collect();
    json!({
        "disabled": !enabled,
        "key": key,
        "models": models,
    })
}

fn provider_view(
    id: &str,
    entry: &Value,
    health: &crate::health::ModelHealth,
) -> Value {
    let enabled = entry
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    json!({
        "id": id,
        "kind": entry.get("kind").and_then(Value::as_str).unwrap_or("openai"),
        "base_url": entry.get("base_url").and_then(Value::as_str).unwrap_or(""),
        "model": entry.get("model").and_then(Value::as_str).unwrap_or(""),
        "context": entry.get("context").and_then(Value::as_u64).unwrap_or(131_072),
        "enabled": enabled,
        "has_key": entry
            .get("api_key")
            .and_then(Value::as_str)
            .is_some_and(|key| !key.is_empty()),
        "key_hint": key_hint(entry),
        "api_key_env": entry
            .get("api_key_env")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty()),
        "health": health_view(health, id, enabled),
    })
}

pub(super) async fn list_providers(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    let doc = registry::read_llm_doc(&state.store_dir)?;
    let health = state
        .model_health
        .read()
        .map(|health| health.clone())
        .unwrap_or_default();
    let mut providers: Vec<Value> = Vec::new();
    if let Some(map) = doc.get("providers").and_then(Value::as_object) {
        for (id, entry) in map {
            providers.push(provider_view(id, entry, &health));
        }
    }
    providers.sort_by(|left, right| {
        left.get("id")
            .and_then(Value::as_str)
            .cmp(&right.get("id").and_then(Value::as_str))
    });
    Ok(Json(json!({ "providers": providers })))
}

pub(super) async fn put_provider(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ProviderUpsert>,
) -> ApiResult<Json<Value>> {
    if !valid_id(&id) {
        return Err(ApiError::bad_request(format!(
            "provider id {id:?} must be letters, digits, '.', '_' or '-'"
        )));
    }
    let mut doc = registry::read_llm_doc(&state.store_dir)?;
    let providers = doc
        .as_object_mut()
        .expect("doc is an object")
        .entry("providers".to_owned())
        .or_insert_with(|| json!({}));
    let Some(providers) = providers.as_object_mut() else {
        return Err(ApiError::bad_request("llm.json providers must be an object"));
    };
    let existing = providers
        .get(&id)
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut entry = existing
        .as_object()
        .cloned()
        .unwrap_or_else(serde_json::Map::new);
    let set_str = |entry: &mut serde_json::Map<String, Value>, key: &str, value: Option<&String>| {
        if let Some(value) = value {
            let value = value.trim();
            if value.is_empty() {
                entry.remove(key);
            } else {
                entry.insert(key.to_owned(), Value::String(value.to_owned()));
            }
        }
    };
    set_str(&mut entry, "kind", req.kind.as_ref());
    set_str(&mut entry, "base_url", req.base_url.as_ref());
    set_str(&mut entry, "model", req.model.as_ref());
    set_str(&mut entry, "api_key_env", req.api_key_env.as_ref());
    if req.clear_key == Some(true) {
        entry.remove("api_key");
    } else if let Some(key) = &req.api_key {
        set_str(&mut entry, "api_key", Some(key));
    }
    if let Some(context) = req.context {
        if context == 0 {
            return Err(ApiError::bad_request("context must be greater than zero"));
        }
        entry.insert("context".to_owned(), json!(context));
    }
    if let Some(enabled) = req.enabled {
        entry.insert("enabled".to_owned(), json!(enabled));
    }
    let kind = entry
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("openai")
        .trim()
        .to_owned();
    if kind.is_empty() {
        return Err(ApiError::bad_request("provider kind must not be empty"));
    }
    entry.insert("kind".to_owned(), json!(kind));
    let base = entry
        .get("base_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err(ApiError::bad_request(
            "base_url must start with http:// or https://",
        ));
    }
    entry.insert("base_url".to_owned(), json!(base));
    let model = entry
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    if model.is_empty() {
        return Err(ApiError::bad_request("provider model must not be empty"));
    }
    entry.insert("model".to_owned(), json!(model));
    let entry_value = Value::Object(entry);
    registry::provider_from_entry(&id, &entry_value, "PUT /providers")
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    providers.insert(id.clone(), entry_value.clone());
    registry::write_llm_doc(&state.store_dir, &doc)?;
    if let Ok(mut health) = state.model_health.write() {
        health.clear_provider(&id);
    }
    if let Ok(mut cache) = state.provider_models.write() {
        cache.remove(&id);
    }
    let _ = state.events.send(bm_protocol::ControlEvent::ProviderHealth);
    let health = state
        .model_health
        .read()
        .map(|health| health.clone())
        .unwrap_or_default();
    Ok(Json(provider_view(&id, &entry_value, &health)))
}

fn settings_uses_provider(settings: &Value, id: &str) -> bool {
    let models = settings.get("models");
    let Some(models) = models else {
        return false;
    };
    let provider_eq = |value: Option<&Value>| {
        value
            .and_then(|value| value.get("provider"))
            .and_then(Value::as_str)
            == Some(id)
    };
    if models.get("llm").and_then(Value::as_str) == Some(id) {
        return true;
    }
    if provider_eq(models.get("default")) {
        return true;
    }
    if let Some(list) = models.get("shortlist").and_then(Value::as_array) {
        if list.iter().any(|item| {
            item.get("provider").and_then(Value::as_str) == Some(id)
        }) {
            return true;
        }
    }
    if let Some(steps) = models.get("steps").and_then(Value::as_object) {
        for step in steps.values() {
            if provider_eq(step.get("model")) || provider_eq(step.get("fallback")) {
                return true;
            }
        }
    }
    false
}

pub(super) async fn delete_provider(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ForceQuery>,
) -> ApiResult<Json<Value>> {
    let mut doc = registry::read_llm_doc(&state.store_dir)?;
    let exists = doc
        .get("providers")
        .and_then(Value::as_object)
        .is_some_and(|providers| providers.contains_key(&id));
    if !exists {
        return Err(ApiError::not_found(format!("unknown provider {id:?}")));
    }
    let mut workspaces: Vec<String> = Vec::new();
    if let Some(parent) = state.workspace_dir.parent() {
        let mut dirs_to_scan = Vec::new();
        if parent.file_name().and_then(|n| n.to_str()) == Some("workspaces") {
            if let Ok(rd) = std::fs::read_dir(parent) {
                for entry in rd.flatten() {
                    if entry.path().is_dir() {
                        dirs_to_scan.push(entry.path());
                    }
                }
            }
        } else {
            dirs_to_scan.push(state.workspace_dir.clone());
            let workspaces_dir = state.store_dir.join("workspaces");
            if let Ok(rd) = std::fs::read_dir(&workspaces_dir) {
                for entry in rd.flatten() {
                    if entry.path().is_dir() && entry.path() != state.workspace_dir {
                        dirs_to_scan.push(entry.path());
                    }
                }
            }
        }
        for dir in dirs_to_scan {
            let settings_path = dir.join("settings.json");
            let Ok(bytes) = std::fs::read(&settings_path) else {
                continue;
            };
            let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
                continue;
            };
            if settings_uses_provider(&value, &id) {
                let name = dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("workspace")
                    .to_owned();
                workspaces.push(name);
            }
        }
    }
    workspaces.sort();
    workspaces.dedup();
    if !workspaces.is_empty() && !query.force {
        return Err(ApiError::conflict(format!(
            "provider {id:?} is used by workspace(s): {} — pass force=true to remove anyway",
            workspaces.join(", ")
        )));
    }
    if let Some(providers) = doc
        .get_mut("providers")
        .and_then(Value::as_object_mut)
    {
        providers.remove(&id);
    }
    registry::write_llm_doc(&state.store_dir, &doc)?;
    if let Ok(mut health) = state.model_health.write() {
        health.clear_provider(&id);
    }
    if let Ok(mut cache) = state.provider_models.write() {
        cache.remove(&id);
    }
    let _ = state.events.send(bm_protocol::ControlEvent::ProviderHealth);
    Ok(Json(json!({ "ok": true })))
}

fn sanitize_message(text: &str) -> String {
    let mut clean = text.to_owned();
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        if let Some(message) = value.pointer("/error/message").and_then(Value::as_str) {
            clean = message.to_owned();
        }
    }
    if clean.len() > 240 {
        let mut end = 240;
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        clean.truncate(end);
        clean.push('…');
    }
    clean
}

fn test_provider_blocking(
    root: &Path,
    id: &str,
    mode: &str,
    model: Option<&str>,
    health: &Arc<RwLock<crate::health::ModelHealth>>,
) -> Result<Value, ApiError> {
    let doc = registry::read_llm_doc(root)?;
    let entry = doc
        .get("providers")
        .and_then(|providers| providers.get(id))
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("unknown provider {id:?}")))?;
    let provider = registry::provider_from_entry(id, &entry, "provider test")
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    let secret = provider.api_key.clone();
    let started = Instant::now();
    let result: Result<Value, ApiError> = if mode == "chat" {
        let model = model
            .map(str::to_owned)
            .or_else(|| provider.models.first().cloned())
            .filter(|model| !model.trim().is_empty())
            .ok_or_else(|| ApiError::bad_request("no model to test"))?;
        let mut spec = provider.spec(StepId::DigestRepair);
        spec.max_out = 512;
        spec.temperature = 0.0;
        let messages = vec![crate::provider::Message {
            role: "user".to_owned(),
            content: "Reply with exactly {\"ok\":true} and nothing else.".to_owned(),
        }];
        match crate::provider::call_one(
            &provider,
            secret.as_deref(),
            &spec,
            &model,
            StepId::DigestRepair,
            &messages,
            None,
        ) {
            Ok(answer) => Ok(json!({
                "ok": true,
                "mode": "chat",
                "status": 200,
                "model": model,
                "latency_ms": started.elapsed().as_millis() as u64,
                "tokens_in": answer.tokens_in,
                "tokens_out": answer.tokens_out,
            })),
            Err(failure) => Ok(json!({
                "ok": false,
                "mode": "chat",
                "status": status_for_kind(failure.kind),
                "model": model,
                "latency_ms": started.elapsed().as_millis() as u64,
                "error_kind": failure.kind.to_string(),
                "error_code": failure.code,
                "message": sanitize_message(&failure.why),
            })),
        }
    } else {
        let url = format!(
            "{}/models",
            provider.endpoint.base.trim_end_matches('/')
        );
        if let Err(failure) = crate::provider::call::check_address(
            &url,
            provider.allow_private,
            StepId::DigestRepair,
        ) {
            return Ok(json!({
                "ok": false,
                "mode": "models",
                "status": 0,
                "latency_ms": 0,
                "error_kind": failure.kind.to_string(),
                "error_code": failure.code,
                "message": sanitize_message(&failure.why),
            }));
        }
        let client = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| ApiError::internal(format!("client: {e}")))?;
        let mut request = client.get(&url);
        if let Some(secret) = &secret {
            request = request.header("authorization", format!("Bearer {secret}"));
        }
        match request.send() {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let body = resp.text().unwrap_or_default();
                let latency = started.elapsed().as_millis() as u64;
                if status == 200 {
                    let count = serde_json::from_str::<Value>(&body)
                        .ok()
                        .and_then(|value| {
                            value
                                .get("data")
                                .or_else(|| value.get("models"))
                                .and_then(Value::as_array)
                                .map(Vec::len)
                        })
                        .unwrap_or(0);
                    Ok(json!({
                        "ok": true,
                        "mode": "models",
                        "status": status,
                        "latency_ms": latency,
                        "models_count": count,
                    }))
                } else {
                    let (kind, code) = if status == 401 || status == 403 {
                        ("config", "auth".to_owned())
                    } else if status == 429 {
                        ("rate", "rate_limited".to_owned())
                    } else if status == 402 {
                        ("config", "quota".to_owned())
                    } else {
                        ("transport", format!("http_{status}"))
                    };
                    Ok(json!({
                        "ok": false,
                        "mode": "models",
                        "status": status,
                        "latency_ms": latency,
                        "error_kind": kind,
                        "error_code": code,
                        "message": sanitize_message(&body),
                    }))
                }
            }
            Err(e) => Ok(json!({
                "ok": false,
                "mode": "models",
                "status": 0,
                "latency_ms": started.elapsed().as_millis() as u64,
                "error_kind": "transport",
                "error_code": "connect",
                "message": sanitize_message(&e.to_string()),
            })),
        }
    };
    let value = result?;
    if value.get("ok").and_then(Value::as_bool) == Some(true) {
        if let Ok(mut flags) = health.write() {
            flags.clear_provider(id);
        }
    }
    Ok(value)
}

fn status_for_kind(kind: crate::failure::FailureKind) -> u16 {
    match kind {
        crate::failure::FailureKind::Rate => 429,
        crate::failure::FailureKind::Timeout => 408,
        crate::failure::FailureKind::Config => 401,
        _ => 502,
    }
}

pub(super) async fn test_provider(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<TestRequest>,
) -> ApiResult<Json<Value>> {
    let root = state.store_dir.clone();
    let mode = req.mode.unwrap_or_else(|| "models".to_owned());
    if !matches!(mode.as_str(), "models" | "chat") {
        return Err(ApiError::bad_request("test mode is models or chat"));
    }
    let model = req.model;
    let health = Arc::clone(&state.model_health);
    let result = tokio::task::spawn_blocking(move || {
        test_provider_blocking(&root, &id, &mode, model.as_deref(), &health)
    })
    .await
    .map_err(|e| ApiError::internal(format!("provider test task failed: {e}")))??;
    if result.get("ok").and_then(Value::as_bool) == Some(true) {
        let _ = state.events.send(bm_protocol::ControlEvent::ProviderHealth);
    }
    Ok(Json(result))
}

fn fetch_models_blocking(root: &Path, id: &str) -> Result<(Vec<Value>, u64), ApiError> {
    let doc = registry::read_llm_doc(root)?;
    let entry = doc
        .get("providers")
        .and_then(|providers| providers.get(id))
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("unknown provider {id:?}")))?;
    let provider = registry::provider_from_entry(id, &entry, "provider models")
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    fetch_models_for_provider(&provider)
}

fn fetch_models_for_provider(provider: &Provider) -> Result<(Vec<Value>, u64), ApiError> {
    let secret = provider.api_key.clone();
    let url = format!(
        "{}/models",
        provider.endpoint.base.trim_end_matches('/')
    );
    crate::provider::call::check_address(&url, provider.allow_private, StepId::DigestRepair)
        .map_err(|failure| ApiError::bad_request(failure.why))?;
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| ApiError::internal(format!("client: {e}")))?;
    let mut request = client.get(&url);
    if let Some(secret) = &secret {
        request = request.header("authorization", format!("Bearer {secret}"));
    }
    let resp = request
        .send()
        .map_err(|e| ApiError::internal(format!("provider models request failed: {}", sanitize_message(&e.to_string()))))?;
    let status = resp.status().as_u16();
    let body = resp.text().unwrap_or_default();
    if status != 200 {
        return Err(ApiError::internal(format!(
            "HTTP {status}: {}",
            sanitize_message(&body)
        )));
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|e| ApiError::internal(format!("provider models is not JSON: {e}")))?;
    let list = value
        .get("data")
        .or_else(|| value.get("models"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut models = Vec::with_capacity(list.len());
    for item in list {
        match item {
            Value::String(id) => models.push(json!({ "id": id })),
            Value::Object(map) => {
                let Some(id) = map.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let mut out = serde_json::Map::new();
                out.insert("id".to_owned(), json!(id));
                if let Some(context) = map
                    .get("context_length")
                    .or_else(|| map.get("context_window"))
                    .and_then(Value::as_u64)
                {
                    out.insert("context_length".to_owned(), json!(context));
                }
                if let Some(owned_by) = map.get("owned_by").and_then(Value::as_str) {
                    out.insert("owned_by".to_owned(), json!(owned_by));
                }
                if let Some(pricing) = map.get("pricing") {
                    out.insert("pricing".to_owned(), pricing.clone());
                }
                models.push(Value::Object(out));
            }
            _ => {}
        }
    }
    let now = crate::models::now_ms() / 1000;
    Ok((models, now))
}

fn search_draft_blocking(
    root: &Path,
    req: &DraftModelsRequest,
) -> Result<Vec<Value>, ApiError> {
    let doc = registry::read_llm_doc(root)?;
    let existing = req
        .id
        .as_ref()
        .and_then(|id| doc.get("providers").and_then(|providers| providers.get(id)))
        .and_then(Value::as_object);
    let mut entry = serde_json::Map::new();
    let kind = req
        .kind
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| existing.and_then(|entry| entry.get("kind").and_then(Value::as_str).map(str::to_owned)))
        .unwrap_or_else(|| "openai".to_owned());
    entry.insert("kind".to_owned(), json!(kind));
    let base_url = req
        .base_url
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            existing.and_then(|entry| {
                entry.get("base_url").and_then(Value::as_str).map(str::to_owned)
            })
        })
        .unwrap_or_default();
    entry.insert("base_url".to_owned(), json!(base_url.trim()));
    let model = req
        .model
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            existing.and_then(|entry| {
                entry.get("model").and_then(Value::as_str).map(str::to_owned)
            })
        })
        .unwrap_or_else(|| "model-search".to_owned());
    entry.insert("model".to_owned(), json!(model));
    if let Some(key) = req.api_key.as_deref().map(str::trim).filter(|key| !key.is_empty()) {
        entry.insert("api_key".to_owned(), json!(key));
    } else if !req.clear_key {
        if let Some(key) = existing.and_then(|entry| entry.get("api_key")).cloned() {
            entry.insert("api_key".to_owned(), key);
        }
    }
    if let Some(env) = req
        .api_key_env
        .as_deref()
        .map(str::trim)
        .filter(|env| !env.is_empty())
    {
        entry.insert("api_key_env".to_owned(), json!(env));
    } else if !req.clear_key {
        if let Some(env) = existing.and_then(|entry| entry.get("api_key_env")).cloned() {
            entry.insert("api_key_env".to_owned(), env);
        }
    }
    if let Some(context) = req.context.or_else(|| {
        existing.and_then(|entry| entry.get("context").and_then(Value::as_u64))
    }) {
        if context > 0 {
            entry.insert("context".to_owned(), json!(context));
        }
    }
    let id = req.id.as_deref().unwrap_or("draft");
    let provider = registry::provider_from_entry(id, &Value::Object(entry), "provider model search")
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    let (mut models, _) = fetch_models_for_provider(&provider)?;
    if let Some(q) = req.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let q = q.to_ascii_lowercase();
        models.retain(|model| {
            model
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.to_ascii_lowercase().contains(&q))
        });
    }
    Ok(models)
}

pub(super) async fn search_provider_models_draft(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(req): Json<DraftModelsRequest>,
) -> ApiResult<Json<Value>> {
    let root = state.store_dir.clone();
    let models = tokio::task::spawn_blocking(move || search_draft_blocking(&root, &req))
        .await
        .map_err(|e| ApiError::internal(format!("draft models task failed: {e}")))??;
    let fetched_at = crate::models::now_ms() / 1000;
    Ok(Json(json!({
        "provider": "draft",
        "models": models,
        "fetched_at": fetched_at,
        "cached": false,
    })))
}

pub(super) async fn provider_models(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ModelsQuery>,
) -> ApiResult<Json<Value>> {
    let doc = registry::read_llm_doc(&state.store_dir)?;
    let entry = doc
        .get("providers")
        .and_then(|providers| providers.get(&id))
        .cloned()
        .ok_or_else(|| ApiError::not_found(format!("unknown provider {id:?}")))?;
    let fingerprint = registry::entry_fingerprint(&entry);
    let cached = state
        .provider_models
        .read()
        .ok()
        .and_then(|cache| cache.get(&id).cloned());
    let mut warning = None;
    let mut used_cached = false;
    let models = if !query.refresh
        && cached
            .as_ref()
            .is_some_and(|cached| cached.fingerprint == fingerprint)
    {
        used_cached = true;
        cached.map(|cached| cached.models).unwrap_or_default()
    } else {
        let root = state.store_dir.clone();
        let id_clone = id.clone();
        let fetched = tokio::task::spawn_blocking(move || {
            fetch_models_blocking(&root, &id_clone)
        })
        .await
        .map_err(|e| ApiError::internal(format!("models task failed: {e}")));
        match fetched {
            Ok(Ok((models, fetched_at))) => {
                if let Ok(mut cache) = state.provider_models.write() {
                    cache.insert(
                        id.clone(),
                        CachedModels {
                            fingerprint,
                            fetched_at,
                            models: models.clone(),
                        },
                    );
                }
                models
            }
            Ok(Err(err)) => {
                if let Some(cached) = cached.filter(|cached| cached.fingerprint == fingerprint) {
                    warning = Some(err.message.clone());
                    used_cached = true;
                    cached.models
                } else {
                    return Err(err);
                }
            }
            Err(err) => return Err(err),
        }
    };
    let mut models = models;
    if let Some(q) = query.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let q = q.to_ascii_lowercase();
        models.retain(|model| {
            model
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| id.to_ascii_lowercase().contains(&q))
        });
    }
    let fetched_at = state
        .provider_models
        .read()
        .ok()
        .and_then(|cache| cache.get(&id).map(|cached| cached.fetched_at))
        .unwrap_or(0);
    let mut out = json!({
        "provider": id,
        "models": models,
        "fetched_at": fetched_at,
        "cached": used_cached,
    });
    if let Some(warning) = warning {
        out["warning"] = json!(warning);
    }
    Ok(Json(out))
}

pub(super) async fn clear_provider_health(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ClearHealthRequest>,
) -> ApiResult<Json<Value>> {
    let scope = req.scope.as_deref().unwrap_or("provider");
    if let Ok(mut health) = state.model_health.write() {
        match scope {
            "provider" => health.lift_provider(&id),
            "key" => health.lift_key(&id),
            "model" => health.lift_model(&id, req.model.as_deref()),
            other => {
                return Err(ApiError::bad_request(format!(
                    "unknown health clear scope {other:?}"
                )))
            }
        }
    }
    let _ = state.events.send(bm_protocol::ControlEvent::ProviderHealth);
    Ok(Json(json!({ "ok": true, "scope": scope })))
}
