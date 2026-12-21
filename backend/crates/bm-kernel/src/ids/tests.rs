use super::*;

#[test]
fn a_chapter_id_comes_from_its_url() {
    let a = ChapterId::from_url("https://example.com/book/1");
    assert_eq!(a.to_string(), "6179662fca80411e761a6523eef6821e");
    assert_eq!(a, ChapterId::from_url("https://example.com/book/1"));
    assert_ne!(a, ChapterId::from_url("https://example.com/book/2"));
}

#[test]
fn ids_print_and_parse() {
    let chapter = ChapterId::from_url("https://example.com/book/1");
    let event = EventId { chapter, n: 7 };
    let part = PartId { chapter, index: 2 };
    let title = TakeId::Title { chapter };
    let take = TakeId::Line {
        chapter,
        line: event,
    };
    let sound = TakeId::Sound { chapter, cue: 2 };
    assert_eq!(event.to_string(), format!("{chapter}:7"));
    assert_eq!(part.to_string(), format!("{chapter}#p2"));
    assert_eq!(title.to_string(), format!("{chapter}#title"));
    assert_eq!(take.to_string(), format!("{chapter}:7"));
    assert_eq!(sound.to_string(), format!("{chapter}#s2"));
    assert_eq!(EntityId(3).to_string(), "E-3");
    assert_eq!(chapter.to_string().parse::<ChapterId>().unwrap(), chapter);
    assert_eq!(event.to_string().parse::<EventId>().unwrap(), event);
    assert_eq!(part.to_string().parse::<PartId>().unwrap(), part);
    assert_eq!(title.to_string().parse::<TakeId>().unwrap(), title);
    assert_eq!(take.to_string().parse::<TakeId>().unwrap(), take);
    assert_eq!(sound.to_string().parse::<TakeId>().unwrap(), sound);
    assert_eq!(sound.chapter(), chapter);
    assert_eq!("E-3".parse::<EntityId>().unwrap(), EntityId(3));
}

#[test]
fn ids_round_trip_through_json() {
    let chapter = ChapterId::from_url("https://example.com/book/1");
    let speakers = [
        Speaker::Entity { id: EntityId(3) },
        Speaker::Narrator,
        Speaker::System,
        Speaker::Anonymous { chapter, n: 1 },
        Speaker::Unnumbered { n: 1 },
    ];
    assert_eq!(
        serde_json::to_value(speakers[0]).unwrap(),
        serde_json::json!({ "kind": "entity", "id": "E-3" })
    );
    assert_eq!(
        serde_json::to_value(speakers[3]).unwrap(),
        serde_json::json!({ "kind": "anonymous", "chapter": chapter.to_string(), "n": 1 })
    );
    let text = serde_json::to_string(&speakers).unwrap();
    assert_eq!(
        serde_json::from_str::<Vec<Speaker>>(&text).unwrap(),
        speakers
    );
    let units = [
        Unit::Book,
        Unit::Chapter { id: chapter },
        Unit::Part {
            id: PartId { chapter, index: 2 },
        },
        Unit::Take {
            id: TakeId::Title { chapter },
        },
    ];
    assert_eq!(
        serde_json::to_value(units[0]).unwrap(),
        serde_json::json!({ "unit": "book" })
    );
    let text = serde_json::to_string(&units).unwrap();
    assert_eq!(serde_json::from_str::<Vec<Unit>>(&text).unwrap(), units);
}

#[test]
fn a_malformed_id_is_refused() {
    assert!("abc".parse::<ChapterId>().is_err());
    let url = ChapterId::from_url("u").to_string();
    assert!(format!("{url}:x").parse::<EventId>().is_err());
    assert!("no-hash".parse::<PartId>().is_err());
    assert!("E-x".parse::<EntityId>().is_err());
}
