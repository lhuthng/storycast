use super::super::parse::apply_thought_nominations;
use super::*;

/// A third-person dash paragraph is a thought the static carver leaves as
/// narration, so the attribution pass must be able to nominate it.
fn dash_chapter() -> PreparedChapter {
    prepare_chapter(concat!(
        "He pushed the door open.\n\n",
        "The hall was cold and empty.\n\n",
        "The guards watched him from the wall.\n\n",
        "“Stop!” one called.\n\n",
        "—What on Earth is this? Before him stretched an ocean of vampires so vast it seemed to consume the horizon itself."
    ))
}

fn event_by_prefix<'a>(prepared: &'a PreparedChapter, prefix: &str) -> &'a PreparedEvent {
    prepared
        .events
        .iter()
        .find(|e| e.text.starts_with(prefix))
        .unwrap_or_else(|| panic!("no event starts with {prefix:?}: {:?}", prepared.events))
}

fn dash_answer(prepared: &PreparedChapter, dash_id: &str, thinker: &str) -> Value {
    let dialogue_id = &event_by_prefix(prepared, "Stop!").id;
    let mut speakers = serde_json::Map::new();
    speakers.insert(dialogue_id.clone(), json!("Warren"));
    json!({
        "title": "Hall of Vampires",
        "atmosphere": "Cold and tense.",
        "roster": ["Narrator", "Warren"],
        "mentions": {},
        "new_characters": [{
            "name": "Warren",
            "personality": "tense",
            "voice_hint": "adult male: tense",
            "tags": ["male"],
            "proper_aliases": ["Warren"]
        }],
        "new_aliases": {},
        "speakers": Value::Object(speakers),
        "thoughts": { dash_id: thinker }
    })
}

