#[allow(unused_imports)]
use super::*;

mod attempt;
mod marks;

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

fn setup(rig: &Rig, voices: &[(&str, &[&str])]) {
    rig.engine(voices);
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

fn test_wav(seconds: f64) -> Vec<u8> {
    let rate = 1000u32;
    let samples = (seconds * rate as f64).round() as usize;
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
    out.resize(44 + data_len, 0);
    out
}

fn wav_with_islands(rate: u32, islands: &[(f64, f64)], total_secs: f64) -> Vec<u8> {
    let n = (total_secs * rate as f64).round() as usize;
    let mut samples = vec![0i16; n];
    for &(start, end) in islands {
        let a = (start * rate as f64).round() as usize;
        let b = ((end * rate as f64).round() as usize).min(n);
        for sample in &mut samples[a..b] {
            *sample = 6000;
        }
    }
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

#[test]
fn wav_analyzer_detects_one_and_two_speech_islands() {
    let one = wav_with_islands(1000, &[(0.1, 0.6)], 1.0);
    let metrics = crate::speak::wav_metrics(&one);
    assert_eq!(metrics.speech_islands, 1);
    assert!(metrics.max_internal_silence.abs() < 1e-9, "{metrics:?}");
    assert!((metrics.active_duration - 0.5).abs() < 0.06, "{metrics:?}");

    let two = wav_with_islands(1000, &[(0.1, 0.6), (1.1, 1.6)], 2.0);
    let metrics = crate::speak::wav_metrics(&two);
    assert_eq!(metrics.speech_islands, 2);
    assert!((metrics.max_internal_silence - 0.5).abs() < 0.06, "{metrics:?}");
    assert!((metrics.active_duration - 1.0).abs() < 0.12, "{metrics:?}");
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
    let wav = test_wav(1.0);
    let expected = wav.clone();
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.speak_audio(&wav);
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
    assert_eq!(rig.engine_speaks(), 1);
    let requests = rig.engine_requests();
    let speak: Vec<&Value> = requests
        .iter()
        .filter(|request| request["op"] == "speak")
        .collect();
    assert_eq!(speak.len(), 1);
    let request = speak[0];
    assert_eq!(request["voice"], "narrator");
    assert_eq!(request["text"], "Hello.");
    assert_eq!(request["controls"]["moods"], json!(["calm"]));
    assert!(request["seed"].is_u64());
    assert_eq!(request.as_object().unwrap().len(), 5);
    assert!(request.get("engine").is_none());
    assert!(request.get("temperature").is_none());
    assert!(request.get("expression").is_none());

    let record = ws.ledger().current("Take", &target).unwrap().clone();
    assert_eq!(record.step, Some(StepId::RenderSpeak));
    let take: Take = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(take.id, id);
    assert_eq!(take.format, "wav");
    assert_eq!(take.duration, 1.0);
    assert_eq!(take.audio.kind, BlobKind::Audio);
    let bytes = ws.store().get(BlobKind::Audio, &take.audio.hash).unwrap();
    assert_eq!(bytes, expected);
    assert_eq!(take.audio.size, bytes.len() as u64);
}

#[test]
fn a_bad_engine_answer_spends_an_ask_and_a_pinned_take_stays_on_reroll() {
    let rig = Rig::new();
    let good = test_wav(1.0);
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.speak_takes(&[b"not a wav", &good]);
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
    assert_eq!(rig.engine_speaks(), 2);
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
    assert_eq!(rig.engine_speaks(), 2);
    assert_eq!(
        Runner::new(&mut ws, &pool)
            .unwrap()
            .run(StepId::RenderSpeak, &target)
            .unwrap(),
        Outcome::Next
    );
    assert_eq!(rig.engine_speaks(), 2);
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
    assert_eq!(rig.engine_speaks(), 2);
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
    assert_eq!(rig.engine_speaks(), 2);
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
    let rig = Rig::new();
    setup(&rig, VOICES);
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
    assert_eq!(rig.engine_speaks(), 4);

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
            test_wav(1.0)
        );
    }

    let hits = rig.engine_speaks();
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
    assert_eq!(rig.engine_speaks(), hits);
}

const VIENEU_RETAG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../origins/engines/vieneu/functions/retag_sounds.lua"
));

const CHATTERBOX_MOODS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../origins/engines/chatterbox/functions/mood_tags.lua"
));

