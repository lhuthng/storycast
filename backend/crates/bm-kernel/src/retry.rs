//! Clears unresolved chapter failures so those units can run again.

use anyhow::{bail, Result};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

use crate::ids::{ChapterId, Unit};
use crate::ledger::{at_or_after, covers, LogKind};
use crate::ops::{Op, OpClass};
use crate::steps::StepId;
use crate::workspace::Workspace;

/// What one chapter retry cleared.
#[derive(Debug, Clone)]
pub struct ChapterRetry {
    pub chapter: ChapterId,
    pub from: StepId,
    pub waits_for_inputs: bool,
    pub cleared: usize,
}

/// Chapters that still have an unresolved failure.
pub fn failed_chapters(ws: &Workspace) -> Result<Vec<ChapterId>> {
    let book = ws.tree()?;
    let mut failed = Vec::new();
    for id in book.chapters() {
        if latest_failure(ws, id).is_some() {
            failed.push(id);
        }
    }
    Ok(failed)
}

/// Redoes `chapter` from an explicit `from` step, invalidating `from` and all downstream steps.
pub fn redo_chapter_from(ws: &mut Workspace, chapter: &str, from: StepId) -> Result<ChapterRetry> {
    if matches!(from, StepId::CrawlDiscover | StepId::RenderCast) {
        bail!("{from} is a book-level step and cannot be redone per chapter");
    }
    let chapter_id = ws.chapter(chapter)?;
    let unit = Unit::Chapter { id: chapter_id };
    let units = [unit];
    let mut stale: Vec<String> = Vec::new();
    for (at, event) in ws.ledger().events().iter().enumerate() {
        let (ev_unit, ev_step) = match &event.kind {
            LogKind::Artifact { record } => (record.unit, record.step),
            LogKind::Failed { failure, unit, .. } => (*unit, Some(failure.blame)),
            _ => continue,
        };
        let Some(ev_step) = ev_step else {
            continue;
        };
        if !covers(&units, &ev_unit)
            || !crate::ledger::redo_affects(from, ev_step)
            || ws.ledger().redone(at, &ev_unit, ev_step)
        {
            continue;
        }
        stale.push(format!("{ev_unit} at {ev_step}"));
    }
    let cleared = stale.len();
    let ws_name = ws.name().to_owned();
    ws.ledger_mut().append(LogKind::Op {
        class: OpClass::Redo,
        op: Op::Redo {
            workspace: ws_name,
            from,
            units: vec![unit],
        },
        result: json!({ "stale": stale }),
    })?;
    if at_or_after(StepId::DigestBible, from) {
        let _ = crate::bible::rebuild(ws);
    }
    Ok(ChapterRetry {
        chapter: chapter_id,
        from,
        cleared,
        waits_for_inputs: false,
    })
}

/// Redoes every unresolved failed unit of `chapter`.
pub fn retry_chapter(ws: &mut Workspace, chapter: &str) -> Result<ChapterRetry> {
    let chapter_id = ws.chapter(chapter)?;
    let Some((from, waits_for_inputs)) = latest_failure(ws, chapter_id) else {
        bail!("chapter {chapter} has no failure to retry");
    };
    let unit = Unit::Chapter { id: chapter_id };
    let units = [unit];
    let mut unresolved: BTreeSet<(Unit, StepId)> = BTreeSet::new();
    {
        let ledger = ws.ledger();
        for (at, event) in ledger.events().iter().enumerate() {
            match &event.kind {
                LogKind::Failed {
                    failure,
                    unit: ev_unit,
                    ..
                } if covers(&units, ev_unit) && !ledger.redone(at, ev_unit, failure.blame) => {
                    unresolved.insert((*ev_unit, failure.blame));
                }
                LogKind::Artifact { record }
                    if record.status == crate::ledger::Status::Accepted =>
                {
                    if let Some(ev_step) = record.step {
                        if !ledger.redone(at, &record.unit, ev_step) {
                            unresolved.retain(|(ev_unit, step)| {
                                !(*ev_unit == record.unit && *step == ev_step)
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut failing: BTreeMap<StepId, Vec<Unit>> = BTreeMap::new();
    for (ev_unit, step) in unresolved {
        failing.entry(step).or_default().push(ev_unit);
    }
    if failing.is_empty() {
        bail!("chapter {chapter} has no failure to retry");
    }
    let mut stale: Vec<String> = Vec::new();
    for (step, group_units) in &failing {
        for (at, event) in ws.ledger().events().iter().enumerate() {
            let (ev_unit, ev_step) = match &event.kind {
                LogKind::Artifact { record } => (record.unit, record.step),
                LogKind::Failed { failure, unit, .. } => (*unit, Some(failure.blame)),
                _ => continue,
            };
            let Some(ev_step) = ev_step else {
                continue;
            };
            if !covers(group_units, &ev_unit)
                || !at_or_after(ev_step, *step)
                || ws.ledger().redone(at, &ev_unit, ev_step)
            {
                continue;
            }
            let line = format!("{ev_unit} at {ev_step}");
            if !stale.contains(&line) {
                stale.push(line);
            }
        }
    }
    let cleared = stale.len();
    let workspace = ws.name().to_owned();
    for (step, group_units) in failing {
        ws.ledger_mut().append(LogKind::Op {
            class: OpClass::Redo,
            op: Op::Redo {
                workspace: workspace.clone(),
                from: step,
                units: group_units,
            },
            result: json!({ "stale": stale }),
        })?;
    }
    let _ = crate::bible::rebuild(ws);
    Ok(ChapterRetry {
        chapter: chapter_id,
        from,
        waits_for_inputs,
        cleared,
    })
}

fn latest_failure(ws: &Workspace, chapter: ChapterId) -> Option<(StepId, bool)> {
    let units = [Unit::Chapter { id: chapter }];
    ws.ledger()
        .events()
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, ev)| match &ev.kind {
            LogKind::Failed {
                failure,
                unit: ev_unit,
                ..
            } if covers(&units, ev_unit) && !ws.ledger().redone(at, ev_unit, failure.blame) => {
                Some((
                    failure.blame,
                    failure.why.contains("waits for what it reads"),
                ))
            }
            _ => None,
        })
}
