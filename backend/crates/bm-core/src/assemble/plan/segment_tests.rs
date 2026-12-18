use super::*;

#[test]
fn pick_prefers_own_lines_and_picks_something() {
    let seg = |speaker: &str| RenderedSegment {
        speaker: speaker.into(),
        text: "x".into(),
        path: PathBuf::from("x.wav"),
        chapter: 1,
    };
    assert!(pick_rendered(&[], "A").is_none(), "empty pool, no pick");
    let one = vec![seg("A")];
    assert_eq!(pick_rendered(&one, "Z").unwrap().speaker, "A");
    // Deterministic whenever the preferred set has exactly one member.
    let two = vec![seg("A"), seg("B")];
    assert_eq!(pick_rendered(&two, "B").unwrap().speaker, "B");
}

#[test]
fn pick_excluding_skips_the_current_sentence() {
    let seg = |speaker: &str, text: &str| RenderedSegment {
        speaker: speaker.into(),
        text: text.into(),
        path: PathBuf::from("x.wav"),
        chapter: 1,
    };
    let both = vec![seg("A", "one"), seg("A", "two")];
    assert_eq!(
        pick_rendered_excluding(&both, "A", Some("one"))
            .unwrap()
            .text,
        "two"
    );
    assert_eq!(
        pick_rendered_excluding(&both, "A", Some("TWO"))
            .unwrap()
            .text,
        "one"
    );
    let only = vec![seg("A", "one")];
    assert!(pick_rendered_excluding(&only, "A", Some("one")).is_none());
}

#[test]
fn script_line_for_skips_the_current_line() {
    let dir = std::env::temp_dir().join(format!("bmscriptline{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let layout = Layout::new(&dir);
    layout.ensure().unwrap();
    let short = "ngắn";
    let long_a = "Đây là một câu dài đủ để làm mẫu thử giọng cho nhân vật trong truyện.";
    let long_b = "Đây là một câu khác cũng đủ dài để làm mẫu thử giọng cho nhân vật kia.";
    std::fs::write(
        layout.script(1),
        serde_json::json!({"segments": [
            {"speaker": "Kiên", "text": short},
            {"speaker": "Kiên", "text": long_a},
            {"speaker": "Kiên", "text": long_b},
        ]})
        .to_string(),
    )
    .unwrap();
    assert_eq!(script_line_for(&layout, "Kiên", None), Some(long_a.to_string()));
    assert_eq!(
        script_line_for(&layout, "Kiên", Some(long_a)),
        Some(long_b.to_string())
    );
    assert_eq!(script_line_for(&layout, "Nobody", None), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn norm_voice_meets_keys_names_and_wav_tags() {
    // The three surface forms of one clone voice.
    assert_eq!(norm_voice("pham-tuyen"), norm_voice("Phạm Tuyên"));
    assert_eq!(norm_voice("adam"), norm_voice("Adam"));
    assert_eq!(norm_voice("young-female-1"), norm_voice("young-female-1"));
    assert_ne!(norm_voice("minh-duc"), norm_voice("minh-triet"));
}
