#[allow(unused_imports)]
use super::*;

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::bible::{Bible, BibleChange, EntityChange, EntityKind, HintChange};
use crate::book::Book;
use crate::contracts::{Anonymous, Cast, EditBy, Line, Script, Slot, Take, TakeSpec, Token};
use crate::failure::FailureKind;
use crate::ids::{ChapterId, EntityId, EventId, LineId, Speaker, TakeId, Unit};
use crate::ops::{self, Op, OpClass, Target};
use crate::runner::schedule::{self, State};
use crate::runner::{Outcome, Runner};
use crate::steps::StepId;
use crate::store::BlobKind;
use crate::testkit::{unit, Answer, Rig, Server};
use crate::workspace::Workspace;

const VOICES: &[(&str, &[&str], &[&str])] = &[
    ("narrator", &["narrator"], &[]),
    ("young-a", &["woman", "young"], &[]),
    ("young-b", &["woman", "young"], &[]),
    ("adult-a", &["man", "adult"], &[]),
];

const VOCAB: &str = r#"return {
  anonymous = { "woman+young" },
  normalize = function(t) return t end,
}"#;

fn setup(rig: &Rig, base: &str, voices: &[(&str, &[&str], &[&str])]) {
    rig.engine(base, voices);
    rig.adapter_vocab("en", VOCAB);
    rig.setting("language.target", json!("en"));
}

fn line(
    chapter: ChapterId,
    n: u32,
    speaker: Speaker,
    text: &str,
    mood: &[&str],
    tokens: Vec<Token>,
) -> Line {
    Line {
        id: LineId { chapter, n },
        sources: vec![EventId { chapter, n }],
        speaker,
        text: text.to_owned(),
        mood: mood.iter().map(|m| (*m).to_owned()).collect(),
        tokens,
    }
}

fn seed_script(rig: &Rig, chapter: ChapterId, script: &Script) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(StepId::DigestAssemble, &unit(chapter), script)
        .unwrap();
}

fn seed_cast(rig: &Rig, cast: &Cast) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.put::<Cast>(&Unit::Book, cast).unwrap();
}

fn seed_bible(rig: &Rig, chapter: ChapterId, entities: &[(u64, &str)]) {
    let book = Book::empty("mybook");
    let changes = entities
        .iter()
        .map(|(id, hint)| EntityChange {
            id: EntityId(*id),
            kind: EntityKind::Character,
            names: Vec::new(),
            state: Vec::new(),
            hints: vec![HintChange {
                field: "voice".to_owned(),
                values: vec![(*hint).to_owned()],
                avoid: Vec::new(),
            }],
            by: EditBy::Model,
        })
        .collect();
    let bible = Bible::replay(
        &[BibleChange {
            chapter,
            entities: changes,
            glossary: Vec::new(),
            progress: None,
            mentions: Vec::new(),
        }],
        0,
        &book,
    );
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(StepId::DigestBible, &Unit::Book, &bible).unwrap();
}

fn take_unit(id: TakeId) -> Unit {
    Unit::Take { id }
}

fn speak_answer(body: &str) -> Vec<Answer> {
    vec![Answer {
        path: "/speak",
        status: 200,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    }]
}

fn good_answer() -> Vec<Answer> {
    speak_answer(
        &json!({
            "audio": "00ff10",
            "format": "wav",
            "duration": 1.0,
        })
        .to_string(),
    )
}

fn line_take(chapter: ChapterId, n: u32) -> TakeId {
    TakeId::Line {
        chapter,
        line: LineId { chapter, n },
    }
}

fn accepted_takes(ws: &Workspace, target: &Unit) -> usize {
    ws.ledger()
        .events()
        .iter()
        .filter(|event| {
            matches!(&event.kind,
                crate::ledger::LogKind::Artifact { record }
                if record.contract == "Take"
                    && record.unit == *target
                    && record.status == crate::ledger::Status::Accepted)
        })
        .count()
}

fn narrator_cast() -> Cast {
    Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: Vec::new(),
        slots: vec![Slot {
            profile: "Narrator".to_owned(),
            n: 1,
            voice: "narrator".to_owned(),
        }],
    }
}

