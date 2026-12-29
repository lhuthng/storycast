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

mod range;
mod report;
#[cfg(test)]
mod tests;

pub use report::{output, summary};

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
    /// The first chapter's 1-based reading-order ordinal; 0 when there are none.
    pub first_ordinal: u32,
    pub jobs: Vec<Job>,
    /// The book's own job, `crawl.discover`: `None` when this build cannot run it.
    pub outline: Option<Job>,
    /// The book's cast job, `render.cast`: `None` without an engine.
    pub cast: Option<Job>,
    /// One chapter was named explicitly for a retry, bypassing crawl-ahead.
    pub retry: bool,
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
    /// Why the run stopped with work still blocked, when it did.
    pub blocked: Option<String>,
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
    open_dir_with_models(ws_dir, library, origins, crate::chain::LoadModels::ALL)
}

/// Resolves the script chain for an already-open workspace without loading models or voice packs.
pub(crate) fn open_chain_meta(ws: &Workspace, library: &Path, origins: &Path) -> Result<Chain> {
    resolve_workspace_chain(ws, library, origins, crate::chain::LoadModels::NONE)
}

pub(crate) fn open_dir_with_models(
    ws_dir: &Path,
    library: &Path,
    origins: &Path,
    models: crate::chain::LoadModels,
) -> Result<(Workspace, Chain)> {
    let ws = Workspace::open_dir(ws_dir)?;
    open_workspace_chain(ws, library, origins, models)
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
    let chain = resolve_workspace_chain(&ws, library, origins, models)?;
    Ok((ws, chain))
}

fn resolve_workspace_chain(
    ws: &Workspace,
    library: &Path,
    origins: &Path,
    models: crate::chain::LoadModels,
) -> Result<Chain> {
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
    Ok(chain)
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
    plan_inner(ws, chain, first, last, until, false)
}

/// A plan retrying one named chapter explicitly, bypassing crawl-ahead.
pub fn plan_retry(
    ws: &Workspace,
    chain: &Chain,
    only_chapter: Option<&str>,
    until: StepId,
) -> Result<Plan> {
    plan_inner(
        ws,
        chain,
        only_chapter,
        only_chapter,
        until,
        only_chapter.is_some(),
    )
}

fn plan_inner(
    ws: &Workspace,
    chain: &Chain,
    first: Option<&str>,
    last: Option<&str>,
    until: StepId,
    retry: bool,
) -> Result<Plan> {
    let outline = outline(ws, chain);
    let cast = cast_job(ws, chain);
    let unread = outline
        .as_ref()
        .is_some_and(|job| job.state == State::Missing);
    let mut plan = Plan {
        first: first.map(str::to_owned),
        last: last.map(str::to_owned),
        until,
        chapters: Vec::new(),
        first_ordinal: 0,
        jobs: Vec::new(),
        outline,
        cast,
        retry,
    };
    // The tree is about to change, so naming chapters now would name the old ones.
    if !unread {
        fill_chapters(ws, chain, &mut plan)?;
    }
    Ok(plan)
}

/// Fills the plan's chapters and jobs from the current tree and settings.
pub(crate) fn fill_chapters(ws: &Workspace, chain: &Chain, plan: &mut Plan) -> Result<()> {
    let book: Book = ws.tree()?;
    let (chapters, first_ordinal) =
        range::range(ws, &book, plan.first.as_deref(), plan.last.as_deref())?;
    let cutoff = range::cutoff(ws, &book, &chapters, plan.retry)?;
    let mut jobs = Vec::new();
    for (at, id) in chapters.iter().enumerate() {
        jobs.extend(chapter_jobs_at(
            ws,
            chain,
            *id,
            first_ordinal + at as u32,
            plan.until,
            cutoff,
        )?);
    }
    plan.chapters = chapters;
    plan.first_ordinal = first_ordinal;
    plan.jobs = jobs;
    Ok(())
}

/// Highest eligible ordinal for gated steps in the plan's range.
pub(crate) fn cutoff_for(ws: &Workspace, plan: &Plan) -> Result<usize> {
    let book: Book = ws.tree()?;
    range::cutoff(ws, &book, &plan.chapters, plan.retry)
}

/// The book's chapters within `settings.range`.
pub(crate) fn settings_chapters(ws: &Workspace, book: &Book) -> Result<Vec<ChapterId>> {
    Ok(range::range(ws, book, None, None)?.0)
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

/// One chapter's jobs in chain order; a part job is listed per part once
/// its chapter has prepared parts, else as one waiting placeholder.
pub(crate) fn chapter_jobs_at(
    ws: &Workspace,
    chain: &Chain,
    chapter: ChapterId,
    ordinal: u32,
    until: StepId,
    cutoff: usize,
) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    for step in steps(until)? {
        if !range::allows(step, ordinal, cutoff) {
            continue;
        }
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

