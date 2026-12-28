use super::*;

mod anchors;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::book::{Book, Node, NodeId, NodeKind};
use crate::contracts::{Anchor, Cue, CueKind, CueSheet, Edge, Line, LinePos, Script, SoundTake, Take};
use crate::ids::{ChapterId, EventId, Speaker, TakeId, Unit};
use crate::keys::sha256;
use crate::store::{BlobKind, BlobRef};
use crate::testkit::Rig;
use crate::workspace::Workspace;

fn audio() -> BlobRef {
    BlobRef {
        kind: BlobKind::Audio,
        hash: sha256(b"clip"),
        size: 4,
    }
}

fn speech_take(id: TakeId, duration: f64) -> Take {
    Take {
        id,
        audio: audio(),
        format: "wav".to_owned(),
        duration,
        marks: Default::default(),
    }
}

fn sound_take(chapter: ChapterId, cue: u32, duration: f64) -> SoundTake {
    SoundTake {
        take: Take {
            id: TakeId::Sound { chapter, cue },
            audio: audio(),
            format: "wav".to_owned(),
            duration,
            marks: Default::default(),
        },
        asset: sha256(b"clip"),
        level: 1.0,
        hold: None,
        looped: true,
    }
}

fn cue(anchor: Anchor, kind: CueKind, hold: Option<f64>) -> Cue {
    Cue {
        anchor,
        kind,
        tags: vec!["x".to_owned()],
        negative_tags: Vec::new(),
        hold,
        level: None,
    }
}

fn after(line: EventId) -> Anchor {
    Anchor::Line {
        line,
        pos: LinePos::Edge(Edge::End),
    }
}

fn make_script(chapter: ChapterId, lines: u32, cues: Vec<Cue>) -> Script {
    let lines = (1..=lines)
        .map(|n| {
            let id = EventId { chapter, n };
            Line {
                id,
                sources: vec![id],
                speaker: Speaker::Narrator,
                text: format!("Line {n}."),
                mood: Vec::new(),
                tokens: Vec::new(),
            }
        })
        .collect();
    Script {
        chapter,
        lines,
        cues,
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    }
}

#[derive(Deserialize)]
struct TestPlan {
    total: f64,
    sheet: CueSheet,
    speech: Vec<TestSpeech>,
    cues: Vec<TestCue>,
    graph: String,
}

#[derive(Deserialize)]
struct TestSpeech {
    start: f64,
    dur: f64,
    chain: String,
}

#[derive(Deserialize)]
struct TestCue {
    track: CueKind,
    start: f64,
    dur: f64,
    fade_in: f64,
    fade_out: f64,
    graph: String,
}

fn plan_with(
    mix: Option<Value>,
    script: &Script,
    takes: &[Take],
    sounds: &[SoundTake],
) -> TestPlan {
    let rig = Rig::new();
    if let Some(mix) = mix {
        rig.setting("mix", mix);
    }
    let (ws, chain) = rig.open();
    let input = json!({
        "Script": script,
        "Takes": takes,
        "SoundTakes": sounds,
        "output": "mybook/1 - One.mp3",
    });
    let raw = super::plan::raw_plan(&ws, &chain, &input).unwrap();
    serde_json::from_value(raw).unwrap()
}

fn end_of(slice: &TestSpeech) -> f64 {
    slice.start + slice.dur
}

