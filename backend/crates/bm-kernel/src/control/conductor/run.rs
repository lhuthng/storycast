//! Pipeline execution lifecycle (`resume`, `pause`, `stop`, `shutdown`) and job log formatting.

use super::*;
use crate::fleet::{self, FleetEvent, RunControls, Timing};
use crate::runner::schedule;
use crate::steps::StepId;
use serde::Deserialize;
use std::sync::atomic::Ordering;

pub(super) async fn pause_run(_auth: Authed, State(state): State<ConductorState>) -> Json<Value> {
    state.run_pause.store(true, Ordering::SeqCst);
    set_run_state_inner(&state, "paused");
    Json(json!({ "state": "paused" }))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ResumeRequest {
    #[serde(default)]
    pub(super) stale: bool,
}

pub(super) async fn resume_run(
    _auth: Authed,
    State(state): State<ConductorState>,
    body: Option<Json<ResumeRequest>>,
) -> ApiResult<Json<Value>> {
    let run_stale = body.is_some_and(|Json(r)| r.stale);
    let check_state = state.clone();
    let report = tokio::task::spawn_blocking(move || run_preflight(&check_state))
        .await
        .map_err(|e| ApiError::internal(format!("preflight task failed: {e}")))??;
    let blocked: Vec<String> = report
        .issues
        .iter()
        .filter(|issue| {
            issue.severity == bm_protocol::PreflightSeverity::Blocker
                && matches!(issue.code.as_str(), "missing_pack" | "unknown_pack")
        })
        .map(|issue| issue.message.clone())
        .collect();
    if !blocked.is_empty() {
        return Err(ApiError::conflict(format!(
            "Cannot start run: missing or unknown packs — {}",
            blocked.join("; ")
        )));
    }
    Ok(resume_run_inner(state, run_stale, None))
}

pub(super) fn resume_run_inner(
    state: ConductorState,
    run_stale: bool,
    only_chapter: Option<String>,
) -> Json<Value> {
    let (retry_tx, retry_rx) = std::sync::mpsc::channel();
    {
        let _ws_guard = state.ws_lock.lock();
        if state
            .run_active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            let was_paused = state.run_pause.swap(false, Ordering::SeqCst);
            let current = state
                .run_state
                .read()
                .map(|s| s.clone())
                .unwrap_or_else(|_| "running".to_owned());
            if was_paused || current == "paused" {
                set_run_state_inner(&state, "running");
                return Json(json!({ "state": "running" }));
            }
            return Json(json!({ "state": current }));
        }
        state.run_pause.store(false, Ordering::SeqCst);
        state.run_stop.store(false, Ordering::SeqCst);
        if let Ok(mut slot) = state.run_retry.lock() {
            *slot = Some(retry_tx);
        }
        set_run_state_inner(&state, "running");
    }
    let bg = state.clone();
    let spawned = std::thread::Builder::new()
        .name("conductor-run".to_owned())
        .spawn(move || {
            struct RunGuard(ConductorState);
            impl Drop for RunGuard {
                fn drop(&mut self) {
                    clear_all_in_flight(&self.0);
                    self.0.fleet.detach_run();
                    cast::invalidate_character_index(&self.0);
                    let _ws_guard = self.0.ws_lock.lock();
                    self.0.run_pause.store(false, Ordering::SeqCst);
                    self.0.run_stop.store(false, Ordering::SeqCst);
                    if let Ok(mut slot) = self.0.run_retry.lock() {
                        *slot = None;
                    }
                    set_run_state_inner(&self.0, "idle");
                    self.0.run_active.store(false, Ordering::SeqCst);
                }
            }
            let _guard = RunGuard(bg.clone());
            // Drop any cached audition TTS sidecar so a run never holds two sidecars in RAM.
            audition::clear_cache(&bg.audition);

            let store = StorePaths::new(&bg.store_dir);
            let open_res = schedule::open_dir(&bg.workspace_dir, &store.library, &store.origins);
            let (mut ws, chain) = match open_res {
                Ok(pair) => pair,
                Err(e) => {
                    emit_conductor_log(
                        &bg,
                        LogLevel::Error,
                        "run.fail",
                        format!("Failed to open workspace/chain: {e:#}"),
                    );
                    return;
                }
            };
            emit_conductor_log(
                &bg,
                LogLevel::Info,
                "run.plan",
                "Planning pipeline…".to_owned(),
            );
            let first_last = only_chapter.as_deref();
            let mut plan = match schedule::plan_retry(&ws, &chain, first_last, StepId::MergeMix) {
                Ok(p) => p,
                Err(e) => {
                    emit_conductor_log(
                        &bg,
                        LogLevel::Error,
                        "run.fail",
                        format!("Failed to build plan: {e:#}"),
                    );
                    return;
                }
            };
            let has_runnable = |p: &schedule::Plan| -> bool {
                p.jobs.iter().any(|j| match j.state {
                    schedule::State::Missing => true,
                    schedule::State::Stale => {
                        run_stale
                            || matches!(
                                j.step.stage(),
                                crate::steps::Stage::Render | crate::steps::Stage::Merge
                            )
                    }
                    _ => false,
                })
            };
            // When nothing is runnable only because previous runs left Failed records,
            // clear those Failed records once so hitting Play actually resumes work.
            if !has_runnable(&plan) {
                let mut failed_by_step: BTreeMap<StepId, Vec<crate::ids::Unit>> = BTreeMap::new();
                for job in &plan.jobs {
                    if job.state == schedule::State::Failed {
                        failed_by_step.entry(job.step).or_default().push(job.unit);
                    }
                }
                if !failed_by_step.is_empty() {
                    let failed_total: usize = failed_by_step.values().map(Vec::len).sum();
                    let mut cleared = 0usize;
                    let ws_name = ws.name().to_owned();
                    for (step, units) in failed_by_step {
                        let stale_list: Vec<String> = ws
                            .ledger()
                            .events()
                            .iter()
                            .filter_map(|ev| match &ev.kind {
                                crate::ledger::LogKind::Failed { failure, unit, .. }
                                    if crate::ledger::covers(&units, unit)
                                        && crate::ledger::at_or_after(failure.blame, step) =>
                                {
                                    Some(format!("{unit} at {}", failure.blame))
                                }
                                _ => None,
                            })
                            .collect();
                        cleared += stale_list.len();
                        let _ = ws.ledger_mut().append(crate::ledger::LogKind::Op {
                            class: crate::ops::OpClass::Redo,
                            op: crate::ops::Op::Redo {
                                workspace: ws_name.clone(),
                                from: step,
                                units,
                            },
                            result: json!({ "stale": stale_list }),
                        });
                    }
                    let _ = crate::bible::rebuild(&mut ws);
                    emit_conductor_log(
                        &bg,
                        LogLevel::Info,
                        "run.retry",
                        format!(
                            "Cleared {failed_total} failed job(s) ({cleared} record(s)); re-planning…"
                        ),
                    );
                    if let Ok(next_plan) =
                        schedule::plan_retry(&ws, &chain, first_last, StepId::MergeMix)
                    {
                        plan = next_plan;
                    }
                }
            }
            emit_conductor_log(
                &bg,
                LogLevel::Info,
                "run.plan.ok",
                format!(
                    "Planned {} jobs across {} chapters",
                    plan.jobs.len(),
                    plan.chapters.len()
                ),
            );
            let ordinals: BTreeMap<crate::ids::ChapterId, usize> = ws
                .tree()
                .map(|book| {
                    book.chapters()
                        .into_iter()
                        .enumerate()
                        .map(|(i, id)| (id, i + 1))
                        .collect()
                })
                .unwrap_or_default();
            let (initial_workers, bridge_rx) = bg.fleet.attach_run();
            let obs_state = bg.clone();
            let fail_emitted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let fail_emitted_cb = Arc::clone(&fail_emitted);
            let ordinals_cb = ordinals.clone();
            let controls = RunControls {
                pause: Arc::clone(&bg.run_pause),
                stop: Arc::clone(&bg.run_stop),
                retry: Some(retry_rx),
                health: Some(Arc::clone(&bg.model_health)),
                on_event: Some(Box::new(move |ev: FleetEvent| match ev {
                    FleetEvent::Started { worker, unit, step } => {
                        record_job_started(&obs_state, &worker, unit, step, &ordinals_cb);
                        let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                            id: cid.to_string(),
                            ordinal: ordinals_cb.get(&cid).map(|n| *n as u32),
                            title: None,
                        });
                        // Broadcast live job start for Fleet/Pipeline animations without writing to disk.
                        let _ = obs_state.events.send(ControlEvent::Log(LogRecord {
                            seq: 0,
                            ts: String::new(),
                            level: LogLevel::Info,
                            source: LogSource::Conductor,
                            worker_id: None,
                            worker_alias: Some(worker),
                            conductor_id: Some(obs_state.conductor_id.clone()),
                            chapter: chapter_ref,
                            step: Some(step.to_string()),
                            unit: None,
                            kind: "job.run".to_owned(),
                            message: String::new(),
                            meta: Value::Null,
                        }));
                    }
                    FleetEvent::Ok {
                        worker,
                        unit,
                        step,
                        took_secs,
                    } => {
                        record_job_finished(&obs_state, &worker, unit, step);
                        if matches!(
                            step,
                            StepId::DigestAssemble | StepId::RenderCast | StepId::MergeMix
                        ) {
                            cast::invalidate_character_index(&obs_state);
                        }
                        let label = format_unit_label(&unit, &ordinals_cb);
                        let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                            id: cid.to_string(),
                            ordinal: ordinals_cb.get(&cid).map(|n| *n as u32),
                            title: None,
                        });
                        emit_job_log(
                            &obs_state,
                            LogLevel::Info,
                            "job.ok",
                            Some(worker.clone()),
                            chapter_ref,
                            Some(step.to_string()),
                            format!("@{worker} · {step} · {label} ({took_secs:.1}s)"),
                        );
                    }
                    FleetEvent::Jump {
                        worker,
                        unit,
                        step,
                        to,
                        took_secs,
                    } => {
                        record_job_finished(&obs_state, &worker, unit, step);
                        let label = format_unit_label(&unit, &ordinals_cb);
                        let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                            id: cid.to_string(),
                            ordinal: ordinals_cb.get(&cid).map(|n| *n as u32),
                            title: None,
                        });
                        emit_job_log(
                            &obs_state,
                            LogLevel::Info,
                            "job.jump",
                            Some(worker.clone()),
                            chapter_ref,
                            Some(step.to_string()),
                            format!("@{worker} · {step} → {to} · {label} ({took_secs:.1}s)"),
                        );
                    }
                    FleetEvent::Fail {
                        worker,
                        unit,
                        step,
                        code,
                        why,
                        fatal,
                    } => {
                        record_job_finished(&obs_state, &worker, unit, step);
                        fail_emitted_cb.fetch_add(1, Ordering::SeqCst);
                        let kind = if fatal { "job.stop" } else { "job.fail" };
                        let label = format_unit_label(&unit, &ordinals_cb);
                        let short_why = shorten_failure_reason(&code, &why);
                        let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                            id: cid.to_string(),
                            ordinal: ordinals_cb.get(&cid).map(|n| *n as u32),
                            title: None,
                        });
                        emit_job_log(
                            &obs_state,
                            LogLevel::Error,
                            kind,
                            Some(worker.clone()),
                            chapter_ref,
                            Some(step.to_string()),
                            format!("@{worker} · {step} · {label}: {short_why}"),
                        );
                    }
                    FleetEvent::Released { worker, unit, step } => {
                        record_job_finished(&obs_state, &worker, unit, step);
                    }
                    FleetEvent::Quarantined {
                        worker,
                        step,
                        code,
                        why,
                    } => {
                        let short_why = shorten_failure_reason(&code, &why);
                        emit_job_log(
                            &obs_state,
                            LogLevel::Warn,
                            "worker.quarantined",
                            Some(worker.clone()),
                            None,
                            Some(step.to_string()),
                            format!(
                                "@{worker} · {step} quarantined after repeated failure: {short_why}"
                            ),
                        );
                    }
                    FleetEvent::Health => {
                        let _ = obs_state.events.send(ControlEvent::ProviderHealth);
                    }
                })),
            };
            match fleet::go_with_bridge(
                &mut ws,
                &chain,
                &plan,
                &Timing::default(),
                run_stale,
                initial_workers,
                bridge_rx,
                controls,
            ) {
                Ok(report) => {
                    if !report.failed.is_empty() && fail_emitted.load(Ordering::SeqCst) == 0 {
                        for (unit, failure) in &report.failed {
                            let label = format_unit_label(unit, &ordinals);
                            let short_why = shorten_failure_reason(&failure.code, &failure.why);
                            let chapter_ref = unit.chapter().map(|cid| bm_protocol::ChapterRef {
                                id: cid.to_string(),
                                ordinal: ordinals.get(&cid).map(|n| *n as u32),
                                title: None,
                            });
                            emit_job_log(
                                &bg,
                                LogLevel::Error,
                                "job.fail",
                                None,
                                chapter_ref,
                                Some(failure.blame.to_string()),
                                format!("{} · {label}: {short_why}", failure.blame),
                            );
                        }
                    }
                    if let Some(reason) = &report.blocked {
                        emit_conductor_log(&bg, LogLevel::Warn, "run.blocked", reason.clone());
                    } else if report.ran == 0
                        && report.failed.is_empty()
                        && report.stopped_by.is_none()
                    {
                        let mut failed_n = 0usize;
                        let mut stale_n = 0usize;
                        let mut waiting_n = 0usize;
                        for job in &plan.jobs {
                            match job.state {
                                schedule::State::Failed => failed_n += 1,
                                schedule::State::Stale => stale_n += 1,
                                schedule::State::Waiting => waiting_n += 1,
                                _ => {}
                            }
                        }
                        if failed_n > 0 || stale_n > 0 || waiting_n > 0 {
                            emit_conductor_log(
                                &bg,
                                LogLevel::Warn,
                                "run.blocked",
                                format!(
                                    "No runnable jobs: {failed_n} failed, {stale_n} stale, {waiting_n} waiting"
                                ),
                            );
                        }
                    }
                    let msg = format!(
                        "Run finished: {} ran, {} failed{}",
                        report.ran,
                        report.failed.len(),
                        report
                            .stopped_by
                            .as_deref()
                            .map(|s| format!(" (stopped by {s})"))
                            .unwrap_or_default()
                    );
                    emit_conductor_log(&bg, LogLevel::Info, "run.done", msg);
                }
                Err(e) => {
                    emit_conductor_log(
                        &bg,
                        LogLevel::Error,
                        "run.fail",
                        format!("Run failed: {e:#}"),
                    );
                }
            }
        });

    if let Err(e) = spawned {
        let _ws_guard = state.ws_lock.lock();
        state.run_pause.store(false, Ordering::SeqCst);
        state.run_stop.store(false, Ordering::SeqCst);
        if let Ok(mut slot) = state.run_retry.lock() {
            *slot = None;
        }
        set_run_state_inner(&state, "idle");
        state.run_active.store(false, Ordering::SeqCst);
        emit_conductor_log(
            &state,
            LogLevel::Error,
            "run.fail",
            format!("Failed to spawn conductor-run thread: {e}"),
        );
        return Json(json!({ "state": "idle" }));
    }

    Json(json!({ "state": "running" }))
}

