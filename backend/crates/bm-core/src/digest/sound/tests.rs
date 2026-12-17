use super::*;
use crate::audio_pool::{ClipPool, Sound};
use crate::digest::TagAliases;

/// A pooled sound, with only the fields the sound pass reads set.
fn sound(looped: bool, tags: &[&str]) -> Sound {
    Sound {
        id: None,
        tags: tags.iter().map(|t| t.to_string()).collect(),
        files: vec!["injects/x.mp3".into()],
        looped,
        dur_s: Some(0.5),
        mode: Some("overlap".into()),
        hold: None,
        level: None,
    }
}

fn vocab() -> Vocabulary {
    let injects: ClipPool = [
        ("page-turn", sound(false, &["paper", "book"])),
        ("food-prep", sound(true, &["kitchen", "prep"])),
        ("cooking", sound(true, &["kitchen", "food"])),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    Vocabulary {
        palette: vec!["quiet".into(), "battle".into(), "none".into()],
        effects: vec!["paper".into()],
        injects,
        aliases: TagAliases::default(),
        thought_stinger: None,
        sound_cues: Vec::new(),
        engine: "vieneu".into(),
    }
}

fn staged(id: &str, text: &str) -> Value {
    json!({"source_id": id, "speaker": "Narrator", "text": text})
}

const CHAPTER: &str =
    "Nàng lau mồ hôi trên trán, siết chặt cuốn võ thư trong tay, như nhặt được báu vật.";

#[test]
fn a_sound_answer_lands_its_fields_and_lifts_the_seam() {
    let segments = vec![
        staged(
            "e0001",
            "Nàng lau mồ hôi trên trán, siết chặt cuốn võ thư trong tay",
        ),
        staged("e0002", ", như nhặt được báu vật."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "study-room-day", "music": "quiet", "sound_after": "page-turn"},
        {"id": 2}
    ]})
    .to_string();
    let got = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).expect("a valid answer");
    // The seam the answer marked became its own sound item, between the lines.
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0]["scene"], json!("study-room-day"));
    assert_eq!(got[0]["music"], json!("quiet"));
    assert_eq!(got[1], json!({"sound": "page-turn"}));
    assert_eq!(got[2]["music"], json!("quiet"), "carried to the next line");
}

#[test]
fn music_and_scene_carry_until_they_change() {
    let segments = vec![
        staged("e0001", "Một."),
        staged("e0002", "Hai."),
        staged("e0003", "Ba."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "hall-night", "music": "quiet"},
        {"id": 2},
        {"id": 3, "music": "battle"}
    ]})
    .to_string();
    let got = parse_sound_script(&answer, &segments, "Một. Hai. Ba.", &vocab()).expect("valid");
    assert_eq!(got[0]["music"], json!("quiet"));
    assert_eq!(got[1]["music"], json!("quiet"), "omitted music carries");
    assert_eq!(
        got[1]["scene"],
        json!("hall-night"),
        "omitted scene carries"
    );
    assert_eq!(got[2]["music"], json!("battle"), "stated music replaces");
}

#[test]
fn a_split_places_a_sound_inside_the_line() {
    let segments = vec![staged("e0001", "Ta rút kiếm, chém thẳng.")];
    let answer = json!({"segments": [
        {"id": 1, "text": "Ta rút kiếm,", "scene": "hall-night", "music": "battle", "sound_after": "page-turn"},
        {"id": 1, "text": "chém thẳng."}
    ]})
    .to_string();
    let got = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).expect("a valid split");
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0]["text"], json!("Ta rút kiếm,"));
    assert_eq!(got[1], json!({"sound": "page-turn"}));
    assert_eq!(got[2]["text"], json!("chém thẳng."));
    assert_eq!(
        got[2]["source_id"],
        json!("e0001"),
        "a split keeps the source"
    );
}

#[test]
fn a_music_hole_is_refused_then_filled_by_the_drift_fallback() {
    let segments = vec![
        staged("e0001", "Một."),
        staged("e0002", "Hai."),
        staged("e0003", "Ba."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "hall-night", "music": "none"},
        {"id": 2, "music": "quiet"},
        {"id": 3, "music": "quiet"}
    ]})
    .to_string();
    let err = parse_sound_script(&answer, &segments, "Một. Hai. Ba.", &vocab()).unwrap_err();
    assert!(err.contains("line 1") && err.contains("silence"), "{err}");
    let got = trim_open_beds(&answer, &segments, "Một. Hai. Ba.", &vocab(), &err)
        .expect("the hole settles");
    assert!(got.iter().all(|s| s["music"] == json!("quiet")), "{got:?}");
}