#[test]
fn mix_settings_fill_every_missing_or_bad_key_from_the_defaults() {
    let chapter = ChapterId::from_url("https://e.com/1");
    let l1 = EventId { chapter, n: 1 };
    let script = make_script(chapter, 1, Vec::new());
    let takes = vec![speech_take(TakeId::Line { chapter, line: l1 }, 1.25)];

    let default = plan_with(None, &script, &takes, &[]);
    assert!(!default.speech[0].chain.contains("atempo"));
    assert!((default.total - 1.25).abs() < 1e-9);

    let empty = plan_with(Some(json!({})), &script, &takes, &[]);
    assert_eq!(empty.total, default.total);
    assert_eq!(empty.speech[0].chain, default.speech[0].chain);

    // A bad speed falls back to 1.0; a good one is kept.
    let bad = plan_with(
        Some(json!({
            "speed": -3,
            "pauses": { "max_beats_per_chapter": 0 }
        })),
        &script,
        &takes,
        &[],
    );
    assert!(!bad.speech[0].chain.contains("atempo"));
    assert!((bad.total - 1.25).abs() < 1e-9);
    let slow = plan_with(Some(json!({ "speed": 0.5 })), &script, &takes, &[]);
    assert!(slow.speech[0].chain.contains("atempo=0.500000"));
    assert!((slow.total - 2.5).abs() < 1e-9);

    // Negative levels clamp to zero.
    let script = make_script(chapter, 1, vec![cue(Anchor::Start, CueKind::Bed, None)]);
    let sounds = vec![sound_take(chapter, 1, 1.0)];
    let plan = plan_with(
        Some(json!({ "levels": { "bed": -1.0 }, "speed": 1.0 })),
        &script,
        &takes,
        &sounds,
    );
    assert!(plan.cues[0].graph.contains("volume=0.000000"));
}

#[test]
fn the_timeline_places_title_lines_gaps_and_one_beat_on_the_delivered_clock() {
    let chapter = ChapterId::from_url("https://e.com/1");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let l3 = EventId { chapter, n: 3 };
    let script = make_script(
        chapter,
        3,
        vec![
            cue(after(l2), CueKind::Bed, Some(0.2)),
            cue(after(l3), CueKind::Hit, Some(0.2)),
        ],
    );
    let takes = vec![
        speech_take(TakeId::Title { chapter }, 1.0),
        speech_take(TakeId::Line { chapter, line: l1 }, 2.0),
        speech_take(TakeId::Line { chapter, line: l2 }, 3.0),
        speech_take(TakeId::Line { chapter, line: l3 }, 4.0),
    ];
    let mut sounds: Vec<SoundTake> = (1..=2).map(|n| sound_take(chapter, n, 1.0)).collect();
    // The holds render.sound resolves from the cues onto the takes.
    sounds[0].hold = Some(0.2);
    sounds[1].hold = Some(0.2);
    let plan = plan_with(
        Some(json!({
            "speed": 2.0,
            "pauses": { "before": { "bed": 1.5, "hit": 2.0 } }
        })),
        &script,
        &takes,
        &sounds,
    );
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let expected = [(0.0, 0.5), (0.65, 1.65), (1.8, 3.3), (4.2, 6.2)];
    assert_eq!(plan.speech.len(), expected.len());
    for (item, (start, end)) in plan.speech.iter().zip(expected) {
        assert!(
            close(item.start, start) && close(end_of(item), end),
            "{}..{}",
            item.start,
            end_of(item)
        );
    }
    // The bed lands after line 2 (1.5 s beat before line 3); the hit lands after line 3.
    assert!(close(plan.sheet.cues[0].at, 3.3));
    assert!(close(plan.sheet.cues[1].at, 6.2));
    assert!(close(plan.total, 6.4));

    // With no title the first line starts at 0. Equal pauses go to the
    // earlier line first (bed before line 1, bed before line 2).
    let chapter = ChapterId::from_url("https://e.com/2");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let script = make_script(
        chapter,
        2,
        vec![
            cue(after(l1), CueKind::Bed, Some(0.1)),
            cue(after(l2), CueKind::Bed, Some(0.1)),
        ],
    );
    let takes = vec![
        speech_take(TakeId::Line { chapter, line: l1 }, 2.0),
        speech_take(TakeId::Line { chapter, line: l2 }, 2.0),
    ];
    let mut sounds: Vec<SoundTake> = (1..=2).map(|n| sound_take(chapter, n, 1.0)).collect();
    for take in &mut sounds {
        take.hold = Some(0.1);
    }
    let plan = plan_with(
        Some(json!({ "pauses": { "before": { "bed": 0.5 } } })),
        &script,
        &takes,
        &sounds,
    );
    assert_eq!(plan.speech[0].start, 0.0);
    // Title absent: line 1 ends at 2.0, its 0.5 s beat lands before line 2.
    let line2 = 2.0 + 0.3 + 0.5;
    assert!((plan.speech[1].start - line2).abs() < 1e-9);
    assert!((plan.sheet.cues[0].at - 2.0).abs() < 1e-9);
    assert!((plan.sheet.cues[1].at - (line2 + 2.0)).abs() < 1e-9);

    // Two lines after a title: equal pauses pick the earlier line (line 1).
    let chapter = ChapterId::from_url("https://e.com/3");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let script = make_script(
        chapter,
        2,
        vec![
            cue(after(l1), CueKind::Bed, Some(0.1)),
            cue(after(l2), CueKind::Bed, Some(0.1)),
        ],
    );
    let takes = vec![
        speech_take(TakeId::Title { chapter }, 1.0),
        speech_take(TakeId::Line { chapter, line: l1 }, 1.0),
        speech_take(TakeId::Line { chapter, line: l2 }, 1.0),
    ];
    let mut sounds: Vec<SoundTake> = (1..=2).map(|n| sound_take(chapter, n, 1.0)).collect();
    for take in &mut sounds {
        take.hold = Some(0.1);
    }
    let plan = plan_with(
        Some(json!({ "pauses": { "before": { "bed": 0.5 } } })),
        &script,
        &takes,
        &sounds,
    );
    let speed = 1.0;
    // Title ends at 1/speed; line 1 takes gap only; line 2 takes gap + beat (after line 1).
    assert!((plan.speech[1].start - (1.0 + 0.3) / speed).abs() < 1e-9);
    assert!((plan.speech[2].start - (1.0 + 0.3 + 1.0 + 0.8) / speed).abs() < 1e-9);
    // max_beats_per_chapter = 0 turns the beat off.
    let no_beats = plan_with(
        Some(json!({
            "pauses": {
                "before": { "bed": 0.5 },
                "max_beats_per_chapter": 0
            }
        })),
        &script,
        &takes,
        &sounds,
    );
    assert!((no_beats.speech[2].start - (1.0 + 0.3 + 1.0 + 0.3) / speed).abs() < 1e-9);
    // A non-whole cap falls back to 1.
    let bad_cap = plan_with(
        Some(json!({
            "pauses": {
                "before": { "bed": 0.5 },
                "max_beats_per_chapter": 2.5
            }
        })),
        &script,
        &takes,
        &sounds,
    );
    assert!((bad_cap.speech[2].start - plan.speech[2].start).abs() < 1e-9);
}

