use super::*;

#[test]
fn expression_directives_are_whitelisted_and_prefixed_per_chunk() {
    assert_eq!(expression_prefix(&[]).unwrap(), "");
    assert_eq!(expression_prefix(&["[angry]".into()]).unwrap(), "[angry]");
    assert_eq!(
        expression_prefix(&["[angry]".into(), "[sarcastic]".into()]).unwrap(),
        "[angry] [sarcastic]"
    );
    let err = expression_prefix(&["angry".into()]).unwrap_err();
    assert!(
        err.to_string()
            .contains("unsupported Chatterbox expression tag"),
        "{err}"
    );
    let err = expression_prefix(&["[not-a-tag]".into()]).unwrap_err();
    assert!(err.to_string().contains("[not-a-tag]"), "{err}");
    assert_eq!(expression_input("", "Hello."), "Hello.");
    assert_eq!(expression_input("[angry]", "Hello."), "[angry] Hello.");

    let long = format!("{} tail words.", "word ".repeat(40));
    let chunks = tagged_chunks(&clean_text(&long), "[angry]");
    assert!(chunks.len() > 1, "{chunks:?}");
    assert!(
        chunks.iter().all(|c| c.starts_with("[angry] ")),
        "every chunk needs its own tag: {chunks:?}"
    );
}

#[test]
fn every_engine_expression_directive_parses_as_a_chatterbox_tag() {
    use crate::compat::assemble::Mood;
    let moods = [
        "angry",
        "panicked",
        "surprised",
        "shocked",
        "sarcastic",
        "ironic",
        "smug",
        "excited",
        "happy",
        "grand",
        "reflective",
        "whispering",
        "neutral",
        "calm",
        "amused",
        "sad",
        "cold",
        "stern",
        "urgent",
        "gossipy",
        "custom",
    ];
    for raw in moods {
        let mood = Mood::parse(raw);
        for directive in crate::compat::voices::expression("chatterbox", &mood) {
            assert!(
                parse_expression_tag(directive).is_some(),
                "{raw}: {directive}"
            );
        }
    }
}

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
fn clean_text_prepares_text_without_breaking_questions() {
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
    // An ellipsis before a question or exclamation must not become `, ?` or
    // `, !`; a leading ellipsis becomes nothing, not a leading comma.
    assert_eq!(clean_text("…I, I was saved…?"), "I, I was saved?");
    assert_eq!(
        clean_text("A wyv…wyvern?! N, no…It, it’s an ancient dragon!"),
        "A wyv, wyvern?! N, no, It, it's an ancient dragon!"
    );
    // Unicode speech dashes, fullwidth punctuation and decorative symbols are
    // the tokenizer's blind spots; drop or transliterate them.
    assert_eq!(clean_text("――Guaah!!"), "Guaah!!");
    assert_eq!(clean_text("Uwaah――!?"), "Uwaah!?");
    assert_eq!(clean_text("MILADY――――――――!!!!!"), "MILADY!!!!!");
    assert_eq!(clean_text("S-scary～～～～～!!!"), "S-scary!!!");
    assert_eq!(clean_text("HP：6,255,000"), "HP, 6,255,000.");
    assert_eq!(clean_text("Wait……!"), "Wait!");
    assert_eq!(clean_text("saved,?"), "Saved?");
    assert_eq!(clean_text("―buhaaaah!!!"), "Buhaaaah!!!");
}

#[test]
fn clean_text_strips_balanced_outer_quotes_and_leading_punctuation() {
    assert_eq!(clean_text("“Heh?”"), "Heh?");
    assert_eq!(clean_text("\".Wait a minute.\""), "Wait a minute.");
    assert_eq!(clean_text("'Hi.'"), "Hi.");
    assert_eq!(clean_text("He said \"hi\" to me."), "He said \"hi\" to me.");
}