#[test]
fn a_music_token_outside_the_palette_is_refused() {
    let segments = vec![staged("e0001", "Một.")];
    let answer = json!({"segments": [
        {"id": 1, "music": "epic"}
    ]})
    .to_string();
    let err = parse_sound_script(&answer, &segments, "Một.", &vocab()).unwrap_err();
    assert!(err.contains("not in the palette"), "{err}");
}

#[test]
fn a_sound_answer_without_scene_or_music_is_refused() {
    let segments = vec![staged("e0001", "Một.")];
    let answer = json!({"segments": [{"id": 1}]}).to_string();
    let err = parse_sound_script(&answer, &segments, "Một.", &vocab()).unwrap_err();
    assert!(
        err.contains("line 1") && err.contains("scene") && err.contains("music"),
        "{err}"
    );
    let answer = json!({"segments": [{"id": 1, "music": "quiet"}]}).to_string();
    let err = parse_sound_script(&answer, &segments, "Một.", &vocab()).unwrap_err();
    assert!(
        err.contains("line 1") && err.contains("scene") && !err.contains("no `music`"),
        "{err}"
    );
    let answer = json!({"segments": [{"id": 1, "scene": "hall-night"}]}).to_string();
    let err = parse_sound_script(&answer, &segments, "Một.", &vocab()).unwrap_err();
    assert!(err.contains("line 1") && err.contains("music"), "{err}");
}

#[test]
fn a_combo_seam_lifts_every_name_in_order() {
    let segments = vec![
        staged("e0001", "Hai người liền đi đến phòng bếp."),
        staged("e0002", "Rồi họ đi ra."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "food-prep,page-turn"},
        {"id": 2, "stop_after": "food-prep,page-turn"}
    ]})
    .to_string();
    let got = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).expect("a combo");
    // Two sounds at the first seam, two stops at the second, all in order.
    assert_eq!(got.len(), 6, "{got:?}");
    assert_eq!(got[1], json!({"sound": "food-prep"}));
    assert_eq!(got[2], json!({"sound": "page-turn"}));
    assert_eq!(got[3]["text"], json!("Rồi họ đi ra."));
    assert_eq!(got[4], json!({"stop": "food-prep"}));
    assert_eq!(got[5], json!({"stop": "page-turn"}));
}

#[test]
fn a_combo_seam_accepts_the_array_form() {
    let segments = vec![
        staged("e0001", "Hai người liền đi đến phòng bếp."),
        staged("e0002", "Rồi họ đi ra."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": ["food-prep", "page-turn"]},
        {"id": 2, "stop_after": ["food-prep", "page-turn"]}
    ]})
    .to_string();
    let got = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).expect("a combo");
    assert_eq!(got.len(), 6, "{got:?}");
    assert_eq!(got[1], json!({"sound": "food-prep"}));
    assert_eq!(got[2], json!({"sound": "page-turn"}));
    assert_eq!(got[4], json!({"stop": "food-prep"}));
    assert_eq!(got[5], json!({"stop": "page-turn"}));
}

/// "Nothing fires" written as a `null` is the same decision an omitted field
/// is, and the field comes off the line either way.
/// A `tags:` seam leaves the choice to the pool: the item the script carries is
/// the query, and every clip answering it is one the pool may draw.
#[test]
fn a_tag_query_seam_lifts_as_a_query() {
    let segments = vec![
        staged("e0001", "Hai người liền đi đến phòng bếp."),
        staged("e0002", "Rồi họ đi ra ngoài."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "tags:kitchen"},
        {"id": 2, "stop_after": "tags:kitchen"}
    ]})
    .to_string();
    let got = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).expect("a tag query");
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(got[1], json!({"sound_tags": ["kitchen"]}));
    assert_eq!(got[3], json!({"stop_tags": ["kitchen"]}));
    // A bed the pool chose is still a bed: one nobody stops is refused, and the
    // query opens every looped clip it can draw.
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "tags:kitchen"},
        {"id": 2}
    ]})
    .to_string();
    let err = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).unwrap_err();
    assert!(err.contains("stops dead"), "{err}");
    // A query no clip in this pool answers is refused before the script is
    // written, the same way an unknown name is.
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "tags:thunder"},
        {"id": 2}
    ]})
    .to_string();
    let err = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).unwrap_err();
    assert!(err.contains("thunder"), "{err}");
}

