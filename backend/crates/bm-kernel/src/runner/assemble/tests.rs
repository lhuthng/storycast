use super::*;
use crate::contracts::{
    Dropped, Event, EventType, Line, PreparedPart, Script, SoundCues, SourceText, StagedPart,
    Token, Warning,
};
use crate::failure::FailureKind;
use crate::ids::{ChapterId, EntityId, EventId, PartId, Speaker, Unit};
use crate::ledger::{LogKind, Status};
use crate::lua::{Context as Call, Said};
use crate::runner::schedule::{self, State};
use crate::runner::{lay, Laying, Outcome, Runner};
use crate::steps::StepId;
use crate::testkit::{unit, Answer, Rig, Server, SERVER_ANSWER};
use crate::workspace::Workspace;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

const VOCAB: &str = r#"return {
  anonymous = { "woman+young", "man+adult" },
  normalize = function(text) return string.lower(text) end,
}"#;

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
    rig.adapter_vocab("en", VOCAB);
    rig.setting("language.target", json!("en"));
    rig.core();
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.secrets_mut().set("openrouter", "sk-test").unwrap();
}

fn event(chapter: ChapterId, n: u32) -> EventId {
    EventId { chapter, n }
}

fn part(chapter: ChapterId, index: u16) -> PartId {
    PartId { chapter, index }
}

fn event_of(chapter: ChapterId, n: u32, kind: EventType, text: &str) -> Event {
    Event {
        id: event(chapter, n),
        kind,
        text: text.to_owned(),
    }
}

fn line(id: EventId, sources: Vec<EventId>, speaker: Speaker, text: &str) -> Line {
    Line {
        id,
        sources,
        speaker,
        text: text.to_owned(),
        mood: Vec::new(),
        tokens: Vec::new(),
    }
}

fn seed_pair(rig: &Rig, prepared: &PreparedPart, staged: &StagedPart) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let at = Unit::Part { id: prepared.id };
    ws.seed(StepId::DigestPrepare, &at, prepared).unwrap();
    ws.seed(StepId::DigestStaging, &at, staged).unwrap();
    ws.seed(
        StepId::DigestSound,
        &unit(prepared.id.chapter),
        &SoundCues {
            chapter: prepared.id.chapter,
            cues: Vec::new(),
        },
    )
    .unwrap();
}

#[test]
fn assemble_numbers_anonymous_speakers_in_text_order_across_the_chapters_parts() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "Hello.Hi.Narration.Hey.");
    let p1 = part(chapter, 1);
    let p2 = part(chapter, 2);
    let e = |n: u32| event(chapter, n);
    let prepared1 = PreparedPart {
        id: p1,
        start: 0,
        end: 18,
        events: vec![
            event_of(chapter, 1, EventType::Dialogue, "Hello."),
            event_of(chapter, 2, EventType::Dialogue, "Hi."),
            event_of(chapter, 3, EventType::Narration, "Narration."),
        ],
    };
    let prepared2 = PreparedPart {
        id: p2,
        start: 18,
        end: 22,
        events: vec![event_of(chapter, 4, EventType::Dialogue, "Hey.")],
    };
    let staged1 = StagedPart {
        part: p1,
        lines: vec![
            line(e(1), vec![e(1)], Speaker::Unnumbered { n: 1 }, "Hello."),
            line(e(2), vec![e(2)], Speaker::Unnumbered { n: 2 }, "Hi."),
            line(e(3), vec![e(3)], Speaker::Narrator, "Narration."),
        ],
        dropped: Vec::new(),
    };
    let staged2 = StagedPart {
        part: p2,
        lines: vec![line(e(4), vec![e(4)], Speaker::Unnumbered { n: 1 }, "Hey.")],
        dropped: Vec::new(),
    };
    seed_pair(&rig, &prepared1, &staged1);
    seed_pair(&rig, &prepared2, &staged2);
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestAssemble, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let script: Script = ws
        .get(&unit(chapter), Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    assert_eq!(script.chapter, chapter);
    let speakers: Vec<Speaker> = script.lines.iter().map(|line| line.speaker).collect();
    assert_eq!(
        speakers,
        [
            Speaker::Anonymous { chapter, n: 1 },
            Speaker::Anonymous { chapter, n: 2 },
            Speaker::Narrator,
            Speaker::Anonymous { chapter, n: 3 },
        ]
    );
    let ids: Vec<EventId> = script.lines.iter().map(|line| line.id).collect();
    assert_eq!(ids, [e(1), e(2), e(3), e(4)]);
    assert!(script.cues.is_empty());
    assert!(script.warnings.is_empty());
}

