//! Ephemeral live audition: synthesize one line in a candidate voice without
//! touching the ledger or the store.

use super::*;
use crate::contracts::{Script, TakeSpec};
use crate::ids::{TakeId, Unit};
use crate::steps::StepId;
use base64::Engine as _;
use serde::Deserialize;
use std::path::Path;

pub(super) type AuditionCache = Arc<Mutex<Option<(String, crate::engine::Engine)>>>;

#[derive(Debug, Deserialize)]
pub(super) struct AuditionRequest {
    voice: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    chapter: Option<String>,
    #[serde(default)]
    line_id: Option<String>,
    #[serde(default)]
    controls: Option<Value>,
}

pub(super) async fn audition(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(req): Json<AuditionRequest>,
) -> ApiResult<Json<Value>> {
    let mut text = req.text.unwrap_or_default();
    let caller_controls = req.controls.unwrap_or_else(|| json!({}));
    let mut controls = caller_controls.clone();
    if let (Some(chapter_ref), Some(line_id)) = (req.chapter.as_deref(), req.line_id.as_deref()) {
        let ws = Workspace::open_dir(&state.workspace_dir)?;
        let chapter = ws
            .chapter(chapter_ref)
            .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
        let unit = Unit::Chapter { id: chapter };
        let script = ws
            .get::<Script>(&unit, Some(StepId::DigestAssemble))?
            .or(ws.get::<Script>(&unit, None)?);
        let line_id = line_id.trim();
        let line = script.as_ref().and_then(|script| {
            script.lines.iter().find(|line| {
                line.id.to_string() == line_id || line.id.n.to_string() == line_id
            })
        });
        let title_id = TakeId::Title { chapter };
        let take_id = if line_id.eq_ignore_ascii_case("title")
            || line_id == title_id.to_string()
        {
            Some(title_id)
        } else {
            line.map(|line| {
                if text.trim().is_empty() {
                    text = line.text.clone();
                }
                TakeId::Line {
                    chapter,
                    line: line.id,
                }
            })
        };
        if let Some(take_id) = take_id {
            if text.trim().is_empty() && matches!(take_id, TakeId::Title { .. }) {
                let book = ws.tree().map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
                text = book
                    .find(crate::book::NodeId::Chapter { id: chapter })
                    .map(|node| node.title.clone())
                    .unwrap_or_default();
            }
            let take_unit = Unit::Take { id: take_id };
            if let Some(spec) = ws
                .get::<TakeSpec>(&take_unit, Some(StepId::RenderLines))?
                .or(ws.get::<TakeSpec>(&take_unit, None)?)
            {
                if text.trim().is_empty() {
                    text = spec.text.clone();
                }
                controls = merge_controls(&spec.controls, &caller_controls);
            }
        }
    }
    if text.trim().is_empty() {
        return Err(ApiError::bad_request(
            "audition needs text or a chapter and line_id",
        ));
    }
    let voice = req.voice;
    let ws_dir = state.workspace_dir.clone();
    let store_dir = state.store_dir.clone();
    let cache = Arc::clone(&state.audition);
    let spawned = tokio::task::spawn_blocking(move || {
        synthesize(&ws_dir, &store_dir, &cache, &voice, &text, &controls)
    })
    .await
    .map_err(|e| ApiError::internal(format!("audition task failed: {e}")))?;
    let found = spawned.map_err(AuditionFailure::into_api)?;
    Ok(Json(json!({
        "ok": true,
        "format": found.format,
        "duration": found.duration,
        "audio": base64::engine::general_purpose::STANDARD.encode(&found.bytes),
    })))
}

fn merge_controls(base: &Value, overlay: &Value) -> Value {
    match (base, overlay) {
        (Value::Object(base), Value::Object(overlay)) => {
            let mut out = base.clone();
            for (key, value) in overlay {
                let merged = out
                    .get(key)
                    .map_or_else(|| value.clone(), |existing| merge_controls(existing, value));
                out.insert(key.clone(), merged);
            }
            Value::Object(out)
        }
        (_, Value::Object(_)) => merge_controls(&json!({}), overlay),
        (_, Value::Null) => base.clone(),
        (_, overlay) => overlay.clone(),
    }
}

struct AuditionFailure {
    status: StatusCode,
    message: String,
}

impl AuditionFailure {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }

    fn into_api(self) -> ApiError {
        ApiError {
            status: self.status,
            message: self.message,
        }
    }
}

fn cache_key(settings: &crate::settings::Settings) -> String {
    serde_json::to_string(&json!({
        "engine": settings.get("models.engine"),
        "packs": settings.get("casting.voice_packs"),
    }))
    .unwrap_or_default()
}

fn ensure_loaded(
    guard: &mut Option<(String, crate::engine::Engine)>,
    origins: &Path,
    settings: &crate::settings::Settings,
    ws_dir: &Path,
) -> std::result::Result<bool, AuditionFailure> {
    let key = cache_key(settings);
    if guard.as_ref().is_some_and(|(current, _)| current == &key) {
        return Ok(true);
    }
    let loaded = crate::engine::load_engine(origins, settings, ws_dir, true)
        .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?;
    *guard = loaded.map(|engine| (key, engine));
    Ok(guard.is_some())
}

pub(super) async fn engine_voices(
    state: &ConductorState,
) -> ApiResult<Vec<crate::engine::Voice>> {
    let ws_dir = state.workspace_dir.clone();
    let store_dir = state.store_dir.clone();
    let cache = Arc::clone(&state.audition);
    let voiced = tokio::task::spawn_blocking(move || {
        let ws = Workspace::open_dir(&ws_dir)
            .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?;
        let settings = ws.settings().clone();
        let store = StorePaths::new(&store_dir);
        let mut guard = cache
            .lock()
            .map_err(|_| AuditionFailure::internal("the audition cache lock is poisoned"))?;
        if !ensure_loaded(&mut guard, &store.origins, &settings, &ws_dir)? {
            return Ok(Vec::new());
        }
        Ok(guard
            .as_ref()
            .map(|(_, engine)| engine.voices.clone())
            .unwrap_or_default())
    })
    .await
    .map_err(|e| ApiError::internal(format!("engine voices task failed: {e}")))?;
    voiced.map_err(AuditionFailure::into_api)
}

fn synthesize(
    ws_dir: &Path,
    store_dir: &Path,
    cache: &AuditionCache,
    voice: &str,
    text: &str,
    controls: &Value,
) -> std::result::Result<crate::speak::Synthesized, AuditionFailure> {
    let ws = Workspace::open_dir(ws_dir).map_err(|e| AuditionFailure::internal(format!("{e:#}")))?;
    let settings = ws.settings().clone();
    let store = StorePaths::new(store_dir);
    let mut guard = cache
        .lock()
        .map_err(|_| AuditionFailure::internal("the audition cache lock is poisoned"))?;
    if !ensure_loaded(&mut guard, &store.origins, &settings, ws_dir)? {
        return Err(AuditionFailure::conflict("no TTS engine is configured"));
    }
    let engine = &guard.as_ref().expect("the audition engine was loaded").1;
    if engine.voice(voice).is_none() {
        return Err(AuditionFailure::bad_request(format!(
            "unknown voice {voice:?}"
        )));
    }
    let request = json!({
        "voice": voice,
        "text": text,
        "controls": controls,
    });
    crate::speak::call(engine, &request).map_err(|failure| {
        let message = format!("{}: {}", failure.code, failure.why);
        if failure.kind == crate::failure::FailureKind::Config {
            AuditionFailure::bad_request(message)
        } else {
            AuditionFailure::internal(message)
        }
    })
}
