use super::*;
use crate::testkit::Rig;

#[test]
fn an_engine_loads_its_voices_and_the_registry_key_changes_with_them() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str], &[&str])] = &[
        ("narrator", &["narrator"], &[]),
        ("young", &["woman", "young"], &[]),
        ("adult", &["man", "adult"], &[]),
    ];
    rig.engine("http://127.0.0.1:9/tts", voices);
    let (_, pool) = rig.open();
    let engine = pool.engine().expect("an engine is bound");
    assert_eq!(engine.name, "tts");
    assert_eq!(
        engine
            .voices
            .iter()
            .map(|v| v.id.as_str())
            .collect::<Vec<_>>(),
        ["adult", "narrator", "young"]
    );
    let key = pool.engine_key().unwrap();
    let voice = voice_key("young", &key);
    assert_ne!(voice, voice_key("adult", &key));

    let voices2: &[(&str, &[&str], &[&str])] = &[
        ("narrator", &["narrator"], &[]),
        ("young", &["woman", "young"], &[]),
        ("adult", &["man", "adult"], &[]),
        ("elder", &["man", "adult", "old"], &[]),
    ];
    rig.engine("http://127.0.0.1:9/tts", voices2);
    let (_, pool2) = rig.open();
    assert_ne!(key, pool2.engine_key().unwrap());
    assert_ne!(voice, voice_key("young", &pool2.engine_key().unwrap()));
}

#[test]
fn the_match_drops_negative_tags_takes_the_most_overlap_and_is_stable() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str], &[&str])] = &[
        ("a-woman", &["woman"], &[]),
        ("b-young", &["woman", "young", "soft"], &[]),
        ("c-young", &["woman", "young", "loud"], &[]),
        ("d-old", &["woman", "young", "old"], &["young"]),
    ];
    rig.engine("http://127.0.0.1:9/tts", voices);
    let (_, pool) = rig.open();
    let engine = pool.engine().unwrap();
    let tags = ["woman".to_owned(), "young".to_owned()];
    let first = engine.pick("en", &tags, &[], 42).unwrap();
    let again = engine.pick("en", &tags, &[], 42).unwrap();
    assert_eq!(first.id, again.id);
    assert!(matches!(first.id.as_str(), "b-young" | "c-young"));
    assert_eq!(
        engine
            .pick("en", &tags, &["soft".to_owned()], 42)
            .unwrap()
            .id,
        "c-young"
    );
    assert_eq!(
        engine.pick("en", &[], &[], 7).unwrap().id,
        engine.pick("en", &[], &[], 7).unwrap().id
    );
    assert!(engine.pick("vi", &tags, &[], 42).is_none());
}