#[test]
fn assemble_keeps_part_order_text_and_dropped_events() {
    let rig = Rig::new();
    let chapter = rig.chapter(
        "https://e.com/1",
        "One",
        "The door opens.Mai Lan enters.Hi.How are you?The wind blows.One.Two.Dropped two.",
    );
    let p1 = part(chapter, 1);
    let p2 = part(chapter, 2);
    let e = |n: u32| event(chapter, n);
    let prepared1 = PreparedPart {
        id: p1,
        start: 0,
        end: 55,
        events: vec![
            event_of(chapter, 1, EventType::Narration, "The door opens."),
            event_of(chapter, 2, EventType::Narration, "Mai Lan enters."),
            event_of(chapter, 3, EventType::Dialogue, "Hi."),
            event_of(chapter, 4, EventType::Dialogue, "How are you?"),
            event_of(chapter, 5, EventType::Narration, "The wind blows."),
        ],
    };
    let prepared2 = PreparedPart {
        id: p2,
        start: 55,
        end: 75,
        events: vec![
            event_of(chapter, 6, EventType::Dialogue, "One."),
            event_of(chapter, 7, EventType::Dialogue, "Two."),
            event_of(chapter, 8, EventType::Narration, "Dropped two."),
        ],
    };
    let mut first = line(
        e(1),
        vec![e(1), e(2)],
        Speaker::Narrator,
        "The door opens.Mai Lan enters.",
    );
    first.mood = vec!["calm".to_owned()];
    first.tokens = vec![Token {
        class: "sfx".to_owned(),
        phrase: "door".to_owned(),
        start: 4,
        end: 8,
        reason: "a door sounds".to_owned(),
    }];
    let staged1 = StagedPart {
        part: p1,
        lines: vec![
            first,
            line(e(3), vec![e(3)], Speaker::Entity { id: EntityId(1) }, "Hi."),
            line(
                e(4),
                vec![e(4)],
                Speaker::Unnumbered { n: 1 },
                "How are you?",
            ),
        ],
        dropped: vec![Dropped {
            event: e(5),
            reason: "background".to_owned(),
        }],
    };
    let staged2 = StagedPart {
        part: p2,
        lines: vec![line(
            e(6),
            vec![e(6), e(7)],
            Speaker::Unnumbered { n: 1 },
            "One.Two.",
        )],
        dropped: vec![Dropped {
            event: e(8),
            reason: "note".to_owned(),
        }],
    };
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let u1 = Unit::Part { id: p1 };
    let u2 = Unit::Part { id: p2 };
    let kp1 = crate::keys::Key::from(ws.seed(StepId::DigestPrepare, &u1, &prepared1).unwrap().hash);
    let kp2 = crate::keys::Key::from(ws.seed(StepId::DigestPrepare, &u2, &prepared2).unwrap().hash);
    let ks1 = crate::keys::Key::from(ws.seed(StepId::DigestStaging, &u1, &staged1).unwrap().hash);
    let ks2 = crate::keys::Key::from(ws.seed(StepId::DigestStaging, &u2, &staged2).unwrap().hash);
    let kc = crate::keys::Key::from(
        ws.seed(
            StepId::DigestSound,
            &unit(chapter),
            &SoundCues {
                chapter,
                cues: Vec::new(),
            },
        )
        .unwrap()
        .hash,
    );
    drop(ws);
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestAssemble, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let script: Script = ws
        .get(&unit(chapter), Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    let ids: Vec<EventId> = script.lines.iter().map(|line| line.id).collect();
    assert_eq!(ids, [e(1), e(3), e(4), e(6)]);
    let texts: Vec<&str> = script.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(
        texts,
        [
            "The door opens.Mai Lan enters.",
            "Hi.",
            "How are you?",
            "One.Two.",
        ]
    );
    assert_eq!(script.lines[0].mood, ["calm"]);
    assert_eq!(
        script.lines[0].tokens,
        [Token {
            class: "sfx".to_owned(),
            phrase: "door".to_owned(),
            start: 4,
            end: 8,
            reason: "a door sounds".to_owned(),
        }]
    );
    assert_eq!(
        script.dropped,
        [
            Dropped {
                event: e(5),
                reason: "background".to_owned(),
            },
            Dropped {
                event: e(8),
                reason: "note".to_owned(),
            },
        ]
    );
    assert_eq!(
        script
            .lines
            .iter()
            .map(|line| line.speaker)
            .collect::<Vec<_>>(),
        [
            Speaker::Narrator,
            Speaker::Entity { id: EntityId(1) },
            Speaker::Anonymous { chapter, n: 1 },
            Speaker::Anonymous { chapter, n: 2 },
        ]
    );
    drop(ws);
    let (ws, pool) = rig.open();
    let laid = match lay(&ws, &pool, &unit(chapter), StepId::DigestAssemble).unwrap() {
        Laying::Ready(laid) => laid,
        _ => panic!("assemble is ready"),
    };
    assert_eq!(laid.inputs, [kp1, kp2, ks1, ks2, kc]);
    let key = laid.key;
    drop(ws);
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let mut changed = staged2.clone();
    changed.lines[0].mood = vec!["tense".to_owned()];
    ws.seed(StepId::DigestStaging, &u2, &changed).unwrap();
    drop(ws);
    let (ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(chapter), StepId::DigestAssemble).unwrap()
    else {
        panic!("assemble is ready");
    };
    assert_ne!(laid.key, key);
    let staged_key = laid.key;
    drop(ws);
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let mut changed = prepared2.clone();
    changed.end += 1;
    ws.seed(StepId::DigestPrepare, &u2, &changed).unwrap();
    drop(ws);
    let (ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(chapter), StepId::DigestAssemble).unwrap()
    else {
        panic!("assemble is ready");
    };
    assert_ne!(laid.key, staged_key);
    let mismatched = json!({
        "PreparedPart": [prepared1],
        "StagedPart": [staged2],
    });
    let script = pool.program(StepId::DigestAssemble).unwrap();
    let program = script.parts.program.clone().unwrap();
    let vm = pool.vm(script);
    let said = Rc::new(RefCell::new(Said::default()));
    let ctx = vm
        .context(
            &Call {
                stage: StepId::DigestAssemble.stage().name(),
                step: StepId::DigestAssemble.name(),
                scope: "chapter",
                unit: "chapter test",
                part: None,
                attempt: 1,
                params: &script.params,
                input: &mismatched,
                artifacts: &mismatched,
                model: &Value::Null,
                book: &Value::Null,
                vocab: &Value::Null,
                settings: &Value::Null,
                feedback: &[],
                jumps: &Value::Array(Vec::new()),
                seed: 1,
            },
            &said,
        )
        .unwrap();
    let extra = json!({ "profiles": [], "warnings": [] });
    let error = vm
        .call(
            &program,
            vec![
                ctx,
                vm.to_lua(&mismatched).unwrap(),
                vm.to_lua(&extra).unwrap(),
            ],
        )
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("the staged parts do not match the chapter's parts"),
        "{error}"
    );
}

