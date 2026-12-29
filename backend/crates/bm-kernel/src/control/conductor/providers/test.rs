//! Provider connectivity tests (models listing and chat round-trip).

use super::*;
use crate::provider::registry;
use crate::steps::StepId;
use std::path::Path;
use std::time::Instant;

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

pub(in crate::control) async fn test_provider(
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
