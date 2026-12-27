use super::*;

#[test]
fn with_no_listener_a_run_runs_everything_here_and_writes_no_job_events() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    rig.chapter("https://x/2", "Two", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let report = go(&mut ws, &pool, &plan, None, &Timing::default(), false).unwrap();
    assert_eq!(report.ran, 2);
    assert!(report.workers.is_empty());
    assert!(ws
        .ledger()
        .events()
        .iter()
        .all(|event| !matches!(&event.kind, LogKind::Job { .. })));
    assert!(!rig.root.path().join("boxes.jsonl").exists());
    assert!(!rig.root.path().join("conductor.json").exists());
}

#[test]
fn a_job_runs_on_a_worker_and_its_result_is_published_here() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_secs(30));
    let root = rig.root.path().to_path_buf();
    let worker = thread::spawn(move || {
        let (address, pin) = wait_address_and_pin(&root);
        let cache = Cache::open(&root.join("cache"), u64::MAX);
        let worker = Worker::new(&address, "lan", "s3", cache, vec!["op".to_owned()])
            .pin(&pin)
            .max_jobs(Some(1))
            .heartbeat(Duration::from_millis(20));
        let _ = worker.serve(&mut Vec::new());
    });
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast(), false).unwrap();
    worker.join().unwrap();
    assert_eq!(report.ran, 1);
    assert_eq!(report.workers.len(), 1);
    assert_eq!(report.workers.get("lan"), Some(&1));
    assert!(text_of(&rig, id).is_some());
    let events = rig.events();
    let states: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Job { worker, state, .. } if worker == "lan" => Some(state.name()),
            _ => None,
        })
        .collect();
    assert_eq!(states, vec!["offered", "started", "done"]);
    let boxes = std::fs::read_to_string(rig.root.path().join("boxes.jsonl")).unwrap();
    for event in ["hello", "taken", "done"] {
        let needle = format!("\"event\":\"{event}\"");
        assert_eq!(
            boxes.lines().filter(|line| line.contains(&needle)).count(),
            1,
            "{boxes}"
        );
    }
}

#[test]
fn a_run_waits_for_a_worker_then_runs_here_when_none_comes() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_millis(300));
    let start = Instant::now();
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast(), false).unwrap();
    assert!(
        start.elapsed() >= Duration::from_millis(300),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(report.ran, 1);
    assert!(report.workers.is_empty());
}

#[test]
fn a_worker_that_falls_silent_loses_its_job_and_the_job_runs_here() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_millis(300));
    let t = taker(rig.root.path(), Act::Silent);
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast(), false).unwrap();
    t.join().unwrap();
    assert!(report.failed.is_empty());
    assert_eq!(report.ran, 1);
    let events = rig.events();
    assert!(
        events.iter().any(|event| matches!(
            &event.kind,
            LogKind::Job {
                worker,
                state: JobEvent::Expired,
                ..
            } if worker == "taker"
        )),
        "{events:?}"
    );
}

fn test_remote(
    fleet: &mut Fleet,
    id: usize,
    name: &str,
    runtimes: Vec<String>,
) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    fleet.remotes.push(Remote {
        id,
        worker_id: String::new(),
        name: name.to_owned(),
        runtimes,
        weights: Weights::default(),
        prefer: Vec::new(),
        priority_chain: Vec::new(),
        disabled_steps: Vec::new(),
        reserved: None,
        syncing: None,
        stream: Outbound(tx),
        beat: Instant::now(),
        quiet: false,
        draining: false,
        taken: 0,
        consecutive_driver_fails: BTreeMap::new(),
        quarantined_steps: BTreeSet::new(),
    });
    rx
}

fn test_run(plan: &Plan, at: usize) -> (Vec<usize>, Run) {
    let owners = vec![0usize; plan.jobs.len()];
    let run = Run {
        report: Report::default(),
        chapters: (0..plan.chapters.len())
            .map(|owner| Chapter {
                next: owners.iter().position(|value| *value == owner),
                open: true,
            })
            .collect(),
        track: vec![Track::default(); plan.jobs.len()],
        stop: false,
        patient: false,
        idle_since: None,
        cast_dirty: false,
        refresh: false,
        timing: Timing::default(),
    };
    let _ = at;
    (owners, run)
}

