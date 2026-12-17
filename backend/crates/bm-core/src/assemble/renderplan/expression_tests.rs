use super::*;

#[test]
fn expression_directives_are_part_of_the_take_key() {
    let plain = take_key("chatterbox", "j-game/unnamed-1", "Go!", 0.9, 0.18, &[]);
    let angry = take_key(
        "chatterbox",
        "j-game/unnamed-1",
        "Go!",
        0.9,
        0.18,
        &["[angry]".to_string()],
    );
    let happy = take_key(
        "chatterbox",
        "j-game/unnamed-1",
        "Go!",
        0.9,
        0.18,
        &["[happy]".to_string()],
    );
    assert_ne!(angry, plain, "a tagged take needs its own file");
    assert_ne!(angry, happy, "different tags are different audio");
    assert_eq!(
        plain,
        take_key("chatterbox", "j-game/unnamed-1", "Go!", 0.9, 0.18, &[]),
        "an empty expression leaves the original key unchanged"
    );
}

#[test]
fn a_stored_take_without_expression_still_loads() {
    let legacy = r#"{
        "chapter": 1,
        "engine": "vieneu",
        "plan_version": 2,
        "cast_hash": "",
        "takes": [{
            "pos": 0,
            "tag": "0000",
            "speaker": "A",
            "voice": "V",
            "voice_key": "v",
            "text": "hi",
            "temperature": 0.8,
            "silence_p": 0.15,
            "take_key": "k",
            "file": "t-k.wav"
        }]
    }"#;
    let plan: RenderPlan = serde_json::from_str(legacy).unwrap();
    assert!(plan.takes[0].expression.is_empty());
}
