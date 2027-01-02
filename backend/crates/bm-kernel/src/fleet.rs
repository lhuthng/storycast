//! The conductor's side of workers: the listener, the lease, and a run that
//! hands jobs to the workers that can run them (spec §13, §14).

mod run_loop;

use run_loop::{run_loop, what};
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

/// Events emitted by a running scheduler for live UI/SSE streaming.
#[derive(Debug, Clone)]
pub enum FleetEvent {
    #[allow(dead_code)]
    Started {
        worker: String,
        unit: Unit,
        step: StepId,
    },
    Ok {
        worker: String,
        unit: Unit,
        step: StepId,
        took_secs: f32,
    },
    Jump {
        worker: String,
        unit: Unit,
        step: StepId,
        to: StepId,
        took_secs: f32,
    },
    Fail {
        worker: String,
        unit: Unit,
        step: StepId,
        code: String,
        why: String,
        fatal: bool,
    },
    /// A started lease was dropped, cancelled, or lost without Ok/Jump/Fail.
    Released {
        worker: String,
        unit: Unit,
        step: StepId,
    },
    Quarantined {
        worker: String,
        step: StepId,
        code: String,
        why: String,
    },
    Health,
}

impl Fleet {
    pub(super) fn update_health(&mut self, events: &[LogKind]) {
        let changed = self
            .health
            .write()
            .map(|mut health| health.apply_events(events))
            .unwrap_or(false);
        if changed {
            self.emit(FleetEvent::Health);
        }
    }

    pub(super) fn refresh_chain_health(&self, chain: &Chain) {
        let snapshot = self
            .health
            .read()
            .map(|health| health.snapshot(chain.providers()))
            .unwrap_or_default();
        if let Ok(value) = serde_json::to_value(snapshot) {
            let _ = chain.set_route_health(value);
        }
    }
}

/// Worker events forwarded into `go_with_bridge` by `control::FleetBridge`.
pub enum BridgeWorkerEvent {
    Joined {
        worker_id: String,
        alias: String,
        runtimes: Vec<String>,
        max_jobs: Option<u16>,
        prefer: Vec<Tier>,
        priority_chain: Vec<String>,
        disabled_steps: Vec<String>,
        outbound: Sender<Vec<u8>>,
    },
    Answer {
        worker_id: String,
        want: Vec<String>,
    },
    Beat {
        worker_id: String,
    },
    Cancelled {
        worker_id: String,
        job: u64,
    },
    Capabilities {
        worker_id: String,
        runtimes: Vec<String>,
        capabilities: Vec<String>,
    },
    Result {
        worker_id: String,
        job: u64,
        result: std::result::Result<(Done, Vec<Carried>), String>,
    },
    Gone {
        worker_id: String,
        why: String,
    },
    Policy {
        worker_id: String,
        priority_chain: Option<Vec<String>>,
        disabled_steps: Option<Vec<String>>,
        max_jobs: Option<u16>,
        draining: Option<bool>,
    },
}

/// A live retry asked of a running pipeline. The run thread applies it.
pub struct RetryRequest {
    pub chapters: Vec<String>,
    pub reply: mpsc::Sender<std::result::Result<RetryApplied, String>>,
    /// When set, redo this take and its chapter mix instead of retrying a failure.
    pub retake: Option<crate::ids::TakeId>,
    /// When set, redo from this explicit step instead of the latest failure.
    pub from: Option<StepId>,
    /// When false (batch retry), skip chapters that already have no failure to retry.
    pub only_named: bool,
}

/// What a live retry cleared.
#[derive(Debug, Clone)]
pub struct RetryApplied {
    pub from: String,
    pub cleared: usize,
    pub waits_for_inputs: bool,
}

/// Cooperative pause/stop flags and live event hook for a bridge-backed run.
pub struct RunControls {
    pub pause: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub retry: Option<mpsc::Receiver<RetryRequest>>,
    pub on_event: Option<Box<dyn FnMut(FleetEvent) + Send>>,
    pub health: Option<Arc<std::sync::RwLock<crate::health::ModelHealth>>>,
}

