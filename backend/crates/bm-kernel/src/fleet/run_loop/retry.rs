//! Live chapter retry: redo failed units on the run thread and reopen them.

use super::super::*;
use crate::retry::{retry_chapter, ChapterRetry};

impl Fleet {
    pub(super) fn reject_retries(&self, controls: &RunControls, why: &str) {
        let Some(rx) = controls.retry.as_ref() else {
            return;
        };
        while let Ok(req) = rx.try_recv() {
            let _ = req.reply.send(Err(why.to_owned()));
        }
    }

    /// Applies queued retries. Returns true when a retried failure needs stale jobs.
    pub(super) fn apply_retries(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        controls: &RunControls,
    ) -> Result<bool> {
        let Some(rx) = controls.retry.as_ref() else {
            return Ok(false);
        };
        let mut stale = false;
        while let Ok(req) = rx.try_recv() {
            match self.apply_retry(ws, chain, run, plan, owners, &req.chapters) {
                Ok(applied) => {
                    stale |= applied.waits_for_inputs;
                    let _ = req.reply.send(Ok(applied));
                }
                Err(e) => {
                    let _ = req.reply.send(Err(format!("{e:#}")));
                }
            }
        }
        Ok(stale)
    }

    fn apply_retry(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        chapters: &[String],
    ) -> Result<RetryApplied> {
        if chapters.is_empty() {
            bail!("no chapter to retry");
        }
        let mut applied = Vec::new();
        for chapter in chapters {
            applied.push(retry_chapter(ws, chapter)?);
        }
        let waits_for_inputs = applied.iter().any(|item| item.waits_for_inputs);
        let cleared = applied.iter().map(|item| item.cleared).sum();
        let from = applied
            .first()
            .map(|item| item.from.to_string())
            .unwrap_or_default();
        self.reopen_retried(ws, chain, run, plan, owners, &applied)?;
        Ok(RetryApplied {
            from,
            cleared,
            waits_for_inputs,
        })
    }

    fn reopen_retried(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        applied: &[ChapterRetry],
    ) -> Result<()> {
        let retried: BTreeSet<_> = applied.iter().map(|item| item.chapter).collect();
        if retried.iter().any(|id| !plan.chapters.contains(id)) {
            let old_jobs = plan.jobs.clone();
            let old_track = run.track.clone();
            plan.first = None;
            plan.last = None;
            plan.retry = false;
            schedule::fill_chapters(ws, chain, plan)?;
            plan.jobs = old_jobs;
            run.track = old_track;
            run.chapters.resize(
                plan.chapters.len(),
                Chapter {
                    next: None,
                    open: true,
                },
            );
        }
        run.report.failed.retain(|(unit, _)| {
            unit.chapter()
                .is_none_or(|id| !retried.contains(&id))
        });
        self.refresh_chapters(ws, chain, run, plan, owners)?;
        let waits = applied.iter().any(|item| item.waits_for_inputs);
        for (at, job) in plan.jobs.iter().enumerate() {
            let Some(chapter) = job.unit.chapter() else {
                continue;
            };
            if !retried.contains(&chapter) || run.track[at].in_flight {
                continue;
            }
            let reopen = matches!(job.state, State::Missing | State::Waiting | State::Failed)
                || (waits && job.state == State::Stale);
            if reopen {
                run.track[at].done = false;
                run.track[at].failed_workers.clear();
                run.track[at].not_before = None;
                run.track[at].excluded = false;
            }
        }
        Ok(())
    }
}
