#[allow(unused_imports)]
use super::*;

use serde_json::json;

use crate::bible::{Bible, BibleChange, EntityChange, EntityKind, HintChange};
use crate::book::Book;
use crate::contracts::{Anonymous, Cast, CastEntry, EditBy, Line, Script, Slot};
use crate::ids::{ChapterId, EntityId, EventId, LineId, Speaker, Unit};
use crate::ops::{self, Op, OpClass};
use crate::runner::schedule::{self, State};
use crate::runner::{Outcome, Runner};
use crate::steps::StepId;
use crate::testkit::{unit, Rig};
use crate::workspace::Workspace;

const VOICES: &[(&str, &[&str])] = &[
    ("narrator", &["narrator"]),
    ("young-a", &["woman", "young"]),
    ("young-b", &["woman", "young"]),
    ("young-c", &["woman", "young"]),
    ("adult-a", &["man", "adult"]),
    ("adult-b", &["man", "adult"]),
];

const VOCAB: &str = r#"return {
  anonymous = { "woman+young" },
  normalize = function(t) return t end,
}"#;

fn setup(rig: &Rig) {
    rig.engine(VOICES);
    rig.adapter_vocab("en", VOCAB);
    rig.setting("language.target", json!("en"));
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

fn line(chapter: ChapterId, n: u32, speaker: Speaker, text: &str) -> Line {
    Line {
        id: LineId { chapter, n },
        sources: vec![EventId { chapter, n }],
        speaker,
        text: text.to_owned(),
        mood: Vec::new(),
        tokens: Vec::new(),
    }
}

fn script(chapter: ChapterId, speakers: &[Speaker]) -> Script {
    let lines = speakers
        .iter()
        .enumerate()
        .map(|(at, speaker)| line(chapter, at as u32 + 1, *speaker, "Hi."))
        .collect();
    Script {
        chapter,
        lines,
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: vec![Anonymous {
            n: 1,
            profile: "woman+young".to_owned(),
        }],
    }
}

fn seed_script(rig: &Rig, chapter: ChapterId, script: &Script) {
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(StepId::DigestAssemble, &unit(chapter), script)
        .unwrap();
}

fn read_cast(ws: &Workspace) -> Cast {
    let record = ws.ledger().current("Cast", &Unit::Book).unwrap();
    ws.store().get_json(&record.hash).unwrap()
}

#[test]
fn render_cast_runs_when_scripts_exist_and_keeps_a_pinned_entry() {
    let rig = Rig::new();
    setup(&rig);
    let chapter = rig.chapter("https://e.com/1", "One", "Hi.");
    seed_bible(&rig, chapter, &[(1, "woman")]);
    let script = script(
        chapter,
        &[
            Speaker::Entity { id: EntityId(1) },
            Speaker::Narrator,
            Speaker::Narrator,
            Speaker::Anonymous { chapter, n: 1 },
        ],
    );
    seed_script(&rig, chapter, &script);
    let old = Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: vec![CastEntry {
            entity: EntityId(1),
            voice: "adult-a".to_owned(),
            pinned: true,
        }],
        slots: Vec::new(),
    };
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.put::<Cast>(&Unit::Book, &old).unwrap();
    drop(ws);

    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::RenderCast, &Unit::Book)
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let cast = read_cast(&ws);
    assert_eq!(cast.version, 2);
    assert_eq!(cast.engine, "tts");
    assert_eq!(cast.entries.len(), 1);
    assert_eq!(cast.entries[0].entity, EntityId(1));
    assert_eq!(cast.entries[0].voice, "adult-a");
    assert!(cast.entries[0].pinned);

    let role = |profile: &str| -> Slot {
        cast.slots
            .iter()
            .find(|slot| slot.profile == profile && slot.n == 1)
            .cloned()
            .unwrap_or_else(|| panic!("no {profile} slot"))
    };
    assert_eq!(role("Narrator").voice, "narrator");
    let profile: Vec<_> = cast
        .slots
        .iter()
        .filter(|slot| slot.profile == "woman+young")
        .cloned()
        .collect();
    assert_eq!(profile.len(), 2);
    assert_ne!(profile[0].voice, profile[1].voice);
}

