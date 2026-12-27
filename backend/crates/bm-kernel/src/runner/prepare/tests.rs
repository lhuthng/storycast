use super::*;
use crate::chain::Chain;
use crate::contracts::EventType;
use crate::contracts::{ChapterText, Judgment, PreparedPart, TranslatedText};
use crate::failure::FailureKind;
use crate::ids::{ChapterId, EventId, PartId, Unit};
use crate::conductor::Conductor;
use crate::ledger::{LogKind, Status};
use crate::lua::{Context as Call, Said};
use crate::ops::Op;
use crate::runner::schedule::{self, State};
use crate::runner::Outcome;
use crate::script::Prompt;
use crate::steps::{Hook, StepId};
use crate::testkit::{unit, Answer, Rig, Server, REPAIR, SERVER_ANSWER, TRANSLATE};
use crate::workspace::Workspace;
use std::cell::RefCell;
use std::rc::Rc;

const JUDGE: &str = r#"
return {
  point = "digest.judge",
  prompt = { { name = "how", order = 10, text = "Judge the text of this part." } },
  post = function(ctx, raw) return { accepted = raw.accepted, findings = raw.findings } end,
  gate = function(ctx, output)
    if not output.accepted then
      return { action = "exit", code = "rejected_part", why = "the judge rejected the part" }
    end
    return { action = "next" }
  end,
}
"#;

