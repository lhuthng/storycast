//! The inductor's side of workers: the listener, the lease, and a run that
//! hands jobs to the workers that can run them (spec §13, §14).

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::boxes::Boxes;
use crate::chain::Chain;
use crate::failure::{Failure, FailureKind};
use crate::ids::Unit;
use crate::job::{self, Carried, Done, Source};
use crate::keys::Key;
use crate::ledger::{at_or_after, JobEvent, LogKind};
use crate::protocol::{self, Message, INTERFACE};
use crate::runner::schedule::{self, Plan, Report, State};
use crate::runner::Outcome;
use crate::steps::{kind, Kind, Scope, Stage, StepId};
use crate::tier::{self, Tier, Weights};
use crate::wire::{self, Frame};
use crate::workspace::Workspace;

/// How a run listens for workers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listen {
    /// Where workers connect, as `host:port`.
    pub address: String,
    /// The join secret.
    pub secret: String,
    /// How long to wait for a worker before a job runs here.
    pub wait: Duration,
}

/// The times a run keeps with its workers, and how many times it offers one job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timing {
    /// A lease expires when the worker's last word is this old.
    pub expiry: Duration,
    /// Wall-clock caps by step kind.
    pub op_cap: Duration,
    pub model_cap: Duration,
    pub driver_cap: Duration,
    /// How long a job that was lost waits before it is offered again.
    pub backoff: Duration,
    /// Offers of one job, the first included, before it fails.
    pub tries: u32,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            expiry: Duration::from_secs(60),
            op_cap: Duration::from_secs(30 * 60),
            model_cap: Duration::from_secs(10 * 60),
            driver_cap: Duration::from_secs(10 * 60),
            backoff: Duration::from_secs(2),
            tries: 2,
        }
    }
}

/// What the reader of a connection hands the run.
enum Incoming {
    Connection {
        id: usize,
        stream: TcpStream,
    },
    Hello {
        id: usize,
        hello: Message,
    },
    Answer {
        id: usize,
        want: Vec<String>,
    },
    Beat {
        id: usize,
    },
    Cancelled {
        id: usize,
        job: u64,
    },
    Capabilities {
        id: usize,
        runtimes: Vec<String>,
        capabilities: Vec<String>,
    },
    Result {
        id: usize,
        job: u64,
        result: std::result::Result<(Done, Vec<Carried>), String>,
    },
    Gone {
        id: usize,
        why: String,
    },
    Stop {
        id: usize,
        workspace: String,
        secret: String,
        reply: Sender<()>,
    },
}

/// Writes outbound plaintext frames to a connection's TLS thread.
struct Outbound(Sender<Vec<u8>>);

