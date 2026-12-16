use super::*;

fn store_fixture(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("bm-chatterbox-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let models = root.join("models");
    let refs = models.join("refs");
    std::fs::create_dir_all(&refs).unwrap();
    std::fs::write(refs.join("a.wav"), b"RIFF").unwrap();
    std::fs::write(refs.join("b.wav"), b"RIFF").unwrap();
    let voices = models.join("voices.json");
    std::fs::write(
        &voices,
        r#"{
            "presets": {
                "narrator/a": {"description": "Narrator", "file": "refs/a.wav"},
                "j-game/b": {"description": "Mikoto", "file": "refs/b.wav"}
            }
        }"#,
    )
    .unwrap();
    (models, voices)
}

#[test]
fn load_voices_reads_presets_and_resolves_folded_names() {
    let (models, voices_path) = store_fixture("store");
    let (voices, default) = load_voices(&models, &voices_path).unwrap();
    assert_eq!(voices.len(), 2);
    assert_eq!(default, None);
    assert_eq!(
        resolve_voice(&voices, None, Some("J_GAME/B")).unwrap().name,
        "j-game/b"
    );
    assert_eq!(resolve_voice(&voices, None, None).unwrap().name, "j-game/b");
    assert_eq!(
        resolve_voice(&voices, Some("narrator/a"), None)
            .unwrap()
            .name,
        "narrator/a"
    );
    let err = resolve_voice(&voices, None, Some("missing")).unwrap_err();
    assert!(err.to_string().contains("unknown voice"), "{err}");
    let _ = std::fs::remove_dir_all(models.parent().unwrap());
}

#[test]
fn load_voices_rejects_a_missing_clip() {
    let (models, voices_path) = store_fixture("missing-clip");
    std::fs::remove_file(models.join("refs/b.wav")).unwrap();
    let err = load_voices(&models, &voices_path).unwrap_err();
    assert!(err.to_string().contains("j-game/b"), "{err}");
    assert!(err.to_string().contains("missing"), "{err}");
    let _ = std::fs::remove_dir_all(models.parent().unwrap());
}

#[test]
fn load_reports_missing_onnx_files_before_starting_runtime() {
    let (models, voices_path) = store_fixture("missing-model");
    let err = Chatterbox::load(&models, &voices_path, 1).unwrap_err();
    assert!(err.to_string().contains("speech_encoder.onnx"), "{err}");
    assert!(
        err.to_string().contains("download the chatterbox model"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(models.parent().unwrap());
}

#[test]
fn clean_text_matches_the_reference_punctuation_cleanup() {
    assert_eq!(
        clean_text("  hello   world…  it’s fine: “yes” — ok  "),
        "Hello world, it's fine, \"yes\" - ok."
    );
    assert_eq!(clean_text("hello."), "Hello.");
    assert_eq!(clean_text("[chuckle] ready?"), "[chuckle] ready?");
    assert_eq!(
        clean_text("You did WHAT?!  I said... NOT yet!"),
        "You did WHAT?! I said... NOT yet!"
    );
    assert_eq!(
        clean_text("I became a r\u{0332}a\u{0332}pe\u{0332} vic\u{200b}tim."),
        "I became a rape victim."
    );
    assert_eq!(
        clean_text("   "),
        "You need to add some text for me to talk."
    );
}

#[test]
fn long_text_is_chunked_at_sentences_without_breaking_tags() {
    let sentence = "This is a calm sentence with exactly ten words in it.";
    let text =
        format!("{sentence} {sentence} {sentence} {sentence} {sentence} {sentence} {sentence}");
    let cleaned = clean_text(&text);
    let chunks = split_chunks(&cleaned);
    assert!(chunks.len() > 1, "{chunks:?}");
    assert!(chunks
        .iter()
        .all(|c| word_units(c).len() <= MAX_CHUNK_WORDS));
    assert_eq!(chunks.join(" "), cleaned);

    let tagged = format!(
        "[clear throat] {} [sigh] {} {}",
        "word ".repeat(40),
        "word ".repeat(30),
        sentence
    );
    let cleaned = clean_text(&tagged);
    let chunks = split_chunks(&cleaned);
    assert!(chunks.iter().any(|c| c.contains("[clear throat]")));
    assert!(chunks.iter().any(|c| c.contains("[sigh]")));
    assert!(chunks
        .iter()
        .all(|c| !c.contains("[clear") || c.contains("[clear throat]")));
    assert!(chunks
        .iter()
        .all(|c| !c.contains("[sigh") || c.contains("[sigh]")));
    assert!(chunks
        .iter()
        .all(|c| word_units(c).len() <= MAX_CHUNK_WORDS));
    assert_eq!(chunks.join(" "), cleaned);
}

#[test]
fn short_text_stays_one_chunk() {
    let text = clean_text("Hello, this is a storycast test [chuckle].");
    assert_eq!(split_chunks(&text), vec![text.clone()]);
}

#[test]
fn generation_defaults_match_the_reference_sampler() {
    let options = GenerateOptions::default();
    assert!((options.temperature - 0.8).abs() < 1e-6);
    assert_eq!(options.top_k, 1000);
    assert!((options.top_p - 0.95).abs() < 1e-6);
    assert!((f32::from(options.repetition_penalty) - 1.2).abs() < 1e-6);
}

#[test]
fn loudness_normalization_stays_below_full_scale() {
    let mut pcm: Vec<f32> = (0..1000)
        .map(|i| if i % 100 == 0 { 0.95 } else { 0.001 })
        .collect();
    normalize_loudness(&mut pcm);
    let peak = pcm.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!(peak <= 0.99, "peak {peak}");
}
