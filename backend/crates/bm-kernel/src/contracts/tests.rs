use super::*;
use crate::bible::{
    Bible, BibleChange, Entity, EntityChange, EntityKind, Glossary, GlossaryChange, Hint,
    HintChange, Name, NameChange, NameKind, PartMentions, Progress, ProgressChange,
};
use crate::keys::sha256;
use crate::store::BlobKind;

fn chapter() -> ChapterId {
    ChapterId::from_url("https://example.com/book/1")
}

fn part(index: u16) -> PartId {
    PartId {
        chapter: chapter(),
        index,
    }
}

fn event(n: u32) -> EventId {
    EventId {
        chapter: chapter(),
        n,
    }
}

fn round_trip<T>(value: T)
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let text = serde_json::to_string(&value).unwrap();
    assert_eq!(serde_json::from_str::<T>(&text).unwrap(), value);
}

#[test]
fn a_script_round_trips_and_keeps_its_json_shape() {
    let line = Line {
        id: event(0),
        sources: vec![event(0), event(1)],
        speaker: Speaker::Entity { id: EntityId(3) },
        text: "Come in.".to_owned(),
        mood: vec!["calm".to_owned()],
        tokens: vec![Token {
            class: "sigh".to_owned(),
            phrase: "*sigh*".to_owned(),
            start: 0,
            end: 5,
            reason: "written in the text".to_owned(),
        }],
    };
    let cue = Cue {
        anchor: Anchor::Line {
            line: event(0),
            pos: LinePos::Edge(Edge::End),
        },
        kind: CueKind::Bed,
        tags: vec!["rain".to_owned()],
        negative_tags: vec!["thunder".to_owned()],
        hold: Some(2.5),
        level: None,
    };
    let script = Script {
        chapter: chapter(),
        anonymous: Vec::new(),
        lines: vec![line],
        cues: vec![cue],
        dropped: vec![Dropped {
            event: event(2),
            reason: "a page banner".to_owned(),
        }],
        warnings: vec![Warning {
            code: "odd_text".to_owned(),
            text: "...".to_owned(),
        }],
    };
    let json = serde_json::to_value(&script).unwrap();
    assert_eq!(json["chapter"], serde_json::json!(chapter().to_string()));
    assert_eq!(
        json["lines"][0]["speaker"],
        serde_json::json!({ "kind": "entity", "id": "E-3" })
    );
    assert_eq!(
        json["lines"][0]["sources"][1],
        serde_json::json!(event(1).to_string())
    );
    assert_eq!(
        json["lines"][0]["tokens"][0]["class"],
        serde_json::json!("sigh")
    );
    assert_eq!(
        json["cues"][0]["anchor"],
        serde_json::json!({ "at": "line", "line": event(0).to_string(), "pos": "end" })
    );
    assert_eq!(
        json["cues"][0]["negative_tags"],
        serde_json::json!(["thunder"])
    );
    assert_eq!(json["cues"][0]["level"], serde_json::Value::Null);
    round_trip(script);
}

#[test]
fn an_attribution_and_a_staged_part_round_trip() {
    let attribution = Attribution {
        part: part(0),
        speakers: vec![
            SpeakerCall {
                event: event(0),
                speaker: Speaker::Narrator,
            },
            SpeakerCall {
                event: event(1),
                speaker: Speaker::Unnumbered { n: 1 },
            },
        ],
        roster: vec![EntityId(3)],
        anonymous: vec![Anonymous {
            n: 1,
            profile: "old_man".to_owned(),
        }],
        thoughts: vec![event(2)],
    };
    let staged = StagedPart {
        part: part(0),
        lines: vec![Line {
            id: event(0),
            sources: vec![event(0)],
            speaker: Speaker::Narrator,
            text: "a".to_owned(),
            mood: Vec::new(),
            tokens: Vec::new(),
        }],
        dropped: vec![Dropped {
            event: event(2),
            reason: "nothing".to_owned(),
        }],
    };
    let json = serde_json::to_value(&attribution).unwrap();
    assert_eq!(json["part"], serde_json::json!(part(0).to_string()));
    assert_eq!(
        json["speakers"][1]["speaker"],
        serde_json::json!({ "kind": "unnumbered", "n": 1 })
    );
    assert_eq!(json["roster"], serde_json::json!(["E-3"]));
    assert_eq!(
        json["anonymous"],
        serde_json::json!([{ "n": 1, "profile": "old_man" }])
    );
    assert_eq!(json["thoughts"], serde_json::json!([event(2).to_string()]));
    round_trip(attribution);
    round_trip(staged);
}