#[test]
fn a_null_seam_field_fires_nothing() {
    let segments = vec![
        staged("e0001", "Hai người liền đi đến phòng bếp."),
        staged("e0002", "Rồi họ đi ra ngoài."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "study-room-day", "music": "quiet", "sound_after": "page-turn", "stop_after": null},
        {"id": 2, "sound_after": null, "stop_after": null}
    ]})
    .to_string();
    let got =
        parse_sound_script(&answer, &segments, CHAPTER, &vocab()).expect("null is an absence");
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[1], json!({"sound": "page-turn"}));
    assert!(
        got[2].get("sound_after").is_none() && got[2].get("stop_after").is_none(),
        "{:?}",
        got[2]
    );
}

#[test]
fn a_blank_sound_field_is_still_refused_by_name() {
    let segments = vec![staged("e0001", "Một.")];
    let answer = json!({"segments": [
        {"id": 1, "sound_after": "  "}
    ]})
    .to_string();
    let err = parse_sound_script(&answer, &segments, "Một.", &vocab()).unwrap_err();
    assert!(err.contains("sound_after") && err.contains("omit"), "{err}");
}

#[test]
fn a_bed_opened_and_never_stopped_is_refused() {
    let segments = vec![staged("e0001", "Hai người đi đến phòng bếp.")];
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "food-prep"}
    ]})
    .to_string();
    let err = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).unwrap_err();
    assert!(
        err.contains("food-prep") && err.contains("stops dead"),
        "{err}"
    );
}

#[test]
fn a_missing_line_is_refused_by_name() {
    let segments = vec![staged("e0001", "Một."), staged("e0002", "Hai.")];
    let answer = json!({"segments": [
        {"id": 1}
    ]})
    .to_string();
    let err = parse_sound_script(&answer, &segments, "Một. Hai.", &vocab()).unwrap_err();
    assert!(err.contains("line 2") && err.contains("missing"), "{err}");
}

#[test]
fn the_sound_prompt_renders_the_vocabularies_and_the_lines() {
    let dir = std::env::temp_dir().join("bm-sound-prompt");
    let _ = std::fs::remove_dir_all(&dir);
    crate::profile::install_fixture(&dir).expect("fixture profile");
    let layout = Layout::new(&dir);
    let context = json!({"atmosphere": "A grey morning."});
    let segments = vec![staged("e0001", "Hắn đứng đợi.")];
    let prompt = build_sound_prompt(&layout, &context, &segments).unwrap();
    assert!(prompt.contains("---SOUND OUTPUT CONTRACT---"));
    assert!(prompt.contains("A grey morning."));
    assert!(prompt.contains("Hắn đứng đợi."));
    assert!(prompt.contains("quiet"), "the music palette reaches it");
    // The rules are the adapter's own: the fixture is the vi spelling, so its
    assert!(
        prompt.contains("máu văng"),
        "the adapter's own sweep reaches the sound prompt"
    );
}

/// The rules live in `prompts/sound.txt`, not in Rust: a template that says so
#[test]
fn the_sound_rules_come_from_the_adapter_template() {
    let dir = std::env::temp_dir().join("bm-sound-template");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prompts")).unwrap();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("prompts/sound.txt"),
        "MARKER-RULE {atmosphere}|{music_palette}|{scene_words}|{effect_tags}|{inject_sounds}|{staged_lines}",
    )
    .unwrap();
    std::fs::write(
        dir.join("assets/scene-map.json"),
        r#"{"rules": [{"match": ["palace"], "effect": [], "level": 0.0}],
            "music_palette": {"quiet": {"tags": ["soft"], "note": "low"}}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("assets/effect-pool.json"),
        r#"{"night": {"tags": ["night"], "files": ["effects/night-1.mp3"]}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("assets/inject-pool.json"),
        r#"{"coin": {"tags": ["coin"], "files": ["injects/coin-1.mp3"], "looped": false, "dur_s": 0.6}}"#,
    )
    .unwrap();
    let layout = Layout::new(&dir);
    let segments = vec![staged("e0001", "Hắn đứng đợi.")];
    let prompt = build_sound_prompt(&layout, &json!({}), &segments).unwrap();
    assert!(prompt.contains("MARKER-RULE"), "{prompt}");
    assert!(
        prompt.contains("(not stated)"),
        "an empty atmosphere is named, not left blank: {prompt}"
    );
    for ph in [
        "{atmosphere}",
        "{music_palette}",
        "{scene_words}",
        "{effect_tags}",
        "{inject_sounds}",
        "{staged_lines}",
    ] {
        assert!(!prompt.contains(ph), "placeholder leaked: {ph}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_drifted_query_complaint_names_the_seam_it_opened() {
    let segments = vec![
        staged("e0001", "Hai người liền đi đến phòng bếp."),
        staged("e0002", "Rồi họ đi ra ngoài."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "tags:kitchen"},
        {"id": 2}
    ]})
    .to_string();
    let err = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).unwrap_err();
    assert!(
        err.contains("tags:kitchen")
            && err.contains("line 1")
            && err.contains("food-prep")
            && err.contains("cooking")
            && err.contains("stops dead"),
        "{err}"
    );
}