#[test]
fn line_end_cues_pause_for_their_playable_length_up_to_the_cap_and_allow_many_beats() {
    let chapter = ChapterId::from_url("https://e.com/4");
    let lines: Vec<u32> = (1..=4).collect();
    let ids: Vec<EventId> = lines
        .iter()
        .map(|n| EventId { chapter, n: *n })
        .collect();
    let script = make_script(
        chapter,
        4,
        vec![
            cue(after(ids[0]), CueKind::Hit, None),
            cue(after(ids[1]), CueKind::Hit, None),
            cue(after(ids[2]), CueKind::Hit, None),
        ],
    );
    let takes: Vec<Take> = ids
        .iter()
        .map(|id| speech_take(TakeId::Line { chapter, line: *id }, 1.0))
        .collect();
    let mut sounds: Vec<SoundTake> = vec![
        sound_take(chapter, 1, 5.0),
        sound_take(chapter, 2, 1.2),
        sound_take(chapter, 3, 0.4),
    ];
    sounds[2].hold = Some(0.2);
    let mix = json!({
        "pauses": {
            "before": { "hit": 0.1 },
            "max_before_s": { "hit": 3.0 },
            "max_beats_per_chapter": 8
        }
    });
    let plan = plan_with(Some(mix), &script, &takes, &sounds);
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    // Line 1 ends at 1.0; pauses are capped (3.0), full length (1.2), and held (0.2).
    let l2 = 1.0 + 0.3 + 3.0;
    let l3 = l2 + 1.0 + 0.3 + 1.2;
    let l4 = l3 + 1.0 + 0.3 + 0.2;
    assert!(close(plan.speech[1].start, l2), "{} != {l2}", plan.speech[1].start);
    assert!(close(plan.speech[2].start, l3), "{} != {l3}", plan.speech[2].start);
    assert!(close(plan.speech[3].start, l4), "{} != {l4}", plan.speech[3].start);

    // With one beat allowed, only the longest pause (before line 2) remains.
    let one = plan_with(
        Some(json!({
            "pauses": {
                "before": { "hit": 0.1 },
                "max_before_s": { "hit": 3.0 },
                "max_beats_per_chapter": 1
            }
        })),
        &script,
        &takes,
        &sounds,
    );
    assert!(close(one.speech[1].start, 4.3));
    assert!(close(one.speech[2].start, 4.3 + 1.0 + 0.3));
    assert!(close(one.speech[3].start, 4.3 + 1.0 + 0.3 + 1.0 + 0.3));
}