#[test]
fn audio_contracts_carry_a_blob_reference() {
    let audio = BlobRef {
        kind: BlobKind::Audio,
        hash: sha256(b"audio"),
        size: 5,
    };
    let take = Take {
        id: TakeId::Line {
            chapter: chapter(),
            line: event(0),
        },
        audio,
        format: "wav".to_owned(),
        duration: 1.5,
        marks: BTreeMap::new(),
    };
    let sound = SoundTake {
        take: take.clone(),
        asset: sha256(b"asset"),
        level: 0.5,
        hold: Some(2.0),
        looped: false,
    };
    let sound_take = SoundTake {
        take: Take {
            id: TakeId::Sound {
                chapter: chapter(),
                cue: 3,
            },
            ..take.clone()
        },
        asset: sha256(b"asset"),
        level: 1.0,
        hold: None,
        looped: true,
    };
    let chapter_audio = ChapterAudio {
        chapter: chapter(),
        audio,
        format: "m4b".to_owned(),
        duration: 9.25,
    };
    let sheet = CueSheet {
        chapter: chapter(),
        cues: vec![TimedCue {
            at: 3.5,
            cue: Cue {
                anchor: Anchor::Start,
                kind: CueKind::Hit,
                tags: Vec::new(),
                negative_tags: Vec::new(),
                hold: None,
                level: Some(-3.0),
            },
        }],
    };
    let json = serde_json::to_value(&sound).unwrap();
    assert_eq!(
        json["take"]["audio"],
        serde_json::json!({ "kind": "audio", "hash": sha256(b"audio").to_string(), "size": 5 })
    );
    assert_eq!(json["take"]["duration"], serde_json::json!(1.5));
    assert_eq!(
        json["asset"],
        serde_json::json!(sha256(b"asset").to_string())
    );
    assert_eq!(json["level"], serde_json::json!(0.5));
    assert_eq!(json["hold"], serde_json::json!(2.0));
    assert_eq!(json["looped"], serde_json::json!(false));
    // A SoundTake written before these fields deserializes with the defaults.
    let mut old = json.clone();
    let object = old.as_object_mut().unwrap();
    object.remove("level");
    object.remove("hold");
    object.remove("looped");
    let back: SoundTake = serde_json::from_value(old).unwrap();
    assert_eq!(back.level, 1.0);
    assert_eq!(back.hold, None);
    assert!(back.looped);
    let json = serde_json::to_value(&sheet).unwrap();
    assert_eq!(
        json["cues"][0]["cue"]["anchor"],
        serde_json::json!({ "at": "start" })
    );
    assert_eq!(json["cues"][0]["cue"]["kind"], serde_json::json!("hit"));
    let json = serde_json::to_value(&sound_take).unwrap();
    assert_eq!(
        json["take"]["id"],
        serde_json::json!(format!("{}#s3", chapter()))
    );
    round_trip(take);
    round_trip(sound);
    round_trip(sound_take);
    round_trip(chapter_audio);
    round_trip(sheet);
}

#[test]
fn a_take_spec_keeps_its_controls_as_given() {
    let spec = TakeSpec {
        id: TakeId::Title { chapter: chapter() },
        speaker: Speaker::Anonymous {
            chapter: chapter(),
            n: 1,
        },
        voice: "a-voice".to_owned(),
        text: "Hello.".to_owned(),
        tokens: Vec::new(),
        controls: serde_json::json!({ "mood": ["calm"], "exaggeration": 0.4, "cfg_weight": 0.3 }),
        salt: 7,
        marks: Vec::new(),
    };
    let json = serde_json::to_value(&spec).unwrap();
    assert_eq!(
        json["id"],
        serde_json::json!(format!("{}#title", chapter()))
    );
    assert_eq!(
        json["speaker"],
        serde_json::json!({ "kind": "anonymous", "chapter": chapter().to_string(), "n": 1 })
    );
    assert_eq!(json["controls"]["exaggeration"], serde_json::json!(0.4));
    assert!(json["controls"].is_object());
    round_trip(spec);
}

