use super::*;

#[test]
fn staging_builds_lines_with_their_speakers_and_unchanged_text() {
    let rig = Rig::new();
    let chapter = ChapterId::from_url("https://e.com/1");
    let id = part_id(chapter, 1);
    let answer = json!({
        "lines": [
            {
                "sources": [event(chapter, 1).to_string(), event(chapter, 2).to_string()],
                "mood": ["calm"],
                "tokens": [
                    { "class": "sfx", "phrase": "door", "start": 4, "end": 8, "reason": "a door sounds" }
                ],
            },
            { "sources": [event(chapter, 3).to_string()] },
            { "sources": [event(chapter, 4).to_string()] },
        ],
        "dropped": [{ "event": event(chapter, 5).to_string(), "reason": "background" }],
    });
    let server = Server::responding(move |_, request| {
        let (system, _) = message_of(request);
        assert!(
            system.contains("Group consecutive events into lines by speaker."),
            "{system}"
        );
        vec![replying(&answer.to_string())]
    });
    with_provider(&rig, &server, true);
    let chapter = rig.chapter("https://e.com/1", "One", "The door opens. Mai Lan enters.");
    seed_part(
        &rig,
        chapter,
        1,
        1,
        &[
            ("The door opens.", EventType::Narration),
            ("Mai Lan enters.", EventType::Narration),
            ("Hello.", EventType::Dialogue),
            ("How are you?", EventType::Dialogue),
            ("The wind blows.", EventType::Narration),
        ],
    );
    seed_attribution(
        &rig,
        &part(chapter, 1),
        &attribution(
            id,
            vec![
                (event(chapter, 1), Speaker::Narrator),
                (event(chapter, 2), Speaker::Narrator),
                (event(chapter, 3), Speaker::Entity { id: EntityId(1) }),
                (event(chapter, 4), Speaker::Unnumbered { n: 1 }),
                (event(chapter, 5), Speaker::Narrator),
            ],
            vec![(1, "woman+young")],
            vec![EntityId(1)],
            Vec::new(),
        ),
    );
    let (mut ws, pool) = rig.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    assert_eq!(
        runner
            .run(StepId::DigestStaging, &part(chapter, 1))
            .unwrap(),
        Outcome::Next
    );
    drop(runner);
    assert_eq!(server.hits(), 1);
    let calls: Vec<(Unit, u16)> = ws
        .ledger()
        .events()
        .iter()
        .filter_map(|log| match &log.kind {
            LogKind::Call {
                unit: at,
                step,
                part,
                ..
            } if *step == StepId::DigestStaging => Some((*at, *part)),
            _ => None,
        })
        .collect();
    assert_eq!(calls, [(part(chapter, 1), 0)]);
    let staged: StagedPart = ws
        .get(&part(chapter, 1), Some(StepId::DigestStaging))
        .unwrap()
        .unwrap();
    assert_eq!(staged.part, id);
    assert_eq!(staged.lines.len(), 4);
    assert_eq!(staged.lines[0].id, event(chapter, 1));
    assert_eq!(staged.lines[0].sources, [event(chapter, 1)]);
    assert_eq!(staged.lines[0].speaker, Speaker::Narrator);
    assert_eq!(staged.lines[0].text, "The door opens.");
    assert_eq!(staged.lines[0].mood, ["calm"]);
    assert_eq!(
        staged.lines[0].tokens,
        [Token {
            class: "sfx".to_owned(),
            phrase: "door".to_owned(),
            start: 4,
            end: 8,
            reason: "a door sounds".to_owned(),
        }]
    );
    assert_eq!(staged.lines[1].id, event(chapter, 2));
    assert_eq!(staged.lines[1].sources, [event(chapter, 2)]);
    assert_eq!(staged.lines[1].speaker, Speaker::Narrator);
    assert_eq!(staged.lines[1].text, "Mai Lan enters.");
    assert_eq!(staged.lines[1].mood, ["calm"]);
    assert!(staged.lines[1].tokens.is_empty());
    assert_eq!(staged.lines[2].id, event(chapter, 3));
    assert_eq!(staged.lines[2].speaker, Speaker::Entity { id: EntityId(1) });
    assert_eq!(staged.lines[2].text, "Hello.");
    assert_eq!(staged.lines[3].id, event(chapter, 4));
    assert_eq!(staged.lines[3].speaker, Speaker::Unnumbered { n: 1 });
    assert_eq!(staged.lines[3].text, "How are you?");
    assert_eq!(
        staged.dropped,
        [Dropped {
            event: event(chapter, 5),
            reason: "background".to_owned(),
        }]
    );
}

