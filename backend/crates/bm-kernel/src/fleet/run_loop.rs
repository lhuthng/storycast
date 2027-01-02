//! Run scheduling loop, job readiness, landing/retry, and chapter relayout.

use super::*;
use crate::fleet::lease::step_disabled;

mod relayout;
mod retry;

#[allow(clippy::too_many_arguments)]
pub(super) fn run_loop(
    ws: &mut Workspace,
    chain: &Chain,
    mut plan: Plan,
    fleet: &mut Fleet,
    report: Report,
    listen_wait: Option<Duration>,
    timing: &Timing,
    mut stale: bool,
    mut bridge: Option<(mpsc::Receiver<BridgeWorkerEvent>, BridgeState)>,
    controls: Option<RunControls>,
    keep_workers: bool,
) -> Result<Report> {
    let wait = listen_wait.unwrap_or(Duration::ZERO);
    let mut owners: Vec<usize> = plan
        .jobs
        .iter()
        .map(|job| {
            let chapter = job.unit.chapter().context("every job is a chapter's")?;
            plan.chapters
                .iter()
                .position(|id| *id == chapter)
                .context("every job is a chapter's")
        })
        .collect::<Result<_>>()?;
    let mut run = Run {
        report,
        chapters: (0..plan.chapters.len())
            .map(|owner| Chapter {
                next: owners.iter().position(|at| *at == owner),
                open: true,
            })
            .collect(),
        track: vec![Track::default(); plan.jobs.len()],
        stop: false,
        patient: listen_wait.is_some(),
        idle_since: None,
        cast_dirty: false,
        refresh: false,
        timing: timing.clone(),
    };
    let tick = timing.expiry.min(Duration::from_secs(1)) / 4;
    let tick = tick.max(Duration::from_millis(100));
    let mut cancelled_sent = false;
    loop {
        if let Some(ctrl) = controls.as_ref() {
            if ctrl.stop.load(Ordering::SeqCst) {
                run.stop = true;
            }
        }
        loop {
            let Ok(incoming) = fleet.rx.try_recv() else {
                break;
            };
            fleet.hear(ws, chain, &mut run, &mut plan, &mut owners, incoming)?;
        }
        if let Some((ref rx, ref mut bstate)) = bridge {
            loop {
                let Ok(ev) = rx.try_recv() else {
                    break;
                };
                if let Some(incoming) = bstate.register(fleet, ev) {
                    fleet.hear(ws, chain, &mut run, &mut plan, &mut owners, incoming)?;
                }
            }
        }
        for failure in fleet.expired(&run) {
            fleet.lost(ws, chain, &mut run, &mut plan, &mut owners, failure.0, failure.1)?;
        }
        if run.stop || run.report.stopped.is_some() {
            for chapter in &mut run.chapters {
                chapter.open = false;
            }
            run.idle_since = None;
            if run.stop && !cancelled_sent && controls.is_some() {
                cancelled_sent = true;
                let jobs: Vec<u64> = fleet.leases.iter().map(|l| l.job).collect();
                for job in jobs {
                    fleet.cancel_lease(&mut run, job, "stopped by user");
                }
            }
            if let Some(ctrl) = controls.as_ref() {
                fleet.reject_retries(ctrl, "the run is stopping");
            }
        } else if let Some(ctrl) = controls.as_ref() {
            if fleet.apply_retries(ws, chain, &mut run, &mut plan, &mut owners, ctrl)? {
                stale = true;
            }
        }
        let paused = controls
            .as_ref()
            .is_some_and(|c| c.pause.load(Ordering::SeqCst));
        if !run.stop && !paused && run.report.stopped.is_none() {
            if run.refresh && fleet.leases.is_empty() {
                fleet.refresh_chapters(ws, chain, &mut run, &mut plan, &mut owners)?;
                run.refresh = false;
            }
            let wants_cast = matches!(
                plan.until.stage(),
                crate::steps::Stage::Render | crate::steps::Stage::Merge
            );
            if wants_cast && run.cast_dirty {
                plan.cast = schedule::cast_job(ws, chain);
                run.cast_dirty = false;
            }
            let cast_due =
                wants_cast && plan.cast.as_ref().is_some_and(|job| due(job, stale));
            if cast_due && fleet.leases.is_empty() {
                plan.cast = None;
                eprintln!("[run @local]  render.cast on book");
                fleet.emit(FleetEvent::Started {
                    worker: "local".to_owned(),
                    unit: Unit::Book,
                    step: StepId::RenderCast,
                });
                let started = Instant::now();
                let (outcome, logs, _) =
                    schedule::run_here(ws, chain, &Unit::Book, StepId::RenderCast)?;
                let took = started.elapsed().as_secs_f32();
                run.report.logs.extend(logs);
                match outcome {
                    Outcome::Next => {
                        eprintln!("[ok @local]   render.cast on book ({took:.1}s)");
                        fleet.emit(FleetEvent::Ok {
                            worker: "local".to_owned(),
                            unit: Unit::Book,
                            step: StepId::RenderCast,
                            took_secs: took,
                        });
                        run.report.ran += 1;
                        for owner in 0..run.chapters.len() {
                            fleet.relayout(ws, chain, &mut run, &mut plan, &mut owners, owner)?;
                        }
                        continue;
                    }
                    Outcome::Fail(failure) if failure.stops_the_run() => {
                        eprintln!(
                            "[stop @local] render.cast on book: {} ({took:.1}s)",
                            failure.code
                        );
                        fleet.emit(FleetEvent::Fail {
                            worker: "local".to_owned(),
                            unit: Unit::Book,
                            step: StepId::RenderCast,
                            code: failure.code.clone(),
                            why: failure.why.clone(),
                            fatal: true,
                        });
                        run.report.stopped = Some((Unit::Book, failure));
                        continue;
                    }
                    Outcome::Fail(failure) => {
                        eprintln!(
                            "[fail @local] render.cast on book: {} ({took:.1}s)",
                            failure.code
                        );
                        fleet.emit(FleetEvent::Fail {
                            worker: "local".to_owned(),
                            unit: Unit::Book,
                            step: StepId::RenderCast,
                            code: failure.code.clone(),
                            why: failure.why.clone(),
                            fatal: false,
                        });
                        run.report.failed.push((Unit::Book, failure));
                        continue;
                    }
                    Outcome::Jump { .. } => continue,
                }
            }
            let now = Instant::now();
            // While a book-level recast is due, only hold Cast-dependent stages
            // so unrelated crawl/digest work on other chapters keeps moving.
            let mut candidates = ready_jobs(&mut run, &plan, &owners, now, stale);
            if cast_due {
                candidates.retain(|&at| {
                    !matches!(
                        plan.jobs[at].step,
                        StepId::RenderLines
                            | StepId::RenderSpeak
                            | StepId::RenderSound
                            | StepId::MergeMix
                    )
                });
            }
            if !candidates.is_empty() {
                let waiting = {
                    let idle = run.idle_since.get_or_insert(now);
                    run.patient && now.duration_since(*idle) < wait
                };
                if fleet.any_worker_for(&run, &plan, &candidates) {
                    fleet.refresh_reservations(&run, &plan, &candidates);
                    fleet.dispatch(ws, chain, &mut run, &mut plan, &mut owners, &candidates)?;
                } else if fleet.leases.is_empty() && !waiting {
                    let at = candidates[0];
                    run.idle_since = None;
                    run.patient = false;
                    let (unit, step) = (plan.jobs[at].unit, plan.jobs[at].step);
                    run.track[at].tries += 1;
                    eprintln!("[run @local]  {step} on {unit}");
                    fleet.emit(FleetEvent::Started {
                        worker: "local".to_owned(),
                        unit,
                        step,
                    });
                    let started = Instant::now();
                    fleet.refresh_chain_health(chain);
                    let before = ws.ledger().events().len();
                    let (outcome, logs, key) = schedule::run_here(ws, chain, &unit, step)?;
                    let new_events: Vec<LogKind> = ws.ledger().events()[before..]
                        .iter()
                        .map(|event| event.kind.clone())
                        .collect();
                    fleet.update_health(&new_events);
                    let took = started.elapsed().as_secs_f32();
                    match &outcome {
                        Outcome::Next => {
                            eprintln!("[ok @local]   {step} on {unit} ({took:.1}s)");
                            fleet.emit(FleetEvent::Ok {
                                worker: "local".to_owned(),
                                unit,
                                step,
                                took_secs: took,
                            });
                        }
                        Outcome::Jump { to, scope, .. } => {
                            eprintln!(
                                "[jump @local] {step} -> {to} ({scope:?}) on {unit} ({took:.1}s)"
                            );
                            fleet.emit(FleetEvent::Jump {
                                worker: "local".to_owned(),
                                unit,
                                step,
                                to: *to,
                                took_secs: took,
                            });
                        }
                        Outcome::Fail(failure) if failure.stops_the_run() => {
                            eprintln!(
                                "[stop @local] {step} on {unit}: {}: {} ({took:.1}s)",
                                failure.code, failure.why
                            );
                            fleet.emit(FleetEvent::Fail {
                                worker: "local".to_owned(),
                                unit,
                                step,
                                code: failure.code.clone(),
                                why: failure.why.clone(),
                                fatal: true,
                            });
                        }
                        Outcome::Fail(failure) => {
                            eprintln!(
                                "[fail @local] {step} on {unit}: {}: {} ({took:.1}s)",
                                failure.code, failure.why
                            );
                            fleet.emit(FleetEvent::Fail {
                                worker: "local".to_owned(),
                                unit,
                                step,
                                code: failure.code.clone(),
                                why: failure.why.clone(),
                                fatal: false,
                            });
                        }
                    }
                    fleet.land(
                        ws,
                        chain,
                        &mut run,
                        &mut plan,
                        &mut owners,
                        at,
                        outcome,
                        logs,
                        key,
                        None,
                    )?;
                    continue;
                }
            } else if fleet.leases.is_empty() {
                run.idle_since = None;
            }
        }
        if !paused
            && fleet.leases.is_empty()
            && !busy(&run, &plan, &owners, Instant::now(), wait, stale)
        {
            break;
        }
        let sleep_for = next_wake(&run, tick);
        if let Some((ref rx, ref mut bstate)) = bridge {
            if let Ok(ev) = rx.recv_timeout(sleep_for) {
                if let Some(incoming) = bstate.register(fleet, ev) {
                    fleet.hear(ws, chain, &mut run, &mut plan, &mut owners, incoming)?;
                }
            }
        } else if let Ok(incoming) = fleet.rx.recv_timeout(sleep_for) {
            fleet.hear(ws, chain, &mut run, &mut plan, &mut owners, incoming)?;
        }
    }
    if !run.stop
        && run.report.stopped.is_none()
        && run.report.stopped_by.is_none()
        && fleet.leases.is_empty()
    {
        if let Some(reason) = fleet.blocked_reason(&run, &plan) {
            eprintln!("[run] {reason}");
            run.report.blocked = Some(reason);
        }
    }
    if !keep_workers {
        fleet.close();
    }
    if run.stop {
        run.report.stopped_by = Some("stop".to_owned());
    }
    Ok(run.report)
}

