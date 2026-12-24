use super::*;
use crate::bible::{
    BibleChange, EntityChange, EntityKind, HintChange, NameChange, NameKind, ProgressChange,
    StateChange,
};
use crate::contracts::{Attribution, EditBy, Event, EventType, PreparedPart};
use crate::failure::FailureKind;
use crate::ids::{ChapterId, EntityId, EventId, PartId, Unit};
use crate::ledger::{LogKind, Status};
use crate::ops::{apply, Op};
use crate::runner::schedule;
use crate::runner::{lay, Laying, Outcome, Runner};
use crate::steps::Scope;
use crate::steps::StepId;
use crate::testkit::{unit, Answer, Rig, Server, SERVER_ANSWER};
use crate::workspace::Workspace;
use serde_json::{json, Value};

const VOCAB: &str = r#"return {
  anonymous = { "woman+young", "man+adult" },
  normalize = function(text) return string.lower(text) end,
}"#;

const PROBE_ATTRIBUTION: &str = r#"
return {
  point = "digest.attribution",
  prompt = function(ctx)
    local entities = (ctx.input.Bible or {}).entities or {}
    local lines = {}
    for _, entity in ipairs(entities) do
      local names = {}
      for _, name in ipairs(entity.names or {}) do
        local mark = ""
        if name.primary then mark = ", primary" end
        names[#names + 1] = name.text .. " (" .. name.kind .. mark .. ")"
      end
      lines[#lines + 1] = entity.id .. " [" .. entity.kind .. "] " .. table.concat(names, ", ")
      for _, hint in ipairs(entity.hints or {}) do
        lines[#lines + 1] = "hint:" .. hint.field .. "=" .. table.concat(hint.values or {}, ",")
      end
      for _, fact in ipairs(entity.state or {}) do
        lines[#lines + 1] = "state:" .. fact.field .. "=" .. fact.value
      end
    end
    if #lines == 0 then
      lines[#lines + 1] = "No known entity is named in this part."
    end
    local full = {}
    for _, entity in ipairs((ctx.book.Bible or {}).entities or {}) do
      full[#full + 1] = entity.id
    end
    local profiles = (ctx.vocab or {}).anonymous or {}
    return {
      { name = "how", order = 10, text = "Attribute every event in this part to a speaker." },
      { name = "entities", order = 20, text = table.concat(lines, "\n") },
      { name = "full", order = 30,
        text = "Full: " .. table.concat(full, ",") .. "; profiles: " .. table.concat(profiles, ",") },
    }
  end,
  post = function(ctx, raw) return raw end,
  gate = function(ctx, output) return { action = "next" } end,
}
"#;

const PASS_ATTRIBUTION: &str = r#"
return {
  point = "digest.attribution",
  prompt = { { name = "how", order = 10, text = "Attribute every event in this part to a speaker." } },
  post = function(ctx, raw) return raw end,
  gate = function(ctx, output) return { action = "next" } end,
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

fn with_provider(rig: &Rig, server: &Server, core: bool) {
    rig.provider_at(&format!("{}/v1", server.base));
    rig.adapter_vocab("vi", VOCAB);
    rig.setting("language.target", json!("vi"));
    if core {
        rig.core();
    }
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.secrets_mut().set("openrouter", "sk-test").unwrap();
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

fn change(chapter: ChapterId, entities: Vec<EntityChange>) -> BibleChange {
    BibleChange {
        chapter,
        entities,
        glossary: Vec::new(),
        progress: Some(ProgressChange {
            summary: "Something happens.".to_owned(),
            present: Vec::new(),
            place: None,
        }),
        mentions: Vec::new(),
    }
}

fn add_change(rig: &Rig, change: &BibleChange) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(StepId::DigestBible, &unit(change.chapter), change)
        .unwrap();
    crate::bible::absorb(&mut ws, change).unwrap();
}

fn entity(id: u64, names: &[(&str, NameKind)]) -> EntityChange {
    EntityChange {
        id: EntityId(id),
        kind: EntityKind::Character,
        names: names
            .iter()
            .map(|(text, kind)| NameChange {
                text: (*text).to_owned(),
                kind: *kind,
            })
            .collect(),
        state: vec![StateChange {
            field: "role".to_owned(),
            value: "guest".to_owned(),
        }],
        hints: vec![HintChange {
            field: "voice".to_owned(),
            values: vec!["soft".to_owned()],
            avoid: Vec::new(),
        }],
        by: EditBy::Model,
    }
}

fn part(chapter: ChapterId, index: u16) -> Unit {
    Unit::Part {
        id: PartId { chapter, index },
    }
}

fn event(chapter: ChapterId, n: u32) -> EventId {
    EventId { chapter, n }
}

#[test]
fn attribution_asks_once_per_part_with_only_the_entities_its_part_names() {
    let rig = Rig::new();
    let server = Server::responding(|hit, _| {
        let chapter = ChapterId::from_url("https://e.com/1");
        let ids = |n: u32| event(chapter, n).to_string();
        let answer = if hit == 1 {
            json!({
                "part": format!("{chapter}#p1"),
                "speakers": [
                    { "event": ids(1), "speaker": { "kind": "narrator" } },
                    { "event": ids(2), "speaker": { "kind": "unnumbered", "n": 1 } },
                    { "event": ids(3), "speaker": { "kind": "entity", "id": "E-1" } },
                ],
                "roster": ["E-1"],
                "anonymous": [{ "n": 1, "profile": "woman+young" }],
                "thoughts": [ids(3)],
            })
        } else {
            json!({
                "part": format!("{chapter}#p2"),
                "speakers": [
                    { "event": ids(4), "speaker": { "kind": "narrator" } },
                    { "event": ids(5), "speaker": { "kind": "unnumbered", "n": 1 } },
                ],
                "roster": [],
                "anonymous": [{ "n": 1, "profile": "man+adult" }],
                "thoughts": [],
            })
        };
        vec![replying(&answer.to_string())]
    });
    with_provider(&rig, &server, false);
    rig.function("attribution", PROBE_ATTRIBUTION);
    let chapter = rig.chapter("https://e.com/1", "One", "Mai Lan arrives.");
    seed_part(
        &rig,
        chapter,
        1,
        1,
        &[
            ("Mai Lan arrives.", EventType::Narration),
            ("Hello there.", EventType::Dialogue),
            ("I hope she stays.", EventType::Thought),
        ],
    );
    seed_part(
        &rig,
        chapter,
        2,
        4,
        &[
            ("The door opens.", EventType::Narration),
            ("Who is there?", EventType::Dialogue),
        ],
    );
    add_change(
        &rig,
        &change(chapter, vec![entity(1, &[("Mai Lan", NameKind::Real)])]),
    );
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let first = part(chapter, 1);
    let second = part(chapter, 2);
    assert_eq!(
        runner.run(StepId::DigestAttribution, &first).unwrap(),
        Outcome::Next
    );
    assert_eq!(
        runner.run(StepId::DigestAttribution, &second).unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(server.hits(), 2);
    let calls: Vec<(Unit, u16, Value)> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Call {
                unit: at,
                step,
                part,
                call,
                ..
            } if *step == StepId::DigestAttribution => {
                Some((*at, *part, ws.store().get_json(call).unwrap()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, first);
    assert_eq!(calls[1].0, second);
    assert_eq!(calls[0].1, 0);
    assert_eq!(calls[1].1, 0);
    let first_system = calls[0].2["messages"][0]["content"].as_str().unwrap();
    assert!(first_system.contains("E-1"), "{first_system}");
    assert!(
        first_system.contains("Mai Lan (real, primary)"),
        "{first_system}"
    );
    assert!(first_system.contains("hint:voice=soft"), "{first_system}");
    assert!(first_system.contains("state:role=guest"), "{first_system}");
    assert!(
        first_system.contains("Full: E-1; profiles: woman+young,man+adult"),
        "{first_system}"
    );
    let second_system = calls[1].2["messages"][0]["content"].as_str().unwrap();
    assert!(
        second_system.contains("No known entity is named in this part."),
        "{second_system}"
    );
    assert!(
        second_system.contains("Full: E-1; profiles: woman+young,man+adult"),
        "{second_system}"
    );
    let stored: Attribution = ws
        .get(&first, Some(StepId::DigestAttribution))
        .unwrap()
        .unwrap();
    assert_eq!(stored.part, PartId { chapter, index: 1 });
    assert_eq!(stored.anonymous[0].n, 1);
    assert_eq!(stored.anonymous[0].profile, "woman+young");
    assert_eq!(stored.roster, [EntityId(1)]);
    assert_eq!(stored.thoughts, [event(chapter, 3)]);
    assert_eq!(
        stored.speakers[1].speaker,
        crate::ids::Speaker::Unnumbered { n: 1 }
    );
    let stored_second: Attribution = ws
        .get(&second, Some(StepId::DigestAttribution))
        .unwrap()
        .unwrap();
    assert_eq!(stored_second.part, PartId { chapter, index: 2 });
    assert_eq!(stored_second.anonymous[0].profile, "man+adult");
    assert_eq!(stored_second.anonymous[0].n, 1);
    assert!(stored_second.roster.is_empty());
}

#[test]
fn an_unknown_anonymous_profile_is_retried_with_the_set_the_adapter_declares() {
    let rig = Rig::new();
    let server = Server::responding(|hit, _| {
        let chapter = ChapterId::from_url("https://e.com/1");
        let profile = if hit == 1 { "robot" } else { "woman+young" };
        let answer = json!({
            "anonymous": [{ "key": "a", "profile": profile }],
            "speakers": [{ "event": event(chapter, 1).to_string(), "as": "anon:a" }],
            "thoughts": [],
        });
        vec![replying(&answer.to_string())]
    });
    with_provider(&rig, &server, true);
    let chapter = rig.chapter("https://e.com/1", "One", "Hello.");
    seed_part(&rig, chapter, 1, 1, &[("Hello.", EventType::Dialogue)]);
    add_change(&rig, &change(chapter, Vec::new()));
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner
            .run(StepId::DigestAttribution, &part(chapter, 1))
            .unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(server.hits(), 2);
    let calls: Vec<(Key, Value)> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Call {
                step, key, call, ..
            } if *step == StepId::DigestAttribution => {
                Some((*key, ws.store().get_json(call).unwrap()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, calls[1].0);
    let second_user = calls[1].1["messages"][1]["content"].as_str().unwrap();
    assert!(
        second_user
            .ends_with("Feedback:\nUse only these anonymous profiles: woman+young, man+adult."),
        "{second_user}"
    );
    let stored: Attribution = ws
        .get(&part(chapter, 1), Some(StepId::DigestAttribution))
        .unwrap()
        .unwrap();
    assert_eq!(stored.anonymous[0].profile, "woman+young");
    let accepted: Vec<_> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Artifact { record }
                if record.contract == "Attribution" && record.status == Status::Accepted =>
            {
                Some(record)
            }
            _ => None,
        })
        .collect();
    assert_eq!(accepted.len(), 1);
}

fn bad_invariant(answer: Value, events: &[(&str, EventType)]) -> (Rig, ChapterId) {
    let rig = Rig::new();
    let server = Server::start(move |_| vec![replying(&answer.to_string())]);
    with_provider(&rig, &server, false);
    rig.function("attribution", PASS_ATTRIBUTION);
    let chapter = rig.chapter("https://e.com/1", "One", "The Old Man waits.");
    seed_part(&rig, chapter, 1, 1, events);
    add_change(
        &rig,
        &change(
            chapter,
            vec![entity(
                1,
                &[("Mai", NameKind::Real), ("The Old Man", NameKind::Title)],
            )],
        ),
    );
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let outcome = runner
        .run(StepId::DigestAttribution, &part(chapter, 1))
        .unwrap();
    drop(runner);
    let Outcome::Fail(failure) = outcome else {
        panic!("expected a failure, got {outcome:?}");
    };
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(failure.code, "budget_spent");
    assert_eq!(failure.attempt, 2);
    assert_eq!(server.hits(), 2);
    assert!(ws
        .get::<Attribution>(&part(chapter, 1), Some(StepId::DigestAttribution))
        .unwrap()
        .is_none());
    let verdicts: Vec<_> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Verdict {
                code: Some(code), ..
            } => Some(code.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(verdicts.len(), 2);
    assert!(verdicts.iter().all(|code| code == "contract.Attribution"));
    (rig, chapter)
}

#[test]
fn attribution_invariants_cover_every_event_and_refuse_unknown_speakers() {
    let chapter = ChapterId::from_url("https://e.com/1");
    let ids = |n: u32| event(chapter, n).to_string();
    let part = format!("{chapter}#p1");
    let missing = json!({
        "part": part,
        "speakers": [{ "event": ids(1), "speaker": { "kind": "narrator" } }],
        "roster": [],
        "anonymous": [],
        "thoughts": [],
    });
    bad_invariant(
        missing,
        &[
            ("The Old Man waits.", EventType::Narration),
            ("Hello.", EventType::Dialogue),
        ],
    );
    let unknown = json!({
        "part": part,
        "speakers": [
            { "event": ids(1), "speaker": { "kind": "narrator" } },
            { "event": ids(2), "speaker": { "kind": "entity", "id": "E-99" } },
        ],
        "roster": ["E-99"],
        "anonymous": [],
        "thoughts": [],
    });
    bad_invariant(
        unknown,
        &[
            ("Mai waits.", EventType::Narration),
            ("Hello.", EventType::Dialogue),
        ],
    );
    let label = json!({
        "part": part,
        "speakers": [
            { "event": ids(1), "speaker": { "kind": "narrator" } },
            { "event": ids(2), "speaker": { "kind": "unnumbered", "n": 1 } },
        ],
        "roster": [],
        "anonymous": [{ "n": 1, "profile": "woman+young" }],
        "thoughts": [],
    });
    let (_, _) = bad_invariant(
        label,
        &[
            ("The Old Man waits.", EventType::Narration),
            ("Hello.", EventType::Dialogue),
        ],
    );
}

#[test]
fn a_late_name_rekeys_only_the_attribution_whose_part_mentions_it() {
    let rig = Rig::new();
    let server = Server::start(|_| Vec::new());
    with_provider(&rig, &server, true);
    let chapter = rig.chapter("https://e.com/1", "One", "Mai Lan meets the old man.");
    seed_part(
        &rig,
        chapter,
        1,
        1,
        &[("Mai Lan meets the old man.", EventType::Narration)],
    );
    seed_part(
        &rig,
        chapter,
        2,
        2,
        &[("The door opens.", EventType::Narration)],
    );
    let first_change = change(chapter, vec![entity(1, &[("Mai Lan", NameKind::Real)])]);
    add_change(&rig, &first_change);
    let (mut ws, pool) = rig.open();
    let key = |ws: &Workspace, pool: &Chain, index: u16| {
        let Laying::Ready(laid) =
            lay(ws, pool, &part(chapter, index), StepId::DigestAttribution).unwrap()
        else {
            panic!("attribution is not ready");
        };
        laid.key
    };
    let one = key(&ws, &pool, 1);
    let two = key(&ws, &pool, 2);
    let second_change = change(
        chapter,
        vec![
            entity(1, &[("Mai Lan", NameKind::Real)]),
            entity(2, &[("the old man", NameKind::Real)]),
        ],
    );
    ws.seed(StepId::DigestBible, &unit(chapter), &second_change)
        .unwrap();
    crate::bible::absorb(&mut ws, &second_change).unwrap();
    let one_after = key(&ws, &pool, 1);
    let two_after = key(&ws, &pool, 2);
    assert_ne!(one, one_after);
    assert_eq!(two, two_after);
}

#[test]
fn show_reads_a_part_attribution_and_its_prompt() {
    let rig = Rig::new();
    let server = Server::responding(|hit, _| {
        let chapter = ChapterId::from_url("https://e.com/1");
        let index = hit as u32;
        let answer = json!({
            "anonymous": [],
            "speakers": [{ "event": event(chapter, index).to_string(), "as": "Narrator" }],
            "thoughts": [],
        });
        vec![replying(&answer.to_string())]
    });
    with_provider(&rig, &server, true);
    let chapter = rig.chapter("https://e.com/1", "One", "First. Second.");
    seed_part(&rig, chapter, 1, 1, &[("First.", EventType::Narration)]);
    seed_part(&rig, chapter, 2, 2, &[("Second.", EventType::Narration)]);
    add_change(&rig, &change(chapter, Vec::new()));
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    for index in 1..=2 {
        assert_eq!(
            runner
                .run(StepId::DigestAttribution, &part(chapter, index))
                .unwrap(),
            Outcome::Next
        );
    }
    drop(runner);
    let id = chapter.to_string();
    let shown = apply(
        rig.root.path(),
        &Op::Read {
            workspace: "mybook".to_owned(),
            query: "show".to_owned(),
            args: json!({ "chapter": id, "contract": "Attribution", "part": 2 }),
        },
        false,
    )
    .unwrap();
    assert_eq!(shown.output["part"], format!("{chapter}#p2"));
    assert_eq!(
        shown.output["speakers"][0]["event"],
        event(chapter, 2).to_string()
    );
    let prompt = apply(
        rig.root.path(),
        &Op::Read {
            workspace: "mybook".to_owned(),
            query: "prompt".to_owned(),
            args: json!({ "chapter": id, "step": "digest.attribution", "part": 2 }),
        },
        false,
    )
    .unwrap();
    let user = prompt.output["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains(&format!("Part {chapter}#p2:")), "{user}");
    assert!(user.contains("Second."), "{user}");
    assert!(!user.contains("First."), "{user}");
}

#[test]
fn attribution_jumps_to_bible_for_a_missing_speaker() {
    let rig = Rig::new();
    let chapter = ChapterId::from_url("https://e.com/1");
    let answer = json!({
        "anonymous": [],
        "speakers": [
            { "event": event(chapter, 1).to_string(), "as": "Narrator" },
            { "event": event(chapter, 2).to_string(), "as": "new:the old man" },
        ],
        "thoughts": [],
    });
    let server = Server::start(move |_| vec![replying(&answer.to_string())]);
    with_provider(&rig, &server, true);
    let chapter = rig.chapter(
        "https://e.com/1",
        "One",
        "Mai Lan waits. The old man speaks.",
    );
    seed_part(
        &rig,
        chapter,
        1,
        1,
        &[
            ("Mai Lan waits.", EventType::Narration),
            ("The old man speaks.", EventType::Dialogue),
        ],
    );
    add_change(
        &rig,
        &change(chapter, vec![entity(1, &[("Mai Lan", NameKind::Real)])]),
    );
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let outcome = runner
        .run(StepId::DigestAttribution, &part(chapter, 1))
        .unwrap();
    drop(runner);
    let Outcome::Jump {
        to,
        scope,
        feedback,
    } = outcome
    else {
        panic!("expected a jump, got {outcome:?}");
    };
    assert_eq!(to, StepId::DigestBible);
    assert_eq!(scope, Scope::Chapter);
    assert!(feedback.contains(&format!("{chapter}#p1")), "{feedback}");
    assert!(
        feedback.contains(&event(chapter, 2).to_string()),
        "{feedback}"
    );
    assert!(feedback.contains("The old man speaks."), "{feedback}");
    assert!(feedback.contains("the old man"), "{feedback}");
    assert!(feedback.contains("is not in the bible"), "{feedback}");
    let events = ws.ledger().events();
    assert!(events.iter().any(|log| matches!(
        &log.kind,
        LogKind::Artifact { record }
            if record.contract == "Attribution"
                && record.unit == part(chapter, 1)
                && record.status == Status::Rejected
    )));
    assert!(events.iter().any(|log| matches!(
        &log.kind,
        LogKind::Jump { unit: target, from, to, feedback: saved }
            if *target == unit(chapter)
                && *from == StepId::DigestAttribution
                && *to == StepId::DigestBible
                && *saved == feedback
    )));
}

fn message_of(request: &Value) -> (String, String) {
    (
        request["messages"][0]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned(),
        request["messages"][1]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned(),
    )
}

#[test]
fn the_jump_feedback_reaches_the_bible_call_and_reruns_attribution() {
    let rig = Rig::new();
    let chapter = ChapterId::from_url("https://e.com/1");
    let server = Server::responding(move |_, request| {
        let (system, user) = message_of(request);
        let content = if system.contains("Read this chapter for names") {
            let old = if user.contains("Feedback:") {
                r#",{"ref":"new:old","kind":"character","names":[{"text":"the old man","kind":"real"}],"state":[],"hints":[]}"#
            } else {
                ""
            };
            format!(
                r#"{{"entities":[{{"ref":"new:mai","kind":"character","names":[{{"text":"Mai Lan","kind":"real"}}],"state":[],"hints":[]}}{old}],"glossary":[],"progress":{{"summary":"Mai Lan waits.","present":[],"place":null}}}}"#
            )
        } else {
            json!({
                "anonymous": [],
                "speakers": [
                    { "event": event(chapter, 1).to_string(), "as": "Narrator" },
                    { "event": event(chapter, 2).to_string(), "as": "new:the old man" },
                ],
                "thoughts": [],
            })
            .to_string()
        };
        vec![replying(&content)]
    });
    with_provider(&rig, &server, true);
    let chapter = rig.chapter(
        "https://e.com/1",
        "One",
        "Mai Lan waits. The old man speaks.",
    );
    seed_part(
        &rig,
        chapter,
        1,
        1,
        &[
            ("Mai Lan waits.", EventType::Narration),
            ("The old man speaks.", EventType::Dialogue),
        ],
    );
    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestAttribution).unwrap();
    plan.jobs
        .retain(|job| matches!(job.step, StepId::DigestBible | StepId::DigestAttribution));
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.ran, 3);
    assert_eq!(server.hits(), 5);
    let calls: Vec<(StepId, Key, String)> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Call {
                step, key, call, ..
            } if matches!(step, StepId::DigestBible | StepId::DigestAttribution) => {
                let blob: Value = ws.store().get_json(call).unwrap();
                let user = blob["messages"][1]["content"].as_str().unwrap().to_owned();
                Some((*step, *key, user))
            }
            _ => None,
        })
        .collect();
    let steps: Vec<_> = calls.iter().map(|(step, _, _)| *step).collect();
    assert_eq!(
        steps,
        [
            StepId::DigestBible,
            StepId::DigestAttribution,
            StepId::DigestAttribution,
            StepId::DigestBible,
            StepId::DigestAttribution,
        ]
    );
    assert_ne!(calls[0].1, calls[3].1);
    let jumps: Vec<String> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Jump {
                unit: target,
                from,
                to,
                feedback,
            } if *target == unit(chapter)
                && *from == StepId::DigestAttribution
                && *to == StepId::DigestBible =>
            {
                Some(feedback.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(jumps.len(), 1);
    assert!(
        calls[3].2.ends_with(&format!("Feedback:\n{}", jumps[0])),
        "{}",
        calls[3].2
    );
    let bible = crate::bible::current(&ws).unwrap();
    assert!(bible
        .entities
        .iter()
        .any(|entity| { entity.names.iter().any(|name| name.text == "the old man") }));
    assert!(ws
        .get::<Attribution>(&part(chapter, 1), Some(StepId::DigestAttribution))
        .unwrap()
        .is_some());
    let events = ws.ledger().events();
    let old_bible = events
        .iter()
        .find_map(|log| match &log.kind {
            LogKind::Artifact { record }
                if record.contract == "BibleChange"
                    && record.unit == unit(chapter)
                    && record.status == Status::Accepted =>
            {
                Some(record.clone())
            }
            _ => None,
        })
        .expect("the first bible change");
    assert!(events.iter().any(|log| matches!(
        &log.kind,
        LogKind::Artifact { record }
            if record.contract == "BibleChange"
                && record.unit == unit(chapter)
                && record.status == Status::Rejected
                && record.key == old_bible.key
                && record.hash == old_bible.hash
    )));
    assert!(events.iter().any(|log| matches!(
        &log.kind,
        LogKind::Artifact { record }
            if record.contract == "Attribution"
                && record.unit == part(chapter, 1)
                && record.status == Status::Rejected
    )));
}

#[test]
fn attribution_includes_system_voice_entities_without_a_mention() {
    let rig = Rig::new();
    let server = Server::responding(|_, _| {
        let chapter = ChapterId::from_url("https://e.com/1");
        let answer = json!({
            "part": format!("{chapter}#p1"),
            "speakers": [{
                "event": event(chapter, 1).to_string(),
                "speaker": { "kind": "entity", "id": "E-2" },
            }],
            "roster": ["E-2"],
            "anonymous": [],
            "thoughts": [],
        });
        vec![replying(&answer.to_string())]
    });
    with_provider(&rig, &server, false);
    rig.function("attribution", PROBE_ATTRIBUTION);
    let chapter = rig.chapter("https://e.com/1", "One", "Status readout.");
    seed_part(&rig, chapter, 1, 1, &[("Race: Vampire", EventType::Dialogue)]);
    let mut system = entity(2, &[("System", NameKind::Real)]);
    system.hints = vec![HintChange {
        field: "voice".to_owned(),
        values: vec!["system".to_owned()],
        avoid: Vec::new(),
    }];
    let mut other = entity(3, &[("Other", NameKind::Real)]);
    other.hints = vec![HintChange {
        field: "voice".to_owned(),
        values: vec!["soft".to_owned()],
        avoid: Vec::new(),
    }];
    add_change(
        &rig,
        &change(
            chapter,
            vec![entity(1, &[("Mai Lan", NameKind::Real)]), system, other],
        ),
    );
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner
            .run(StepId::DigestAttribution, &part(chapter, 1))
            .unwrap(),
        Outcome::Next
    );
    drop(runner);
    let call: Value = ws
        .ledger()
        .events()
        .iter()
        .find_map(|log| match &log.kind {
            LogKind::Call { step, call, .. } if *step == StepId::DigestAttribution => {
                Some(ws.store().get_json(call).unwrap())
            }
            _ => None,
        })
        .unwrap();
    let system_message = call["messages"][0]["content"].as_str().unwrap();
    assert!(system_message.contains("E-2 [character] System"), "{system_message}");
    assert!(system_message.contains("hint:voice=system"), "{system_message}");
    assert!(system_message.contains("Full: E-1,E-2,E-3"), "{system_message}");
}
