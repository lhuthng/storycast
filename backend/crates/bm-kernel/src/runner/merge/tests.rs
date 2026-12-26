#[allow(unused_imports)]
use super::*;

use std::process::Command;

use serde_json::json;

use crate::contracts::{
    Anchor, ChapterAudio, Cue, CueKind, Edge, Event, EventType, Line, LinePos, PreparedPart,
    Script, SoundCues, SoundTake, StagedPart, Take,
};
use crate::ids::{ChapterId, EventId, PartId, Speaker, TakeId, Unit};
use crate::job;
use crate::keys::sha256;
use crate::ledger::{LogKind, Status};
use crate::mix;
use crate::runner::schedule::{self, State};
use crate::runner::{lay, Laying, Outcome, Runner};
use crate::steps::StepId;
use crate::store::{BlobKind, BlobRef};
use crate::testkit::{unit, Rig};
use crate::workspace::Workspace;

fn ffmpeg_ready() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|bin| {
        Command::new(bin)
            .arg("-version")
            .output()
            .is_ok_and(|out| out.status.success())
    })
}

/// A real 48 kHz mono 16-bit PCM tone.
fn wave(duration: f64, freq: f64) -> Vec<u8> {
    let rate = 48000u32;
    let samples = (duration * rate as f64).round() as usize;
    let data_len = samples * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for n in 0..samples {
        let t = n as f64 / rate as f64;
        let sample = ((t * freq * std::f64::consts::TAU).sin() * 7000.0) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

fn cue(anchor: Anchor, kind: CueKind) -> Cue {
    Cue {
        anchor,
        kind,
        tags: vec!["x".to_owned()],
        negative_tags: Vec::new(),
        hold: None,
        level: None,
    }
}

fn line(chapter: ChapterId, n: u32, text: &str) -> Line {
    let id = EventId { chapter, n };
    Line {
        id,
        sources: vec![id],
        speaker: Speaker::Narrator,
        text: text.to_owned(),
        mood: Vec::new(),
        tokens: Vec::new(),
    }
}

fn seed_script(ws: &mut Workspace, chapter: ChapterId, lines: Vec<Line>, cues: Vec<Cue>) {
    let script = Script {
        chapter,
        lines,
        cues,
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    ws.seed(StepId::DigestAssemble, &unit(chapter), &script)
        .unwrap();
}

fn audio(ws: &mut Workspace, bytes: &[u8]) -> BlobRef {
    ws.store().put(BlobKind::Audio, bytes).unwrap();
    BlobRef {
        kind: BlobKind::Audio,
        hash: sha256(bytes),
        size: bytes.len() as u64,
    }
}

fn seed_take(ws: &mut Workspace, id: TakeId, bytes: &[u8], duration: f64) -> Take {
    let take = Take {
        id,
        audio: audio(ws, bytes),
        format: "wav".to_owned(),
        duration,
        marks: Default::default(),
    };
    ws.seed(StepId::RenderSpeak, &Unit::Take { id }, &take)
        .unwrap();
    take
}

fn seed_sound(
    ws: &mut Workspace,
    chapter: ChapterId,
    cue: u32,
    bytes: &[u8],
    duration: f64,
    looped: bool,
) -> SoundTake {
    let take = Take {
        id: TakeId::Sound { chapter, cue },
        audio: audio(ws, bytes),
        format: "wav".to_owned(),
        duration,
        marks: Default::default(),
    };
    let sound = SoundTake {
        take,
        asset: sha256(bytes),
        level: 1.0,
        hold: None,
        looped,
    };
    let at = crate::sounds::take_unit(chapter, cue);
    ws.seed(StepId::RenderSound, &at, &sound).unwrap();
    sound
}

/// One chapter with a title, two lines, a bed at the start, a hit at the
/// end, and real WAV takes on disk.
fn merge_rig() -> (Rig, ChapterId) {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "Hello there. Goodbye.");
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    seed_script(
        &mut ws,
        chapter,
        vec![
            line(chapter, 1, "Hello there."),
            line(chapter, 2, "Goodbye."),
        ],
        vec![
            cue(Anchor::Start, CueKind::Bed),
            cue(Anchor::End, CueKind::Hit),
        ],
    );
    seed_take(&mut ws, TakeId::Title { chapter }, &wave(0.4, 220.0), 0.4);
    seed_take(
        &mut ws,
        TakeId::Line {
            chapter,
            line: EventId { chapter, n: 1 },
        },
        &wave(0.5, 330.0),
        0.5,
    );
    seed_take(
        &mut ws,
        TakeId::Line {
            chapter,
            line: EventId { chapter, n: 2 },
        },
        &wave(0.6, 440.0),
        0.6,
    );
    seed_sound(&mut ws, chapter, 1, &wave(0.6, 110.0), 0.6, true);
    seed_sound(&mut ws, chapter, 2, &wave(0.3, 880.0), 0.3, true);
    (rig, chapter)
}

fn take_of(ws: &Workspace, contract: &str, unit: &crate::ids::Unit) -> Option<serde_json::Value> {
    let record = ws.ledger().latest(contract, unit, Some(StepId::MergeMix))?;
    ws.store().get_json(&record.hash).ok()
}

fn ffprobe_duration(path: &std::path::Path) -> f64 {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=nw=1:nk=1",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success(), "ffprobe failed: {:?}", out);
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[test]
fn merge_mix_writes_chapter_audio_and_cue_sheet_and_its_output_file() {
    if !ffmpeg_ready() {
        return;
    }
    let (rig, chapter) = merge_rig();
    let (mut ws, pool) = rig.open();
    let Laying::Ready(laid) = lay(&ws, &pool, &unit(chapter), StepId::MergeMix).unwrap() else {
        panic!("merge.mix is ready")
    };
    let (outcome, _, key) =
        schedule::run_here(&mut ws, &pool, &unit(chapter), StepId::MergeMix).unwrap();
    assert_eq!(outcome, Outcome::Next);
    assert_eq!(key, laid.key);

    let audio_record = ws
        .ledger()
        .latest("ChapterAudio", &unit(chapter), Some(StepId::MergeMix))
        .unwrap();
    let sheet_record = ws
        .ledger()
        .latest("CueSheet", &unit(chapter), Some(StepId::MergeMix))
        .unwrap();
    assert_eq!(audio_record.key, laid.key);
    assert_eq!(sheet_record.key, laid.key);
    assert_eq!(audio_record.status, Status::Accepted);
    assert_eq!(sheet_record.status, Status::Accepted);

    let audio_value = take_of(&ws, "ChapterAudio", &unit(chapter)).unwrap();
    let audio: ChapterAudio = serde_json::from_value(audio_value.clone()).unwrap();
    assert_eq!(audio.chapter, chapter);
    assert_eq!(audio.format, "mp3");
    let bytes = ws.store().get(BlobKind::Audio, &audio.audio.hash).unwrap();
    assert!(!bytes.is_empty());
    // The planned total: speech 2.1 s, then the bed's 3 s end fade; the hit
    // at the end fits inside it.
    let planned = 0.4 + 0.3 + 0.5 + 0.3 + 0.6 + 3.0;
    assert!(
        (audio.duration - planned).abs() <= 0.25 + 0.02 * planned,
        "{} vs {planned}",
        audio.duration
    );
    let path = mix::output_path(&ws, chapter).unwrap();
    assert!(
        path.ends_with("output/mybook/1 - One.mp3"),
        "{}",
        path.display()
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let probed = ffprobe_duration(&path);
    assert!(
        (probed - audio.duration).abs() < 0.05,
        "{probed} vs {}",
        audio.duration
    );
    assert!((probed - planned).abs() <= 0.25 + 0.02 * planned);
    let decoded = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&path)
        .args(["-f", "null", "-"])
        .output()
        .unwrap();
    assert!(decoded.status.success(), "{:?}", decoded);
    assert!(crate::mix::check_audio(&ws, &unit(chapter), &audio_value, &pool, &laid.input).is_ok());

    let sheet_value = take_of(&ws, "CueSheet", &unit(chapter)).unwrap();
    let sheet: crate::contracts::CueSheet = serde_json::from_value(sheet_value.clone()).unwrap();
    assert_eq!(sheet.chapter, chapter);
    assert_eq!(sheet.cues.len(), 2);
    assert_eq!(sheet.cues[0].at, 0.0);
    assert_eq!(sheet.cues[0].cue.kind, CueKind::Bed);
    let speech_end = 0.4 + 0.3 + 0.5 + 0.3 + 0.6;
    assert!((sheet.cues[1].at - speech_end).abs() < 1e-9);
    assert_eq!(sheet.cues[1].cue.kind, CueKind::Hit);
    assert!(crate::mix::check_cue_sheet(&unit(chapter), &sheet_value, &laid.input).is_ok());

    // A second run asks for nothing: both artifacts are current under the key.
    let events = ws.ledger().events().len();
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::MergeMix, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(ws.ledger().events().len(), events);
}

#[test]
fn merge_mix_waits_for_every_take_and_rekeys_when_a_take_or_mix_setting_changes() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "Hello. Goodbye.");
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    seed_script(
        &mut ws,
        chapter,
        vec![line(chapter, 1, "Hello."), line(chapter, 2, "Goodbye.")],
        vec![cue(Anchor::Start, CueKind::Bed)],
    );
    let key = |rig: &Rig| -> Option<crate::keys::Key> {
        let (ws, pool) = rig.open();
        match lay(&ws, &pool, &unit(chapter), StepId::MergeMix).unwrap() {
            Laying::Ready(laid) => Some(laid.key),
            _ => None,
        }
    };
    // No takes yet: merge waits.
    assert!(key(&rig).is_none());
    // The title, the first line and the sound take are not enough.
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    seed_take(&mut ws, TakeId::Title { chapter }, &wave(0.3, 200.0), 0.3);
    seed_take(
        &mut ws,
        TakeId::Line {
            chapter,
            line: EventId { chapter, n: 1 },
        },
        &wave(0.3, 300.0),
        0.3,
    );
    seed_sound(&mut ws, chapter, 1, &wave(0.5, 120.0), 0.5, true);
    assert!(key(&rig).is_none(), "line 2's take is still missing");
    // With every take in, merge is ready and has a key.
    seed_take(
        &mut ws,
        TakeId::Line {
            chapter,
            line: EventId { chapter, n: 2 },
        },
        &wave(0.3, 400.0),
        0.3,
    );
    let first = key(&rig).expect("ready once every take is in");
    assert_eq!(key(&rig).unwrap(), first);

    // An unrelated settings section does not re-key merge.
    rig.setting("sound.variety_window", 9.into());
    assert_eq!(key(&rig).unwrap(), first);
    // The raw mix section re-keys it on any change, even one that resolves
    // to the same value.
    rig.setting("mix.levels.bed", 0.4.into());
    let after_mix = key(&rig).unwrap();
    assert_ne!(after_mix, first);
    rig.setting("mix.unknown_knob", true.into());
    let after_raw = key(&rig).unwrap();
    assert_ne!(after_raw, after_mix);
    // The output template re-keys it through the rendered path.
    rig.setting("book.output_template", "{title}".into());
    let after_path = key(&rig).unwrap();
    assert_ne!(after_path, after_raw);

    // A new take for one line re-keys it.
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    seed_take(
        &mut ws,
        TakeId::Line {
            chapter,
            line: EventId { chapter, n: 2 },
        },
        &wave(0.4, 450.0),
        0.4,
    );
    let after_take = key(&rig).unwrap();
    assert_ne!(after_take, after_path);
    // A new sound take re-keys it too.
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    seed_sound(&mut ws, chapter, 1, &wave(0.6, 130.0), 0.6, true);
    assert_ne!(key(&rig).unwrap(), after_take);
}

#[test]
fn merge_mix_runs_through_a_job_packet_and_publishes_both_artifacts_once() {
    if !ffmpeg_ready() {
        return;
    }
    let (rig, chapter) = merge_rig();
    let (mut ws, pool) = rig.open();
    let packet = job::packet(&ws, &pool, &unit(chapter), StepId::MergeMix).unwrap();
    // The script, every take and every sound take ride in the packet.
    let script = ws.ledger().current("Script", &unit(chapter)).unwrap();
    assert!(packet
        .entries
        .iter()
        .any(|entry| entry.kind == BlobKind::Text && entry.hash == script.hash));
    let mut text_contracts = Vec::new();
    for kind in &packet.events {
        if let LogKind::Artifact { record } = kind {
            if record.status == Status::Accepted && record.unit.chapter() == Some(chapter) {
                text_contracts.push(record.contract.clone());
            }
        }
    }
    for contract in ["Take", "SoundTake"] {
        assert!(
            text_contracts.iter().any(|name| name == contract),
            "no {contract} event: {text_contracts:?}"
        );
    }
    let (done, blobs) = {
        let source = job::AtHand::new(&ws, pool.library_root());
        job::execute(&packet, &source).unwrap()
    };
    assert_eq!(done.outcome, Outcome::Next);
    let mp3 = blobs
        .iter()
        .find(|(entry, _)| entry.kind == BlobKind::Audio)
        .expect("the mixed mp3 rides with the result");
    assert!(!mp3.1.is_empty());
    assert_eq!(sha256(&mp3.1), mp3.0.hash);
    assert!(job::publish(&mut ws, &packet, &done, &blobs).unwrap());
    assert!(ws
        .ledger()
        .latest("ChapterAudio", &unit(chapter), Some(StepId::MergeMix))
        .is_some_and(|record| record.key == packet.key));
    assert!(ws
        .ledger()
        .latest("CueSheet", &unit(chapter), Some(StepId::MergeMix))
        .is_some_and(|record| record.key == packet.key));
    let path = mix::output_path(&ws, chapter).unwrap();
    assert!(path.is_file(), "{}", path.display());
    assert_eq!(std::fs::read(&path).unwrap(), mp3.1);
    let events = ws.ledger().events().len();
    // The same result again comes too late and writes nothing.
    assert!(!job::publish(&mut ws, &packet, &done, &blobs).unwrap());
    assert_eq!(ws.ledger().events().len(), events);
    // A job that failed before any artifact still publishes its failure.
    let failed = job::broke(&packet, "the worker broke");
    assert!(job::publish(&mut ws, &packet, &failed, &[]).unwrap());
    assert_eq!(ws.ledger().events().len(), events + 1);
}

#[test]
fn the_whole_pipeline_runs_from_script_to_merge_mix_and_stays_current() {
    if !ffmpeg_ready() {
        return;
    }
    let speech = wave(0.5, 260.0);
    let rig = Rig::new();
    rig.engine(&[("narrator", &["narrator"])]);
    rig.speak_audio(&speech);
    rig.adapter_vocab(
        "en",
        "return { anonymous = {}, normalize = function(t) return t end }\n",
    );
    rig.setting("language.target", serde_json::json!("en"));
    let chapter = rig.chapter("https://e.com/1", "One", "Hello there. Goodbye.");
    let cues = vec![
        cue(Anchor::Start, CueKind::Bed),
        cue(Anchor::End, CueKind::Hit),
    ];
    // A sound pack with real WAV clips: a looped bed and a hit.
    let bed = wave(0.6, 110.0);
    let hit = wave(0.3, 880.0);
    let bed_hash = sha256(&bed);
    let hit_hash = sha256(&hit);
    let lua = format!(
        "return {{\n  {{ id = \"forest\", mode = \"bed\", tags = {{ \"x\" }}, files = {{ {{ hash = \"{bed_hash}\", duration = 0.6 }} }} }},\n  {{ id = \"sword\", mode = \"hit\", tags = {{ \"x\" }}, files = {{ {{ hash = \"{hit_hash}\", duration = 0.3 }} }} }},\n}}\n"
    );
    rig.pack("sound", &[("assets/sounds.lua", lua.as_str())]);
    let pack = rig.root.path().join("origins/packs/sound/assets/files");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::write(pack.join(bed_hash.to_string()), &bed).unwrap();
    std::fs::write(pack.join(hit_hash.to_string()), &hit).unwrap();
    rig.setting("sound.packs", serde_json::json!(["sound"]));
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    seed_script(
        &mut ws,
        chapter,
        vec![
            line(chapter, 1, "Hello there."),
            line(chapter, 2, "Goodbye."),
        ],
        cues.clone(),
    );
    ws.seed(
        StepId::DigestSound,
        &unit(chapter),
        &SoundCues {
            chapter,
            cues: cues.clone(),
        },
    )
    .unwrap();
    // An empty bible lets render.cast cast the narrator.
    let bible = crate::bible::Bible::empty();
    ws.put::<crate::bible::Bible>(&Unit::Book, &bible).unwrap();
    // The parts are staged so digest.prepare / digest.assemble stay current.
    let part = PartId { chapter, index: 1 };
    let lines = vec![
        line(chapter, 1, "Hello there."),
        line(chapter, 2, "Goodbye."),
    ];
    let prepared = PreparedPart {
        id: part,
        start: 0,
        end: 25,
        events: lines
            .iter()
            .map(|l| Event {
                id: l.id,
                kind: EventType::Narration,
                text: l.text.clone(),
            })
            .collect(),
    };
    let staged = StagedPart {
        part,
        lines,
        dropped: Vec::new(),
    };
    ws.seed(StepId::DigestPrepare, &Unit::Part { id: part }, &prepared)
        .unwrap();
    ws.seed(StepId::DigestStaging, &Unit::Part { id: part }, &staged)
        .unwrap();
    drop(ws);

    let (mut ws, pool) = rig.open();
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::MergeMix).unwrap();
    assert!(plan.cast.is_some());
    plan.jobs.retain(|job| {
        matches!(
            job.step,
            StepId::RenderLines | StepId::RenderSpeak | StepId::RenderSound | StepId::MergeMix
        )
    });
    let report = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.stopped, None);
    // render.cast, render.lines, the title and two line takes, render.sound,
    // and merge.mix.
    assert_eq!(report.ran, 7);
    assert_eq!(rig.engine_speaks(), 3);
    let audio: ChapterAudio =
        serde_json::from_value(take_of(&ws, "ChapterAudio", &unit(chapter)).unwrap()).unwrap();
    assert_eq!(audio.format, "mp3");
    assert!(audio.duration > 0.0);
    let sheet: crate::contracts::CueSheet =
        serde_json::from_value(take_of(&ws, "CueSheet", &unit(chapter)).unwrap()).unwrap();
    assert_eq!(sheet.cues.len(), 2);
    let path = mix::output_path(&ws, chapter).unwrap();
    assert!(path.is_file(), "{}", path.display());
    let probed = ffprobe_duration(&path);
    assert!(
        (probed - audio.duration).abs() < 0.05,
        "{probed} vs {}",
        audio.duration
    );
    // The bed's 3 s end fade follows the three 0.5 s takes, gaped at 0.3 s.
    let speech_end = 0.5 + 0.3 + 0.5 + 0.3 + 0.5;
    assert!((sheet.cues[1].at - speech_end).abs() < 1e-9);
    assert!(audio.duration > speech_end);

    // A second plan finds every job current, and a second run does nothing.
    let mut plan = schedule::plan(&ws, &pool, None, None, StepId::MergeMix).unwrap();
    assert_eq!(plan.cast.as_ref().unwrap().state, State::Current);
    plan.jobs.retain(|job| {
        matches!(
            job.step,
            StepId::RenderLines | StepId::RenderSpeak | StepId::RenderSound | StepId::MergeMix
        )
    });
    for job in &plan.jobs {
        assert_eq!(job.state, State::Current, "{job:?}");
    }
    let events = ws.ledger().events().len();
    let again = schedule::go(&mut ws, &pool, &plan).unwrap();
    assert_eq!(again.ran, 0);
    assert!(again.failed.is_empty(), "{:?}", again.failed);
    assert_eq!(rig.engine_speaks(), 3);
    assert_eq!(ws.ledger().events().len(), events);
}

