//! Relayout and chapter refresh with lease/reservation index remapping.

use super::super::*;

impl Fleet {
    /// Replaces one chapter's range of jobs with what it holds now, keeping
    /// done marks by `(unit, step)` and remapping lease/reservation indices.
    pub(super) fn relayout(
        &mut self,
        ws: &Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        owner: usize,
    ) -> Result<usize> {
        let lease_keys: Vec<(u64, Option<(Unit, StepId)>)> = self
            .leases
            .iter()
            .map(|lease| {
                (
                    lease.job,
                    plan.jobs.get(lease.at).map(|job| (job.unit, job.step)),
                )
            })
            .collect();
        let reserved_keys: Vec<(usize, Option<(Unit, StepId)>)> = self
            .remotes
            .iter()
            .map(|remote| {
                (
                    remote.id,
                    remote
                        .reserved
                        .and_then(|at| plan.jobs.get(at))
                        .map(|job| (job.unit, job.step)),
                )
            })
            .collect();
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
        self.remap_indices(plan, lease_keys, reserved_keys);
        Ok(start)
    }

    /// Rebuilds every chapter's jobs after the mixed watermark moved, keeping
    /// done marks by `(unit, step)`.
    pub(super) fn refresh_chapters(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
    ) -> Result<()> {
        let lease_keys: Vec<(u64, Option<(Unit, StepId)>)> = self
            .leases
            .iter()
            .map(|lease| {
                (
                    lease.job,
                    plan.jobs.get(lease.at).map(|job| (job.unit, job.step)),
                )
            })
            .collect();
        let reserved_keys: Vec<(usize, Option<(Unit, StepId)>)> = self
            .remotes
            .iter()
            .map(|remote| {
                (
                    remote.id,
                    remote
                        .reserved
                        .and_then(|at| plan.jobs.get(at))
                        .map(|job| (job.unit, job.step)),
                )
            })
            .collect();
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
        self.remap_indices(plan, lease_keys, reserved_keys);
        Ok(())
    }

    fn remap_indices(
        &mut self,
        plan: &Plan,
        lease_keys: Vec<(u64, Option<(Unit, StepId)>)>,
        reserved_keys: Vec<(usize, Option<(Unit, StepId)>)>,
    ) {
        let find = |unit: Unit, step: StepId| {
            plan.jobs
                .iter()
                .position(|job| job.unit == unit && job.step == step)
        };
        let old_leases = std::mem::take(&mut self.leases);
        let mut kept = Vec::with_capacity(old_leases.len());
        let mut dropped = Vec::new();
        for (i, mut lease) in old_leases.into_iter().enumerate() {
            let key = lease_keys.get(i).and_then(|(_, key)| *key);
            match key.and_then(|(unit, step)| find(unit, step)) {
                Some(at) => {
                    lease.at = at;
                    kept.push(lease);
                }
                None => dropped.push((lease.remote, lease.job)),
            }
        }
        self.leases = kept;
        for (remote_id, job) in dropped {
            if let Some(remote) = self.remotes.iter_mut().find(|r| r.id == remote_id) {
                if remote.syncing == Some(job) {
                    remote.syncing = None;
                }
                let _ = protocol::send(
                    &mut remote.stream,
                    &Message::Cancel {
                        job,
                        why: "the job left the plan".to_owned(),
                    },
                );
            }
        }
        for (id, key) in reserved_keys {
            if let Some(remote) = self.remotes.iter_mut().find(|r| r.id == id) {
                remote.reserved = key.and_then(|(unit, step)| find(unit, step));
            }
        }
    }
}