#[test]
fn vieneu_engine_function_rewrites_written_sounds_in_speak_requests() {
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.engine_function("retag_sounds", VIENEU_RETAG);
    let chapter = rig.chapter("https://e.com/1", "One", "Sounds.");
    let cases = [
        ("Ha ha ha!", "Ha ha ha!", "[cười]"),
        (
            "\"Ha ha, khách sáo quá.\"",
            "Ha ha, khách sáo quá.",
            "[cười] khách sáo quá.",
        ),
        (
            "Thật à, ta đúng là kỳ tài ngút trời ha ha...",
            "Thật à, ta đúng là kỳ tài ngút trời ha ha...",
            "Thật à, ta đúng là kỳ tài ngút trời [cười]",
        ),
        (
            "\"A ha ha, đã lâu không gặp.\"",
            "A ha ha, đã lâu không gặp.",
            "[cười] đã lâu không gặp.",
        ),
        (
            "\"Hắc hắc, tới đây!\"",
            "Hắc hắc, tới đây!",
            "[cười] tới đây!",
        ),
        ("Hô hô hô hô.", "Hô hô hô hô.", "[cười]"),
        (
            "Haizz, đứa trẻ này...",
            "Haizz, đứa trẻ này...",
            "[thở dài] đứa trẻ này...",
        ),
        (
            "Bành Anh thở dài một tiếng, nói:",
            "Bành Anh thở dài một tiếng, nói:",
            "Bành Anh [thở dài] nói:",
        ),
        (
            "Bành Anh thở dài một hơi rồi mới cất lời:",
            "Bành Anh thở dài một hơi rồi mới cất lời:",
            "Bành Anh [thở dài] mới cất lời:",
        ),
        (
            "Bành Anh [thở dài] một tiếng, nói:",
            "Bành Anh [thở dài] một tiếng, nói:",
            "Bành Anh [thở dài] nói:",
        ),
        ("Anh ấy thở dài.", "Anh ấy thở dài.", "Anh ấy [thở dài]."),
        (
            "\"Khụ khụ, thôi không được đâu.\"",
            "Khụ khụ, thôi không được đâu.",
            "[hắng giọng] thôi không được đâu.",
        ),
        (
            "[cười] Ha ha ha. Cứ kêu đi!",
            "[cười] Ha ha ha. Cứ kêu đi!",
            "[cười] Cứ kêu đi!",
        ),
        (
            "[cười] \"Ha ha, khách sáo quá.\"",
            "[cười] \"Ha ha, khách sáo quá.\"",
            "[cười] \"khách sáo quá.\"",
        ),
        ("[cười] Haizz...", "[cười] Haizz...", "[cười] Haizz..."),
        ("He sighs.", "He sighs.", "He sighs."),
        (
            "mang thêm hai cái ghế ra đây.",
            "mang thêm hai cái ghế ra đây.",
            "mang thêm hai cái ghế ra đây.",
        ),
        ("Aha, ra vậy!", "Aha, ra vậy!", "Aha, ra vậy!"),
        ("Mọi người hô to.", "Mọi người hô to.", "Mọi người hô to."),
        (
            "cách xưng hô của ngươi.",
            "cách xưng hô của ngươi.",
            "cách xưng hô của ngươi.",
        ),
        ("KHỤ KHỤ, thôi!", "KHỤ KHỤ, thôi!", "[hắng giọng] thôi!"),
        ("THỞ DÀI một tiếng.", "THỞ DÀI một tiếng.", "[thở dài]"),
        ("HẮC HẮC!", "HẮC HẮC!", "[cười]"),
        ("HÔ HÔ!", "HÔ HÔ!", "[cười]"),
    ];
    let mut lines = Vec::new();
    for (at, (text, _, _)) in cases.iter().enumerate() {
        let n = at as u32 + 1;
        lines.push(line(chapter, n, Speaker::Narrator, text, &[], Vec::new()));
    }
    let script = Script {
        chapter,
        lines,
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
    for n in 1..=cases.len() as u32 {
        let target = take_unit(line_take(chapter, n));
        assert_eq!(
            Runner::new(&mut ws, &pool)
                .unwrap()
                .run(StepId::RenderSpeak, &target)
                .unwrap(),
            Outcome::Next,
            "line {n}"
        );
        let record = ws.ledger().current("TakeSpec", &target).unwrap().clone();
        let spec: TakeSpec = ws.store().get_json(&record.hash).unwrap();
        assert_eq!(spec.text, cases[(n - 1) as usize].1, "stored line {n}");
    }
    let requests = rig.engine_requests();
    let speak: Vec<&Value> = requests
        .iter()
        .filter(|request| request["op"] == "speak")
        .collect();
    assert_eq!(speak.len(), cases.len());
    for (at, (original, _, expected)) in cases.iter().enumerate() {
        let n = at + 1;
        assert_eq!(speak[at]["text"], *expected, "line {n} from {original:?}");
    }
}

#[test]
fn chatterbox_engine_function_puts_mood_tags_in_request_controls_before_workspace() {
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.engine_function("mood_tags", CHATTERBOX_MOODS);
    rig.function(
        "after",
        r#"return { point = "render.speak.request", request = function(ctx, request)
  if type(request.controls) == "table" and type(request.controls.expression) == "table" then
    request.controls.after = table.concat(request.controls.expression, " ")
  end
  return request
end }"#,
    );
    let chapter = rig.chapter("https://e.com/1", "One", "Lines.");
    let cases = [
        ("angry", Some("[angry]")),
        ("panicked", Some("[fear]")),
        ("surprised", Some("[surprised]")),
        ("shocked", Some("[surprised]")),
        ("sarcastic", Some("[sarcastic]")),
        ("ironic", Some("[sarcastic]")),
        ("smug", Some("[sarcastic]")),
        ("excited", Some("[happy]")),
        ("happy", Some("[happy]")),
        ("grand", Some("[dramatic]")),
        ("reflective", Some("[narration]")),
        ("whispering", Some("[whispering]")),
        ("calm", None),
        ("sad", Some("[crying]")),
        ("gossipy", None),
        ("angry, loud", Some("[angry]")),
    ];
    let mut lines = Vec::new();
    for (at, (mood, _)) in cases.iter().enumerate() {
        let n = at as u32 + 1;
        lines.push(line(
            chapter,
            n,
            Speaker::Narrator,
            &format!("Line {}.", "a".repeat(n as usize)),
            &[mood],
            Vec::new(),
        ));
    }
    let script = Script {
        chapter,
        lines,
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    seed_script(&rig, chapter, &script);
    seed_cast(&rig, &narrator_cast());

    let (mut ws, chain) = rig.open();
    let ids: Vec<String> = chain
        .chain_at(StepId::RenderSpeak, crate::steps::Hook::Request)
        .iter()
        .map(|script| script.id.clone())
        .collect();
    assert_eq!(ids, ["engine:tts/mood_tags", "workspace/after"]);
    assert_eq!(
        Runner::new(&mut ws, &chain)
            .unwrap()
            .run(StepId::RenderLines, &unit(chapter))
            .unwrap(),
        Outcome::Next
    );
    for n in 1..=cases.len() as u32 {
        let target = take_unit(line_take(chapter, n));
        assert_eq!(
            Runner::new(&mut ws, &chain)
                .unwrap()
                .run(StepId::RenderSpeak, &target)
                .unwrap(),
            Outcome::Next,
            "line {n}"
        );
        let record = ws.ledger().current("TakeSpec", &target).unwrap().clone();
        let spec: TakeSpec = ws.store().get_json(&record.hash).unwrap();
        assert_eq!(
            spec.text,
            format!("Line {}.", "a".repeat(n as usize)),
            "TakeSpec text, line {n}"
        );
        assert_eq!(
            spec.controls,
            json!({ "moods": [cases[(n - 1) as usize].0] }),
            "TakeSpec controls, line {n}"
        );
    }
    let requests = rig.engine_requests();
    let speak: Vec<&Value> = requests
        .iter()
        .filter(|request| request["op"] == "speak")
        .collect();
    assert_eq!(speak.len(), cases.len());
    for (at, (mood, tag)) in cases.iter().enumerate() {
        let n = at + 1;
        let request = speak[at];
        assert_eq!(
            request["text"],
            json!(format!("Line {}.", "a".repeat(n))),
            "line {n}"
        );
        assert_eq!(request["controls"]["moods"], json!([mood]));
        match tag {
            Some(tag) => {
                assert_eq!(
                    request["controls"]["expression"],
                    json!([tag]),
                    "mood {mood:?}"
                );
                assert_eq!(
                    request["controls"]["after"],
                    json!(tag),
                    "workspace after engine, mood {mood:?}"
                );
            }
            None => {
                assert!(
                    request["controls"].get("expression").is_none(),
                    "mood {mood:?}"
                );
                assert!(request["controls"].get("after").is_none(), "mood {mood:?}");
            }
        }
    }
}
