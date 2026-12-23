use super::*;
use crate::book::Book;
use crate::contracts::{EditBy, Event, EventType, PreparedPart};
use crate::ids::{ChapterId, EntityId, EventId, PartId, Unit};
use crate::ops::{apply, Op};
use crate::steps::StepId;
use crate::testkit::{unit, Rig};
use crate::workspace::Workspace;
use serde_json::Value;

fn add_change(ws: &mut Workspace, change: &BibleChange) {
    ws.seed(StepId::DigestBible, &unit(change.chapter), change)
        .unwrap();
    crate::bible::absorb(ws, change).unwrap();
}

fn progress(summary: &str) -> Value {
    serde_json::json!({ "summary": summary, "present": [], "place": null })
}

#[test]
fn bible_changes_replay_in_reading_order_and_state_is_dated() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "Mai Lan.");
    let two = rig.chapter("https://e.com/2", "Two", "Mai Lan goes in.");
    let (mut ws, pool) = rig.open();
    let first = serde_json::json!({
        "entities": [{
            "ref": "new:mai", "kind": "character",
            "names": [{ "text": "Mai Lan", "kind": "real" }],
            "state": [{ "field": "alive", "value": "yes" }]
        }],
        "progress": progress("She is alive.")
    });
    let change = settle(&ws, &pool, one, &first).unwrap();
    add_change(&mut ws, &change);
    assert_eq!(current(&ws).unwrap().version, 1);
    let second = serde_json::json!({
        "entities": [{ "ref": "E-1", "kind": "character", "state": [{ "field": "at", "value": "inn" }] }],
        "progress": progress("She reaches the inn.")
    });
    let change = settle(&ws, &pool, two, &second).unwrap();
    add_change(&mut ws, &change);
    let full = current(&ws).unwrap();
    assert_eq!(full.version, 2);
    let entity = &full.entities[0];
    let fields: Vec<&str> = entity
        .state
        .iter()
        .map(|state| state.field.as_str())
        .collect();
    assert_eq!(fields, ["alive", "at"]);
    let book: Book = ws.tree().unwrap();
    let at_one = full.as_of(&book, Some(one));
    let fields: Vec<&str> = at_one.entities[0]
        .state
        .iter()
        .map(|state| state.field.as_str())
        .collect();
    assert_eq!(fields, ["alive"]);
    assert_eq!(at_one.progress.len(), 1);
    assert_eq!(at_one.progress[0].chapter, one);
}

#[test]
fn repeating_the_same_glossary_term_keeps_its_original_chapter() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "Mana.");
    let two = rig.chapter("https://e.com/2", "Two", "Mana again.");
    let (mut ws, pool) = rig.open();
    let raw = serde_json::json!({
        "entities": [],
        "glossary": [{ "term": "Mana", "say_as": "mana", "note": "power" }],
        "progress": progress("One.")
    });
    let change = settle(&ws, &pool, one, &raw).unwrap();
    add_change(&mut ws, &change);
    let raw = serde_json::json!({
        "entities": [],
        "glossary": [{ "term": "Mana", "say_as": "mana", "note": "magic power" }],
        "progress": progress("Two.")
    });
    let change = settle(&ws, &pool, two, &raw).unwrap();
    add_change(&mut ws, &change);
    let full = current(&ws).unwrap();
    let entry = full.glossary.iter().find(|entry| entry.term == "Mana").unwrap();
    assert_eq!(entry.since, one);
    assert_eq!(entry.note, "power");
    let book: Book = ws.tree().unwrap();
    let at_one = full.as_of(&book, Some(one));
    assert!(at_one.glossary.iter().any(|entry| entry.term == "Mana"));
}

#[test]
fn later_model_hints_keep_the_earlier_hint_for_the_earlier_chapter() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "Mai Lan.");
    let two = rig.chapter("https://e.com/2", "Two", "Mai Lan speaks.");
    let (mut ws, pool) = rig.open();
    let raw = serde_json::json!({
        "entities": [{
            "ref": "new:mai", "kind": "character",
            "names": [{ "text": "Mai Lan", "kind": "real" }],
            "hints": [{ "field": "voice", "values": ["female"], "avoid": [] }]
        }],
        "progress": progress("One.")
    });
    let change = settle(&ws, &pool, one, &raw).unwrap();
    add_change(&mut ws, &change);
    let raw = serde_json::json!({
        "entities": [{
            "ref": "E-1", "kind": "character",
            "hints": [{ "field": "voice", "values": ["girl"], "avoid": [] }]
        }],
        "progress": progress("Two.")
    });
    let change = settle(&ws, &pool, two, &raw).unwrap();
    add_change(&mut ws, &change);
    let full = current(&ws).unwrap();
    let hint = full.entities[0]
        .hints
        .iter()
        .find(|hint| hint.field == "voice")
        .unwrap();
    assert_eq!(hint.since, one);
    assert_eq!(hint.values, ["female"]);
    let book: Book = ws.tree().unwrap();
    let at_one = full.as_of(&book, Some(one));
    assert_eq!(at_one.entities[0].hints[0].values, ["female"]);
}

