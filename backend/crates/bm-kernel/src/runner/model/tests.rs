use super::*;
use crate::contracts::{ChapterText, TextSlice, TranslatedText};
use crate::conductor::Conductor;
use crate::ops::Op;
use crate::runner::schedule::{self, State};
use crate::runner::{lay, Laying};
use crate::testkit::{
    unit, Answer, Rig, Server, REPAIR, RETRY_ONCE, SERVER_ANSWER, TRANSLATE,
};
use crate::workspace::Workspace;

fn replying(content: &str) -> Answer {
    let body = SERVER_ANSWER.replace("__CONTENT__", &serde_json::to_string(content).unwrap());
    Answer {
        path: "/v1/chat/completions",
        status: 200,
        headers: Vec::new(),
        body: body.into_bytes(),
    }
}

fn error(status: u16, body: &str) -> Answer {
    Answer {
        path: "/v1/chat/completions",
        status,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    }
}

fn with_provider(rig: &Rig, server: &Server) {
    rig.provider_at(&format!("{}/v1", server.base));
    for language in ["en", "vi"] {
        let adapter = rig
            .root
            .path()
            .join("origins")
            .join("adapters")
            .join(language);
        std::fs::create_dir_all(&adapter).unwrap();
        std::fs::write(
            adapter.join("manifest.lua"),
            format!("return {{ name = \"{language}\", functions = {{}} }}\n"),
        )
        .unwrap();
    }
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.secrets_mut().set("openrouter", "sk-test").unwrap();
}

fn stored_call(ws: &Workspace, part: u16) -> Value {
    let call = ws
        .ledger()
        .events()
        .iter()
        .rev()
        .find_map(|event| match &event.kind {
            LogKind::Call { part: at, call, .. } if *at == part => Some(*call),
            _ => None,
        })
        .unwrap();
    ws.store().get_json(&call).unwrap()
}

