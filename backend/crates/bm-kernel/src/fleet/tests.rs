use super::*;
use crate::book::Book;
use crate::cache::Cache;
use crate::contracts::SourceText;
use crate::ids::ChapterId;
use crate::testkit::{prose, text_of, unit, Answer, Rig, Server, BROKEN, PAGE, SLOW, TEXT, TOC};
use crate::worker::Worker;
use serde_json::json;
use std::net::TcpListener;
use std::sync::Arc;

mod workers;

#[test]
fn stale_crawl_and_digest_jobs_wait_for_the_flag_while_render_and_merge_run() {
    let job = |step: StepId, state: State| crate::runner::schedule::Job {
        unit: Unit::Book,
        ordinal: 0,
        step,
        state,
        key: None,
        attempts: 0,
        asks: 1,
        failure: None,
    };
    for step in [
        StepId::CrawlFetch,
        StepId::CrawlClean,
        StepId::DigestRepair,
        StepId::DigestStaging,
    ] {
        assert!(due(&job(step, State::Missing), false));
        assert!(!due(&job(step, State::Stale), false));
        assert!(due(&job(step, State::Stale), true));
    }
    for step in [
        StepId::RenderCast,
        StepId::RenderLines,
        StepId::RenderSpeak,
        StepId::RenderSound,
        StepId::MergeMix,
    ] {
        assert!(due(&job(step, State::Missing), false));
        assert!(due(&job(step, State::Stale), false));
    }
}

#[test]
fn worker_capabilities_decide_which_steps_it_can_run() {
    assert!(can_run(&[], StepId::CrawlClean));
    assert!(can_run(&[], StepId::CrawlDiscover));
    assert!(can_run(&[], StepId::DigestRepair));
    assert!(can_run(&[], StepId::DigestTranslate));
    assert!(can_run(&[], StepId::RenderCast));
    assert!(can_run(&[], StepId::RenderLines));
    assert!(can_run(&[], StepId::RenderSound));
    assert!(!can_run(&[], StepId::MergeMix));
    assert!(!can_run(&[], StepId::RenderSpeak));
    assert!(can_run(
        &["ffmpeg".to_owned(), "sox".to_owned()],
        StepId::MergeMix
    ));
    assert!(!can_run(&["ffmpeg".to_owned()], StepId::MergeMix));
    assert!(can_run(&["tts:chatterbox".to_owned()], StepId::RenderSpeak));
    assert!(can_run(
        &["tts:chatterbox".to_owned()],
        StepId::RenderSpeak
    ));
    assert!(!can_run(
        &["tts:chatterbox".to_owned()],
        StepId::MergeMix
    ));
    assert!(can_run_for(
        &["tts:vieneu".to_owned()],
        StepId::RenderSpeak,
        Some("vieneu")
    ));
    assert!(!can_run_for(
        &["tts:chatterbox".to_owned()],
        StepId::RenderSpeak,
        Some("vieneu")
    ));
}

#[test]
fn hello_verdicts_cover_welcome_update_and_dev_refusal() {
    let available = Some(("v0.2.5".to_owned(), "lhuthng/storycast".to_owned()));
    assert_eq!(
        join_verdict(INTERFACE, true, false, "lan", available.clone()),
        Verdict::Welcome
    );
    assert!(matches!(
        join_verdict(INTERFACE, false, false, "lan", available.clone()),
        Verdict::Refused(why) if why == "wrong join secret"
    ));
    assert!(matches!(
        join_verdict(INTERFACE, true, true, "lan", available.clone()),
        Verdict::Refused(why) if why.contains("already connected")
    ));
    assert_eq!(
        join_verdict(99, true, false, "lan", available),
        Verdict::Update {
            tag: "v0.2.5".to_owned(),
            repo: "lhuthng/storycast".to_owned(),
            why: format!("interface {INTERFACE} is wanted, this worker has 99"),
        }
    );
    assert!(matches!(
        join_verdict(99, true, false, "lan", None),
        Verdict::Refused(why) if why == "conductor is a dev build; run bm worker provision"
    ));
}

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

