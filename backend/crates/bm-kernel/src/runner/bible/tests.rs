use super::*;
use crate::bible::{
    Bible, BibleChange, EntityChange, EntityKind, NameChange, NameKind, ProgressChange,
};
use crate::contracts::{EditBy, Event, EventType, PreparedPart};
use crate::failure::{Failure, FailureKind};
use crate::ids::{ChapterId, EntityId, EventId, PartId, Unit};
use crate::keys::{sha256, Key};
use crate::ledger::LogKind;
use crate::lua::{Context as LuaContext, Said};
use crate::runner::schedule::{self, State};
use crate::runner::{lay, Laying, Runner};
use crate::script::Prompt;
use crate::steps::StepId;
use crate::testkit::{unit, Answer, Rig, Server, SERVER_ANSWER};
use crate::workspace::Workspace;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

const BIBLE: &str = r#"
return {
  point = "digest.bible",
  prompt = function(ctx)
    local blocks = {
      { name = "how", order = 10, text = "Read this chapter for names, state, hints, glossary and progress." },
    }
    local lines = {}
    for _, p in ipairs((ctx.input.Bible or {}).progress or {}) do
      lines[#lines + 1] = p.summary
    end
    if #lines > 0 then
      blocks[#blocks + 1] = { name = "memory", order = 20, text = "Progress:\n" .. table.concat(lines, "\n") }
    end
    local holes = ctx.input.missing or {}
    if #holes > 0 then
      blocks[#blocks + 1] = { name = "missing", order = 30, text = "Not processed: " .. table.concat(holes, ", ") }
    end
    return blocks
  end,
  post = function(ctx, raw) return raw end,
  gate = function(ctx, output)
    if output.progress == nil or output.progress.summary == nil or output.progress.summary == "" then
      return { action = "retry", code = "no_progress", feedback = "Say what happened in this chapter." }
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
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.secrets_mut().set("openrouter", "sk-test").unwrap();
}

fn attach_bible(rig: &Rig) {
    rig.function("bible", BIBLE);
}

fn seed_part(rig: &Rig, chapter: ChapterId, index: u16, first: u32, events: &[(&str, EventType)]) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let mut at = 0usize;
    let events: Vec<Event> = events
        .iter()
        .enumerate()
        .map(|(n, (text, kind))| {
            at += text.len();
            Event {
                id: EventId {
                    chapter,
                    n: first + n as u32,
                },
                kind: *kind,
                text: (*text).to_owned(),
            }
        })
        .collect();
    let id = PartId { chapter, index };
    ws.seed(
        StepId::DigestPrepare,
        &Unit::Part { id },
        &PreparedPart {
            id,
            start: 0,
            end: at,
            events,
        },
    )
    .unwrap();
}

fn fail_before_bible(rig: &Rig, chapter: ChapterId) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let failure = Failure::new(
        FailureKind::Permanent,
        "prepare_failed",
        "prepare failed",
        StepId::DigestPrepare,
        1,
    );
    ws.ledger_mut()
        .append(LogKind::Failed {
            failure,
            unit: unit(chapter),
            key: Key::from(sha256(b"failed")),
        })
        .unwrap();
}

#[test]
fn digest_bible_asks_once_with_the_parts_the_previous_bible_and_the_holes() {
    let rig = Rig::new();
    rig.core();
    let server = Server::start(|_| {
        vec![replying(
            r#"{"entities":[
                {"ref":"new:mai","kind":"character","names":[{"text":"Mai Lan","kind":"real"}],"state":[],"hints":[]},
                {"ref":"new:inn","kind":"character","names":[{"text":"the innkeeper","kind":"title"}],"state":[],"hints":[]}
            ],"glossary":[],"progress":{"summary":"Mai Lan meets the innkeeper.","present":[],"place":null}}"#,
        )]
    });
    with_provider(&rig, &server);
    attach_bible(&rig);
    let one = rig.chapter("https://e.com/1", "One", "One.");
    let two = rig.chapter("https://e.com/2", "Two", "Two.");
    seed_part(&rig, one, 1, 1, &[("Mai Lan waits.", EventType::Narration)]);
    seed_part(
        &rig,
        two,
        1,
        1,
        &[("Mai Lan comes in.", EventType::Narration)],
    );
    seed_part(
        &rig,
        two,
        2,
        2,
        &[("the innkeeper nods.", EventType::Narration)],
    );
    {
        let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
        let ch1 = BibleChange {
            chapter: one,
            entities: Vec::new(),
            glossary: Vec::new(),
            progress: Some(ProgressChange {
                summary: "Mai Lan waited at the inn.".to_owned(),
                present: Vec::new(),
                place: None,
            }),
            mentions: Vec::new(),
        };
        ws.seed(StepId::DigestBible, &unit(one), &ch1).unwrap();
        crate::bible::absorb(&mut ws, &ch1).unwrap();
    }
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestBible, &unit(two)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(server.hits(), 1);
    let calls: Vec<_> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Call {
                unit: at,
                step,
                part,
                call,
                ..
            } if *step == StepId::DigestBible => Some((*at, *part, *call)),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, unit(two));
    assert_eq!(calls[0].1, 0);
    let blob: Value = ws.store().get_json(&calls[0].2).unwrap();
    let system = blob["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("Mai Lan waited at the inn."), "{system}");
    let user = blob["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("Mai Lan comes in."), "{user}");
    assert!(user.contains("the innkeeper nods."), "{user}");
    assert!(user.contains(&format!("Chapter {two}:")), "{user}");
    let change: BibleChange = ws
        .get(&unit(two), Some(StepId::DigestBible))
        .unwrap()
        .unwrap();
    assert_eq!(change.mentions.len(), 2);
    assert_eq!(change.mentions[0].part.index, 1);
    assert_eq!(change.mentions[0].entities, [EntityId(1)]);
    assert_eq!(change.mentions[1].part.index, 2);
    assert_eq!(change.mentions[1].entities, [EntityId(2)]);
    let bible: Bible = crate::bible::current(&ws).unwrap();
    assert_eq!(bible.version, 2);
    assert_eq!(bible.entities.len(), 2);
    let before = ws.ledger().events().len();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner.run(StepId::DigestBible, &unit(two)).unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(server.hits(), 1);
    assert_eq!(ws.ledger().events().len(), before);
}

#[test]
fn bible_goes_on_past_a_chapter_stopped_before_it_and_names_the_hole() {
    let rig = Rig::new();
    let server = Server::start(|_| {
        vec![replying(
            r#"{"entities":[],"glossary":[],"progress":{"summary":"Mai Lan arrives.","present":[],"place":null}}"#,
        )]
    });
    with_provider(&rig, &server);
    attach_bible(&rig);
    let one = rig.chapter("https://e.com/1", "One", "One.");
    let two = rig.chapter("https://e.com/2", "Two", "Two.");
    seed_part(
        &rig,
        two,
        1,
        1,
        &[("Mai Lan arrives.", EventType::Narration)],
    );
    fail_before_bible(&rig, one);
    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestBible).unwrap();
    plan.jobs.retain(|job| job.step == StepId::DigestBible);
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert_eq!(report.failed.len(), 0);
    assert_eq!(report.ran, 0);
    assert_eq!(server.hits(), 0);
    assert!(matches!(
        lay(&ws, &pool, &unit(two), StepId::DigestBible).unwrap(),
        Laying::Waiting
    ));
}