fn refused(rig: &Rig, chapter: ChapterId, why: &str) {
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::DigestAssemble, &unit(chapter))
        .unwrap();
    drop(ws);
    let Outcome::Fail(failure) = outcome else {
        panic!("expected a failure, got {outcome:?}");
    };
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(failure.code, "budget_spent");
    assert!(failure.why.contains("contract.Script"), "{}", failure.why);
    assert!(failure.why.contains(why), "{}", failure.why);
    let (ws, _) = rig.open();
    assert!(ws
        .get::<Script>(&unit(chapter), Some(StepId::DigestAssemble))
        .unwrap()
        .is_none());
    let events = ws.ledger().events();
    let verdicts = events
        .iter()
        .filter(|log| {
            matches!(
                &log.kind,
                LogKind::Verdict {
                    step: StepId::DigestAssemble,
                    code,
                    ..
                } if code.as_deref() == Some("contract.Script")
            )
        })
        .count();
    assert_eq!(verdicts, 1);
    let rejected = events
        .iter()
        .filter(|log| {
            matches!(
                &log.kind,
                LogKind::Artifact { record }
                    if record.contract == "Script"
                        && record.unit == unit(chapter)
                        && record.status == Status::Rejected
            )
        })
        .count();
    assert_eq!(rejected, 1);
}