#[test]
fn cue_times_follow_their_anchors_and_kinds_and_the_cue_sheet_is_fresh() {
    let chapter = ChapterId::from_url("https://e.com/1");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let script = make_script(
        chapter,
        2,
        vec![
            // Out of time order on purpose: the sheet sorts them.
            cue(Anchor::End, CueKind::Hit, None),
            cue(Anchor::Start, CueKind::Bed, None),
            cue(Anchor::End, CueKind::Bed, None),
            cue(after(l2), CueKind::Hit, Some(0.2)),
            cue(Anchor::Start, CueKind::Music, None),
            cue(after(l1), CueKind::Music, None),
            cue(after(l2), CueKind::Music, None),
            cue(Anchor::End, CueKind::Music, Some(0.5)),
        ],
    );
    let takes = vec![
        speech_take(TakeId::Title { chapter }, 0.4),
        speech_take(TakeId::Line { chapter, line: l1 }, 0.5),
        speech_take(TakeId::Line { chapter, line: l2 }, 0.6),
    ];
    let mut sounds: Vec<SoundTake> = (1..=8).map(|n| sound_take(chapter, n, 1.0)).collect();
    // Cue 1 (End hit) has no hold and a 0.8 s clip; the held hit and
    // music take their cues' holds as render.sound resolves them.
    sounds[0].take.duration = 0.8;
    sounds[3].hold = Some(0.2);
    sounds[7].hold = Some(0.5);
    let plan = plan_with(None, &script, &takes, &sounds);
    let speed = 1.0;
    let title_end = 0.4 / speed;
    let line1_end = (0.4 + 0.3 + 0.5) / speed;
    let speech_end = (0.4 + 0.3 + 0.5 + 0.3 + 0.6) / speed;
    assert!((end_of(&plan.speech[2]) - speech_end).abs() < 1e-9);

    let c = &plan.cues;
    assert_eq!(c.len(), 8);
    assert_eq!(c[0].track, CueKind::Hit);
    assert!((c[0].start - speech_end).abs() < 1e-9);
    assert!((c[0].dur - 0.8).abs() < 1e-9);
    assert_eq!(c[0].fade_in, 0.015);
    assert_eq!(c[0].fade_out, 0.25);
    assert_eq!(c[1].track, CueKind::Bed);
    assert_eq!(c[1].start, 0.0);
    assert!((c[1].dur - speech_end).abs() < 1e-9);
    assert_eq!(c[1].fade_in, 0.3);
    assert_eq!(c[1].fade_out, 0.3);
    assert!((c[2].start - speech_end).abs() < 1e-9);
    assert!((c[2].dur - 3.0).abs() < 1e-9);
    assert_eq!(c[2].fade_out, 3.0);
    let _ = title_end;
    assert!((c[3].start - speech_end).abs() < 1e-9);
    assert!((c[3].dur - 0.2).abs() < 1e-9);
    assert_eq!(c[3].fade_out, 3.0);
    // Music runs: Start, after line 1, after line 2 (adjacent runs crossfade),
    // and End with a hold.
    assert_eq!(c[4].track, CueKind::Music);
    assert_eq!(c[4].start, 0.0);
    assert!((c[4].dur - (line1_end + 2.0)).abs() < 1e-9);
    assert_eq!(c[4].fade_in, 3.0);
    assert_eq!(c[4].fade_out, 2.0);
    assert!((c[5].start - line1_end).abs() < 1e-9);
    assert!((c[5].dur - (speech_end + 2.0 - line1_end)).abs() < 1e-9);
    assert_eq!(c[5].fade_in, 2.0);
    assert_eq!(c[5].fade_out, 2.0);
    assert!((c[6].start - speech_end).abs() < 1e-9);
    assert!((c[6].dur - 3.0).abs() < 1e-9);
    assert_eq!(c[6].fade_in, 2.0);
    assert_eq!(c[6].fade_out, 3.0);
    assert!((c[7].start - speech_end).abs() < 1e-9);
    assert!((c[7].dur - 0.5).abs() < 1e-9);
    assert_eq!(c[7].fade_in, 3.0);
    assert_eq!(c[7].fade_out, 3.0);
    // The crossfade tail of the music runs is inside the total.
    assert!((plan.total - (speech_end + 3.0)).abs() < 1e-9);
    let _ = l1;

    // The sheet is sorted by time and keeps each cue unchanged.
    let sheet = plan.sheet;
    assert_eq!(sheet.chapter, chapter);
    assert_eq!(sheet.cues.len(), script.cues.len());
    let times: Vec<f64> = sheet.cues.iter().map(|timed| timed.at).collect();
    let mut sorted = times.clone();
    sorted.sort_by(f64::total_cmp);
    assert_eq!(times, sorted);
    assert!(times.windows(2).all(|pair| pair[0] <= pair[1]));
    assert_eq!(sheet.cues[0].at, 0.0);
    assert_eq!(sheet.cues[0].cue.kind, CueKind::Bed);
    assert_eq!(sheet.cues[1].at, 0.0);
    assert_eq!(sheet.cues[1].cue.kind, CueKind::Music);
    for cue in &script.cues {
        assert!(sheet.cues.iter().any(|timed| timed.cue == *cue));
    }

    let input = json!({ "Script": script });
    let value = serde_json::to_value(&sheet).unwrap();
    assert!(check_cue_sheet(&Unit::Chapter { id: chapter }, &value, &input).is_ok());
    let mut bad = sheet.clone();
    bad.chapter = ChapterId::from_url("https://e.com/9");
    assert!(check_cue_sheet(
        &Unit::Chapter { id: chapter },
        &serde_json::to_value(&bad).unwrap(),
        &input
    )
    .is_err());
    let mut bad = sheet.clone();
    let last = bad.cues.len() - 1;
    bad.cues.swap(0, last);
    let why = check_cue_sheet(
        &Unit::Chapter { id: chapter },
        &serde_json::to_value(&bad).unwrap(),
        &input,
    )
    .unwrap_err();
    assert!(why.contains("time order"), "{why}");
    let mut bad = sheet.clone();
    bad.cues[0].at = -1.0;
    assert!(check_cue_sheet(
        &Unit::Chapter { id: chapter },
        &serde_json::to_value(&bad).unwrap(),
        &input
    )
    .is_err());
    let mut bad = sheet.clone();
    bad.cues[0].cue.level = Some(0.5);
    assert!(check_cue_sheet(
        &Unit::Chapter { id: chapter },
        &serde_json::to_value(&bad).unwrap(),
        &input
    )
    .is_err());
    let mut bad = sheet.clone();
    bad.cues.pop();
    assert!(check_cue_sheet(
        &Unit::Chapter { id: chapter },
        &serde_json::to_value(&bad).unwrap(),
        &input
    )
    .is_err());
}

