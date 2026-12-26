//! Which jobs a run has, and running them here from packets: the plan and the go (spec §5, §13, §15).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;

use super::{asks, Outcome};
use crate::book::Book;
use crate::chain::Chain;
use crate::decl::decl;
use crate::failure::Failure;
use crate::ids::{ChapterId, PartId, Unit};
use crate::keys::Key;
use crate::parts;
use crate::runner::{lay, record_current, Laying};
use crate::script::MapScope;
use crate::steps::{hooks, next, StepId};
use crate::workspace::Workspace;

const STATES: [State; 7] = [
    State::Current,
    State::Stale,
    State::Missing,
    State::Waiting,
    State::Failed,
    State::Unavailable,
    State::Skipped,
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
    /// The step does not apply on this unit.
    Skipped,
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
            State::Skipped => "skipped",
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
    /// The range as it was named, and where the run stops, so the chapters
    /// can be laid again once the tree was read.
    pub first: Option<String>,
    pub last: Option<String>,
    pub until: StepId,
    /// The chapters of the range, in reading order; empty until the tree is read.
    pub chapters: Vec<ChapterId>,
    pub jobs: Vec<Job>,
    /// The book's own job, `crawl.discover`: `None` when this build cannot run it.
    pub outline: Option<Job>,
    /// The book's cast job, `render.cast`: `None` without an engine.
    pub cast: Option<Job>,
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
#[cfg(test)]
pub fn open(root: &Path, library: &Path, name: &str) -> Result<(Workspace, Chain)> {
    open_in(root, library, &root.join("origins"), name)
}

/// Opens a workspace with its model origins under `origins`.
pub fn open_in(
    root: &Path,
    library: &Path,
    origins: &Path,
    name: &str,
) -> Result<(Workspace, Chain)> {
    open_with_models(root, library, origins, name, crate::chain::LoadModels::ALL)
}

/// Opens a job workspace, loading only the model origins the step declares.
pub(crate) fn open_for_step(
    root: &Path,
    library: &Path,
    name: &str,
    step: StepId,
) -> Result<(Workspace, Chain)> {
    let needs = decl(step).origins;
    let models = crate::chain::LoadModels {
        llm: crate::steps::kind(step) == crate::steps::Kind::Model,
        engine: needs.contains(&crate::decl::OriginNeed::Engine),
        voices: needs.contains(&crate::decl::OriginNeed::Voices),
    };
    open_with_models(root, library, &root.join("origins"), name, models)
}

/// Opens a standalone workspace directory with its model origins and library.
pub fn open_dir(ws_dir: &Path, library: &Path, origins: &Path) -> Result<(Workspace, Chain)> {
    let ws = Workspace::open_dir(ws_dir)?;
    open_workspace_chain(ws, library, origins, crate::chain::LoadModels::ALL)
}

fn open_with_models(
    root: &Path,
    library: &Path,
    origins: &Path,
    name: &str,
    models: crate::chain::LoadModels,
) -> Result<(Workspace, Chain)> {
    let ws = Workspace::open(root, name)?;
    open_workspace_chain(ws, library, origins, models)
}

fn open_workspace_chain(
    ws: Workspace,
    library: &Path,
    origins: &Path,
    models: crate::chain::LoadModels,
) -> Result<(Workspace, Chain)> {
    let crawler = ws
        .settings()
        .get("crawl.crawler")
        .and_then(Value::as_str)
        .unwrap_or("");
    let recipe = ws.settings().get("scripts").cloned().unwrap_or(Value::Null);
    let bindings = ws
        .settings()
        .get("bindings")
        .cloned()
        .unwrap_or(Value::Null);
    let library = crate::library::Library::open(library);
    let chain = Chain::resolve_with_models(
        &library,
        origins,
        ws.dir(),
        Some(crawler),
        &recipe,
        &bindings,
        models,
    )?;
    for hook in hooks(StepId::CrawlClean) {
        for function in chain.chain_at(StepId::CrawlClean, *hook) {
            if function.scope != MapScope::Chapter {
                bail!(
                    "{} has scope {:?}, and crawl.clean runs on a chapter",
                    function.id,
                    function.scope
                );
            }
        }
    }
    Ok((ws, chain))
}

/// The jobs of a run: `crawl.discover` on the book when the tree is missing
/// or stale, then every step from `crawl.fetch` to `until` for every chapter
/// of the range, in reading order (spec §5).
pub fn plan(
    ws: &Workspace,
    chain: &Chain,
    first: Option<&str>,
    last: Option<&str>,
    until: StepId,
) -> Result<Plan> {
    let outline = outline(ws, chain);
    let cast = cast_job(ws, chain);
    let unread = outline
        .as_ref()
        .is_some_and(|job| job.state == State::Missing);
    // The tree is about to change, so naming chapters now would name the old ones.
    let (chapters, jobs) = if unread {
        (Vec::new(), Vec::new())
    } else {
        chapters(ws, chain, first, last, until)?
    };
    Ok(Plan {
        first: first.map(str::to_owned),
        last: last.map(str::to_owned),
        until,
        chapters,
        jobs,
        outline,
        cast,
    })
}

/// `crawl.discover` on the book; `None` when this build cannot run it.
fn outline(ws: &Workspace, chain: &Chain) -> Option<Job> {
    let job = job(ws, chain, &Unit::Book, 0, StepId::CrawlDiscover).ok()?;
    (job.state != State::Unavailable).then_some(job)
}

/// `render.cast` on the book; `None` without an engine.
pub(crate) fn cast_job(ws: &Workspace, chain: &Chain) -> Option<Job> {
    let job = job(ws, chain, &Unit::Book, 0, StepId::RenderCast).ok()?;
    (job.state != State::Unavailable).then_some(job)
}

/// The chapters of the range and their jobs, as the tree stands now.
pub(crate) fn chapters(
    ws: &Workspace,
    chain: &Chain,
    first: Option<&str>,
    last: Option<&str>,
    until: StepId,
) -> Result<(Vec<ChapterId>, Vec<Job>)> {
    let book: Book = ws.tree()?;
    let chapters = range(ws, &book, first, last)?;
    let mut jobs = Vec::new();
    for (at, id) in chapters.iter().enumerate() {
        jobs.extend(chapter_jobs(ws, chain, *id, at as u32 + 1, until)?);
    }
    Ok((chapters, jobs))
}

/// One chapter's jobs in chain order; a part job is listed per part once
/// its chapter has prepared parts, else as one waiting placeholder.
pub(crate) fn chapter_jobs(
    ws: &Workspace,
    chain: &Chain,
    chapter: ChapterId,
    ordinal: u32,
    until: StepId,
) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    for step in steps(until)? {
        if decl(step).take_job {
            let takes = crate::lines::known_takes(ws, chapter);
            if takes.is_empty() {
                jobs.push(Job {
                    unit: Unit::Chapter { id: chapter },
                    ordinal,
                    step,
                    state: if chain.engine().is_some() {
                        State::Waiting
                    } else {
                        State::Unavailable
                    },
                    key: None,
                    attempts: 0,
                    asks: asks(ws.settings(), step),
                    failure: None,
                });
            } else {
                for id in takes {
                    jobs.push(job(ws, chain, &Unit::Take { id }, ordinal, step)?);
                }
            }
        } else if decl(step).part_job {
            let current = parts::current_parts(ws, chain, chapter);
            match current.all().filter(|ids| !ids.is_empty()) {
                Some(ids) => {
                    for id in ids {
                        jobs.push(job(ws, chain, &Unit::Part { id: *id }, ordinal, step)?);
                    }
                }
                None => jobs.push(Job {
                    unit: Unit::Chapter { id: chapter },
                    ordinal,
                    step,
                    state: if chain.provider().is_some() {
                        State::Waiting
                    } else {
                        State::Unavailable
                    },
                    key: None,
                    attempts: 0,
                    asks: asks(ws.settings(), step),
                    failure: None,
                }),
            }
        } else {
            jobs.push(job(
                ws,
                chain,
                &Unit::Chapter { id: chapter },
                ordinal,
                step,
            )?);
        }
    }
    Ok(jobs)
}

