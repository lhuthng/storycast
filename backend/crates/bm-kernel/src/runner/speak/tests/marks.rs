use super::*;

use crate::contracts::{Anchor, Cue, CueKind, LinePos, TakeMark};

fn wav_from_samples(rate: u32, samples: &[i16]) -> Vec<u8> {
    let data_len = samples.len() * 2;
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
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

fn shaped_wav(prefix_ms: usize, tone_ms: usize, suffix_ms: usize) -> Vec<u8> {
    let mut samples = vec![0; prefix_ms];
    for n in 0..tone_ms {
        samples.push(if (n / 10) % 2 == 0 { 6000 } else { -6000 });
    }
    samples.resize(samples.len() + suffix_ms, 0);
    wav_from_samples(1000, &samples)
}

#[test]
fn split_plan_strips_balanced_quotes_and_splits_on_marks() {
    let plan = crate::speak::stitch::plan(
        "\"Hello world.\"",
        &[TakeMark { cue: 1, offset: 6 }],
    );
    assert_eq!(plan.marks, [(1, 5)]);
    assert_eq!(plan.chunks.len(), 2);
    assert_eq!(plan.chunks[0].start, 0);
    assert!(plan.chunks[0].speakable);
    assert_eq!(plan.chunks[0].text, "Hello,");
    assert_eq!(plan.chunks[1].start, 5);
    assert!(!plan.chunks[1].text.ends_with(','));
    assert_eq!(plan.chunks[1].text, " world.");

    let tail = crate::speak::stitch::plan(
        "\"Take this!\"",
        &[TakeMark { cue: 1, offset: 11 }],
    );
    assert_eq!(tail.marks, [(1, 10)]);
    assert_eq!(tail.chunks.len(), 1);
    assert_eq!(tail.chunks[0].text, "Take this!");

    let terminal = crate::speak::stitch::plan(
        "One. Two",
        &[TakeMark { cue: 1, offset: 4 }],
    );
    assert_eq!(terminal.chunks[0].text, "One.");
    assert_eq!(terminal.chunks[1].text, " Two");
}

#[test]
fn render_speak_splits_marked_text_stitches_wavs_and_records_exact_mark_times() {
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    let first = shaped_wav(0, 500, 200);
    let second = shaped_wav(200, 500, 0);
    rig.speak_takes(&[&first, &second]);
    let chapter = rig.chapter("https://e.com/1", "One", "Hello world.");
    let l1 = LineId { chapter, n: 1 };
    let script = Script {
        chapter,
        lines: vec![line(
            chapter,
            1,
            Speaker::Narrator,
            "Hello world.",
            &[],
            Vec::new(),
        )],
        cues: vec![Cue {
            anchor: Anchor::Line {
                line: l1,
                pos: LinePos::Offset(5),
            },
            kind: CueKind::Hit,
            tags: vec!["x".to_owned()],
            negative_tags: Vec::new(),
            hold: None,
            level: None,
        }],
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
    let target = take_unit(line_take(chapter, 1));
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSpeak, &target)
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(rig.engine_speaks(), 2);
    let requests = rig.engine_requests();
    let speak: Vec<&Value> = requests
        .iter()
        .filter(|request| request["op"] == "speak")
        .collect();
    assert_eq!(speak.len(), 2);
    assert_eq!(speak[0]["text"], "Hello,");
    assert_eq!(speak[1]["text"], " world.");

    let record = ws.ledger().current("Take", &target).unwrap().clone();
    let take: Take = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(take.format, "wav");
    let at = take.marks.get(&1).copied().expect("cue 1 mark");
    assert!((at - 0.5).abs() < 1e-9, "mark at {at}");
    assert!(
        (take.duration - 1.02).abs() < 1e-9,
        "duration {}",
        take.duration
    );
    let bytes = ws.store().get(BlobKind::Audio, &take.audio.hash).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(bytes.len(), 44 + 2040);
}

#[test]
fn render_speak_splits_before_pre_hooks_so_text_edits_keep_marks() {
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.function(
        "sanitize",
        r#"return {
  point = "render.speak.pre",
  pre = function(ctx, input)
    if type(input) == "table" and type(input.text) == "string" then
      input.text = input.text:gsub("—", ", ")
    end
    return input
  end,
}"#,
    );
    let first = shaped_wav(0, 500, 200);
    let second = shaped_wav(200, 500, 0);
    rig.speak_takes(&[&first, &second]);
    let chapter = rig.chapter("https://e.com/1", "One", "a—b c");
    let l1 = LineId { chapter, n: 1 };
    let script = Script {
        chapter,
        lines: vec![line(
            chapter,
            1,
            Speaker::Narrator,
            "a—b c",
            &[],
            Vec::new(),
        )],
        cues: vec![Cue {
            anchor: Anchor::Line {
                line: l1,
                pos: LinePos::Offset(2),
            },
            kind: CueKind::Hit,
            tags: vec!["x".to_owned()],
            negative_tags: Vec::new(),
            hold: None,
            level: None,
        }],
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
    let target = take_unit(line_take(chapter, 1));
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSpeak, &target)
            .unwrap(),
        Outcome::Next
    );
    let requests = rig.engine_requests();
    let texts: Vec<&str> = requests
        .iter()
        .filter(|request| request["op"] == "speak")
        .filter_map(|request| request["text"].as_str())
        .collect();
    assert_eq!(texts, ["a, ", "b c"]);
    let record = ws.ledger().current("Take", &target).unwrap().clone();
    let take: Take = ws.store().get_json(&record.hash).unwrap();
    let at = take.marks.get(&1).copied().expect("cue 1 mark");
    assert!((at - 0.50).abs() < 1e-9, "mark at {at}");
}

#[test]
fn render_speak_retags_each_chunk_after_splitting_on_marks() {
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.engine_function("retag_sounds", VIENEU_RETAG);
    let first = shaped_wav(0, 500, 200);
    let second = shaped_wav(200, 500, 0);
    rig.speak_takes(&[&first, &second]);
    let chapter = rig.chapter("https://e.com/1", "One", "Một câu. HẮC HẮC!");
    let l1 = LineId { chapter, n: 1 };
    let text = "Một câu. HẮC HẮC!";
    let script = Script {
        chapter,
        lines: vec![line(
            chapter,
            1,
            Speaker::Narrator,
            text,
            &[],
            Vec::new(),
        )],
        cues: vec![Cue {
            anchor: Anchor::Line {
                line: l1,
                pos: LinePos::Offset(9),
            },
            kind: CueKind::Hit,
            tags: vec!["x".to_owned()],
            negative_tags: Vec::new(),
            hold: None,
            level: None,
        }],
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
    let target = take_unit(line_take(chapter, 1));
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSpeak, &target)
            .unwrap(),
        Outcome::Next
    );
    let requests = rig.engine_requests();
    let texts: Vec<&str> = requests
        .iter()
        .filter(|request| request["op"] == "speak")
        .filter_map(|request| request["text"].as_str())
        .collect();
    assert_eq!(texts, ["Một câu. ", "[cười]"]);
    let record = ws.ledger().current("Take", &target).unwrap().clone();
    let take: Take = ws.store().get_json(&record.hash).unwrap();
    let at = take.marks.get(&1).copied().expect("cue 1 mark");
    assert!((at - 0.50).abs() < 1e-9, "mark at {at}");
}