fn wait_address_and_pin(root: &Path) -> (String, String) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(text) = std::fs::read_to_string(root.join("conductor.json")) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                if let (Some(address), Some(pin)) = (
                    value.get("address").and_then(Value::as_str),
                    value.get("tls_pin").and_then(Value::as_str),
                ) {
                    return (address.to_owned(), pin.to_owned());
                }
            }
        }
        assert!(Instant::now() < deadline, "waited 30 s for conductor.json");
        thread::sleep(Duration::from_millis(10));
    }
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
        let (address, pin) = wait_address_and_pin(&root);
        let tcp = TcpStream::connect(&address).unwrap();
        let mut stream = crate::tls::connect(tcp, &pin).unwrap();
        protocol::send(
            &mut stream,
            &Message::Hello {
                name: "taker".to_owned(),
                secret: "s3".to_owned(),
                interface: INTERFACE,
                runtimes: vec!["op".to_owned()],
                prefer: Vec::new(),
                max_jobs: None,
                version: crate::build_info::VERSION.to_owned(),
                git_sha: crate::build_info::GIT_SHA.to_owned(),
                target: crate::build_info::TARGET.to_owned(),
                release_tag: crate::build_info::RELEASE_TAG.map(str::to_owned),
                capabilities: Vec::new(),
                worker_id: String::new(),
                priority_chain: Vec::new(),
                disabled_steps: Vec::new(),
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
                while protocol::send(&mut stream, &Message::Beat { job: Some(job) }).is_ok() {
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }
    })
}

#[test]
fn a_broken_job_on_a_worker_stops_the_run_as_it_would_here() {
    let rig = Rig::new();
    rig.chapter("https://x/1", "One", "text");
    rig.function("broken", BROKEN);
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
        until(&root.join("conductor.json"), "address");
        stop_with_secret(&root, "mybook", "s3").unwrap()
    });
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast(), false).unwrap();
    let stopped = stopper.join().unwrap();
    assert_eq!(stopped, "mybook");
    assert_eq!(report.stopped_by, Some("stop".to_owned()));
    assert_eq!(report.ran, 0);
    assert!(!rig.root.path().join("conductor.json").exists());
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
    let root = rig.root.path().to_path_buf();
    let stopper = thread::spawn(move || {
        until(&root.join("boxes.jsonl"), "taken");
        stop_with_secret(&root, "mybook", "s3").unwrap()
    });
    let report = go(&mut ws, &pool, &plan, Some(&listen), &fast(), false).unwrap();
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