#[test]
fn voices_per_profile_is_a_ceiling_and_no_fitting_voice_falls_back_to_narrator() {
    let rig = Rig::new();
    setup(&rig);
    rig.setting("casting.anonymous.voices_per_profile", json!(9));
    rig.adapter_vocab(
        "en",
        "return { anonymous = { \"woman+young\", \"robot\" }, normalize = function(t) return t end }",
    );
    let chapter = rig.chapter("https://e.com/1", "One", "Hi.");
    seed_bible(&rig, chapter, &[]);
    let mut script = script(
        chapter,
        &[Speaker::Narrator, Speaker::Anonymous { chapter, n: 1 }],
    );
    script.anonymous.push(Anonymous {
        n: 2,
        profile: "robot".to_owned(),
    });
    seed_script(&rig, chapter, &script);

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderCast, &Unit::Book)
            .unwrap(),
        Outcome::Next
    );
    let cast = read_cast(&ws);
    let young: Vec<&Slot> = cast
        .slots
        .iter()
        .filter(|slot| slot.profile == "woman+young")
        .collect();
    assert_eq!(young.len(), 3);
    let narrator = cast
        .slots
        .iter()
        .find(|slot| slot.profile == "Narrator")
        .unwrap()
        .voice
        .clone();
    let robot: Vec<&Slot> = cast
        .slots
        .iter()
        .filter(|slot| slot.profile == "robot")
        .collect();
    assert_eq!(robot.len(), 1);
    assert_eq!(robot[0].voice, narrator);
}

#[test]
fn a_changed_script_or_casting_setting_makes_cast_stale_and_reruns() {
    let rig = Rig::new();
    setup(&rig);
    rig.setting("casting.anonymous.voices_per_profile", json!(2));
    let chapter = rig.chapter("https://e.com/1", "One", "Hi.");
    seed_bible(&rig, chapter, &[(1, "woman"), (2, "man")]);
    let first = script(
        chapter,
        &[
            Speaker::Entity { id: EntityId(1) },
            Speaker::Narrator,
            Speaker::Anonymous { chapter, n: 1 },
        ],
    );
    seed_script(&rig, chapter, &first);

    let (mut ws, pool) = rig.open();
    let planned = schedule::plan(&ws, &pool, None, None, StepId::RenderSpeak).unwrap();
    assert_eq!(planned.cast.as_ref().unwrap().state, State::Missing);
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderCast, &Unit::Book)
            .unwrap(),
        Outcome::Next
    );
    let version = read_cast(&ws).version;
    assert_eq!(version, 1);
    drop(ws);

    let (ws, pool) = rig.open();
    let planned = schedule::plan(&ws, &pool, None, None, StepId::RenderSpeak).unwrap();
    assert_eq!(planned.cast.as_ref().unwrap().state, State::Current);

    let changed = script(
        chapter,
        &[
            Speaker::Entity { id: EntityId(1) },
            Speaker::Entity { id: EntityId(2) },
            Speaker::Narrator,
            Speaker::Anonymous { chapter, n: 1 },
        ],
    );
    seed_script(&rig, chapter, &changed);
    let (ws, pool) = rig.open();
    let planned = schedule::plan(&ws, &pool, None, None, StepId::RenderSpeak).unwrap();
    assert_eq!(planned.cast.as_ref().unwrap().state, State::Stale);
    drop(ws);

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderCast, &Unit::Book)
            .unwrap(),
        Outcome::Next
    );
    let cast = read_cast(&ws);
    assert_eq!(cast.version, version + 1);
    assert_eq!(cast.entries.len(), 2);
    drop(ws);

    rig.setting("casting.anonymous.voices_per_profile", json!(3));
    let (ws, pool) = rig.open();
    let planned = schedule::plan(&ws, &pool, None, None, StepId::RenderSpeak).unwrap();
    assert_eq!(planned.cast.as_ref().unwrap().state, State::Stale);
    drop(ws);

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderCast, &Unit::Book)
            .unwrap(),
        Outcome::Next
    );
    let cast = read_cast(&ws);
    assert_eq!(cast.version, version + 2);
    let slots: Vec<_> = cast
        .slots
        .iter()
        .filter(|slot| slot.profile == "woman+young")
        .collect();
    assert_eq!(slots.len(), 3);
}