#[test]
fn a_chapter_output_path_follows_the_template_and_stays_inside_output() {
    let rig = Rig::new();
    let id = ChapterId::from_url("https://e.com/1");
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let mut book = Book::empty("My Book: <1>?");
    book.tree = vec![Node {
        id: NodeId::Volume { n: 1 },
        kind: NodeKind::Volume,
        ordinal: 0,
        title: "Act / One:  ?".to_owned(),
        url: None,
        chapter: None,
        children: vec![Node {
            id: NodeId::Section { n: 1 },
            kind: NodeKind::Section,
            ordinal: 0,
            title: "Part  Two.".to_owned(),
            url: None,
            chapter: None,
            children: vec![Node {
                id: NodeId::Chapter { id },
                kind: NodeKind::Chapter,
                ordinal: 7,
                title: "A/B: C?  ..".to_owned(),
                url: None,
                chapter: None,
                children: Vec::new(),
            }],
        }],
    }];
    ws.put::<Book>(&Unit::Book, &book).unwrap();
    let rel = output_rel_path(&ws, id).unwrap();
    assert_eq!(rel, "My Book 1/Act - One - Part Two/7 - A-B C.mp3");
    assert_eq!(
        output_path(&ws, id).unwrap(),
        ws.dir().join("output").join(&rel)
    );

    let set = |ws: &mut Workspace, path: &str, value: Value| {
        let mut settings = ws.settings().clone();
        settings.set(path, value).unwrap();
        ws.set_settings(settings).unwrap();
    };

    // Empty book title falls back to the workspace name; ordinal 0 falls
    // back to the reading place; an empty title becomes `Chapter N`.
    book.title = String::new();
    book.tree[0].children[0].children[0].ordinal = 0;
    book.tree[0].children[0].children[0].title = " .. ".to_owned();
    ws.put::<Book>(&Unit::Book, &book).unwrap();
    assert_eq!(
        output_rel_path(&ws, id).unwrap(),
        "mybook/Act - One - Part Two/1 - Chapter 1.mp3"
    );

    // A flat book's empty volume leaves no empty segment.
    book.tree = vec![Node {
        id: NodeId::Chapter { id },
        kind: NodeKind::Chapter,
        ordinal: 1,
        title: "One".to_owned(),
        url: None,
        chapter: None,
        children: Vec::new(),
    }];
    ws.put::<Book>(&Unit::Book, &book).unwrap();
    assert_eq!(output_rel_path(&ws, id).unwrap(), "mybook/1 - One.mp3");

    // Other templates: nested folders, leading slash trimmed, .mp3 once.
    set(&mut ws, "book.output_template", json!("/{book}/{title}"));
    assert_eq!(output_rel_path(&ws, id).unwrap(), "mybook/One.mp3");
    set(&mut ws, "book.output_template", json!("fixed/{title}.mp3"));
    let rel = output_rel_path(&ws, id).unwrap();
    assert!(!rel.ends_with(".mp3.mp3"), "{rel}");
    assert!(rel.ends_with(".mp3"), "{rel}");
    set(&mut ws, "book.output_template", json!("../{title}"));
    assert!(output_rel_path(&ws, id).unwrap_err().contains("climbs"));
    set(&mut ws, "book.output_template", json!("{volume}/{title}"));
    assert_eq!(output_rel_path(&ws, id).unwrap(), "One.mp3");
    set(&mut ws, "book.output_template", json!("   "));
    assert_eq!(output_rel_path(&ws, id).unwrap(), "mybook/1 - One.mp3");

    // A chapter that is not in the book has no output path.
    let missing = ChapterId::from_url("https://e.com/404");
    assert!(output_rel_path(&ws, missing).is_err());
}

