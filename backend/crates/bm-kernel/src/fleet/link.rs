//! The listener, the reader thread of a connection, and the join.

use super::*;

impl Fleet {
    pub(super) fn open(
        ws: &Workspace,
        listen: Option<&Listen>,
        source: job::AtHand,
    ) -> Result<Fleet> {
        let (tx, rx) = mpsc::channel();
        let root = ws.root()?;
        let boxes = Boxes::open(root);
        let mut fleet = Fleet {
            tx,
            rx,
            listening: None,
            remotes: Vec::new(),
            streams: BTreeMap::new(),
            readers: BTreeMap::new(),
            tls: None,
            leases: Vec::new(),
            boxes,
            secret: listen.map_or_else(String::new, |listen| listen.secret.clone()),
            source,
            job: 0,
            conductor_file: None,
            speak_engine: None,
            speak_precision: None,
            observer: None,
            health: Arc::new(std::sync::RwLock::new(Default::default())),
        };
        if let Some(listen) = listen {
            let identity = crate::tls::Identity::generate()?;
            let tls_cfg = crate::tls::server_config(&identity)?;
            fleet.tls = Some(tls_cfg);
            let listener = TcpListener::bind(&listen.address)
                .with_context(|| format!("listening on {}", listen.address))?;
            listener.set_nonblocking(true)?;
            let path = root.join("conductor.json");
            let bound = listener.local_addr()?.to_string();
            let pin = identity.fingerprint.clone();
            fs::write(
                &path,
                serde_json::to_string_pretty(&json!({
                    "address": bound,
                    "tls_pin": pin,
                    "pid": std::process::id(),
                }))?,
            )?;
            let tag = crate::build_info::release_tag().unwrap_or_default();
            let token = crate::join::JoinToken::new(
                &bound,
                &listen.secret,
                &pin,
                &tag,
                crate::build_info::REPO,
            );
            eprintln!("join token: {}", token.encode());
            fleet.conductor_file = Some(path);
            let stop = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&stop);
            let tx = fleet.tx.clone();
            let handle = thread::spawn(move || {
                let mut id = 1usize;
                while !flag.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nodelay(true);
                            // On BSD/macOS an accepted socket inherits O_NONBLOCK.
                            let _ = stream.set_nonblocking(false);
                            if tx.send(Incoming::Connection { id, stream }).is_err() {
                                return;
                            }
                            id += 1;
                        }
                        Err(_) => thread::sleep(Duration::from_millis(50)),
                    }
                }
            });
            fleet.listening = Some((stop, handle));
        }
        Ok(fleet)
    }

    pub(super) fn hear(
        &mut self,
        ws: &mut Workspace,
        pool: &Chain,
        run: &mut Run,
        plan: &mut Plan,
        owners: &mut Vec<usize>,
        incoming: Incoming,
    ) -> Result<()> {
        match incoming {
            Incoming::Connection { id, stream } => {
                let Some(tls_cfg) = self.tls.clone() else {
                    return Ok(());
                };
                let raw = stream.try_clone()?;
                let (out_tx, out_rx) = mpsc::channel();
                self.streams.insert(id, (Outbound(out_tx), raw));
                let tx = self.tx.clone();
                let handle = thread::spawn(move || {
                    let link = match crate::tls::ServerLink::new(tls_cfg, stream, out_rx) {
                        Ok(link) => link,
                        Err(e) => {
                            let _ = tx.send(Incoming::Gone {
                                id,
                                why: e.to_string(),
                            });
                            return;
                        }
                    };
                    read_side(id, link, tx);
                });
                self.readers.insert(id, handle);
                Ok(())
            }
            Incoming::Hello { id, hello } => self.hello(run, id, hello),
            Incoming::Answer { id, want } => self.answer(ws, pool, run, plan, owners, id, want),
            Incoming::Beat { id } => {
                if let Some(remote) = self.remotes.iter_mut().find(|remote| remote.id == id) {
                    remote.beat = Instant::now();
                    remote.quiet = false;
                }
                Ok(())
            }
            Incoming::Cancelled { id, job } => {
                if let Some(pos) = self
                    .leases
                    .iter()
                    .position(|lease| lease.remote == id && lease.job == job)
                {
                    let lease = self.leases.remove(pos);
                    if let Some(track) = run.track.get_mut(lease.at) {
                        track.in_flight = false;
                    }
                    let worker = self
                        .remotes
                        .iter()
                        .find(|r| r.id == lease.remote)
                        .map(|r| r.name.clone())
                        .unwrap_or_else(|| "?".to_owned());
                    self.emit(FleetEvent::Released {
                        worker,
                        unit: lease.packet.unit,
                        step: lease.packet.step,
                    });
                }
                Ok(())
            }
            Incoming::Capabilities {
                id,
                mut runtimes,
                capabilities,
            } => {
                for cap in &capabilities {
                    if !runtimes.contains(cap) {
                        runtimes.push(cap.clone());
                    }
                }
                if let Some(remote) = self.remotes.iter_mut().find(|remote| remote.id == id) {
                    remote.runtimes = runtimes.clone();
                    remote.beat = Instant::now();
                    remote.quiet = false;
                    remote.consecutive_driver_fails.clear();
                    remote.quarantined_steps.clear();
                    let name = remote.name.clone();
                    let _ = self.boxes.note(
                        &name,
                        "capabilities",
                        json!({ "runtimes": runtimes, "capabilities": capabilities }),
                    );
                }
                Ok(())
            }
            Incoming::Result { id, job, result } => {
                self.result(ws, pool, run, plan, owners, id, job, result)
            }
            Incoming::Gone { id, why } => self.gone(ws, pool, run, plan, owners, id, why),
            Incoming::Stop {
                id,
                workspace,
                secret,
                reply,
            } => {
                if let Some((mut stream, _raw)) = self.streams.remove(&id) {
                    if !protocol::secret_matches(&secret, &self.secret) {
                        let _ = protocol::send(
                            &mut stream,
                            &Message::Refused {
                                why: "wrong join secret".to_owned(),
                            },
                        );
                        return Ok(());
                    }
                    if workspace == ws.name() {
                        run.stop = true;
                        let _ = reply.send(());
                    }
                    let _ = protocol::send(&mut stream, &Message::Stopped { workspace });
                }
                Ok(())
            }
        }
    }

    fn hello(&mut self, run: &mut Run, id: usize, hello: Message) -> Result<()> {
        let Message::Hello {
            name,
            secret,
            interface,
            mut runtimes,
            prefer,
            max_jobs,
            capabilities,
            worker_id,
            priority_chain,
            disabled_steps,
            ..
        } = hello
        else {
            return Ok(());
        };
        let Some((mut stream, _raw)) = self.streams.remove(&id) else {
            return Ok(());
        };
        let who = if name.is_empty() {
            "?".to_owned()
        } else {
            name.clone()
        };
        let name_taken = self.remotes.iter().any(|remote| remote.name == name);
        let available = crate::build_info::release_tag()
            .map(|tag| (tag, crate::build_info::REPO.to_owned()));
        match join_verdict(
            interface,
            protocol::secret_matches(&secret, &self.secret),
            name_taken,
            &name,
            available,
        ) {
            Verdict::Welcome => {}
            Verdict::Update { tag, repo, why } => {
                let _ = protocol::send(&mut stream, &Message::Update { tag, repo, why });
                return Ok(());
            }
            Verdict::Refused(why) => {
                let _ = protocol::send(&mut stream, &Message::Refused { why: why.clone() });
                self.boxes.note(&who, "refused", json!({ "why": why }))?;
                return Ok(());
            }
        }
        for cap in &capabilities {
            if !runtimes.contains(cap) {
                runtimes.push(cap.clone());
            }
        }
        self.remotes.push(Remote {
            id,
            worker_id: worker_id.clone(),
            name: name.clone(),
            runtimes: runtimes.clone(),
            weights: Weights::default().normalized(max_jobs),
            prefer,
            priority_chain,
            disabled_steps,
            reserved: None,
            syncing: None,
            stream,
            beat: Instant::now(),
            quiet: false,
            draining: false,
            taken: 0,
            consecutive_driver_fails: BTreeMap::new(),
            quarantined_steps: BTreeSet::new(),
        });
        if let Some(remote) = self.remotes.iter_mut().find(|remote| remote.id == id) {
            let heartbeat_ms = (run.timing.expiry.as_millis() / 6) as u64;
            let _ = protocol::send(
                &mut remote.stream,
                &Message::Welcome {
                    interface: INTERFACE,
                    heartbeat_ms,
                },
            );
        }
        eprintln!("[join @{name}] capabilities: {}", capabilities.join(", "));
        self.boxes.note(
            &name,
            "hello",
            json!({
                "worker_id": worker_id,
                "runtimes": runtimes,
                "interface": interface,
                "capabilities": capabilities,
            }),
        )?;
        run.patient = true;
        run.idle_since = None;
        Ok(())
    }
}

