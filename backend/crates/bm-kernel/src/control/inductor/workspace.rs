//! Workspace metadata, settings, chapters, voices, scripts, and registry pack handlers.

use super::*;
use crate::runner::schedule;
use crate::settings::Settings;
use crate::steps::StepId;
use std::sync::atomic::Ordering;

pub(super) async fn get_workspace(
    _auth: Authed,
    State(state): State<InductorState>,
) -> ApiResult<Json<Value>> {
    let ws = Workspace::open_dir(&state.workspace_dir)?;
    let descriptor = bm_protocol::find_descriptor(&state.workspace_dir)
        .and_then(|p| bm_protocol::WorkspaceDescriptor::read(&p).ok());
    Ok(Json(json!({
        "name": ws.name(),
        "dir": ws.dir(),
        "inductor_id": state.inductor_id,
        "descriptor": descriptor,
        "settings": ws.settings().to_json(),
    })))
}

pub(super) async fn get_settings(
    _auth: Authed,
    State(state): State<InductorState>,
) -> ApiResult<Json<Value>> {
    let ws = Workspace::open_dir(&state.workspace_dir)?;
    Ok(Json(ws.settings().to_json()))
}

pub(super) async fn patch_settings(
    _auth: Authed,
    State(state): State<InductorState>,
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
    State(state): State<InductorState>,
) -> ApiResult<Json<Value>> {
    let ws = Workspace::open_dir(&state.workspace_dir)?;
    let book = ws.tree()?;
    let ledger = ws.ledger();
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
            let spoken = mixed || ledger.current("TakeSpec", &unit).is_some();
            let status = if mixed {
                "done"
            } else if spoken || digested || crawled {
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
                "audio_hash": audio_hash,
                "duration": duration,
                "status": status,
            })
        })
        .collect();
    Ok(Json(json!({ "chapters": chapters })))
}

pub(super) async fn retry_chapter(
    auth: Authed,
    State(state): State<InductorState>,
    AxumPath(id): AxumPath<String>,
) -> Json<Value> {
    emit_inductor_log(
        &state,
        LogLevel::Info,
        "chapter.retry",
        format!("Retrying chapter {id}"),
    );
    if !state.run_active.load(Ordering::SeqCst) {
        return run::resume_run(auth, State(state)).await;
    }
    Json(json!({ "ok": true, "state": "running" }))
}

pub(super) async fn get_voices(
    _auth: Authed,
    State(state): State<InductorState>,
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
    State(state): State<InductorState>,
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
    State(state): State<InductorState>,
) -> ApiResult<Json<Vec<bm_protocol::CatalogEntry>>> {
    Ok(Json(crate::registry::scan_store(&state.store_dir)?))
}
