use super::schedule::{self, Plan, Report, State};
use super::*;
use crate::book::{Book, Node, NodeId, NodeKind};
use crate::contracts::SourceText;
use crate::ids::ChapterId;
use crate::ledger::LogEvent;

const PRE: &str = r#"
return {
  point = "crawl.clean", params = { note = " [fixed]" },
  pre = function(ctx, input)
    ctx.log("pre on " .. ctx.step.step)
    ctx.warn("pre.ran", ctx.params.note)
    return { chapter = input.chapter, url = input.url, title = input.title,
             text = input.text .. ctx.params.note, language = input.language }
  end,
}
"#;

const POST: &str = r#"
return {
  point = "crawl.clean.post",
  post = function(ctx, output, input)
    assert(ctx.input.url == input.url, "the input is in the context")
    assert(ctx.artifacts.CrawlResult.title == input.title, "artifacts by contract")
    assert(ctx.book.Book.title == "mybook" and ctx.book.Cast.version == 0, "the book and the cast")
    assert(ctx.settings.crawl.crawler == "" and ctx.step.scope == "chapter", "settings and scope")
    assert(ctx.step.unit == "chapter " .. input.chapter and ctx.step.part == nil, "the unit")
    output.paragraphs[#output.paragraphs + 1] = "closed by " .. ctx.step.step
    return output
  end,
}
"#;

const GATE: &str = r#"
return {
  point = "crawl.clean.gate",
  gate = function(ctx, output)
    ctx.log(#output.paragraphs .. " paragraphs, attempt " .. ctx.step.attempt)
    ctx.warn("rolled", tostring(ctx.rand(5)))
    return { action = "next" }
  end,
}
"#;

const RETRY: &str = r#"
return {
  point = "crawl.clean.gate",
  gate = function(ctx)
    ctx.log("attempt " .. ctx.step.attempt .. " feedback " .. table.concat(ctx.feedback, "|"))
    return { action = "retry", code = "thin", feedback = "more", why = "too thin on attempt " .. ctx.step.attempt }
  end,
}
"#;

const EXIT_ON_TWO: &str = r#"
return {
  point = "crawl.clean.gate",
  gate = function(ctx, output)
    if output.title == "Two" then
      return { action = "exit", code = "bad_title", why = "Two is not a title" }
    end
    return { action = "next" }
  end,
}
"#;

const BROKEN: &str = r#"return { point = "crawl.clean", pre = function(ctx) error("the tidy function is broken") end }"#;

const NOT_AN_INPUT: &str =
    r#"return { point = "crawl.clean", pre = function() return { text = "x" } end }"#;

/// A root with the core origin and a workspace named `mybook`.
struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Rig {
        let root = tempfile::tempdir().unwrap();
        let core = root.path().join("origins").join("core");
        std::fs::create_dir_all(&core).unwrap();
        std::fs::write(
            core.join("manifest.lua"),
            "return { name = \"core\", version = \"1.0.0\", functions = {} }\n",
        )
        .unwrap();
        Workspace::create(root.path(), "mybook").unwrap();
        Rig { root }
    }

    /// Puts a chapter in the book the way `crawl.extract` will: a node in the
    /// tree, and a `CrawlResult` for it.
    fn chapter(&self, url: &str, title: &str, text: &str) -> ChapterId {
        let mut ws = Workspace::open(self.root.path(), "mybook").unwrap();
        let id = ChapterId::from_url(url);
        let mut book: Book = ws.get(&Unit::Book, None).unwrap().unwrap();
        if !book.chapters().contains(&id) {
            let ordinal = book.chapters().len() as u32 + 1;
            book.tree.push(Node {
                id: NodeId::Chapter { id },
                kind: NodeKind::Chapter,
                ordinal,
                title: title.to_owned(),
                url: Some(url.to_owned()),
                chapter: None,
                children: Vec::new(),
            });
            ws.put(&Unit::Book, &book).unwrap();
        }
        ws.seed(
            StepId::CrawlExtract,
            &Unit::Chapter { id },
            &CrawlResult {
                chapter: id,
                url: url.to_owned(),
                title: title.to_owned(),
                text: text.to_owned(),
                language: "en".to_owned(),
            },
        )
        .unwrap();
        id
    }

    /// Ships a function the workspace does not attach: a binding reaches it by id.
    fn opt_in(&self, name: &str, source: &str) {
        std::fs::write(
            self.root
                .path()
                .join("workspaces")
                .join("mybook")
                .join("functions")
                .join(format!("{name}.lua")),
            source,
        )
        .unwrap();
    }

    /// Gives the workspace a function and lists it in its manifest.
    fn function(&self, name: &str, source: &str) {
        let at = self
            .root
            .path()
            .join("workspaces")
            .join("mybook")
            .join("functions");
        std::fs::write(at.join(format!("{name}.lua")), source).unwrap();
        let mut listed: Vec<String> = std::fs::read_dir(&at)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".lua") && name != "manifest.lua")
            .map(|name| format!("{:?}", format!("functions/{name}")))
            .collect();
        listed.sort();
        let text = format!(
            "return {{ name = \"mybook\", functions = {{{}}} }}\n",
            listed.join(", ")
        );
        std::fs::write(at.join("manifest.lua"), text).unwrap();
    }

    fn setting(&self, path: &str, value: Value) {
        let mut ws = Workspace::open(self.root.path(), "mybook").unwrap();
        let mut settings = ws.settings().clone();
        settings.set(path, value).unwrap();
        ws.set_settings(settings).unwrap();
    }

    fn open(&self) -> (Workspace, Pool) {
        schedule::open(
            self.root.path(),
            &self.root.path().join("origins"),
            "mybook",
        )
        .unwrap()
    }

    fn plan(&self) -> Plan {
        let (ws, pool) = self.open();
        schedule::plan(&ws, &pool, None, None, StepId::MergeMix).unwrap()
    }

    fn go(&self) -> Report {
        let (mut ws, pool) = self.open();
        let plan = schedule::plan(&ws, &pool, None, None, StepId::MergeMix).unwrap();
        schedule::go(&mut ws, &pool, &plan).unwrap()
    }

    fn events(&self) -> Vec<LogEvent> {
        let (ws, _) = self.open();
        ws.ledger().events().to_vec()
    }
}