fn replying(content: &str) -> Answer {
    let body = SERVER_ANSWER.replace("__CONTENT__", &serde_json::to_string(content).unwrap());
    Answer {
        path: "/v1/chat/completions",
        status: 200,
        headers: Vec::new(),
        body: body.into_bytes(),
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

fn lua_part(function: &crate::script::Script, hook: Hook) -> mlua::Function {
    match hook {
        Hook::Prompt => match &function.parts.prompt {
            Some(Prompt::Built(f)) => f.clone(),
            _ => panic!("{} has no prompt", function.id),
        },
        Hook::Post => function.parts.post.clone().expect("post"),
        Hook::Gate => function.parts.gate.clone().expect("gate"),
        _ => panic!("no part for {hook:?}"),
    }
}

fn lua_call(
    pool: &Chain,
    function: &crate::script::Script,
    hook: Hook,
    input: &Value,
    settings: &Value,
    args: &[Value],
) -> Value {
    let vm = pool.vm(function);
    let said: SaidBy = Rc::new(RefCell::new(Said::default()));
    let ctx = vm
        .context(
            &Call {
                stage: function.step.stage().name(),
                step: function.step.name(),
                scope: "chapter",
                unit: "chapter test",
                part: Some(1),
                attempt: 1,
                params: &function.params,
                input,
                artifacts: input,
                model: &Value::Null,
                book: &Value::Null,
                vocab: &Value::Null,
                settings,
                feedback: &[],
                jumps: &Value::Array(Vec::new()),
                seed: 1,
            },
            &said,
        )
        .unwrap();
    let mut all = vec![ctx];
    for arg in args {
        all.push(vm.to_lua(arg).unwrap());
    }
    vm.call(&lua_part(function, hook), all)
        .unwrap()
        .and_then(|back| vm.from_lua(&back).ok())
        .unwrap()
}

fn seed_text(rig: &Rig, text: &str) -> ChapterId {
    let id = rig.seed_source(text);
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let paragraphs: Vec<String> = text.lines().map(str::to_owned).collect();
    ws.seed(
        StepId::DigestRepair,
        &unit(id),
        &ChapterText {
            chapter: id,
            language: "vi".to_owned(),
            paragraphs,
            edits: Vec::new(),
        },
    )
    .unwrap();
    id
}

#[test]
fn prepare_splits_text_into_events_and_numbers_them() {
    let text = "Anh nói: “Xin chào.” Rồi đi.\nCô ấy ‘vui’ lắm.";
    let rig = Rig::new();
    rig.setting("digest.part_chars", json!(25));
    let id = seed_text(&rig, text);
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestPrepare, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let mut n = 0;
    let mut kinds = Vec::new();
    let mut pieces = Vec::new();
    for index in 1..=2u16 {
        let part: PreparedPart = ws
            .get(
                &Unit::Part {
                    id: PartId { chapter: id, index },
                },
                Some(StepId::DigestPrepare),
            )
            .unwrap()
            .unwrap();
        assert_eq!(part.id, PartId { chapter: id, index });
        for event in &part.events {
            n += 1;
            assert_eq!(event.id, EventId { chapter: id, n });
            kinds.push(event.kind);
            pieces.push(event.text.clone());
        }
    }
    assert_eq!(n, 6);
    assert_eq!(
        kinds,
        [
            EventType::Narration,
            EventType::Dialogue,
            EventType::Narration,
            EventType::Narration,
            EventType::Thought,
            EventType::Narration,
        ]
    );
    assert_eq!(
        pieces,
        [
            "Anh nói:",
            "“Xin chào.”",
            "Rồi đi.",
            "Cô ấy",
            "‘vui’",
            "lắm.",
        ]
    );
}

#[test]
fn prepare_writes_one_part_each_and_the_plan_sees_them_current() {
    let rig = Rig::new();
    rig.setting("digest.part_chars", json!(25));
    let text = "Anh nói: “Xin chào.” Rồi đi.\nCô ấy ‘vui’ lắm.";
    let id = seed_text(&rig, text);
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestPrepare, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    for index in 1..=2u16 {
        let part: PreparedPart = ws
            .get(
                &Unit::Part {
                    id: PartId { chapter: id, index },
                },
                Some(StepId::DigestPrepare),
            )
            .unwrap()
            .unwrap();
        assert_eq!(part.id, PartId { chapter: id, index });
    }
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestPrepare).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestPrepare)
        .unwrap();
    assert_eq!(job.state, State::Current);
    assert_eq!(job.attempts, 1);
    drop(ws);

    let conductor = Conductor::new(rig.root.path(), &rig.root.path().join("library"));
    let second = conductor
        .apply(
            &Op::Read {
                workspace: "mybook".to_owned(),
                query: "show".to_owned(),
                args: json!({ "chapter": "1", "contract": "PreparedPart", "part": 2 }),
            },
            false,
        )
        .unwrap();
    assert_eq!(
        second.output["id"],
        PartId {
            chapter: id,
            index: 2
        }
        .to_string()
    );
    let first = conductor
        .apply(
            &Op::Read {
                workspace: "mybook".to_owned(),
                query: "show".to_owned(),
                args: json!({ "chapter": "1", "contract": "PreparedPart" }),
            },
            false,
        )
        .unwrap();
    assert_eq!(
        first.output["id"],
        PartId {
            chapter: id,
            index: 1
        }
        .to_string()
    );
    let err = conductor
        .apply(
            &Op::Read {
                workspace: "mybook".to_owned(),
                query: "show".to_owned(),
                args: json!({ "chapter": "1", "contract": "PreparedPart", "part": 9 }),
            },
            false,
        )
        .unwrap_err();
    assert_eq!(err.to_string(), "no PreparedPart for chapter 1 part 9");

    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(
        StepId::DigestRepair,
        &unit(id),
        &ChapterText {
            chapter: id,
            language: "vi".to_owned(),
            paragraphs: vec!["Ngắn.".to_owned()],
            edits: Vec::new(),
        },
    )
    .unwrap();
    drop(ws);
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestPrepare, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let current = crate::parts::current_parts(&ws, &pool, id);
    assert_eq!(
        current.ids(),
        [PartId {
            chapter: id,
            index: 1
        }]
    );
    assert!(current.all().is_some());
    let old = Unit::Part {
        id: PartId {
            chapter: id,
            index: 2,
        },
    };
    assert!(ws.ledger().current("PreparedPart", &old).is_some());
}

