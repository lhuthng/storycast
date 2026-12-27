use super::*;

const CHATTERBOX_DURATION_GATE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../origins/engines/chatterbox/functions/duration_gate.lua"
));

const RETRY_ONCE: &str = r#"return {
  point = "render.speak.gate",
  gate = function(ctx, output)
    if ctx.step.attempt == 1 then
      return { action = "retry", code = "test", feedback = "again" }
    end
    return { action = "next" }
  end,
}"#;

fn speak_line(rig: &Rig, text: &str) -> (Workspace, Unit) {
    let chapter = rig.chapter("https://e.com/1", "One", text);
    let script = Script {
        chapter,
        lines: vec![line(chapter, 1, Speaker::Narrator, text, &[], Vec::new())],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    seed_script(rig, chapter, &script);
    seed_cast(rig, &narrator_cast());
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
    (ws, target)
}

fn speak_seeds(rig: &Rig) -> Vec<u64> {
    rig.engine_requests()
        .iter()
        .filter(|request| request["op"] == "speak")
        .map(|request| request["seed"].as_u64().unwrap())
        .collect()
}

#[test]
fn render_speak_retry_uses_a_fresh_seed() {
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.function("retry_once", RETRY_ONCE);
    let wav = test_wav(1.0);
    rig.speak_takes(&[&wav, &wav]);
    let (ws, _) = speak_line(&rig, "Hello.");
    let seeds = speak_seeds(&rig);
    assert_eq!(seeds.len(), 2);
    let first_key = ws
        .ledger()
        .events()
        .iter()
        .find_map(|event| match &event.kind {
            crate::ledger::LogKind::Artifact { record }
                if record.step == Some(StepId::RenderSpeak) =>
            {
                Some(record.key)
            }
            _ => None,
        })
        .expect("a Take record");
    assert_eq!(seeds[0], crate::runner::seed(first_key));
    assert_ne!(seeds[0], seeds[1]);
    let temps: Vec<Option<f64>> = rig
        .engine_requests()
        .iter()
        .filter(|request| request["op"] == "speak")
        .map(|request| request["controls"]["temperature"].as_f64())
        .collect();
    assert_eq!(temps[0], None);
    assert!((temps[1].unwrap() - 0.47).abs() < 1e-9, "{temps:?}");
}

#[test]
fn render_speak_gate_output_includes_wav_metrics() {
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.function(
        "metrics_gate",
        r#"return {
  point = "render.speak.gate",
  gate = function(ctx, output)
    if type(output.speech_islands) == "number"
      and output.speech_islands == 2
      and type(output.max_internal_silence) == "number"
      and output.max_internal_silence >= 0.45
      and type(output.active_duration) == "number"
      and output.active_duration >= 0.9 then
      return { action = "next" }
    end
    return { action = "exit", code = "metrics_missing", why = "gate output lacks wav metrics" }
  end,
}"#,
    );
    let wav = wav_with_islands(1000, &[(0.1, 0.6), (1.1, 1.6)], 2.0);
    rig.speak_takes(&[&wav]);
    let (ws, target) = speak_line(&rig, "Hello.");
    assert_eq!(accepted_takes(&ws, &target), 1);
}

#[test]
fn render_speak_duration_gate_rejects_runaway_audio_and_retries() {
    let rig = Rig::new();
    setup(&rig, &[("narrator", &["narrator"])]);
    rig.engine_function("duration_gate", CHATTERBOX_DURATION_GATE);
    let runaway = test_wav(5.0);
    let normal = test_wav(1.0);
    rig.speak_takes(&[&runaway, &normal]);
    let (ws, target) = speak_line(&rig, "Hi.");
    assert_eq!(rig.engine_speaks(), 2);
    let kinds = crate::testkit::kinds(ws.ledger().events());
    assert!(
        kinds
            .iter()
            .any(|kind| kind.starts_with("verdict:retry:runaway_audio")),
        "{kinds:?}"
    );
    let record = ws.ledger().current("Take", &target).unwrap().clone();
    assert_eq!(record.attempt, 2);
    let take: Take = ws.store().get_json(&record.hash).unwrap();
    assert_eq!(take.duration, 1.0);
    assert_eq!(accepted_takes(&ws, &target), 1);
}