#[test]
fn the_mix_graph_ducks_under_the_voice_lifts_music_and_limits_the_peak() {
    let chapter = ChapterId::from_url("https://e.com/1");
    let l1 = EventId { chapter, n: 1 };
    let script = make_script(chapter, 1, Vec::new());
    let takes = vec![
        speech_take(TakeId::Title { chapter }, 2.5),
        speech_take(TakeId::Line { chapter, line: l1 }, 1.0),
    ];
    let plan = plan_with(Some(json!({ "speed": 1.0 })), &script, &takes, &[]);
    let graph = &plan.graph;
    assert!(graph.contains("[0:a]asplit=2[vox][keyraw]"), "{graph}");
    assert!(
        graph.contains("[keyraw]volume=volume='if(lt(t,2.500),0.0000,1)':eval=frame[key]"),
        "{graph}"
    );
    assert!(graph.contains("[1:a][2:a]amix=inputs=2:normalize=0[under]"));
    assert!(graph.contains(
        "[under][key]sidechaincompress=threshold=0.02:ratio=6:attack=20:release=400[duck]"
    ));
    assert!(graph.contains("[vox][duck][3:a]amix=inputs=3:normalize=0[mixed]"));
    assert!(graph.contains("loudnorm=I=-16:TP=-1.5:LRA=11"));
    assert!(graph.contains("alimiter=limit=0.841395:attack=5:release=100:level=0"));
    assert!(graph.ends_with("aformat=sample_rates=48000:channel_layouts=mono[out]"));

    // No title, or a headline at full key, keeps the key flat.
    let takes = vec![speech_take(TakeId::Line { chapter, line: l1 }, 1.0)];
    let no_title = plan_with(Some(json!({ "speed": 1.0 })), &script, &takes, &[]);
    assert!(no_title.graph.contains("[keyraw]anull[key]"));
    let takes = vec![
        speech_take(TakeId::Title { chapter }, 2.5),
        speech_take(TakeId::Line { chapter, line: l1 }, 1.0),
    ];
    let open = plan_with(
        Some(json!({ "speed": 1.0, "duck": { "head_key": 1.0 } })),
        &script,
        &takes,
        &[],
    );
    assert!(open.graph.contains("[keyraw]anull[key]"));

    // The music gain lifts inside a beat and returns to base.
    let l2 = EventId { chapter, n: 2 };
    let script = make_script(
        chapter,
        2,
        vec![
            cue(after(l1), CueKind::Bed, None),
            cue(Anchor::Start, CueKind::Music, None),
        ],
    );
    let takes = vec![
        speech_take(TakeId::Line { chapter, line: l1 }, 1.0),
        speech_take(TakeId::Line { chapter, line: l2 }, 1.0),
    ];
    let sounds: Vec<SoundTake> = (1..=2).map(|n| sound_take(chapter, n, 1.0)).collect();
    let plan = plan_with(None, &script, &takes, &sounds);
    let music = plan
        .cues
        .iter()
        .find(|cue| cue.track == CueKind::Music)
        .unwrap();
    assert!(music.graph.contains("volume=volume='"), "{}", music.graph);
    assert!(music.graph.contains("':eval=frame"), "{}", music.graph);
    assert!(
        music.graph.contains(
            "0.060000 + 0.009000*clip((t-1.000)/0.600,0,1) - 0.009000*clip((t-2.800)/0.600,0,1)"
        ),
        "{}",
        music.graph
    );
    let flat = plan_with(
        Some(json!({ "music": { "pause_gain": 1.0 } })),
        &script,
        &takes,
        &sounds,
    );
    let music = flat
        .cues
        .iter()
        .find(|cue| cue.track == CueKind::Music)
        .unwrap();
    assert!(
        music.graph.contains("volume=0.060000,atrim"),
        "{}",
        music.graph
    );
    assert!(!music.graph.contains("clip("), "{}", music.graph);
}

