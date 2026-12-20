//! Which jobs a run has, and running them here from packets: the plan and the go (spec §5, §13, §15).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;

use super::{asks, Outcome};
use crate::book::Book;
use crate::contracts::version;
use crate::decl::decl;
use crate::failure::Failure;
use crate::functions::{MapScope, Pool};
use crate::ids::{ChapterId, Unit};
use crate::job;
use crate::keys::{artifact_key, Key};
use crate::origins;
use crate::steps::{hooks, next, StepId};
use crate::workspace::Workspace;

const STATES: [State; 6] = [
    State::Current,
    State::Stale,
    State::Missing,
    State::Waiting,
    State::Failed,
    State::Unavailable,
];

/// Where a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The artifact is there, under the key the step would write now.
    Current,
    /// An artifact is there, under another key.
    Stale,
    /// Nothing is there, and the inputs are.
    Missing,
    /// The inputs are not in the store.
    Waiting,
    /// The step gave up on it, and it waits for an op.
    Failed,
    /// The step cannot run in this build.
    Unavailable,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Current => "current",
            State::Stale => "stale",
            State::Missing => "missing",
            State::Waiting => "waiting",
            State::Failed => "failed",
            State::Unavailable => "unavailable",
        }
    }
}

/// One step of one chapter, as a run sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub unit: Unit,
    /// The chapter's place in reading order, from 1.
    pub ordinal: u32,
    pub step: StepId,
    pub state: State,
    /// The key the step would write under; `None` when its inputs are not there.
    pub key: Option<Key>,
    /// The attempts already recorded for that key.
    pub attempts: u32,
    /// The asks the step may spend.
    pub asks: u32,
    /// Why it failed, when it did.
    pub failure: Option<String>,
}

/// Every job of one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The chapters of the range, in reading order.
    pub chapters: Vec<ChapterId>,
    pub jobs: Vec<Job>,
}

/// What a go run did.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    /// The attempts that ended in an artifact.
    pub ran: usize,
    /// Each chapter that failed, and why. It waits for an op.
    pub failed: Vec<(Unit, Failure)>,
    /// The config failure that stopped the run, and where.
    pub stopped: Option<(Unit, Failure)>,
    /// What `ctx.log` said.
    pub logs: Vec<String>,
    /// How many jobs each worker ran.
    pub workers: BTreeMap<String, usize>,
    /// What asked for the run to stop: `"stop"` for a stop op.
    pub stopped_by: Option<String>,
}

/// Opens a workspace and loads its functions: what a run needs before it
/// offers anything. What does not load names the file or the setting to fix.
pub fn open(root: &Path, origins: &Path, name: &str) -> Result<(Workspace, Pool)> {
    let ws = Workspace::open(root, name)?;
    let origins = origins::select(origins, ws.dir(), name, ws.settings())?;
    let bindings = ws.settings().get("bindings").unwrap_or(&Value::Null);
    let pool = Pool::load(&origins, bindings)?;
    for hook in hooks(StepId::CrawlClean) {
        for function in pool.chain(StepId::CrawlClean, *hook) {
            if function.scope != MapScope::Chapter {
                bail!(
                    "{} has scope {:?}, and crawl.clean runs on a chapter",
                    function.id,
                    function.scope
                );
            }
        }
    }
    Ok((ws, pool))
}

