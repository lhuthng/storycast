//! Workspace metadata, settings, chapters, voices, scripts, and registry pack handlers.

use super::*;
use crate::bible::Bible;
use crate::book::Book;
use crate::cast_studio::SegmentItem;
use crate::contracts::{Cast, CueSheet, Script, Take, TakeSpec};
use crate::ids::{ChapterId, Speaker, TakeId, Unit};
use crate::runner::schedule;
use crate::settings::Settings;
use crate::steps::StepId;
use std::sync::atomic::Ordering;

pub(super) async fn get_workspace(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    let value = tokio::task::spawn_blocking(move || -> ApiResult<Value> {
        let ws = state.workspace_snapshot()?;
        let descriptor = bm_protocol::find_descriptor(&state.workspace_dir)
            .and_then(|p| bm_protocol::WorkspaceDescriptor::read(&p).ok());
        Ok(json!({
            "name": ws.name(),
            "dir": ws.dir(),
            "conductor_id": state.conductor_id,
            "descriptor": descriptor,
            "settings": ws.settings().to_json(),
        }))
    })
    .await
    .map_err(|e| ApiError::internal(format!("workspace task failed: {e}")))??;
    Ok(Json(value))
}

pub(super) async fn get_settings(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    let value = tokio::task::spawn_blocking(move || -> ApiResult<Value> {
        let ws = state.workspace_snapshot()?;
        Ok(ws.settings().to_json())
    })
    .await
    .map_err(|e| ApiError::internal(format!("settings task failed: {e}")))??;
    Ok(Json(value))
}

pub(super) async fn patch_settings(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(patch): Json<Value>,
) -> ApiResult<Json<Value>> {
    let obj = patch
        .as_object()
        .ok_or_else(|| ApiError::bad_request("patch must be a JSON object"))?;
    let _ws_guard = state
        .ws_lock
        .lock()
        .map_err(|_| ApiError::internal("workspace lock poisoned"))?;
    let mut ws = Workspace::open_dir(&state.workspace_dir)?;
    let mut settings: Settings = ws.settings().clone();
    let touches_models = obj
        .keys()
        .any(|key| key == "models" || key.starts_with("models."));
    let touches_mix_output = obj
        .keys()
        .any(|key| key == "mix" || key == "mix.output" || key.starts_with("mix.output."));
    let touches_speak_audio = obj
        .keys()
        .any(|key| key == "speak" || key == "speak.audio" || key.starts_with("speak.audio."));
    for (k, v) in obj {
        settings
            .set(k, v.clone())
            .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    }
    if touches_models {
        let ids: std::collections::BTreeSet<String> =
            crate::provider::registry::load_providers(&state.store_dir)?
                .into_keys()
                .collect();
        crate::models::validate(&settings, Some(&ids))
            .map_err(|why| ApiError::bad_request(format!("models: {why}")))?;
    }
    if touches_mix_output {
        bm_protocol::MixOutputConfig::from_settings_value(settings.get("mix.output"))
            .map_err(|e| ApiError::bad_request(format!("mix.output: {e:#}")))?;
    }
    if touches_speak_audio {
        bm_protocol::SegmentAudioConfig::from_settings_value(settings.get("speak.audio"))
            .map_err(|e| ApiError::bad_request(format!("speak.audio: {e:#}")))?;
    }
    ws.set_settings(settings.clone())?;
    state.invalidate_workspace_cache();
    Ok(Json(settings.to_json()))
}

pub(super) async fn get_chapters(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    let value = tokio::task::spawn_blocking(move || chapters_blocking(&state))
        .await
        .map_err(|e| ApiError::internal(format!("chapters task failed: {e}")))??;
    Ok(Json(value))
}

