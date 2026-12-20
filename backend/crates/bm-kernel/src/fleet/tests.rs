use super::*;
use crate::cache::Cache;
use crate::testkit::{text_of, unit, Rig, BROKEN, SLOW};
use crate::worker::Worker;
use std::net::TcpListener;

fn fast() -> Timing {
    // Long enough that a busy machine's scheduling does not look like silence.
    Timing {
        expiry: Duration::from_millis(500),
        op_cap: Duration::from_secs(10),
        model_cap: Duration::from_secs(10),
        driver_cap: Duration::from_secs(10),
        backoff: Duration::ZERO,
        tries: 2,
    }
}

fn listening(wait: Duration) -> Listen {
    Listen {
        address: "127.0.0.1:0".to_owned(),
        secret: "s3".to_owned(),
        wait,
    }
}

fn wait_address(root: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(text) = std::fs::read_to_string(root.join("inductor.json")) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                if let Some(address) = value.get("address").and_then(Value::as_str) {
                    return address.to_owned();
                }
            }
        }
        assert!(Instant::now() < deadline, "waited 30 s for inductor.json");
        thread::sleep(Duration::from_millis(10));
    }
}

fn real_worker(root: &Path, name: &str, heartbeat: Duration) -> thread::JoinHandle<()> {
    let root = root.to_path_buf();
    let name = name.to_owned();
    thread::spawn(move || {
        let address = wait_address(&root);
        let cache = Cache::open(&root.join("cache"), u64::MAX);
        let worker =
            Worker::new(&address, &name, "s3", cache, vec!["op".to_owned()]).heartbeat(heartbeat);
        let _ = worker.serve(&mut Vec::new());
    })
}

fn until(file: &Path, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(body) = std::fs::read_to_string(file) {
            if body.contains(text) {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "waited 30 s for {text:?} in {}",
            file.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

enum Act {
    Silent,
    Beating,
}

fn taker(root: &Path, act: Act) -> thread::JoinHandle<()> {
    let root = root.to_path_buf();
    thread::spawn(move || {
        let address = wait_address(&root);
        let mut stream = TcpStream::connect(&address).unwrap();
        protocol::send(
            &mut stream,
            &Message::Hello {
                name: "taker".to_owned(),
                secret: "s3".to_owned(),
                interface: INTERFACE,
                runtimes: vec!["op".to_owned()],
            },
        )
        .unwrap();
        match protocol::receive(&mut stream).unwrap() {
            Message::Welcome { .. } => {}
            other => panic!("expected a welcome, got {other:?}"),
        }
        let job = match protocol::receive(&mut stream).unwrap() {
            Message::Offer { job, .. } => job,
            other => panic!("expected an offer, got {other:?}"),
        };
        match wire::read_frame(&mut stream).unwrap() {
            Frame::Need(_) => {}
            other => panic!("expected a need, got {other:?}"),
        }
        protocol::send(&mut stream, &Message::Accepted).unwrap();
        match act {
            Act::Silent => while wire::read_frame(&mut stream).is_ok() {},
            Act::Beating => {
                let mut reader = stream.try_clone().unwrap();
                let reading = thread::spawn(move || while wire::read_frame(&mut reader).is_ok() {});
                while protocol::send(&mut stream, &Message::Beat { job: Some(job) }).is_ok() {
                    thread::sleep(Duration::from_millis(20));
                }
                let _ = reading.join();
            }
        }
    })
}

#[test]
fn with_no_listener_a_run_runs_everything_here_and_writes_no_job_events() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    rig.chapter("https://x/2", "Two", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let report = go(&mut ws, &pool, &plan, None, &Timing::default()).unwrap();
    assert_eq!(report.ran, 2);
    assert!(report.workers.is_empty());
    assert!(ws
        .ledger()
        .events()
        .iter()
        .all(|event| !matches!(&event.kind, LogKind::Job { .. })));
    assert!(!rig.root.path().join("boxes.jsonl").exists());
    assert!(!rig.root.path().join("inductor.json").exists());
}

#[test]
fn a_job_runs_on_a_worker_and_its_result_is_published_here() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_secs(30));
    let worker = real_worker(rig.root.path(), "lan", Duration::from_millis(20));
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast()).unwrap();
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
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast()).unwrap();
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
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast()).unwrap();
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