fn one_cue_plan(
    kind: CueKind,
    clip: f64,
    hold: Option<f64>,
    looped: bool,
    speech: f64,
) -> TestPlan {
    let chapter = ChapterId::from_url("https://e.com/1");
    let l1 = EventId { chapter, n: 1 };
    let script = make_script(chapter, 1, vec![cue(Anchor::Start, kind, hold)]);
    let takes = vec![speech_take(TakeId::Line { chapter, line: l1 }, speech)];
    let mut sound = sound_take(chapter, 1, clip);
    sound.hold = hold;
    sound.looped = looped;
    plan_with(Some(json!({ "speed": 1.0 })), &script, &takes, &[sound])
}

#[test]
fn a_looped_clip_repeats_with_crossfade_seams_and_a_one_shot_fades_its_end() {
    let looped = one_cue_plan(CueKind::Bed, 4.0, None, true, 6.0);
    let graph = &looped.cues[0].graph;
    assert!(
        graph.contains("[0:a]aresample=48000,aformat=sample_rates=48000:channel_layouts=mono,asplit=3[c0][c1][c2]"),
        "{graph}"
    );
    assert!(
        graph.contains("[c0][c1]acrossfade=d=0.250:c1=tri:c2=tri[o1]"),
        "{graph}"
    );
    assert!(
        graph.contains("[o1][c2]acrossfade=d=0.250:c1=tri:c2=tri[o2]"),
        "{graph}"
    );
    assert!(
        graph.contains("[o2]volume=0.500000,atrim=end=9.000,apad=whole_dur=9.000"),
        "{graph}"
    );
    assert!(graph.ends_with("aformat=sample_rates=48000:channel_layouts=mono[out]"));

    // The seam crossfade is clamped to a quarter of the clip.
    let short = one_cue_plan(CueKind::Music, 0.8, Some(2.0), true, 1.0);
    let graph = &short.cues[0].graph;
    assert!(graph.contains("acrossfade=d=0.200"), "{graph}");

    // A one-shot bed or music clip shorter than its window fades its own end.
    let once = one_cue_plan(CueKind::Bed, 1.5, Some(5.0), false, 1.0);
    let graph = &once.cues[0].graph;
    assert!(!graph.contains("asplit"), "{graph}");
    assert!(
        graph.contains("volume=0.500000,areverse,afade=t=in:st=0:d=0.400,areverse"),
        "{graph}"
    );
    assert!(
        graph.contains("apad=whole_dur=5.000,atrim=end=5.000"),
        "{graph}"
    );

    // A clip that already covers the window passes through untouched.
    let whole = one_cue_plan(CueKind::Music, 6.0, Some(3.0), false, 1.0);
    let graph = &whole.cues[0].graph;
    assert!(!graph.contains("areverse"), "{graph}");
    assert!(graph.contains("volume=0.060000,atrim=end=3.000"), "{graph}");

    // Hits never loop, even when the take says looped.
    let hit = one_cue_plan(CueKind::Hit, 2.0, None, true, 1.0);
    let graph = &hit.cues[0].graph;
    assert!(!graph.contains("asplit"), "{graph}");
    assert!(!graph.contains("areverse"), "{graph}");
    assert!(graph.contains("atrim=end=2.000"), "{graph}");
}