#[test]
fn failed_workers_are_hard_excluded_and_the_job_reassigns() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "text");
    let mut plan = rig.plan();
    let at = plan
        .jobs
        .iter()
        .position(|job| job.unit == unit(id) && job.step == StepId::CrawlClean)
        .expect("a crawl.clean job");
    let (mut ws, pool) = rig.open();
    let library = rig.root.path().join("library");
    let mut fleet = Fleet::open(&ws, None, job::AtHand::new(&ws, &library)).unwrap();
    let _rx1 = test_remote(&mut fleet, 1, "a", vec!["op".to_owned()]);
    let _rx2 = test_remote(&mut fleet, 2, "b", vec!["op".to_owned()]);
    let (mut owners, mut run) = test_run(&plan, at);
    fleet
        .offer(&mut ws, &pool, &mut run, &mut plan, &mut owners, at, 1)
        .unwrap();
    let job = fleet.leases[0].job;
    let failure = Failure::new(
        FailureKind::Transport,
        "worker_gone",
        "gone",
        plan.jobs[at].step,
        0,
    );
    fleet
        .lost(
            &mut ws,
            &pool,
            &mut run,
            &mut plan,
            &mut owners,
            job,
            failure.clone(),
        )
        .unwrap();
    assert!(run.track[at].failed_workers.contains(&1));
    assert_eq!(fleet.eligible_workers(&run, &plan, at), 1);
    assert!(fleet.leases.is_empty());
    assert!(run.track[at].not_before.is_none());
    assert!(run.report.failed.is_empty());

    let candidates = vec![at];
    fleet.refresh_reservations(&run, &plan, &candidates);
    fleet
        .dispatch(
            &mut ws,
            &pool,
            &mut run,
            &mut plan,
            &mut owners,
            &candidates,
        )
        .unwrap();
    assert_eq!(fleet.leases.len(), 1);
    assert_eq!(fleet.leases[0].remote, 2);

    let job = fleet.leases[0].job;
    fleet
        .lost(
            &mut ws,
            &pool,
            &mut run,
            &mut plan,
            &mut owners,
            job,
            failure,
        )
        .unwrap();
    assert!(run.track[at].failed_workers.contains(&2));
    assert_eq!(fleet.eligible_workers(&run, &plan, at), 0);
    assert!(fleet.leases.is_empty());
    assert!(run.track[at].done);
    assert_eq!(run.report.failed.len(), 1);
}

#[test]
fn a_worker_is_quarantined_after_two_driver_fails_until_capabilities_return() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "text");
    let mut plan = rig.plan();
    let at = plan
        .jobs
        .iter()
        .position(|job| job.unit == unit(id) && job.step == StepId::CrawlClean)
        .expect("a crawl.clean job");
    let (mut ws, pool) = rig.open();
    let library = rig.root.path().join("library");
    let mut fleet = Fleet::open(&ws, None, job::AtHand::new(&ws, &library)).unwrap();
    let _rx = test_remote(&mut fleet, 1, "a", vec!["op".to_owned()]);
    let (mut owners, mut run) = test_run(&plan, at);
    let step = plan.jobs[at].step;
    let failure = Failure::new(
        FailureKind::Capability,
        "driver",
        "bm-tts not found",
        step,
        1,
    );
    fleet.note_worker_failure(1, step, &failure);
    assert_eq!(fleet.remotes[0].consecutive_driver_fails.get(&step), Some(&1));
    assert!(!fleet.remotes[0].quarantined_steps.contains(&step));
    fleet.note_worker_failure(1, step, &failure);
    assert_eq!(fleet.remotes[0].consecutive_driver_fails.get(&step), Some(&2));
    assert!(fleet.remotes[0].quarantined_steps.contains(&step));

    let candidates = vec![at];
    fleet
        .dispatch(
            &mut ws,
            &pool,
            &mut run,
            &mut plan,
            &mut owners,
            &candidates,
        )
        .unwrap();
    assert!(fleet.leases.is_empty());

    fleet
        .hear(
            &mut ws,
            &pool,
            &mut run,
            &mut plan,
            &mut owners,
            Incoming::Capabilities {
                id: 1,
                runtimes: vec!["op".to_owned()],
                capabilities: Vec::new(),
            },
        )
        .unwrap();
    assert!(fleet.remotes[0].quarantined_steps.is_empty());
    assert!(fleet.remotes[0].consecutive_driver_fails.is_empty());

    fleet
        .dispatch(
            &mut ws,
            &pool,
            &mut run,
            &mut plan,
            &mut owners,
            &candidates,
        )
        .unwrap();
    assert_eq!(fleet.leases.len(), 1);
}