fn unit(id: ChapterId) -> Unit {
    Unit::Chapter { id }
}

fn text_of(rig: &Rig, id: ChapterId) -> Option<SourceText> {
    let (ws, _) = rig.open();
    ws.get(&unit(id), Some(StepId::CrawlClean)).unwrap()
}

/// The events by kind, as `artifact:accepted` and the like.
fn kinds(events: &[LogEvent]) -> Vec<String> {
    events
        .iter()
        .map(|event| match &event.kind {
            LogKind::Op { .. } => "op".to_owned(),
            LogKind::Artifact { record } => format!("artifact:{:?}", record.status).to_lowercase(),
            LogKind::Verdict {
                action, code, by, ..
            } => format!(
                "verdict:{}:{}:{}",
                action.name(),
                code.as_deref().unwrap_or("-"),
                by.as_deref().unwrap_or("kernel")
            ),
            LogKind::Failed { failure, .. } => format!("failed:{}", failure.code),
        })
        .collect()
}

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
        ["verdict:next:-:workspace:mybook/gate", "artifact:accepted",]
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
        ws.ledger().current("CrawlResult", &unit(id)).unwrap().key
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
            "verdict:retry:thin:workspace:mybook/retry",
            "artifact:rejected",
            "verdict:retry:thin:workspace:mybook/retry",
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
            "verdict:exit:bad_title:workspace:mybook/gate",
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
        "workspace:mybook/broken: functions/broken.lua:1: the tidy function is broken"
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
            "the jump table does not hold",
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
            failure.why.starts_with("workspace:mybook/gate: "),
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
    let err = schedule::open(rig.root.path(), &rig.root.path().join("origins"), "mybook")
        .err()
        .unwrap()
        .to_string();
    assert_eq!(
        err,
        "workspace:mybook/lines has scope Line, and crawl.clean runs on a chapter"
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
    assert_eq!(of(&plan, two, StepId::MergeMix).state, State::Unavailable);
    assert_eq!(of(&plan, two, StepId::CrawlClean).ordinal, 2);
    assert_eq!(
        schedule::summary(&plan, None),
        "2 chapters, 32 jobs: 2 missing, 30 unavailable"
    );
    let out = schedule::output(&plan, None);
    assert_eq!(out["chapters"][1]["ordinal"], 2);
    let listed = out["jobs"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed
        .iter()
        .all(|job| job["step"] == "crawl.clean" && job["key"].as_str().unwrap().len() == 64));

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
fn a_changed_function_makes_the_chapter_stale_and_the_old_artifact_stays() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    rig.go();
    let before = text_of(&rig, id).unwrap();
    assert_eq!(before.paragraphs, ["One."]);
    let old_key = rig.plan().jobs[2].key.unwrap();
    rig.opt_in("post", POST);
    rig.setting(
        "bindings",
        json!({ "crawl.clean.post": { "add": [{ "use": "workspace:mybook/post" }] } }),
    );
    let clean = rig
        .plan()
        .jobs
        .into_iter()
        .find(|job| job.step == StepId::CrawlClean)
        .unwrap();
    assert_eq!(clean.state, State::Stale);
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
    assert_eq!(keys, [old_key, rig.plan().jobs[2].key.unwrap()]);
    // A binding that names nothing is refused before anything runs.
    rig.setting(
        "bindings",
        json!({ "crawl.clean.post": { "disable": ["workspace:mybook/nothing"] } }),
    );
    let err = schedule::open(rig.root.path(), &rig.root.path().join("origins"), "mybook")
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains(
            "settings.bindings[\"crawl.clean.post\"]: disable names \"workspace:mybook/nothing\""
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
    let plan = schedule::plan(&ws, &pool, Some(three), None, StepId::CrawlClean).unwrap();
    assert_eq!(plan.chapters, [three]);
    assert_eq!(plan.jobs.len(), 3);
    let plan = schedule::plan(&ws, &pool, None, Some(one), StepId::CrawlFetch).unwrap();
    assert_eq!(plan.chapters, [one]);
    assert_eq!(plan.jobs.len(), 1);
    let err = |first, last, until| {
        schedule::plan(&ws, &pool, first, last, until)
            .unwrap_err()
            .to_string()
    };
    assert!(err(
        Some(ChapterId::from_url("https://e.com/9")),
        None,
        StepId::MergeMix
    )
    .contains("is not in the book"));
    assert!(err(None, None, StepId::CrawlDiscover)
        .contains("crawl.discover is not on a chapter's path"));
    assert!(err(Some(three), Some(one), StepId::MergeMix).contains("comes before the last"));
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
