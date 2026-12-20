//! The book's own job: `crawl.discover` runs here, before the chapters are
//! planned (spec §10).

use std::time::Duration;

use anyhow::{bail, Result};

use crate::failure::Failure;
use crate::functions::Pool;
use crate::ids::Unit;
use crate::ledger::LogKind;
use crate::runner::{schedule, Outcome};
use crate::steps::StepId;
use crate::workspace::Workspace;

use super::Timing;

/// How reading the tree ended.
pub(super) enum Read {
    Done(Vec<String>),
    Failed(Unit, Failure),
}

/// Runs `crawl.discover` here. A failure that comes back waits and goes
/// again; it is recorded, and given up, when its tries are spent (spec §8).
pub(super) fn read(ws: &mut Workspace, pool: &Pool, timing: &Timing) -> Result<Read> {
    let unit = Unit::Book;
    let step = StepId::CrawlDiscover;
    for tries in 1..=timing.tries.max(1) {
        let (outcome, logs, key) = schedule::run_here(ws, pool, &unit, step)?;
        match outcome {
            Outcome::Next => return Ok(Read::Done(logs)),
            Outcome::Jump { to, .. } => {
                bail!("crawl.discover on the book jumps to {to}, and no step takes it back")
            }
            Outcome::Fail(failure) if failure.comes_back() && tries < timing.tries => {
                let wait = failure.retry_after.map_or(timing.backoff, |secs| {
                    Duration::from_secs(secs).max(timing.backoff)
                });
                std::thread::sleep(wait);
            }
            Outcome::Fail(failure) => {
                if failure.comes_back() {
                    ws.ledger_mut().append(LogKind::Failed {
                        failure: failure.clone(),
                        unit,
                        key,
                    })?;
                }
                return Ok(Read::Failed(unit, failure));
            }
        }
    }
    unreachable!("a try ends the loop")
}
