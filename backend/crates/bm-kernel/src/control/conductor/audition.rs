//! Ephemeral live audition: synthesize one line in a candidate voice without
//! touching the ledger or the store.

use super::*;
use crate::contracts::{Script, TakeSpec};
use crate::ids::{TakeId, Unit};
use crate::steps::StepId;
use base64::Engine as _;
use serde::Deserialize;
use std::path::Path;
use std::time::{Duration, Instant};

const AUDITION_IDLE_TTL: Duration = Duration::from_secs(60);

pub(super) struct CachedAuditionEngine {
    key: String,
    engine: crate::engine::Engine,
    last_used: Instant,
}

pub(super) type AuditionCache = Arc<Mutex<Option<CachedAuditionEngine>>>;

pub(super) fn clear_cache(cache: &AuditionCache) {
    let had = cache
        .lock()
        .ok()
        .and_then(|mut guard| guard.take())
        .is_some();
    if had {
        crate::engine::evict_sidecars();
    }
}

fn schedule_idle_eviction(cache: AuditionCache) {
    tokio::spawn(async move {
        tokio::time::sleep(AUDITION_IDLE_TTL).await;
        let _ = tokio::task::spawn_blocking(move || {
            let evicted = cache
                .lock()
                .ok()
                .is_some_and(|mut guard| {
                    if guard
                        .as_ref()
                        .is_some_and(|entry| entry.last_used.elapsed() >= AUDITION_IDLE_TTL)
                    {
                        *guard = None;
                        true
                    } else {
                        false
                    }
                });
            if evicted {
                crate::engine::evict_sidecars();
            }
        })
        .await;
    });
}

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
    let bg_state = state.clone();
    let spawned = tokio::task::spawn_blocking(move || {
        let mut text = req.text.unwrap_or_default();
        let caller_controls = req.controls.unwrap_or_else(|| json!({}));
        let mut controls = caller_controls.clone();
        if let (Some(chapter_ref), Some(line_id)) =
            (req.chapter.as_deref(), req.line_id.as_deref())
        {
            let ws = bg_state
                .workspace_snapshot()
                .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?;
            let chapter = ws
                .chapter(chapter_ref)
                .map_err(|e| AuditionFailure::bad_request(format!("{e:#}")))?;
            let unit = Unit::Chapter { id: chapter };
            let script = ws
                .get::<Script>(&unit, Some(StepId::DigestAssemble))
                .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?
                .or(ws
                    .get::<Script>(&unit, None)
                    .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?);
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
                    let book = ws
                        .tree()
                        .map_err(|e| AuditionFailure::bad_request(format!("{e:#}")))?;
                    text = book
                        .find(crate::book::NodeId::Chapter { id: chapter })
                        .map(|node| node.title.clone())
                        .unwrap_or_default();
                }
                let take_unit = Unit::Take { id: take_id };
                if let Some(spec) = ws
                    .get::<TakeSpec>(&take_unit, Some(StepId::RenderLines))
                    .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?
                    .or(ws
                        .get::<TakeSpec>(&take_unit, None)
                        .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?)
                {
                    if text.trim().is_empty() {
                        text = spec.text.clone();
                    }
                    controls = merge_controls(&spec.controls, &caller_controls);
                }
            }
        }
        if text.trim().is_empty() {
            return Err(AuditionFailure::bad_request(
                "audition needs text or a chapter and line_id",
            ));
        }
        synthesize(
            &bg_state,
            &req.voice,
            &text,
            &controls,
        )
    })
    .await
    .map_err(|e| ApiError::internal(format!("audition task failed: {e}")))?;
    let found = spawned.map_err(AuditionFailure::into_api)?;
    schedule_idle_eviction(Arc::clone(&state.audition));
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
    guard: &mut Option<CachedAuditionEngine>,
    origins: &Path,
    settings: &crate::settings::Settings,
    ws_dir: &Path,
) -> std::result::Result<bool, AuditionFailure> {
    if guard
        .as_ref()
        .is_some_and(|entry| entry.last_used.elapsed() >= AUDITION_IDLE_TTL)
    {
        *guard = None;
    }
    let key = cache_key(settings);
    if let Some(entry) = guard.as_mut() {
        if entry.key == key {
            entry.last_used = Instant::now();
            return Ok(true);
        }
    }
    let loaded = crate::engine::load_engine(origins, settings, ws_dir, true)
        .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?;
    *guard = loaded.map(|engine| CachedAuditionEngine {
        key,
        engine,
        last_used: Instant::now(),
    });
    Ok(guard.is_some())
}

pub(super) async fn engine_voices(
    state: &ConductorState,
) -> ApiResult<Vec<crate::engine::Voice>> {
    let bg_state = state.clone();
    let voiced = tokio::task::spawn_blocking(move || {
        let ws = bg_state
            .workspace_snapshot()
            .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?;
        let settings = ws.settings().clone();
        let store = StorePaths::new(&bg_state.store_dir);
        let mut guard = bg_state
            .audition
            .lock()
            .map_err(|_| AuditionFailure::internal("the audition cache lock is poisoned"))?;
        if !ensure_loaded(&mut guard, &store.origins, &settings, &bg_state.workspace_dir)? {
            return Ok(Vec::new());
        }
        Ok(guard
            .as_ref()
            .map(|entry| entry.engine.voices.clone())
            .unwrap_or_default())
    })
    .await
    .map_err(|e| ApiError::internal(format!("engine voices task failed: {e}")))?;
    let voices = voiced.map_err(AuditionFailure::into_api)?;
    if !voices.is_empty() {
        schedule_idle_eviction(Arc::clone(&state.audition));
    }
    Ok(voices)
}

fn synthesize(
    state: &ConductorState,
    voice: &str,
    text: &str,
    controls: &Value,
) -> std::result::Result<crate::speak::Synthesized, AuditionFailure> {
    let ws = state
        .workspace_snapshot()
        .map_err(|e| AuditionFailure::internal(format!("{e:#}")))?;
    let settings = ws.settings().clone();
    let store = StorePaths::new(&state.store_dir);
    let mut guard = state
        .audition
        .lock()
        .map_err(|_| AuditionFailure::internal("the audition cache lock is poisoned"))?;
    if !ensure_loaded(&mut guard, &store.origins, &settings, &state.workspace_dir)? {
        return Err(AuditionFailure::conflict("no TTS engine is configured"));
    }
    let entry = guard.as_mut().expect("the audition engine was loaded");
    entry.last_used = Instant::now();
    let engine = &entry.engine;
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
    let res = crate::speak::call(engine, &request).map_err(|failure| {
        let message = format!("{}: {}", failure.code, failure.why);
        if failure.kind == crate::failure::FailureKind::Config {
            AuditionFailure::bad_request(message)
        } else {
            AuditionFailure::internal(message)
        }
    });
    entry.last_used = Instant::now();
    res
}
