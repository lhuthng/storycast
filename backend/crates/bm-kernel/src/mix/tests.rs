use super::*;

use serde_json::{json, Value};

use crate::book::{Book, Node, NodeId, NodeKind};
use crate::contracts::{Anchor, Cue, CueKind, Line, Script, SoundTake, Take};
use crate::ids::{ChapterId, EventId, Speaker, TakeId, Unit};
use crate::keys::sha256;
use crate::mix::graph::{cue_slice_graph, loop_copies, mix_graph, music_expr, music_gain_filter};
use crate::mix::path::output_path;
use crate::mix::settings::{Before, Duck, Fades, Pauses};
use crate::mix::timeline::cue_sheet;
use crate::settings::Settings;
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
    }
}

fn sound_take(chapter: ChapterId, cue: u32, duration: f64) -> SoundTake {
    SoundTake {
        take: Take {
            id: TakeId::Sound { chapter, cue },
            audio: audio(),
            format: "wav".to_owned(),
            duration,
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

#[test]
fn mix_settings_fill_every_missing_or_bad_key_from_the_defaults() {
    let default = MixSettings::default();
    assert_eq!(MixSettings::from_json(&json!({})), default);
    assert_eq!(
        MixSettings::from_settings(&Settings::defaults()).to_json(),
        default.to_json(),
        "the defaults carry the agreed block"
    );
    assert_eq!(MixSettings::from_json(&default.to_json()), default);

    let given = json!({
        "levels": { "speech": "loud", "bed": -1.0, "hit": null, "music": 0.2 },
        "pauses": {
            "line_gap_s": -0.5,
            "before": { "bed": -3.0, "hit": 0.4 },
            "max_beats_per_chapter": 2
        },
        "speed": 0,
        "loudness": -100,
        "peak_db": 5,
        "fades": { "voice_s": -2, "bed_in_s": "x", "music_xfade_s": 1.5 },
        "duck": { "threshold": 5, "ratio": 0.5, "attack_ms": 7.9, "release_ms": -1, "head_key": -1 },
        "music": { "pause_gain": "x", "ramp_s": 0.2 },
        "tail_gain": -0.5
    });
    let mix = MixSettings::from_json(&given);
    assert_eq!(mix.levels.speech, 1.0);
    assert_eq!(mix.levels.bed, 0.0);
    assert_eq!(mix.levels.hit, 1.0);
    assert_eq!(mix.levels.music, 0.2);
    assert_eq!(mix.pauses.line_gap_s, 0.0);
    assert_eq!(mix.pauses.before.bed, 0.0);
    assert_eq!(mix.pauses.before.hit, 0.4);
    assert_eq!(mix.pauses.before.music, 0.0);
    assert_eq!(mix.pauses.max_beats_per_chapter, 2);
    assert_eq!(mix.speed, 1.25);
    assert_eq!(mix.loudness, -100.0);
    assert_eq!(mix.peak_db, 5.0);
    assert_eq!(mix.fades.voice_s, 0.0);
    assert_eq!(mix.fades.bed_in_s, 0.3);
    assert_eq!(mix.fades.music_xfade_s, 1.5);
    assert_eq!(mix.fades.bed_end_s, 3.0);
    assert_eq!(mix.duck.threshold, 5.0);
    assert_eq!(mix.duck.ratio, 0.5);
    assert_eq!(mix.duck.attack_ms, 20);
    assert_eq!(mix.duck.release_ms, 400);
    assert_eq!(mix.duck.head_key, 0.0);
    assert_eq!(mix.music.pause_gain, 1.42);
    assert_eq!(mix.music.ramp_s, 0.2);
    assert_eq!(mix.tail_gain, 0.0);

    // A negative speed also falls back; a zero beat cap is kept; a non-whole
    // beat cap is not a whole number and takes the default.
    let mix = MixSettings::from_json(&json!({
        "speed": -3,
        "pauses": { "max_beats_per_chapter": 0 }
    }));
    assert_eq!(mix.speed, 1.25);
    assert_eq!(mix.pauses.max_beats_per_chapter, 0);
    let mix = MixSettings::from_json(&json!({
        "pauses": { "max_beats_per_chapter": 2.5 }
    }));
    assert_eq!(mix.pauses.max_beats_per_chapter, 1);
    assert_eq!(MixSettings::from_json(&json!({ "speed": 0.5 })).speed, 0.5);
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
            cue(Anchor::Before { line: l2 }, CueKind::Bed, Some(0.2)),
            cue(Anchor::Before { line: l3 }, CueKind::Hit, Some(0.2)),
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
    let mix = MixSettings {
        speed: 2.0,
        pauses: Pauses {
            before: Before {
                bed: 1.5,
                hit: 2.0,
                ..Before::default()
            },
            ..Pauses::default()
        },
        ..MixSettings::default()
    };
    let plan = super::timeline::plan(&script, &takes, &sounds, &mix).unwrap();
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let expected = [(0.0, 0.5), (0.65, 1.65), (1.8, 3.3), (4.45, 6.45)];
    assert_eq!(plan.speech.len(), expected.len());
    for (item, (start, end)) in plan.speech.iter().zip(expected) {
        assert!(
            close(item.start, start) && close(item.end, end),
            "{}..{}",
            item.start,
            item.end
        );
    }
    assert!(close(plan.title_end.unwrap(), 0.5));
    assert!(close(plan.speech.last().unwrap().end, 6.45));
    // The bed's 1.5 s loses to the hit's 2.0 s: one beat, before line 3.
    assert_eq!(plan.beats.len(), 1);
    assert!(close(plan.beats[0].0, 3.3) && close(plan.beats[0].1, 4.45));
    assert!(close(plan.cues[0].at, 1.65));
    assert!(close(plan.cues[1].at, 3.3));
    assert!(close(plan.total, 6.45));

    // With no title the first line starts at 0. Equal pauses go to the
    // earlier line first (bed before line 1, bed before line 2).
    let chapter = ChapterId::from_url("https://e.com/2");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let script = make_script(
        chapter,
        2,
        vec![
            cue(Anchor::Before { line: l1 }, CueKind::Bed, Some(0.1)),
            cue(Anchor::Before { line: l2 }, CueKind::Bed, Some(0.1)),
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
    let mix = MixSettings {
        pauses: Pauses {
            before: Before {
                bed: 0.5,
                ..Before::default()
            },
            ..Pauses::default()
        },
        ..MixSettings::default()
    };
    let plan = super::timeline::plan(&script, &takes, &sounds, &mix).unwrap();
    assert_eq!(plan.title_end, None);
    assert_eq!(plan.speech[0].start, 0.0);
    // Title absent: line 1 has no speech before it, so only line 2 counts,
    // and its 0.5 s beat lands between them.
    let line2 = (2.0 + 0.3 + 0.5) / mix.speed;
    assert!((plan.speech[1].start - line2).abs() < 1e-9);
    assert_eq!(plan.beats.len(), 1);
    assert!((plan.beats[0].0 - 2.0 / mix.speed).abs() < 1e-9);
    assert!((plan.beats[0].1 - line2).abs() < 1e-9);

    // Two lines after a title: equal pauses pick the earlier line (line 1).
    let chapter = ChapterId::from_url("https://e.com/3");
    let l1 = EventId { chapter, n: 1 };
    let l2 = EventId { chapter, n: 2 };
    let script = make_script(
        chapter,
        2,
        vec![
            cue(Anchor::Before { line: l1 }, CueKind::Bed, Some(0.1)),
            cue(Anchor::Before { line: l2 }, CueKind::Bed, Some(0.1)),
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
    let mix = MixSettings {
        pauses: Pauses {
            before: Before {
                bed: 0.5,
                ..Before::default()
            },
            ..Pauses::default()
        },
        ..MixSettings::default()
    };
    let plan = super::timeline::plan(&script, &takes, &sounds, &mix).unwrap();
    let speed = mix.speed;
    // Title ends at 1/speed; line 1 takes gap + beat; line 2 takes the gap only.
    assert!((plan.speech[1].start - (1.0 + 0.8) / speed).abs() < 1e-9);
    assert!((plan.speech[2].start - (1.0 + 0.8 + 1.0 + 0.3) / speed).abs() < 1e-9);
    assert_eq!(plan.beats.len(), 1);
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
            cue(Anchor::Before { line: l2 }, CueKind::Hit, Some(0.2)),
            cue(Anchor::Start, CueKind::Music, None),
            cue(Anchor::Before { line: l1 }, CueKind::Music, None),
            cue(Anchor::Before { line: l2 }, CueKind::Music, None),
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
    let mix = MixSettings::default();
    let plan = super::timeline::plan(&script, &takes, &sounds, &mix).unwrap();
    let speed = mix.speed;
    let title_end = 0.4 / speed;
    let line1_end = (0.4 + 0.3 + 0.5) / speed;
    let speech_end = (0.4 + 0.3 + 0.5 + 0.3 + 0.6) / speed;
    assert!((plan.speech.last().unwrap().end - speech_end).abs() < 1e-9);

    let c = &plan.cues;
    assert_eq!(c[0].at, speech_end, "End hit");
    assert!((c[0].end - (speech_end + 0.8)).abs() < 1e-9);
    assert_eq!(c[0].fade_out, mix.fades.hit_tail_s);
    assert_eq!(c[0].tail_from, None);
    assert_eq!(c[1].at, 0.0, "Start bed");
    assert_eq!(c[1].end, speech_end, "runs to the next bed");
    assert_eq!(c[1].fade_in, mix.fades.bed_in_s);
    assert_eq!(c[1].fade_out, mix.fades.bed_out_s);
    assert!((c[2].end - (speech_end + 3.0)).abs() < 1e-9);
    assert_eq!(c[2].fade_out, mix.fades.bed_end_s);
    assert!((c[3].at - line1_end).abs() < 1e-9, "hit before line 2");
    assert!((c[3].end - (line1_end + 0.2)).abs() < 1e-9);
    assert_eq!(c[3].fade_out, mix.fades.hit_stop_s);
    // Music runs: Start, before line 1, before line 2 (all adjacent, so the
    // earlier run crosses past the next start), and End with a hold.
    assert_eq!(c[4].at, 0.0);
    assert!((c[4].end - title_end).abs() < 1e-9);
    assert_eq!(c[4].fade_in, mix.fades.music_in_s);
    assert_eq!(c[4].fade_out, mix.fades.music_xfade_s);
    assert!((c[4].play_end - (title_end + 2.0)).abs() < 1e-9);
    assert!((c[5].at - title_end).abs() < 1e-9);
    assert!((c[5].end - line1_end).abs() < 1e-9);
    assert_eq!(c[5].fade_in, mix.fades.music_xfade_s);
    assert_eq!(c[5].fade_out, mix.fades.music_xfade_s);
    assert!((c[5].play_end - (line1_end + 2.0)).abs() < 1e-9);
    assert!((c[6].at - line1_end).abs() < 1e-9);
    assert!((c[6].end - speech_end).abs() < 1e-9);
    assert_eq!(c[6].fade_in, mix.fades.music_xfade_s);
    assert_eq!(c[6].fade_out, mix.fades.music_xfade_s);
    assert!((c[6].play_end - (speech_end + 2.0)).abs() < 1e-9);
    assert!((c[7].at - speech_end).abs() < 1e-9);
    assert!((c[7].end - (speech_end + 0.5)).abs() < 1e-9);
    assert_eq!(c[7].fade_in, mix.fades.music_xfade_s);
    assert_eq!(c[7].fade_out, mix.fades.music_out_s);
    // The crossfade tail of the music runs is inside the total.
    let widest = c.iter().map(|cue| cue.play_end).fold(speech_end, f64::max);
    assert!((plan.total - widest.max(speech_end + 3.0)).abs() < 1e-9);
    let _ = l1;

    // The sheet is sorted by time and keeps each cue unchanged.
    let sheet = cue_sheet(&plan);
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
    let duck = Duck::default();
    let graph = mix_graph(Some(2.5), &duck, -16.0, -1.5);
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
    assert!(mix_graph(None, &duck, -16.0, -1.5).contains("[keyraw]anull[key]"));
    let open = Duck {
        head_key: 1.0,
        ..Duck::default()
    };
    assert!(mix_graph(Some(2.5), &open, -16.0, -1.5).contains("[keyraw]anull[key]"));

    // The music gain lifts inside a beat and returns to base.
    let filter = music_gain_filter(0.06, 1.42, 0.6, &[(1.0, 2.0)]);
    assert!(filter.starts_with("volume=volume='"), "{filter}");
    assert!(filter.ends_with("':eval=frame"), "{filter}");
    assert!(
        filter.contains(
            "0.060000 + 0.025200*clip((t-1.000)/0.600,0,1) - 0.025200*clip((t-2.000)/0.600,0,1)"
        ),
        "{filter}"
    );
    assert_eq!(music_gain_filter(0.06, 1.42, 0.6, &[]), "volume=0.060000");
    assert_eq!(
        music_gain_filter(0.06, 1.0, 0.6, &[(1.0, 2.0)]),
        "volume=0.060000"
    );
}

#[test]
fn music_gain_expression_lifts_in_a_beat_and_comes_back() {
    let expr = music_expr(0.06, 0.06 * 1.42, 0.6, &[(1.0, 2.0), (3.5, 4.25)]);
    assert_eq!(
        expr,
        "0.060000 + 0.025200*clip((t-1.000)/0.600,0,1) - 0.025200*clip((t-2.000)/0.600,0,1) + 0.025200*clip((t-3.500)/0.600,0,1) - 0.025200*clip((t-4.250)/0.600,0,1)"
    );
    assert_eq!(music_expr(0.06, 0.06, 0.6, &[(1.0, 2.0)]), "0.060000");
    assert_eq!(music_expr(0.06, 0.12, 0.0, &[(1.0, 2.0)]), "0.060000");
    assert_eq!(
        music_expr(0.5, 0.25, 0.1, &[(2.0, 3.0)]),
        "0.500000 + -0.250000*clip((t-2.000)/0.100,0,1) - -0.250000*clip((t-3.000)/0.100,0,1)"
    );
}

#[test]
fn a_looped_clip_repeats_with_crossfade_seams_and_a_one_shot_fades_its_end() {
    assert_eq!(loop_copies(10.0, 4.0, 0.25), Some(3));
    assert_eq!(loop_copies(4.0, 4.0, 0.25), None);
    assert_eq!(loop_copies(1.0, 4.0, 0.25), None);
    assert_eq!(loop_copies(2.0, 0.8, 0.25), Some(3));
    assert_eq!(loop_copies(10.0, 0.0, 0.25), None);

    let fades = Fades::default();
    let gain = "volume=0.500000";
    let looped = cue_slice_graph(CueKind::Bed, 10.0, 4.0, true, gain, &fades);
    assert!(looped.contains("[0:a]aresample=48000,aformat=sample_rates=48000:channel_layouts=mono,asplit=3[c0][c1][c2]"), "{looped}");
    assert!(
        looped.contains("[c0][c1]acrossfade=d=0.250:c1=tri:c2=tri[o1]"),
        "{looped}"
    );
    assert!(
        looped.contains("[o1][c2]acrossfade=d=0.250:c1=tri:c2=tri[o2]"),
        "{looped}"
    );
    assert!(
        looped.contains("[o2]volume=0.500000,atrim=end=10.000,apad=whole_dur=10.000"),
        "{looped}"
    );
    assert!(looped.ends_with("aformat=sample_rates=48000:channel_layouts=mono[out]"));

    // The seam crossfade is clamped to a quarter of the clip.
    let short = cue_slice_graph(CueKind::Music, 2.0, 0.8, true, gain, &fades);
    assert!(short.contains("acrossfade=d=0.200"), "{short}");

    // A one-shot bed or music clip shorter than its window fades its own end.
    let once = cue_slice_graph(CueKind::Bed, 5.0, 1.5, false, gain, &fades);
    assert!(!once.contains("asplit"), "{once}");
    assert!(
        once.contains("volume=0.500000,areverse,afade=t=in:st=0:d=0.400,areverse"),
        "{once}"
    );
    assert!(
        once.contains("apad=whole_dur=5.000,atrim=end=5.000"),
        "{once}"
    );
    // A clip that already covers the window passes through untouched.
    let whole = cue_slice_graph(CueKind::Music, 3.0, 6.0, false, gain, &fades);
    assert!(!whole.contains("areverse"), "{whole}");
    assert!(whole.contains("volume=0.500000,atrim=end=3.000"), "{whole}");
    // Hits never loop, even when the take says looped.
    let hit = cue_slice_graph(CueKind::Hit, 2.0, 0.5, true, gain, &fades);
    assert!(!hit.contains("asplit"), "{hit}");
    assert!(!hit.contains("areverse"), "{hit}");
    assert!(hit.contains("volume=0.500000,atrim=end=2.000"), "{hit}");
}
