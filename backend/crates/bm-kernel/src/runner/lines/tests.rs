#[allow(unused_imports)]
use super::*;

use serde_json::json;

use crate::contracts::{
    Anchor, Anonymous, Cast, CastEntry, Cue, CueKind, Edge, Line, LinePos, Script, Slot, TakeMark,
    TakeSpec, Token,
};
use crate::ids::{ChapterId, EntityId, EventId, LineId, Speaker, TakeId, Unit};
use crate::runner::{Outcome, Runner};
use crate::steps::StepId;
use crate::testkit::{unit, Rig};
use crate::workspace::Workspace;

const VOICES: &[(&str, &[&str])] = &[
    ("narrator", &["narrator"]),
    ("young-a", &["woman", "young"]),
    ("young-b", &["woman", "young"]),
    ("adult-a", &["man", "adult"]),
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

fn take_unit(id: TakeId) -> Unit {
    Unit::Take { id }
}

fn spec_of(ws: &Workspace, unit: &Unit) -> (TakeSpec, crate::ledger::ArtifactRecord) {
    let record = ws
        .ledger()
        .current("TakeSpec", unit)
        .unwrap_or_else(|| panic!("no current TakeSpec on {unit}"))
        .clone();
    let spec: TakeSpec = ws.store().get_json(&record.hash).unwrap();
    (spec, record)
}

fn base_cast(entries: Vec<CastEntry>, slots: Vec<Slot>) -> Cast {
    Cast {
        version: 1,
        engine: "tts".to_owned(),
        entries,
        slots,
    }
}

#[test]
fn render_lines_writes_a_title_take_and_one_spec_per_line_with_cast_voices() {
    let rig = Rig::new();
    setup(&rig);
    let chapter = rig.chapter("https://e.com/1", "One", "Once. Hi. Status. Who?");
    let token = Token {
        class: "sound".to_owned(),
        phrase: "ring".to_owned(),
        start: 0,
        end: 4,
        reason: "written".to_owned(),
    };
    let script = Script {
        chapter,
        lines: vec![
            line(
                chapter,
                1,
                Speaker::Narrator,
                "Once.",
                &["calm"],
                vec![token.clone()],
            ),
            line(
                chapter,
                2,
                Speaker::Entity { id: EntityId(1) },
                "Hi.",
                &[],
                Vec::new(),
            ),
            line(
                chapter,
                3,
                Speaker::Entity { id: EntityId(2) },
                "Status.",
                &[],
                Vec::new(),
            ),
            line(
                chapter,
                4,
                Speaker::Anonymous { chapter, n: 1 },
                "Who?",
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
    seed_cast(
        &rig,
        &base_cast(
            vec![
                CastEntry {
                    entity: EntityId(1),
                    voice: "young-b".to_owned(),
                    pinned: false,
                },
                CastEntry {
                    entity: EntityId(2),
                    voice: "adult-a".to_owned(),
                    pinned: false,
                },
            ],
            vec![
                Slot {
                    profile: "Narrator".to_owned(),
                    n: 1,
                    voice: "narrator".to_owned(),
                },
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
        ),
    );

    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::RenderLines, &unit(chapter))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);

    let title_unit = take_unit(TakeId::Title { chapter });
    let (title, title_record) = spec_of(&ws, &title_unit);
    assert_eq!(title_record.step, Some(StepId::RenderLines));
    assert_eq!(title.id, TakeId::Title { chapter });
    assert_eq!(title.speaker, Speaker::Narrator);
    assert_eq!(title.voice, "narrator");
    assert_eq!(title.text, "One");
    assert!(title.tokens.is_empty());
    assert_eq!(title.controls, json!({ "moods": [] }));
    assert_eq!(title.salt, 0);

    let expected = [
        (1, Speaker::Narrator, "narrator", "Once.", true),
        (
            2,
            Speaker::Entity { id: EntityId(1) },
            "young-b",
            "Hi.",
            false,
        ),
        (
            3,
            Speaker::Entity { id: EntityId(2) },
            "adult-a",
            "Status.",
            false,
        ),
        (
            4,
            Speaker::Anonymous { chapter, n: 1 },
            "young-a",
            "Who?",
            false,
        ),
    ];
    for (n, speaker, voice, text, first) in expected {
        let id = TakeId::Line {
            chapter,
            line: LineId { chapter, n },
        };
        let (spec, record) = spec_of(&ws, &take_unit(id));
        assert_eq!(record.step, Some(StepId::RenderLines));
        assert_eq!(spec.id, id);
        assert_eq!(spec.speaker, speaker);
        assert_eq!(spec.voice, voice);
        assert_eq!(spec.text, text);
        assert_eq!(spec.salt, 0);
        if first {
            assert_eq!(spec.tokens, vec![token.clone()]);
            assert_eq!(spec.controls, json!({ "moods": ["calm"] }));
        } else {
            assert!(spec.tokens.is_empty());
            assert_eq!(spec.controls, json!({ "moods": [] }));
        }
    }
}

#[test]
fn anonymous_speakers_spread_over_the_profiles_slots_in_a_chapter() {
    let rig = Rig::new();
    setup(&rig);
    let chapter = rig.chapter("https://e.com/1", "One", "A. B. C.");
    let script = Script {
        chapter,
        lines: vec![
            line(
                chapter,
                1,
                Speaker::Anonymous { chapter, n: 1 },
                "A.",
                &[],
                Vec::new(),
            ),
            line(
                chapter,
                2,
                Speaker::Anonymous { chapter, n: 2 },
                "B.",
                &[],
                Vec::new(),
            ),
            line(
                chapter,
                3,
                Speaker::Anonymous { chapter, n: 3 },
                "C.",
                &[],
                Vec::new(),
            ),
        ],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: vec![
            Anonymous {
                n: 1,
                profile: "woman+young".to_owned(),
            },
            Anonymous {
                n: 2,
                profile: "woman+young".to_owned(),
            },
            Anonymous {
                n: 3,
                profile: "woman+young".to_owned(),
            },
        ],
    };
    seed_script(&rig, chapter, &script);
    seed_cast(
        &rig,
        &base_cast(
            Vec::new(),
            vec![
                Slot {
                    profile: "Narrator".to_owned(),
                    n: 1,
                    voice: "narrator".to_owned(),
                },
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
        ),
    );

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderLines, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    let voices: Vec<String> = (1..=3)
        .map(|n| {
            let id = TakeId::Line {
                chapter,
                line: LineId { chapter, n },
            };
            spec_of(&ws, &take_unit(id)).0.voice
        })
        .collect();
    assert_eq!(voices, ["young-a", "young-b", "young-a"]);
}

#[test]
fn a_changed_voice_rekeys_only_that_speakers_line() {
    let rig = Rig::new();
    setup(&rig);
    let chapter = rig.chapter("https://e.com/1", "One", "One. Two. Three.");
    let script = Script {
        chapter,
        lines: vec![
            line(
                chapter,
                1,
                Speaker::Entity { id: EntityId(1) },
                "One.",
                &[],
                Vec::new(),
            ),
            line(
                chapter,
                2,
                Speaker::Entity { id: EntityId(2) },
                "Two.",
                &[],
                Vec::new(),
            ),
            line(chapter, 3, Speaker::Narrator, "Three.", &[], Vec::new()),
        ],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    seed_script(&rig, chapter, &script);
    let cast = base_cast(
        vec![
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
        vec![Slot {
            profile: "Narrator".to_owned(),
            n: 1,
            voice: "narrator".to_owned(),
        }],
    );
    seed_cast(&rig, &cast);

    let units: Vec<Unit> = vec![
        take_unit(TakeId::Title { chapter }),
        take_unit(TakeId::Line {
            chapter,
            line: LineId { chapter, n: 1 },
        }),
        take_unit(TakeId::Line {
            chapter,
            line: LineId { chapter, n: 2 },
        }),
        take_unit(TakeId::Line {
            chapter,
            line: LineId { chapter, n: 3 },
        }),
    ];
    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderLines, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    let before: Vec<_> = units
        .iter()
        .map(|unit| {
            let (_, record) = spec_of(&ws, unit);
            (record.key, record.hash)
        })
        .collect();
    drop(ws);

    let mut updated = cast;
    updated.version += 1;
    updated.entries[0].voice = "young-b".to_owned();
    seed_cast(&rig, &updated);

    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderLines, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    let after: Vec<_> = units
        .iter()
        .map(|unit| {
            let (_, record) = spec_of(&ws, unit);
            (record.key, record.hash)
        })
        .collect();
    assert_ne!(after[1].0, before[1].0);
    assert_eq!(spec_of(&ws, &units[1]).0.voice, "young-b");
    for at in [0, 2, 3] {
        assert_eq!(after[at].0, before[at].0, "unit {}", units[at]);
        assert_eq!(after[at].1, before[at].1, "unit {}", units[at]);
    }
}

#[test]
fn render_lines_marks_cues_inside_each_line_sorted_by_offset() {
    let rig = Rig::new();
    setup(&rig);
    let chapter = rig.chapter("https://e.com/1", "One", "Hello world. Second line.");
    let l1 = LineId { chapter, n: 1 };
    let l2 = LineId { chapter, n: 2 };
    let cue = |kind: CueKind, anchor: Anchor| Cue {
        anchor,
        kind,
        tags: vec!["x".to_owned()],
        negative_tags: Vec::new(),
        hold: None,
        level: None,
    };
    let script = Script {
        chapter,
        lines: vec![
            line(chapter, 1, Speaker::Narrator, "Hello world.", &[], Vec::new()),
            line(chapter, 2, Speaker::Narrator, "Second line.", &[], Vec::new()),
        ],
        cues: vec![
            cue(
                CueKind::Bed,
                Anchor::Line {
                    line: l1,
                    pos: LinePos::Offset(5),
                },
            ),
            cue(
                CueKind::Hit,
                Anchor::Line {
                    line: l1,
                    pos: LinePos::Offset(2),
                },
            ),
            cue(
                CueKind::Bed,
                Anchor::Line {
                    line: l1,
                    pos: LinePos::Edge(Edge::End),
                },
            ),
            cue(
                CueKind::Hit,
                Anchor::Line {
                    line: l2,
                    pos: LinePos::Offset(3),
                },
            ),
            cue(
                CueKind::Bed,
                Anchor::Line {
                    line: l1,
                    pos: LinePos::Offset(0),
                },
            ),
            cue(
                CueKind::Bed,
                Anchor::Line {
                    line: l1,
                    pos: LinePos::Offset(12),
                },
            ),
        ],
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    seed_script(&rig, chapter, &script);
    seed_cast(
        &rig,
        &base_cast(
            Vec::new(),
            vec![Slot {
                profile: "Narrator".to_owned(),
                n: 1,
                voice: "narrator".to_owned(),
            }],
        ),
    );
    let (mut ws, pool) = rig.open();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderLines, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    let (title, _) = spec_of(&ws, &take_unit(TakeId::Title { chapter }));
    assert!(title.marks.is_empty());
    let (spec1, _) = spec_of(
        &ws,
        &take_unit(TakeId::Line {
            chapter,
            line: l1,
        }),
    );
    assert_eq!(
        spec1.marks,
        [
            TakeMark { cue: 2, offset: 2 },
            TakeMark { cue: 1, offset: 5 },
        ]
    );
    let (spec2, _) = spec_of(
        &ws,
        &take_unit(TakeId::Line {
            chapter,
            line: l2,
        }),
    );
    assert_eq!(spec2.marks, [TakeMark { cue: 4, offset: 3 }]);
}
