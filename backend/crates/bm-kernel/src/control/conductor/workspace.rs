//! Workspace metadata, settings, chapters, voices, scripts, and registry pack handlers.

use super::*;
use crate::runner::schedule;
use crate::settings::Settings;
use crate::steps::StepId;
use std::sync::atomic::Ordering;

pub(super) async fn get_workspace(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    let ws = Workspace::open_dir(&state.workspace_dir)?;
    let descriptor = bm_protocol::find_descriptor(&state.workspace_dir)
        .and_then(|p| bm_protocol::WorkspaceDescriptor::read(&p).ok());
    Ok(Json(json!({
        "name": ws.name(),
        "dir": ws.dir(),
        "conductor_id": state.conductor_id,
        "descriptor": descriptor,
        "settings": ws.settings().to_json(),
    })))
}

pub(super) async fn get_settings(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    let ws = Workspace::open_dir(&state.workspace_dir)?;
    Ok(Json(ws.settings().to_json()))
}

pub(super) async fn patch_settings(
    _auth: Authed,
    State(state): State<ConductorState>,
    Json(patch): Json<Value>,
) -> ApiResult<Json<Value>> {
    let obj = patch
        .as_object()
        .ok_or_else(|| ApiError::bad_request("patch must be a JSON object"))?;
    let mut ws = Workspace::open_dir(&state.workspace_dir)?;
    let mut settings: Settings = ws.settings().clone();
    for (k, v) in obj {
        settings
            .set(k, v.clone())
            .map_err(|e| ApiError::bad_request(format!("{e:#}")))?;
    }
    ws.set_settings(settings.clone())?;
    Ok(Json(settings.to_json()))
}

