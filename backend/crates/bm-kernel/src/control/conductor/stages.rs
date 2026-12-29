//! Chapter pipeline stage status endpoint (in-flight jobs, ledger, log bus).

use super::*;
use crate::book::NodeId;
use crate::chain::Chain;
use crate::ledger::{LogKind, Status};
use crate::runner::schedule;
use crate::script::Script;
use crate::steps::{self, Kind, Scope, Stage, StepId};
use std::path::Path;

#[derive(Default)]
struct StepInfo {
    current: BTreeSet<crate::ids::Unit>,
    failed: BTreeMap<crate::ids::Unit, String>,
    stale: BTreeSet<crate::ids::Unit>,
    total: BTreeSet<crate::ids::Unit>,
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Model => "model",
        Kind::Driver => "driver",
        Kind::Op => "op",
        Kind::Script => "script",
    }
}

fn scope_name(scope: Scope) -> &'static str {
    match scope {
        Scope::Part => "part",
        Scope::Chapter => "chapter",
    }
}

fn script_entry(
    script: &Script,
    hook: &str,
    pkg_dirs: &BTreeMap<String, PathBuf>,
    ws_dir: &Path,
) -> Value {
    let base_dir = if script.package == "workspace" {
        Some(ws_dir)
    } else {
        pkg_dirs.get(&script.package).map(PathBuf::as_path)
    };
    let full_path = base_dir
        .map(|dir| dir.join(&script.file))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned());
    json!({
        "id": script.id,
        "package": script.package,
        "hook": hook,
        "file": script.file,
        "path": full_path,
        "summary": script.summary,
    })
}

fn functions_for_step(
    chain: &Chain,
    step: StepId,
    pkg_dirs: &BTreeMap<String, PathBuf>,
    ws_dir: &Path,
) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(program) = chain.program(step) {
        out.push(script_entry(program, "program", pkg_dirs, ws_dir));
    }
    for &hook in steps::hooks(step) {
        for script in chain.chain_at(step, hook) {
            out.push(script_entry(&script, hook.name(), pkg_dirs, ws_dir));
        }
    }
    out
}

fn skipped_reason(ws: &Workspace, chapter: crate::ids::ChapterId, step: StepId) -> Option<&'static str> {
    match step {
        StepId::DigestJudge => {
            let on = ws
                .settings()
                .get("features.judge")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !on {
                return Some("the judge is off");
            }
            None
        }
        StepId::DigestTranslate => {
            let target = ws
                .settings()
                .get("language.target")
                .and_then(Value::as_str)
                .unwrap_or("");
            if target.is_empty() {
                return Some("the source and the target language are the same");
            }
            let src_from_artifact = ws
                .get::<crate::contracts::SourceText>(
                    &crate::ids::Unit::Chapter { id: chapter },
                    Some(StepId::CrawlClean),
                )
                .ok()
                .flatten()
                .map(|s| s.language);
            let source = src_from_artifact
                .as_deref()
                .or_else(|| ws.settings().get("language.source").and_then(Value::as_str))
                .unwrap_or("");
            if !source.is_empty()
                && crate::engine::base_tag(target) == crate::engine::base_tag(source)
            {
                return Some("the source and the target language are the same");
            }
            None
        }
        _ => None,
    }
}

fn effective_next(step: StepId, skipped: &BTreeSet<StepId>) -> Option<StepId> {
    if skipped.contains(&step) {
        return None;
    }
    let mut cur = steps::next(step);
    while let Some(next_step) = cur {
        if !skipped.contains(&next_step) {
            return Some(next_step);
        }
        cur = steps::next(next_step);
    }
    None
}

fn build_edges(
    chain: Option<&Chain>,
    skipped: &BTreeSet<StepId>,
    pkg_dirs: &BTreeMap<String, PathBuf>,
    ws_dir: &Path,
) -> Vec<Value> {
    let mut edges = Vec::new();
    for step in StepId::ALL {
        if let Some(next_step) = effective_next(step, skipped) {
            edges.push(json!({
                "from": step.name(),
                "to": next_step.name(),
                "kind": "next",
                "scope": Value::Null,
                "times": Value::Null,
                "declared_by": [],
            }));
        }
        if skipped.contains(&step) {
            continue;
        }
        let jump_list: Vec<steps::Jump> = match chain {
            Some(c) => c.jumps(step).to_vec(),
            None => steps::jumps(step).to_vec(),
        };
        for jump in jump_list {
            if skipped.contains(&jump.to) {
                continue;
            }
            let mut declared_by = Vec::new();
            if let Some(c) = chain {
                for script in c.scripts() {
                    if script
                        .jumps
                        .iter()
                        .any(|j| j.from == jump.from && j.to == jump.to)
                    {
                        declared_by.push(script_entry(script, "jump", pkg_dirs, ws_dir));
                    }
                }
                if declared_by.is_empty() {
                    for script in c.chain_at(jump.from, steps::Hook::Gate) {
                        declared_by.push(script_entry(&script, "gate", pkg_dirs, ws_dir));
                    }
                }
            }
            edges.push(json!({
                "from": jump.from.name(),
                "to": jump.to.name(),
                "kind": "jump",
                "scope": scope_name(jump.scope),
                "times": jump.times,
                "declared_by": declared_by,
            }));
        }
    }
    edges
}