#[test]
fn a_filled_hole_rekeys_the_later_chapters_whose_prompt_would_now_differ() {
    let rig = Rig::new();
    let server = Server::start(|_| Vec::new());
    with_provider(&rig, &server);
    attach_bible(&rig);
    rig.setting("digest.progress_chapters", json!(1));
    let chapters: Vec<ChapterId> = (1..=4)
        .map(|n| {
            let id = rig.chapter(&format!("https://e.com/{n}"), &format!("{n}"), "text");
            seed_part(&rig, id, 1, 1, &[("Mai Lan goes.", EventType::Narration)]);
            id
        })
        .collect();
    let key = |chapter: ChapterId| -> Key {
        let (ws, pool) = rig.open();
        match lay(&ws, &pool, &unit(chapter), StepId::DigestBible).unwrap() {
            Laying::Ready(laid) => laid.key,
            _ => panic!("bible is not ready"),
        }
    };
    let with_progress = |chapter: ChapterId, summary: &str| BibleChange {
        chapter,
        entities: Vec::new(),
        glossary: Vec::new(),
        progress: Some(ProgressChange {
            summary: summary.to_owned(),
            present: Vec::new(),
            place: None,
        }),
        mentions: Vec::new(),
    };
    {
        let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
        let ch1 = with_progress(chapters[0], "One.");
        ws.seed(StepId::DigestBible, &unit(chapters[0]), &ch1)
            .unwrap();
        crate::bible::absorb(&mut ws, &ch1).unwrap();
        let ch2 = with_progress(chapters[1], "Two.");
        ws.seed(StepId::DigestBible, &unit(chapters[1]), &ch2)
            .unwrap();
        crate::bible::absorb(&mut ws, &ch2).unwrap();
        let change = with_progress(chapters[2], "Three.");
        ws.seed(StepId::DigestBible, &unit(chapters[2]), &change)
            .unwrap();
        crate::bible::absorb(&mut ws, &change).unwrap();
    }
    let before3 = key(chapters[2]);
    let before4 = key(chapters[3]);
    {
        let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
        let change = with_progress(chapters[1], "Two updated.");
        ws.seed(StepId::DigestBible, &unit(chapters[1]), &change)
            .unwrap();
        crate::bible::absorb(&mut ws, &change).unwrap();
    }
    let after3 = key(chapters[2]);
    let after4 = key(chapters[3]);
    assert_ne!(after3, before3);
    assert_eq!(after4, before4);
    {
        let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
        let change = BibleChange {
            chapter: chapters[1],
            entities: vec![EntityChange {
                id: EntityId(1),
                kind: EntityKind::Character,
                names: vec![NameChange {
                    text: "Mai Lan".to_owned(),
                    kind: NameKind::Real,
                }],
                state: Vec::new(),
                hints: Vec::new(),
                by: EditBy::Model,
            }],
            glossary: Vec::new(),
            progress: Some(ProgressChange {
                summary: "Two.".to_owned(),
                present: Vec::new(),
                place: None,
            }),
            mentions: Vec::new(),
        };
        ws.seed(StepId::DigestBible, &unit(chapters[1]), &change)
            .unwrap();
        crate::bible::absorb(&mut ws, &change).unwrap();
    }
    assert_ne!(key(chapters[2]), after3);
    assert_ne!(key(chapters[3]), after4);
}