#[test]
fn a_live_retry_reopens_the_failed_chapter_without_stopping_the_run() {
    use crate::failure::{Failure, FailureKind};
    use crate::fleet::{go_with_controls, RetryRequest, RunControls};
    use crate::ledger::LogKind;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    let rig = Rig::new();
    let first = rig.chapter("https://x/1", "One", "text one");
    let second = rig.chapter("https://x/2", "Two", "text two");
    rig.function("slow", SLOW);
    {
        let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
        ws.ledger_mut()
            .append(LogKind::Failed {
                unit: unit(first),
                key: crate::keys::KeyBuilder::new().finish(),
                failure: Failure::new(
                    FailureKind::Contract,
                    "budget_spent",
                    "4 asks spent on crawl.clean",
                    StepId::CrawlClean,
                    4,
                ),
            })
            .unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let controls = RunControls {
        retry: Some(rx),
        ..RunControls::default()
    };
    controls.pause.store(true, std::sync::atomic::Ordering::SeqCst);
    let pause = Arc::clone(&controls.pause);
    let root = rig.root.path().to_path_buf();
    let runner = thread::spawn(move || {
        let library = root.join("library");
        let (mut ws, chain) = schedule::open(&root, &library, "mybook").unwrap();
        let plan = schedule::plan(&ws, &chain, None, None, StepId::CrawlClean).unwrap();
        go_with_controls(&mut ws, &chain, &plan, &fast(), false, controls).unwrap()
    });
    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send(RetryRequest {
        chapters: vec![first.to_string()],
        reply: reply_tx,
        retake: None,
    })
    .unwrap();
    let applied = reply_rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(applied.from, "crawl.clean");
    pause.store(false, std::sync::atomic::Ordering::SeqCst);
    let report = runner.join().unwrap();
    assert_eq!(report.stopped_by, None);
    let ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    assert!(ws
        .ledger()
        .current("SourceText", &unit(first))
        .is_some());
    assert!(ws
        .ledger()
        .current("SourceText", &unit(second))
        .is_some());
}

#[test]
fn a_run_reads_the_tree_first_then_crawls_the_chapters() {
    let server = Server::start(|base| {
        let toc = format!(
            r#"<html><h1>Sách nhỏ</h1><ol><li><a href="{base}/b/1"><span>Một</span></a></li><li><a href="{base}/b/2"><span>Hai</span></a></li></ol>"#
        );
        vec![
            Answer::page("/b", &toc),
            Answer::page("/b/1", &prose("<p>Dòng một.</p>")),
            Answer::page("/b/2", &prose("<p>Dòng hai.</p>")),
        ]
    });
    let rig = Rig::new();
    rig.crawler(&[
        ("functions/toc.lua", TOC),
        ("functions/fetch.lua", PAGE),
        ("functions/text.lua", TEXT),
    ]);
    rig.crawl_to(&format!("{}/b", server.base));
    let report = rig.go();
    assert_eq!((report.ran, report.failed.len()), (7, 0));
    assert_eq!(server.hits(), 3);
    let (ws, pool) = rig.open();
    let book: Book = ws
        .get(&Unit::Book, Some(StepId::CrawlDiscover))
        .unwrap()
        .unwrap();
    assert_eq!(book.title, "Sách nhỏ");
    let first = ChapterId::from_url(&format!("{}/b/1", server.base));
    let second = ChapterId::from_url(&format!("{}/b/2", server.base));
    assert_eq!(book.chapters(), [first, second]);
    let text: SourceText = ws
        .get(&unit(first), Some(StepId::CrawlClean))
        .unwrap()
        .unwrap();
    assert_eq!(text.paragraphs, ["Dòng một."]);
    let plan = schedule::plan(&ws, &pool, None, None, StepId::CrawlClean).unwrap();
    assert!(plan
        .outline
        .as_ref()
        .is_some_and(|job| job.state == State::Current));
    assert!(plan.jobs.iter().all(|job| job.state == State::Current));
}

#[test]
fn a_job_that_meets_the_network_comes_back_after_the_backoff() {
    let server = Server::start(|_| {
        vec![Answer {
            path: "/b/1",
            status: 503,
            headers: Vec::new(),
            body: Vec::new(),
        }]
    });
    let rig = Rig::new();
    let id = rig.chapter(&format!("{}/b/1", server.base), "One", "One.");
    rig.crawler(&[("functions/fetch.lua", PAGE)]);
    rig.crawl_to(&format!("{}/b", server.base));
    let (mut ws, pool) = rig.open();
    let plan = schedule::plan(&ws, &pool, None, None, StepId::CrawlFetch).unwrap();
    let timing = Timing {
        backoff: Duration::from_millis(600),
        ..Timing::default()
    };
    let report = go(&mut ws, &pool, &plan, None, &timing, false).unwrap();
    assert_eq!(report.ran, 0);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, unit(id));
    assert_eq!(report.failed[0].1.code, "server_error");
    assert_eq!(server.hits(), 2);
    let failed = rig
        .events()
        .into_iter()
        .filter(|event| matches!(event.kind, LogKind::Failed { .. }))
        .count();
    assert_eq!(failed, 1);
}