#[test]
fn a_result_from_a_worker_that_holds_no_lease_is_refused() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "text");
    let mut plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let root = rig.root.path().to_path_buf();
    let mut fleet = Fleet::open(&ws, None, job::AtHand::new(&ws, &root.join("library"))).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let (out_tx, _out_rx) = mpsc::channel();
    fleet.remotes.push(Remote {
        id: 1,
        worker_id: String::new(),
        name: "ghost".to_owned(),
        runtimes: vec!["op".to_owned()],
        weights: Weights::default(),
        prefer: Vec::new(),
        priority_chain: Vec::new(),
        disabled_steps: Vec::new(),
        reserved: None,
        syncing: None,
        stream: Outbound(out_tx),
        beat: Instant::now(),
        quiet: false,
        draining: false,
        taken: 0,
        consecutive_driver_fails: BTreeMap::new(),
        quarantined_steps: BTreeSet::new(),
    });
    drop(server);
    drop(client);
    let mut owners = vec![0usize; plan.jobs.len()];
    let mut run = Run {
        report: Report::default(),
        chapters: vec![Chapter {
            next: owners.iter().position(|at| *at == 0),
            open: true,
        }],
        track: (0..plan.jobs.len()).map(|_| Track::default()).collect(),
        stop: false,
        patient: false,
        idle_since: None,
        cast_dirty: false,
        refresh: false,
        timing: Timing::default(),
    };
    let packet = job::packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let done = job::failed(
        &packet,
        Failure::new(
            FailureKind::Timeout,
            "late",
            "too late",
            StepId::CrawlClean,
            0,
        ),
    );
    let before = ws.ledger().events().len();
    fleet
        .hear(
            &mut ws,
            &pool,
            &mut run,
            &mut plan,
            &mut owners,
            Incoming::Result {
                id: 1,
                job: 1,
                result: Ok((done, Vec::new())),
            },
        )
        .unwrap();
    let events = ws.ledger().events();
    assert_eq!(events.len(), before + 1);
    match &events[before].kind {
        LogKind::Job { state, why, .. } => {
            assert_eq!(*state, JobEvent::Refused);
            assert_eq!(why.as_deref(), Some("its lease was gone"));
        }
        other => panic!("expected a job event, got {other:?}"),
    }
    assert!(!events[before..]
        .iter()
        .any(|event| matches!(&event.kind, LogKind::Failed { .. })));
    let boxes = std::fs::read_to_string(root.join("boxes.jsonl")).unwrap();
    assert_eq!(
        boxes
            .lines()
            .filter(|line| line.contains("\"event\":\"refused\""))
            .count(),
        1
    );
}

#[test]
fn a_worker_with_another_interface_or_secret_is_refused_and_nothing_is_offered() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_millis(300));
    let make = |interface: u32, secret: &'static str| -> thread::JoinHandle<()> {
        let root = rig.root.path().to_path_buf();
        thread::spawn(move || {
            let (address, pin) = wait_address_and_pin(&root);
            let tcp = TcpStream::connect(&address).unwrap();
            let mut stream = crate::tls::connect(tcp, &pin).unwrap();
            protocol::send(
                &mut stream,
                &Message::Hello {
                    name: "bad".to_owned(),
                    secret: secret.to_owned(),
                    interface,
                    runtimes: vec!["op".to_owned()],
                    prefer: Vec::new(),
                    max_jobs: None,
                    version: String::new(),
                    git_sha: String::new(),
                    target: String::new(),
                    release_tag: None,
                    capabilities: Vec::new(),
                    worker_id: String::new(),
                    priority_chain: Vec::new(),
                    disabled_steps: Vec::new(),
                },
            )
            .unwrap();
            match protocol::receive(&mut stream).unwrap() {
                Message::Refused { .. } if secret == "no" => {}
                Message::Refused { .. } | Message::Update { .. } if interface != INTERFACE => {}
                other => panic!("expected a refused or an update, got {other:?}"),
            }
        })
    };
    let bad_interface = make(99, "s3");
    let bad_secret = make(INTERFACE, "no");
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast(), false).unwrap();
    bad_interface.join().unwrap();
    bad_secret.join().unwrap();
    assert_eq!(report.ran, 1);
    let boxes = std::fs::read_to_string(rig.root.path().join("boxes.jsonl")).unwrap();
    let expected_refused = if crate::build_info::release_tag().is_some() {
        1
    } else {
        2
    };
    assert_eq!(
        boxes
            .lines()
            .filter(|line| line.contains("\"event\":\"refused\""))
            .count(),
        expected_refused,
        "{boxes}"
    );
    assert!(!boxes.contains("\"event\":\"taken\""), "{boxes}");
}

#[test]
fn a_job_past_its_cap_fails_with_a_timeout() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_secs(30));
    let mut timing = fast();
    timing.op_cap = Duration::from_millis(150);
    timing.tries = 1;
    let t = taker(rig.root.path(), Act::Beating);
    let report = go(&mut ws, &pool, &plan, Some(&listen), &timing, false).unwrap();
    t.join().unwrap();
    assert_eq!(report.ran, 0);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].1.kind, FailureKind::Timeout);
    assert_eq!(report.failed[0].1.code, "past_cap");
}