/// Runs what is missing or stale, chapter by chapter in reading order. A
/// failed chapter stops there and the next one goes on; a config failure
/// stops the run (spec §5).
#[cfg(test)]
pub(crate) fn go(ws: &mut Workspace, chain: &Chain, plan: &Plan) -> Result<Report> {
    crate::fleet::go(ws, chain, plan, None, &crate::fleet::Timing::default(), false)
}

/// Runs one job directly in-place on the local workspace and chain.
pub(crate) fn run_here(
    ws: &mut Workspace,
    chain: &Chain,
    unit: &Unit,
    step: StepId,
) -> Result<(Outcome, Vec<String>, Key)> {
    let key = match lay(ws, chain, unit, step)? {
        Laying::Ready(laid) => laid.key,
        Laying::Waiting => bail!("{step} on {unit} waits for what it reads"),
        Laying::Unavailable => bail!("{step} cannot run in this build on {unit}"),
        Laying::Skipped(why) => bail!("{step} does not apply on {unit}: {why}"),
    };
    let (outcome, logs) = {
        let mut runner = crate::runner::Runner::new(ws, chain)?;
        let outcome = runner.run(step, unit)?;
        (outcome, runner.logs_out())
    };
    if step == StepId::MergeMix && matches!(outcome, Outcome::Next) {
        if let Some(record) = ws.ledger().current("ChapterAudio", unit) {
            let audio: crate::contracts::ChapterAudio = ws.store().get_json(&record.hash)?;
            let bytes = ws
                .store()
                .get(crate::store::BlobKind::Audio, &audio.audio.hash)?;
            crate::mix::write_output(ws, audio.chapter, &bytes)?;
        }
    }
    Ok((outcome, logs, key))
}