#[test]
fn legacy_line_anchors_and_take_marks_round_trip() {
    let legacy = serde_json::json!({ "at": "after", "line": event(3).to_string() });
    let anchor: Anchor = serde_json::from_value(legacy).unwrap();
    assert_eq!(
        anchor,
        Anchor::Line {
            line: event(3),
            pos: LinePos::Edge(Edge::End),
        }
    );
    let offset: Anchor = serde_json::from_value(serde_json::json!({
        "at": "line",
        "line": event(3).to_string(),
        "pos": 4
    }))
    .unwrap();
    assert_eq!(
        offset,
        Anchor::Line {
            line: event(3),
            pos: LinePos::Offset(4),
        }
    );
    let spec = TakeSpec {
        id: TakeId::Line {
            chapter: chapter(),
            line: event(0),
        },
        speaker: Speaker::Narrator,
        voice: "a-voice".to_owned(),
        text: "Hello world.".to_owned(),
        tokens: Vec::new(),
        controls: serde_json::json!({ "moods": [] }),
        salt: 0,
        marks: vec![TakeMark { cue: 2, offset: 6 }],
    };
    let json = serde_json::to_value(&spec).unwrap();
    assert_eq!(json["marks"], serde_json::json!([{ "cue": 2, "offset": 6 }]));
    round_trip(spec);
    let take = Take {
        id: TakeId::Line {
            chapter: chapter(),
            line: event(0),
        },
        audio: BlobRef {
            kind: BlobKind::Audio,
            hash: sha256(b"audio"),
            size: 5,
        },
        format: "wav".to_owned(),
        duration: 2.0,
        marks: BTreeMap::from([(2, 0.75)]),
    };
    let json = serde_json::to_value(&take).unwrap();
    assert_eq!(json["marks"]["2"], serde_json::json!(0.75));
    round_trip(take);
}

#[test]
fn the_text_contracts_round_trip() {
    let body = BlobRef {
        kind: BlobKind::Text,
        hash: sha256(b"body"),
        size: 4,
    };
    let page = RawPage {
        pages: vec![Page {
            url: "https://example.com/book/1".to_owned(),
            status: 200,
            headers: vec![("content-type".to_owned(), "text/html".to_owned())],
            body,
        }],
    };
    let edit = Edit {
        start: 0,
        end: 1,
        before: "a".to_owned(),
        after: "b".to_owned(),
        by: EditBy::Model,
    };
    let text = ChapterText {
        chapter: chapter(),
        language: "en".to_owned(),
        paragraphs: vec!["One.".to_owned()],
        edits: vec![edit],
    };
    let prepared = PreparedPart {
        id: part(0),
        start: 0,
        end: 9,
        events: vec![Event {
            id: event(0),
            kind: EventType::Dialogue,
            text: "Hi.".to_owned(),
        }],
    };
    let judgment = Judgment {
        part: part(0),
        accepted: false,
        findings: vec![Finding {
            start: 0,
            end: 2,
            code: "speaker_mismatch".to_owned(),
            why: "two speakers in one event".to_owned(),
        }],
    };
    let json = serde_json::to_value(&page).unwrap();
    assert_eq!(
        json["pages"][0]["headers"][0],
        serde_json::json!(["content-type", "text/html"])
    );
    assert_eq!(json["pages"][0]["body"]["kind"], serde_json::json!("text"));
    assert_eq!(json["pages"][0]["body"]["size"], serde_json::json!(4));
    assert_eq!(
        serde_json::to_value(EditBy::Model).unwrap(),
        serde_json::json!("model")
    );
    assert_eq!(
        serde_json::to_value(EventType::Dialogue).unwrap(),
        serde_json::json!("dialogue")
    );
    round_trip(page);
    round_trip(CrawlResult {
        chapter: chapter(),
        url: "https://example.com/book/1".to_owned(),
        title: "One".to_owned(),
        text: "One.".to_owned(),
        language: "en".to_owned(),
    });
    round_trip(SourceText {
        chapter: chapter(),
        title: "One".to_owned(),
        language: "en".to_owned(),
        paragraphs: vec!["One.".to_owned()],
    });
    round_trip(TranslatedText {
        chapter: chapter(),
        parts: vec![TextSlice {
            start: 0,
            end: 4,
            text: "Mot.".to_owned(),
        }],
        joined: "Mot.".to_owned(),
    });
    round_trip(text);
    round_trip(prepared);
    round_trip(judgment);
    round_trip(SoundCues {
        chapter: chapter(),
        cues: Vec::new(),
    });
}

