//! Cast Studio endpoints: character index cache, segments, voice replace, and merge.

use super::*;
use crate::cast_studio::{self, CharacterIndex};
use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
pub(super) struct SegmentQuery {
    #[serde(default)]
    cursor: usize,
    #[serde(default = "default_segment_limit")]
    limit: usize,
}

fn default_segment_limit() -> usize {
    50
}

#[derive(Debug, Deserialize)]
pub(super) struct VoiceReplaceRequest {
    voice: String,
    #[serde(default = "default_pinned")]
    pinned: bool,
    #[serde(default)]
    dry_run: bool,
}

fn default_pinned() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub(super) struct CharacterMergeRequest {
    from: String,
    into: String,
    #[serde(default)]
    dry_run: bool,
}

fn get_or_build_character_index(state: &ConductorState) -> Result<CharacterIndex> {
    if let Ok(guard) = state.character_index.read() {
        if let Some(idx) = guard.as_ref() {
            return Ok(idx.clone());
        }
    }
    let ws = state.workspace_snapshot()?;
    let built = CharacterIndex::build(&ws)?;
    if let Ok(mut guard) = state.character_index.write() {
        *guard = Some(built.clone());
    }
    Ok(built)
}

pub(super) fn invalidate_character_index(state: &ConductorState) {
    if let Ok(mut guard) = state.character_index.write() {
        *guard = None;
    }
}

pub(super) async fn get_characters(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Vec<cast_studio::CharacterSummary>>> {
    let characters = tokio::task::spawn_blocking(move || -> ApiResult<_> {
        Ok(get_or_build_character_index(&state)?.characters())
    })
    .await
    .map_err(|e| ApiError::internal(format!("characters task failed: {e}")))??;
    Ok(Json(characters))
}

pub(super) async fn get_character_segments(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<SegmentQuery>,
) -> ApiResult<Json<cast_studio::SegmentPage>> {
    let page = tokio::task::spawn_blocking(move || -> ApiResult<_> {
        Ok(get_or_build_character_index(&state)?.segments(&id, q.cursor, q.limit))
    })
    .await
    .map_err(|e| ApiError::internal(format!("segments task failed: {e}")))??;
    Ok(Json(page))
}

pub(super) async fn replace_character_voice(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<VoiceReplaceRequest>,
) -> ApiResult<Json<cast_studio::ImpactPreview>> {
    let mut ws = Workspace::open_dir(&state.workspace_dir)?;
    let store = StorePaths::new(&state.store_dir);
    let catalog = crate::engine::voice_pack::catalog(&store.origins, ws.settings())?;
    let engine_voices = super::audition::engine_voices(&state).await.unwrap_or_default();
    let languages = catalog
        .iter()
        .find(|voice| voice.id == req.voice)
        .map(|voice| voice.languages.clone())
        .or_else(|| {
            engine_voices
                .iter()
                .find(|voice| voice.id == req.voice)
                .map(|voice| voice.languages.clone())
        })
        .ok_or_else(|| ApiError::bad_request(format!("unknown voice {:?}", req.voice)))?;
    let target = ws
        .settings()
        .get("language.target")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !target.is_empty()
        && !languages.iter().any(|language| {
            language == target
                || crate::engine::base_tag(language) == crate::engine::base_tag(target)
        })
    {
        return Err(ApiError::bad_request(format!(
            "voice {:?} does not speak the target language {target:?}",
            req.voice
        )));
    }
    if req.dry_run {
        return Ok(Json(CharacterIndex::build(&ws)?.impact_for(&id)));
    }
    if state.run_active.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(ApiError::conflict(
            "Cannot modify cast while pipeline is running — stop the run first",
        ));
    }
    let impact = cast_studio::apply_voice_replace(&mut ws, &id, &req.voice, req.pinned)
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    invalidate_character_index(&state);
    Ok(Json(impact))
}

pub(super) async fn merge_characters(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(req): Json<CharacterMergeRequest>,
) -> ApiResult<Json<cast_studio::ImpactPreview>> {
    let mut ws = Workspace::open_dir(&state.workspace_dir)?;
    if req.dry_run {
        let idx = CharacterIndex::build(&ws)?;
        let impact = cast_studio::preview_character_merge(&idx, &req.from, &req.into)
            .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
        return Ok(Json(impact));
    }
    if state.run_active.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(ApiError::conflict(
            "Cannot modify cast while pipeline is running — stop the run first",
        ));
    }
    let impact = cast_studio::apply_character_merge(&mut ws, &req.from, &req.into)
        .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    invalidate_character_index(&state);
    Ok(Json(impact))
}