#[test]
fn assemble_refuses_a_script_that_breaks_cover_or_speaker_shape() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One.Two.");
    let p1 = part(chapter, 1);
    let e = |n: u32| event(chapter, n);
    let prepared = PreparedPart {
        id: p1,
        start: 0,
        end: 8,
        events: vec![
            event_of(chapter, 1, EventType::Narration, "One."),
            event_of(chapter, 2, EventType::Dialogue, "Two."),
        ],
    };
    let missing = StagedPart {
        part: p1,
        lines: vec![line(e(1), vec![e(1)], Speaker::Narrator, "One.")],
        dropped: Vec::new(),
    };
    seed_pair(&rig, &prepared, &missing);
    refused(&rig, chapter, "appears 0 times");

    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "Hi.");
    let p1 = part(chapter, 1);
    let other = ChapterId::from_url("https://e.com/other");
    let prepared = PreparedPart {
        id: p1,
        start: 0,
        end: 3,
        events: vec![event_of(chapter, 1, EventType::Dialogue, "Hi.")],
    };
    let wrong = StagedPart {
        part: p1,
        lines: vec![line(
            event(chapter, 1),
            vec![event(chapter, 1)],
            Speaker::Anonymous {
                chapter: other,
                n: 1,
            },
            "Hi.",
        )],
        dropped: Vec::new(),
    };
    seed_pair(&rig, &prepared, &wrong);
    refused(&rig, chapter, "anonymous speaker of chapter");
}

#[test]
fn assemble_refuses_a_script_with_a_bad_token_span() {
    for (why, tokens) in [
        (
            "has a token span out of range",
            vec![Token {
                class: "sfx".to_owned(),
                phrase: "door".to_owned(),
                start: 16,
                end: 20,
                reason: "a door sounds".to_owned(),
            }],
        ),
        (
            "is not at 5..9",
            vec![Token {
                class: "sfx".to_owned(),
                phrase: "door".to_owned(),
                start: 5,
                end: 9,
                reason: "a door sounds".to_owned(),
            }],
        ),
        (
            "overlapping tokens",
            vec![
                Token {
                    class: "sfx".to_owned(),
                    phrase: "door".to_owned(),
                    start: 4,
                    end: 8,
                    reason: "a door sounds".to_owned(),
                },
                Token {
                    class: "sfx".to_owned(),
                    phrase: "or o".to_owned(),
                    start: 6,
                    end: 10,
                    reason: "overlapping".to_owned(),
                },
            ],
        ),
    ] {
        let rig = Rig::new();
        let chapter = rig.chapter("https://e.com/1", "One", "The door opens.");
        let p1 = part(chapter, 1);
        let e = |n: u32| event(chapter, n);
        let prepared = PreparedPart {
            id: p1,
            start: 0,
            end: 15,
            events: vec![event_of(
                chapter,
                1,
                EventType::Narration,
                "The door opens.",
            )],
        };
        let mut marked = line(e(1), vec![e(1)], Speaker::Narrator, "The door opens.");
        marked.tokens = tokens;
        let staged = StagedPart {
            part: p1,
            lines: vec![marked],
            dropped: Vec::new(),
        };
        seed_pair(&rig, &prepared, &staged);
        refused(&rig, chapter, why);
    }
}