#[test]
fn bible_runs_one_chapter_at_a_time_in_reading_order() {
    let rig = Rig::new();
    let server = Server::start(|_| {
        vec![replying(
            r#"{"entities":[],"glossary":[],"progress":{"summary":"The same line.","present":[],"place":null}}"#,
        )]
    });
    with_provider(&rig, &server);
    attach_bible(&rig);
    let one = rig.chapter("https://e.com/1", "One", "One.");
    let two = rig.chapter("https://e.com/2", "Two", "Two.");
    seed_part(&rig, one, 1, 1, &[("First.", EventType::Narration)]);
    seed_part(&rig, two, 1, 1, &[("Second.", EventType::Narration)]);
    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestBible).unwrap();
    plan.jobs.retain(|job| job.step == StepId::DigestBible);
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert_eq!(report.ran, 2);
    assert_eq!(report.failed.len(), 0);
    assert_eq!(server.hits(), 2);
    let calls: Vec<(Unit, Value)> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Call {
                unit: at,
                step,
                call,
                ..
            } if *step == StepId::DigestBible => Some((*at, ws.store().get_json(call).unwrap())),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, unit(one));
    assert_eq!(calls[1].0, unit(two));
    let system = calls[1].1["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("The same line."), "{system}");
}

#[test]
fn bible_waits_for_its_parts_and_for_the_provider() {
    let rig = Rig::new();
    let server = Server::start(|_| Vec::new());
    with_provider(&rig, &server);
    attach_bible(&rig);
    let id = rig.chapter("https://e.com/1", "One", "One.");
    let (ws, pool) = rig.open();
    assert!(matches!(
        lay(&ws, &pool, &unit(id), StepId::DigestBible).unwrap(),
        Laying::Waiting
    ));
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestBible).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestBible)
        .unwrap();
    assert_eq!(job.state, State::Waiting);
    drop(ws);
    seed_part(&rig, id, 2, 1, &[("Mai Lan.", EventType::Narration)]);
    let (ws, pool) = rig.open();
    assert!(matches!(
        lay(&ws, &pool, &unit(id), StepId::DigestBible).unwrap(),
        Laying::Waiting
    ));
    drop(ws);
    seed_part(&rig, id, 1, 1, &[("Mai Lan.", EventType::Narration)]);
    let (ws, pool) = rig.open();
    assert!(matches!(
        lay(&ws, &pool, &unit(id), StepId::DigestBible).unwrap(),
        Laying::Ready(_)
    ));
    drop(ws);
    let bare = Rig::new();
    let id = bare.chapter("https://e.com/1", "One", "One.");
    let (ws, pool) = bare.open();
    assert!(matches!(
        lay(&ws, &pool, &unit(id), StepId::DigestBible).unwrap(),
        Laying::Unavailable
    ));
    let plan = schedule::plan(&ws, &pool, None, None, StepId::DigestBible).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.step == StepId::DigestBible)
        .unwrap();
    assert_eq!(job.state, State::Unavailable);
}

