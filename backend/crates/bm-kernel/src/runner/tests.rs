use super::schedule::{self, Plan, Report, State};
use super::*;
use crate::book::{Book, Node, NodeId, NodeKind};
use crate::contracts::{CrawlResult, RawPage};
use crate::ids::ChapterId;
use crate::keys::artifact_key;
use crate::store::BlobKind;
use crate::testkit::{
    kinds, prose, text_of, unit, Answer, Rig, Server, BROKEN, EXIT_ON_TWO, GATE, NOT_AN_INPUT,
    PAGE, POST, PRE, RETRY, TEXT, TOC,
};

#[test]
fn a_step_runs_its_hooks_its_action_and_its_gate_then_stores_once() {
    let rig = Rig::new();
    let id = rig.chapter(
        "https://e.com/1",
        "One",
        "  One. &amp; two. . .\r\n\r\nThree.  ",
    );
    rig.function("pre", PRE);
    rig.function("post", POST);
    rig.function("gate", GATE);
    let (mut ws, pool) = rig.open();
    let before = ws.ledger().events().len();

    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::CrawlClean, &unit(id)).unwrap(),
        Outcome::Next
    );
    assert_eq!(
        runner.logs,
        [
            format!("chapter {id} crawl.clean: pre on crawl.clean"),
            format!("chapter {id} crawl.clean: 3 paragraphs, attempt 1")
        ]
    );

    let text = text_of(&rig, id).unwrap();
    assert_eq!(text.title, "One");
    assert_eq!(text.language, "en");
    assert_eq!(
        text.paragraphs,
        ["One. & two…", "Three.   [fixed]", "closed by crawl.clean"]
    );

    let events = &ws.ledger().events()[before..];
    assert_eq!(
        kinds(events),
        ["verdict:next:-:workspace/gate", "artifact:accepted",]
    );
    let LogKind::Artifact { record } = &events[1].kind else {
        unreachable!()
    };
    assert_eq!(record.contract, "SourceText");
    assert_eq!(record.version, [1, 0]);
    assert_eq!(record.step, Some(StepId::CrawlClean));
    assert_eq!(record.attempt, 1);
    assert_eq!(record.inputs.len(), 1);
    assert_eq!(
        record.inputs[0],
        Key::from(ws.ledger().current("CrawlResult", &unit(id)).unwrap().hash)
    );
    assert_eq!(
        record.implementation,
        Some(pool.implementation(StepId::CrawlClean, 1))
    );
    assert_eq!(
        record.warnings[0],
        json!({ "code": "pre.ran", "text": " [fixed]" })
    );
    assert_eq!(record.warnings[1]["code"], "rolled");
    let rolled: u64 = record.warnings[1]["text"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=5).contains(&rolled));
    let key = record.key;
    assert_eq!(
        key,
        artifact_key(
            "SourceText",
            1,
            &[record.inputs[0]],
            pool.implementation(StepId::CrawlClean, 1),
            None
        )
    );

    // Publish once: the same key is the artifact, and nothing is written again.
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::CrawlClean, &unit(id)).unwrap(),
        Outcome::Next
    );
    assert!(runner.logs.is_empty());
    assert_eq!(ws.ledger().events().len(), before + 2);
    let plan = rig.plan();
    let clean = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::CrawlClean)
        .unwrap();
    assert_eq!(
        (clean.state, clean.key, clean.attempts),
        (State::Current, Some(key), 1)
    );
}