#[test]
fn a_crawl_setting_lowers_the_request_budget() {
    // The tests' fetch program, asking three times.
    const THREE: &str = r#"
return {
  point = "crawl.fetch",
  http = true,
  program = function(ctx)
    local first = ctx.http.get(ctx.input.chapter.url)
    ctx.http.get(ctx.input.chapter.url)
    ctx.http.get(ctx.input.chapter.url)
    return { pages = { { url = first.url, status = first.status, headers = first.headers, body = first.body } } }
  end,
}
"#;
    let server = Server::start(|_| {
        vec![Answer::page(
            "/b/1",
            "<html><body><p>One.</p></body></html>",
        )]
    });
    let rig = Rig::new();
    rig.crawler(&[("functions/fetch.lua", THREE)]);
    rig.crawl_to(&format!("{}/b", server.base));
    rig.setting("crawl.params.requests", json!(2));
    let id = rig.chapter(&format!("{}/b/1", server.base), "One", "One.");
    let (mut ws, pool) = rig.open();
    let plan = schedule::plan(&ws, &pool, None, None, StepId::CrawlFetch).unwrap();
    let report = go(&mut ws, &pool, &plan, None, &Timing::default(), false).unwrap();
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, unit(id));
    assert_eq!(report.failed[0].1.code, "fetch_budget_spent");
    assert_eq!(server.hits(), 2);
}

/// One row of a storya chapter list: the number and the name in the first
/// two spans, and what the site adds after them.
fn storya_row(base: &str, number: &str, name: &str, slug: &str) -> String {
    format!(
        r#"<li id="ch-{number}"><a href="{base}/vi/stories/biet-vien/{slug}"><span>{number}</span><span>{name}</span><span title="12 lượt đọc"><svg></svg><span>12</span><span class="sr-only">12 lượt đọc</span></span><time datetime="2026-01-01T00:00:00Z">01/01/2026</time></a><button type="button">Tóm tắt</button></li>"#
    )
}