#[test]
fn bm_cast_set_and_recast_move_only_what_the_user_did_not_pin() {
    let rig = Rig::new();
    setup(&rig);
    let old = Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: vec![
            CastEntry {
                entity: EntityId(1),
                voice: "young-a".to_owned(),
                pinned: false,
            },
            CastEntry {
                entity: EntityId(2),
                voice: "adult-a".to_owned(),
                pinned: false,
            },
        ],
        slots: vec![
            Slot {
                profile: "woman+young".to_owned(),
                n: 1,
                voice: "young-a".to_owned(),
            },
            Slot {
                profile: "woman+young".to_owned(),
                n: 2,
                voice: "young-b".to_owned(),
            },
        ],
    };
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(StepId::RenderCast, &Unit::Book, &old).unwrap();
    drop(ws);

    let edit = |action: &str, payload: serde_json::Value| rig.cast_edit(action, payload);
    let result = edit("set", json!({ "entity": "E-1", "voice": "young-b" })).unwrap();
    assert_eq!(result.output["changed"], json!(true));
    let (ws, _) = rig.open();
    let cast = ws.get::<Cast>(&Unit::Book, None).unwrap().unwrap();
    assert_eq!(cast.version, 2);
    assert_eq!(cast.entries[0].voice, "young-b");
    assert!(cast.entries[0].pinned);
    assert!(!cast.entries[1].pinned);
    drop(ws);

    let result = edit("recast", json!({ "entity": "E-2" })).unwrap();
    assert_eq!(result.output["changed"], json!(true));
    let (ws, _) = rig.open();
    let cast = ws.get::<Cast>(&Unit::Book, None).unwrap().unwrap();
    assert_eq!(cast.version, 3);
    assert_eq!(cast.entries.len(), 1);
    assert_eq!(cast.entries[0].entity, EntityId(1));
    assert!(cast.entries[0].pinned);
    assert_eq!(cast.slots.len(), 2);
    drop(ws);

    let result = edit("recast", json!({})).unwrap();
    assert_eq!(result.output["changed"], json!(true));
    let (ws, _) = rig.open();
    let cast = ws.get::<Cast>(&Unit::Book, None).unwrap().unwrap();
    assert_eq!(cast.version, 4);
    assert_eq!(cast.entries.len(), 1);
    assert_eq!(cast.entries[0].entity, EntityId(1));
    assert!(cast.slots.is_empty());
    drop(ws);

    let err = edit("set", json!({ "entity": "E-1", "voice": "nope" })).unwrap_err();
    assert!(format!("{err:#}").contains("nope"), "{err:#}");
}

#[test]
fn show_cast_prints_the_current_cast() {
    let rig = Rig::new();
    let cast = Cast {
        version: 3,
        engine: "tts".to_owned(),
        entries: vec![CastEntry {
            entity: EntityId(1),
            voice: "young-a".to_owned(),
            pinned: true,
        }],
        slots: vec![Slot {
            profile: "Narrator".to_owned(),
            n: 1,
            voice: "narrator".to_owned(),
        }],
    };
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(StepId::RenderCast, &Unit::Book, &cast).unwrap();
    drop(ws);

    let result = ops::apply(
        rig.root.path(),
        &Op::Read {
            workspace: "mybook".to_owned(),
            query: "cast".to_owned(),
            args: json!({}),
        },
        false,
    )
    .unwrap();
    assert_eq!(result.class, OpClass::Read);
    assert_eq!(result.output, serde_json::to_value(&cast).unwrap());
}

#[test]
fn render_cast_gives_each_speaker_a_voice_and_keeps_existing_ones() {
    let rig = Rig::new();
    setup(&rig);
    let chapter = rig.chapter("https://e.com/1", "One", "Hi.");
    seed_bible(&rig, chapter, &[(1, "woman")]);
    let script = script(
        chapter,
        &[Speaker::Entity { id: EntityId(1) }, Speaker::Narrator],
    );
    seed_script(&rig, chapter, &script);
    let old = Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: vec![CastEntry {
            entity: EntityId(1),
            voice: "young-a".to_owned(),
            pinned: false,
        }],
        slots: Vec::new(),
    };
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.put::<Cast>(&Unit::Book, &old).unwrap();
    drop(ws);

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderCast, &Unit::Book)
            .unwrap(),
        Outcome::Next
    );
    let cast = read_cast(&ws);
    assert_eq!(cast.version, 2);
    assert_eq!(cast.entries.len(), 1);
    assert_eq!(cast.entries[0].voice, "young-a");
    assert!(cast
        .slots
        .iter()
        .any(|slot| slot.profile == "Narrator" && slot.n == 1));
    let profile: Vec<_> = cast
        .slots
        .iter()
        .filter(|slot| slot.profile == "woman+young")
        .collect();
    assert_eq!(profile.len(), 2);
    assert_ne!(profile[0].voice, profile[1].voice);
    drop(ws);

    rig.adapter_vocab("en-US", VOCAB);
    rig.setting("language.target", json!("en-US"));
    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderCast, &Unit::Book)
            .unwrap(),
        Outcome::Next
    );
    let same = read_cast(&ws);
    assert_eq!(same.version, cast.version);
    assert_eq!(same.entries, cast.entries);
    assert_eq!(same.slots, cast.slots);
}