#[test]
fn assemble_refuses_anonymous_numbers_out_of_first_appearance_order() {
    for numbers in [vec![2], vec![1, 3]] {
        let rig = Rig::new();
        let chapter = rig.chapter("https://e.com/1", "One", "One.Two.");
        let p1 = part(chapter, 1);
        let texts = ["One.", "Two."];
        let events = (0..numbers.len())
            .map(|at| event_of(chapter, at as u32 + 1, EventType::Dialogue, texts[at]))
            .collect();
        let prepared = PreparedPart {
            id: p1,
            start: 0,
            end: 8,
            events,
        };
        let lines = numbers
            .iter()
            .enumerate()
            .map(|(at, n)| {
                let event = event(chapter, at as u32 + 1);
                line(
                    event,
                    vec![event],
                    Speaker::Anonymous { chapter, n: *n },
                    texts[at],
                )
            })
            .collect();
        let staged = StagedPart {
            part: p1,
            lines,
            dropped: Vec::new(),
        };
        seed_pair(&rig, &prepared, &staged);
        refused(
            &rig,
            chapter,
            "anonymous numbers are not in first-appearance order",
        );
    }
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

fn parse_events(user: &str) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for line in user.lines() {
        if let Some(rest) = line.strip_prefix('[') {
            if let Some((id, rest)) = rest.split_once("] ") {
                if let Some((head, text)) = rest.split_once(": ") {
                    out.push((id.to_owned(), head.to_owned(), text.to_owned()));
                    continue;
                }
            }
        }
        if let Some(last) = out.last_mut() {
            last.2.push('\n');
            last.2.push_str(line);
        }
    }
    out
}

fn attribution_answer(user: &str) -> Value {
    let mut speakers = Vec::new();
    let mut anonymous = Vec::new();
    let mut used = false;
    for (id, kind, text) in parse_events(user) {
        let as_ = if kind == "narration" {
            "Narrator".to_owned()
        } else if text.contains("Mai Lan") {
            "E-1".to_owned()
        } else {
            used = true;
            "anon:a".to_owned()
        };
        speakers.push(json!({ "event": id, "as": as_ }));
    }
    if used {
        anonymous.push(json!({ "key": "a", "profile": "woman+young" }));
    }
    json!({
        "anonymous": anonymous,
        "speakers": speakers,
        "thoughts": [],
    })
}

fn staging_answer(user: &str) -> Value {
    let mut events: Vec<(String, String)> = parse_events(user)
        .into_iter()
        .map(|(id, who, _)| (id, who))
        .collect();
    let dropped_event = events.pop().map(|(id, _)| id);
    let mut lines = Vec::new();
    let mut at = 0;
    while at < events.len() {
        let who = &events[at].1;
        let mut sources = Vec::new();
        while at < events.len() && &events[at].1 == who {
            sources.push(events[at].0.clone());
            at += 1;
        }
        lines.push(json!({ "sources": sources, "mood": [], "tokens": [] }));
    }
    let dropped = dropped_event.map_or_else(Vec::new, |id| {
        vec![json!({ "event": id, "reason": "stage direction" })]
    });
    json!({ "lines": lines, "dropped": dropped })
}