/// The jobs of a run: every step from `crawl.fetch` to `until`, for every
/// chapter of the range, in reading order.
pub fn plan(
    ws: &Workspace,
    pool: &Pool,
    first: Option<ChapterId>,
    last: Option<ChapterId>,
    until: StepId,
) -> Result<Plan> {
    let book: Book = ws
        .get(&Unit::Book, None)?
        .context("the workspace has no Book")?;
    let chapters = range(&book.chapters(), first, last)?;
    let steps = steps(until)?;
    let jobs = chapters
        .iter()
        .enumerate()
        .flat_map(|(at, id)| {
            steps
                .iter()
                .map(move |step| job(ws, pool, &Unit::Chapter { id: *id }, at as u32 + 1, *step))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Plan { chapters, jobs })
}

/// Runs what is missing or stale, chapter by chapter in reading order. A
/// failed chapter stops there and the next one goes on; a config failure
/// stops the run (spec §5).
#[cfg(test)]
pub(crate) fn go(ws: &mut Workspace, pool: &Pool, plan: &Plan) -> Result<Report> {
    crate::fleet::go(ws, pool, plan, None, &crate::fleet::Timing::default())
}

/// Runs one job here, from a packet, the way a worker would (spec §13).
pub(crate) fn run_here(
    ws: &mut Workspace,
    pool: &Pool,
    unit: &Unit,
    step: StepId,
) -> Result<(Outcome, Vec<String>)> {
    let packet = job::packet(ws, pool, pool.origins_root(), unit, step)?;
    let (done, blobs) = {
        let source = job::AtHand::new(ws, pool.origins_root());
        match job::execute(&packet, &source) {
            Ok(found) => found,
            Err(e) => (job::broke(&packet, format!("{e:#}")), Vec::new()),
        }
    };
    job::publish(ws, &packet, &done, &blobs)?;
    Ok((done.outcome, done.logs))
}

/// A plan, and what a run did with it, as the op's output. The steps this
/// build cannot run are counted, not listed.
pub fn output(plan: &Plan, report: Option<&Report>) -> Value {
    let mut counts = Map::new();
    for state in STATES {
        counts.insert(
            state.name().to_owned(),
            json!(plan.jobs.iter().filter(|job| job.state == state).count()),
        );
    }
    let mut out = json!({
        "chapters": plan.chapters.iter().enumerate().map(|(at, id)| json!({
            "ordinal": at + 1,
            "id": id.to_string(),
        })).collect::<Vec<_>>(),
        "jobs": plan.jobs.iter().filter(|job| job.state != State::Unavailable).map(job_output).collect::<Vec<_>>(),
        "counts": counts,
    });
    if let Some(report) = report {
        let object = out.as_object_mut().expect("built as an object");
        object.insert("ran".to_owned(), json!(report.ran));
        object.insert("workers".to_owned(), json!(report.workers));
        object.insert("stopped_by".to_owned(), json!(report.stopped_by));
        object.insert(
            "failed".to_owned(),
            json!(report
                .failed
                .iter()
                .map(|(unit, failure)| json!({
                    "unit": unit.to_string(),
                    "step": failure.blame,
                    "kind": failure.kind,
                    "code": failure.code,
                    "why": failure.why,
                }))
                .collect::<Vec<_>>()),
        );
        object.insert(
            "stopped".to_owned(),
            report
                .stopped
                .as_ref()
                .map_or(Value::Null, |(unit, failure)| {
                    json!({
                        "unit": unit.to_string(),
                        "step": failure.blame,
                        "kind": failure.kind,
                        "code": failure.code,
                        "why": failure.why,
                    })
                }),
        );
        object.insert("log".to_owned(), json!(report.logs));
    }
    out
}

/// One line on what a run holds, or on what it did.
pub fn summary(plan: &Plan, report: Option<&Report>) -> String {
    let chapters = plan.chapters.len();
    let Some(report) = report else {
        let counts = STATES
            .iter()
            .filter_map(|state| {
                let n = plan.jobs.iter().filter(|job| job.state == *state).count();
                (n > 0).then(|| format!("{n} {}", state.name()))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let counts = if counts.is_empty() {
            "no jobs".to_owned()
        } else {
            counts
        };
        return format!(
            "{chapters} chapter{}, {} jobs: {counts}",
            if chapters == 1 { "" } else { "s" },
            plan.jobs.len()
        );
    };
    if report.stopped.is_none() && report.stopped_by.is_some() {
        return format!(
            "stopped by a stop op after {} ran, {} failed",
            report.ran,
            report.failed.len()
        );
    }
    match &report.stopped {
        Some((unit, failure)) => format!("stopped at {} in {unit}: {failure}", failure.blame),
        None => format!(
            "{chapters} chapter{}: {} ran, {} failed",
            if chapters == 1 { "" } else { "s" },
            report.ran,
            report.failed.len()
        ),
    }
}

/// The chapters of the range, in reading order; the whole book when none is named.
fn range(
    chapters: &[ChapterId],
    first: Option<ChapterId>,
    last: Option<ChapterId>,
) -> Result<Vec<ChapterId>> {
    if chapters.is_empty() {
        return Ok(Vec::new());
    }
    let place = |id: ChapterId| {
        chapters
            .iter()
            .position(|chapter| *chapter == id)
            .with_context(|| format!("chapter {id} is not in the book"))
    };
    let from = match first {
        Some(id) => place(id)?,
        None => 0,
    };
    let to = match last {
        Some(id) => place(id)?,
        None => chapters.len() - 1,
    };
    if from > to {
        bail!("the first chapter of a range comes before the last");
    }
    Ok(chapters[from..=to].to_vec())
}

/// The steps a run goes through, from `crawl.fetch` to `until`.
fn steps(until: StepId) -> Result<Vec<StepId>> {
    let mut steps = vec![StepId::CrawlFetch];
    while steps.last() != Some(&until) {
        let after = next(*steps.last().expect("a first step is in"))
            .with_context(|| format!("{until} is not on a chapter's path after crawl.fetch"))?;
        steps.push(after);
    }
    Ok(steps)
}

/// Where one step stands on one chapter.
pub(crate) fn job(
    ws: &Workspace,
    pool: &Pool,
    unit: &Unit,
    ordinal: u32,
    step: StepId,
) -> Result<Job> {
    let row = decl(step);
    let mut job = Job {
        unit: *unit,
        ordinal,
        step,
        state: State::Unavailable,
        key: None,
        attempts: 0,
        asks: asks(ws.settings(), step),
        failure: None,
    };
    let (Some(writes), Some(_)) = (row.writes, row.op) else {
        return Ok(job);
    };
    let mut inputs = Vec::new();
    for read in row.reads {
        match ws.ledger().current(read, unit) {
            Some(record) => inputs.push(record.key),
            None => {
                job.state = State::Waiting;
                return Ok(job);
            }
        }
    }
    let key = artifact_key(
        writes,
        version(writes).map_err(anyhow::Error::msg)?[0],
        &inputs,
        pool.implementation(step, row.version),
        None,
    );
    let latest = ws.ledger().latest(writes, unit, Some(step));
    job.key = Some(key);
    job.attempts = ws.ledger().attempts(writes, unit, step, &key);
    if latest.is_some_and(|record| record.key == key) {
        job.state = State::Current;
    } else if let Some(failure) = ws.ledger().failed(unit, step, &key) {
        job.state = State::Failed;
        job.failure = Some(failure.to_string());
    } else if latest.is_some() {
        job.state = State::Stale;
    } else {
        job.state = State::Missing;
    }
    Ok(job)
}

fn job_output(job: &Job) -> Value {
    let mut out = Map::new();
    out.insert("ordinal".to_owned(), json!(job.ordinal));
    out.insert("unit".to_owned(), json!(job.unit.to_string()));
    out.insert("step".to_owned(), json!(job.step));
    out.insert("state".to_owned(), json!(job.state));
    if let Some(key) = job.key {
        out.insert("key".to_owned(), json!(key));
    }
    out.insert("attempts".to_owned(), json!(job.attempts));
    out.insert("asks".to_owned(), json!(job.asks));
    if let Some(failure) = &job.failure {
        out.insert("failure".to_owned(), json!(failure));
    }
    Value::Object(out)
}
