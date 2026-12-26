use super::*;

#[test]
fn the_core_functions_of_attribution_and_staging_load() {
    let pool = crate::testkit::core_chain();
    let attribution = pool.script("core/attribution").unwrap();
    let staging = pool.script("core/staging").unwrap();
    assert_eq!(attribution.step, StepId::DigestAttribution);
    assert_eq!(staging.step, StepId::DigestStaging);
    assert!(matches!(attribution.parts.prompt, Some(Prompt::Built(_))));
    assert!(matches!(staging.parts.prompt, Some(Prompt::Built(_))));
    assert!(attribution.parts.post.is_some());
    assert!(attribution.parts.gate.is_some());
    assert!(staging.parts.post.is_some());
    assert!(staging.parts.gate.is_some());
    let chapter = ChapterId::from_url("https://e.com/1");
    let id = part_id(chapter, 1);
    let e1 = event(chapter, 1);
    let e2 = event(chapter, 2);
    let prepared = json!({
        "id": id.to_string(),
        "start": 0,
        "end": 13,
        "events": [
            { "id": e1.to_string(), "kind": "narration", "text": "Mai Lan waits." },
            { "id": e2.to_string(), "kind": "dialogue", "text": "The old man speaks." },
        ],
    });
    let vocab = json!({ "anonymous": ["woman+young", "man+adult"] });
    let empty_book = json!({ "Bible": Bible::empty() });
    let attribution_input = json!({
        "PreparedPart": prepared,
        "Bible": { "entities": [] },
    });
    let blocks = call_hook(
        &pool,
        attribution,
        Hook::Prompt,
        &attribution_input,
        &empty_book,
        &vocab,
        &[],
    );
    let text: String = blocks
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["text"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Attribute every event in this part to a speaker."),
        "{text}"
    );
    assert!(
        text.contains("No known entity is named in this part."),
        "{text}"
    );
    assert!(
        text.contains("Anonymous profiles: woman+young, man+adult."),
        "{text}"
    );
    assert!(
        text.contains("Every event needs one legal speaker"),
        "{text}"
    );
    let raw = json!({
        "anonymous": [],
        "speakers": [{ "event": e2.to_string(), "as": "new:the old man" }],
        "thoughts": [],
    });
    let output = call_hook(
        &pool,
        attribution,
        Hook::Post,
        &attribution_input,
        &empty_book,
        &vocab,
        &[raw],
    );
    assert_eq!(output["unresolved"][0]["name"], "the old man");
    let verdict = call_hook(
        &pool,
        attribution,
        Hook::Gate,
        &attribution_input,
        &empty_book,
        &vocab,
        &[output],
    );
    assert_eq!(verdict["action"], "retry");
    assert_eq!(verdict["code"], "unknown_speaker");
    let feedback = verdict["feedback"].as_str().unwrap();
    assert!(feedback.contains(&e2.to_string()), "{feedback}");
    assert!(feedback.contains("the old man"), "{feedback}");

    let staging_input = json!({
        "PreparedPart": prepared,
        "Attribution": {
            "part": id.to_string(),
            "speakers": [
                { "event": e1.to_string(), "speaker": { "kind": "narrator" } },
                { "event": e2.to_string(), "speaker": { "kind": "entity", "id": "E-1" } },
            ],
            "roster": ["E-1"],
            "anonymous": [],
            "thoughts": [],
        },
    });
    let blocks = call_hook(
        &pool,
        staging,
        Hook::Prompt,
        &staging_input,
        &empty_book,
        &json!(null),
        &[],
    );
    let text: String = blocks
        .as_array()
        .unwrap()
        .iter()
        .map(|block| block["text"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("Group consecutive events into lines by speaker."),
        "{text}"
    );
    assert!(text.contains("Omit either field when you do not need it."), "{text}");
    assert!(text.contains("omit tokens or use []"), "{text}");
    assert!(text.contains("about one sentence"), "{text}");
    assert!(text.contains("220 characters or fewer"), "{text}");
    let staging_input = json!({
        "PreparedPart": {
            "id": id.to_string(),
            "start": 0,
            "end": 12,
            "events": [
                { "id": e1.to_string(), "kind": "dialogue", "text": "Hello." },
                { "id": e2.to_string(), "kind": "dialogue", "text": "Hi there." },
            ],
        },
        "Attribution": {
            "part": id.to_string(),
            "speakers": [
                { "event": e1.to_string(), "speaker": { "kind": "entity", "id": "E-1" } },
                { "event": e2.to_string(), "speaker": { "kind": "unnumbered", "n": 1 } },
            ],
            "roster": ["E-1"],
            "anonymous": [{ "n": 1, "profile": "woman+young" }],
            "thoughts": [],
        },
    });
    let raw = json!({
        "lines": [{ "sources": [e1.to_string(), e2.to_string()] }],
        "dropped": [],
    });
    let output = call_hook(
        &pool,
        staging,
        Hook::Post,
        &staging_input,
        &empty_book,
        &json!(null),
        &[raw],
    );
    assert_eq!(output["lines"].as_array().unwrap().len(), 2);
    assert_eq!(output["lines"][0]["text"], "Hello.");
    assert_eq!(output["lines"][0]["speaker"]["kind"], "entity");
    assert_eq!(output["lines"][1]["text"], "Hi there.");
    assert_eq!(output["lines"][1]["speaker"]["kind"], "unnumbered");
    let unsplit = json!({
        "part": id.to_string(),
        "lines": [{
            "id": e1.to_string(),
            "sources": [e1.to_string(), e2.to_string()],
            "speaker": { "kind": "entity", "id": "E-1" },
            "text": "Hello.Hi there.",
            "mood": [],
            "tokens": [],
        }],
        "dropped": [],
    });
    let verdict = call_hook(
        &pool,
        staging,
        Hook::Gate,
        &staging_input,
        &empty_book,
        &json!(null),
        &[unsplit],
    );
    assert_eq!(verdict["action"], "retry");
    assert_eq!(verdict["code"], "speaker_conflict");
    let feedback = verdict["feedback"].as_str().unwrap();
    assert!(feedback.contains(&id.to_string()), "{feedback}");
    assert!(feedback.contains(&e1.to_string()), "{feedback}");
    assert!(feedback.contains(&e2.to_string()), "{feedback}");

    let bad_speakers = json!({
        "part": id.to_string(),
        "speakers": [
            { "event": e1.to_string(), "speaker": { "kind": "narrator" } },
            { "event": e2.to_string(), "speaker": { "kind": "narrator" } },
        ],
        "roster": [],
        "anonymous": [],
        "thoughts": [],
    });
    let verdict = call_hook(
        &pool,
        attribution,
        Hook::Gate,
        &attribution_input,
        &empty_book,
        &vocab,
        &[bad_speakers],
    );
    assert_eq!(verdict["code"], "speaker_rule");
    let feedback = verdict["feedback"].as_str().unwrap();
    assert!(feedback.contains(&e2.to_string()), "{feedback}");
    assert!(feedback.contains("dialogue as narrator"), "{feedback}");
    assert!(feedback.contains("The old man speaks."), "{feedback}");
    assert!(feedback.contains("Legal answer:"), "{feedback}");

    let token_staging_input = json!({
        "PreparedPart": {
            "id": id.to_string(),
            "start": 0,
            "end": 6,
            "events": [
                { "id": e1.to_string(), "kind": "dialogue", "text": "Hello." },
            ],
        },
        "Attribution": {
            "part": id.to_string(),
            "speakers": [
                { "event": e1.to_string(), "speaker": { "kind": "entity", "id": "E-1" } },
            ],
            "roster": ["E-1"],
            "anonymous": [],
            "thoughts": [],
        },
    });
    let raw = json!({
        "lines": [{
            "sources": [e1.to_string()],
            "tokens": [{ "class": "sfx", "phrase": "Hi", "start": 0, "end": 2, "reason": "test" }],
        }],
        "dropped": [],
    });
    let output = call_hook(
        &pool,
        staging,
        Hook::Post,
        &token_staging_input,
        &empty_book,
        &json!(null),
        &[raw],
    );
    let verdict = call_hook(
        &pool,
        staging,
        Hook::Gate,
        &token_staging_input,
        &empty_book,
        &json!(null),
        &[output],
    );
    assert_eq!(verdict["code"], "bad_tokens");
    let feedback = verdict["feedback"].as_str().unwrap();
    assert!(feedback.contains("Line 1"), "{feedback}");
    assert!(feedback.contains(&e1.to_string()), "{feedback}");
    assert!(feedback.contains("6 characters"), "{feedback}");
    assert!(feedback.contains("that span is \"He\""), "{feedback}");
    assert!(feedback.contains("omit tokens"), "{feedback}");
}

#[test]
fn staging_splits_multi_event_lines_into_one_sentence_lines() {
    let pool = crate::testkit::core_chain();
    let staging = pool.script("core/staging").unwrap();
    let chapter = ChapterId::from_url("https://e.com/1");
    let id = part_id(chapter, 1);
    let mut events = Vec::new();
    let mut speakers = Vec::new();
    let mut sources = Vec::new();
    for n in 1..=12u32 {
        let e = event(chapter, n);
        events.push(json!({
            "id": e.to_string(),
            "kind": "narration",
            "text": format!("Line {n}."),
        }));
        speakers.push(json!({
            "event": e.to_string(),
            "speaker": { "kind": "narrator" },
        }));
        sources.push(e.to_string());
    }
    let input = json!({
        "PreparedPart": { "id": id.to_string(), "start": 0, "end": 0, "events": events },
        "Attribution": {
            "part": id.to_string(),
            "speakers": speakers,
            "roster": [],
            "anonymous": [],
            "thoughts": [],
        },
    });
    let raw = json!({
        "lines": [{
            "sources": sources,
            "mood": ["calm"],
            "tokens": [{ "class": "sfx", "phrase": "Line", "start": 7, "end": 11, "reason": "test" }],
        }],
        "dropped": [],
    });
    let output = call_hook(
        &pool,
        staging,
        Hook::Post,
        &input,
        &json!({ "Bible": Bible::empty() }),
        &json!(null),
        &[raw],
    );
    let lines = output["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 12);
    for (at, line) in lines.iter().enumerate() {
        let n = at as u32 + 1;
        let sources = line["sources"].as_array().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0], event(chapter, n).to_string());
        assert_eq!(line["text"], format!("Line {n}."));
        assert_eq!(line["speaker"]["kind"], "narrator");
        assert_eq!(line["mood"], json!(["calm"]));
    }
    assert!(lines[0]["tokens"].as_array().unwrap().is_empty());
    assert_eq!(lines[1]["tokens"][0]["start"], 0);
    assert_eq!(lines[1]["tokens"][0]["end"], 4);
    assert_eq!(lines[1]["tokens"][0]["phrase"], "Line");
}
