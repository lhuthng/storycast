use super::*;

#[test]
fn the_defaults_hold_every_section_with_its_values() {
    let settings = Settings::defaults();
    for section in [
        "book", "language", "models", "context", "digest", "crawl", "casting", "takes", "sound",
        "features", "budget", "storage", "mix", "range", "bindings",
    ] {
        assert!(settings.get(section).is_some(), "no section {section}");
    }
    assert_eq!(
        settings.get("digest.progress_chapters"),
        Some(&serde_json::json!(10))
    );
    assert_eq!(
        settings.get("digest.part_chars"),
        Some(&serde_json::json!("auto"))
    );
    assert_eq!(
        settings.get("casting.anonymous.mode"),
        Some(&serde_json::json!("combo"))
    );
    assert_eq!(
        settings.get("casting.anonymous.voices_per_profile"),
        Some(&serde_json::json!(2))
    );
    assert_eq!(
        settings.get("casting.anonymous.back_render"),
        Some(&serde_json::json!(false))
    );
    assert_eq!(
        settings.get("features.judge"),
        Some(&serde_json::json!(false))
    );
    assert_eq!(
        settings.get("sound.variety_window"),
        Some(&serde_json::json!(3))
    );
    assert_eq!(
        settings.get("crawl.max_ahead"),
        Some(&serde_json::json!(5))
    );
    assert_eq!(
        settings.get("budget.asks").unwrap()[3],
        serde_json::json!({ "step": "digest.bible", "asks": 2 })
    );
    assert_eq!(
        settings.get("language.source"),
        Some(&serde_json::json!("auto"))
    );
    assert_eq!(
        settings.get("mix"),
        Some(&serde_json::json!({
            "levels": { "speech": 1.0, "bed": 0.5, "hit": 1.6, "music": 0.06 },
            "pauses": {
                "line_gap_s": 0.3,
                "before": { "bed": 1.5, "hit": 0.0, "music": 0.0 },
                "max_before_s": { "bed": 5.0, "hit": 3.0, "music": 0.0 },
                "max_beats_per_chapter": 8
            },
            "speed": 1.0,
            "loudness": -16,
            "peak_db": -1.5,
            "fades": {
                "voice_s": 0.1,
                "bed_in_s": 0.3, "bed_out_s": 0.3, "bed_end_s": 3.0,
                "music_in_s": 3.0, "music_out_s": 3.0, "music_xfade_s": 2.0,
                "hit_s": 0.015, "hit_stop_s": 3.0, "hit_tail_s": 0.25,
                "loop_xfade_s": 0.25, "oneshot_out_s": 0.4
            },
            "duck": { "threshold": 0.02, "ratio": 6.0, "attack_ms": 20, "release_ms": 400, "head_key": 0.0 },
            "music": { "pause_gain": 1.15, "ramp_s": 0.6 },
            "tail_gain": 0.1,
            "output": { "format": "mp3", "bitrate": "48k", "sample_rate": 48000, "channels": 1 }
        }))
    );
    assert_eq!(settings.get("digest.nothing"), None);
    assert_eq!(settings.get("digest.progress_chapters.deeper"), None);
}

#[test]
fn set_creates_the_path_and_says_whether_it_changed() {
    let mut settings = Settings::defaults();
    assert!(settings
        .set("digest.progress_chapters", serde_json::json!(5))
        .unwrap());
    assert!(!settings
        .set("digest.progress_chapters", serde_json::json!(5))
        .unwrap());
    assert!(settings
        .set("a.brand.new.path", serde_json::json!(1))
        .unwrap());
    assert_eq!(
        settings.get("a.brand.new.path"),
        Some(&serde_json::json!(1))
    );
    assert!(!settings
        .set("a.brand.new.path", serde_json::json!(1))
        .unwrap());
    assert!(settings
        .set("a.brand.new.path", serde_json::json!(2))
        .unwrap());
    assert_eq!(
        settings.get("a.brand.new.path"),
        Some(&serde_json::json!(2))
    );
}

#[test]
fn set_refuses_an_empty_step_and_a_path_through_a_leaf() {
    let mut settings = Settings::defaults();
    assert!(settings.set("a..b", serde_json::json!(1)).is_err());
    assert!(settings.set("", serde_json::json!(1)).is_err());
    settings.set("x", serde_json::json!(1)).unwrap();
    assert!(settings.set("x.y", serde_json::json!(2)).is_err());
}

#[test]
fn unknown_keys_are_kept() {
    let mut settings = Settings::from_json(
        serde_json::json!({ "digest": { "progress_chapters": 5 }, "future": {"thing": true} }),
    )
    .unwrap();
    assert!(settings
        .set("digest.progress_chapters", serde_json::json!(6))
        .unwrap());
    assert_eq!(settings.get("future.thing"), Some(&serde_json::json!(true)));
    assert!(Settings::from_json(serde_json::json!([1])).is_err());
}