impl Write for Outbound {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(buf.to_vec())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "connection closed"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A worker that joined. The run is the only writer to `stream`.
struct Remote {
    id: usize,
    #[allow(dead_code)]
    worker_id: String,
    name: String,
    runtimes: Vec<String>,
    weights: Weights,
    prefer: Vec<Tier>,
    priority_chain: Vec<String>,
    disabled_steps: Vec<String>,
    /// One revocable waiting slot held by the inductor for anti-starvation.
    reserved: Option<usize>,
    /// Offer job id currently in Need/Want/blob sync on this stream.
    syncing: Option<u64>,
    stream: Outbound,
    /// When it last said anything.
    beat: Instant,
    /// It lost a lease by falling silent: offered nothing until it beats.
    quiet: bool,
    /// The jobs it ran to a published result.
    taken: usize,
}

/// One job in flight on a worker.
struct Lease {
    /// Where the job is in the plan.
    at: usize,
    /// The worker's connection id.
    remote: usize,
    job: u64,
    weight: u16,
    packet: job::Packet,
    /// Set once the worker has every blob.
    started: Option<Instant>,
}

#[derive(Default, Clone)]
struct Track {
    tries: u32,
    /// Nothing is done for the job before this.
    not_before: Option<Instant>,
    /// The worker that lost it, which another is preferred to.
    avoid: Option<usize>,
    /// Currently leased to a worker.
    in_flight: bool,
    done: bool,
    /// Outside the plan the run started with; skipped unless a jump wakes it.
    excluded: bool,
}

struct Chapter {
    /// Where the next job of the chapter is in the plan; `None` past its end.
    next: Option<usize>,
    open: bool,
}

struct Run {
    report: Report,
    chapters: Vec<Chapter>,
    track: Vec<Track>,
    /// A stop op asked for the run to end.
    stop: bool,
    /// The run still waits for a worker before it runs a job here.
    patient: bool,
    /// Since when a job has been ready with no worker to take it.
    idle_since: Option<Instant>,
    timing: Timing,
}

struct Fleet {
    tx: Sender<Incoming>,
    rx: mpsc::Receiver<Incoming>,
    /// The accept loop's stop flag and thread.
    listening: Option<(Arc<AtomicBool>, thread::JoinHandle<()>)>,
    /// Connections that said hello.
    remotes: Vec<Remote>,
    /// Connections that did not say hello yet, or came to stop a run.
    streams: BTreeMap<usize, (Outbound, TcpStream)>,
    readers: BTreeMap<usize, thread::JoinHandle<()>>,
    tls: Option<Arc<rustls::ServerConfig>>,
    leases: Vec<Lease>,
    boxes: Boxes,
    /// The join secret checked at hello.
    secret: String,
    /// The inductor's own blobs, for the pushes.
    source: job::AtHand,
    /// The last job number handed out.
    job: u64,
    /// `inductor.json`, while the run wrote it.
    inductor_file: Option<PathBuf>,
    /// The TTS engine name the workspace uses, for `render.speak` matching.
    speak_engine: Option<String>,
}

/// What the inductor answers a hello with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    Welcome,
    Update {
        tag: String,
        repo: String,
        why: String,
    },
    Refused(String),
}

/// The answer to a hello, given the build's release tag when one is available.
pub(crate) fn join_verdict(
    interface: u32,
    secret_ok: bool,
    name_taken: bool,
    name: &str,
    available: Option<(String, String)>,
) -> Verdict {
    if !secret_ok {
        return Verdict::Refused("wrong join secret".to_owned());
    }
    if interface != INTERFACE {
        let why = format!("interface {INTERFACE} is wanted, this worker has {interface}");
        return match available {
            Some((tag, repo)) => Verdict::Update { tag, repo, why },
            None => Verdict::Refused("inductor is a dev build; run bm worker provision".to_owned()),
        };
    }
    if name_taken {
        return Verdict::Refused(format!("a worker named {name} is already connected"));
    }
    Verdict::Welcome
}

mod lease;
mod link;
mod outline;

/// Whether a job is due now. Missing jobs always run. Stale jobs run for
/// render and merge always, and for crawl and digest only with `stale`.
fn due(job: &crate::runner::schedule::Job, stale: bool) -> bool {
    match job.state {
        State::Missing => true,
        State::Stale => {
            stale || matches!(job.step.stage(), Stage::Render | Stage::Merge)
        }
        _ => false,
    }
}

