//! Run scheduling loop, job readiness, landing/retry, and chapter relayout.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn run_loop(
    ws: &mut Workspace,
    chain: &Chain,
    mut plan: Plan,
    fleet: &mut Fleet,
    report: Report,
    listen_wait: Option<Duration>,
    timing: &Timing,
    stale: bool,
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
        }
        let paused = controls
            .as_ref()
            .is_some_and(|c| c.pause.load(Ordering::SeqCst));
        if !run.stop && !paused && run.report.stopped.is_none() {
            if run.refresh && fleet.leases.is_empty() {
                refresh_chapters(ws, chain, &mut run, &mut plan, &mut owners)?;
                run.refresh = false;
            }
            let wants_cast = matches!(
                plan.until.stage(),
                crate::steps::Stage::Render | crate::steps::Stage::Merge
            );
            if wants_cast
                && fleet.leases.is_empty()
                && (run.cast_dirty || plan.cast.as_ref().is_some_and(|job| due(job, stale)))
            {
                if run.cast_dirty {
                    plan.cast = schedule::cast_job(ws, chain);
                    run.cast_dirty = false;
                }
                let cast_due = plan.cast.as_ref().is_some_and(|job| due(job, stale));
                if cast_due {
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
                                relayout(ws, chain, &mut run, &mut plan, &mut owners, owner)?;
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
            }
            let now = Instant::now();
            let candidates = ready_jobs(&mut run, &plan, &owners, now, stale);
            if !candidates.is_empty() {
                let waiting = {
                    let idle = run.idle_since.get_or_insert(now);
                    run.patient && now.duration_since(*idle) < wait
                };
                if fleet.remotes.iter().any(|r| !r.quiet) {
                    fleet.refresh_reservations(&run, &plan, &candidates);
                    fleet.dispatch(ws, chain, &mut run, &plan, &candidates)?;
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
                    let (outcome, logs, key) = schedule::run_here(ws, chain, &unit, step)?;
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
                    land(
                        ws,
                        chain,
                        &mut run,
                        &mut plan,
                        &mut owners,
                        at,
                        outcome,
                        logs,
                        key,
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

#[allow(clippy::too_many_arguments)]
pub(super) fn land(
    ws: &mut Workspace,
    chain: &Chain,
    run: &mut Run,
    plan: &mut Plan,
    owners: &mut Vec<usize>,
    at: usize,
    outcome: Outcome,
    logs: Vec<String>,
    key: Key,
) -> Result<()> {
    if let Outcome::Fail(failure) = &outcome {
        if failure.comes_back() {
            return again(ws, run, plan, owners, at, failure.clone(), key);
        }
    }
    settled(ws, chain, run, plan, owners, at, outcome, logs)
}

fn again(
    ws: &mut Workspace,
    run: &mut Run,
    plan: &Plan,
    owners: &mut [usize],
    at: usize,
    failure: Failure,
    key: Key,
) -> Result<()> {
    if run.track[at].tries < run.timing.tries {
        let wait = failure.retry_after.map_or(run.timing.backoff, |secs| {
            Duration::from_secs(secs).max(run.timing.backoff)
        });
        run.track[at].not_before = Some(Instant::now() + wait);
        return Ok(());
    }
    let unit = plan.jobs[at].unit;
    ws.ledger_mut().append(LogKind::Failed {
        failure: failure.clone(),
        unit,
        key,
    })?;
    run.report.failed.push((unit, failure));
    run.chapters[owners[at]].open = false;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn settled(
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
                relayout(ws, chain, run, plan, owners, owner)?;
            }
            if step == StepId::DigestBible && owner + 1 < run.chapters.len() {
                relayout(ws, chain, run, plan, owners, owner + 1)?;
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
            let start = relayout(ws, chain, run, plan, owners, owner)?;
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

/// Replaces one chapter's range of jobs with what it holds now, keeping
/// done marks by `(unit, step)` and moving later chapter cursors.
fn relayout(
    ws: &Workspace,
    chain: &Chain,
    run: &mut Run,
    plan: &mut Plan,
    owners: &mut Vec<usize>,
    owner: usize,
) -> Result<usize> {
    let start = owners
        .iter()
        .position(|at| *at == owner)
        .context("a chapter owns jobs")?;
    let old_len = owners[start..]
        .iter()
        .take_while(|at| **at == owner)
        .count();
    let planned_steps: BTreeSet<StepId> = plan.jobs[start..start + old_len]
        .iter()
        .zip(&run.track[start..start + old_len])
        .filter(|(_, track)| !track.excluded)
        .map(|(job, _)| job.step)
        .collect();
    let chapter = plan.chapters[owner];
    let cutoff = schedule::cutoff_for(ws, plan)?;
    let jobs = schedule::chapter_jobs_at(
        ws,
        chain,
        chapter,
        plan.first_ordinal + owner as u32,
        plan.until,
        cutoff,
    )?;
    let new_len = jobs.len();
    let mut marks: BTreeMap<(Unit, StepId), Track> = plan
        .jobs
        .iter()
        .zip(run.track.drain(..))
        .map(|(job, track)| ((job.unit, job.step), track))
        .collect();
    plan.jobs.splice(start..start + old_len, jobs);
    owners.splice(start..start + old_len, std::iter::repeat_n(owner, new_len));
    run.track = plan
        .jobs
        .iter()
        .enumerate()
        .map(|(at, job)| {
            marks.remove(&(job.unit, job.step)).unwrap_or_else(|| {
                let mut track = Track::default();
                if owners[at] == owner && !planned_steps.contains(&job.step) {
                    track.excluded = true;
                }
                track
            })
        })
        .collect();
    let delta = new_len as isize - old_len as isize;
    for chapter in &mut run.chapters[owner + 1..] {
        if let Some(next) = chapter.next {
            chapter.next = Some((next as isize + delta) as usize);
        }
    }
    run.chapters[owner].open = true;
    run.chapters[owner].next = (new_len > 0).then_some(start);
    Ok(start)
}

/// Rebuilds every chapter's jobs after the mixed watermark moved, keeping
/// done marks by `(unit, step)`. Only called with no leases in flight.
fn refresh_chapters(
    ws: &mut Workspace,
    chain: &Chain,
    run: &mut Run,
    plan: &mut Plan,
    owners: &mut Vec<usize>,
) -> Result<()> {
    let cutoff = schedule::cutoff_for(ws, plan)?;
    let old_tracks = std::mem::take(&mut run.track);
    let mut marks: BTreeMap<(Unit, StepId), Track> = plan
        .jobs
        .iter()
        .zip(old_tracks)
        .map(|(job, track)| ((job.unit, job.step), track))
        .collect();
    let failed: BTreeSet<crate::ids::ChapterId> = run
        .report
        .failed
        .iter()
        .filter_map(|(unit, _)| unit.chapter())
        .collect();
    let stopped = run.report.stopped.is_some();
    let mut new_jobs = Vec::new();
    let mut new_owners = Vec::new();
    let mut starts = Vec::with_capacity(plan.chapters.len());
    let mut counts = Vec::with_capacity(plan.chapters.len());
    for (owner, &chapter) in plan.chapters.iter().enumerate() {
        let jobs = schedule::chapter_jobs_at(
            ws,
            chain,
            chapter,
            plan.first_ordinal + owner as u32,
            plan.until,
            cutoff,
        )?;
        starts.push(new_jobs.len());
        counts.push(jobs.len());
        new_owners.extend(std::iter::repeat_n(owner, jobs.len()));
        new_jobs.extend(jobs);
    }
    plan.jobs = new_jobs;
    *owners = new_owners;
    run.track = plan
        .jobs
        .iter()
        .map(|job| marks.remove(&(job.unit, job.step)).unwrap_or_default())
        .collect();
    for owner in 0..run.chapters.len() {
        let open = !stopped && !failed.contains(&plan.chapters[owner]);
        run.chapters[owner] = Chapter {
            next: (counts[owner] > 0).then_some(starts[owner]),
            open,
        };
    }
    Ok(())
}