#[test]
fn render_speak_calls_the_engine_stores_audio_and_keeps_the_take() {
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let capture = seen.clone();
    let server = Server::responding(move |_, request| {
        capture.lock().unwrap().push(request.clone());
        good_answer()
    });
    let rig = Rig::new();
    setup(&rig, &server.base, &[("narrator", &["narrator"], &[])]);
    let chapter = rig.chapter("https://e.com/1", "One", "Hello.");
    let token = Token {
        class: "sound".to_owned(),
        phrase: "ring".to_owned(),
        start: 0,
        end: 4,
        reason: "written".to_owned(),
    };
    let script = Script {
        chapter,
        lines: vec![line(
            chapter,
            1,
            Speaker::Narrator,
            "Hello.",
            &["calm"],
            vec![token.clone()],
        )],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    seed_script(&rig, chapter, &script);
    seed_cast(&rig, &narrator_cast());

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderLines, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    let id = line_take(chapter, 1);
    let target = take_unit(id);
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSpeak, &target)
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(server.hits(), 1);
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request["voice"], "narrator");
    assert_eq!(request["text"], "Hello.");
    assert_eq!(
        request["tokens"],
        serde_json::to_value(vec![token]).unwrap()
    );
    assert_eq!(request["controls"], json!({ "moods": ["calm"] }));
    assert!(request["seed"].is_u64());
    assert_eq!(request["format"], "wav");
    assert_eq!(request.as_object().unwrap().len(), 6);
    drop(requests);

    let record = ws.ledger().current("Take", &target).unwrap().clone();
    assert_eq!(record.step, Some(StepId::RenderSpeak));
    let take: Take = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(take.id, id);
    assert_eq!(take.format, "wav");
    assert_eq!(take.duration, 1.0);
    assert_eq!(take.audio.kind, BlobKind::Audio);
    let bytes = ws.store().get(BlobKind::Audio, &take.audio.hash).unwrap();
    assert_eq!(bytes, vec![0x00, 0xff, 0x10]);
    assert_eq!(take.audio.size, 3);
}

#[test]
fn a_bad_engine_answer_spends_an_ask_and_a_pinned_take_stays_on_reroll() {
    let server = Server::responding(|hit, _| {
        if hit == 1 {
            speak_answer("not json")
        } else {
            good_answer()
        }
    });
    let rig = Rig::new();
    setup(&rig, &server.base, &[("narrator", &["narrator"], &[])]);
    let chapter = rig.chapter("https://e.com/1", "One", "Hello.");
    let script = Script {
        chapter,
        lines: vec![line(
            chapter,
            1,
            Speaker::Narrator,
            "Hello.",
            &[],
            Vec::new(),
        )],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    seed_script(&rig, chapter, &script);
    seed_cast(&rig, &narrator_cast());

    let (mut ws, pool) = rig.open();
    let target = take_unit(line_take(chapter, 1));
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderLines, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSpeak, &target)
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(server.hits(), 2);
    let take_record = ws.ledger().current("Take", &target).unwrap().clone();
    assert_eq!(take_record.attempt, 2);
    assert!(crate::testkit::kinds(ws.ledger().events())
        .iter()
        .any(|kind| kind.starts_with("verdict:retry:engine")));
    let hash = take_record.hash.to_string();
    assert_eq!(accepted_takes(&ws, &target), 1);
    drop(ws);

    let root = rig.root.path();
    let chapter_key = chapter.to_string();
    let pin = Op::Edit {
        workspace: "mybook".to_owned(),
        target: Target::Settings,
        action: "take_pin".to_owned(),
        payload: json!({ "chapter": chapter_key, "line": "1", "take": hash }),
    };
    assert!(ops::apply(root, &pin, false).unwrap().output["changed"] == true);
    let reroll = Op::Edit {
        workspace: "mybook".to_owned(),
        target: Target::Settings,
        action: "take_reroll".to_owned(),
        payload: json!({ "chapter": chapter_key, "line": "1" }),
    };
    let result = ops::apply(root, &reroll, false).unwrap();
    assert_eq!(result.class, OpClass::Redo);
    assert_eq!(result.output["pinned"], true);
    assert_eq!(result.output["salt"], 1);
    assert_eq!(result.output["stale"], json!([]));

    let (mut ws, pool) = rig.open();
    assert_eq!(
        ws.settings().get(&format!("takes.salts.{chapter_key}:1")),
        Some(&json!(1))
    );
    assert_eq!(
        ws.ledger()
            .current("Take", &target)
            .unwrap()
            .hash
            .to_string(),
        hash
    );
    assert_eq!(server.hits(), 2);
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSpeak, &target)
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(server.hits(), 2);
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderLines, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    let spec_record = ws.ledger().current("TakeSpec", &target).unwrap().clone();
    let spec: TakeSpec = ws.store().get_json(&spec_record.hash).unwrap();
    assert_eq!(spec.salt, 1);
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSpeak, &target)
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(server.hits(), 2);
    assert_eq!(
        ws.ledger()
            .current("Take", &target)
            .unwrap()
            .hash
            .to_string(),
        hash
    );
    drop(ws);

    let bogus = Op::Edit {
        workspace: "mybook".to_owned(),
        target: Target::Settings,
        action: "take_pin".to_owned(),
        payload: json!({
            "chapter": chapter_key,
            "line": "1",
            "take": "0".repeat(64),
        }),
    };
    assert!(ops::apply(root, &bogus, false).unwrap().output["changed"] == true);
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::RenderSpeak, &target)
        .unwrap();
    match outcome {
        Outcome::Fail(failure) => {
            assert_eq!(failure.kind, FailureKind::Permanent);
            assert_eq!(failure.code, "pin_mismatch");
            assert_eq!(failure.blame, StepId::RenderSpeak);
        }
        other => panic!("expected pin_mismatch, got {other:?}"),
    }
    assert_eq!(server.hits(), 2);
    assert_eq!(
        ws.ledger()
            .current("Take", &target)
            .unwrap()
            .hash
            .to_string(),
        hash
    );
    assert_eq!(accepted_takes(&ws, &target), 1);
}