impl Default for RunControls {
    fn default() -> Self {
        Self {
            pause: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(false)),
            retry: None,
            on_event: None,
            health: None,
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
    /// One revocable waiting slot held by the conductor for anti-starvation.
    reserved: Option<usize>,
    /// Offer job id currently in Need/Want/blob sync on this stream.
    syncing: Option<u64>,
    stream: Outbound,
    /// When it last said anything.
    beat: Instant,
    /// It lost a lease by falling silent: offered nothing until it beats.
    quiet: bool,
    /// User asked to drain: offered no new jobs while in-flight jobs finish.
    draining: bool,
    /// The jobs it ran to a published result.
    taken: usize,
    /// Consecutive worker-local driver failures per step.
    consecutive_driver_fails: BTreeMap<StepId, u32>,
    /// Steps this worker is auto-quarantined from after repeated driver failures.
    quarantined_steps: BTreeSet<StepId>,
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
    /// Rate-limited waits already taken beyond the normal offer tries.
    rate_waits: u32,
    /// Nothing is done for the job before this.
    not_before: Option<Instant>,
    /// Workers that failed this job locally, hard-excluded from it.
    failed_workers: BTreeSet<usize>,
    /// Currently leased to a worker.
    in_flight: bool,
    done: bool,
    /// Outside the plan the run started with; skipped unless a jump wakes it.
    excluded: bool,
}

#[derive(Clone, Copy)]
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
    /// Set when an upstream digest/bible step finishes so `render.cast` is re-checked once.
    cast_dirty: bool,
    /// Set when a chapter was mixed so the crawl-ahead gate is re-applied.
    refresh: bool,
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
    /// The conductor's own blobs, for the pushes.
    source: job::AtHand,
    /// The last job number handed out.
    job: u64,
    /// `conductor.json`, while the run wrote it.
    conductor_file: Option<PathBuf>,
    /// The TTS engine name the workspace uses, for `render.speak` matching.
    speak_engine: Option<String>,
    /// Optional precision tier pinned by `settings.speak.precision`.
    speak_precision: Option<String>,
    /// Optional observer for live UI/SSE streaming.
    observer: Option<Box<dyn FnMut(FleetEvent) + Send>>,
    /// Shared model-provider health flags.
    health: Arc<std::sync::RwLock<crate::health::ModelHealth>>,
}

/// What the conductor answers a hello with.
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
            None => Verdict::Refused("conductor is a dev build; run bm worker provision".to_owned()),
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
/// Runs the outline pre-pass if due and refreshes `plan`. Returns `Some(report)`
/// when the outline pass failed and the run must stop immediately.
fn prepare_outline(
    ws: &mut Workspace,
    chain: &Chain,
    plan: &mut Plan,
    report: &mut Report,
    timing: &Timing,
    stale: bool,
) -> Result<bool> {
    if !plan.outline.as_ref().is_some_and(|job| {
        job.state != State::Current && (job.state != State::Stale || stale)
    }) {
        return Ok(false);
    }
    match outline::read(ws, chain, timing)? {
        outline::Read::Done(logs) => {
            report.ran += 1;
            report.logs.extend(logs);
        }
        outline::Read::Failed(unit, failure) if failure.stops_the_run() => {
            report.stopped = Some((unit, failure));
            return Ok(true);
        }
        outline::Read::Failed(unit, failure) => {
            report.failed.push((unit, failure));
            return Ok(true);
        }
    }
    schedule::fill_chapters(ws, chain, plan)?;
    Ok(false)
}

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
    if prepare_outline(ws, chain, &mut plan, &mut report, timing, stale)? {
        return Ok(report);
    }
    let source = job::AtHand::with_origins(ws, chain.library_root(), chain.origins_root());
    let mut fleet = Fleet::open(ws, listen, source)?;
    fleet.speak_engine = chain.engine().map(|engine| engine.name.clone());
    fleet.speak_precision = read_speak_precision(ws);
    run_loop(
        ws,
        chain,
        plan,
        &mut fleet,
        report,
        listen.map(|l| l.wait),
        timing,
        stale,
        None,
        None,
        false,
    )
}

#[cfg(test)]
pub fn go_with_controls(
    ws: &mut Workspace,
    chain: &Chain,
    plan: &Plan,
    timing: &Timing,
    stale: bool,
    controls: RunControls,
) -> Result<Report> {
    let mut plan = plan.clone();
    let mut report = Report::default();
    if prepare_outline(ws, chain, &mut plan, &mut report, timing, stale)? {
        return Ok(report);
    }
    let source = job::AtHand::with_origins(ws, chain.library_root(), chain.origins_root());
    let mut fleet = Fleet::open(ws, None, source)?;
    fleet.speak_engine = chain.engine().map(|engine| engine.name.clone());
    fleet.speak_precision = read_speak_precision(ws);
    run_loop(
        ws,
        chain,
        plan,
        &mut fleet,
        report,
        None,
        timing,
        stale,
        None,
        Some(controls),
        false,
    )
}