#[test]
fn a_retry_loops_inside_the_step_until_its_asks_are_spent() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    rig.function("retry", RETRY);
    rig.setting("budget.asks", json!([{ "step": "crawl.clean", "asks": 2 }]));
    let (mut ws, pool) = rig.open();
    let before = ws.ledger().events().len();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let outcome = runner.run(StepId::CrawlClean, &unit(id)).unwrap();
    let Outcome::Fail(failure) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(failure.code, "budget_spent");
    assert_eq!(failure.blame, StepId::CrawlClean);
    assert_eq!(failure.attempt, 2);
    assert_eq!(
        failure.why,
        "2 asks spent on crawl.clean; the last verdict was thin: too thin on attempt 2"
    );
    assert_eq!(
        runner.logs,
        [
            format!("chapter {id} crawl.clean: attempt 1 feedback "),
            format!("chapter {id} crawl.clean: attempt 2 feedback more"),
        ]
    );
    assert_eq!(
        kinds(&ws.ledger().events()[before..]),
        [
            "verdict:retry:thin:workspace/retry",
            "artifact:rejected",
            "verdict:retry:thin:workspace/retry",
            "artifact:rejected",
            "failed:budget_spent",
        ]
    );
    let kept: Vec<_> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Artifact { record } if record.contract == "SourceText" => Some(record.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        kept.iter()
            .map(|record| (record.attempt, record.status))
            .collect::<Vec<_>>(),
        [(1, Status::Rejected), (2, Status::Rejected)]
    );
    assert_eq!(kept[0].key, kept[1].key);
    assert!(text_of(&rig, id).is_none());
    // The job now waits for an op: a go runs nothing and writes nothing.
    let clean = rig
        .plan()
        .jobs
        .into_iter()
        .find(|job| job.step == StepId::CrawlClean)
        .unwrap();
    assert_eq!(clean.state, State::Failed);
    assert_eq!(clean.attempts, 2);
    assert!(clean.failure.unwrap().contains("budget_spent"));
    let report = rig.go();
    assert_eq!((report.ran, report.failed.len()), (0, 0));
    assert_eq!(rig.events().len(), ws.ledger().events().len());
}

#[test]
fn an_exit_verdict_fails_the_unit_with_its_code_and_a_step_that_cannot_run_says_so() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "Two", "Two.");
    rig.function("gate", EXIT_ON_TWO);
    let (mut ws, pool) = rig.open();
    let before = ws.ledger().events().len();
    let key = rig.plan().jobs[2].key.unwrap();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let Outcome::Fail(failure) = runner.run(StepId::CrawlClean, &unit(id)).unwrap() else {
        unreachable!()
    };
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(failure.code, "bad_title");
    assert_eq!(failure.why, "Two is not a title");
    assert_eq!(failure.attempt, 1);
    assert!(!failure.stops_the_run());
    // What this build cannot run says so before it touches anything.
    let err = runner
        .run(StepId::DigestTranslate, &unit(id))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("digest.translate cannot run in this build"),
        "{err}"
    );
    drop(runner);
    assert!(text_of(&rig, id).is_none());
    assert_eq!(
        ws.ledger().failed(&unit(id), StepId::CrawlClean, &key),
        Some(&failure)
    );
    assert_eq!(
        kinds(&ws.ledger().events()[before..]),
        [
            "verdict:exit:bad_title:workspace/gate",
            "artifact:rejected",
            "failed:bad_title",
        ]
    );
}

#[test]
fn a_broken_function_is_a_config_failure_that_names_it() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    rig.function("broken", BROKEN);
    let (mut ws, pool) = rig.open();
    let before = ws.ledger().events().len();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let Outcome::Fail(failure) = runner.run(StepId::CrawlClean, &unit(id)).unwrap() else {
        unreachable!()
    };
    assert!(failure.stops_the_run());
    assert_eq!(failure.kind, FailureKind::Config);
    assert_eq!(failure.code, "lua.crawl.clean.pre");
    assert_eq!(
        failure.why,
        "workspace/broken: functions/broken.lua:1: the tidy function is broken"
    );
    assert_eq!((failure.blame, failure.attempt), (StepId::CrawlClean, 1));
    // Nothing retries it: one event, and no attempt kept.
    assert!(runner.logs.is_empty());
    drop(runner);
    assert_eq!(
        kinds(&ws.ledger().events()[before..]),
        ["failed:lua.crawl.clean.pre"]
    );
}

