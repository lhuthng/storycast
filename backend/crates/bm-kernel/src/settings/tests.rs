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
        settings.get("budget.asks").unwrap()[3],
        serde_json::json!({ "step": "digest.bible", "asks": 2 })
    );
    assert_eq!(
        settings.get("language.source"),
        Some(&serde_json::json!("auto"))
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
