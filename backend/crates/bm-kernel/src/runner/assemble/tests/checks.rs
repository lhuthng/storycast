use super::*;

use crate::contracts::Warning;

#[test]
fn assemble_refuses_a_script_with_a_bad_token_span() {
    for (why, tokens) in [
        (
            "has a token span out of range",
            vec![Token {
                class: "sfx".to_owned(),
                phrase: "door".to_owned(),
                start: 16,
                end: 20,
                reason: "a door sounds".to_owned(),
            }],
        ),
        (
            "is not at 5..9",
            vec![Token {
                class: "sfx".to_owned(),
                phrase: "door".to_owned(),
                start: 5,
                end: 9,
                reason: "a door sounds".to_owned(),
            }],
        ),
        (
            "overlapping tokens",
            vec![
                Token {
                    class: "sfx".to_owned(),
                    phrase: "door".to_owned(),
                    start: 4,
                    end: 8,
                    reason: "a door sounds".to_owned(),
                },
                Token {
                    class: "sfx".to_owned(),
                    phrase: "or o".to_owned(),
                    start: 6,
                    end: 10,
                    reason: "overlapping".to_owned(),
                },
            ],
        ),
    ] {
        let rig = Rig::new();
        let chapter = rig.chapter("https://e.com/1", "One", "The door opens.");
        let p1 = part(chapter, 1);
        let e = |n: u32| event(chapter, n);
        let prepared = PreparedPart {
            id: p1,
            start: 0,
            end: 15,
            events: vec![event_of(
                chapter,
                1,
                EventType::Narration,
                "The door opens.",
            )],
        };
        let mut marked = line(e(1), vec![e(1)], Speaker::Narrator, "The door opens.");
        marked.tokens = tokens;
        let staged = StagedPart {
            part: p1,
            lines: vec![marked],
            dropped: Vec::new(),
        };
        seed_pair(&rig, &prepared, &staged);
        refused(&rig, chapter, why);
    }
}

#[test]
fn assemble_reads_warning_text_falling_back_to_why_then_json() {
    let warnings: Vec<Warning> = [
        json!({ "code": "a", "text": "said" }),
        json!({ "code": "b", "why": "because" }),
        json!({ "code": "c", "n": 1 }),
    ]
    .iter()
    .map(warning_of)
    .collect();
    assert_eq!(
        warnings,
        [
            Warning {
                code: "a".to_owned(),
                text: "said".to_owned(),
            },
            Warning {
                code: "b".to_owned(),
                text: "because".to_owned(),
            },
            Warning {
                code: "c".to_owned(),
                text: "{\"code\":\"c\",\"n\":1}".to_owned(),
            },
        ]
    );
}
