use super::*;
use crate::testkit::Rig;

const CLIP: &[u8] = b"clip-bytes";

#[test]
fn an_engine_loads_its_voices_and_the_registry_key_changes_with_them() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str])] = &[
        ("narrator", &["narrator"]),
        ("young", &["female", "young"]),
        ("adult", &["male", "adult"]),
    ];
    rig.engine(voices);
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

    let voices2: &[(&str, &[&str])] = &[
        ("narrator", &["narrator"]),
        ("young", &["female", "young"]),
        ("adult", &["male", "adult"]),
        ("elder", &["male", "adult", "old"]),
    ];
    rig.engine(voices2);
    let (_, pool2) = rig.open();
    assert_ne!(key, pool2.engine_key().unwrap());
    assert_ne!(voice, voice_key("young", &pool2.engine_key().unwrap()));
}

#[test]
fn an_engine_is_loaded_from_the_manifest_on_disk() {
    let rig = Rig::new();
    rig.engine(&[("narrator", &["narrator"])]);
    let library = rig.root.path().join("library");
    let (_, chain) = crate::runner::schedule::open(rig.root.path(), &library, "mybook").unwrap();
    assert!(!chain.has_fixtures());
    let engine = chain.engine().expect("an engine is bound");
    assert_eq!(engine.name, "tts");
    assert_eq!(engine.voices.len(), 1);
}

#[test]
fn a_voice_pack_adds_only_the_voices_the_engine_accepts() {
    let rig = Rig::new();
    rig.engine_accepts(&[("narrator", &["narrator"])], true, false);
    let hash = crate::keys::sha256(CLIP);
    let dir = rig.voice_pack(
        "vi",
        &format!(
            r#"return {{
  name = "vi",
  language = "vi-VN",
  voices = {{
    {{ id = "linh", tags = {{ "female", "young" }}, clips = {{ {{ hash = "{hash}", format = "wav", text = "Xin chao" }} }} }},
    {{ id = "designed", tags = {{ "female" }}, prompt = "A calm voice." }},
  }},
}}
"#
        ),
    );
    let created = std::fs::create_dir_all(dir.join("clips"));
    assert!(created.is_ok());
    std::fs::write(dir.join("clips").join(hash.to_string()), CLIP).unwrap();
    rig.setting("casting.voice_packs", serde_json::json!(["vi"]));
    let (_, pool) = rig.open();
    let engine = pool.engine().unwrap();
    let ids: Vec<&str> = engine.voices.iter().map(|v| v.id.as_str()).collect();
    assert_eq!(ids, ["linh", "narrator"]);
    let voice = engine.voice("linh").unwrap();
    assert_eq!(voice.languages, ["vi-VN"]);
    assert_eq!(voice.tags, ["female", "young"]);
    assert!(engine.voice_state("narrator").unwrap().is_none());
    let state = engine.voice_state("linh").unwrap().unwrap();
    assert_eq!(state["id"], "prepared");
    let requests = rig.engine_requests();
    let prepare = requests
        .iter()
        .find(|request| request["op"] == "prepare")
        .expect("a prepare request");
    assert_eq!(prepare["voice"], "linh");
    assert_eq!(
        prepare["material"]["clips"][0]["audio"],
        base64::engine::general_purpose::STANDARD.encode(CLIP)
    );
    assert_eq!(prepare["material"]["clips"][0]["text"], "Xin chao");

    rig.engine_accepts(&[("narrator", &["narrator"])], false, true);
    let (_, pool) = rig.open();
    let ids: Vec<&str> = pool
        .engine()
        .unwrap()
        .voices
        .iter()
        .map(|v| v.id.as_str())
        .collect();
    assert_eq!(ids, ["designed", "narrator"]);
}

#[test]
fn the_match_drops_avoided_tags_takes_the_most_overlap_and_is_stable() {
    let rig = Rig::new();
    let voices: &[(&str, &[&str])] = &[
        ("a-female", &["female"]),
        ("b-young", &["female", "young", "soft"]),
        ("c-young", &["female", "young", "loud"]),
        ("d-old", &["female", "young", "old"]),
    ];
    rig.engine(voices);
    let (_, pool) = rig.open();
    let engine = pool.engine().unwrap();
    let tags = ["female".to_owned(), "young".to_owned()];
    let first = engine.pick("en", &tags, &[], 42).unwrap();
    let again = engine.pick("en", &tags, &[], 42).unwrap();
    assert_eq!(first.id, again.id);
    assert!(matches!(first.id.as_str(), "b-young" | "c-young" | "d-old"));
    let picked = engine
        .pick("en", &tags, &["soft".to_owned()], 42)
        .unwrap()
        .id
        .clone();
    assert!(matches!(picked.as_str(), "c-young" | "d-old"), "{picked}");
    assert_eq!(
        engine.pick("en", &[], &[], 7).unwrap().id,
        engine.pick("en", &[], &[], 7).unwrap().id
    );
    assert!(engine.pick("vi", &tags, &[], 42).is_none());
}
