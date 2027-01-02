//! Live chapter retry: redo failed units on the run thread and reopen them.

use super::super::*;
use crate::retry::{redo_chapter_from, retry_chapter, ChapterRetry};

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
            match self.apply_retry(
                ws,
                chain,
                run,
                plan,
                owners,
                &req.chapters,
                req.retake,
                req.from,
                req.only_named,
            ) {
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

    #[allow(clippy::too_many_arguments)]
    fn apply_retry(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        chapters: &[String],
        retake: Option<crate::ids::TakeId>,
        from: Option<StepId>,
        only_named: bool,
    ) -> Result<RetryApplied> {
        let mut applied = Vec::new();
        if let Some(take_id) = retake {
            let chapter = take_id.chapter();
            let mut cleared = crate::ops::redo_now(
                ws,
                StepId::RenderSpeak,
                &[Unit::Take { id: take_id }],
            )?;
            cleared += crate::ops::redo_now(
                ws,
                StepId::MergeMix,
                &[Unit::Chapter { id: chapter }],
            )?;
            let _ = crate::bible::rebuild(ws);
            applied.push(ChapterRetry {
                chapter,
                from: StepId::RenderSpeak,
                waits_for_inputs: true,
                cleared,
            });
        } else {
            if chapters.is_empty() {
                bail!("no chapter to retry");
            }
            let mut last_err = None;
            for chapter in chapters {
                let res = match from {
                    Some(step) => redo_chapter_from(ws, chapter, step),
                    None => retry_chapter(ws, chapter),
                };
                match res {
                    Ok(item) => applied.push(item),
                    Err(e) if !only_named && e.to_string().contains("has no failure to retry") => {
                        last_err = Some(e);
                    }
                    Err(e) => return Err(e),
                }
            }
            if applied.is_empty() {
                if let Some(e) = last_err {
                    return Err(e);
                }
                bail!("no chapter has a failure to retry");
            }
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
                reopen_track(&mut run.track[at]);
            }
        }
        Ok(())
    }
}

fn reopen_track(track: &mut Track) {
    track.done = false;
    track.failed_workers.clear();
    track.not_before = None;
    track.excluded = false;
    track.tries = 0;
    track.rate_waits = 0;
}

#[cfg(test)]
mod tests;