#[test]
fn a_result_from_a_worker_that_holds_no_lease_is_refused() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "text");
    let mut plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let root = rig.root.path().to_path_buf();
    let mut fleet = Fleet::open(&ws, None, job::AtHand::new(&ws, &root.join("origins"))).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    fleet.remotes.push(Remote {
        id: 1,
        name: "ghost".to_owned(),
        runtimes: vec!["op".to_owned()],
        stream: server,
        beat: Instant::now(),
        quiet: false,
        taken: 0,
    });
    drop(client);
    let owners = vec![0usize; plan.jobs.len()];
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
        timing: Timing::default(),
    };
    let packet = job::packet(
        &ws,
        &pool,
        &root.join("origins"),
        &unit(id),
        StepId::CrawlClean,
    )
    .unwrap();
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
            &owners,
            Incoming::Result {
                id: 1,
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
            let address = wait_address(&root);
            let mut stream = TcpStream::connect(&address).unwrap();
            protocol::send(
                &mut stream,
                &Message::Hello {
                    name: "bad".to_owned(),
                    secret: secret.to_owned(),
                    interface,
                    runtimes: vec!["op".to_owned()],
                },
            )
            .unwrap();
            match protocol::receive(&mut stream).unwrap() {
                Message::Refused { .. } => {}
                other => panic!("expected a refused, got {other:?}"),
            }
        })
    };
    let bad_interface = make(99, "s3");
    let bad_secret = make(INTERFACE, "no");
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast()).unwrap();
    bad_interface.join().unwrap();
    bad_secret.join().unwrap();
    assert_eq!(report.ran, 1);
    let boxes = std::fs::read_to_string(rig.root.path().join("boxes.jsonl")).unwrap();
    assert_eq!(
        boxes
            .lines()
            .filter(|line| line.contains("\"event\":\"refused\""))
            .count(),
        2,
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
    let report = go(&mut ws, &pool, &plan, Some(&listen), &timing).unwrap();
    t.join().unwrap();
    assert_eq!(report.ran, 0);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].1.kind, FailureKind::Timeout);
    assert_eq!(report.failed[0].1.code, "past_cap");
}

#[test]
fn a_broken_job_on_a_worker_stops_the_run_as_it_would_here() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    rig.function("broken", BROKEN);
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_secs(30));
    let worker = real_worker(rig.root.path(), "lan", Duration::from_millis(20));
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast()).unwrap();
    worker.join().unwrap();
    assert_eq!(report.ran, 0);
    assert_eq!(report.stopped.as_ref().unwrap().1.kind, FailureKind::Config);
    let events = rig.events();
    assert!(
        events.iter().any(|event| matches!(
            &event.kind,
            LogKind::Job {
                worker,
                state: JobEvent::Done,
                ..
            } if worker == "lan"
        )),
        "{events:?}"
    );
}

#[test]
fn a_stop_during_the_wait_for_a_worker_ends_the_run_at_once() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_secs(30));
    let root = rig.root.path().to_path_buf();
    let stopper = thread::spawn(move || {
        until(&root.join("inductor.json"), "address");
        stop(&root, "mybook").unwrap()
    });
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast()).unwrap();
    let stopped = stopper.join().unwrap();
    assert_eq!(stopped, "mybook");
    assert_eq!(report.stopped_by, Some("stop".to_owned()));
    assert_eq!(report.ran, 0);
    assert!(!rig.root.path().join("inductor.json").exists());
}

#[test]
fn a_stop_offers_nothing_more_and_leaves_the_job_in_flight_to_land() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    rig.chapter("https://x/2", "Two", "text");
    rig.function("slow", SLOW);
    let plan = rig.plan();
    let (mut ws, pool) = rig.open();
    let listen = listening(Duration::from_secs(30));
    let worker = real_worker(rig.root.path(), "lan", Duration::from_millis(20));
    let root = rig.root.path().to_path_buf();
    let stopper = thread::spawn(move || {
        until(&root.join("boxes.jsonl"), "taken");
        stop(&root, "mybook").unwrap()
    });
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast()).unwrap();
    let stopped = stopper.join().unwrap();
    worker.join().unwrap();
    assert_eq!(stopped, "mybook");
    assert_eq!(report.ran, 1);
    assert_eq!(report.stopped_by, Some("stop".to_owned()));
    let offered = rig
        .events()
        .iter()
        .filter(|event| {
            matches!(
                &event.kind,
                LogKind::Job {
                    state: JobEvent::Offered,
                    ..
                }
            )
        })
        .count();
    assert_eq!(offered, 1);
}