/// Runs what is due: on the workers that can, and here while none is
/// connected (spec §5, §13).
pub fn go(
    ws: &mut Workspace,
    chain: &Chain,
    plan: &Plan,
    listen: Option<&Listen>,
    timing: &Timing,
    stale: bool,
) -> Result<Report> {
    let mut plan = plan.clone();
    let mut report = Report::default();
    // The tree is read first, here: it is what names the chapters (spec §10).
    if plan.outline.as_ref().is_some_and(|job| {
        job.state != State::Current && (job.state != State::Stale || stale)
    }) {
        match outline::read(ws, chain, timing)? {
            outline::Read::Done(logs) => {
                report.ran += 1;
                report.logs.extend(logs);
            }
            outline::Read::Failed(unit, failure) if failure.stops_the_run() => {
                report.stopped = Some((unit, failure));
                return Ok(report);
            }
            outline::Read::Failed(unit, failure) => {
                report.failed.push((unit, failure));
                return Ok(report);
            }
        }
        let (chapters, jobs) = schedule::chapters(
            ws,
            chain,
            plan.first.as_deref(),
            plan.last.as_deref(),
            plan.until,
        )?;
        plan.chapters = chapters;
        plan.jobs = jobs;
    }
    let source = job::AtHand::with_origins(ws, chain.library_root(), chain.origins_root());
    let mut fleet = Fleet::open(ws, listen, source)?;
    fleet.speak_engine = chain.engine().map(|engine| engine.name.clone());
    let wait = listen.map_or(Duration::ZERO, |l| l.wait);
    // Which chapter each job belongs to.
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
        patient: listen.is_some(),
        idle_since: None,
        timing: timing.clone(),
    };
    let tick = timing.expiry / 4;
    loop {
        loop {
            let Ok(incoming) = fleet.rx.try_recv() else {
                break;
            };
            fleet.hear(ws, chain, &mut run, &mut plan, &mut owners, incoming)?;
        }
        for failure in fleet.expired(&run) {
            fleet.lost(ws, chain, &mut run, &mut plan, &mut owners, failure.0, failure.1)?;
        }
        if run.stop || run.report.stopped.is_some() {
            for chapter in &mut run.chapters {
                chapter.open = false;
            }
            run.idle_since = None;
        }
        if !run.stop && run.report.stopped.is_none() {
            let wants_cast = matches!(
                plan.until.stage(),
                crate::steps::Stage::Render | crate::steps::Stage::Merge
            );
            if wants_cast && fleet.leases.is_empty() {
                plan.cast = schedule::cast_job(ws, chain);
                let cast_due = plan.cast.as_ref().is_some_and(|job| due(job, stale));
                if cast_due {
                    eprintln!("[run @local]  render.cast on book");
                    let started = Instant::now();
                    let (outcome, logs, _) =
                        schedule::run_here(ws, chain, &Unit::Book, StepId::RenderCast)?;
                    let took = started.elapsed().as_secs_f32();
                    run.report.logs.extend(logs);
                    match outcome {
                        Outcome::Next => {
                            eprintln!("[ok @local]   render.cast on book ({took:.1}s)");
                            run.report.ran += 1;
                            for owner in 0..run.chapters.len() {
                                relayout(ws, chain, &mut run, &mut plan, &mut owners, owner)?;
                            }
                            continue;
                        }
                        Outcome::Fail(failure) if failure.stops_the_run() => {
                            eprintln!("[stop @local] render.cast on book: {} ({took:.1}s)", failure.code);
                            run.report.stopped = Some((Unit::Book, failure));
                            continue;
                        }
                        Outcome::Fail(failure) => {
                            eprintln!("[fail @local] render.cast on book: {} ({took:.1}s)", failure.code);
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
                    let started = Instant::now();
                    let (outcome, logs, key) = schedule::run_here(ws, chain, &unit, step)?;
                    let took = started.elapsed().as_secs_f32();
                    match &outcome {
                        Outcome::Next => eprintln!("[ok @local]   {step} on {unit} ({took:.1}s)"),
                        Outcome::Jump { to, scope, .. } => {
                            eprintln!("[jump @local] {step} -> {to} ({scope:?}) on {unit} ({took:.1}s)")
                        }
                        Outcome::Fail(failure) if failure.stops_the_run() => {
                            eprintln!(
                                "[stop @local] {step} on {unit}: {}: {} ({took:.1}s)",
                                failure.code, failure.why
                            )
                        }
                        Outcome::Fail(failure) => {
                            eprintln!(
                                "[fail @local] {step} on {unit}: {}: {} ({took:.1}s)",
                                failure.code, failure.why
                            )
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
        if fleet.leases.is_empty() && !busy(&run, &plan, &owners, Instant::now(), wait, stale) {
            break;
        }
        if let Ok(incoming) = fleet.rx.recv_timeout(next_wake(&run, tick)) {
            fleet.hear(ws, chain, &mut run, &mut plan, &mut owners, incoming)?;
        }
    }
    fleet.close();
    if run.stop {
        run.report.stopped_by = Some("stop".to_owned());
    }
    Ok(run.report)
}

/// How long the run may sleep: until its next tick, or until a job that
/// comes back is due, whichever is sooner.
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

/// Tells the run that listens under `root` to stop scheduling `workspace`,
/// using the join secret in `<root>/join-secret`.
pub fn stop(root: &Path, workspace: &str) -> Result<String> {
    let secret_path = root.join("join-secret");
    let secret = fs::read_to_string(&secret_path)
        .with_context(|| format!("reading join secret at {}", secret_path.display()))?;
    stop_with_secret(root, workspace, secret.trim())
}

/// Tells the run that listens under `root` to stop scheduling `workspace`.
pub fn stop_with_secret(root: &Path, workspace: &str, secret: &str) -> Result<String> {
    let path = root.join("inductor.json");
    let text = fs::read_to_string(&path)
        .with_context(|| format!("no inductor is listening under {}", root.display()))?;
    let info: Value = serde_json::from_str(&text)?;
    let address = info
        .get("address")
        .and_then(Value::as_str)
        .context("inductor.json names an address")?;
    let pin = info
        .get("tls_pin")
        .and_then(Value::as_str)
        .context("inductor.json names a tls_pin")?;
    let address = match address.strip_prefix("0.0.0.0:") {
        Some(rest) => format!("127.0.0.1:{rest}"),
        None => address.to_owned(),
    };
    let tcp = TcpStream::connect(&address)
        .with_context(|| format!("connecting to the inductor at {address}"))?;
    let _ = tcp.set_nodelay(true);
    let mut stream = crate::tls::connect(tcp, pin)?;
    protocol::send(
        &mut stream,
        &Message::Stop {
            workspace: workspace.to_owned(),
            secret: secret.to_owned(),
        },
    )?;
    match protocol::receive(&mut stream)? {
        Message::Stopped { workspace } => Ok(workspace),
        message => bail!("the inductor answered {message:?} where a stop was expected"),
    }
}

/// The capabilities a step needs. Most steps need none; `merge.mix` needs the
/// mix tools and `render.speak` needs the workspace's TTS engine.
pub fn requirements(step: StepId, engine: Option<&str>) -> Vec<String> {
    match step {
        StepId::MergeMix => vec!["ffmpeg".to_owned(), "sox".to_owned()],
        StepId::RenderSpeak => vec![match engine.filter(|name| !name.is_empty()) {
            Some(name) => format!("tts:{name}"),
            None => "tts:".to_owned(),
        }],
        _ => Vec::new(),
    }
}

/// Whether a worker with these runtimes and capabilities can run the step.
pub fn can_run_for(runtimes: &[String], step: StepId, engine: Option<&str>) -> bool {
    requirements(step, engine).iter().all(|need| {
        runtimes.iter().any(|runtime| {
            runtime == need || (need == "tts:" && runtime.starts_with("tts:"))
        })
    })
}

/// `can_run_for` without a known engine; `render.speak` accepts any `tts:`.
#[cfg(test)]
pub fn can_run(runtimes: &[String], step: StepId) -> bool {
    can_run_for(runtimes, step, None)
}

fn what(done: &Done) -> Option<(Unit, StepId, Key)> {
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

/// Whether the run still has something to wait for.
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

/// Takes note of how one job ended (spec §5, §8).
#[allow(clippy::too_many_arguments)]
fn land(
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

/// A job that ended in a failure which comes back is offered again after the
/// backoff; it is recorded, and given up, when its tries are spent (spec §8).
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

/// The old body of `land`: one job has settled for good.
#[allow(clippy::too_many_arguments)]
fn settled(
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
            relayout(ws, chain, run, plan, owners, owner)?;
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
    let jobs = schedule::chapter_jobs(ws, chain, chapter, owner as u32 + 1, plan.until)?;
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

#[cfg(test)]
mod tests;