#[test]
fn line_effects_land_in_each_line_filter_chain_before_padding() {
    let chapter = ChapterId::from_url("https://e.com/1");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let script = make_script(chapter, 2, Vec::new());
    let takes = vec![
        speech_take(TakeId::Line { chapter, line: l1 }, 1.0),
        speech_take(TakeId::Line { chapter, line: l2 }, 1.0),
    ];
    let rig = Rig::new();
    let (ws, chain) = rig.open();
    let input = json!({
        "Script": script,
        "Takes": takes,
        "SoundTakes": [],
        "Effects": {
            l1.to_string(): "volume=0.8,highpass=f=80",
            l2.to_string(): "aecho=0.8:0.7:12:0.15",
        },
        "output": "mybook/1 - One.mp3",
    });
    let plan: TestPlan = serde_json::from_value(super::plan::raw_plan(&ws, &chain, &input).unwrap()).unwrap();
    assert!(plan.speech[0]
        .chain
        .contains("volume=0.8,highpass=f=80,apad=whole_dur=1.000000"));
    assert!(plan.speech[1]
        .chain
        .contains("aecho=0.8:0.7:12:0.15,apad=whole_dur=1.000000"));
    assert!(!plan.speech[0].chain.contains("aecho"));
}

#[test]
fn output_rel_path_honors_configured_mix_output_format() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "text");
    let (mut ws, _) = rig.open();
    let mut settings = ws.settings().clone();
    settings
        .set(
            "mix.output",
            json!({ "format": "m4a", "bitrate": "128k", "sample_rate": 44100, "channels": 2 }),
        )
        .unwrap();
    ws.set_settings(settings).unwrap();
    assert_eq!(output_rel_path(&ws, id).unwrap(), "mybook/1 - One.m4a");
}