#[test]
fn anonymous_narrator_mode_picks_one_slot_apart_from_the_narrator() {
    let rig = Rig::new();
    setup(&rig);
    rig.setting("casting.anonymous.mode", json!("narrator"));
    let chapter = rig.chapter("https://e.com/1", "One", "Hi.");
    seed_bible(&rig, chapter, &[]);
    let script = script(chapter, &[Speaker::Narrator]);
    seed_script(&rig, chapter, &script);

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderCast, &Unit::Book)
            .unwrap(),
        Outcome::Next
    );
    let cast = read_cast(&ws);
    let narrator = cast
        .slots
        .iter()
        .find(|slot| slot.profile == "Narrator")
        .unwrap()
        .voice
        .clone();
    let anonymous: Vec<_> = cast
        .slots
        .iter()
        .filter(|slot| slot.profile == "anonymous")
        .collect();
    assert_eq!(anonymous.len(), 1);
    assert_eq!(anonymous[0].n, 1);
    assert_ne!(anonymous[0].voice, narrator);
}

#[test]
fn a_cast_invariant_refuses_an_unknown_or_wrong_language_voice() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str])] = &[
        ("narrator", &["narrator"]),
        ("young-a", &["woman", "young"]),
    ];
    rig.engine(voices);
    rig.adapter_vocab(
        "en",
        "return { anonymous = { \"woman+young\" }, normalize = function(t) return t end }",
    );
    rig.setting("language.target", json!("en"));
    let (ws, pool) = rig.open();
    let unit = Unit::Book;
    let input = json!({ "Bible": { "entities": [] } });
    let unknown = Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: Vec::new(),
        slots: vec![Slot {
            profile: "Narrator".to_owned(),
            n: 1,
            voice: "nope".to_owned(),
        }],
    };
    let err = crate::invariants::check(
        &ws,
        StepId::RenderCast,
        &unit,
        &serde_json::to_value(&unknown).unwrap(),
        &pool,
        &input,
    )
    .unwrap_err();
    assert!(err.contains("nope"), "{err}");

    let good = Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: Vec::new(),
        slots: vec![Slot {
            profile: "Narrator".to_owned(),
            n: 1,
            voice: "narrator".to_owned(),
        }],
    };
    assert!(crate::invariants::check(
        &ws,
        StepId::RenderCast,
        &unit,
        &serde_json::to_value(&good).unwrap(),
        &pool,
        &input,
    )
    .is_ok());

    rig.adapter_vocab(
        "vi",
        "return { anonymous = { \"woman+young\" }, normalize = function(t) return t end }",
    );
    rig.setting("language.target", json!("vi"));
    let (ws, pool) = rig.open();
    let err = crate::invariants::check(
        &ws,
        StepId::RenderCast,
        &unit,
        &serde_json::to_value(&good).unwrap(),
        &pool,
        &input,
    )
    .unwrap_err();
    assert!(err.contains("speak"), "{err}");
}

#[test]
fn a_prompt_defined_special_character_takes_its_voice_from_the_entity_hint() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str])] = &[
        ("narrator", &["narrator"]),
        ("system-voice", &["system"]),
        ("young-a", &["woman", "young"]),
    ];
    rig.engine(voices);
    rig.adapter_vocab("en", VOCAB);
    rig.setting("language.target", json!("en"));
    let chapter = rig.chapter("https://e.com/1", "One", "Hi.");
    seed_bible(&rig, chapter, &[(1, "system")]);
    let script = script(
        chapter,
        &[Speaker::Entity { id: EntityId(1) }, Speaker::Narrator],
    );
    seed_script(&rig, chapter, &script);

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderCast, &Unit::Book)
            .unwrap(),
        Outcome::Next
    );
    let cast = read_cast(&ws);
    assert_eq!(cast.entries.len(), 1);
    assert_eq!(cast.entries[0].entity, EntityId(1));
    assert_eq!(cast.entries[0].voice, "system-voice");
    assert!(cast
        .slots
        .iter()
        .any(|slot| slot.profile == "Narrator" && slot.voice == "narrator"));
}