fn next_wake(run: &Run, tick: Duration) -> Duration {
    run.track
        .iter()
        .filter_map(|track| track.not_before)
        .map(|then| then.saturating_duration_since(Instant::now()))
        .filter(|left| !left.is_zero())
        .min()
        .unwrap_or(tick)
        .min(tick)
}

pub(super) fn what(done: &Done) -> Option<(Unit, StepId, Key)> {
    for kind in &done.events {
        match kind {
            LogKind::Artifact { record } => {
                if let Some(step) = record.step {
                    return Some((record.unit, step, record.key));
                }
            }
            LogKind::Failed { failure, unit, key } => return Some((*unit, failure.blame, *key)),
            _ => {}
        }
    }
    None
}

/// Ready jobs: the next pending job per open chapter, or all independent
/// pending `render.speak` takes of that chapter when it reaches speech render.
fn ready_jobs(
    run: &mut Run,
    plan: &Plan,
    owners: &[usize],
    now: Instant,
    stale: bool,
) -> Vec<usize> {
    let mut found = Vec::new();
    for owner in 0..run.chapters.len() {
        if !run.chapters[owner].open {
            continue;
        }
        let Some(mut at) = run.chapters[owner].next else {
            continue;
        };
        let mut first_pending = None;
        let mut speaking = false;
        let mut waiting = false;
        while at < plan.jobs.len() && owners[at] == owner {
            let job = &plan.jobs[at];
            let track = &run.track[at];
            if !track.done && !track.excluded && due(job, stale) {
                if first_pending.is_none() {
                    first_pending = Some(at);
                }
                if job.step == StepId::RenderSpeak {
                    speaking = true;
                    if track.in_flight || track.not_before.is_some_and(|then| then > now) {
                        waiting = true;
                    } else {
                        found.push(at);
                    }
                    at += 1;
                    continue;
                }
                if speaking {
                    break;
                }
                if track.in_flight || track.not_before.is_some_and(|then| then > now) {
                    waiting = true;
                    break;
                }
                found.push(at);
                break;
            }
            at += 1;
        }
        if let Some(at) = first_pending {
            run.chapters[owner].next = Some(at);
        } else if waiting {
            run.chapters[owner].next = Some(at);
        } else {
            run.chapters[owner].next = None;
            run.chapters[owner].open = false;
        }
    }
    found
}