fn chapters_blocking(state: &ConductorState) -> ApiResult<Value> {
    let ws = state.workspace_snapshot()?;
    let book = ws.tree()?;
    let ledger = ws.ledger();
    // Track unresolved failures per exact unit+step so a different take succeeding
    // in the same chapter doesn't mask a failed take.
    let mut unit_failures: BTreeMap<(crate::ids::Unit, StepId), String> = BTreeMap::new();
    for ev in ledger.events() {
        match &ev.kind {
            crate::ledger::LogKind::Failed { failure, unit, .. } => {
                unit_failures.insert((*unit, failure.blame), failure.why.clone());
            }
            crate::ledger::LogKind::Op {
                op: crate::ops::Op::Redo { units, from, .. },
                ..
            } => {
                unit_failures.retain(|(u, step), _| {
                    !(crate::ledger::covers(units, u) && crate::ledger::at_or_after(*step, *from))
                });
            }
            crate::ledger::LogKind::Artifact { record }
                if record.status == crate::ledger::Status::Accepted =>
            {
                if let Some(rec_step) = record.step {
                    unit_failures.remove(&(record.unit, rec_step));
                }
            }
            _ => {}
        }
    }
    let failed_units: BTreeSet<crate::ids::Unit> =
        unit_failures.keys().map(|(unit, _)| *unit).collect();
    let mut failed_takes: BTreeMap<crate::ids::ChapterId, BTreeSet<crate::ids::Unit>> =
        BTreeMap::new();
    for (unit, _) in unit_failures.keys() {
        if let crate::ids::Unit::Take { .. } = unit {
            if let Some(cid) = unit.chapter() {
                failed_takes.entry(cid).or_default().insert(*unit);
            }
        }
    }
    let mut active_failures: BTreeMap<crate::ids::ChapterId, (String, String)> = BTreeMap::new();
    for ((unit, step), why) in &unit_failures {
        if let Some(cid) = unit.chapter() {
            active_failures
                .entry(cid)
                .or_insert_with(|| (step.to_string(), why.clone()));
        }
    }
    // Map each chapter ID to its reading-order ordinal and enclosing volume/section label.
    let ordinal_map = chapter_index(&book);

    // Snapshot live in-flight jobs for currently connected workers so fresh UI clients
    // immediately see which chapters are actively being processed.
    let live_workers: BTreeSet<String> = state
        .workers
        .read()
        .map(|m| {
            m.values()
                .filter(|w| w.online)
                .flat_map(|w| [w.alias.clone(), w.worker_id.clone()])
                .collect()
        })
        .unwrap_or_default();
    let mut chapter_in_flight: BTreeMap<crate::ids::ChapterId, (usize, String, String)> =
        BTreeMap::new();
    if let Ok(list) = state.in_flight.read() {
        for job in list.iter() {
            if !live_workers.contains(&job.worker) {
                continue;
            }
            if let Some(cid) = job.unit.chapter() {
                let entry = chapter_in_flight
                    .entry(cid)
                    .or_insert_with(|| (0, job.step.to_string(), job.worker.clone()));
                entry.0 += 1;
                entry.1 = job.step.to_string();
                entry.2 = job.worker.clone();
            }
        }
    }

    let chapters: Vec<Value> = book
        .chapters()
        .into_iter()
        .enumerate()
        .map(|(idx, id)| {
            let title = book
                .find(crate::book::NodeId::Chapter { id })
                .map(|n| n.title.as_str())
                .unwrap_or("");
            let (ordinal, group) = ordinal_map.get(&id).cloned().unwrap_or((idx + 1, None));
            let unit = crate::ids::Unit::Chapter { id };
            let crawled = ledger.current("SourceText", &unit).is_some()
                || ledger.current("ChapterText", &unit).is_some();
            let digested = ledger.current("Script", &unit).is_some();
            let mixed_audio = ws
                .get::<crate::contracts::ChapterAudio>(&unit, Some(StepId::MergeMix))
                .ok()
                .flatten()
                .or_else(|| {
                    ws.get::<crate::contracts::ChapterAudio>(&unit, None)
                        .ok()
                        .flatten()
                });
            let mixed = mixed_audio.is_some();
            let stale_audio = mixed && !crate::mix::chapter_audio_current(&ws, id);
            let audio_hash = mixed_audio.as_ref().map(|a| a.audio.hash.to_string());
            let duration = mixed_audio.as_ref().map(|a| a.duration);
            let take_ids = crate::lines::known_takes(&ws, id);
            let total_takes = take_ids.len();
            let mut spoken_takes = 0usize;
            let mut stale_takes = 0usize;
            for take_id in &take_ids {
                let take_unit = crate::ids::Unit::Take { id: *take_id };
                let has_take = ledger
                    .latest("Take", &take_unit, Some(StepId::RenderSpeak))
                    .is_some()
                    && !failed_units.contains(&take_unit);
                if has_take {
                    spoken_takes += 1;
                    if !crate::lines::saved_take_current(&ws, &take_unit) {
                        stale_takes += 1;
                    }
                }
            }
            let failed_takes = failed_takes.get(&id).map_or(0, BTreeSet::len);
            let spoken =
                (mixed && !stale_audio) || (total_takes > 0 && spoken_takes == total_takes && failed_takes == 0);
            let failure = active_failures.get(&id);
            let active = chapter_in_flight.get(&id);
            let status = if failure.is_some() {
                "failed"
            } else if mixed && !stale_audio {
                "done"
            } else if active.is_some() || spoken || digested || crawled || stale_audio {
                "in_progress"
            } else {
                "pending"
            };
            json!({
                "id": id.to_string(),
                "ordinal": ordinal,
                "title": title,
                "group": group,
                "crawled": crawled,
                "digested": digested,
                "spoken": spoken,
                "mixed": mixed,
                "total_takes": total_takes,
                "spoken_takes": spoken_takes,
                "stale_takes": stale_takes,
                "stale_audio": stale_audio,
                "failed_takes": failed_takes,
                "active_jobs": active.map_or(0, |(n, _, _)| *n),
                "active_step": active.map(|(_, s, _)| s.as_str()),
                "active_worker": active.map(|(_, _, w)| w.as_str()),
                "audio_hash": audio_hash,
                "duration": duration,
                "status": status,
                "failed_step": failure.map(|(s, _)| s.as_str()),
                "failed_reason": failure.map(|(_, r)| r.as_str()),
            })
        })
        .collect();
    Ok(json!({ "chapters": chapters }))
}

