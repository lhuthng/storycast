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
fn trim_chunk_audio_never_cuts_interior_speech_on_short_lines() {
    let rate = 1000;
    let mut pcm = Vec::new();
    pcm.extend(vec![0.2f32; 500]);
    pcm.extend(vec![0.0f32; 500]);
    pcm.extend(vec![0.2f32; 500]);
    trim_chunk_audio(&mut pcm, rate, "Heh?");
    assert_eq!(pcm.len(), 1500);
    assert!(pcm[1050..1450].iter().any(|s| s.abs() > 0.1));
}

#[test]
fn trim_chunk_audio_only_trims_trailing_dead_silence() {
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
    assert_eq!(pcm.len(), 1650);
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
    assert_eq!(
        chunks
            .iter()
            .map(|c| c.trim_end_matches(','))
            .collect::<Vec<_>>()
            .join(" "),
        cleaned
    );
}

#[test]
fn long_sentence_splits_at_earlier_clause_instead_of_mid_clause() {
    let text = clean_text(
        "When I turned my gaze down and looked at it, what I saw was a slightly bulged chest and a waist so slender that it might break, and then",
    );
    let chunks = split_chunks(&text);
    assert_eq!(
        chunks,
        vec![
            "When I turned my gaze down and looked at it,",
            "what I saw was a slightly bulged chest and a waist so slender that it might break, and then."
        ]
    );
    for c in &chunks[..chunks.len() - 1] {
        assert!(
            c.ends_with(['.', '!', '?', ',', ';', ':', '-']),
            "non-final chunk missing punctuation: {c:?}"
        );
    }
}

#[test]
fn sentence_slightly_over_max_stays_whole_without_orphan_tail() {
    let text = clean_text(&(0..27).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" "));
    assert_eq!(split_chunks(&text).len(), 1);
}

#[test]
fn hard_cut_chunk_gets_trailing_comma_for_stop_cue() {
    let text = clean_text(&(0..32).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" "));
    let chunks = split_chunks(&text);
    assert_eq!(chunks.len(), 2);
    assert!(chunks[0].ends_with(','), "got {:?}", chunks[0]);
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

#[test]
fn trim_chunk_audio_preserves_second_clause_after_comma_pause() {
    let sr = 24_000usize;
    let mut pcm = Vec::with_capacity(sr * 2);
    // Clause 1: "Eternal Horizon," (0.90s at ~0.12 RMS)
    for i in 0..(sr * 9 / 10) {
        pcm.push(0.17 * (2.0 * std::f32::consts::PI * 300.0 * i as f32 / sr as f32).sin());
    }
    // Natural comma pause: 0.40s silence
    pcm.resize(pcm.len() + sr * 4 / 10, 0.0);
    // Clause 2: "you say?" (0.70s at ~0.12 RMS)
    for i in 0..(sr * 7 / 10) {
        pcm.push(0.17 * (2.0 * std::f32::consts::PI * 340.0 * i as f32 / sr as f32).sin());
    }
    let before_secs = pcm.len() as f64 / sr as f64;
    trim_chunk_audio(&mut pcm, sr, "Eternal Horizon, you say?");
    let after_secs = pcm.len() as f64 / sr as f64;
    assert!(
        after_secs >= 1.9,
        "trim_chunk_audio amputated second clause: {before_secs:.2}s -> {after_secs:.2}s"
    );
}

#[test]
#[ignore]
fn ear_test_real_chatterbox_before_vs_after_trim() {
    let models_dir = std::path::Path::new("/Volumes/SSD/GitHub/storycast/origins/engines/chatterbox/models");
    let yuumi_clip = std::path::Path::new("/Volumes/SSD/GitHub/storycast/origins/voices/e-game/clips/221bacf2cd6a5f498e5a865ce33bc5643f77676a9eec87be8659a6397e812e12");
    let out_dir = std::path::Path::new("/Users/thang/.gemini/antigravity/brain/bb7cd0a7-a603-4384-a70a-8aa351d6b02f/scratch/ear-test");
    std::fs::create_dir_all(out_dir).unwrap();

    let voices_json = out_dir.join("voices.json");
    std::fs::write(
        &voices_json,
        format!(
            r#"{{"default_voice":"e-game/yuumi","presets":{{"e-game/yuumi":{{"description":"Yuumi","file":"{}"}}}}}}"#,
            yuumi_clip.display()
        ),
    )
    .unwrap();

    let mut cb = Chatterbox::load(models_dir, &voices_json, 4).unwrap();
    let cond = cb
        .model
        .prepare_voice_from_file(yuumi_clip)
        .unwrap();
    let sr = cb.model.sample_rate() as usize;

    let text = "Eternal Horizon, you say?";
    let speakable = text.chars().filter(|c| !c.is_whitespace()).count();
    let cap = (speakable * 3 + 40).clamp(48, 1024) as u32;
    let mut found = false;
    for seed in 1u64..=15 {
        let opts = GenerateOptions {
            temperature: 0.8,
            top_k: 100,
            top_p: 0.85,
            seed,
            max_new_tokens: std::num::NonZero::new(cap).unwrap(),
            ..GenerateOptions::default()
        };
        let raw = cb.model.generate_with_voice(text, &cond, opts).unwrap();
        let mut with_old_trim = raw.clone();
        trim_chunk_audio(&mut with_old_trim, sr, text);
        let raw_s = raw.len() as f64 / sr as f64;
        let old_s = with_old_trim.len() as f64 / sr as f64;
        println!("seed={seed}: raw={raw_s:.2}s | OLD_TRIM={old_s:.2}s (cut={:.2}s)", raw_s - old_s);
        if raw_s - old_s >= 0.60 {
            normalize_loudness(&mut with_old_trim);
            let mut clean = raw.clone();
            normalize_loudness(&mut clean);
            let old_path = out_dir.join("amputated_OLD_TRIM.wav");
            let clean_path = out_dir.join("amputated_NO_ISLAND_CUT.wav");
            std::fs::write(&old_path, crate::codec::to_wav_bytes(&with_old_trim, sr as u32)).unwrap();
            std::fs::write(&clean_path, crate::codec::to_wav_bytes(&clean, sr as u32)).unwrap();
            println!(
                "FOUND AMPUTATION on seed={seed}!\n  OLD_TRIM ({old_s:.2}s): {}\n  NO_ISLAND_CUT ({raw_s:.2}s): {}",
                old_path.display(),
                clean_path.display(),
            );
            found = true;
            break;
        }
    }
    assert!(found, "no seed in 1..=15 triggered island cut");
}