fn read_side(id: usize, mut reader: crate::tls::ServerLink, tx: Sender<Incoming>) {
    let message = match protocol::receive(&mut reader) {
        Ok(message) => message,
        Err(e) => {
            let _ = tx.send(Incoming::Gone {
                id,
                why: e.to_string(),
            });
            return;
        }
    };
    match message {
        Message::Hello { .. } => {
            if tx.send(Incoming::Hello { id, hello: message }).is_err() {
                return;
            }
        }
        Message::Stop { workspace, secret } => {
            let (reply, _answer) = mpsc::channel();
            if tx
                .send(Incoming::Stop {
                    id,
                    workspace,
                    secret,
                    reply,
                })
                .is_err()
            {
                return;
            }
            let _ = reader.pump_out();
            loop {
                match wire::read_frame(&mut reader) {
                    Ok(_) => {}
                    Err(e) => {
                        let _ = tx.send(Incoming::Gone {
                            id,
                            why: e.to_string(),
                        });
                        return;
                    }
                }
            }
        }
        other => {
            let _ = tx.send(Incoming::Gone {
                id,
                why: format!("expected hello or stop, got {other:?}"),
            });
            return;
        }
    }
    loop {
        let frame = match wire::read_frame(&mut reader) {
            Ok(frame) => frame,
            Err(e) => {
                let _ = tx.send(Incoming::Gone {
                    id,
                    why: e.to_string(),
                });
                return;
            }
        };
        match frame {
            Frame::Want(want) => {
                if tx.send(Incoming::Answer { id, want }).is_err() {
                    return;
                }
            }
            Frame::Message(ref value) => {
                let message: Message = match serde_json::from_value(value.clone()) {
                    Ok(message) => message,
                    Err(e) => {
                        let _ = tx.send(Incoming::Gone {
                            id,
                            why: e.to_string(),
                        });
                        return;
                    }
                };
                match message {
                    Message::Accepted => {
                        if tx
                            .send(Incoming::Answer {
                                id,
                                want: Vec::new(),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Message::Beat { .. } => {
                        if tx.send(Incoming::Beat { id }).is_err() {
                            return;
                        }
                    }
                    Message::Cancelled { job } => {
                        if tx.send(Incoming::Cancelled { id, job }).is_err() {
                            return;
                        }
                    }
                    Message::Capabilities {
                        runtimes,
                        capabilities,
                    } => {
                        if tx
                            .send(Incoming::Capabilities {
                                id,
                                runtimes,
                                capabilities,
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Message::Done { job, done, .. } => {
                        let mut carried = Vec::new();
                        let mut failed = None;
                        loop {
                            match wire::read_frame(&mut reader) {
                                Ok(Frame::End) => break,
                                Ok(Frame::Blob(entry)) => {
                                    let mut bytes = Vec::new();
                                    let read = {
                                        let mut blob = wire::blob_bytes(&mut reader, &entry);
                                        blob.read_to_end(&mut bytes)
                                    };
                                    if let Err(e) = read {
                                        failed = Some(e.to_string());
                                        break;
                                    }
                                    carried.push((entry, bytes));
                                }
                                Ok(frame) => {
                                    failed = Some(format!("unexpected frame {frame:?}"));
                                    break;
                                }
                                Err(e) => {
                                    failed = Some(e.to_string());
                                    break;
                                }
                            }
                        }
                        if let Some(why) = failed {
                            let _ = tx.send(Incoming::Gone { id, why });
                            return;
                        }
                        if tx
                            .send(Incoming::Result {
                                id,
                                job,
                                result: Ok((done, carried)),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Message::Error { job, why, .. } => {
                        if tx
                            .send(Incoming::Result {
                                id,
                                job,
                                result: Err(why),
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Message::Bye { why } => {
                        let _ = tx.send(Incoming::Gone {
                            id,
                            why: format!("it said bye: {why}"),
                        });
                        return;
                    }
                    _ => {
                        let _ = tx.send(Incoming::Gone {
                            id,
                            why: format!("unexpected frame {frame:?}"),
                        });
                        return;
                    }
                }
            }
            other => {
                let _ = tx.send(Incoming::Gone {
                    id,
                    why: format!("unexpected frame {other:?}"),
                });
                return;
            }
        }
    }
}
