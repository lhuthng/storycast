//! Provider model discovery, draft key inheritance, and cached model lists.

use super::*;
use crate::provider::{registry, Provider};
use crate::steps::StepId;
use std::path::Path;

const MODELS_TTL_SECS: u64 = 300;

pub(super) fn cache_fresh(cached: &CachedModels, fingerprint: &str, now_secs: u64) -> bool {
    cached.fingerprint == fingerprint
        && now_secs.saturating_sub(cached.fetched_at) < MODELS_TTL_SECS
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
    let given_base = req
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let existing_base = existing
        .and_then(|entry| entry.get("base_url").and_then(Value::as_str));
    let same_endpoint = match given_base {
        None => true,
        Some(given) => existing_base.is_some_and(|stored| {
            normalized_base_url(stored) == normalized_base_url(given)
        }),
    };
    let base_url = given_base
        .map(str::to_owned)
        .or_else(|| existing_base.map(str::to_owned))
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
    } else if same_endpoint && !req.clear_key {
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
    } else if same_endpoint && !req.clear_key {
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

pub(in crate::control) async fn search_provider_models_draft(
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

pub(in crate::control) async fn provider_models(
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
    let now_secs = crate::models::now_ms() / 1000;
    let fresh = |cached: &CachedModels| cache_fresh(cached, &fingerprint, now_secs);
    let mut warning = None;
    let mut used_cached = false;
    let models = if !query.refresh && cached.as_ref().is_some_and(fresh) {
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