#[test]
fn a_gate_that_is_not_a_verdict_or_jumps_nowhere_is_a_config_failure() {
    for (gate, why) in [
        (
            r#"return { point = "crawl.clean.gate", gate = function() return { action = "sideways" } end }"#,
            "is not a verdict",
        ),
        (
            r#"return { point = "crawl.clean.gate", gate = function() return "next" end }"#,
            "is not a verdict",
        ),
        (
            r#"return { point = "crawl.clean.gate", gate = function() return { action = "jump", to = "digest.repair" } end }"#,
            "is not a verdict",
        ),
    ] {
        let rig = Rig::new();
        let id = rig.chapter("https://e.com/1", "One", "One.");
        rig.function("gate", gate);
        let (mut ws, pool) = rig.open();
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        let Outcome::Fail(failure) = runner.run(StepId::CrawlClean, &unit(id)).unwrap() else {
            unreachable!()
        };
        assert_eq!(failure.code, "lua.crawl.clean.gate");
        assert!(failure.why.contains(why), "{}", failure.why);
        assert!(
            failure.why.starts_with("workspace/gate: "),
            "{}",
            failure.why
        );
    }
}

#[test]
fn an_input_the_pre_hook_breaks_is_a_contract_failure_that_spends_an_ask() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    rig.function("pre", NOT_AN_INPUT);
    let (mut ws, pool) = rig.open();
    let before = ws.ledger().events().len();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let Outcome::Fail(failure) = runner.run(StepId::CrawlClean, &unit(id)).unwrap() else {
        unreachable!()
    };
    assert_eq!(failure.code, "budget_spent");
    assert!(
        failure
            .why
            .ends_with("contract.CrawlResult: not a CrawlResult: missing field `chapter`"),
        "{}",
        failure.why
    );
    assert_eq!(
        kinds(&ws.ledger().events()[before..]),
        [
            "verdict:retry:contract.CrawlResult:kernel",
            "artifact:rejected",
            "failed:budget_spent"
        ]
    );
}

