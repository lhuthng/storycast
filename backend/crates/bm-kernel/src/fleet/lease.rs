//! Multi-lease management: weighted capacity, revocable reservation slot,
//! offer/sync, results, and expiry.

use super::*;

impl Fleet {
    pub(super) fn emit(&mut self, event: FleetEvent) {
        if let Some(obs) = self.observer.as_mut() {
            obs(event);
        }
    }

    pub(super) fn remote_load(&self, remote_id: usize) -> (u16, usize) {
        let mut used = 0u16;
        let mut count = 0usize;
        for lease in &self.leases {
            if lease.remote == remote_id {
                used = used.saturating_add(lease.weight);
                count += 1;
            }
        }
        (used, count)
    }

    pub(super) fn refresh_reservations(&mut self, run: &Run, plan: &Plan, candidates: &[usize]) {
        let engine = self.speak_engine.clone();
        // Drop stale reservations.
        for remote in &mut self.remotes {
            if let Some(at) = remote.reserved {
                if remote.quiet || !candidates.contains(&at) || run.track[at].in_flight {
                    remote.reserved = None;
                }
            }
        }
        let mut taken: BTreeSet<usize> = self
            .remotes
            .iter()
            .filter_map(|r| r.reserved)
            .collect();
        for remote in &mut self.remotes {
            if remote.quiet || remote.draining {
                continue;
            }
            let current_rank = remote.reserved.map(|at| {
                job_priority_rank(
                    &remote.priority_chain,
                    &remote.prefer,
                    plan.jobs[at].step,
                )
            });
            let best = candidates
                .iter()
                .copied()
                .filter(|at| !taken.contains(at) && !run.track[*at].in_flight)
                .filter(|at| !step_disabled(&remote.disabled_steps, plan.jobs[*at].step))
                .filter(|at| {
                    can_run_for(
                        &remote.runtimes,
                        plan.jobs[*at].step,
                        engine.as_deref(),
                    )
                })
                .min_by_key(|at| {
                    (
                        job_priority_rank(&remote.priority_chain, &remote.prefer, plan.jobs[*at].step),
                        run.track[*at].avoid == Some(remote.id),
                        *at,
                    )
                });
            if let Some(at) = best {
                let new_rank =
                    job_priority_rank(&remote.priority_chain, &remote.prefer, plan.jobs[at].step);
                if current_rank.is_none_or(|cur| new_rank < cur) {
                    if let Some(old) = remote.reserved.take() {
                        taken.remove(&old);
                    }
                    remote.reserved = Some(at);
                    taken.insert(at);
                }
            }
        }
    }