#[test]
fn the_whole_digest_runs_from_source_text_to_a_script_with_anonymous_speakers() {
    let rig = Rig::new();
    let server = Server::responding(|_, request| {
        let (system, user) = message_of(request);
        let content = if system.contains("Read this chapter for names") {
            json!({
                "entities": [{
                    "ref": "new:mai",
                    "kind": "character",
                    "names": [{ "text": "Mai Lan", "kind": "real" }],
                    "state": [],
                    "hints": [],
                }],
                "glossary": [],
                "progress": {
                    "summary": "Mai Lan enters.",
                    "present": [],
                    "place": null,
                },
            })
            .to_string()
        } else if system.contains("Proofread the text") {
            let text = user
                .split_once('\n')
                .map_or(user.as_str(), |(_, rest)| rest);
            json!({ "text": text, "edits": [] }).to_string()
        } else if system.contains("Attribute every event in this part") {
            attribution_answer(&user).to_string()
        } else if system.contains("Group consecutive events into lines by speaker") {
            staging_answer(&user).to_string()
        } else if system.contains("sound cues") {
            json!({ "cues": [] }).to_string()
        } else {
            json!({}).to_string()
        };
        vec![replying(&content)]
    });
    with_provider(&rig, &server);
    let text = "Mai Lan bước vào.\n“Mai Lan!” ông nói.\n“Ai đó?” một giọng hỏi.";
    let chapter = rig.chapter("https://e.com/1", "One", text);
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let paragraphs: Vec<String> = text.lines().map(str::to_owned).collect();
    ws.seed(
        StepId::CrawlClean,
        &unit(chapter),
        &SourceText {
            chapter,
            title: "One".to_owned(),
            language: "en".to_owned(),
            paragraphs,
        },
    )
    .unwrap();
    drop(ws);
    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestAssemble).unwrap();
    plan.jobs.retain(|job| job.step >= StepId::DigestTranslate);
    let state = |step: StepId| {
        plan.jobs
            .iter()
            .find(|job| job.step == step)
            .map(|job| job.state)
    };
    assert_eq!(state(StepId::DigestTranslate), Some(State::Skipped));
    assert_eq!(state(StepId::DigestJudge), Some(State::Skipped));
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.stopped, None);
    assert_eq!(report.ran, 7);
    assert_eq!(server.hits(), 5);
    let prepared: PreparedPart = ws
        .get(
            &Unit::Part {
                id: part(chapter, 1),
            },
            Some(StepId::DigestPrepare),
        )
        .unwrap()
        .unwrap();
    let last_event = prepared.events.last().unwrap().id;
    let script: Script = ws
        .get(&unit(chapter), Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    assert_eq!(script.chapter, chapter);
    assert!(script.cues.is_empty());
    assert!(script.warnings.is_empty());
    let speakers: Vec<Speaker> = script.lines.iter().map(|line| line.speaker).collect();
    assert_eq!(
        speakers
            .iter()
            .filter(|speaker| matches!(**speaker, Speaker::Entity { id } if id == EntityId(1)))
            .count(),
        1
    );
    assert_eq!(
        speakers
            .iter()
            .filter(|speaker| matches!(speaker, Speaker::Anonymous { .. }))
            .count(),
        1
    );
    assert!(speakers.contains(&Speaker::Anonymous { chapter, n: 1 }));
    assert!(!speakers
        .iter()
        .any(|speaker| matches!(speaker, Speaker::Unnumbered { .. })));
    let json = serde_json::to_value(&script).unwrap();
    assert!(!json.to_string().contains("unnumbered"));
    assert_eq!(
        script.dropped,
        [Dropped {
            event: last_event,
            reason: "stage direction".to_owned(),
        }]
    );
    let mut previous: Option<usize> = None;
    for line in &script.lines {
        assert_eq!(line.id, line.sources[0]);
        let mut expected = String::new();
        let mut positions = Vec::new();
        for source in &line.sources {
            let at = prepared
                .events
                .iter()
                .position(|event| event.id == *source)
                .unwrap();
            positions.push(at);
            expected.push_str(&prepared.events[at].text);
        }
        assert_eq!(line.text, expected);
        if let Some(before) = previous {
            assert!(positions[0] > before, "lines are in order");
        }
        previous = Some(*positions.last().unwrap());
    }
    let before = ws.ledger().events().len();
    let hits = server.hits();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::DigestAssemble).unwrap();
    plan.jobs.retain(|job| job.step >= StepId::DigestTranslate);
    let again = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert_eq!(again.ran, 0);
    assert!(again.failed.is_empty(), "{:?}", again.failed);
    assert_eq!(server.hits(), hits);
    assert_eq!(ws.ledger().events().len(), before);
}

#[test]
fn assemble_reads_warning_text_falling_back_to_why_then_json() {
    let warnings: Vec<Warning> = [
        json!({ "code": "a", "text": "said" }),
        json!({ "code": "b", "why": "because" }),
        json!({ "code": "c", "n": 1 }),
    ]
    .iter()
    .map(warning_of)
    .collect();
    assert_eq!(
        warnings,
        [
            Warning {
                code: "a".to_owned(),
                text: "said".to_owned(),
            },
            Warning {
                code: "b".to_owned(),
                text: "because".to_owned(),
            },
            Warning {
                code: "c".to_owned(),
                text: "{\"code\":\"c\",\"n\":1}".to_owned(),
            },
        ]
    );
}