pub(super) async fn get_chapters(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> ApiResult<Json<Value>> {
    let ws = Workspace::open_dir(&state.workspace_dir)?;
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
    let mut ordinal_map: BTreeMap<crate::ids::ChapterId, (usize, Option<String>)> = BTreeMap::new();
    let mut next_ord = 1usize;
    fn index_tree(
        nodes: &[crate::book::Node],
        current_group: Option<&str>,
        next_ord: &mut usize,
        out: &mut BTreeMap<crate::ids::ChapterId, (usize, Option<String>)>,
    ) {
        for node in nodes {
            match node.id {
                crate::book::NodeId::Volume { n } => {
                    let label = if node.title.is_empty() {
                        format!("Volume {n}")
                    } else {
                        node.title.clone()
                    };
                    index_tree(&node.children, Some(&label), next_ord, out);
                }
                crate::book::NodeId::Section { n } => {
                    let label = if node.title.is_empty() {
                        format!("Section {n}")
                    } else {
                        node.title.clone()
                    };
                    index_tree(&node.children, Some(&label), next_ord, out);
                }
                crate::book::NodeId::Chapter { id } => {
                    out.insert(id, (*next_ord, current_group.map(str::to_owned)));
                    *next_ord += 1;
                }
            }
        }
    }
    index_tree(&book.tree, None, &mut next_ord, &mut ordinal_map);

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
    let mut chapter_in_flight: BTreeMap<crate::ids::ChapterId, (usize, String)> = BTreeMap::new();
    if let Ok(list) = state.in_flight.read() {
        for job in list.iter() {
            if !live_workers.contains(&job.worker) {
                continue;
            }
            if let Some(cid) = job.unit.chapter() {
                let entry = chapter_in_flight
                    .entry(cid)
                    .or_insert_with(|| (0, job.step.to_string()));
                entry.0 += 1;
                entry.1 = job.step.to_string();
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
            let audio_hash = mixed_audio.as_ref().map(|a| a.audio.hash.to_string());
            let duration = mixed_audio.as_ref().map(|a| a.duration);
            let take_ids = crate::lines::known_takes(&ws, id);
            let total_takes = take_ids.len();
            let spoken_takes = take_ids
                .iter()
                .filter(|take_id| {
                    let take_unit = crate::ids::Unit::Take { id: **take_id };
                    ledger
                        .latest("Take", &take_unit, Some(StepId::RenderSpeak))
                        .is_some()
                        && !failed_units.contains(&take_unit)
                })
                .count();
            let failed_takes = failed_takes.get(&id).map_or(0, BTreeSet::len);
            let spoken =
                mixed || (total_takes > 0 && spoken_takes == total_takes && failed_takes == 0);
            let failure = active_failures.get(&id);
            let active = chapter_in_flight.get(&id);
            let status = if failure.is_some() {
                "failed"
            } else if mixed {
                "done"
            } else if active.is_some() || spoken || digested || crawled {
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
                "failed_takes": failed_takes,
                "active_jobs": active.map_or(0, |(n, _)| *n),
                "active_step": active.map(|(_, s)| s.as_str()),
                "audio_hash": audio_hash,
                "duration": duration,
                "status": status,
                "failed_step": failure.map(|(s, _)| s.as_str()),
                "failed_reason": failure.map(|(_, r)| r.as_str()),
            })
        })
        .collect();
    Ok(Json(json!({ "chapters": chapters })))
}

pub(super) async fn retry_chapter(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    use crate::ledger::{at_or_after, covers, LogKind};
    use crate::ops::{Op, OpClass};

    // Validate the chapter and locate its unresolved failure before stopping any active run.
    let (ch_id, from, waits_for_inputs) = {
        let ws = Workspace::open_dir(&state.workspace_dir)?;
        let ch_id = ws
            .chapter(&id)
            .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
        let unit = crate::ids::Unit::Chapter { id: ch_id };
        let units = [unit];
        let (from, waits_for_inputs) = ws
            .ledger()
            .events()
            .iter()
            .enumerate()
            .rev()
            .find_map(|(at, ev)| match &ev.kind {
                LogKind::Failed {
                    failure,
                    unit: ev_unit,
                    ..
                } if covers(&units, ev_unit) && !ws.ledger().redone(at, ev_unit, failure.blame) => {
                    Some((failure.blame, failure.why.contains("waits for what it reads")))
                }
                _ => None,
            })
            .ok_or_else(|| ApiError::bad_request(format!("chapter {id} has no failure to retry")))?;
        (ch_id, from, waits_for_inputs)
    };

    let was_running = state.run_active.load(Ordering::SeqCst);
    if was_running {
        state.run_pause.store(false, Ordering::SeqCst);
        state.run_stop.store(true, Ordering::SeqCst);
        for _ in 0..60 {
            if !state.run_active.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        if state.run_active.load(Ordering::SeqCst) {
            return Err(ApiError::conflict(
                "Pipeline is still stopping — try Retry again in a moment",
            ));
        }
    }
    let mut ws = Workspace::open_dir(&state.workspace_dir)?;
    let unit = crate::ids::Unit::Chapter { id: ch_id };
    let units = vec![unit];
    let mut unresolved: BTreeSet<(crate::ids::Unit, StepId)> = BTreeSet::new();
    {
        let ledger = ws.ledger();
        for (at, event) in ledger.events().iter().enumerate() {
            match &event.kind {
                LogKind::Failed {
                    failure,
                    unit: ev_unit,
                    ..
                } if covers(&units, ev_unit)
                    && !ledger.redone(at, ev_unit, failure.blame) =>
                {
                    unresolved.insert((*ev_unit, failure.blame));
                }
                LogKind::Artifact { record }
                    if record.status == crate::ledger::Status::Accepted =>
                {
                    if let Some(ev_step) = record.step {
                        if !ledger.redone(at, &record.unit, ev_step) {
                            unresolved.retain(|(ev_unit, step)| {
                                !(*ev_unit == record.unit && *step == ev_step)
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut failing: BTreeMap<StepId, Vec<crate::ids::Unit>> = BTreeMap::new();
    for (ev_unit, step) in unresolved {
        failing.entry(step).or_default().push(ev_unit);
    }
    if failing.is_empty() {
        return Err(ApiError::bad_request(format!(
            "chapter {id} has no failure to retry"
        )));
    }
    let mut stale: Vec<String> = Vec::new();
    for (step, group_units) in &failing {
        for (at, event) in ws.ledger().events().iter().enumerate() {
            let (ev_unit, ev_step) = match &event.kind {
                LogKind::Artifact { record } => (record.unit, record.step),
                LogKind::Failed { failure, unit, .. } => (*unit, Some(failure.blame)),
                _ => continue,
            };
            let Some(ev_step) = ev_step else {
                continue;
            };
            if !covers(group_units, &ev_unit)
                || !at_or_after(ev_step, *step)
                || ws.ledger().redone(at, &ev_unit, ev_step)
            {
                continue;
            }
            let line = format!("{ev_unit} at {ev_step}");
            if !stale.contains(&line) {
                stale.push(line);
            }
        }
    }
    for (step, group_units) in failing {
        let op = Op::Redo {
            workspace: state.workspace_name.clone(),
            from: step,
            units: group_units,
        };
        ws.ledger_mut().append(LogKind::Op {
            class: OpClass::Redo,
            op,
            result: json!({ "stale": stale }),
        })?;
    }
    let _ = crate::bible::rebuild(&mut ws);

    emit_conductor_log(
        &state,
        LogLevel::Info,
        "chapter.retry",
        format!("Retrying chapter {id} from {from} (cleared {} record(s))", stale.len()),
    );
    if !state.run_active.load(Ordering::SeqCst) {
        let only_chapter = (!was_running).then(|| ch_id.to_string());
        let _ = run::resume_run_inner(state, waits_for_inputs, only_chapter);
    }
    Ok(Json(json!({
        "ok": true,
        "from": from.to_string(),
        "cleared": stale.len(),
        "state": "running",
        "started": true,
    })))
}

pub(super) async fn get_voices(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> Json<Value> {
    let store = StorePaths::new(&state.store_dir);
    let voices_root = store.origins.join("voices");
    let mut voices: Vec<String> = Vec::new();
    let configured_packs: Vec<String> = Workspace::open_dir(&state.workspace_dir)
        .ok()
        .and_then(|ws| {
            ws.settings()
                .get("casting.voice_packs")
                .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
        })
        .unwrap_or_default();

    let pack_dirs: Vec<String> = if !configured_packs.is_empty() {
        configured_packs
    } else if let Ok(rd) = std::fs::read_dir(&voices_root) {
        rd.filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect()
    } else {
        Vec::new()
    };

    for pack in pack_dirs {
        let pack_dir = voices_root.join(&pack);
        let Ok(rd) = std::fs::read_dir(&pack_dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                    if matches!(ext, "wav" | "mp3" | "ogg" | "flac" | "json") {
                        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                            if stem != "manifest" && stem != "pack" {
                                let name = format!("{pack}/{stem}");
                                if !voices.contains(&name) {
                                    voices.push(name);
                                }
                            }
                        }
                    }
                }
            } else if p.is_dir() {
                if let Some(sub) = p.file_name().and_then(|s| s.to_str()) {
                    if !sub.starts_with('.') {
                        let name = format!("{pack}/{sub}");
                        if !voices.contains(&name) {
                            voices.push(name);
                        }
                    }
                }
            }
        }
    }
    voices.sort();
    Json(json!({ "voices": voices }))
}

pub(super) async fn get_scripts(
    _auth: Authed,
    State(state): State<ConductorState>,
) -> Json<Value> {
    let store = StorePaths::new(&state.store_dir);
    let mut items: Vec<Value> = Vec::new();
    if let Ok((_ws, chain)) =
        schedule::open_dir(&state.workspace_dir, &store.library, &store.origins)
    {
        for pkg in chain.packages() {
            items.push(json!({
                "name": pkg.name,
                "version": pkg.version,
                "layer": "package",
            }));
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