fn busy(
    run: &Run,
    plan: &Plan,
    owners: &[usize],
    now: Instant,
    wait: Duration,
    stale: bool,
) -> bool {
    let pending = |at: usize| {
        run.chapters[owners[at]].open
            && !run.track[at].done
            && !run.track[at].excluded
            && due(&plan.jobs[at], stale)
    };
    for at in 0..plan.jobs.len() {
        if pending(at) && run.track[at].not_before.is_some_and(|then| then > now) {
            return true;
        }
    }
    if run.patient
        && run
            .idle_since
            .is_some_and(|since| now.duration_since(since) < wait)
    {
        for at in 0..plan.jobs.len() {
            if pending(at) {
                return true;
            }
        }
    }
    false
}

impl Fleet {
    pub(super) fn any_worker_for(&self, run: &Run, plan: &Plan, candidates: &[usize]) -> bool {
        let engine = self.speak_engine.as_deref();
        candidates.iter().any(|&at| {
            let Some(job) = plan.jobs.get(at) else {
                return false;
            };
            let track = run.track.get(at);
            if track.is_some_and(|track| track.in_flight) {
                return false;
            }
            self.remotes.iter().any(|remote| {
                !remote.quiet
                    && !remote.draining
                    && remote.syncing.is_none()
                    && !track.is_some_and(|track| track.failed_workers.contains(&remote.id))
                    && !remote.quarantined_steps.contains(&job.step)
                    && !step_disabled(&remote.disabled_steps, job.step)
                    && can_run_for_precision(
                        &remote.runtimes,
                        job.step,
                        engine,
                        self.speak_precision.as_deref(),
                    )
            })
        })
    }

