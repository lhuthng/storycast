use super::*;
use crate::assemble::Mood;
use crate::voices::consts::ENGINES;

#[test]
fn every_declared_engine_has_one_behavior_and_the_reverse() {
    let declared: Vec<&str> = ENGINES.iter().map(|d| d.name).collect();
    let implemented: Vec<&str> = BEHAVIORS.iter().map(|b| b.declaration().name).collect();
    assert_eq!(declared, implemented);
    for d in ENGINES {
        let profile = behavior(d.name).expect("every declared engine has behavior");
        assert_eq!(profile.declaration().name, d.name);
    }
    assert!(behavior("not-an-engine").is_none());
}

#[test]
fn only_vieneu_speaks_in_speaker_runs() {
    assert!(speaks_runs("vieneu"));
    for engine in ["gemini", "pocket", "chatterbox", "not-an-engine"] {
        assert!(!speaks_runs(engine), "{engine}");
    }
}

#[test]
fn chatterbox_reads_reference_clip_labels_and_the_rest_read_preset_fields() {
    assert_eq!(label_style("chatterbox"), LabelStyle::ReferenceClip);
    for engine in ["vieneu", "gemini", "pocket", "not-an-engine"] {
        assert_eq!(label_style(engine), LabelStyle::PresetFields, "{engine}");
    }
}

#[test]
fn only_chatterbox_pads_short_reference_clips() {
    assert_eq!(ref_clip_floor_secs("chatterbox"), Some(5.2));
    for engine in ["vieneu", "gemini", "pocket", "not-an-engine"] {
        assert_eq!(ref_clip_floor_secs(engine), None, "{engine}");
    }
}

#[test]
fn only_chatterbox_prefers_its_pinned_hf_files() {
    assert!(prefers_hf_source("chatterbox"));
    for engine in ["vieneu", "gemini", "pocket", "not-an-engine"] {
        assert!(!prefers_hf_source(engine), "{engine}");
    }
}

#[test]
fn policy_lookup_comes_from_the_behavior_and_unknown_has_no_policy() {
    assert_eq!(policy_for("vieneu").engine, "vieneu");
    assert_eq!(policy_for("pocket").engine, "pocket");
    assert_eq!(policy_for("chatterbox").engine, "chatterbox");
    assert_eq!(policy_for("gemini").engine, "gemini");
    let unknown = policy_for("not-an-engine");
    assert_eq!(unknown.engine, "not-an-engine");
    assert!(unknown.male.is_empty() && unknown.female.is_empty() && unknown.neutral.is_empty());
}

#[test]
fn only_chatterbox_maps_canonical_mood_to_expression_directives() {
    let moods = [
        Mood::Angry,
        Mood::Panicked,
        Mood::Surprised,
        Mood::Shocked,
        Mood::Sarcastic,
        Mood::Ironic,
        Mood::Smug,
        Mood::Excited,
        Mood::Happy,
        Mood::Grand,
        Mood::Reflective,
        Mood::Whispering,
        Mood::Neutral,
        Mood::Calm,
        Mood::Amused,
        Mood::Sad,
        Mood::Cold,
        Mood::Stern,
        Mood::Urgent,
        Mood::Gossipy,
        Mood::Other("custom".into()),
    ];
    for mood in &moods {
        for engine in ["vieneu", "gemini", "pocket", "not-an-engine"] {
            assert!(expression(engine, mood).is_empty(), "{engine} {mood:?}");
        }
    }
    assert_eq!(expression("chatterbox", &Mood::Angry), &["[angry]"][..]);
    assert_eq!(expression("chatterbox", &Mood::Panicked), &["[fear]"][..]);
    assert_eq!(
        expression("chatterbox", &Mood::Surprised),
        &["[surprised]"][..]
    );
    assert_eq!(
        expression("chatterbox", &Mood::Shocked),
        &["[surprised]"][..]
    );
    assert_eq!(
        expression("chatterbox", &Mood::Sarcastic),
        &["[sarcastic]"][..]
    );
    assert_eq!(
        expression("chatterbox", &Mood::Ironic),
        &["[sarcastic]"][..]
    );
    assert_eq!(expression("chatterbox", &Mood::Smug), &["[sarcastic]"][..]);
    assert_eq!(expression("chatterbox", &Mood::Excited), &["[happy]"][..]);
    assert_eq!(expression("chatterbox", &Mood::Happy), &["[happy]"][..]);
    assert_eq!(expression("chatterbox", &Mood::Grand), &["[dramatic]"][..]);
    assert_eq!(
        expression("chatterbox", &Mood::Reflective),
        &["[narration]"][..]
    );
    assert_eq!(
        expression("chatterbox", &Mood::Whispering),
        &["[whispering]"][..]
    );
    for mood in [
        Mood::Neutral,
        Mood::Calm,
        Mood::Amused,
        Mood::Sad,
        Mood::Cold,
        Mood::Stern,
        Mood::Urgent,
        Mood::Gossipy,
        Mood::Other("custom".into()),
    ] {
        assert!(expression("chatterbox", &mood).is_empty(), "{mood:?}");
    }
}