pub(super) async fn stop_run(_auth: Authed, State(state): State<ConductorState>) -> Json<Value> {
    state.run_pause.store(false, Ordering::SeqCst);
    state.run_stop.store(true, Ordering::SeqCst);
    let next = if state.run_active.load(Ordering::SeqCst) {
        "stopping"
    } else {
        "idle"
    };
    set_run_state_inner(&state, next);
    Json(json!({ "state": next }))
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ShutdownRequest {
    #[serde(default)]
    shutdown_workers: bool,
}

pub(super) async fn shutdown_conductor(
    _auth: Authed,
    State(state): State<ConductorState>,
    body: Option<Json<ShutdownRequest>>,
) -> Json<Value> {
    let shutdown_workers = body.is_some_and(|Json(r)| r.shutdown_workers);
    // Stop any running pipeline cleanly first so in-flight jobs cancel and ledger flushes.
    state.run_pause.store(false, Ordering::SeqCst);
    state.run_stop.store(true, Ordering::SeqCst);
    set_run_state_inner(&state, "stopping");
    let bg = state.clone();
    tokio::spawn(async move {
        for _ in 0..30 {
            if !bg.run_active.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        bg.fleet.shutdown_with_workers(shutdown_workers);
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        bg.shutdown_notify.notify_waiters();
    });
    Json(json!({ "ok": true, "shutdown_workers": shutdown_workers }))
}

fn set_run_state_inner(state: &ConductorState, next: &str) {
    if let Ok(mut cur) = state.run_state.write() {
        *cur = next.to_owned();
    }
    let _ = state.events.send(ControlEvent::RunState {
        state: next.to_owned(),
    });
    emit_conductor_log(
        state,
        LogLevel::Info,
        "run.state",
        format!("conductor state -> {next}"),
    );
}

fn format_unit_label(
    unit: &crate::ids::Unit,
    ordinals: &BTreeMap<crate::ids::ChapterId, usize>,
) -> String {
    match unit {
        crate::ids::Unit::Book => "book".to_owned(),
        crate::ids::Unit::Chapter { id } => ordinals
            .get(id)
            .map_or_else(|| "chapter".to_owned(), |n| format!("#{n}")),
        crate::ids::Unit::Part { id } => ordinals
            .get(&id.chapter)
            .map_or_else(|| format!("p{}", id.index), |n| format!("#{n} · p{}", id.index)),
        crate::ids::Unit::Take { id } => {
            let ch = ordinals
                .get(&id.chapter())
                .map_or_else(|| "ch".to_owned(), |n| format!("#{n}"));
            match id {
                crate::ids::TakeId::Title { .. } => format!("{ch} · title"),
                crate::ids::TakeId::Line { line, .. } => format!("{ch} · line {}", line.n),
                crate::ids::TakeId::Sound { cue, .. } => format!("{ch} · cue {cue}"),
            }
        }
    }
}

fn record_job_started(
    state: &ConductorState,
    worker: &str,
    unit: crate::ids::Unit,
    step: StepId,
    ordinals: &BTreeMap<crate::ids::ChapterId, usize>,
) {
    let label = format_unit_label(&unit, ordinals);
    let chapter_ordinal = unit.chapter().and_then(|id| ordinals.get(&id).copied());
    let mut updates: Vec<(String, usize, Option<String>, Vec<bm_protocol::ActiveTaskInfo>)> =
        Vec::new();
    {
        let Ok(mut list) = state.in_flight.write() else {
            return;
        };
        // A (unit, step) can only be actively running on one worker; evict any stale/retried copy.
        let mut evicted_workers: BTreeSet<String> = BTreeSet::new();
        list.retain(|j| {
            if j.unit == unit && j.step == step {
                if j.worker != worker {
                    evicted_workers.insert(j.worker.clone());
                }
                false
            } else {
                true
            }
        });
        list.push(InFlightJob {
            worker: worker.to_owned(),
            unit,
            step,
            label,
            chapter_ordinal,
        });
        for prev in evicted_workers {
            let (c, s, t) = worker_in_flight_summary(&list, &prev);
            updates.push((prev, c, s, t));
        }
        let (c, s, t) = worker_in_flight_summary(&list, worker);
        updates.push((worker.to_owned(), c, s, t));
    }
    for (w, count, active_step, active_tasks) in updates {
        sync_worker_activity(state, &w, count, active_step, active_tasks);
    }
}

fn record_job_finished(
    state: &ConductorState,
    worker: &str,
    unit: crate::ids::Unit,
    step: StepId,
) {
    let mut updates: Vec<(String, usize, Option<String>, Vec<bm_protocol::ActiveTaskInfo>)> =
        Vec::new();
    {
        let Ok(mut list) = state.in_flight.write() else {
            return;
        };
        let mut affected: BTreeSet<String> = BTreeSet::new();
        affected.insert(worker.to_owned());
        list.retain(|j| {
            if j.unit == unit && j.step == step {
                affected.insert(j.worker.clone());
                false
            } else {
                true
            }
        });
        for w in affected {
            let (c, s, t) = worker_in_flight_summary(&list, &w);
            updates.push((w, c, s, t));
        }
    }
    for (w, count, active_step, active_tasks) in updates {
        sync_worker_activity(state, &w, count, active_step, active_tasks);
    }
}

fn clear_all_in_flight(state: &ConductorState) {
    if let Ok(mut list) = state.in_flight.write() {
        list.clear();
    }
    let updated: Vec<WorkerSummary> = {
        let Ok(mut map) = state.workers.write() else {
            return;
        };
        let mut changed = Vec::new();
        for w in map.values_mut() {
            if w.active_jobs > 0 || w.active_step.is_some() || !w.active_tasks.is_empty() {
                w.active_jobs = 0;
                w.active_step = None;
                w.active_tasks.clear();
                changed.push(w.clone());
            }
        }
        changed
    };
    for w in updated {
        let _ = state.events.send(ControlEvent::WorkerUpdated(w));
    }
}

fn worker_in_flight_summary(
    list: &[InFlightJob],
    worker: &str,
) -> (usize, Option<String>, Vec<bm_protocol::ActiveTaskInfo>) {
    let matching: Vec<&InFlightJob> = list.iter().filter(|job| job.worker == worker).collect();
    let count = matching.len();
    let last_step = matching.last().map(|job| job.step.to_string());
    let tasks = matching
        .iter()
        .map(|job| bm_protocol::ActiveTaskInfo {
            step: job.step.to_string(),
            label: job.label.clone(),
            chapter_ordinal: job.chapter_ordinal,
        })
        .collect();
    (count, last_step, tasks)
}

pub(super) fn worker_active_tasks(
    state: &ConductorState,
    alias: &str,
    worker_id: &str,
) -> (usize, Option<String>, Vec<bm_protocol::ActiveTaskInfo>) {
    let Ok(list) = state.in_flight.read() else {
        return (0, None, Vec::new());
    };
    let matching: Vec<&InFlightJob> = list
        .iter()
        .filter(|job| job.worker == alias || job.worker == worker_id)
        .collect();
    let count = matching.len();
    let last_step = matching.last().map(|job| job.step.to_string());
    let tasks = matching
        .iter()
        .map(|job| bm_protocol::ActiveTaskInfo {
            step: job.step.to_string(),
            label: job.label.clone(),
            chapter_ordinal: job.chapter_ordinal,
        })
        .collect();
    (count, last_step, tasks)
}

fn sync_worker_activity(
    state: &ConductorState,
    worker: &str,
    active_jobs: usize,
    active_step: Option<String>,
    active_tasks: Vec<bm_protocol::ActiveTaskInfo>,
) {
    let updated = {
        let Ok(mut map) = state.workers.write() else {
            return;
        };
        let Some(w) = map
            .values_mut()
            .find(|w| w.alias == worker || w.worker_id == worker)
        else {
            return;
        };
        w.active_jobs = active_jobs;
        w.active_step = active_step;
        w.active_tasks = active_tasks;
        w.clone()
    };
    let _ = state.events.send(ControlEvent::WorkerUpdated(updated));
}

fn shorten_failure_reason(code: &str, why: &str) -> String {
    if code == "rate_limited" {
        if let Some(pos) = why.find("Retry in ") {
            let tail = &why[pos..];
            let end = tail.find('.').unwrap_or(tail.len());
            return format!("Rate limited ({})", &tail[..end]);
        }
        return "Rate limited (HTTP 429)".to_owned();
    }
    if why.contains("bm-tts") && why.contains("not found") {
        return "Missing bm-tts binary".to_owned();
    }
    let first_line = why.lines().next().unwrap_or(why).trim();
    if first_line.chars().count() > 80 {
        let mut s: String = first_line.chars().take(80).collect();
        s.push('…');
        s
    } else if first_line.is_empty() {
        code.to_owned()
    } else {
        first_line.to_owned()
    }
}

#[cfg(test)]
mod tests;
