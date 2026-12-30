//! Manual prompt preview and validated answer submission endpoints for model steps.

use super::*;
use crate::runner::{manual, schedule};
use crate::steps::StepId;
use axum::extract::Query;
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct ManualPromptQuery {
    #[serde(default)]
    part: Option<u16>,
    #[serde(default)]
    single_chunk: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct ManualSubmitBody {
    #[serde(default)]
    part: Option<u16>,
    #[serde(default)]
    single_chunk: Option<bool>,
    answers: Vec<String>,
}

pub(super) async fn get_manual_prompt(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath((id, step_str)): AxumPath<(String, String)>,
    Query(query): Query<ManualPromptQuery>,
) -> ApiResult<Json<Value>> {
    let step: StepId = step_str
        .parse()
        .map_err(|e| ApiError::bad_request(format!("unknown step {step_str:?}: {e}")))?;
    let store = StorePaths::new(&state.store_dir);
    let (mut ws, chain) = schedule::open_dir(&state.workspace_dir, &store.library, &store.origins)
        .map_err(|e| ApiError::internal(format!("open workspace chain: {e:#}")))?;
    let chapter = ws
        .chapter(&id)
        .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
    let resp = manual::manual_prompt(
        &mut ws,
        &chain,
        chapter,
        step,
        query.part,
        query.single_chunk.unwrap_or(false),
    )
    .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    Ok(Json(
        serde_json::to_value(resp).map_err(|e| ApiError::internal(format!("{e:#}")))?,
    ))
}

pub(super) async fn post_manual_submit(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath((id, step_str)): AxumPath<(String, String)>,
    Json(body): Json<ManualSubmitBody>,
) -> ApiResult<Json<Value>> {
    let _ws_guard = state
        .ws_lock
        .lock()
        .map_err(|_| ApiError::internal("workspace lock poisoned"))?;
    if state.run_active.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(ApiError::conflict(
            "Wait for the active run to finish or stop before submitting a manual answer.",
        ));
    }
    let step: StepId = step_str
        .parse()
        .map_err(|e| ApiError::bad_request(format!("unknown step {step_str:?}: {e}")))?;
    let store = StorePaths::new(&state.store_dir);
    let (mut ws, chain) = schedule::open_dir(&state.workspace_dir, &store.library, &store.origins)
        .map_err(|e| ApiError::internal(format!("open workspace chain: {e:#}")))?;
    let chapter = ws
        .chapter(&id)
        .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
    let resp = manual::manual_submit(
        &mut ws,
        &chain,
        chapter,
        step,
        body.part,
        body.single_chunk.unwrap_or(false),
        &body.answers,
    )
    .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;

    emit_conductor_log(
        &state,
        LogLevel::Info,
        "manual.submit",
        format!("Manual answer accepted for {step} on {}", resp.unit),
    );
    Ok(Json(
        serde_json::to_value(resp).map_err(|e| ApiError::internal(format!("{e:#}")))?,
    ))
}