    pub(super) fn dispatch(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &Plan,
        candidates: &[usize],
    ) -> Result<()> {
        let remote_ids: Vec<usize> = self.remotes.iter().map(|r| r.id).collect();
        let engine = self.speak_engine.clone();
        for id in remote_ids {
            let (used, active) = self.remote_load(id);
            let Some((
                quiet,
                draining,
                syncing,
                weights,
                reserved,
                runtimes,
                prefer,
                priority_chain,
                disabled_steps,
            )) =
                self.remotes
                    .iter()
                    .find(|r| r.id == id)
                    .map(|r| {
                        (
                            r.quiet,
                            r.draining,
                            r.syncing,
                            r.weights,
                            r.reserved,
                            r.runtimes.clone(),
                            r.prefer.clone(),
                            r.priority_chain.clone(),
                            r.disabled_steps.clone(),
                        )
                    })
            else {
                continue;
            };
            if quiet || draining || syncing.is_some() {
                continue;
            }
            if let Some(at) = reserved {
                if !candidates.contains(&at) || run.track[at].in_flight {
                    if let Some(r) = self.remotes.iter_mut().find(|r| r.id == id) {
                        r.reserved = None;
                    }
                } else {
                    let t = Tier::of(plan.jobs[at].step);
                    if weights.fits(used, active, t) {
                        if let Some(r) = self.remotes.iter_mut().find(|r| r.id == id) {
                            r.reserved = None;
                        }
                        self.offer(ws, chain, run, plan, at, id)?;
                    }
                    // Anti-starvation: wait for capacity to drain instead of
                    // filling the worker with smaller jobs.
                    continue;
                }
            }
            let best = candidates
                .iter()
                .copied()
                .filter(|at| !run.track[*at].in_flight)
                .filter(|at| !step_disabled(&disabled_steps, plan.jobs[*at].step))
                .filter(|at| can_run_for(&runtimes, plan.jobs[*at].step, engine.as_deref()))
                .filter(|at| weights.fits(used, active, Tier::of(plan.jobs[*at].step)))
                .min_by_key(|at| {
                    (
                        job_priority_rank(&priority_chain, &prefer, plan.jobs[*at].step),
                        run.track[*at].avoid == Some(id),
                        *at,
                    )
                });
            if let Some(at) = best {
                self.offer(ws, chain, run, plan, at, id)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn answer(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        id: usize,
        want: Vec<String>,
    ) -> Result<()> {
        let Some(sync_job) = self
            .remotes
            .iter_mut()
            .find(|remote| remote.id == id)
            .and_then(|remote| remote.syncing.take())
        else {
            return Ok(());
        };
        let Some(lease_idx) = self
            .leases
            .iter()
            .position(|lease| lease.remote == id && lease.job == sync_job)
        else {
            return Ok(());
        };
        if self.leases[lease_idx].started.is_some() {
            return Ok(());
        }
        let (job, entries, unit, step, key) = {
            let lease = &mut self.leases[lease_idx];
            lease.started = Some(Instant::now());
            (
                lease.job,
                lease.packet.entries.clone(),
                lease.packet.unit,
                lease.packet.step,
                lease.packet.key,
            )
        };
        let Some(remote) = self.remotes.iter_mut().find(|remote| remote.id == id) else {
            return Ok(());
        };
        remote.beat = Instant::now();
        let name = remote.name.clone();
        eprintln!("[run @{name}]  {step} on {unit}");
        self.emit(FleetEvent::Started {
            worker: name.clone(),
            unit,
            step,
        });
        if !want.is_empty() {
            let mut synced = 0u64;
            let outcome: std::io::Result<()> = {
                let remote = self
                    .remotes
                    .iter_mut()
                    .find(|remote| remote.id == id)
                    .expect("the lease's remote is connected");
                let source = &self.source;
                (|| {
                    let mut sent_hashes = BTreeSet::new();
                    for entry in entries.iter().filter(|entry| want.contains(&entry.id)) {
                        if !sent_hashes.insert(entry.hash) {
                            continue;
                        }
                        wire::write_blob(&mut remote.stream, entry)?;
                        let bytes = source
                            .blob(entry)
                            .map_err(|e| std::io::Error::other(format!("{e:#}")))?;
                        for piece in bytes.chunks(64 * 1024) {
                            remote.stream.write_all(piece)?;
                        }
                        synced += bytes.len() as u64;
                    }
                    wire::write_end(&mut remote.stream)
                })()
            };
            if let Err(e) = outcome {
                return self.gone(ws, chain, run, plan, owners, id, e.to_string());
            }
            self.boxes
                .note(&name, "synced", json!({ "job": job, "bytes": synced }))?;
        }
        ws.ledger_mut().append(LogKind::Job {
            unit,
            step,
            key,
            worker: name,
            state: JobEvent::Started,
            why: None,
        })?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn result(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        id: usize,
        job: u64,
        result: std::result::Result<(Done, Vec<Carried>), String>,
    ) -> Result<()> {
        let name = self
            .remotes
            .iter()
            .find(|remote| remote.id == id)
            .map(|remote| remote.name.clone())
            .unwrap_or_else(|| "?".to_owned());
        let Some(lease_idx) = self
            .leases
            .iter()
            .position(|lease| lease.remote == id && lease.job == job)
        else {
            if let Ok((done, _)) = result {
                if let Some((unit, step, key)) = what(&done) {
                    ws.ledger_mut().append(LogKind::Job {
                        unit,
                        step,
                        key,
                        worker: name.clone(),
                        state: JobEvent::Refused,
                        why: Some("its lease was gone".to_owned()),
                    })?;
                }
                self.boxes
                    .note(&name, "refused", json!({ "why": "its lease was gone" }))?;
            }
            return Ok(());
        };
        match result {
            Ok((done, carried)) => {
                let lease = self.leases.remove(lease_idx);
                run.track[lease.at].in_flight = false;
                if job::publish(ws, &lease.packet, &done, &carried)? {
                    ws.ledger_mut().append(LogKind::Job {
                        unit: lease.packet.unit,
                        step: lease.packet.step,
                        key: lease.packet.key,
                        worker: name.clone(),
                        state: JobEvent::Done,
                        why: None,
                    })?;
                    self.boxes.note(
                        &name,
                        "done",
                        json!({
                            "job": lease.job,
                            "unit": lease.packet.unit,
                            "step": lease.packet.step,
                        }),
                    )?;
                    let took = lease
                        .started
                        .map(|t| t.elapsed().as_secs_f32())
                        .unwrap_or(0.0);
                    match &done.outcome {
                        Outcome::Next => {
                            eprintln!(
                                "[ok @{name}]   {} on {} ({took:.1}s)",
                                lease.packet.step, lease.packet.unit
                            );
                            self.emit(FleetEvent::Ok {
                                worker: name.clone(),
                                unit: lease.packet.unit,
                                step: lease.packet.step,
                                took_secs: took,
                            });
                        }
                        Outcome::Jump { to, scope, .. } => {
                            eprintln!(
                                "[jump @{name}] {} -> {to} ({scope:?}) on {} ({took:.1}s)",
                                lease.packet.step, lease.packet.unit
                            );
                            self.emit(FleetEvent::Jump {
                                worker: name.clone(),
                                unit: lease.packet.unit,
                                step: lease.packet.step,
                                to: *to,
                                took_secs: took,
                            });
                        }
                        Outcome::Fail(failure) if failure.stops_the_run() => {
                            eprintln!(
                                "[stop @{name}] {} on {}: {}: {} ({took:.1}s)",
                                lease.packet.step, lease.packet.unit, failure.code, failure.why
                            );
                            self.emit(FleetEvent::Fail {
                                worker: name.clone(),
                                unit: lease.packet.unit,
                                step: lease.packet.step,
                                code: failure.code.clone(),
                                why: failure.why.clone(),
                                fatal: true,
                            });
                        }
                        Outcome::Fail(failure) => {
                            eprintln!(
                                "[fail @{name}] {} on {}: {}: {} ({took:.1}s)",
                                lease.packet.step, lease.packet.unit, failure.code, failure.why
                            );
                            self.emit(FleetEvent::Fail {
                                worker: name.clone(),
                                unit: lease.packet.unit,
                                step: lease.packet.step,
                                code: failure.code.clone(),
                                why: failure.why.clone(),
                                fatal: false,
                            });
                        }
                    }
                    let next = matches!(done.outcome, Outcome::Next);
                    land(
                        ws,
                        chain,
                        run,
                        plan,
                        owners,
                        lease.at,
                        done.outcome,
                        done.logs,
                        lease.packet.key,
                    )?;
                    if next {
                        *run.report.workers.entry(name.clone()).or_insert(0) += 1;
                        if let Some(remote) = self.remotes.iter_mut().find(|r| r.id == id) {
                            remote.taken += 1;
                        }
                    }
                } else {
                    ws.ledger_mut().append(LogKind::Job {
                        unit: lease.packet.unit,
                        step: lease.packet.step,
                        key: lease.packet.key,
                        worker: name.clone(),
                        state: JobEvent::Refused,
                        why: Some("another worker was first".to_owned()),
                    })?;
                    self.boxes.note(
                        &name,
                        "refused",
                        json!({ "why": "another worker was first" }),
                    )?;
                    run.track[lease.at].done = true;
                }
            }
            Err(why) => {
                let step = self.leases[lease_idx].packet.step;
                self.lost(
                    ws,
                    chain,
                    run,
                    plan,
                    owners,
                    job,
                    Failure::new(FailureKind::Resource, "worker_error", why, step, 0),
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn gone(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        id: usize,
        why: String,
    ) -> Result<()> {
        let name = self
            .remotes
            .iter()
            .find(|remote| remote.id == id)
            .map(|remote| remote.name.clone())
            .unwrap_or_else(|| "?".to_owned());
        self.remotes.retain(|remote| remote.id != id);
        self.streams.remove(&id);
        let lost_jobs: Vec<(u64, StepId)> = self
            .leases
            .iter()
            .filter(|lease| lease.remote == id)
            .map(|lease| (lease.job, lease.packet.step))
            .collect();
        for (job, step) in lost_jobs {
            self.lost(
                ws,
                chain,
                run,
                plan,
                owners,
                job,
                Failure::new(
                    FailureKind::Transport,
                    "worker_gone",
                    format!("{name} went away: {why}"),
                    step,
                    0,
                ),
            )?;
        }
        Ok(())
    }

    pub(super) fn offer(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &Plan,
        at: usize,
        id: usize,
    ) -> Result<()> {
        let packet = job::packet(ws, chain, &plan.jobs[at].unit, plan.jobs[at].step)?;
        self.job += 1;
        let number = self.job;
        let unit = packet.unit;
        let step = packet.step;
        let key = packet.key;
        let tier = Tier::of(step);
        let Some((name, weight)) = self
            .remotes
            .iter()
            .find(|remote| remote.id == id)
            .map(|remote| (remote.name.clone(), remote.weights.weight(tier)))
        else {
            return Ok(());
        };
        let write_error = {
            let remote = self
                .remotes
                .iter_mut()
                .find(|remote| remote.id == id)
                .expect("checked above");
            let offer = Message::Offer {
                job: number,
                workspace: packet.workspace.clone(),
                unit,
                step,
                key,
                events: packet.events.clone(),
            };
            let sent = protocol::send(&mut remote.stream, &offer)
                .and_then(|()| wire::write_need(&mut remote.stream, &packet.entries));
            sent.err().map(|e| e.to_string())
        };
        if write_error.is_some() {
            self.remotes.retain(|remote| remote.id != id);
            self.streams.remove(&id);
            return Ok(());
        }
        if let Some(remote) = self.remotes.iter_mut().find(|remote| remote.id == id) {
            remote.syncing = Some(number);
        }
        ws.ledger_mut().append(LogKind::Job {
            unit,
            step,
            key,
            worker: name.clone(),
            state: JobEvent::Offered,
            why: None,
        })?;
        self.boxes.note(
            &name,
            "taken",
            json!({ "job": number, "unit": unit, "step": step, "tier": tier, "weight": weight }),
        )?;
        run.track[at].tries += 1;
        run.track[at].in_flight = true;
        self.leases.push(Lease {
            at,
            remote: id,
            job: number,
            weight,
            packet,
            started: None,
        });
        Ok(())
    }

    pub(super) fn expired(&self, run: &Run) -> Vec<(u64, Failure)> {
        let mut out = Vec::new();
        for lease in &self.leases {
            let Some(remote) = self.remotes.iter().find(|r| r.id == lease.remote) else {
                continue;
            };
            let step = lease.packet.step;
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
    pub(super) fn lost(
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
        run.track[lease.at].in_flight = false;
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
        let tries = {
            let track = &mut run.track[lease.at];
            track.avoid = Some(lease.remote);
            track.tries
        };
        if tries >= run.timing.tries {
            let done = job::failed(&lease.packet, failure);
            let outcome = done.outcome.clone();
            let logs = done.logs.clone();
            job::publish(ws, &lease.packet, &done, &[])?;
            settled(ws, chain, run, plan, owners, lease.at, outcome, logs)?;
        } else {
            run.track[lease.at].not_before = Some(Instant::now() + run.timing.backoff);
        }
        Ok(())
    }

    pub(super) fn close(&mut self) {
        let mut closing = Vec::new();
        for mut remote in self.remotes.drain(..) {
            let _ = protocol::send(
                &mut remote.stream,
                &Message::Bye {
                    why: "the run is over".to_owned(),
                },
            );
            // Dropping the sender triggers pump_out to flush Bye + TLS close_notify.
            drop(remote.stream);
            if let Some(handle) = self.readers.remove(&remote.id) {
                closing.push(handle);
            }
        }
        // A connection that never said hello, or one that came to stop the
        // run, has a reader thread blocked on it.
        for (stream, raw) in self.streams.values() {
            let _ = stream;
            let _ = raw.shutdown(Shutdown::Both);
        }
        self.streams.clear();
        for handle in closing {
            let _ = handle.join();
        }
        if let Some((flag, handle)) = self.listening.take() {
            flag.store(true, Ordering::SeqCst);
            let _ = handle.join();
        }
        if let Some(path) = self.conductor_file.take() {
            let _ = fs::remove_file(path);
        }
    }

    /// Sends `Cancel` to the worker holding `job`, frees its lease slot, and
    /// drops any late result that may still be in flight.
    #[allow(dead_code)]
    pub(super) fn cancel_lease(&mut self, run: &mut Run, job: u64, why: &str) {
        let Some(pos) = self.leases.iter().position(|lease| lease.job == job) else {
            return;
        };
        let lease = self.leases.remove(pos);
        run.track[lease.at].in_flight = false;
        if let Some(remote) = self.remotes.iter_mut().find(|r| r.id == lease.remote) {
            let _ = protocol::send(
                &mut remote.stream,
                &Message::Cancel {
                    job,
                    why: why.to_owned(),
                },
            );
        }
    }

    /// Asks a connected worker to re-probe its tools and engines live.
    #[allow(dead_code)]
    pub(super) fn recheck_worker(&mut self, remote_id: usize) {
        if let Some(remote) = self.remotes.iter_mut().find(|r| r.id == remote_id) {
            let _ = protocol::send(&mut remote.stream, &Message::RecheckCapabilities);
        }
    }
}

fn step_matches_entry(entry: &str, step_name: &str) -> bool {
    entry == step_name
        || step_name
            .strip_prefix(entry)
            .is_some_and(|rest| rest.starts_with('.'))
}

pub(super) fn step_disabled(disabled_steps: &[String], step: StepId) -> bool {
    let name = step.to_string();
    disabled_steps
        .iter()
        .any(|d| step_matches_entry(d, &name))
}

pub(super) fn job_priority_rank(
    priority_chain: &[String],
    prefer: &[Tier],
    step: StepId,
) -> (usize, usize) {
    let name = step.to_string();
    let step_rank = priority_chain
        .iter()
        .position(|s| step_matches_entry(s, &name))
        .unwrap_or(usize::MAX);
    let tier_rank = tier::rank(prefer, Tier::of(step));
    (step_rank, tier_rank)
}