#[derive(Debug, Default, serde::Deserialize)]
pub(super) struct RetryFailedRequest {
    #[serde(default)]
    ids: Vec<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
pub(super) struct RetryChapterRequest {
    #[serde(default)]
    from: Option<String>,
}

pub(super) async fn retry_chapter(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<RetryChapterRequest>>,
) -> ApiResult<Json<Value>> {
    let explicit_from = match body.and_then(|Json(r)| r.from) {
        Some(name) if !name.trim().is_empty() => Some(
            name.trim()
                .parse::<StepId>()
                .map_err(|e| ApiError::bad_request(format!("invalid step {name:?}: {e}")))?,
        ),
        _ => None,
    };
    retry_chapters(state, vec![id], true, explicit_from).await
}

pub(super) async fn retry_failed(
    _auth: Authed,
    State(state): State<ConductorState>,
    body: Option<Json<RetryFailedRequest>>,
) -> ApiResult<Json<Value>> {
    let ids = body.map(|Json(req)| req.ids).unwrap_or_default();
    retry_chapters(state, ids, false, None).await
}

async fn retry_chapters(
    state: ConductorState,
    mut ids: Vec<String>,
    only_named: bool,
    explicit_from: Option<StepId>,
) -> ApiResult<Json<Value>> {
    if ids.is_empty() {
        let ws = Workspace::open_dir(&state.workspace_dir)?;
        ids = crate::retry::failed_chapters(&ws)?
            .into_iter()
            .map(|id| id.to_string())
            .collect();
    }
    if ids.is_empty() {
        return Err(ApiError::bad_request("no chapter has a failure to retry"));
    }
    {
        let ws = Workspace::open_dir(&state.workspace_dir)?;
        for id in &ids {
            ws.chapter(id)
                .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
        }
    }

    if state.run_stop.load(Ordering::SeqCst) {
        return Err(ApiError::conflict(
            "Pipeline is stopping — try Retry again in a moment",
        ));
    }

    if state.run_active.load(Ordering::SeqCst) {
        for _ in 0..3 {
            if let Some(applied) =
                live_retry(&state, ids.clone(), None, explicit_from, only_named).await?
            {
                log_retries(&state, &ids, &applied);
                return Ok(Json(json!({
                    "ok": true,
                    "from": applied.from,
                    "cleared": applied.cleared,
                    "state": "running",
                    "started": false,
                })));
            }
            if !state.run_active.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        if state.run_active.load(Ordering::SeqCst) {
            return Err(ApiError::conflict(
                "Pipeline is busy — try Retry again in a moment",
            ));
        }
    }

    let mut cleared = 0usize;
    let mut waits_for_inputs = false;
    let mut from = None;
    let mut retried_any = false;
    {
        let _ws_guard = state.ws_lock.lock();
        let mut ws = Workspace::open_dir(&state.workspace_dir)?;
        let mut last_err = None;
        for id in &ids {
            let res = match explicit_from {
                Some(step) => crate::retry::redo_chapter_from(&mut ws, id, step),
                None => crate::retry::retry_chapter(&mut ws, id),
            };
            let retried = match res {
                Ok(retried) => retried,
                Err(e) if !only_named && e.to_string().contains("has no failure to retry") => {
                    last_err = Some(e);
                    continue;
                }
                Err(e) => return Err(ApiError::bad_request(format!("{e:#}"))),
            };
            retried_any = true;
            cleared += retried.cleared;
            waits_for_inputs |= retried.waits_for_inputs;
            if from.is_none() {
                from = Some(retried.from);
            }
            emit_conductor_log(
                &state,
                LogLevel::Info,
                "chapter.retry",
                format!(
                    "Retrying chapter {id} from {} (cleared {} record(s))",
                    retried.from, retried.cleared
                ),
            );
        }
        if !retried_any {
            if let Some(e) = last_err {
                return Err(ApiError::bad_request(format!("{e:#}")));
            }
            return Err(ApiError::bad_request("no chapter has a failure to retry"));
        }
    }
    cast::invalidate_character_index(&state);
    let only_chapter = (only_named && ids.len() == 1).then(|| ids[0].clone());
    if !state.run_active.load(Ordering::SeqCst) {
        let _ = run::resume_run_inner(state, waits_for_inputs, only_chapter);
    }
    Ok(Json(json!({
        "ok": true,
        "from": from.map(|step| step.to_string()).unwrap_or_default(),
        "cleared": cleared,
        "state": "running",
        "started": true,
    })))
}

pub(super) async fn live_retry(
    state: &ConductorState,
    chapters: Vec<String>,
    retake: Option<TakeId>,
    from: Option<StepId>,
    only_named: bool,
) -> ApiResult<Option<crate::fleet::RetryApplied>> {
    let tx = state
        .run_retry
        .lock()
        .ok()
        .and_then(|slot| slot.clone());
    let Some(tx) = tx else {
        return Ok(None);
    };
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    if tx
        .send(crate::fleet::RetryRequest {
            chapters,
            reply: reply_tx,
            retake,
            from,
            only_named,
        })
        .is_err()
    {
        return Ok(None);
    }
    let applied = tokio::task::spawn_blocking(move || {
        reply_rx.recv_timeout(std::time::Duration::from_secs(15))
    })
    .await
    .map_err(|e| ApiError::internal(format!("retry wait failed: {e}")))?;
    match applied {
        Ok(Ok(applied)) => Ok(Some(applied)),
        Ok(Err(why)) => Err(ApiError::bad_request(why)),
        Err(_) => Err(ApiError::conflict(
            "Pipeline did not take the retry — try again in a moment",
        )),
    }
}

fn log_retries(state: &ConductorState, ids: &[String], applied: &crate::fleet::RetryApplied) {
    for id in ids {
        emit_conductor_log(
            state,
            LogLevel::Info,
            "chapter.retry",
            format!(
                "Retrying chapter {id} from {} (cleared {} record(s))",
                applied.from, applied.cleared
            ),
        );
    }
}

pub(super) async fn get_voices(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    let bg = state.clone();
    let mut voices = tokio::task::spawn_blocking(move || -> ApiResult<_> {
        let ws = bg.workspace_snapshot()?;
        let store = StorePaths::new(&bg.store_dir);
        Ok(crate::engine::voice_pack::catalog(&store.origins, ws.settings())?)
    })
    .await
    .map_err(|e| ApiError::internal(format!("voices task failed: {e}")))??;
    let known: BTreeSet<String> = voices.iter().map(|voice| voice.id.clone()).collect();
    for voice in super::audition::engine_voices(&state).await.unwrap_or_default() {
        if known.contains(&voice.id) {
            continue;
        }
        voices.push(crate::engine::voice_pack::VoiceListing {
            id: voice.id,
            name: voice.name,
            pack: "engine".to_owned(),
            languages: voice.languages,
            tags: voice.tags,
            clips: Vec::new(),
            prompt: None,
        });
    }
    voices.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(Json(json!({ "voices": voices })))
}

pub(super) fn chapter_index(book: &Book) -> BTreeMap<ChapterId, (usize, Option<String>)> {
    let mut map = BTreeMap::new();
    let mut next_ord = 1usize;
    fn walk(
        nodes: &[crate::book::Node],
        group: Option<&str>,
        next_ord: &mut usize,
        out: &mut BTreeMap<ChapterId, (usize, Option<String>)>,
    ) {
        for node in nodes {
            match node.id {
                crate::book::NodeId::Volume { n } => {
                    let label = if node.title.is_empty() {
                        format!("Volume {n}")
                    } else {
                        node.title.clone()
                    };
                    walk(&node.children, Some(&label), next_ord, out);
                }
                crate::book::NodeId::Section { n } => {
                    let label = if node.title.is_empty() {
                        format!("Section {n}")
                    } else {
                        node.title.clone()
                    };
                    walk(&node.children, Some(&label), next_ord, out);
                }
                crate::book::NodeId::Chapter { id } => {
                    out.insert(id, (*next_ord, group.map(str::to_owned)));
                    *next_ord += 1;
                }
            }
        }
    }
    walk(&book.tree, None, &mut next_ord, &mut map);
    map
}

fn speaker_name(speaker: Speaker, bible: &Bible) -> (String, String) {
    match speaker {
        Speaker::Narrator => ("narrator".to_owned(), "Narrator".to_owned()),
        Speaker::Entity { id } => {
            let name = bible
                .entities
                .iter()
                .find(|entity| entity.id == id)
                .and_then(|entity| {
                    entity
                        .names
                        .iter()
                        .find(|name| name.primary)
                        .or_else(|| entity.names.first())
                        .map(|name| name.text.clone())
                })
                .unwrap_or_else(|| id.to_string());
            (id.to_string(), name)
        }
        Speaker::Anonymous { n, .. } | Speaker::Unnumbered { n } => {
            (format!("anon:{n}"), format!("Anonymous {n}"))
        }
    }
}

fn voice_for(speaker: Speaker, cast: &Cast) -> Option<String> {
    match speaker {
        Speaker::Narrator => cast
            .slots
            .iter()
            .find(|slot| slot.profile == "Narrator" && slot.n == 1)
            .map(|slot| slot.voice.clone()),
        Speaker::Entity { id } => cast
            .entries
            .iter()
            .find(|entry| entry.entity == id)
            .map(|entry| entry.voice.clone()),
        Speaker::Anonymous { .. } | Speaker::Unnumbered { .. } => None,
    }
}

pub(super) async fn get_chapter_composition(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let value = tokio::task::spawn_blocking(move || compose_chapter(&state, &id))
        .await
        .map_err(|e| ApiError::internal(format!("composition task failed: {e}")))??;
    Ok(Json(value))
}

pub(super) async fn get_chapter_score(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<axum::response::Response> {
    let bytes = tokio::task::spawn_blocking(move || -> ApiResult<Vec<u8>> {
        let ws = state.workspace_snapshot()?;
        let chapter = ws
            .chapter(&id)
            .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
        let score = ws
            .get::<crate::contracts::ScoreSheet>(
                &Unit::Chapter { id: chapter },
                Some(StepId::MergeMix),
            )?
            .ok_or_else(|| ApiError::not_found("chapter has no compiled .sco ScoreSheet yet"))?;
        ws.store()
            .get(crate::store::BlobKind::Score, &score.score.hash)
            .map_err(|e| ApiError::not_found(format!("missing score blob: {e:#}")))
    })
    .await
    .map_err(|e| ApiError::internal(format!("score task failed: {e}")))??;

    axum::response::Response::builder()
        .status(axum::http::StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/octet-stream")
        .body(axum::body::Body::from(bytes))
        .map_err(|e| ApiError::internal(format!("building response: {e}")))
}

fn compose_chapter(state: &ConductorState, id: &str) -> ApiResult<Value> {
    let ws = state.workspace_snapshot()?;
    let chapter = ws
        .chapter(id)
        .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
    let book = ws.tree()?;
    let ordinals = chapter_index(&book);
    let (ordinal, group) = ordinals
        .get(&chapter)
        .cloned()
        .unwrap_or((0, None));
    let title = book
        .find(crate::book::NodeId::Chapter { id: chapter })
        .map(|node| node.title.clone())
        .unwrap_or_default();
    let bible = ws
        .get::<Bible>(&Unit::Book, None)?
        .unwrap_or_else(Bible::empty);
    let cast = ws
        .get::<Cast>(&Unit::Book, Some(StepId::RenderCast))?
        .or(ws.get::<Cast>(&Unit::Book, None)?)
        .unwrap_or_else(Cast::empty);
    let unit = Unit::Chapter { id: chapter };
    let script = ws
        .get::<Script>(&unit, Some(StepId::DigestAssemble))?
        .or(ws.get::<Script>(&unit, None)?);

    let mut items: Vec<SegmentItem> = Vec::new();
    let mut push_item = |take_id: TakeId,
                         speaker: Speaker,
                         text: String,
                         mood: Vec<String>| {
        let take_unit = Unit::Take { id: take_id };
        let spec = ws
            .get::<TakeSpec>(&take_unit, Some(StepId::RenderLines))
            .ok()
            .flatten()
            .or_else(|| ws.get::<TakeSpec>(&take_unit, None).ok().flatten());
        let take = ws
            .get::<Take>(&take_unit, Some(StepId::RenderSpeak))
            .ok()
            .flatten();
        let voice = voice_for(speaker, &cast)
            .or_else(|| spec.as_ref().map(|spec| spec.voice.clone()));
        let (speaker_id, speaker_display) = speaker_name(speaker, &bible);
        let stale = take.is_some() && !crate::lines::saved_take_current(&ws, &take_unit);
        items.push(SegmentItem {
            chapter_id: chapter.to_string(),
            chapter_ordinal: ordinal,
            chapter_title: title.clone(),
            line_id: take_id.to_string(),
            speaker: speaker_id,
            speaker_name: speaker_display,
            voice,
            text: spec.as_ref().map(|spec| spec.text.clone()).unwrap_or(text),
            mood,
            audio_hash: take.as_ref().map(|take| take.audio.hash.to_string()),
            duration: take.as_ref().map(|take| take.duration),
            stale,
        });
    };

    if let Some(script) = &script {
        let title_id = TakeId::Title { chapter };
        let title_unit = Unit::Take { id: title_id };
        let has_title = ws
            .get::<TakeSpec>(&title_unit, Some(StepId::RenderLines))?
            .is_some()
            || ws
                .get::<Take>(&title_unit, Some(StepId::RenderSpeak))?
                .is_some();
        if has_title {
            push_item(
                title_id,
                Speaker::Narrator,
                title.clone(),
                Vec::new(),
            );
        }
        for line in &script.lines {
            push_item(
                TakeId::Line {
                    chapter,
                    line: line.id,
                },
                line.speaker,
                line.text.clone(),
                line.mood.clone(),
            );
        }
    }

    let mixed = ws
        .get::<crate::contracts::ChapterAudio>(&unit, Some(StepId::MergeMix))?
        .or(ws.get::<crate::contracts::ChapterAudio>(&unit, None)?);
    let stale_audio = mixed.is_some() && !crate::mix::chapter_audio_current(&ws, chapter);
    let cues: Vec<Value> = ws
        .get::<CueSheet>(&unit, Some(StepId::MergeMix))?
        .or(ws.get::<CueSheet>(&unit, None)?)
        .map(|sheet| {
            sheet
                .cues
                .iter()
                .filter_map(|timed| {
                    Some(json!({
                        "at": timed.at,
                        "kind": serde_json::to_value(timed.cue.kind).ok()?,
                        "tags": timed.cue.tags,
                    }))
                })
                .collect()
        })
        .unwrap_or_default();
    let total_takes = items.len();
    let stale_takes = items.iter().filter(|item| item.stale).count();
    Ok(json!({
        "chapter": {
            "id": chapter.to_string(),
            "ordinal": ordinal,
            "title": title,
            "group": group,
            "audio_hash": mixed.as_ref().map(|audio| audio.audio.hash.to_string()),
            "duration": mixed.as_ref().map(|audio| audio.duration),
            "stale_audio": stale_audio,
        },
        "items": items,
        "cues": cues,
        "total_takes": total_takes,
        "stale_takes": stale_takes,
    }))
}

pub(super) async fn get_scripts(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> Json<Value> {
    let items = tokio::task::spawn_blocking(move || {
        let store = StorePaths::new(&state.store_dir);
        let mut items: Vec<Value> = Vec::new();
        if let Ok(ws) = state.workspace_snapshot() {
            if let Ok(chain) = schedule::open_chain_meta(&ws, &store.library, &store.origins) {
                for pkg in chain.packages() {
                    items.push(json!({
                        "name": pkg.name,
                        "version": pkg.version,
                        "layer": "package",
                    }));
                }
            }
        }
        let local_scripts = state.workspace_dir.join("scripts");
        if let Ok(rd) = std::fs::read_dir(&local_scripts) {
            for entry in rd.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if !name.starts_with('.') {
                        items.push(json!({
                            "name": name,
                            "version": "local",
                            "layer": "workspace",
                        }));
                    }
                }
            }
        }
        items
    })
    .await
    .unwrap_or_default();
    Json(json!({ "scripts": items }))
}

pub(super) async fn get_registry_packs(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Vec<bm_protocol::CatalogEntry>>> {
    Ok(Json(crate::registry::scan_store(&state.store_dir)?))
}

pub(super) async fn get_preflight(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<bm_protocol::PreflightReport>> {
    let check_state = state.clone();
    let report = tokio::task::spawn_blocking(move || run_preflight(&check_state))
        .await
        .map_err(|e| ApiError::internal(format!("preflight task failed: {e}")))??;
    Ok(Json(report))
}

pub(super) async fn install_pack(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(req): Json<bm_protocol::InstallPackRequest>,
) -> ApiResult<Json<crate::registry::InstallReport>> {
    let registry_url = req
        .registry_url
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| resolved_registry_url(&state));
    let store_dir = state.store_dir.clone();
    let report = tokio::task::spawn_blocking(move || {
        let registry = crate::registry::Registry::new(store_dir, registry_url);
        registry.install_pack(req.kind, &req.id)
    })
    .await
    .map_err(|e| ApiError::internal(format!("install task failed: {e}")))??;
    Ok(Json(report))
}

#[derive(serde::Deserialize)]
pub(super) struct ImportRequest {
    path: String,
    #[serde(default)]
    granularity: Option<String>,
    #[serde(default)]
    include_all: bool,
    #[serde(default)]
    volume: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    split_marker: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

pub(super) async fn import_local(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(req): Json<ImportRequest>,
) -> ApiResult<Json<Value>> {
    let raw_path = req.path.trim().to_owned();
    if raw_path.is_empty() {
        return Err(ApiError::bad_request("import path cannot be empty"));
    }
    let granularity = match req.granularity.as_deref().unwrap_or("auto") {
        "auto" | "" => crate::import::Granularity::Auto,
        "file" => crate::import::Granularity::File,
        "headings" => crate::import::Granularity::Headings,
        other => {
            return Err(ApiError::bad_request(format!(
                "unknown granularity {other:?} (expected auto, file, or headings)"
            )));
        }
    };
    let opts = crate::import::ImportOptions {
        granularity,
        include_all: req.include_all,
        volume: req.volume,
        language: req.language,
        title: req.title,
        split_marker: req.split_marker,
    };
    let value = tokio::task::spawn_blocking(move || -> ApiResult<Value> {
        let path = std::path::PathBuf::from(&raw_path);
        if req.dry_run {
            let ws = state.workspace_snapshot()?;
            let default_lang = ws
                .settings()
                .get("language.target")
                .and_then(Value::as_str)
                .unwrap_or("en-US")
                .to_owned();
            let imported = crate::import::read_local(&path, &opts, &default_lang)
                .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
            return Ok(json!({
                "dry_run": true,
                "title": imported.book.title,
                "chapters_total": imported.chapters.len(),
                "skipped": imported.skipped,
                "warnings": imported.warnings,
            }));
        }
        let _ws_guard = state
            .ws_lock
            .lock()
            .map_err(|_| ApiError::internal("workspace lock poisoned"))?;
        let mut ws = Workspace::open_dir(&state.workspace_dir)?;
        let summary = crate::import::import_into_workspace(&mut ws, &path, &opts)
            .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
        state.invalidate_workspace_cache();
        Ok(json!({
            "dry_run": false,
            "title": summary.title,
            "chapters_total": summary.chapters_total,
            "chapters_written": summary.chapters_written,
            "skipped": summary.skipped,
            "warnings": summary.warnings,
        }))
    })
    .await
    .map_err(|e| ApiError::internal(format!("import task failed: {e}")))??;
    Ok(Json(value))
}