#[test]
fn a_real_name_becomes_primary_and_a_you_name_is_kept() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "Mai Lan.");
    let two = rig.chapter("https://e.com/2", "Two", "Mai Lan again.");
    let three = rig.chapter("https://e.com/3", "Three", "The landowner.");
    let four = rig.chapter("https://e.com/4", "Four", "Bà Ba.");
    let five = rig.chapter("https://e.com/5", "Five", "Lan.");
    let (mut ws, pool) = rig.open();
    let mine = serde_json::json!({
        "by": "you",
        "entities": [{
            "ref": "new:mai", "kind": "character",
            "names": [{ "text": "Mai Lan", "kind": "real" }],
            "hints": [{ "field": "voice", "values": ["female", "warm"], "avoid": ["childish"] }]
        }],
        "progress": progress("One.")
    });
    let change = settle(&ws, &pool, one, &mine).unwrap();
    assert_eq!(change.entities[0].by, EditBy::You);
    add_change(&mut ws, &change);
    let bible = current(&ws).unwrap();
    let entity = &bible.entities[0];
    assert_eq!(entity.names[0].by, EditBy::You);
    assert!(entity.names[0].primary);
    assert!(entity.hints[0].confirmed);
    assert_eq!(entity.hints[0].by, EditBy::You);

    let model = serde_json::json!({
        "entities": [{
            "ref": "E-1", "kind": "character",
            "names": [{ "text": "Lan", "kind": "real" }],
            "hints": [{ "field": "voice", "values": ["child"], "avoid": [] }]
        }]
    });
    let err = settle(&ws, &pool, two, &model).unwrap_err();
    assert!(err.contains("confirmed"), "{err}");
    assert!(err.contains("A name you confirmed stays."), "{err}");

    let alias = serde_json::json!({
        "entities": [{
            "ref": "E-1", "kind": "character",
            "names": [{ "text": "Bà Mai", "kind": "alias" }],
            "hints": [{ "field": "sound", "values": ["indoor"], "avoid": [] }]
        }]
    });
    let change = settle(&ws, &pool, two, &alias).unwrap();
    add_change(&mut ws, &change);
    let bible = current(&ws).unwrap();
    let entity = &bible.entities[0];
    let primary = entity.names.iter().find(|name| name.primary).unwrap();
    assert_eq!(primary.text, "Mai Lan");
    assert_eq!(primary.by, EditBy::You);
    let voice = entity
        .hints
        .iter()
        .find(|hint| hint.field == "voice")
        .unwrap();
    assert_eq!(voice.values, ["female", "warm"]);
    assert_eq!(voice.avoid, ["childish"]);
    assert!(voice.confirmed);
    assert_eq!(voice.by, EditBy::You);
    let sound = entity
        .hints
        .iter()
        .find(|hint| hint.field == "sound")
        .unwrap();
    assert_eq!(sound.values, ["indoor"]);
    assert!(!sound.confirmed);

    let label = serde_json::json!({
        "entities": [{
            "ref": "new:landowner", "kind": "character",
            "names": [{ "text": "the landowner", "kind": "alias" }]
        }]
    });
    let change = settle(&ws, &pool, three, &label).unwrap();
    add_change(&mut ws, &change);
    let real = serde_json::json!({
        "entities": [{
            "ref": "E-2", "kind": "character",
            "names": [{ "text": "Bà Ba", "kind": "real" }]
        }]
    });
    let change = settle(&ws, &pool, four, &real).unwrap();
    add_change(&mut ws, &change);
    let bible = current(&ws).unwrap();
    let other = bible
        .entities
        .iter()
        .find(|entity| entity.id == EntityId(2))
        .unwrap();
    let old = other
        .names
        .iter()
        .find(|name| name.text == "the landowner")
        .unwrap();
    assert_eq!(old.kind, NameKind::Title);
    let primary = other.names.iter().find(|name| name.primary).unwrap();
    assert_eq!(primary.text, "Bà Ba");
    assert_eq!(primary.kind, NameKind::Real);
    let later = serde_json::json!({
        "entities": [{
            "ref": "E-2", "kind": "character",
            "names": [{ "text": "Lan", "kind": "real" }]
        }]
    });
    let change = settle(&ws, &pool, five, &later).unwrap();
    add_change(&mut ws, &change);
    let bible = current(&ws).unwrap();
    let other = bible
        .entities
        .iter()
        .find(|entity| entity.id == EntityId(2))
        .unwrap();
    let primary = other.names.iter().find(|name| name.primary).unwrap();
    assert_eq!(primary.text, "Lan");
    assert_eq!(primary.kind, NameKind::Real);
    let earlier = other
        .names
        .iter()
        .find(|name| name.text == "Bà Ba")
        .unwrap();
    assert_eq!(earlier.kind, NameKind::Real);
    assert!(!earlier.primary);
}