/// A plan, and what a run did with it, as the op's output. The steps this
/// build cannot run are counted, not listed.
pub fn output(plan: &Plan, report: Option<&Report>) -> Value {
    let mut counts = Map::new();
    for state in STATES {
        if state == State::Skipped {
            continue;
        }
        counts.insert(
            state.name().to_owned(),
            json!(plan.jobs.iter().filter(|job| job.state == state).count()),
        );
    }
    let skipped = plan
        .jobs
        .iter()
        .filter(|job| job.state == State::Skipped)
        .count();
    if skipped > 0 {
        counts.insert("skipped".to_owned(), json!(skipped));
    }
    let mut out = json!({
        "chapters": plan.chapters.iter().enumerate().map(|(at, id)| json!({
            "ordinal": at + 1,
            "id": id.to_string(),
        })).collect::<Vec<_>>(),
        "jobs": plan.jobs.iter().filter(|job| job.state != State::Unavailable).map(job_output).collect::<Vec<_>>(),
        "counts": counts,
    });
    if let Some(outline) = &plan.outline {
        out.as_object_mut()
            .expect("built as an object")
            .insert("outline".to_owned(), job_output(outline));
    }
    if let Some(cast) = &plan.cast {
        out.as_object_mut()
            .expect("built as an object")
            .insert("cast".to_owned(), job_output(cast));
    }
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
    match report {
        None => {
            if let Some(job) = plan
                .outline
                .as_ref()
                .filter(|job| job.state != State::Current)
            {
                return format!(
                    "crawl.discover on the book is {}; its chapters are unknown until it runs",
                    job.state.name()
                );
            }
            let counts = STATES
                .iter()
                .filter(|state| **state != State::Skipped)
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
            let skipped = plan
                .jobs
                .iter()
                .filter(|job| job.state == State::Skipped)
                .count();
            let tail = if skipped > 0 {
                format!("; {skipped} skipped")
            } else {
                String::new()
            };
            let cast = plan
                .cast
                .as_ref()
                .map(|job| format!("; cast {}", job.state.name()))
                .unwrap_or_default();
            format!(
                "{chapters} chapter{}, {} jobs: {counts}{tail}{cast}",
                if chapters == 1 { "" } else { "s" },
                plan.jobs.len() - skipped
            )
        }
        // The book's own job stopped the run before a chapter was planned.
        Some(report)
            if report
                .stopped
                .as_ref()
                .is_some_and(|(unit, _)| *unit == Unit::Book) =>
        {
            let (_, failure) = report.stopped.as_ref().expect("checked above");
            format!("stopped at {} in the book: {failure}", failure.blame)
        }
        Some(report) => {
            if let Some((_, failure)) = report.failed.iter().find(|(unit, _)| *unit == Unit::Book) {
                return format!("crawl.discover on the book failed: {failure}");
            }
            if report.stopped.is_none() && report.stopped_by.is_some() {
                return format!(
                    "stopped by a stop op after {} ran, {} failed",
                    report.ran,
                    report.failed.len()
                );
            }
            match &report.stopped {
                Some((unit, failure)) => {
                    format!("stopped at {} in {unit}: {failure}", failure.blame)
                }
                None => format!(
                    "{chapters} chapter{}: {} ran, {} failed",
                    if chapters == 1 { "" } else { "s" },
                    report.ran,
                    report.failed.len()
                ),
            }
        }
    }
}

