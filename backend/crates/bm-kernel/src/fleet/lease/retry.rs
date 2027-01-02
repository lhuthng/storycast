//! Expiry, loss, crash reassignment, and per-worker auto-quarantine.

use super::super::*;
use super::step_disabled;

impl Fleet {
    pub(in crate::fleet) fn expired(&self, run: &Run) -> Vec<(u64, Failure)> {
        let mut out = Vec::new();
        for lease in &self.leases {
            let step = lease.packet.step;
            let Some(remote) = self.remotes.iter().find(|r| r.id == lease.remote) else {
                out.push((
                    lease.job,
                    Failure::new(
                        FailureKind::Transport,
                        "worker_gone",
                        format!("worker {} is gone", lease.remote),
                        step,
                        0,
                    ),
                ));
                continue;
            };
            if remote.beat.elapsed() > run.timing.expiry {
                out.push((
                    lease.job,
                    Failure::new(
                        FailureKind::Timeout,
                        "lease_expired",
                        format!("no word from {} for {:?}", remote.name, run.timing.expiry),
                        step,
                        0,
                    ),
                ));
                continue;
            }
            let cap = match kind(step) {
                Kind::Op | Kind::Script => run.timing.op_cap,
                Kind::Model => run.timing.model_cap,
                Kind::Driver => run.timing.driver_cap,
            };
            if let Some(started) = lease.started {
                if started.elapsed() > cap {
                    out.push((
                        lease.job,
                        Failure::new(
                            FailureKind::Timeout,
                            "past_cap",
                            format!("{} ran {step} for longer than {cap:?}", remote.name),
                            step,
                            0,
                        ),
                    ));
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::fleet) fn lost(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        job: u64,
        failure: Failure,
    ) -> Result<()> {
        let Some(lease_idx) = self.leases.iter().position(|lease| lease.job == job) else {
            return Ok(());
        };
        let lease = self.leases.remove(lease_idx);
        if let Some(track) = run.track.get_mut(lease.at) {
            track.in_flight = false;
        }
        let worker_local = is_worker_local(&failure);
        if worker_local {
            if let Some(track) = run.track.get_mut(lease.at) {
                track.failed_workers.insert(lease.remote);
            }
        }
        if raises_quarantine(&failure) {
            self.note_worker_failure(lease.remote, lease.packet.step, &failure);
        }
        if let Some(remote) = self.remotes.iter_mut().find(|r| r.id == lease.remote) {
            if remote.syncing == Some(lease.job) {
                remote.syncing = None;
            }
            if failure.code == "lease_expired" {
                remote.quiet = true;
                remote.reserved = None;
            }
        }
        let name = self
            .remotes
            .iter()
            .find(|remote| remote.id == lease.remote)
            .map(|remote| remote.name.clone())
            .unwrap_or_else(|| "?".to_owned());
        self.emit(FleetEvent::Released {
            worker: name.clone(),
            unit: lease.packet.unit,
            step: lease.packet.step,
        });
        let why = failure.to_string();
        ws.ledger_mut().append(LogKind::Job {
            unit: lease.packet.unit,
            step: lease.packet.step,
            key: lease.packet.key,
            worker: name.clone(),
            state: JobEvent::Expired,
            why: Some(why.clone()),
        })?;
        self.boxes
            .note(&name, "expired", json!({ "job": lease.job, "why": why }))?;
        let eligible = self.eligible_workers(run, plan, lease.at);
        let tries = run.track.get(lease.at).map_or(0, |track| track.tries);
        if worker_local && eligible > 0 {
            if let Some(track) = run.track.get_mut(lease.at) {
                track.not_before = None;
            }
        } else if tries < run.timing.tries {
            let wait = failure
                .retry_after
                .map_or(run.timing.backoff, |secs| {
                    Duration::from_secs(secs).max(run.timing.backoff)
                });
            if let Some(track) = run.track.get_mut(lease.at) {
                track.not_before = Some(Instant::now() + wait);
            }
        } else {
            let done = job::failed(&lease.packet, failure);
            let outcome = done.outcome.clone();
            let logs = done.logs.clone();
            job::publish(ws, &lease.packet, &done, &[])?;
            self.settled(ws, chain, run, plan, owners, lease.at, outcome, logs)?;
        }
        Ok(())
    }

    /// Counts workers that are online, not draining, capable and not
    /// quarantined or already failed for the job at `at`.
    pub(in crate::fleet) fn eligible_workers(&self, run: &Run, plan: &Plan, at: usize) -> usize {
        let Some(job) = plan.jobs.get(at) else {
            return 0;
        };
        let step = job.step;
        let engine = self.speak_engine.as_deref();
        let failed = run.track.get(at).map(|track| &track.failed_workers);
        self.remotes
            .iter()
            .filter(|remote| {
                !remote.quiet
                    && !remote.draining
                    && !failed.is_some_and(|set| set.contains(&remote.id))
                    && !remote.quarantined_steps.contains(&step)
                    && !step_disabled(&remote.disabled_steps, step)
                    && can_run_for_precision(
                        &remote.runtimes,
                        step,
                        engine,
                        self.speak_precision.as_deref(),
                    )
            })
            .count()
    }

    pub(in crate::fleet) fn note_worker_failure(
        &mut self,
        remote_id: usize,
        step: StepId,
        failure: &Failure,
    ) {
        let trigged = self
            .remotes
            .iter_mut()
            .find(|remote| remote.id == remote_id)
            .and_then(|remote| {
                let count = {
                    let entry = remote.consecutive_driver_fails.entry(step).or_insert(0);
                    *entry = entry.saturating_add(1);
                    *entry
                };
                (count >= 2 && remote.quarantined_steps.insert(step))
                    .then(|| (remote.name.clone(), count))
            });
        if let Some((name, count)) = trigged {
            eprintln!(
                "[quarantine @{name}] {step} disabled after {count} consecutive driver failures: {}: {}",
                failure.code, failure.why
            );
            self.emit(FleetEvent::Quarantined {
                worker: name,
                step,
                code: failure.code.clone(),
                why: failure.why.clone(),
            });
        }
    }

}
