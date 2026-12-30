//! Provider list, upsert, and delete handlers.

use super::*;
use crate::provider::registry;

pub(in crate::control) async fn list_providers(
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

fn validate_base_url(base: &str) -> ApiResult<()> {
    let url = reqwest::Url::parse(base).map_err(|e| {
        ApiError::bad_request(format!("base_url is not a valid URL: {e}"))
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ApiError::bad_request(
            "base_url must start with http:// or https://",
        ));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(ApiError::bad_request("base_url must name a host"));
    }
    Ok(())
}

pub(in crate::control) async fn put_provider(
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
    let _guard = state
        .llm_doc_lock
        .lock()
        .map_err(|_| ApiError::internal("llm.json lock poisoned"))?;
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
        let key = key.trim();
        if !key.is_empty() {
            entry.insert("api_key".to_owned(), Value::String(key.to_owned()));
        }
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
    validate_base_url(&base)?;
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

pub(in crate::control) async fn delete_provider(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ForceQuery>,
) -> ApiResult<Json<Value>> {
    let _guard = state
        .llm_doc_lock
        .lock()
        .map_err(|_| ApiError::internal("llm.json lock poisoned"))?;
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
    if state.run_active.load(std::sync::atomic::Ordering::SeqCst)
        && workspaces.iter().any(|w| w == &state.workspace_name)
    {
        return Err(ApiError::conflict(format!(
            "cannot delete provider {id:?} while a run is active on workspace {:?}",
            state.workspace_name
        )));
    }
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