#[test]
fn the_core_function_of_bible_loads() {
    let pool = crate::testkit::core_chain();
    let bible = pool.script("core/bible").unwrap();
    assert_eq!(bible.step, StepId::DigestBible);
    assert!(matches!(bible.parts.prompt, Some(Prompt::Built(_))));
    assert!(bible.parts.post.is_some());
    assert!(bible.parts.gate.is_some());
    let Some(Prompt::Built(prompt)) = &bible.parts.prompt else {
        unreachable!();
    };
    let input = json!({
        "PreparedPart": [],
        "Bible": Bible::empty(),
        "missing": ["chapter-one"],
    });
    let said = Rc::new(RefCell::new(Said::default()));
    let vm = pool.vm(bible.as_ref());
    let call = LuaContext {
        stage: "digest",
        step: "digest.bible",
        scope: "chapter",
        unit: "chapter one",
        part: None,
        attempt: 1,
        params: &bible.params,
        input: &input,
        artifacts: &input,
        model: &Value::Null,
        book: &Value::Null,
        vocab: &Value::Null,
        settings: &Value::Null,
        feedback: &[],
        jumps: &Value::Array(Vec::new()),
        seed: 1,
    };
    let ctx = vm.context(&call, &said).unwrap();
    let back = vm.call(prompt, vec![ctx]).unwrap().unwrap();
    let blocks = vm.from_lua(&back).unwrap();
    let text: String = blocks
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["text"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Read this chapter for names, state, hints, glossary and progress."),
        "{text}"
    );
    assert!(text.contains("Not processed: chapter-one"), "{text}");
    assert!(!text.contains("Mai Lan"), "{text}");
    assert!(text.contains("\"place\": null"), "{text}");
    assert!(text.contains("not the string \"null\""), "{text}");
    let Some(post) = &bible.parts.post else {
        unreachable!();
    };
    let ctx = vm.context(&call, &said).unwrap();
    let raw = vm
        .to_lua(&json!({
            "entities": [],
            "glossary": [],
            "progress": { "summary": "Something happened.", "present": [], "place": "null" },
        }))
        .unwrap();
    let back = vm.call(post, vec![ctx, raw]).unwrap().unwrap();
    let output = vm.from_lua(&back).unwrap();
    assert!(output["progress"]["place"].is_null(), "{output}");
}
