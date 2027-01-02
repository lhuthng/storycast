//! Retake endpoint: redo one take and its chapter mix.

use super::*;
use crate::ids::{EventId, TakeId, Unit};
use crate::steps::StepId;
use serde::Deserialize;
use std::sync::atomic::Ordering;
use std::time::Duration;

#[derive(Debug, Default, Deserialize)]
pub(super) struct RetakeRequest {
    #[serde(default)]
    start: Option<bool>,
}

fn resolve_take_id(chapter: crate::ids::ChapterId, line_id: &str) -> ApiResult<TakeId> {
    let line_id = line_id.trim();
    if line_id.is_empty() {
        return Err(ApiError::bad_request("line id is required"));
    }
    if line_id.eq_ignore_ascii_case("title") {
        return Ok(TakeId::Title { chapter });
    }
    if let Ok(id) = line_id.parse::<TakeId>() {
        if id.chapter() != chapter {
            return Err(ApiError::bad_request(format!(
                "take {line_id:?} is not in chapter {chapter}"
            )));
        }
        return Ok(id);
    }
    if let Ok(n) = line_id.parse::<u32>() {
        if n == 0 {
            return Err(ApiError::bad_request("a line number starts at 1"));
        }
        return Ok(TakeId::Line {
            chapter,
            line: EventId { chapter, n },
        });
    }
    Err(ApiError::bad_request(format!("unknown take {line_id:?}")))
}

fn redo_idle(
    state: &ConductorState,
    chapter: crate::ids::ChapterId,
    take_id: TakeId,
) -> ApiResult<usize> {
    let _ws_guard = state.ws_lock.lock();
    let mut ws = Workspace::open_dir(&state.workspace_dir)?;
    let mut cleared = crate::ops::redo_now(
        &mut ws,
        StepId::RenderSpeak,
        &[Unit::Take { id: take_id }],
    )
    .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    cleared += crate::ops::redo_now(
        &mut ws,
        StepId::MergeMix,
        &[Unit::Chapter { id: chapter }],
    )
    .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    let _ = crate::bible::rebuild(&mut ws);
    emit_conductor_log(
        state,
        LogLevel::Info,
        "take.retake",
        format!("Retaking take {take_id} (cleared {cleared} record(s))"),
    );
    Ok(cleared)
}

pub(super) async fn retake_take(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath((id, line_id)): AxumPath<(String, String)>,
    body: Option<Json<RetakeRequest>>,
) -> ApiResult<Json<Value>> {
    let start = body.and_then(|Json(req)| req.start).unwrap_or(true);
    let chapter = {
        let ws = Workspace::open_dir(&state.workspace_dir)?;
        ws.chapter(&id)
            .map_err(|e| ApiError::not_found(format!("{e:#}")))?
    };
    let take_id = resolve_take_id(chapter, &line_id)?;
    if state.run_stop.load(Ordering::SeqCst) {
        return Err(ApiError::conflict(
            "Pipeline is stopping — try again in a moment",
        ));
    }
    let mut cleared = None;
    if state.run_active.load(Ordering::SeqCst) {
        for _ in 0..3 {
            if let Some(applied) =
                super::workspace::live_retry(&state, vec![chapter.to_string()], Some(take_id), None, true)
                    .await?
            {
                cleared = Some(applied.cleared);
                break;
            }
            if !state.run_active.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if cleared.is_none() && state.run_active.load(Ordering::SeqCst) {
            return Err(ApiError::conflict(
                "Pipeline is busy — try again in a moment",
            ));
        }
    }
    let cleared = match cleared {
        Some(cleared) => cleared,
        None => redo_idle(&state, chapter, take_id)?,
    };
    super::cast::invalidate_character_index(&state);
    if !state.run_active.load(Ordering::SeqCst) && start {
        let _ = super::run::resume_run_inner(state.clone(), false, Some(chapter.to_string()));
    }
    let current = state
        .run_state
        .read()
        .map(|state| state.clone())
        .unwrap_or_else(|_| "idle".to_owned());
    Ok(Json(json!({
        "ok": true,
        "take_id": take_id.to_string(),
        "cleared": cleared,
        "state": current,
    })))
}
