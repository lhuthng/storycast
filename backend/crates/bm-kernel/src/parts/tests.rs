use super::*;
use crate::provider::Provider;
use serde_json::json;

#[test]
fn a_text_that_fits_is_one_part() {
    let text = "Dòng một.\nDòng hai.\nDòng ba.";
    assert_eq!(cut(text, 1000), vec![0..text.len()]);
}

#[test]
fn a_part_ends_at_a_sentence_end_and_the_parts_cover_the_text() {
    let text = "Một hai ba. Bốn năm sáu. Bảy tám chín. Mười mười một. Hai hai ba. Ba ba ba.";
    let parts = cut(text, 25);
    assert!(parts.len() > 1, "{parts:?}");
    assert_eq!(parts.first().unwrap().start, 0);
    assert_eq!(parts.last().unwrap().end, text.len());
    for pair in parts.windows(2) {
        assert!(pair[0].end <= pair[1].start);
        assert!(text[pair[0].end..pair[1].start].trim().is_empty());
    }
    let mut covered = vec![false; text.len()];
    for range in &parts {
        let piece = &text[range.clone()];
        assert_eq!(piece, piece.trim());
        assert!(piece.ends_with('.'), "{piece:?}");
        for at in range.clone() {
            covered[at] = true;
        }
    }
    for (at, byte) in text.bytes().enumerate() {
        if !byte.is_ascii_whitespace() {
            assert!(covered[at], "byte {at} of {text:?} is in no part");
        }
    }
}

#[test]
fn a_long_sentence_is_its_own_part_and_an_open_quote_holds_it() {
    let long = "“Một hai. Ba bốn? Năm sáu bảy tám chín mười.”";
    let text = format!("{long} Ngắn.");
    let parts = cut(&text, 20);
    assert_eq!(parts.len(), 2, "{parts:?}");
    assert_eq!(&text[parts[0].clone()], long);
    assert!(text[parts[0].clone()].chars().count() > 20);
    assert!(text[parts[0].clone()].ends_with('”'));
    assert_eq!(&text[parts[1].clone()], "Ngắn.");
}

#[test]
fn part_chars_comes_from_the_setting_or_the_budget() {
    let mut settings = Settings::defaults();
    settings.set("digest.part_chars", json!(900)).unwrap();
    assert_eq!(part_chars(&settings, None, &CallSpec::default(), 0), 900);

    let provider: Provider = serde_json::from_value(json!({
        "name": "test",
        "runtime": { "kind": "http", "wire": "openai-chat" },
        "endpoint": { "base": "http://127.0.0.1/v1" },
        "models": ["x/a"],
        "capabilities": {
            "json": "object",
            "context": 8000,
            "reasoning": { "max": 800, "default": 0 }
        }
    }))
    .unwrap();
    let spec = CallSpec {
        model: Some("x/a".to_owned()),
        temperature: 0.2,
        max_out: 1000,
        reasoning: 500,
    };
    assert_eq!(
        part_chars(&Settings::defaults(), Some(&provider), &spec, 1000),
        18500
    );
    assert_eq!(
        part_chars(&Settings::defaults(), None, &CallSpec::default(), 1000),
        6000
    );

    let mut tiny = Settings::defaults();
    tiny.set("context.window", json!(600)).unwrap();
    tiny.set("context.reserve_out", json!(100)).unwrap();
    tiny.set("context.reserve_reasoning", json!(100)).unwrap();
    assert_eq!(part_chars(&tiny, Some(&provider), &spec, 1000), 500);
}