#[test]
fn a_function_at_another_scope_keeps_the_run_from_starting() {
    let rig = Rig::new();
    rig.function("lines", r#"return { point = "crawl.clean.post", scope = "line", post = function(ctx, line) return line end }"#);
    let err = schedule::open(rig.root.path(), &rig.root.path().join("library"), "mybook")
        .err()
        .unwrap()
        .to_string();
    assert_eq!(
        err,
        "workspace/lines has scope Line, and crawl.clean runs on a chapter"
    );
}

#[test]
fn a_plan_lists_every_step_of_every_chapter_and_where_it_stands() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "One.");
    let two = rig.chapter("https://e.com/2", "Two", "Two.");
    rig.function("gate", EXIT_ON_TWO);
    let plan = rig.plan();
    assert_eq!(plan.chapters, [one, two]);
    assert_eq!(plan.jobs.len(), 2 * 16);
    let of = |plan: &Plan, id: ChapterId, step: StepId| {
        plan.jobs
            .iter()
            .find(|job| job.unit == unit(id) && job.step == step)
            .cloned()
            .unwrap()
    };
    assert_eq!(of(&plan, one, StepId::CrawlFetch).state, State::Unavailable);
    assert_eq!(
        of(&plan, one, StepId::CrawlExtract).state,
        State::Unavailable
    );
    assert_eq!(of(&plan, one, StepId::CrawlClean).state, State::Missing);
    assert_eq!(of(&plan, one, StepId::CrawlClean).asks, 1);
    assert_eq!(
        of(&plan, one, StepId::CrawlClean)
            .key
            .map(|k| k.to_string().len()),
        Some(64)
    );
    assert_eq!(
        of(&plan, one, StepId::DigestTranslate).state,
        State::Unavailable
    );
    assert_eq!(of(&plan, one, StepId::DigestPrepare).state, State::Waiting);
    assert_eq!(of(&plan, one, StepId::DigestAssemble).state, State::Waiting);
    assert_eq!(
        of(&plan, one, StepId::DigestSound).state,
        State::Unavailable
    );
    assert_eq!(of(&plan, one, StepId::RenderSound).state, State::Waiting);
    assert_eq!(of(&plan, two, StepId::RenderSound).state, State::Waiting);
    assert_eq!(of(&plan, two, StepId::MergeMix).state, State::Waiting);
    assert_eq!(of(&plan, two, StepId::CrawlClean).ordinal, 2);
    assert_eq!(
        schedule::summary(&plan, None),
        "2 chapters, 32 jobs: 2 missing, 8 waiting, 22 unavailable"
    );
    let out = schedule::output(&plan, None);
    assert_eq!(out["chapters"][1]["ordinal"], 2);
    let listed = out["jobs"].as_array().unwrap();
    assert_eq!(listed.len(), 10);
    let ready: Vec<_> = listed
        .iter()
        .filter(|job| job["step"] == "crawl.clean")
        .collect();
    assert_eq!(ready.len(), 2);
    assert!(ready
        .iter()
        .all(|job| job["key"].as_str().unwrap().len() == 64));
    assert!(listed
        .iter()
        .filter(|job| {
            job["step"] == "digest.prepare"
                || job["step"] == "digest.assemble"
                || job["step"] == "render.sound"
                || job["step"] == "merge.mix"
        })
        .all(|job| job["state"] == "waiting" && job.get("key").is_none()));

    let report = rig.go();
    assert_eq!((report.ran, report.failed.len()), (1, 1));
    assert_eq!(report.failed[0].0, unit(two));
    assert_eq!(report.failed[0].1.code, "bad_title");
    assert_eq!(report.stopped, None);
    assert_eq!(
        schedule::summary(&plan, Some(&report)),
        "2 chapters: 1 ran, 1 failed"
    );
    assert!(text_of(&rig, one).is_some());
    assert!(text_of(&rig, two).is_none());
    let plan = rig.plan();
    assert_eq!(of(&plan, one, StepId::CrawlClean).state, State::Current);
    assert_eq!(of(&plan, two, StepId::CrawlClean).state, State::Failed);
}

#[test]
fn a_config_failure_stops_the_run_at_its_chapter() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "One.");
    let two = rig.chapter("https://e.com/2", "Two", "Two.");
    let three = rig.chapter("https://e.com/3", "Three", "Three.");
    rig.function(
        "broken",
        r#"
return {
  point = "crawl.clean",
  pre = function(ctx, input)
    if input.title == "Two" then error("the tidy function is broken") end
    return input
  end,
}
"#,
    );
    let report = rig.go();
    assert_eq!(report.ran, 1);
    assert!(report.failed.is_empty());
    let (at, failure) = report.stopped.clone().unwrap();
    assert_eq!(at, unit(two));
    assert_eq!(failure.code, "lua.crawl.clean.pre");
    assert!(text_of(&rig, one).is_some());
    assert!(text_of(&rig, two).is_none());
    assert!(text_of(&rig, three).is_none());
    let plan = rig.plan();
    let states: Vec<State> = plan
        .jobs
        .iter()
        .filter(|job| job.step == StepId::CrawlClean)
        .map(|job| job.state)
        .collect();
    assert_eq!(states, [State::Current, State::Failed, State::Missing]);
    let out = schedule::output(&plan, Some(&report));
    assert_eq!(out["stopped"]["unit"], format!("chapter {two}"));
    assert_eq!(out["stopped"]["kind"], "config");
    assert_eq!(out["failed"], json!([]));
}

