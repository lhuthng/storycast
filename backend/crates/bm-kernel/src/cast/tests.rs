use super::*;
use crate::contracts::EditBy;
use crate::ids::ChapterId;
use crate::testkit::Rig;

#[test]
fn render_cast_gives_each_speaker_a_voice_and_keeps_existing_ones() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str], &[&str])] = &[
        ("narrator", &["narrator"], &[]),
        ("young-a", &["woman", "young"], &[]),
        ("young-b", &["woman", "young"], &[]),
        ("adult-a", &["man", "adult"], &[]),
    ];
    rig.engine("http://127.0.0.1:9/tts", voices);
    let (_, pool) = rig.open();
    let engine = pool.engine().unwrap();
    let chapter = ChapterId::from_url("https://e.com/1");
    let book = crate::book::Book::empty("b");
    let bible = crate::bible::Bible::replay(
        &[crate::bible::BibleChange {
            chapter,
            entities: vec![crate::bible::EntityChange {
                id: crate::ids::EntityId(1),
                kind: crate::bible::EntityKind::Character,
                names: Vec::new(),
                state: Vec::new(),
                hints: vec![crate::bible::HintChange {
                    field: "voice".to_owned(),
                    values: vec!["woman".to_owned()],
                    avoid: Vec::new(),
                }],
                by: EditBy::Model,
            }],
            glossary: Vec::new(),
            progress: None,
            mentions: Vec::new(),
        }],
        1,
        &book,
    );
    let script = crate::contracts::Script {
        chapter,
        anonymous: vec![crate::contracts::Anonymous {
            n: 1,
            profile: "woman+young".to_owned(),
        }],
        lines: vec![
            crate::contracts::Line {
                id: crate::ids::LineId { chapter, n: 1 },
                speaker: crate::ids::Speaker::Entity {
                    id: crate::ids::EntityId(1),
                },
                text: "Hi.".to_owned(),
                sources: vec![crate::ids::EventId { chapter, n: 1 }],
                mood: Vec::new(),
                tokens: Vec::new(),
            },
            crate::contracts::Line {
                id: crate::ids::LineId { chapter, n: 2 },
                speaker: crate::ids::Speaker::Narrator,
                text: "Once.".to_owned(),
                sources: vec![crate::ids::EventId { chapter, n: 2 }],
                mood: Vec::new(),
                tokens: Vec::new(),
            },
        ],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
    };
    let input = serde_json::json!({
        "Bible": serde_json::to_value(&bible).unwrap(),
        "Scripts": [{ "chapter": chapter, "script": script }],
    });
    let casting = serde_json::json!({ "anonymous": { "mode": "combo", "voices_per_profile": 2 } });
    let old = crate::contracts::Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: vec![crate::contracts::CastEntry {
            entity: crate::ids::EntityId(1),
            voice: "young-a".to_owned(),
            pinned: false,
        }],
        slots: Vec::new(),
    };
    let profiles = vec!["woman+young".to_owned()];
    let cast = render(&input, &old, engine, "en", &profiles, &casting, true).unwrap();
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
    let same = render(&input, &cast, engine, "en", &profiles, &casting, true).unwrap();
    assert_eq!(same.version, cast.version);
    assert_eq!(same.entries, cast.entries);
    assert_eq!(same.slots, cast.slots);
}