#[test]
fn the_drifted_seam_is_trimmed_and_the_rest_kept() {
    let segments = vec![
        staged("e0001", "Hai người liền đi đến phòng bếp."),
        staged("e0002", "Rồi họ đi ra ngoài."),
    ];
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "tags:kitchen"},
        {"id": 2, "sound_after": "page-turn"}
    ]})
    .to_string();
    let got = trim_open_beds(&answer, &segments, CHAPTER, &vocab(), "the old refusal")
        .expect("the drift trims");
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[2], json!({"sound": "page-turn"}));

    // A named bed that drifts trims the same way: the opening goes, the line
    // stays.
    let answer = json!({"segments": [
        {"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "food-prep"},
        {"id": 2}
    ]})
    .to_string();
    assert!(parse_sound_script(&answer, &segments, CHAPTER, &vocab()).is_err());
    let got = trim_open_beds(&answer, &segments, CHAPTER, &vocab(), "the old refusal")
        .expect("the named drift trims");
    assert_eq!(got.len(), 2, "{got:?}");
}

#[test]
fn a_trim_that_breaks_the_next_gate_is_refused() {
    let segments = (1..=20)
        .map(|i| staged(&format!("e{i:04}"), &format!("Dòng {i}.")))
        .collect::<Vec<_>>();
    let mut entries = (1..=20).map(|i| json!({"id": i})).collect::<Vec<_>>();
    entries[0] = json!({"id": 1, "scene": "kitchen-day", "music": "quiet", "sound_after": "cooking"});
    entries[1] = json!({"id": 2, "sound_after": "food-prep"});
    entries[19] = json!({"id": 20, "stop_after": "food-prep"});
    let answer = json!({ "segments": entries }).to_string();
    // The unclosed bed decides the first refusal.
    let err = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).unwrap_err();
    assert!(err.contains("cooking"), "{err}");
    // The trim lifts that opening, and the next gate still gets its say: the
    // food-prep bed now runs 18 of 20 lines, past the 4-line cap.
    let err = trim_open_beds(&answer, &segments, CHAPTER, &vocab(), "the old refusal").unwrap_err();
    assert!(err.contains("cap"), "{err}");
}

#[test]
fn an_overlong_bed_that_drifts_is_closed_at_the_cap() {
    // ch958's shape: the bed opens at line 2 and stops at line 20, so the
    // overlong gate refuses the same answer every try. The trim closes it at
    // the cap instead of deleting the chapter's only sound.
    let segments = (1..=20)
        .map(|i| staged(&format!("e{i:04}"), &format!("Dòng {i}.")))
        .collect::<Vec<_>>();
    let mut entries = (1..=20).map(|i| json!({"id": i})).collect::<Vec<_>>();
    entries[0] = json!({"id": 1, "scene": "kitchen-day", "music": "quiet"});
    entries[1] = json!({"id": 2, "sound_after": "food-prep"});
    entries[19] = json!({"id": 20, "stop_after": "food-prep"});
    let answer = json!({ "segments": entries }).to_string();
    let err = parse_sound_script(&answer, &segments, CHAPTER, &vocab()).unwrap_err();
    assert!(err.contains("cap"), "{err}");
    // The repair keeps the design and closes it at the cap: the stop lands
    // after speech line 2 + 4, and the remaining gates accept what is left.
    let got = trim_open_beds(&answer, &segments, CHAPTER, &vocab(), &err).expect("the drift caps");
    assert_eq!(got.len(), 22, "{got:?}");
    assert_eq!(got[2], json!({"sound": "food-prep"}));
    assert_eq!(got[7], json!({"stop": "food-prep"}));
}

#[test]
fn a_refusal_no_repair_fits_is_named_in_the_trim_error() {
    // A chapter that keeps answering with no sound at all: nothing the trim
    // can take out, so the error says what actually refused.
    let segments = vec![staged("e0001", CHAPTER)];
    let answer = json!({"segments": [{"id": 1, "scene": "study-room-day", "music": "quiet"}]}).to_string();
    let vocab = Vocabulary {
        sound_cues: vec!["võ thư".into()],
        ..vocab()
    };
    let err = parse_sound_script(&answer, &segments, CHAPTER, &vocab).unwrap_err();
    assert!(err.contains("places none"), "{err}");
    let why = trim_open_beds(&answer, &segments, CHAPTER, &vocab, &err).unwrap_err();
    assert!(
        why.contains("no drift repair fits") && why.contains("places none"),
        "{why}"
    );
}