#[test]
fn a_changed_function_keeps_the_chapter_current_and_redo_opts_back_in() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    rig.go();
    let before = text_of(&rig, id).unwrap();
    assert_eq!(before.paragraphs, ["One."]);
    let old_key = rig.plan().jobs[2].key.unwrap();
    rig.function("post", POST);
    let clean = rig
        .plan()
        .jobs
        .into_iter()
        .find(|job| job.step == StepId::CrawlClean)
        .unwrap();
    assert_eq!(clean.state, State::Current);
    let report = rig.go();
    assert_eq!((report.ran, report.failed.len()), (0, 0));
    assert_eq!(text_of(&rig, id).unwrap().paragraphs, ["One."]);
    crate::ops::apply(
        rig.root.path(),
        &crate::ops::Op::Redo {
            workspace: "mybook".to_owned(),
            from: StepId::CrawlClean,
            units: vec![unit(id)],
        },
        false,
    )
    .unwrap();
    let report = rig.go();
    assert_eq!((report.ran, report.failed.len()), (1, 0));
    let after = text_of(&rig, id).unwrap();
    assert!(after.paragraphs.last().unwrap().starts_with("closed by"));
    let (ws, _) = rig.open();
    let keys: Vec<Key> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Artifact { record } if record.contract == "SourceText" => Some(record.key),
            _ => None,
        })
        .collect();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], old_key);
    assert_eq!(keys[1], old_key);
    // A binding that names nothing is refused before anything runs.
    rig.setting(
        "bindings",
        json!({ "crawl.clean.post": { "disable": ["workspace/nothing"] } }),
    );
    let err = schedule::open(rig.root.path(), &rig.root.path().join("library"), "mybook")
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains(
            "settings.bindings[\"crawl.clean.post\"]: disable names \"workspace/nothing\""
        ),
        "{err}"
    );
}

#[test]
fn a_range_and_an_until_bound_the_plan() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "One.");
    rig.chapter("https://e.com/2", "Two", "Two.");
    let three = rig.chapter("https://e.com/3", "Three", "Three.");
    let (ws, pool) = rig.open();
    let plan = schedule::plan(&ws, &pool, Some("3"), None, StepId::CrawlClean).unwrap();
    assert_eq!(plan.chapters, [three]);
    assert_eq!(plan.jobs.len(), 3);
    let plan =
        schedule::plan(&ws, &pool, None, Some(&one.to_string()), StepId::CrawlFetch).unwrap();
    assert_eq!(plan.chapters, [one]);
    assert_eq!(plan.jobs.len(), 1);
    // Only the tree: no chapter's job, and no tree to read without a crawler.
    let plan = schedule::plan(&ws, &pool, None, None, StepId::CrawlDiscover).unwrap();
    assert_eq!(plan.chapters.len(), 3);
    assert!(plan.jobs.is_empty());
    assert!(plan.outline.is_none());
    let err = |first, last, until| {
        schedule::plan(&ws, &pool, first, last, until)
            .unwrap_err()
            .to_string()
    };
    assert!(err(Some("https://e.com/9"), None, StepId::MergeMix).contains("is not in the book"));
    assert!(err(Some("3"), Some("1"), StepId::MergeMix).contains("comes before the last"));
}

#[test]
fn a_workspace_with_a_crawler_plans_the_book_first() {
    let rig = Rig::new();
    rig.crawler(&[("functions/toc.lua", TOC)]);
    rig.crawl_to("https://e.com/b");
    let plan = rig.plan();
    let outline = plan.outline.as_ref().unwrap();
    assert_eq!(
        (outline.unit, outline.step),
        (Unit::Book, StepId::CrawlDiscover)
    );
    assert_eq!(outline.state, State::Missing);
    assert!(plan.chapters.is_empty() && plan.jobs.is_empty());
    assert_eq!(
        schedule::summary(&plan, None),
        "crawl.discover on the book is missing; its chapters are unknown until it runs"
    );
    assert_eq!(schedule::output(&plan, None)["outline"]["state"], "missing");
    let plain = Rig::new().plan();
    assert!(plain.outline.is_none());
}