/// Runs what is due using workers already connected to `control::FleetBridge`,
/// keeping their TLS sessions alive when the run finishes or stops.
#[allow(clippy::too_many_arguments)]
pub fn go_with_bridge(
    ws: &mut Workspace,
    chain: &Chain,
    plan: &Plan,
    timing: &Timing,
    stale: bool,
    initial_workers: Vec<BridgeWorkerEvent>,
    bridge_rx: mpsc::Receiver<BridgeWorkerEvent>,
    mut controls: RunControls,
) -> Result<Report> {
    let mut plan = plan.clone();
    let mut report = Report::default();
    if prepare_outline(ws, chain, &mut plan, &mut report, timing, stale)? {
        return Ok(report);
    }
    let source = job::AtHand::with_origins(ws, chain.library_root(), chain.origins_root());
    let mut fleet = Fleet::open(ws, None, source)?;
    fleet.speak_engine = chain.engine().map(|engine| engine.name.clone());
    fleet.speak_precision = read_speak_precision(ws);
    fleet.observer = controls.on_event.take();
    if let Some(health) = controls.health.clone() {
        fleet.health = health;
    }

    let mut bridge_state = BridgeState::default();
    for ev in initial_workers {
        bridge_state.register(&mut fleet, ev);
    }

    run_loop(
        ws,
        chain,
        plan,
        &mut fleet,
        report,
        Some(Duration::from_secs(2)),
        timing,
        stale,
        Some((bridge_rx, bridge_state)),
        Some(controls),
        true,
    )
}

#[derive(Default)]
struct BridgeState {
    next_id: usize,
    id_map: BTreeMap<String, usize>,
}

impl BridgeState {
    fn register(&mut self, fleet: &mut Fleet, ev: BridgeWorkerEvent) -> Option<Incoming> {
        match ev {
            BridgeWorkerEvent::Joined {
                worker_id,
                alias,
                runtimes,
                max_jobs,
                prefer,
                priority_chain,
                disabled_steps,
                outbound,
            } => {
                let id = *self.id_map.entry(worker_id.clone()).or_insert_with(|| {
                    self.next_id += 1;
                    self.next_id
                });
                fleet.remotes.retain(|r| r.id != id);
                fleet.remotes.push(Remote {
                    id,
                    worker_id,
                    name: alias,
                    runtimes,
                    weights: Weights::default().normalized(max_jobs),
                    prefer,
                    priority_chain,
                    disabled_steps,
                    reserved: None,
                    syncing: None,
                    stream: Outbound(outbound),
                    beat: Instant::now(),
                    quiet: false,
                    draining: false,
                    taken: 0,
                    consecutive_driver_fails: BTreeMap::new(),
                    quarantined_steps: BTreeSet::new(),
                });
                None
            }
            BridgeWorkerEvent::Answer { worker_id, want } => {
                self.id_map
                    .get(&worker_id)
                    .map(|&id| Incoming::Answer { id, want })
            }
            BridgeWorkerEvent::Beat { worker_id } => {
                self.id_map.get(&worker_id).map(|&id| Incoming::Beat { id })
            }
            BridgeWorkerEvent::Cancelled { worker_id, job } => self
                .id_map
                .get(&worker_id)
                .map(|&id| Incoming::Cancelled { id, job }),
            BridgeWorkerEvent::Capabilities {
                worker_id,
                runtimes,
                capabilities,
            } => self.id_map.get(&worker_id).map(|&id| Incoming::Capabilities {
                id,
                runtimes,
                capabilities,
            }),
            BridgeWorkerEvent::Result {
                worker_id,
                job,
                result,
            } => self
                .id_map
                .get(&worker_id)
                .map(|&id| Incoming::Result { id, job, result }),
            BridgeWorkerEvent::Gone { worker_id, why } => self
                .id_map
                .remove(&worker_id)
                .map(|id| Incoming::Gone { id, why }),
            BridgeWorkerEvent::Policy {
                worker_id,
                priority_chain,
                disabled_steps,
                max_jobs,
                draining,
            } => {
                if let Some(&id) = self.id_map.get(&worker_id) {
                    if let Some(remote) = fleet.remotes.iter_mut().find(|r| r.id == id) {
                        if let Some(order) = priority_chain {
                            remote.priority_chain = order;
                        }
                        if let Some(disabled) = disabled_steps {
                            remote.disabled_steps = disabled;
                        }
                        if let Some(mj) = max_jobs {
                            remote.weights = Weights::default().normalized(Some(mj));
                        }
                        if let Some(d) = draining {
                            remote.draining = d;
                        }
                    }
                }
                None
            }
        }
    }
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
    let path = root.join("conductor.json");
    let text = fs::read_to_string(&path)
        .with_context(|| format!("no conductor is listening under {}", root.display()))?;
    let info: Value = serde_json::from_str(&text)?;
    let address = info
        .get("address")
        .and_then(Value::as_str)
        .context("conductor.json names an address")?;
    let pin = info
        .get("tls_pin")
        .and_then(Value::as_str)
        .context("conductor.json names a tls_pin")?;
    let address = match address.strip_prefix("0.0.0.0:") {
        Some(rest) => format!("127.0.0.1:{rest}"),
        None => address.to_owned(),
    };
    let tcp = TcpStream::connect(&address)
        .with_context(|| format!("connecting to the conductor at {address}"))?;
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
        message => bail!("the conductor answered {message:?} where a stop was expected"),
    }
}