/// A storya book page: its title, its rows, and the next page's link when it has one.
fn storya_book(base: &str, rows: &str, next: Option<&str>) -> String {
    let next = next.map_or(String::new(), |href| {
        format!(r#"<a rel="next" href="{href}">Sau<!-- --> →</a>"#)
    });
    format!(
        r##"<html><head><meta charset="utf-8"></head><body>
<header><a href="#">Storya</a></header><main><h1>Biệt viện trên đồi</h1>
<ol>{rows}</ol>
<nav aria-label="Trang"><a href="{base}/vi/stories/biet-vien#chapters">1</a>{next}</nav>
</main></body></html>"##
    )
}

/// A storya chapter page. A bar above the article repeats the book's title
/// and the chapter's name, so what reads the page has to stay inside the article.
fn storya_chapter(number: &str, name: &str, prose: &str) -> String {
    format!(
        r##"<html><head><meta charset="utf-8"></head><body>
<header><p>Biệt viện trên đồi</p><p>{name}</p></header>
<article><header><p>Chương<!-- --> <!-- -->{number}</p><h1>{name}</h1><p>01/01/2026 · Đọc chương này khoảng 3 phút</p><p><span>12 lượt đọc chương</span></p></header>
<div class="reader-content">{prose}</div>
<nav aria-label="Điều hướng chương"><a rel="next" href="#">Chương sau</a></nav>
</article></body></html>"##
    )
}

#[test]
fn the_shipped_storya_crawler_reads_a_storya_shaped_book() {
    let server = Server::start(|base| {
        let book = format!("{base}/vi/stories/biet-vien");
        let lines = |text: &str| format!(r#"<p class="whitespace-pre-line">{text}</p>"#);
        // Newest first on each page, as the site lists them.
        let first = format!(
            "{}{}",
            storya_row(base, "3", "Buổi tối", "buoi-toi"),
            storya_row(base, "2", "Buổi chiều", "buoi-chieu")
        );
        vec![
            Answer::page(
                "/vi/stories/biet-vien",
                &storya_book(base, &first, Some(&format!("{book}?cpage=2#chapters"))),
            ),
            Answer::page(
                "/vi/stories/biet-vien?cpage=2",
                &storya_book(base, &storya_row(base, "1", "Buổi sáng", "buoi-sang"), None),
            ),
            // One chapter in many paragraphs, one in a single paragraph with a line per line of source.
            Answer::page(
                "/vi/stories/biet-vien/buoi-sang",
                &storya_chapter(
                    "1",
                    "Buổi sáng",
                    &format!("{}{}", lines("Sương chưa tan."), lines("Gà gáy một tiếng.")),
                ),
            ),
            Answer::page(
                "/vi/stories/biet-vien/buoi-chieu",
                &storya_chapter(
                    "2",
                    "Buổi chiều",
                    &lines("Dòng một của buổi chiều.\nDòng hai.\n\nDòng ba."),
                ),
            ),
            Answer::page(
                "/vi/stories/biet-vien/buoi-toi",
                &storya_chapter(
                    "3",
                    "Buổi tối",
                    &lines("Đèn lên ở hiên.\nVệt khói còn một chút."),
                ),
            ),
        ]
    });
    let site = format!("{}/vi/stories/biet-vien", server.base);
    let rig = Rig::new();
    rig.storya(&site);
    let report = rig.go();
    assert_eq!((report.ran, report.failed.len()), (10, 0));
    assert_eq!(server.hits(), 5);
    let (ws, pool) = rig.open();
    let book: Book = ws
        .get(&Unit::Book, Some(StepId::CrawlDiscover))
        .unwrap()
        .unwrap();
    assert_eq!(book.title, "Biệt viện trên đồi");
    assert_eq!(book.source, site);
    // In reading order, whichever page listed them and in what order.
    let id = |slug: &str| ChapterId::from_url(&format!("{site}/{slug}"));
    assert_eq!(
        book.chapters(),
        [id("buoi-sang"), id("buoi-chieu"), id("buoi-toi")]
    );
    let titles: Vec<_> = book.tree.iter().map(|node| node.title.as_str()).collect();
    assert_eq!(titles, ["Buổi sáng", "Buổi chiều", "Buổi tối"]);
    let text: SourceText = ws
        .get(&unit(id("buoi-chieu")), Some(StepId::CrawlClean))
        .unwrap()
        .unwrap();
    assert_eq!(text.title, "Chương 2: Buổi chiều");
    assert_eq!(text.language, "vi");
    assert_eq!(
        text.paragraphs,
        ["Dòng một của buổi chiều.", "Dòng hai.", "Dòng ba."]
    );
    let text: SourceText = ws
        .get(&unit(id("buoi-sang")), Some(StepId::CrawlClean))
        .unwrap()
        .unwrap();
    assert_eq!(text.paragraphs, ["Sương chưa tan.", "Gà gáy một tiếng."]);
    let plan = schedule::plan(&ws, &pool, None, None, StepId::CrawlClean).unwrap();
    assert!(plan
        .outline
        .as_ref()
        .is_some_and(|job| job.state == State::Current));
    assert!(plan.jobs.iter().all(|job| job.state == State::Current));
}

#[test]
fn a_storya_chapter_whose_page_is_missing_fails_and_the_rest_go_on() {
    let server = Server::start(|base| {
        let rows = format!(
            "{}{}",
            storya_row(base, "2", "Buổi chiều", "buoi-chieu"),
            storya_row(base, "1", "Buổi sáng", "buoi-sang")
        );
        vec![
            Answer::page("/vi/stories/biet-vien", &storya_book(base, &rows, None)),
            Answer::page(
                "/vi/stories/biet-vien/buoi-sang",
                &storya_chapter(
                    "1",
                    "Buổi sáng",
                    r#"<p class="whitespace-pre-line">Sương chưa tan.</p>"#,
                ),
            ),
            Answer {
                path: "/vi/stories/biet-vien/buoi-chieu",
                status: 404,
                headers: Vec::new(),
                body: Vec::new(),
            },
        ]
    });
    let rig = Rig::new();
    rig.storya(&format!("{}/vi/stories/biet-vien", server.base));
    let report = rig.go();
    // The tree, then the first chapter's three steps; the second chapter's fetch is the failure.
    assert_eq!((report.ran, report.failed.len()), (4, 1));
    let failure = &report.failed[0].1;
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(failure.code, "http_404");
    assert!(
        failure.why.ends_with("/vi/stories/biet-vien/buoi-chieu"),
        "{}",
        failure.why
    );
    let missing = ChapterId::from_url(&format!("{}/vi/stories/biet-vien/buoi-chieu", server.base));
    assert_eq!(report.failed[0].0, unit(missing));
    let (ws, _) = rig.open();
    let none: Option<SourceText> = ws.get(&unit(missing), Some(StepId::CrawlClean)).unwrap();
    assert!(none.is_none());
}