#[test]
fn a_bible_and_a_bible_change_round_trip() {
    let bible = Bible {
        version: 2,
        entities: vec![Entity {
            id: EntityId(1),
            kind: EntityKind::Character,
            names: vec![Name {
                text: "Mai Lan".to_owned(),
                kind: NameKind::Real,
                primary: true,
                since: chapter(),
                until: None,
                by: EditBy::Model,
            }],
            state: vec![crate::bible::State {
                field: "alive".to_owned(),
                value: "yes".to_owned(),
                since: chapter(),
                by: EditBy::Model,
            }],
            hints: vec![Hint {
                field: "voice".to_owned(),
                values: vec!["female".to_owned()],
                avoid: Vec::new(),
                confirmed: false,
                since: chapter(),
                by: EditBy::Model,
            }],
        }],
        glossary: vec![Glossary {
            term: "TV".to_owned(),
            say_as: "truyền hình".to_owned(),
            note: "television".to_owned(),
            since: chapter(),
            by: EditBy::Model,
        }],
        progress: vec![Progress {
            chapter: chapter(),
            summary: "She arrives.".to_owned(),
            present: vec![EntityId(1)],
            place: None,
        }],
        relations: Vec::new(),
    };
    let change = BibleChange {
        chapter: chapter(),
        entities: vec![EntityChange {
            id: EntityId(1),
            kind: EntityKind::Character,
            names: vec![NameChange {
                text: "Mai Lan".to_owned(),
                kind: NameKind::Real,
            }],
            state: vec![crate::bible::StateChange {
                field: "alive".to_owned(),
                value: "yes".to_owned(),
            }],
            hints: vec![HintChange {
                field: "voice".to_owned(),
                values: vec!["female".to_owned()],
                avoid: Vec::new(),
            }],
            by: EditBy::Model,
        }],
        glossary: vec![GlossaryChange {
            term: "TV".to_owned(),
            say_as: "truyền hình".to_owned(),
            note: "television".to_owned(),
            by: EditBy::Model,
        }],
        progress: Some(ProgressChange {
            summary: "She arrives.".to_owned(),
            present: vec![EntityId(1)],
            place: None,
        }),
        mentions: vec![PartMentions {
            part: part(1),
            entities: vec![EntityId(1)],
        }],
    };
    round_trip(bible.clone());
    round_trip(change.clone());
    let shaped_bible = shaped("Bible", &serde_json::to_value(&bible).unwrap()).unwrap();
    assert_eq!(shaped_bible, serde_json::to_value(&bible).unwrap());
    assert_eq!(version("Bible").unwrap(), [1, 0]);
    assert_eq!(version("BibleChange").unwrap(), [1, 0]);
    let shaped_change = shaped("BibleChange", &serde_json::to_value(&change).unwrap()).unwrap();
    assert_eq!(shaped_change, serde_json::to_value(&change).unwrap());
}

#[test]
fn shaped_keeps_what_the_contract_holds_and_drops_the_rest() {
    let page = serde_json::json!({
        "pages": [{
            "url": "https://e.com/1",
            "status": 200,
            "headers": [],
            "body": { "kind": "text", "hash": "00".repeat(32), "size": 3 },
            "text": "left over"
        }]
    });
    let kept = shaped("RawPage", &page).unwrap();
    assert_eq!(kept["pages"][0].as_object().unwrap().len(), 4);
    assert!(kept["pages"][0].get("text").is_none());
    assert_eq!(
        shaped("SourceText", &page).unwrap_err(),
        "not a SourceText: missing field `chapter`"
    );
}

#[test]
fn blob_refs_finds_every_reference_in_a_value() {
    let value = serde_json::json!({
        "pages": [
            { "body": { "kind": "text", "hash": "11".repeat(32), "size": 4 } },
            { "body": { "kind": "text", "hash": "22".repeat(32), "size": 5 }, "status": 200 }
        ],
        "take": { "kind": "audio", "hash": "33".repeat(32), "size": 6 },
        "not one": { "kind": "text", "size": 7 }
    });
    let mut found = Vec::new();
    blob_refs(&value, &mut found);
    let hashes: Vec<String> = found.iter().map(|blob| blob.hash.to_string()).collect();
    assert_eq!(hashes, ["11".repeat(32), "22".repeat(32), "33".repeat(32)]);
    assert_eq!(found[2].kind, BlobKind::Audio);
}

#[test]
fn every_contract_is_named_after_its_type_at_version_one_zero() {
    for (name, expected) in [
        (Bible::NAME, "Bible"),
        (crate::BibleChange::NAME, "BibleChange"),
        (RawPage::NAME, "RawPage"),
        (CrawlResult::NAME, "CrawlResult"),
        (SourceText::NAME, "SourceText"),
        (TranslatedText::NAME, "TranslatedText"),
        (ChapterText::NAME, "ChapterText"),
        (Judgment::NAME, "Judgment"),
        (PreparedPart::NAME, "PreparedPart"),
        (Attribution::NAME, "Attribution"),
        (StagedPart::NAME, "StagedPart"),
        (SoundCues::NAME, "SoundCues"),
        (Script::NAME, "Script"),
        (TakeSpec::NAME, "TakeSpec"),
        (Take::NAME, "Take"),
        (SoundTake::NAME, "SoundTake"),
        (ChapterAudio::NAME, "ChapterAudio"),
        (CueSheet::NAME, "CueSheet"),
        (Cast::NAME, "Cast"),
    ] {
        assert_eq!(name, expected);
    }
    assert_eq!((RawPage::MAJOR, RawPage::MINOR), (1, 0));
    assert_eq!((Cast::MAJOR, Cast::MINOR), (1, 0));
    assert_eq!(
        Cast::empty(),
        Cast {
            version: 0,
            engine: String::new(),
            entries: Vec::new(),
            slots: Vec::new(),
        }
    );
}