#[test]
fn a_title_passes_from_one_entity_to_another_at_its_chapter() {
    let rig = Rig::new();
    let ids: Vec<ChapterId> = (1..=5)
        .map(|n| rig.chapter(&format!("https://e.com/{n}"), &format!("{n}"), "text"))
        .collect();
    let (ws, _) = rig.open();
    let book: Book = ws.tree().unwrap();
    let title = |chapter: ChapterId, id: u64| BibleChange {
        chapter,
        entities: vec![EntityChange {
            id: EntityId(id),
            kind: EntityKind::Character,
            names: vec![NameChange {
                text: "the old man".to_owned(),
                kind: NameKind::Title,
            }],
            state: Vec::new(),
            hints: Vec::new(),
            by: EditBy::Model,
        }],
        glossary: Vec::new(),
        progress: None,
        mentions: Vec::new(),
    };
    let bible = Bible::replay(&[title(ids[4], 2), title(ids[1], 1)], 2, &book);
    let before = bible.as_of(&book, Some(ids[3]));
    let one = before
        .entities
        .iter()
        .find(|entity| entity.id == EntityId(1))
        .unwrap();
    let name = &one.names[0];
    assert_eq!(name.text, "the old man");
    assert!(name.primary);
    assert_eq!(name.until, Some(ids[4]));
    assert!(before
        .entities
        .iter()
        .all(|entity| entity.id != EntityId(2)));
    let at_five = bible.as_of(&book, Some(ids[4]));
    let two = at_five
        .entities
        .iter()
        .find(|entity| entity.id == EntityId(2))
        .unwrap();
    let name = &two.names[0];
    assert_eq!(name.text, "the old man");
    assert!(name.primary);
    let one = at_five
        .entities
        .iter()
        .find(|entity| entity.id == EntityId(1))
        .unwrap();
    assert_eq!(one.names[0].until, Some(ids[4]));
}

#[test]
fn a_filled_hole_joins_the_entity_a_later_chapter_made() {
    let rig = Rig::new();
    let two = rig.chapter("https://e.com/2", "Two", "Mai Lan.");
    let three = rig.chapter("https://e.com/3", "Three", "Mai Lan again.");
    let (mut ws, pool) = rig.open();
    let later = serde_json::json!({
        "entities": [{
            "ref": "new:mai", "kind": "character",
            "names": [{ "text": "Mai Lan", "kind": "real" }]
        }],
        "progress": progress("Three.")
    });
    let change = settle(&ws, &pool, three, &later).unwrap();
    assert_eq!(change.entities[0].id, EntityId(1));
    add_change(&mut ws, &change);

    let earlier = serde_json::json!({
        "entities": [{
            "ref": "new:someone", "kind": "character",
            "names": [{ "text": "Mai Lan", "kind": "real" }]
        }],
        "progress": progress("Two.")
    });
    let change = settle(&ws, &pool, two, &earlier).unwrap();
    assert_eq!(change.entities[0].id, EntityId(1));
    add_change(&mut ws, &change);
    let bible = current(&ws).unwrap();
    assert_eq!(bible.entities.len(), 1);
    assert_eq!(bible.entities[0].id, EntityId(1));
    assert_eq!(
        bible.entities[0]
            .names
            .iter()
            .filter(|name| name.text == "Mai Lan")
            .count(),
        1
    );
}