#[test]
fn a_chapter_with_nothing_crawled_waits_and_an_empty_book_plans_nothing() {
    let rig = Rig::new();
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let id = ChapterId::from_url("https://e.com/1");
    let mut book: Book = ws.get(&Unit::Book, None).unwrap().unwrap();
    book.tree.push(Node {
        id: NodeId::Chapter { id },
        kind: NodeKind::Chapter,
        ordinal: 1,
        title: "One".to_owned(),
        url: None,
        chapter: None,
        children: Vec::new(),
    });
    ws.put(&Unit::Book, &book).unwrap();
    drop(ws);
    let plan = rig.plan();
    assert_eq!(plan.jobs.len(), 16);
    assert!(plan
        .jobs
        .iter()
        .all(|job| matches!(job.state, State::Waiting | State::Unavailable)));
    let report = rig.go();
    assert_eq!((report.ran, report.failed.len()), (0, 0));

    let rig = Rig::new();
    let plan = rig.plan();
    assert!(plan.chapters.is_empty() && plan.jobs.is_empty());
    assert_eq!(
        schedule::summary(&plan, None),
        "0 chapters, 0 jobs: no jobs"
    );
    assert_eq!(
        schedule::summary(&plan, Some(&Report::default())),
        "0 chapters: 0 ran, 0 failed"
    );
}

#[test]
fn a_script_step_runs_its_program_end_to_end() {
    let server = Server::start(|_| {
        vec![Answer::page(
            "/b/1",
            &prose("<p>Dòng một.</p><p>Dòng hai.</p>"),
        )]
    });
    let rig = Rig::new();
    let url = format!("{}/b/1", server.base);
    let site = format!("{}/b", server.base);
    let id = rig.chapter(&url, "One", "One.");
    rig.crawler(&[
        ("functions/fetch.lua", PAGE),
        ("functions/extract.lua", TEXT),
    ]);
    rig.crawl_to(&site);
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlFetch, &unit(id))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let record = ws.ledger().current("RawPage", &unit(id)).unwrap();
    let raw: RawPage = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(raw.pages.len(), 1);
    assert_eq!(raw.pages[0].status, 200);
    assert_eq!(raw.pages[0].url, url);
    let body = ws
        .store()
        .get(BlobKind::Text, &raw.pages[0].body.hash)
        .unwrap();
    assert_eq!(
        String::from_utf8(body).unwrap(),
        prose("<p>Dòng một.</p><p>Dòng hai.</p>")
    );
    let json: serde_json::Value = ws.store().get_json(&record.hash).unwrap();
    assert!(json["pages"][0].get("text").is_none());

    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlExtract, &unit(id))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let result: CrawlResult = ws
        .get(&unit(id), Some(StepId::CrawlExtract))
        .unwrap()
        .unwrap();
    assert_eq!(result.chapter, id);
    assert_eq!(result.text, "Dòng một.\nDòng hai.");
    assert_eq!(result.language, "vi");

    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlClean, &unit(id))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let text = text_of(&rig, id).unwrap();
    assert_eq!(text.paragraphs, ["Dòng một.", "Dòng hai."]);
}

#[test]
fn a_page_the_site_does_not_hold_is_stored_with_its_status() {
    let server = Server::start(|_| vec![]);
    let rig = Rig::new();
    let url = format!("{}/b/1", server.base);
    let site = format!("{}/b", server.base);
    let id = rig.chapter(&url, "One", "One.");
    rig.crawler(&[("functions/fetch.lua", PAGE)]);
    rig.crawl_to(&site);
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlFetch, &unit(id))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let record = ws.ledger().current("RawPage", &unit(id)).unwrap();
    let raw: RawPage = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(raw.pages[0].status, 404);
}