/// The chapters of the range, in reading order; the whole book when none is
/// named. A chapter is named by its id or by its 1-based place.
fn range(
    ws: &Workspace,
    book: &Book,
    first: Option<&str>,
    last: Option<&str>,
) -> Result<Vec<ChapterId>> {
    let all = book.chapters();
    if all.is_empty() {
        // A named chapter is still checked against the empty book.
        if let Some(text) = first.or(last) {
            ws.chapter(text)
                .with_context(|| format!("chapter {text} is not in the book"))?;
        }
        return Ok(Vec::new());
    }
    let place = |text: &str| {
        let id = ws
            .chapter(text)
            .with_context(|| format!("chapter {text} is not in the book"))?;
        all.iter()
            .position(|chapter| *chapter == id)
            .with_context(|| format!("chapter {text} is not in the book"))
    };
    let from = match first {
        Some(text) => place(text)?,
        None => 0,
    };
    let to = match last {
        Some(text) => place(text)?,
        None => all.len() - 1,
    };
    if from > to {
        bail!("the first chapter of a range comes before the last");
    }
    Ok(all[from..=to].to_vec())
}

/// The steps a run goes through: none when it stops at the tree, else from
/// `crawl.fetch` to `until`.
fn steps(until: StepId) -> Result<Vec<StepId>> {
    if until == StepId::CrawlDiscover {
        return Ok(Vec::new());
    }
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
    chain: &Chain,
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
    let laid = match lay(ws, chain, unit, step)? {
        Laying::Ready(laid) => laid,
        Laying::Unavailable => return Ok(job),
        Laying::Waiting => {
            job.state = State::Waiting;
            return Ok(job);
        }
        Laying::Skipped(_) => {
            job.state = State::Skipped;
            job.asks = 0;
            return Ok(job);
        }
    };
    let key = laid.key;
    let writes = row.writes.expect("a step that lays writes a contract");
    job.key = Some(key);
    if step == StepId::RenderLines {
        let Unit::Chapter { id: chapter } = *unit else {
            bail!("{step} runs on a chapter")
        };
        let title = laid
            .input
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("");
        let planned = laid.inputs.first().copied().and_then(|script_key| {
            crate::lines::plan_takes(
                ws,
                chain,
                chapter,
                script_key,
                title,
                &laid.input,
                laid.implementation,
            )
            .ok()
        });
        if let Some(planned) = &planned {
            job.attempts = crate::lines::attempts_spent(ws, planned);
            if crate::lines::takes_current(ws, planned) {
                job.state = State::Current;
                return Ok(job);
            }
        }
        if let Some(failure) = ws.ledger().failed(unit, step, &key) {
            job.state = State::Failed;
            job.failure = Some(failure.to_string());
        } else if planned.as_ref().is_some_and(|planned| {
            planned
                .iter()
                .any(|take| ws.ledger().latest(writes, &take.unit, Some(step)).is_some())
        }) {
            job.state = State::Stale;
        } else {
            job.state = State::Missing;
        }
        return Ok(job);
    }
    if step == StepId::RenderSound {
        let Unit::Chapter { id: chapter } = *unit else {
            bail!("{step} runs on a chapter")
        };
        let count = super::sound::cue_count(&laid.input)?;
        let records: Vec<_> = (1..=count)
            .map(|cue| {
                ws.ledger().latest(
                    writes,
                    &crate::sounds::take_unit(chapter, cue as u32),
                    Some(step),
                )
            })
            .collect();
        job.attempts = records
            .iter()
            .filter_map(|record| *record)
            .map(|record| record.attempt)
            .max()
            .unwrap_or(0);
        if count == 0
            || records
                .iter()
                .all(|record| record.is_some_and(|record| record_current(ws, step, record, &laid)))
        {
            job.state = State::Current;
        } else if let Some(failure) = ws.ledger().failed(unit, step, &key) {
            job.state = State::Failed;
            job.failure = Some(failure.to_string());
        } else if records.iter().any(|record| record.is_some()) {
            job.state = State::Stale;
        } else {
            job.state = State::Missing;
        }
        return Ok(job);
    }
    if step == StepId::MergeMix {
        let audio = ws.ledger().latest("ChapterAudio", unit, Some(step));
        let sheet = ws.ledger().latest("CueSheet", unit, Some(step));
        job.attempts = ws.ledger().attempts("ChapterAudio", unit, step, &key);
        if audio.is_some_and(|record| record_current(ws, step, record, &laid))
            && sheet.is_some_and(|record| record_current(ws, step, record, &laid))
        {
            job.state = State::Current;
        } else if let Some(failure) = ws.ledger().failed(unit, step, &key) {
            job.state = State::Failed;
            job.failure = Some(failure.to_string());
        } else if audio.is_some() || sheet.is_some() {
            job.state = State::Stale;
        } else {
            job.state = State::Missing;
        }
        return Ok(job);
    }
    if row.writes_parts {
        let Unit::Chapter { id: chapter } = *unit else {
            bail!("{step} runs on a chapter")
        };
        let count = laid.part_count.unwrap_or(0);
        let records: Vec<_> = (1..=count)
            .map(|index| {
                ws.ledger().latest(
                    writes,
                    &Unit::Part {
                        id: PartId {
                            chapter,
                            index: index as u16,
                        },
                    },
                    Some(step),
                )
            })
            .collect();
        job.attempts = records
            .iter()
            .filter_map(|record| *record)
            .map(|record| record.attempt)
            .max()
            .unwrap_or(0);
        if count == 0
            || records
                .iter()
                .all(|record| record.is_some_and(|record| record_current(ws, step, record, &laid)))
        {
            job.state = State::Current;
        } else if let Some(failure) = ws.ledger().failed(unit, step, &key) {
            job.state = State::Failed;
            job.failure = Some(failure.to_string());
        } else if records.iter().any(|record| record.is_some()) {
            job.state = State::Stale;
        } else {
            job.state = State::Missing;
        }
        return Ok(job);
    }
    let latest = ws.ledger().latest(writes, unit, Some(step));
    job.attempts = ws.ledger().attempts(writes, unit, step, &key);
    if latest.is_some_and(|record| record_current(ws, step, record, &laid))
        || (step == StepId::RenderSpeak && crate::speak::pinned_matches(ws, unit))
    {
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