#[test]
fn anonymous_combo_slots_are_distinct_and_narrator_mode_picks_one() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str], &[&str])] = &[
        ("narrator", &["narrator"], &[]),
        ("young-a", &["woman", "young"], &[]),
        ("young-b", &["woman", "young"], &[]),
        ("adult-a", &["man", "adult"], &[]),
    ];
    rig.engine("http://127.0.0.1:9/tts", voices);
    let (_, pool) = rig.open();
    let engine = pool.engine().unwrap();
    let chapter = ChapterId::from_url("https://e.com/1");
    let script = crate::contracts::Script {
        chapter,
        anonymous: vec![crate::contracts::Anonymous {
            n: 1,
            profile: "woman+young".to_owned(),
        }],
        lines: vec![crate::contracts::Line {
            id: crate::ids::LineId { chapter, n: 1 },
            speaker: crate::ids::Speaker::Anonymous { chapter, n: 1 },
            text: "Hi.".to_owned(),
            sources: vec![crate::ids::EventId { chapter, n: 1 }],
            mood: Vec::new(),
            tokens: Vec::new(),
        }],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
    };
    let input = serde_json::json!({
        "Bible": serde_json::to_value(crate::bible::Bible {
            version: 0,
            entities: Vec::new(),
            glossary: Vec::new(),
            progress: Vec::new(),
            relations: Vec::new(),
        })
        .unwrap(),
        "Scripts": [{ "chapter": chapter, "script": script }],
    });
    let profiles = vec!["woman+young".to_owned()];
    let combo = serde_json::json!({ "anonymous": { "mode": "combo", "voices_per_profile": 2 } });
    let old = crate::contracts::Cast::empty();
    let cast = render(&input, &old, engine, "en", &profiles, &combo, true).unwrap();
    let voices: Vec<&str> = cast
        .slots
        .iter()
        .filter(|slot| slot.profile == "woman+young")
        .map(|slot| slot.voice.as_str())
        .collect();
    assert_eq!(voices.len(), 2);
    assert_ne!(voices[0], voices[1]);

    let narrator = serde_json::json!({ "anonymous": { "mode": "narrator" } });
    let cast = render(&input, &old, engine, "en", &profiles, &narrator, true).unwrap();
    let slots: Vec<_> = cast
        .slots
        .iter()
        .filter(|slot| slot.profile == "anonymous")
        .collect();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].n, 1);
    let narrator_voice = cast
        .slots
        .iter()
        .find(|slot| slot.profile == "Narrator")
        .unwrap()
        .voice
        .clone();
    assert_ne!(slots[0].voice, narrator_voice);
}

#[test]
fn a_cast_invariant_refuses_an_unknown_or_wrong_language_voice() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str], &[&str])] = &[
        ("narrator", &["narrator"], &[]),
        ("young-a", &["woman", "young"], &[]),
    ];
    rig.engine("http://127.0.0.1:9/tts", voices);
    rig.adapter_vocab(
        "en",
        "return { anonymous = { \"woman+young\" }, normalize = function(t) return t end }",
    );
    rig.setting("language.target", serde_json::json!("en"));
    let (ws, pool) = rig.open();
    let unit = crate::ids::Unit::Book;
    let input = serde_json::json!({ "Bible": { "entities": [] } });
    let unknown = crate::contracts::Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: Vec::new(),
        slots: vec![crate::contracts::Slot {
            profile: "Narrator".to_owned(),
            n: 1,
            voice: "nope".to_owned(),
        }],
    };
    let err = crate::invariants::check(
        &ws,
        crate::steps::StepId::RenderCast,
        &unit,
        &serde_json::to_value(&unknown).unwrap(),
        &pool,
        &input,
    )
    .unwrap_err();
    assert!(err.contains("nope"), "{err}");

    let good = crate::contracts::Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries: Vec::new(),
        slots: vec![crate::contracts::Slot {
            profile: "Narrator".to_owned(),
            n: 1,
            voice: "narrator".to_owned(),
        }],
    };
    assert!(crate::invariants::check(
        &ws,
        crate::steps::StepId::RenderCast,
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
    rig.setting("language.target", serde_json::json!("vi"));
    let (ws, pool) = rig.open();
    let err = crate::invariants::check(
        &ws,
        crate::steps::StepId::RenderCast,
        &unit,
        &serde_json::to_value(&good).unwrap(),
        &pool,
        &input,
    )
    .unwrap_err();
    assert!(err.contains("speak"), "{err}");
}