#[test]
fn a_nominated_narration_event_becomes_a_thought_with_its_thinker() {
    let prepared = dash_chapter();
    let dash = event_by_prefix(&prepared, "—What on Earth");
    assert_eq!(dash.kind, "narration");
    let dash_id = dash.id.clone();
    let raw = dash_answer(&prepared, &dash_id, "Warren").to_string();
    let bible = json!({"characters": []});

    let data = parse_attribution(&raw, &bible, &prepared, false).unwrap();
    assert_eq!(data["thoughts"][&dash_id], json!("Warren"));
    assert_eq!(data["speakers"][&dash_id], json!("Warren"));
    let called = event_by_prefix(&prepared, "one called.");
    assert_eq!(data["speakers"][&called.id], json!("Narrator"));

    let mut effective = prepared.clone();
    apply_thought_nominations(&mut effective, &data).unwrap();
    let event = effective.events.iter().find(|e| e.id == dash_id).unwrap();
    assert_eq!(event.kind, "thought");
    assert!(
        effective.prompt_json.contains("\"kind\": \"thought\""),
        "{}",
        effective.prompt_json
    );
    let view: Value = serde_json::from_str(&attribution_view(&effective)).unwrap();
    assert_eq!(view["thought_events"].as_array().unwrap().len(), 1);
    assert!(view["thought_events"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("—What on Earth"));
    assert_eq!(view["thought_events"][0]["id"], json!(dash_id));
}

#[test]
fn a_parenthesized_dash_thought_is_accepted() {
    let prepared = prepare_chapter(concat!(
        "She weighed the coin.\n\n",
        "(-Maybe it is made of pure gold?!)\n\n",
        "“Stop!” one called."
    ));
    let thought = event_by_prefix(&prepared, "(-Maybe");
    assert_eq!(thought.kind, "narration");
    let thought_id = thought.id.clone();
    let dialogue_id = event_by_prefix(&prepared, "Stop!").id.clone();
    let mut speakers = serde_json::Map::new();
    speakers.insert(dialogue_id, json!("Warren"));
    let answer = json!({
        "title": "Hall of Vampires",
        "atmosphere": "Cold and tense.",
        "roster": ["Narrator", "Warren"],
        "mentions": {},
        "new_characters": [{
            "name": "Warren",
            "personality": "tense",
            "voice_hint": "adult male: tense",
            "tags": ["male"],
            "proper_aliases": ["Warren"]
        }],
        "new_aliases": {},
        "speakers": Value::Object(speakers),
        "thoughts": { thought_id.clone(): "Warren" }
    });
    let bible = json!({"characters": []});
    let data = parse_attribution(&answer.to_string(), &bible, &prepared, false).unwrap();
    assert_eq!(data["thoughts"][&thought_id], json!("Warren"));
    let mut effective = prepared.clone();
    apply_thought_nominations(&mut effective, &data).unwrap();
    let event = effective.events.iter().find(|e| e.id == thought_id).unwrap();
    assert_eq!(event.kind, "thought");
}

#[test]
fn thought_nominations_reject_ids_and_shapes_the_gate_cannot_trust() {
    let prepared = dash_chapter();
    let bible = json!({"characters": []});
    let dash_id = event_by_prefix(&prepared, "—What on Earth").id.clone();
    let dialogue_id = event_by_prefix(&prepared, "Stop!").id.clone();
    let plain_id = event_by_prefix(&prepared, "The hall was cold").id.clone();

    let raw = dash_answer(&prepared, &dialogue_id, "Warren").to_string();
    let err = parse_attribution(&raw, &bible, &prepared, false).unwrap_err();
    assert!(err.to_string().contains("only a narration event"), "{err}");

    let raw = dash_answer(&prepared, &plain_id, "Warren").to_string();
    let err = parse_attribution(&raw, &bible, &prepared, false).unwrap_err();
    assert!(
        err.to_string()
            .contains("does not open with a dash or ellipsis"),
        "{err}"
    );

    // First-person narration is not a candidate either: in a first-person
    // novel nearly every paragraph uses `I`, so the mark is the code gate.
    let first_person = prepare_chapter(
        "I walked to the door. The hall stood silent. I touched the cold wall. I took a breath.",
    );
    let fp_id = event_by_prefix(&first_person, "I walked").id.clone();
    let answer = json!({
        "title": "Hall of Vampires",
        "atmosphere": "Cold and tense.",
        "roster": ["Narrator", "Warren"],
        "mentions": {},
        "new_characters": [{
            "name": "Warren",
            "personality": "tense",
            "voice_hint": "adult male: tense",
            "tags": ["male"],
            "proper_aliases": ["Warren"]
        }],
        "new_aliases": {},
        "speakers": {},
        "thoughts": { fp_id: "Warren" }
    });
    let err = parse_attribution(&answer.to_string(), &bible, &first_person, false).unwrap_err();
    assert!(
        err.to_string()
            .contains("does not open with a dash or ellipsis"),
        "{err}"
    );

    let raw = dash_answer(&prepared, &dash_id, "Narrator").to_string();
    let err = parse_attribution(&raw, &bible, &prepared, false).unwrap_err();
    assert!(
        err.to_string().contains("name the character thinking it"),
        "{err}"
    );

    let mut answer = dash_answer(&prepared, &dash_id, "Warren");
    answer["speakers"][&dash_id] = json!("Tengai");
    let err = parse_attribution(&answer.to_string(), &bible, &prepared, false).unwrap_err();
    assert!(err.to_string().contains("name one thinker"), "{err}");

    let quoted =
        prepare_chapter("—The “rear palace” was cold.\n\nA bell rang.\n\nFootsteps passed.");
    let quoted_id = event_by_prefix(&quoted, "—The “rear").id.clone();
    assert_eq!(event_by_prefix(&quoted, "—The “rear").kind, "narration");
    let answer = json!({
        "title": "Hall of Vampires",
        "atmosphere": "Cold and tense.",
        "roster": ["Narrator"],
        "mentions": {},
        "new_characters": [],
        "new_aliases": {},
        "speakers": {},
        "thoughts": { quoted_id: "Warren" }
    });
    let err = parse_attribution(&answer.to_string(), &bible, &quoted, false).unwrap_err();
    assert!(err.to_string().contains("quote marks"), "{err}");

    // A missing or empty map leaves the narration untouched.
    let answer = json!({
        "title": "Hall of Vampires",
        "atmosphere": "Cold and tense.",
        "roster": ["Narrator"],
        "mentions": {},
        "new_characters": [],
        "new_aliases": {},
        "speakers": {}
    });
    let data = parse_attribution(&answer.to_string(), &bible, &quoted, false).unwrap();
    assert!(data.get("thoughts").is_none(), "{data}");
    let mut untouched = quoted.clone();
    apply_thought_nominations(&mut untouched, &data).unwrap();
    assert_eq!(event_by_prefix(&untouched, "—The “rear").kind, "narration");
}

#[test]
fn nominating_most_of_the_narration_is_refused() {
    let prepared = prepare_chapter(concat!(
        "—What is this? Before him stretched a dark hall.\n\n",
        "—Where is the exit? Around him stood silent guards.\n\n",
        "—Who spoke? Behind him a door closed."
    ));
    let bible = json!({"characters": []});
    let thoughts: serde_json::Map<String, Value> = prepared
        .events
        .iter()
        .filter(|e| e.kind == "narration")
        .map(|e| (e.id.clone(), json!("Warren")))
        .collect();
    assert_eq!(thoughts.len(), 3, "{:?}", prepared.events);
    let answer = json!({
        "title": "Hall of Vampires",
        "atmosphere": "Cold and tense.",
        "roster": ["Narrator", "Warren"],
        "mentions": {},
        "new_characters": [{
            "name": "Warren",
            "personality": "tense",
            "voice_hint": "adult male: tense",
            "tags": ["male"],
            "proper_aliases": ["Warren"]
        }],
        "new_aliases": {},
        "speakers": {},
        "thoughts": Value::Object(thoughts)
    });
    let err = parse_attribution(&answer.to_string(), &bible, &prepared, false).unwrap_err();
    assert!(err.to_string().contains("too many"), "{err}");
}

#[test]
fn a_nominated_thought_flows_through_staging_and_lifts_the_stinger() {
    let (dir, layout, _) = long_layout("thought-nomination-stage", 3);
    let scene = layout.assets().join("scene-map.json");
    let mut map: Value = crate::read_json(&scene).expect("the fixture scene map");
    map["thought"] = json!({"sound": "coin"});
    std::fs::write(&scene, serde_json::to_string(&map).unwrap()).unwrap();

    let prepared = dash_chapter();
    let dash_id = event_by_prefix(&prepared, "—What on Earth").id.clone();
    let bible = json!({"characters": []});
    let raw = dash_answer(&prepared, &dash_id, "Warren").to_string();
    let cast = parse_attribution(&raw, &bible, &prepared, false).expect("the cast is valid");
    let mut effective = prepared.clone();
    apply_thought_nominations(&mut effective, &cast).unwrap();

    let vocab = vocabulary(&layout, "vieneu").expect("the fixture vocabulary");
    assert_eq!(vocab.thought_stinger.as_deref(), Some("coin"));
    let script = parse_staged_script(
        &script_answer(&effective),
        &bible,
        &cast,
        &effective,
        &vocab,
    )
    .expect("the staging answer is aligned");
    let segments = script["segments"].as_array().unwrap();
    let line = segments
        .iter()
        .position(|s| s.get("source_id").and_then(Value::as_str) == Some(dash_id.as_str()))
        .expect("the thought segment");
    assert_eq!(segments[line]["kind"], json!("thought"));
    assert_eq!(segments[line]["speaker"], json!("Warren"));
    assert_eq!(segments[line + 1]["sound"], json!("coin"), "{segments:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_thought_nomination_whose_thinker_is_unknown_is_refused() {
    let prepared = dash_chapter();
    let bible = json!({"characters": []});
    let dash_id = event_by_prefix(&prepared, "—What on Earth").id.clone();
    let mut answer = dash_answer(&prepared, &dash_id, "A Stranger");
    answer["roster"] = json!(["Narrator", "Warren"]);
    let err = parse_attribution(&answer.to_string(), &bible, &prepared, false).unwrap_err();
    assert!(err.to_string().contains("roster"), "{err}");
}

#[test]
fn the_attribution_prompt_names_the_thoughts_map() {
    let root = crate::paths::Layout::find_root().unwrap();
    let src = root.join("adapters/fantasy-isekai-en-US/prompts");
    let dir = std::env::temp_dir().join("bm-en-attribution-thoughts-prompt");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prompts")).unwrap();
    for file in [
        "analyze.txt",
        "attribution-rules.txt",
        "attribution-contract.txt",
    ] {
        std::fs::copy(src.join(file), dir.join("prompts").join(file)).unwrap();
    }
    let layout = Layout::new(&dir);
    let prepared = dash_chapter();
    let prompt = build_attribution_prompt(&layout, &json!({}), &prepared, None, None).unwrap();
    let flat = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("OPTIONAL `thoughts` map"), "{prompt}");
    assert!(flat.contains("\"thoughts\": {}"), "{prompt}");
    assert!(
        flat.contains("Optionally nominate narration ids"),
        "{prompt}"
    );
    let view: Value = serde_json::from_str(&attribution_view(&prepared)).unwrap();
    let note = view["note"].as_str().unwrap();
    assert!(note.contains("`thoughts`"), "{note}");
    let _ = std::fs::remove_dir_all(&dir);
}