#[test]
fn the_whole_render_runs_from_script_to_takes_and_stays_current() {
    let server = Server::responding(|_, _| good_answer());
    let rig = Rig::new();
    setup(&rig, &server.base, VOICES);
    let chapter = rig.chapter("https://e.com/1", "One", "Hello there. Once. Who?");
    seed_bible(&rig, chapter, &[(1, "woman")]);
    let script = Script {
        chapter,
        lines: vec![
            line(
                chapter,
                1,
                Speaker::Entity { id: EntityId(1) },
                "Hello there.",
                &[],
                Vec::new(),
            ),
            line(
                chapter,
                2,
                Speaker::Narrator,
                "Once upon a time.",
                &[],
                Vec::new(),
            ),
            line(
                chapter,
                3,
                Speaker::Anonymous { chapter, n: 1 },
                "Who is it?",
                &[],
                Vec::new(),
            ),
        ],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: vec![Anonymous {
            n: 1,
            profile: "woman+young".to_owned(),
        }],
    };
    seed_script(&rig, chapter, &script);

    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::RenderSpeak).unwrap();
    plan.jobs
        .retain(|job| matches!(job.step, StepId::RenderLines | StepId::RenderSpeak));
    assert!(plan.cast.is_some());
    assert!(
        plan.jobs
            .iter()
            .any(|job| job.step == StepId::RenderLines && job.state == State::Missing),
        "{:?}",
        plan.jobs
    );
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.stopped, None);
    // render.cast, render.lines, and the title plus three line takes.
    assert_eq!(report.ran, 6);
    assert_eq!(server.hits(), 4);

    let cast: Cast = ws
        .store()
        .get_json(&ws.ledger().current("Cast", &Unit::Book).unwrap().hash)
        .unwrap();
    assert!(cast.entries.iter().any(|entry| entry.entity == EntityId(1)));
    assert_eq!(
        cast.slots
            .iter()
            .filter(|slot| slot.profile == "woman+young")
            .count(),
        2
    );
    let mut takes = vec![TakeId::Title { chapter }];
    takes.extend((1..=3).map(|n| line_take(chapter, n)));
    for id in &takes {
        let target = take_unit(*id);
        assert!(
            ws.ledger().current("TakeSpec", &target).is_some(),
            "no TakeSpec for {id}"
        );
        let record = ws
            .ledger()
            .current("Take", &target)
            .unwrap_or_else(|| panic!("no Take for {id}"));
        let take: Take = ws.store().get_json(&record.hash).unwrap();
        assert_eq!(take.id, *id);
        assert_eq!(take.audio.kind, BlobKind::Audio);
        assert_eq!(
            ws.store().get(BlobKind::Audio, &take.audio.hash).unwrap(),
            vec![0x00, 0xff, 0x10]
        );
    }

    let hits = server.hits();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::RenderSpeak).unwrap();
    assert_eq!(plan.cast.as_ref().unwrap().state, State::Current);
    plan.jobs
        .retain(|job| matches!(job.step, StepId::RenderLines | StepId::RenderSpeak));
    for job in &plan.jobs {
        assert_eq!(job.state, State::Current, "{job:?}");
    }
    assert_eq!(
        plan.jobs
            .iter()
            .filter(|job| job.step == StepId::RenderSpeak)
            .count(),
        4
    );
    let again = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert_eq!(again.ran, 0);
    assert!(again.failed.is_empty(), "{:?}", again.failed);
    assert_eq!(server.hits(), hits);
}