fn read_speak_precision(ws: &Workspace) -> Option<String> {
    ws.settings()
        .get("speak")
        .and_then(|v| v.get("precision"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "default")
        .map(str::to_owned)
}

/// The capabilities a step needs. Most steps (including in-process `merge.mix`)
/// need none; `render.speak` needs the workspace's TTS engine.
pub fn requirements(step: StepId, engine: Option<&str>) -> Vec<String> {
    requirements_for_precision(step, engine, None)
}

/// Capabilities a step needs, optionally pinning `render.speak` to a precision tier.
pub fn requirements_for_precision(
    step: StepId,
    engine: Option<&str>,
    precision: Option<&str>,
) -> Vec<String> {
    match step {
        StepId::RenderSpeak => vec![match engine.filter(|name| !name.is_empty()) {
            Some(name) => match precision.map(str::trim).filter(|p| !p.is_empty() && *p != "default") {
                Some(prec) => format!("tts:{name}@{prec}"),
                None => format!("tts:{name}"),
            },
            None => "tts:".to_owned(),
        }],
        _ => Vec::new(),
    }
}

/// Whether a worker with these runtimes and capabilities can run the step.
#[allow(dead_code)]
pub fn can_run_for(runtimes: &[String], step: StepId, engine: Option<&str>) -> bool {
    can_run_for_precision(runtimes, step, engine, None)
}

/// Whether a worker can run the step for a given precision tier.
pub fn can_run_for_precision(
    runtimes: &[String],
    step: StepId,
    engine: Option<&str>,
    precision: Option<&str>,
) -> bool {
    requirements_for_precision(step, engine, precision)
        .iter()
        .all(|need| {
            runtimes.iter().any(|runtime| {
                runtime == need || (need == "tts:" && runtime.starts_with("tts:"))
            })
        })
}

/// Whether a failure is one that came from the worker itself rather than the job.
fn is_worker_local(failure: &Failure) -> bool {
    matches!(
        failure.kind,
        FailureKind::Transport | FailureKind::Capability | FailureKind::Resource
    ) || matches!(
        failure.code.as_str(),
        "worker_error" | "lease_expired" | "worker_gone" | "past_cap"
    )
}

/// Whether a worker-local failure counts toward auto-quarantining a step.
fn raises_quarantine(failure: &Failure) -> bool {
    matches!(failure.kind, FailureKind::Capability | FailureKind::Resource)
        || failure.code == "worker_error"
}

/// Whether a step needs any capability at all.
fn needs_worker(step: StepId, engine: Option<&str>) -> bool {
    !requirements(step, engine).is_empty()
}

/// `can_run_for` without a known engine; `render.speak` accepts any `tts:`.
#[cfg(test)]
pub fn can_run(runtimes: &[String], step: StepId) -> bool {
    can_run_for(runtimes, step, None)
}

#[cfg(test)]
mod tests;