    pub(super) fn blocked_reason(&self, run: &Run, plan: &Plan) -> Option<String> {
        let engine = self.speak_engine.as_deref();
        let mut failed_ordinals: Vec<u32> = run
            .report
            .failed
            .iter()
            .filter_map(|(unit, _)| unit.chapter())
            .filter_map(|cid| {
                plan.chapters
                    .iter()
                    .position(|c| *c == cid)
                    .map(|i| plan.first_ordinal as usize + i + 1)
            })
            .map(|n| n as u32)
            .collect();
        failed_ordinals.sort_unstable();
        failed_ordinals.dedup();
        let remaining: Vec<usize> = plan
            .jobs
            .iter()
            .enumerate()
            .filter(|(at, job)| {
                !run
                    .track
                    .get(*at)
                    .is_some_and(|track| track.done || track.excluded)
                    && matches!(
                        job.state,
                        State::Failed | State::Waiting | State::Missing
                    )
            })
            .map(|(at, _)| at)
            .collect();
        let waiting = remaining
            .iter()
            .filter(|&&at| plan.jobs[at].state == State::Waiting)
            .count();
        let failed_jobs = remaining
            .iter()
            .filter(|&&at| plan.jobs[at].state == State::Failed)
            .count();
        if failed_ordinals.is_empty() && failed_jobs == 0 && waiting == 0 && remaining.is_empty() {
            return None;
        }
        if !failed_ordinals.is_empty() && waiting > 0 {
            return Some(format!(
                "Run paused/stopped: chapters {} have failed jobs blocking crawl_ahead ({waiting} waiting job(s))",
                ordinals_text(&failed_ordinals)
            ));
        }
        for &at in &remaining {
            let step = plan.jobs[at].step;
            if !needs_worker(step, engine) {
                continue;
            }
            let capable: Vec<&Remote> = self
                .remotes
                .iter()
                .filter(|remote| {
                    !remote.draining
                        && !step_disabled(&remote.disabled_steps, step)
                        && can_run_for_precision(
                            &remote.runtimes,
                            step,
                            engine,
                            self.speak_precision.as_deref(),
                        )
                })
                .collect();
            let capable_ok = capable
                .iter()
                .any(|remote| !remote.quiet && !remote.quarantined_steps.contains(&step));
            if !capable_ok {
                let reason = if !capable.is_empty()
                    && capable
                        .iter()
                        .all(|remote| remote.quarantined_steps.contains(&step))
                {
                    format!("All capable workers quarantined for {step}")
                } else {
                    format!("No capable non-quarantined worker online for {step}")
                };
                return Some(format!(
                    "Run paused/stopped: {reason} ({} blocked job(s))",
                    remaining.len()
                ));
            }
        }
        if !failed_ordinals.is_empty() {
            return Some(format!(
                "Run paused/stopped: chapters {} have failed jobs ({failed_jobs} failed, {waiting} waiting)",
                ordinals_text(&failed_ordinals)
            ));
        }
        if failed_jobs > 0 || waiting > 0 || !remaining.is_empty() {
            return Some(format!(
                "Run paused/stopped: {failed_jobs} failed and {waiting} waiting job(s) cannot run ({} remaining)",
                remaining.len()
            ));
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn land(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        at: usize,
        outcome: Outcome,
        logs: Vec<String>,
        key: Key,
        worker: Option<usize>,
    ) -> Result<()> {
        if let Outcome::Fail(failure) = &outcome {
            if failure.comes_back() {
                return self.again(ws, run, plan, owners, at, failure.clone(), key, worker);
            }
        }
        self.settled(ws, chain, run, plan, owners, at, outcome, logs)
    }

    #[allow(clippy::too_many_arguments)]
    fn again(
        &mut self,
        ws: &mut Workspace,
        run: &mut Run,
        plan: &Plan,
        owners: &mut [usize],
        at: usize,
        failure: Failure,
        key: Key,
        worker: Option<usize>,
    ) -> Result<()> {
        let worker_local = worker.is_some_and(|_| is_worker_local(&failure));
        if let Some(id) = worker {
            if is_worker_local(&failure) {
                if let Some(track) = run.track.get_mut(at) {
                    track.failed_workers.insert(id);
                }
            }
            if raises_quarantine(&failure) {
                self.note_worker_failure(id, plan.jobs[at].step, &failure);
            }
        }
        let tries = run.track.get(at).map_or(0, |track| track.tries);
        let eligible = self.eligible_workers(run, plan, at);
        if worker_local && eligible > 0 {
            if let Some(track) = run.track.get_mut(at) {
                track.not_before = None;
            }
            return Ok(());
        }
        let wait = failure.retry_after.map_or(run.timing.backoff, |secs| {
            Duration::from_secs(secs).max(run.timing.backoff)
        });
        let all_routes = failure.code.starts_with("all_routes_");
        if failure.kind == FailureKind::Rate || all_routes {
            let waits = run.track.get(at).map_or(0, |track| track.rate_waits);
            let limit = if all_routes { 3 } else { 5 };
            if waits < limit {
                if let Some(track) = run.track.get_mut(at) {
                    track.rate_waits += 1;
                    track.not_before = Some(Instant::now() + wait);
                }
                return Ok(());
            }
        } else if tries < run.timing.tries {
            if let Some(track) = run.track.get_mut(at) {
                track.not_before = Some(Instant::now() + wait);
            }
            return Ok(());
        }
        let unit = plan.jobs[at].unit;
        let step = plan.jobs[at].step;
        ws.ledger_mut().append(LogKind::Failed {
            failure: failure.clone(),
            unit,
            key,
        })?;
        if all_routes || failure.kind == FailureKind::Rate {
            let mut why = failure.why.clone();
            if all_routes {
                why.push_str("; model routes are unavailable — run parked after repeated waits");
            }
            let stopped = Failure {
                why,
                ..failure
            };
            self.emit(FleetEvent::Fail {
                worker: "conductor".to_owned(),
                unit,
                step,
                code: stopped.code.clone(),
                why: stopped.why.clone(),
                fatal: true,
            });
            run.report.stopped = Some((unit, stopped));
            return Ok(());
        }
        run.report.failed.push((unit, failure));
        run.chapters[owners[at]].open = false;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn settled(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        at: usize,
        outcome: Outcome,
        logs: Vec<String>,
    ) -> Result<()> {
        run.track[at].done = true;
        run.report.logs.extend(logs);
        let unit = plan.jobs[at].unit;
        let step = plan.jobs[at].step;
        let owner = owners[at];
        match outcome {
            Outcome::Next => {
                run.track[at].failed_workers.clear();
                run.track[at].not_before = None;
                run.report.ran += 1;
                if matches!(step, StepId::DigestAssemble | StepId::DigestBible) {
                    run.cast_dirty = true;
                }
                if step == StepId::MergeMix {
                    run.refresh = true;
                }
                // Individual render.speak takes do not change chapter job layout until the
                // last take in the chapter finishes, so skip expensive per-take relayout.
                let more_takes_left = step == StepId::RenderSpeak
                    && plan.jobs.iter().enumerate().any(|(i, j)| {
                        owners[i] == owner
                            && j.step == StepId::RenderSpeak
                            && !run.track[i].done
                            && !run.track[i].excluded
                    });
                if !more_takes_left {
                    self.relayout(ws, chain, run, plan, owners, owner)?;
                }
                if step == StepId::DigestBible && owner + 1 < run.chapters.len() {
                    self.relayout(ws, chain, run, plan, owners, owner + 1)?;
                }
            }
            Outcome::Fail(failure) if failure.stops_the_run() => {
                run.report.stopped = Some((unit, failure));
                for chapter in &mut run.chapters {
                    chapter.open = false;
                }
            }
            Outcome::Fail(failure) => {
                run.report.failed.push((unit, failure));
                run.chapters[owner].open = false;
            }
            Outcome::Jump { to, scope, .. } => {
                let target = match scope {
                    Scope::Part => unit,
                    Scope::Chapter => Unit::Chapter {
                        id: unit
                            .chapter()
                            .context("a chapter jump starts on a chapter or part")?,
                    },
                };
                let start = self.relayout(ws, chain, run, plan, owners, owner)?;
                for (at, job) in plan.jobs.iter().enumerate().skip(start) {
                    if owners[at] != owner {
                        break;
                    }
                    let targeted = job.unit == target && job.step == to;
                    if crate::ledger::covers(std::slice::from_ref(&target), &job.unit)
                        && at_or_after(job.step, to)
                        && (!run.track[at].excluded || targeted)
                    {
                        run.track[at].done = false;
                        run.track[at].failed_workers.clear();
                        if targeted {
                            run.track[at].excluded = false;
                        }
                    }
                }
                crate::bible::rebuild(ws)?;
                let cursor = plan
                    .jobs
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take_while(|(at, _)| owners[*at] == owner)
                    .find(|(_, job)| job.unit == target && job.step == to)
                    .map(|(at, _)| at)
                    .with_context(|| format!("the target job {to} on {target} is not in the plan"))?;
                run.chapters[owner].open = true;
                run.chapters[owner].next = Some(cursor);
            }
        }
        Ok(())
    }
}

fn ordinals_text(ordinals: &[u32]) -> String {
    let mut parts = Vec::new();
    let mut i = 0;
    while i < ordinals.len() {
        let start = ordinals[i];
        let mut end = start;
        while i + 1 < ordinals.len() && ordinals[i + 1] == end + 1 {
            i += 1;
            end = ordinals[i];
        }
        parts.push(if start == end {
            start.to_string()
        } else {
            format!("{start}–{end}")
        });
        i += 1;
    }
    parts.join(", ")
}
