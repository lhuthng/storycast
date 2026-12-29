//! Conductor-side provider health flag clearing.

use super::*;

pub(in crate::control) async fn clear_provider_health(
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