#[test]
fn a_program_that_meets_a_network_failure_comes_back_without_a_record() {
    let server = Server::start(|_| {
        vec![Answer {
            path: "/b/1",
            status: 503,
            headers: Vec::new(),
            body: Vec::new(),
        }]
    });
    let rig = Rig::new();
    let url = format!("{}/b/1", server.base);
    let site = format!("{}/b", server.base);
    let id = rig.chapter(&url, "One", "One.");
    rig.crawler(&[("functions/fetch.lua", PAGE)]);
    rig.crawl_to(&site);
    let (mut ws, pool) = rig.open();
    let key = schedule::job(&ws, &pool, &unit(id), 1, StepId::CrawlFetch)
        .unwrap()
        .key
        .unwrap();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlFetch, &unit(id))
        .unwrap();
    let Outcome::Fail(failure) = outcome else {
        panic!("{outcome:?}");
    };
    assert!(failure.comes_back());
    assert_eq!(failure.code, "server_error");
    assert_eq!(failure.blame, StepId::CrawlFetch);
    assert!(!ws
        .ledger()
        .events()
        .iter()
        .any(|event| matches!(&event.kind, LogKind::Failed { .. })));
    assert!(ws
        .ledger()
        .failed(&unit(id), StepId::CrawlFetch, &key)
        .is_none());
    assert!(ws.ledger().current("RawPage", &unit(id)).is_none());
}

#[test]
fn a_program_that_reaches_without_declaring_is_told_what_to_declare() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    let fetch = r#"return { point = "crawl.fetch", program = function(ctx) local c = ctx return { pages = { c.http.get(ctx.input.chapter.url) } } end }"#;
    rig.crawler(&[("functions/fetch.lua", fetch)]);
    rig.crawl_to("https://e.com/b");
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlFetch, &unit(id))
        .unwrap();
    let Outcome::Fail(failure) = outcome else {
        panic!("{outcome:?}");
    };
    assert!(failure.stops_the_run());
    assert_eq!(failure.code, "lua.crawl.fetch.program");
    assert!(
        failure.why.contains("needs `http = true` in the module"),
        "{}",
        failure.why
    );
}

#[test]
fn the_book_unit_is_told_it_is_a_book() {
    let rig = Rig::new();
    rig.crawler(&[(
        "functions/toc.lua",
        r#"return { point = "crawl.discover", program = function(ctx) return { title = ctx.step.scope, source = ctx.input.crawl.site, tree = {} } end }"#,
    )]);
    rig.crawl_to("https://e.com/b");
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlDiscover, &Unit::Book)
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let book: Book = ws
        .get(&Unit::Book, Some(StepId::CrawlDiscover))
        .unwrap()
        .unwrap();
    assert_eq!(book.title, "book");
    assert_eq!(book.source, "https://e.com/b");
    let count = |ws: &Workspace| {
        ws.ledger()
            .events()
            .iter()
            .filter(|event| {
                matches!(
                    &event.kind,
                    LogKind::Artifact { record } if record.step == Some(StepId::CrawlDiscover)
                )
            })
            .count()
    };
    assert_eq!(count(&ws), 1);
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlDiscover, &Unit::Book)
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    assert_eq!(count(&ws), 1);
    rig.setting("crawl.site", json!("https://e.com/c"));
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlDiscover, &Unit::Book)
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    assert_eq!(count(&ws), 2);
}

#[test]
fn complaint_skips_trailing_next_verdicts() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    let (mut ws, pool) = rig.open();
    let unit = unit(id);
    let key = Key::from(crate::keys::sha256(b"test"));
    ws.ledger_mut()
        .append(LogKind::Verdict {
            unit,
            step: StepId::DigestSound,
            attempt: 5,
            key,
            action: crate::failure::Action::Retry,
            code: Some("bad_placement".to_owned()),
            why: Some("a sound cue is misplaced".to_owned()),
            by: Some("core/sound".to_owned()),
        })
        .unwrap();
    ws.ledger_mut()
        .append(LogKind::Verdict {
            unit,
            step: StepId::DigestSound,
            attempt: 5,
            key,
            action: crate::failure::Action::Next,
            code: None,
            why: None,
            by: Some("adapter:test/sound".to_owned()),
        })
        .unwrap();
    let runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.complaint(&unit, StepId::DigestSound).as_deref(),
        Some("bad_placement: a sound cue is misplaced")
    );
}
