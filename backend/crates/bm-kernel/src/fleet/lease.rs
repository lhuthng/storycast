//! The lease: the offer, the push, the result, and what becomes of one that is lost.

use super::*;

impl Fleet {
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
        let Some(lease) = self.lease.as_ref() else {
            return Ok(());
        };
        if lease.remote != id || lease.started.is_some() {
            return Ok(());
        }
        let (job, entries, unit, step, key) = {
            let lease = self.lease.as_mut().expect("checked above");
            lease.started = Some(Instant::now());
            (
                lease.job,
                lease.packet.entries.clone(),
                lease.packet.unit,
                lease.packet.step,
                lease.packet.key,
            )
        };
        // An answer is a word too: it keeps the lease alive.
        let Some(remote) = self.remotes.iter_mut().find(|remote| remote.id == id) else {
            return Ok(());
        };
        remote.beat = Instant::now();
        let name = remote.name.clone();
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
        result: std::result::Result<(Done, Vec<Carried>), String>,
    ) -> Result<()> {
        let name = self
            .remotes
            .iter()
            .find(|remote| remote.id == id)
            .map(|remote| remote.name.clone())
            .unwrap_or_else(|| "?".to_owned());
        let holds = self.lease.as_ref().is_some_and(|lease| lease.remote == id);
        if !holds {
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
        }
        match result {
            Ok((done, carried)) => {
                let Some(lease) = self.lease.take() else {
                    return Ok(());
                };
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
                let step = self
                    .lease
                    .as_ref()
                    .map_or(StepId::CrawlClean, |lease| lease.packet.step);
                self.lost(
                    ws,
                    chain,
                    run,
                    plan,
                    owners,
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
        if self.lease.as_ref().is_some_and(|lease| lease.remote == id) {
            let step = self
                .lease
                .as_ref()
                .map_or(StepId::CrawlClean, |lease| lease.packet.step);
            self.lost(
                ws,
                chain,
                run,
                plan,
                owners,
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
        let Some(name) = self
            .remotes
            .iter()
            .find(|remote| remote.id == id)
            .map(|remote| remote.name.clone())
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
            json!({ "job": number, "unit": unit, "step": step }),
        )?;
        run.track[at].tries += 1;
        self.lease = Some(Lease {
            at,
            remote: id,
            job: number,
            packet,
            started: None,
        });
        Ok(())
    }

    pub(super) fn pick(&self, run: &Run, plan: &Plan, at: usize) -> Option<usize> {
        let step = plan.jobs[at].step;
        let avoid = run.track[at].avoid;
        let mut best: Option<&Remote> = None;
        for remote in &self.remotes {
            if remote.quiet || !can_run(&remote.runtimes, step) {
                continue;
            }
            let better = match best {
                None => true,
                Some(current) => {
                    let (mine, theirs) = (avoid == Some(remote.id), avoid == Some(current.id));
                    if mine != theirs {
                        !mine
                    } else {
                        (remote.taken, remote.id) < (current.taken, current.id)
                    }
                }
            };
            if better {
                best = Some(remote);
            }
        }
        best.map(|remote| remote.id)
    }

    pub(super) fn expired(&self, run: &Run) -> Option<Failure> {
        let lease = self.lease.as_ref()?;
        let remote = self
            .remotes
            .iter()
            .find(|remote| remote.id == lease.remote)?;
        let step = lease.packet.step;
        if remote.beat.elapsed() > run.timing.expiry {
            return Some(Failure::new(
                FailureKind::Timeout,
                "lease_expired",
                format!("no word from {} for {:?}", remote.name, run.timing.expiry),
                step,
                0,
            ));
        }
        let cap = match kind(step) {
            Kind::Op | Kind::Script => run.timing.op_cap,
            Kind::Model => run.timing.model_cap,
            Kind::Driver => run.timing.driver_cap,
        };
        if let Some(started) = lease.started {
            if started.elapsed() > cap {
                return Some(Failure::new(
                    FailureKind::Timeout,
                    "past_cap",
                    format!("{} ran {step} for longer than {cap:?}", remote.name),
                    step,
                    0,
                ));
            }
        }
        None
    }

    pub(super) fn lost(
        &mut self,
        ws: &mut Workspace,
        chain: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        failure: Failure,
    ) -> Result<()> {
        let Some(lease) = self.lease.take() else {
            return Ok(());
        };
        if failure.code == "lease_expired" {
            if let Some(remote) = self.remotes.iter_mut().find(|r| r.id == lease.remote) {
                remote.quiet = true;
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
        if let Some(path) = self.inductor_file.take() {
            let _ = fs::remove_file(path);
        }
    }
}