#[test]
fn trim_chunk_audio_cuts_a_short_two_island_take_after_the_first_island() {
    let rate = 1000;
    let mut pcm = Vec::new();
    pcm.extend(vec![0.2f32; 500]);
    pcm.extend(vec![0.0f32; 500]);
    pcm.extend(vec![0.2f32; 500]);
    trim_chunk_audio(&mut pcm, rate, "Heh?");
    assert_eq!(pcm.len(), 620);
    assert!(pcm[..560].iter().any(|s| s.abs() > 0.1));
    assert!(pcm[619].abs() < 0.01);
}

#[test]
fn trim_chunk_audio_does_not_cut_a_long_take_mid_sentence() {
    let rate = 1000;
    let mut pcm = Vec::new();
    pcm.extend(vec![0.2f32; 500]);
    pcm.extend(vec![0.0f32; 500]);
    pcm.extend(vec![0.2f32; 500]);
    pcm.extend(vec![0.0f32; 500]);
    trim_chunk_audio(
        &mut pcm,
        rate,
        "This is a longer sentence with more than four words.",
    );
    assert_eq!(pcm.len(), 1750);
    assert!(pcm[1050..1450].iter().any(|s| s.abs() > 0.1));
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

#[test]
fn voice_cache_evicts_least_recently_used_entry_at_cap() {
    let mut voices: BTreeMap<String, Option<usize>> = BTreeMap::new();
    let mut order = VecDeque::new();
    for i in 0..=MAX_CACHED_VOICES {
        let name = format!("v{i}");
        voices.insert(name.clone(), None);
    }
    for i in 0..MAX_CACHED_VOICES {
        let name = format!("v{i}");
        evict_for_insert(&mut voices, &mut order, MAX_CACHED_VOICES, |v| *v = None);
        voices.insert(name.clone(), Some(i));
        touch_lru(&mut order, &name);
    }
    // Touch v0 so v1 becomes the oldest entry.
    touch_lru(&mut order, "v0");
    let extra = format!("v{MAX_CACHED_VOICES}");
    evict_for_insert(&mut voices, &mut order, MAX_CACHED_VOICES, |v| *v = None);
    voices.insert(extra.clone(), Some(MAX_CACHED_VOICES));
    touch_lru(&mut order, &extra);

    assert_eq!(order.len(), MAX_CACHED_VOICES);
    assert_eq!(voices["v1"], None, "oldest untouched voice evicted");
    assert_eq!(voices["v0"], Some(0), "recently touched voice retained");
    assert_eq!(voices[&extra], Some(MAX_CACHED_VOICES));
}

#[test]
fn reload_voices_picks_up_new_clips_and_ignores_torn_writes() {
    let (models, voices_path) = store_fixture("reload");
    let (mut voices, mut default) = load_voices(&models, &voices_path).unwrap();
    let mut order = VecDeque::new();
    assert_eq!(voices.len(), 2);

    std::fs::write(models.join("refs/c.wav"), b"RIFF").unwrap();
    std::fs::write(
        &voices_path,
        r#"{
            "default_voice": "c",
            "presets": {
                "narrator/a": {"description": "Narrator", "file": "refs/a.wav"},
                "c": {"description": "New", "file": "refs/c.wav"}
            }
        }"#,
    )
    .unwrap();
    assert!(reload_voices_into(
        &mut voices,
        &mut default,
        &mut order,
        &models,
        &voices_path
    ));
    assert_eq!(default.as_deref(), Some("c"));
    assert!(voices.contains_key("c"));
    assert!(!voices.contains_key("j-game/b"));

    // A torn write leaves the existing voice map intact.
    std::fs::write(&voices_path, r#"{"presets":{"c":"#).unwrap();
    assert!(!reload_voices_into(
        &mut voices,
        &mut default,
        &mut order,
        &models,
        &voices_path
    ));
    assert!(voices.contains_key("c"));
    let _ = std::fs::remove_dir_all(models.parent().unwrap());
}
