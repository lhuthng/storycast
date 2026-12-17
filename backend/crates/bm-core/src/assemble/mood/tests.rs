use super::*;
use serde_json::json;

#[test]
fn mood_parse_normalizes_and_the_hottest_line_wins() {
    assert_eq!(Mood::parse("lazy calm").take_mood(), "lazy");
    assert_eq!(Mood::parse("sarcastic").take_mood(), "amused");
    assert_eq!(Mood::parse("descriptive, flat").take_mood(), "neutral");
    assert_eq!(Mood::parse("").take_mood(), "neutral");

    let segs = vec![
        json!({"speaker": "A", "text": "x", "mood": "calm"}),
        json!({"speaker": "A", "text": "y", "mood": "urgent"}),
    ];
    let delivery = Delivery::for_segments(&segs, &[0, 1]);
    assert_eq!(
        delivery.temperature(),
        take_for_mood("urgent").0,
        "hottest mood must win"
    );
}

#[test]
fn canonical_mood_preserves_expression_distinctions() {
    assert_eq!(Mood::parse("sarcastic"), Mood::Sarcastic);
    assert_eq!(Mood::parse("amused"), Mood::Amused);
    assert_eq!(Mood::parse("grand"), Mood::Grand);
    assert_eq!(Mood::parse("excited"), Mood::Excited);
    assert_eq!(Mood::parse("happy"), Mood::Happy);
    assert_eq!(Mood::parse("reflective"), Mood::Reflective);
    assert_eq!(Mood::parse("calm"), Mood::Calm);
    assert_eq!(Mood::parse("panicked"), Mood::Panicked);
    assert_eq!(Mood::parse("fear"), Mood::Panicked);
    assert_eq!(Mood::parse("whispering"), Mood::Whispering);
    assert_eq!(Mood::parse("lazy calm"), Mood::Other("lazy".to_string()));
    assert_eq!(Mood::parse(""), Mood::Neutral);

    assert_eq!(Mood::Sarcastic.take_mood(), "amused");
    assert_eq!(Mood::Grand.take_mood(), "excited");
    assert_eq!(Mood::Happy.take_mood(), "excited");
    assert_eq!(Mood::Reflective.take_mood(), "calm");
    assert_eq!(Mood::Stern.take_mood(), "cold");
    assert_eq!(Mood::Other("lazy".into()).take_mood(), "lazy");
}

#[test]
fn delivery_resolves_sampling_from_the_take_cluster() {
    let delivery = Delivery::for_mood("sarcastic");
    assert_eq!(delivery.mood(), &Mood::Sarcastic);
    assert_eq!(delivery.take_mood(), "amused");
    assert_eq!(
        (delivery.temperature(), delivery.silence_p()),
        take_for_mood("amused")
    );

    let segs = vec![
        json!({"speaker": "A", "text": "x", "mood": "calm"}),
        json!({"speaker": "A", "text": "y", "mood": "urgent"}),
    ];
    let run = Delivery::for_segments(&segs, &[0, 1]);
    assert_eq!(run.mood(), &Mood::Urgent);
    assert_eq!(run.temperature(), take_for_mood("urgent").0);
}

/// **The regression this table's range once caused.** Every temperature here
#[test]
fn every_mood_temperature_is_speakable_by_every_declared_engine() {
    use crate::voices::{clamp_temperature, ENGINES};
    for (mood, wanted, _) in MOOD_TAKE {
        assert!(
            wanted >= 0.70,
            "the table moved: {mood} is {wanted}, and the pocket measurement was \
             taken against this range — re-measure before widening the ceiling"
        );
    }
    for engine in ENGINES {
        let capped = clamp_temperature(engine.name, take_for_mood("urgent").0);
        if engine.name == "pocket" {
            assert_eq!(capped, 0.0, "pocket cannot take the table's range at all");
        } else {
            assert_eq!(
                capped,
                take_for_mood("urgent").0,
                "{} took the table as written",
                engine.name
            );
        }
    }
    // And the unknown engine is not the broken one: no ceiling, the way every
    assert_eq!(clamp_temperature("whoever", 0.9), 0.9);
}