#[test]
fn a_model_step_asks_once_per_part_and_joins_the_answers() {
    let rig = Rig::new();
    let server = Server::start(|_| vec![replying(r#"{"text":"Bản dịch."}"#)]);
    with_provider(&rig, &server);
    rig.function("translate", TRANSLATE);
    rig.setting("digest.part_chars", json!(40));
    rig.setting("language.target", json!("en"));
    let text = "Câu thứ nhất đây.\nCâu thứ hai đây.\nCâu thứ ba đây.";
    let id = rig.seed_source(text);
    let cuts = parts::cut(text, 40);
    assert!(cuts.len() > 1, "{cuts:?}");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestTranslate, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let translated: TranslatedText = ws
        .get(&unit(id), Some(StepId::DigestTranslate))
        .unwrap()
        .unwrap();
    assert_eq!(translated.parts.len(), cuts.len());
    for (slice, range) in translated.parts.iter().zip(&cuts) {
        assert_eq!((slice.start, slice.end), (range.start, range.end));
        assert_eq!(slice.text, "Bản dịch.");
    }
    assert_eq!(translated.parts.first().unwrap().start, 0);
    assert_eq!(translated.parts.last().unwrap().end, text.len());
    assert_eq!(translated.joined, vec!["Bản dịch."; cuts.len()].join("\n"));
    assert_eq!(server.hits(), cuts.len());
    let calls: Vec<_> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Call {
                part,
                attempt,
                tokens_in,
                tokens_out,
                verdict,
                ..
            } => Some((*part, *attempt, *tokens_in, *tokens_out, *verdict)),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), cuts.len());
    for (at, call) in calls.iter().enumerate() {
        assert_eq!(call, &(at as u16 + 1, 1, 12, 4, Action::Next));
    }
}

#[test]
fn repair_reads_the_translation_when_there_is_one_and_the_source_otherwise() {
    let source = "Dòng một.\nDòng hai.\nDòng ba.";
    // With a translation.
    let rig = Rig::new();
    let server = Server::start(|_| vec![replying(r#"{"text":"Đã sửa.","edits":[]}"#)]);
    with_provider(&rig, &server);
    rig.function("repair", REPAIR);
    rig.setting("language.target", json!("en"));
    let id = rig.seed_source(source);
    let joined = "Bản dịch một.\nBản dịch hai.\nBản dịch ba.".to_owned();
    {
        let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
        ws.seed(
            StepId::DigestTranslate,
            &unit(id),
            &TranslatedText {
                chapter: id,
                parts: vec![TextSlice {
                    start: 0,
                    end: joined.len(),
                    text: joined.clone(),
                }],
                joined: joined.clone(),
            },
        )
        .unwrap();
    }
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestRepair, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let text: ChapterText = ws
        .get(&unit(id), Some(StepId::DigestRepair))
        .unwrap()
        .unwrap();
    assert_eq!(text.language, "en");
    let call = stored_call(&ws, 1);
    let user = call["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("Bản dịch một."), "{user}");
    assert!(user.contains("Bản dịch ba."), "{user}");
    drop(ws);

    // Without a translation: the source.
    let rig = Rig::new();
    let server = Server::start(|_| vec![replying(r#"{"text":"Đã sửa.","edits":[]}"#)]);
    with_provider(&rig, &server);
    rig.function("repair", REPAIR);
    rig.setting("language.target", json!("en"));
    let id = rig.seed_source(source);
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestRepair, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let text: ChapterText = ws
        .get(&unit(id), Some(StepId::DigestRepair))
        .unwrap()
        .unwrap();
    assert_eq!(text.language, "vi");
    let call = stored_call(&ws, 1);
    let user = call["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("Dòng một."), "{user}");
    assert!(user.contains("Dòng ba."), "{user}");
}

#[test]
fn a_retry_asks_that_part_again_with_the_feedback() {
    let rig = Rig::new();
    let server = Server::start(|_| vec![replying(r#"{"text":"Đã sửa.","edits":[]}"#)]);
    with_provider(&rig, &server);
    rig.function("repair", REPAIR);
    rig.function("retry", RETRY_ONCE);
    rig.setting("language.target", json!("en"));
    let id = rig.seed_source("Dòng một.\nDòng hai.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestRepair, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(server.hits(), 2);
    let calls: Vec<_> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Call {
                call,
                attempt,
                verdict,
                ..
            } => Some((*call, *attempt, *verdict)),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2);
    assert_eq!((calls[0].1, calls[0].2), (1, Action::Retry));
    assert_eq!((calls[1].1, calls[1].2), (2, Action::Next));
    let second: Value = ws.store().get_json(&calls[1].0).unwrap();
    let user = second["messages"][1]["content"].as_str().unwrap();
    assert!(user.ends_with("It was refused: More care."), "{user}");
    let text: ChapterText = ws
        .get(&unit(id), Some(StepId::DigestRepair))
        .unwrap()
        .unwrap();
    assert_eq!(text.paragraphs, ["Đã sửa."]);
}

#[test]
fn a_context_failure_halves_the_part_twice_at_most() {
    let rig = Rig::new();
    let server = Server::start(|_| {
        vec![Answer {
            path: "/v1/chat/completions",
            status: 400,
            headers: Vec::new(),
            body: br#"{"error":{"message":"This model's maximum context length is 8192 tokens"}}"#
                .to_vec(),
        }]
    });
    with_provider(&rig, &server);
    rig.function("repair", REPAIR);
    rig.setting("digest.part_chars", json!(40));
    rig.setting("language.target", json!("en"));
    let text = "Câu một. Câu hai. Câu ba. Câu bốn. Câu năm. Câu sáu. Câu bảy. Câu tám.";
    let id = rig.seed_source(text);
    assert_eq!(parts::cut(text, 40).len(), 2);
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let Outcome::Fail(failure) = runner.run(StepId::DigestRepair, &unit(id)).unwrap() else {
        panic!("repair passed");
    };
    drop(runner);
    assert_eq!(failure.kind, FailureKind::Context);
    assert_eq!(failure.code, "too_long");
    assert!(
        failure
            .why
            .ends_with("; raise context.window or lower digest.part_chars"),
        "{}",
        failure.why
    );
    assert_eq!(server.hits(), 3);
    assert!(ws
        .get::<ChapterText>(&unit(id), Some(StepId::DigestRepair))
        .unwrap()
        .is_none());
    assert!(!ws.ledger().events().iter().any(|event| matches!(
        &event.kind,
        LogKind::Artifact { record }
            if record.contract == "ChapterText" && record.status == Status::Accepted
    )));
}

#[test]
fn a_call_is_recorded_and_shown_as_the_model_received_it() {
    let rig = Rig::new();
    let server = Server::start(|_| vec![replying(r#"{"text":"Đã sửa.","edits":[]}"#)]);
    with_provider(&rig, &server);
    rig.function("repair", REPAIR);
    rig.setting("language.target", json!("en"));
    let id = rig.seed_source("Câu một.\nCâu hai.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestRepair, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    drop(ws);
    let conductor = Conductor::new(rig.root.path(), &rig.root.path().join("library"));
    let shown = conductor
        .apply(
            &Op::Read {
                workspace: "mybook".to_owned(),
                query: "prompt".to_owned(),
                args: json!({ "chapter": "1", "step": "digest.repair", "part": 1 }),
            },
            false,
        )
        .unwrap();
    assert_eq!(shown.output["model"], "x/a");
    let messages = shown.output["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "system");
    let system = messages[0]["content"].as_str().unwrap();
    assert!(
        !system.contains("Answer with one JSON value and nothing else."),
        "a provider with json = none gets no JSON line: {system}"
    );
    assert!(
        system.contains("Translate to the target language."),
        "{system}"
    );
    assert_eq!(messages[1]["role"], "user");
    let user = messages[1]["content"].as_str().unwrap();
    assert!(user.contains("Câu một."), "{user}");
    let err = conductor
        .apply(
            &Op::Read {
                workspace: "mybook".to_owned(),
                query: "prompt".to_owned(),
                args: json!({ "chapter": "1", "step": "digest.repair", "part": 9 }),
            },
            false,
        )
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "no call of digest.repair on chapter 1 part 9"
    );
}

#[test]
fn adapter_and_workspace_prompt_blocks_override_core_and_each_other() {
    let rig = Rig::new();
    rig.core();
    let server = Server::start(|_| vec![replying(r#"{"text":"One line.","edits":[]}"#)]);
    with_provider(&rig, &server);
    rig.adapter_script(
        "fantasy",
        "rules",
        r#"return {
  point = "digest.repair",
  prompt = {
    { name = "how", order = 10, text = "ADAPTER HOW" },
    { name = "adapter_note", order = 30, text = "ADAPTER NOTE" },
  },
}"#,
    );
    rig.setting("language.adapter", json!("fantasy"));
    rig.setting("language.target", json!("en"));
    rig.function(
        "book_prompt",
        r#"return {
  point = "digest.repair",
  prompt = {
    { name = "how", order = 10, text = "BOOK HOW" },
    { name = "book_note", order = 20, text = "BOOK NOTE" },
  },
}"#,
    );
    let id = rig.seed_source("One line.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestRepair, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let call = stored_call(&ws, 1);
    let system = call["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("BOOK HOW"), "{system}");
    assert!(system.contains("ADAPTER NOTE"), "{system}");
    assert!(system.contains("BOOK NOTE"), "{system}");
    assert!(!system.contains("ADAPTER HOW"), "{system}");
    assert!(!system.contains("Proofread the text."), "{system}");
    let how = system.find("BOOK HOW").unwrap();
    let book = system.find("BOOK NOTE").unwrap();
    let adapter = system.find("ADAPTER NOTE").unwrap();
    assert!(how < book && book < adapter, "{system}");
}

#[test]
fn a_workspace_with_no_provider_cannot_run_a_model_step() {
    let rig = Rig::new();
    rig.function("repair", REPAIR);
    let id = rig.seed_source("Dòng một.\nDòng hai.");
    let (ws, pool) = rig.open();
    assert!(matches!(
        lay(&ws, &pool, &unit(id), StepId::DigestRepair).unwrap(),
        Laying::Unavailable
    ));
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestRepair).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestRepair)
        .unwrap();
    assert_eq!(job.state, State::Unavailable);
    assert!(
        schedule::summary(&plan, None).contains("unavailable"),
        "{}",
        schedule::summary(&plan, None)
    );
}

#[test]
fn translate_is_skipped_when_the_languages_are_the_same() {
    let rig = Rig::new();
    let server = Server::start(|_| Vec::new());
    with_provider(&rig, &server);
    rig.function("translate", TRANSLATE);
    rig.seed_source("Câu một. Câu hai.");
    for target in ["", "vi"] {
        rig.setting("language.target", json!(target));
        let (ws, pool) = rig.open();
        let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestTranslate).unwrap();
        let job = plan
            .jobs
            .iter()
            .find(|job| job.step == StepId::DigestTranslate)
            .unwrap();
        assert_eq!(job.state, State::Skipped, "target {target:?}");
        assert!(job.key.is_none());
        assert_eq!(job.attempts, 0);
        assert_eq!(job.asks, 0);
        assert!(job.failure.is_none());
        let summary = schedule::summary(&plan, None);
        assert!(summary.ends_with("; 1 skipped"), "{summary}");
    }
    rig.setting("language.target", json!(""));
    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestTranslate).unwrap();
    plan.jobs.retain(|job| job.step == StepId::DigestTranslate);
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert_eq!((report.ran, report.failed.len()), (0, 0));
    assert_eq!(server.hits(), 0);
    drop(ws);

    rig.setting("language.target", json!("en"));
    let (ws, pool) = rig.open();
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestTranslate).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestTranslate)
        .unwrap();
    assert_eq!(job.state, State::Missing);
    let summary = schedule::summary(&plan, None);
    assert!(!summary.contains("skipped"), "{summary}");
    assert!(summary.contains("1 missing"), "{summary}");
}

#[test]
fn the_judge_is_skipped_while_the_feature_is_off() {
    let rig = Rig::new();
    let server = Server::start(|_| Vec::new());
    with_provider(&rig, &server);
    rig.seed_source("Câu một. Câu hai.");
    let (ws, pool) = rig.open();
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestJudge).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestJudge)
        .unwrap();
    assert_eq!(job.state, State::Skipped);
    drop(ws);
    rig.setting("features.judge", json!(true));
    let (ws, pool) = rig.open();
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestJudge).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestJudge)
        .unwrap();
    assert_eq!(job.state, State::Waiting);
}

#[test]
fn a_rate_limited_designated_route_fails_over_without_spending_a_retry() {
    let rig = Rig::new();
    let primary = Server::start(|_| {
        vec![error(
            429,
            r#"{"error":{"message":"rate limited"}}"#,
        )]
    });
    let fallback = Server::start(|_| vec![replying(r#"{"text":"Bản dịch."}"#)]);
    with_provider(&rig, &primary);
    let dir = rig.root.path().join(".bm");
    std::fs::write(
        dir.join("llm.json"),
        json!({
            "providers": {
                "test": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", primary.base),
                    "api_key": "sk-test",
                    "model": "x/a"
                },
                "backup": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", fallback.base),
                    "api_key": "sk-test",
                    "model": "x/a"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    rig.function("translate", TRANSLATE);
    rig.setting("language.target", json!("en"));
    rig.setting(
        "models.default",
        json!({ "provider": "test", "model": "x/a" }),
    );
    rig.setting(
        "models.steps",
        json!({
            "digest.translate": {
                "model": { "provider": "test", "model": "x/a" },
                "fallback": { "provider": "backup", "model": "x/a" }
            }
        }),
    );
    let id = rig.seed_source("Câu thứ nhất.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestTranslate, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(primary.hits(), 1);
    assert_eq!(fallback.hits(), 1);
    let events = ws.ledger().events();
    let route_attempts: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::RouteAttempt {
                error_code,
                provider,
                ..
            } => Some((provider.as_str(), error_code.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(route_attempts, [("test", "rate_limited")]);
    let calls: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Call {
                provider,
                tier,
                requested_model,
                verdict,
                ..
            } => Some((
                provider.as_str(),
                tier.as_str(),
                requested_model.as_deref(),
                *verdict,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        [("backup", "fallback", Some("x/a"), Action::Next)]
    );
    assert!(!events
        .iter()
        .any(|event| matches!(event.kind, LogKind::Call { verdict: Action::Retry, .. })));
}

#[test]
fn all_rate_limited_routes_return_a_rate_failure_with_both_attempts_recorded() {
    let rig = Rig::new();
    let primary = Server::start(|_| {
        vec![error(
            429,
            r#"{"error":{"message":"rate limited"}}"#,
        )]
    });
    let backup = Server::start(|_| {
        vec![error(
            429,
            r#"{"error":{"message":"rate limited"}}"#,
        )]
    });
    with_provider(&rig, &primary);
    let dir = rig.root.path().join(".bm");
    std::fs::write(
        dir.join("llm.json"),
        json!({
            "providers": {
                "test": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", primary.base),
                    "api_key": "sk-test",
                    "model": "x/a"
                },
                "backup": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", backup.base),
                    "api_key": "sk-test",
                    "model": "x/a"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    rig.function("translate", TRANSLATE);
    rig.setting("language.target", json!("en"));
    rig.setting(
        "models.default",
        json!({ "provider": "test", "model": "x/a" }),
    );
    rig.setting(
        "models.steps",
        json!({
            "digest.translate": {
                "model": { "provider": "test", "model": "x/a" },
                "fallback": { "provider": "backup", "model": "x/a" }
            }
        }),
    );
    let id = rig.seed_source("Câu thứ nhất.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let Outcome::Fail(failure) = runner.run(StepId::DigestTranslate, &unit(id)).unwrap() else {
        panic!("expected failure");
    };
    drop(runner);
    assert_eq!(failure.kind, FailureKind::Rate);
    assert!(failure.comes_back());
    assert_eq!(primary.hits(), 1);
    assert_eq!(backup.hits(), 1);
    let attempts = ws
        .ledger()
        .events()
        .iter()
        .filter(|event| matches!(event.kind, LogKind::RouteAttempt { .. }))
        .count();
    assert_eq!(attempts, 2);
}

#[test]
fn a_preblocked_route_is_skipped_without_a_call() {
    let rig = Rig::new();
    let primary = Server::start(|_| vec![replying(r#"{"text":"Bản dịch."}"#)]);
    let backup = Server::start(|_| vec![replying(r#"{"text":"Bản dịch dự phòng."}"#)]);
    with_provider(&rig, &primary);
    let dir = rig.root.path().join(".bm");
    std::fs::write(
        dir.join("llm.json"),
        json!({
            "providers": {
                "test": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", primary.base),
                    "api_key": "sk-test",
                    "model": "x/a"
                },
                "backup": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", backup.base),
                    "api_key": "sk-test",
                    "model": "x/a"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    rig.function("translate", TRANSLATE);
    rig.setting("language.target", json!("en"));
    rig.setting(
        "models.default",
        json!({ "provider": "test", "model": "x/a" }),
    );
    rig.setting(
        "models.steps",
        json!({
            "digest.translate": {
                "model": { "provider": "test", "model": "x/a" },
                "fallback": { "provider": "backup", "model": "x/a" }
            }
        }),
    );
    let id = rig.seed_source("Câu thứ nhất.");
    let (mut ws, pool) = rig.open();
    pool.set_route_health(json!({
        "providers": {
            "test": { "key": { "kind": "invalid" } }
        }
    }))
    .unwrap();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestTranslate, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(primary.hits(), 0);
    assert_eq!(backup.hits(), 1);
    let calls: Vec<_> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Call { provider, tier, .. } => {
                Some((provider.as_str(), tier.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(calls, [("backup", "fallback")]);
}

#[test]
fn request_hook_edits_are_preserved_across_route_failover() {
    let rig = Rig::new();
    let primary = Server::start(|_| {
        vec![error(429, r#"{"error":{"message":"rate limited"}}"#)]
    });
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_bg = std::sync::Arc::clone(&seen);
    let fallback = Server::responding(move |_, request| {
        seen_bg.lock().unwrap().push(request.clone());
        vec![replying(r#"{"text":"Bản dịch."}"#)]
    });
    with_provider(&rig, &primary);
    let dir = rig.root.path().join(".bm");
    std::fs::write(
        dir.join("llm.json"),
        json!({
            "providers": {
                "test": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", primary.base),
                    "api_key": "sk-test",
                    "model": "x/a"
                },
                "backup": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", fallback.base),
                    "api_key": "sk-test",
                    "model": "x/a"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    rig.function("translate", TRANSLATE);
    rig.function(
        "edit_request",
        r#"return { point = "digest.translate.request", request = function(ctx, request)
  request.temperature = 0.9
  request.max_out = 2345
  return request
end }"#,
    );
    rig.setting("language.target", json!("en"));
    rig.setting(
        "models.default",
        json!({ "provider": "test", "model": "x/a" }),
    );
    rig.setting(
        "models.steps",
        json!({
            "digest.translate": {
                "model": { "provider": "test", "model": "x/a" },
                "fallback": { "provider": "backup", "model": "x/a" }
            }
        }),
    );
    let id = rig.seed_source("Câu thứ nhất.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestTranslate, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let bodies = seen.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["temperature"], 0.9);
    assert_eq!(bodies[0]["max_tokens"], 2345);
}