pub(super) async fn get_chapter_stages(
    _auth: Authed,
    State(state): State<ConductorState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let value = tokio::task::spawn_blocking(move || chapter_stages_blocking(&state, &id))
        .await
        .map_err(|e| ApiError::internal(format!("chapter stages task failed: {e}")))??;
    Ok(Json(value))
}

fn chapter_stages_blocking(state: &ConductorState, id: &str) -> ApiResult<Value> {
    let ws = state.workspace_snapshot()?;
    let chapter = ws
        .chapter(id)
        .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
    let book = ws.tree()?;
    let ordinals = super::workspace::chapter_index(&book);
    let (ordinal, _) = ordinals
        .get(&chapter)
        .cloned()
        .unwrap_or((0, None));
    let title = book
        .find(NodeId::Chapter { id: chapter })
        .map(|node| node.title.clone())
        .unwrap_or_default();

    let store = StorePaths::new(&state.store_dir);
    let resolved_chain = schedule::open_chain_meta(&ws, &store.library, &store.origins).ok();
    let mut pkg_dirs: BTreeMap<String, PathBuf> = BTreeMap::new();
    if let Some(chain) = &resolved_chain {
        for pkg in chain.packages() {
            pkg_dirs.insert(pkg.name.clone(), pkg.dir.clone());
        }
    }

    let mut infos: BTreeMap<StepId, StepInfo> = BTreeMap::new();
    for (at, event) in ws.ledger().events().iter().enumerate() {
        let (unit, step) = match &event.kind {
            LogKind::Artifact { record } if record.status == Status::Accepted => {
                let Some(step) = record.step else {
                    continue;
                };
                (record.unit, step)
            }
            LogKind::Failed { failure, unit, .. } => (*unit, failure.blame),
            _ => continue,
        };
        let unit_matches = unit.chapter() == Some(chapter)
            || (unit == crate::ids::Unit::Book
                && matches!(step, StepId::CrawlDiscover | StepId::RenderCast));
        if !unit_matches {
            continue;
        }
        let info = infos.entry(step).or_default();
        info.total.insert(unit);
        if ws.ledger().redone(at, &unit, step) {
            if matches!(event.kind, LogKind::Artifact { .. }) {
                info.stale.insert(unit);
            }
            continue;
        }
        match &event.kind {
            LogKind::Artifact { .. } => {
                info.failed.remove(&unit);
                info.stale.remove(&unit);
                info.current.insert(unit);
            }
            LogKind::Failed { failure, .. } => {
                info.current.remove(&unit);
                info.stale.remove(&unit);
                info.failed.insert(unit, failure.why.clone());
            }
            _ => {}
        }
    }

    let live_workers: BTreeSet<String> = state
        .workers
        .read()
        .map(|map| {
            map.values()
                .filter(|worker| worker.online)
                .flat_map(|worker| [worker.alias.clone(), worker.worker_id.clone()])
                .collect()
        })
        .unwrap_or_default();
    let in_flight: Vec<InFlightJob> = state
        .in_flight
        .read()
        .map(|list| {
            list.iter()
                .filter(|job| {
                    let unit_matches = job.unit.chapter() == Some(chapter)
                        || (job.unit == crate::ids::Unit::Book
                            && matches!(job.step, StepId::CrawlDiscover | StepId::RenderCast));
                    unit_matches && live_workers.contains(&job.worker)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let mut log_worker: BTreeMap<String, String> = BTreeMap::new();
    let mut log_detail: BTreeMap<String, String> = BTreeMap::new();
    let filter = bm_protocol::LogFilter {
        chapter_id: Some(chapter.to_string()),
        limit: Some(1000),
        ..Default::default()
    };
    for record in state.log_bus.query(&filter) {
        let Some(step) = record.step.as_deref() else {
            continue;
        };
        if let Some(worker) = record
            .worker_alias
            .as_deref()
            .filter(|worker| !worker.is_empty())
            .or(record.worker_id.as_deref())
        {
            log_worker.insert(step.to_owned(), worker.to_owned());
        }
        if !record.message.is_empty() {
            log_detail.insert(step.to_owned(), record.message.clone());
        }
    }

    let mut skipped_map: BTreeMap<StepId, &'static str> = BTreeMap::new();
    for step in StepId::ALL {
        if let Some(reason) = skipped_reason(&ws, chapter, step) {
            skipped_map.insert(step, reason);
        }
    }
    let skipped_steps: BTreeSet<StepId> = skipped_map.keys().copied().collect();

    let mut all_steps: Vec<Value> = Vec::with_capacity(StepId::ALL.len());
    let stages: Vec<Value> = [Stage::Crawl, Stage::Digest, Stage::Render, Stage::Merge]
        .into_iter()
        .map(|stage| {
            let mut active_workers: BTreeSet<String> = BTreeSet::new();
            let mut last_worker: Option<String> = None;
            let mut completed_total = 0usize;
            let mut total_total = 0usize;
            let mut failed_total = 0usize;
            let mut stale_total = 0usize;
            let mut substeps: Vec<Value> = Vec::new();
            for step in StepId::ALL.into_iter().filter(|step| step.stage() == stage) {
                let info = infos.get(&step);
                let active: Vec<&InFlightJob> =
                    in_flight.iter().filter(|job| job.step == step).collect();
                let mut step_active_workers: BTreeSet<String> = BTreeSet::new();
                for job in &active {
                    active_workers.insert(job.worker.clone());
                    step_active_workers.insert(job.worker.clone());
                    last_worker = Some(job.worker.clone());
                }
                let mut total_units = info.map(|info| info.total.clone()).unwrap_or_default();
                for job in &active {
                    total_units.insert(job.unit);
                }
                let completed = info.map_or(0, |info| info.current.len());
                let failed = info.map_or(0, |info| info.failed.len());
                let stale = info.map_or(0, |info| info.stale.len());
                let total = total_units.len();
                let skipped_why = skipped_map.get(&step).copied();
                let status = if failed > 0 {
                    "failed"
                } else if !active.is_empty() {
                    "active"
                } else if stale > 0 {
                    "stale"
                } else if completed > 0 && completed >= total {
                    "done"
                } else if completed > 0 || total > 0 {
                    "in_progress"
                } else if skipped_why.is_some() {
                    "skipped"
                } else {
                    "pending"
                };
                let worker = active
                    .last()
                    .map(|job| job.worker.clone())
                    .or_else(|| log_worker.get(step.name()).cloned());
                if worker.is_some() {
                    last_worker = worker.clone().or(last_worker);
                }
                let detail = if failed > 0 {
                    info.and_then(|info| info.failed.values().next().cloned())
                        .unwrap_or_default()
                } else if let Some(why) = skipped_why {
                    why.to_owned()
                } else {
                    log_detail.get(step.name()).cloned().unwrap_or_default()
                };
                let functions = resolved_chain
                    .as_ref()
                    .map(|c| functions_for_step(c, step, &pkg_dirs, &state.workspace_dir))
                    .unwrap_or_default();
                let hooks: Vec<&str> = steps::hooks(step).iter().map(|h| h.name()).collect();
                let step_active_list: Vec<String> = step_active_workers.into_iter().collect();
                let step_val = json!({
                    "step": step.name(),
                    "stage": stage.name(),
                    "kind": kind_name(steps::kind(step)),
                    "status": status,
                    "completed": completed,
                    "total": total,
                    "failed": failed,
                    "stale": stale,
                    "active_workers": step_active_list,
                    "worker": worker,
                    "detail": detail,
                    "next": effective_next(step, &skipped_steps).map(StepId::name),
                    "hooks": hooks,
                    "functions": functions,
                });
                completed_total += completed;
                total_total += total;
                failed_total += failed;
                stale_total += stale;
                all_steps.push(step_val.clone());
                substeps.push(step_val);
            }
            let status = if failed_total > 0 {
                "failed"
            } else if !active_workers.is_empty() {
                "active"
            } else if stale_total > 0 {
                "stale"
            } else if total_total > 0 && completed_total >= total_total {
                "done"
            } else if completed_total > 0 || total_total > 0 {
                "in_progress"
            } else {
                "pending"
            };
            let active_worker_list: Vec<String> = active_workers.into_iter().collect();
            json!({
                "stage": stage.name(),
                "status": status,
                "active_workers": active_worker_list,
                "last_worker": last_worker,
                "completed": completed_total,
                "total": total_total,
                "failed": failed_total,
                "stale": stale_total,
                "substeps": substeps,
            })
        })
        .collect();

    let edges = build_edges(
        resolved_chain.as_ref(),
        &skipped_steps,
        &pkg_dirs,
        &state.workspace_dir,
    );

    Ok(json!({
        "chapter_id": chapter.to_string(),
        "ordinal": ordinal,
        "title": title,
        "stages": stages,
        "steps": all_steps,
        "edges": edges,
    }))
}