#[test]
fn merge_mix_effect_hook_sets_a_line_filter_from_a_shared_script() {
    if !ffmpeg_ready() {
        return;
    }
    let (rig, chapter) = merge_rig();
    rig.function(
        "line_effect",
        r#"
return {
  point = "merge.mix.effect",
  effect = function(ctx, line)
    ctx.log("effect " .. line.id .. " " .. tostring(line.duration))
    if line.text == "Goodbye." then
      return "volume=0.5"
    end
  end,
}
"#,
    );
    let (mut ws, pool) = rig.open();
    let (outcome, logs, _) =
        schedule::run_here(&mut ws, &pool, &unit(chapter), StepId::MergeMix).unwrap();
    assert_eq!(outcome, Outcome::Next);
    let expected = format!("effect {chapter}:2 0.6");
    assert!(logs.iter().any(|line| line.ends_with(&expected)), "{logs:?}");
    assert!(ws
        .ledger()
        .current("ChapterAudio", &unit(chapter))
        .is_some());
}

#[test]
fn active_bed_for_lines_applies_line_anchors_at_start_offset_and_end() {
    let rig = Rig::new();
    let chapter = rig.chapter("https://e.com/1", "One", "One. Two. Three.");
    let hash = sha256(b"clip");
    let lua = format!(
        "return {{ {{ id = \"forest\", mode = \"bed\", tags = {{ \"x\" }}, voice_fx = {{ tail_s = 0.5 }}, files = {{ {{ hash = \"{hash}\", duration = 1 }} }} }} }}\n"
    );
    rig.pack("sound", &[("assets/sounds.lua", lua.as_str())]);
    rig.setting("sound.packs", json!(["sound"]));
    let l2 = EventId { chapter, n: 2 };
    let lines = vec![
        line(chapter, 1, "One."),
        line(chapter, 2, "Two."),
        line(chapter, 3, "Three."),
    ];
    let active = |anchor: Anchor| {
        let script = Script {
            chapter,
            lines: lines.clone(),
            cues: vec![cue(anchor, CueKind::Bed)],
            dropped: Vec::new(),
            warnings: Vec::new(),
            anonymous: Vec::new(),
        };
        let script_value = serde_json::to_value(&script).unwrap();
        let lines_value = script_value["lines"].as_array().unwrap().clone();
        let input = json!({ "Script": script_value });
        let (mut ws, pool) = rig.open();
        let runner = Runner::new(&mut ws, &pool).unwrap();
        super::active_bed_for_lines(&runner, &input, &lines_value)
            .into_iter()
            .map(|slot| slot.is_some())
            .collect::<Vec<_>>()
    };
    assert_eq!(active(Anchor::Start), [true, true, true]);
    assert_eq!(
        active(Anchor::Line {
            line: l2,
            pos: LinePos::Edge(Edge::Start),
        }),
        [false, true, true]
    );
    assert_eq!(
        active(Anchor::Line {
            line: l2,
            pos: LinePos::Offset(2),
        }),
        [false, true, true]
    );
    assert_eq!(
        active(Anchor::Line {
            line: l2,
            pos: LinePos::Edge(Edge::End),
        }),
        [false, false, true]
    );
    assert_eq!(active(Anchor::End), [false, false, false]);
}
