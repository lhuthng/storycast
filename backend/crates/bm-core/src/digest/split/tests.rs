use super::*;
use serde_json::json;

#[test]
fn a_long_line_splits_at_sentence_bounds_with_its_fields() {
    let sentence = "The quick brown fox jumps over the lazy dog near the river.";
    let text = (1..=7)
        .map(|i| format!("Sentence {i}: {sentence}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(text.chars().count() > MAX_LINE_CHARS);
    let mut data = json!({"segments": [{
        "source_id": "e0001", "speaker": "Narrator", "mood": "calm", "text": text
    }]});
    let splits = split_long_segments(&mut data, MAX_LINE_CHARS);
    let parts = data["segments"].as_array().unwrap();
    assert_eq!(parts.len(), splits + 1);
    assert!(parts.len() >= 2, "{parts:?}");
    for part in parts {
        let part_text = part["text"].as_str().unwrap();
        assert!(part_text.chars().count() <= MAX_LINE_CHARS, "{part_text:?}");
        assert_eq!(part["source_id"], json!("e0001"));
        assert_eq!(part["speaker"], json!("Narrator"));
        assert_eq!(part["mood"], json!("calm"));
    }
    let joined = parts
        .iter()
        .map(|p| p["text"].as_str().unwrap())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(joined, text);
}

#[test]
fn a_long_single_sentence_splits_between_words() {
    let text = vec!["word"; 100].join(" ");
    let mut data = json!({"segments": [{"source_id": "e0001", "text": text}]});
    let splits = split_long_segments(&mut data, MAX_LINE_CHARS);
    let parts = data["segments"].as_array().unwrap();
    assert_eq!(splits, parts.len() - 1);
    assert!(parts.len() >= 2, "{parts:?}");
    for part in parts {
        let part_text = part["text"].as_str().unwrap();
        assert!(part_text.chars().count() <= MAX_LINE_CHARS);
        assert!(part_text.split_whitespace().all(|w| w == "word"));
    }
    let joined = parts
        .iter()
        .map(|p| p["text"].as_str().unwrap())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(joined, text);
}

#[test]
fn short_lines_and_sound_items_are_untouched() {
    let long = vec!["word"; 100].join(" ");
    let mut data = json!({"segments": [
        {"source_id": "e0001", "text": "Một câu ngắn."},
        {"source_id": "e0002", "text": long},
        {"sound": "door-knock"}
    ]});
    assert_eq!(split_long_segments(&mut data, MAX_LINE_CHARS), 1);
    let parts = data["segments"].as_array().unwrap();
    assert_eq!(parts[0]["text"], json!("Một câu ngắn."));
    assert_eq!(parts[0]["source_id"], json!("e0001"));
    assert_eq!(parts[1]["source_id"], json!("e0002"));
    assert_eq!(parts.last().unwrap(), &json!({"sound": "door-knock"}));
}

#[test]
fn a_nonverbal_declaration_stays_on_the_part_that_contains_its_words() {
    let text = format!("{} Thud! {}", "First sentence here. ".repeat(14).trim(), "Last bit.");
    assert!(text.chars().count() > MAX_LINE_CHARS);
    let mut data = json!({"segments": [{
        "source_id": "e0001", "speaker": "Hiyuki", "kind": "thought", "text": text,
        "nonverbal": {"key": "sigh", "replaces": "Thud!"}
    }]});
    split_long_segments(&mut data, MAX_LINE_CHARS);
    let parts = data["segments"].as_array().unwrap();
    assert!(parts.len() >= 2, "{parts:?}");
    let with_sound: Vec<_> = parts
        .iter()
        .filter(|p| p.get("nonverbal").is_some())
        .collect();
    assert_eq!(with_sound.len(), 1, "{parts:?}");
    assert!(with_sound[0]["text"].as_str().unwrap().contains("Thud!"));
    assert!(parts
        .iter()
        .filter(|p| p.get("nonverbal").is_none())
        .all(|p| !p["text"].as_str().unwrap().contains("Thud!")));
}