#[test]
fn judge_writes_one_verdict_per_part() {
    let rig = Rig::new();
    let server = Server::start(|_| vec![replying(r#"{"accepted":true,"findings":[]}"#)]);
    with_provider(&rig, &server);
    rig.function("judge", JUDGE);
    rig.setting("digest.part_chars", json!(25));
    rig.setting("features.judge", json!(true));
    let id = seed_text(&rig, "Anh nói: “Xin chào.” Rồi đi.\nCô ấy ‘vui’ lắm.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestJudge, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    for index in 1..=2u16 {
        let judgment: Judgment = ws
            .get(
                &Unit::Part {
                    id: PartId { chapter: id, index },
                },
                Some(StepId::DigestJudge),
            )
            .unwrap()
            .unwrap();
        assert_eq!(judgment.part, PartId { chapter: id, index });
        assert!(judgment.accepted);
        assert!(judgment.findings.is_empty());
    }
    assert_eq!(server.hits(), 2);
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestJudge).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestJudge)
        .unwrap();
    assert_eq!(job.state, State::Current);
    assert_eq!(
        ws.ledger()
            .events()
            .iter()
            .filter(|event| matches!(
                &event.kind,
                LogKind::Call {
                    step: StepId::DigestJudge,
                    ..
                }
            ))
            .count(),
        2
    );
}

#[test]
fn judge_exits_on_a_part_it_rejects() {
    let rig = Rig::new();
    let server = Server::start(|_| vec![replying(r#"{"accepted":false,"findings":[]}"#)]);
    with_provider(&rig, &server);
    rig.function("judge", JUDGE);
    rig.setting("digest.part_chars", json!(25));
    rig.setting("features.judge", json!(true));
    let id = seed_text(&rig, "Anh nói: “Xin chào.” Rồi đi.\nCô ấy ‘vui’ lắm.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let Outcome::Fail(failure) = runner.run(StepId::DigestJudge, &unit(id)).unwrap() else {
        panic!("the judge accepted a rejected part");
    };
    drop(runner);
    assert_eq!(failure.code, "rejected_part");
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(server.hits(), 1);
    assert!(!ws.ledger().events().iter().any(|event| matches!(
        &event.kind,
        LogKind::Artifact { record }
            if record.contract == "Judgment" && record.status == Status::Accepted
    )));
}

#[test]
fn the_whole_text_prep_runs_end_to_end_with_the_fake_provider() {
    let rig = Rig::new();
    let server = Server::start(|_| {
        vec![replying(
            r#"{"text":"Bản dịch một.\nBản dịch hai.","edits":[]}"#,
        )]
    });
    with_provider(&rig, &server);
    rig.function("translate", TRANSLATE);
    rig.function("repair", REPAIR);
    rig.setting("digest.part_chars", json!(20));
    rig.setting("language.target", json!("en"));
    let id = rig.seed_source("Câu một. Câu hai.");
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestTranslate, &unit(id)).unwrap(),
        Outcome::Next
    );
    assert_eq!(
        runner.run(StepId::DigestRepair, &unit(id)).unwrap(),
        Outcome::Next
    );
    assert_eq!(
        runner.run(StepId::DigestPrepare, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(server.hits(), 3);
    let translated: TranslatedText = ws
        .get(&unit(id), Some(StepId::DigestTranslate))
        .unwrap()
        .unwrap();
    assert_eq!(translated.joined, "Bản dịch một.\nBản dịch hai.");
    let chapter: ChapterText = ws
        .get(&unit(id), Some(StepId::DigestRepair))
        .unwrap()
        .unwrap();
    assert_eq!(chapter.language, "en");
    assert_eq!(
        chapter.paragraphs,
        [
            "Bản dịch một.",
            "Bản dịch hai.",
            "Bản dịch một.",
            "Bản dịch hai."
        ]
    );
    let text = chapter.paragraphs.join("\n");
    let mut first_start = None;
    let mut last_end = 0;
    for index in 1..=4u16 {
        let part: PreparedPart = ws
            .get(
                &Unit::Part {
                    id: PartId { chapter: id, index },
                },
                Some(StepId::DigestPrepare),
            )
            .unwrap()
            .unwrap();
        assert_eq!(part.id, PartId { chapter: id, index });
        if first_start.is_none() {
            first_start = Some(part.start);
        }
        last_end = part.end;
        let piece = &text[part.start..part.end];
        let joined: String = part
            .events
            .iter()
            .map(|event| event.text.as_str())
            .collect();
        assert_eq!(joined, piece);
    }
    assert_eq!(first_start, Some(0));
    assert_eq!(last_end, text.len());
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestPrepare).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestPrepare)
        .unwrap();
    assert_eq!(job.state, State::Current);
}

#[test]
fn the_core_functions_of_text_prep_load() {
    let pool = crate::testkit::core_chain();
    let translate = pool.script("core/translate").unwrap();
    assert_eq!(translate.step, StepId::DigestTranslate);
    assert!(matches!(translate.parts.prompt, Some(Prompt::Built(_))));
    assert!(translate.parts.post.is_some());
    assert!(translate.parts.gate.is_some());
    for hook in [
        Hook::Pre,
        Hook::Prompt,
        Hook::Request,
        Hook::Post,
        Hook::Gate,
    ] {
        let expected = matches!(hook, Hook::Prompt | Hook::Post | Hook::Gate);
        assert_eq!(
            pool.chain_at(StepId::DigestTranslate, hook).len(),
            usize::from(expected),
            "{hook:?}"
        );
    }
    let repair = pool.script("core/repair").unwrap();
    assert_eq!(repair.step, StepId::DigestRepair);
    assert!(matches!(repair.parts.prompt, Some(Prompt::Fixed(_))));
    assert!(repair.parts.post.is_some());
    assert!(repair.parts.gate.is_some());
    for hook in [
        Hook::Pre,
        Hook::Prompt,
        Hook::Request,
        Hook::Post,
        Hook::Gate,
    ] {
        let expected = matches!(hook, Hook::Prompt | Hook::Post | Hook::Gate);
        assert_eq!(
            pool.chain_at(StepId::DigestRepair, hook).len(),
            usize::from(expected),
            "{hook:?}"
        );
    }
    let judge = pool.script("core/judge").unwrap();
    assert_eq!(judge.step, StepId::DigestJudge);
    assert!(matches!(judge.parts.prompt, Some(Prompt::Fixed(_))));
    assert!(judge.parts.post.is_some());
    assert!(judge.parts.gate.is_some());
    for hook in [
        Hook::Pre,
        Hook::Prompt,
        Hook::Request,
        Hook::Post,
        Hook::Gate,
    ] {
        let expected = matches!(hook, Hook::Prompt | Hook::Post | Hook::Gate);
        assert_eq!(
            pool.chain_at(StepId::DigestJudge, hook).len(),
            usize::from(expected),
            "{hook:?}"
        );
    }
    assert_eq!(pool.chain_at(StepId::DigestPrepare, Hook::Prompt).len(), 0);
    if let Some(Prompt::Fixed(blocks)) = &repair.parts.prompt {
        let text: String = blocks.iter().map(|block| block.text.as_str()).collect();
        assert!(text.contains("Proofread"), "{text}");
        assert!(text.contains("stray leading comma"), "{text}");
        assert!(text.contains("footnote superscript digits"), "{text}");
        assert!(text.contains("Keep paragraph breaks unchanged"), "{text}");
    }

    let settings = json!({ "language": { "target": "en" } });
    let empty = json!({ "text": "" });
    let blocks = lua_call(
        &pool,
        translate.as_ref(),
        Hook::Prompt,
        &empty,
        &settings,
        &[],
    );
    let block = blocks[0]["text"].as_str().unwrap();
    assert!(block.contains("Translate the text into en."), "{block}");
    assert!(block.contains("paragraph break"), "{block}");

    let input = json!({ "text": "abcd" });
    let next = lua_call(
        &pool,
        repair.as_ref(),
        Hook::Gate,
        &input,
        &settings,
        &[json!({ "text": "abcd", "edits": [] })],
    );
    assert_eq!(next["action"], "next");
    let short = lua_call(
        &pool,
        repair.as_ref(),
        Hook::Gate,
        &input,
        &settings,
        &[json!({ "text": "a", "edits": [] })],
    );
    assert_eq!(short["code"], "length");
    let bad = lua_call(
        &pool,
        repair.as_ref(),
        Hook::Gate,
        &input,
        &settings,
        &[json!({ "text": "abcd", "edits": [
            { "start": 0, "end": 2, "before": "zz", "after": "ab" }
        ] })],
    );
    assert_eq!(bad["code"], "bad_edits");
    let good = lua_call(
        &pool,
        repair.as_ref(),
        Hook::Gate,
        &input,
        &settings,
        &[json!({ "text": "abcd", "edits": [
            { "start": 0, "end": 2, "before": "ab", "after": "ab" }
        ] })],
    );
    assert_eq!(good["action"], "next");
    let rejected = lua_call(
        &pool,
        judge.as_ref(),
        Hook::Gate,
        &input,
        &settings,
        &[json!({ "accepted": false, "findings": [] })],
    );
    assert_eq!(rejected["action"], "back");
    assert_eq!(rejected["code"], "rejected_part");
    assert_eq!(
        rejected["feedback"],
        "The judge rejected the part. Keep the meaning of the source."
    );
    let accepted = lua_call(
        &pool,
        judge.as_ref(),
        Hook::Gate,
        &input,
        &settings,
        &[json!({ "accepted": true, "findings": [] })],
    );
    assert_eq!(accepted["action"], "next");
}

#[test]
fn guillemet_events_are_dialogue_without_a_special_speaker_kind() {
    let text = "Anh nói: «Chào.»";
    let rig = Rig::new();
    rig.setting("digest.part_chars", json!(100));
    let id = seed_text(&rig, text);
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestPrepare, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let part: PreparedPart = ws
        .get(
            &Unit::Part {
                id: PartId { chapter: id, index: 1 },
            },
            Some(StepId::DigestPrepare),
        )
        .unwrap()
        .unwrap();
    let kinds: Vec<_> = part.events.iter().map(|event| event.kind).collect();
    assert_eq!(kinds, [EventType::Narration, EventType::Dialogue]);
    assert_eq!(part.events[1].text, "«Chào.»");
}

fn prepared_events(text: &str, part_chars: usize) -> Vec<(EventType, String)> {
    let rig = Rig::new();
    rig.setting("digest.part_chars", json!(part_chars));
    let id = seed_text(&rig, text);
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestPrepare, &unit(id)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    let current = crate::parts::current_parts(&ws, &pool, id);
    let mut out = Vec::new();
    for part_id in current.ids() {
        let part: PreparedPart = ws
            .get(
                &Unit::Part { id: *part_id },
                Some(StepId::DigestPrepare),
            )
            .unwrap()
            .unwrap();
        for event in part.events {
            out.push((event.kind, event.text));
        }
    }
    out
}

#[test]
fn prepare_recognizes_japanese_brackets_and_splits_quoted_sentences() {
    assert_eq!(
        prepared_events("「おはよう。元気？」『静か。』", 1000),
        [
            (EventType::Dialogue, "「おはよう。」".to_owned()),
            (EventType::Dialogue, "「元気？」".to_owned()),
            (EventType::Dialogue, "『静か。』".to_owned()),
        ]
    );
    assert_eq!(
        prepared_events("“Wait. Stop!” She turned. ‘Really? Yes.’", 1000),
        [
            (EventType::Dialogue, "“Wait.”".to_owned()),
            (EventType::Dialogue, "“Stop!”".to_owned()),
            (EventType::Narration, "She turned.".to_owned()),
            (EventType::Thought, "‘Really?’".to_owned()),
            (EventType::Thought, "‘Yes.’".to_owned()),
        ]
    );
}

#[test]
fn prepare_splits_narration_on_paragraphs_and_safe_sentence_boundaries() {
    assert_eq!(
        prepared_events("First line.\nSecond line.", 1000),
        [
            (EventType::Narration, "First line.".to_owned()),
            (EventType::Narration, "Second line.".to_owned()),
        ]
    );
    assert_eq!(
        prepared_events(
            "Mr. Smith paid 3.5 dollars. Dr. Jones met J. K. Rowling. Bring pens, etc. to class. Done!",
            1000,
        ),
        [
            (
                EventType::Narration,
                "Mr. Smith paid 3.5 dollars.".to_owned()
            ),
            (
                EventType::Narration,
                "Dr. Jones met J. K. Rowling.".to_owned()
            ),
            (
                EventType::Narration,
                "Bring pens, etc. to class.".to_owned()
            ),
            (EventType::Narration, "Done!".to_owned()),
        ]
    );
}

#[test]
fn prepare_trims_events_and_skips_leftover_punctuation() {
    assert_eq!(
        prepared_events("“Hello.” ,\nMoreover, he left.", 1000),
        [
            (EventType::Dialogue, "“Hello.”".to_owned()),
            (EventType::Narration, "Moreover, he left.".to_owned()),
        ]
    );
    assert_eq!(
        prepared_events("Wait.\n...\nNext.", 1000),
        [
            (EventType::Narration, "Wait.".to_owned()),
            (EventType::Narration, "Next.".to_owned()),
        ]
    );
}