#[test]
fn mentions_match_whole_words_after_the_adapters_normalization() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "Mai Lan.");
    rig.adapter_vocab(
        "vi",
        r#"return {
  anonymous = { "woman+young" },
  normalize = function(text)
    text = text:lower()
    text = text:gsub("à", "a")
    return text
  end,
}"#,
    );
    rig.setting("language.target", serde_json::json!("vi"));
    let (mut ws, pool) = rig.open();
    let part = |index: u16, texts: &[&str], chapter: ChapterId| PreparedPart {
        id: PartId { chapter, index },
        start: 0,
        end: texts.iter().map(|text| text.len()).sum(),
        events: texts
            .iter()
            .enumerate()
            .map(|(at, text)| Event {
                id: EventId {
                    chapter,
                    n: at as u32 + 1,
                },
                kind: EventType::Narration,
                text: (*text).to_owned(),
            })
            .collect(),
    };
    for (index, texts) in [
        (1u16, vec!["MAI LAN nói.", "Mail đến.", "Mài về."]),
        (2, vec!["Mail đến."]),
    ] {
        let value = part(index, &texts, id);
        ws.seed(StepId::DigestPrepare, &Unit::Part { id: value.id }, &value)
            .unwrap();
    }
    let draft = serde_json::json!({
        "entities": [{
            "ref": "new:mai", "kind": "character",
            "names": [{ "text": "Mai", "kind": "real" }]
        }],
        "progress": progress("One.")
    });
    let change = settle(&ws, &pool, id, &draft).unwrap();
    assert_eq!(change.mentions.len(), 2);
    assert_eq!(change.mentions[0].entities, [EntityId(1)]);
    assert_eq!(change.mentions[1].entities, Vec::<EntityId>::new());
    assert_eq!(change.mentions[0].part.index, 1);
    assert_eq!(change.mentions[1].part.index, 2);
}

#[test]
fn progress_refs_resolve_new_keys_from_the_same_change() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "Dịch Phong.");
    let (ws, pool) = rig.open();
    let draft = serde_json::json!({
        "entities": [{
            "ref": "new:dich_phong", "kind": "character",
            "names": [{ "text": "Dịch Phong", "kind": "real" }]
        }, {
            "ref": "new:binh_giang", "kind": "place",
            "names": [{ "text": "Bình Giang thành", "kind": "real" }]
        }],
        "progress": {
            "summary": "Dịch Phong ở Bình Giang thành.",
            "present": ["new:dich_phong"],
            "place": "new:binh_giang"
        }
    });
    let change = settle(&ws, &pool, one, &draft).unwrap();
    let progress = change.progress.unwrap();
    assert_eq!(progress.present, [EntityId(1)]);
    assert_eq!(progress.place, Some(EntityId(2)));
    let bad = serde_json::json!({
        "entities": [],
        "progress": { "summary": "x", "present": ["new:missing"], "place": null }
    });
    let err = settle(&ws, &pool, one, &bad).unwrap_err();
    assert!(err.contains("unknown ref"), "{err}");
}

#[test]
fn bible_show_prints_the_current_bible_and_one_chapter() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "Mai Lan.");
    let two = rig.chapter("https://e.com/2", "Two", "Mai Lan goes in.");
    let (ws, pool) = rig.open();
    let first = serde_json::json!({
        "entities": [{
            "ref": "new:mai", "kind": "character",
            "names": [{ "text": "Mai Lan", "kind": "real" }],
            "state": [{ "field": "alive", "value": "yes" }]
        }],
        "progress": progress("She is alive.")
    });
    let mut change = settle(&ws, &pool, one, &first).unwrap();
    let mut ws = ws;
    add_change(&mut ws, &change);
    let second = serde_json::json!({
        "entities": [{ "ref": "E-1", "kind": "character", "state": [{ "field": "at", "value": "inn" }] }],
        "progress": progress("She reaches the inn.")
    });
    change = settle(&ws, &pool, two, &second).unwrap();
    add_change(&mut ws, &change);
    drop(ws);
    let read = |args: Value| {
        apply(
            rig.root.path(),
            &Op::Read {
                workspace: "mybook".to_owned(),
                query: "bible".to_owned(),
                args,
            },
            false,
        )
        .unwrap()
        .output
    };
    let full: Bible = serde_json::from_value(read(serde_json::json!({}))).unwrap();
    assert_eq!(full.version, 2);
    let fields: Vec<&str> = full.entities[0]
        .state
        .iter()
        .map(|state| state.field.as_str())
        .collect();
    assert_eq!(fields, ["alive", "at"]);
    let at_one: Bible = serde_json::from_value(read(serde_json::json!({ "at": "1" }))).unwrap();
    let fields: Vec<&str> = at_one.entities[0]
        .state
        .iter()
        .map(|state| state.field.as_str())
        .collect();
    assert_eq!(fields, ["alive"]);
    assert_eq!(at_one.progress.len(), 1);
}
