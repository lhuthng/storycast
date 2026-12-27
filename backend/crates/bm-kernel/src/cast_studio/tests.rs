use super::*;
use crate::book::{Book, Node, NodeKind};
use crate::contracts::{EditBy, Line};
use crate::ids::EventId;

fn setup_workspace_with_two_characters() -> (tempfile::TempDir, Workspace, ChapterId) {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("studio-book");
    let mut ws = Workspace::create_at(&ws_dir, "studio-book", &json!({})).unwrap();
    let ch1 = ChapterId::from_url("https://e.com/1");
    let mut book = Book::empty("studio-book");
    book.tree.push(Node {
        id: NodeId::Chapter { id: ch1 },
        kind: NodeKind::Chapter,
        ordinal: 1,
        title: "Chapter 1".to_owned(),
        url: Some("https://e.com/1".to_owned()),
        chapter: None,
        children: Vec::new(),
    });
    ws.put(&Unit::Book, &book).unwrap();

    let elena: EntityId = "E-1".parse().unwrap();
    let elena_dup: EntityId = "E-2".parse().unwrap();
    let bible = Bible {
        version: 1,
        entities: vec![
            Entity {
                id: elena,
                kind: EntityKind::Character,
                names: vec![Name {
                    text: "Elena".to_owned(),
                    kind: NameKind::Real,
                    primary: true,
                    since: ch1,
                    until: None,
                    by: EditBy::Model,
                }],
                state: Vec::new(),
                hints: Vec::new(),
            },
            Entity {
                id: elena_dup,
                kind: EntityKind::Character,
                names: vec![Name {
                    text: "The Young Girl".to_owned(),
                    kind: NameKind::Alias,
                    primary: true,
                    since: ch1,
                    until: None,
                    by: EditBy::Model,
                }],
                state: Vec::new(),
                hints: Vec::new(),
            },
        ],
        relations: Vec::new(),
        glossary: Vec::new(),
        progress: Vec::new(),
    };
    ws.put(&Unit::Book, &bible).unwrap();

    let cast = Cast {
        version: 1,
        engine: "chatterbox".to_owned(),
        entries: vec![
            CastEntry {
                entity: elena,
                voice: "narrator/female-1".to_owned(),
                pinned: false,
            },
            CastEntry {
                entity: elena_dup,
                voice: "narrator/female-2".to_owned(),
                pinned: false,
            },
        ],
        slots: Vec::new(),
    };
    ws.put(&Unit::Book, &cast).unwrap();

    let script = Script {
        chapter: ch1,
        lines: vec![
            Line {
                id: EventId { chapter: ch1, n: 1 },
                sources: vec![EventId { chapter: ch1, n: 1 }],
                speaker: Speaker::Entity { id: elena },
                text: "Hello there.".to_owned(),
                mood: vec!["calm".to_owned()],
                tokens: Vec::new(),
            },
            Line {
                id: EventId { chapter: ch1, n: 2 },
                sources: vec![EventId { chapter: ch1, n: 2 }],
                speaker: Speaker::Entity {
                    id: elena_dup,
                },
                text: "Wait for me!".to_owned(),
                mood: vec!["urgent".to_owned()],
                tokens: Vec::new(),
            },
            Line {
                id: EventId { chapter: ch1, n: 3 },
                sources: vec![EventId { chapter: ch1, n: 3 }],
                speaker: Speaker::Entity { id: elena },
                text: "Let us go.".to_owned(),
                mood: Vec::new(),
                tokens: Vec::new(),
            },
        ],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    ws.put(&Unit::Chapter { id: ch1 }, &script).unwrap();
    (dir, ws, ch1)
}

#[test]
fn character_index_paginates_segments_and_reports_impact() {
    let (_dir, ws, _ch1) = setup_workspace_with_two_characters();
    let idx = CharacterIndex::build(&ws).unwrap();
    let chars = idx.characters();
    assert_eq!(chars[0].id, "E-1");
    assert_eq!(chars[0].name, "Elena");
    assert_eq!(chars[0].segment_count, 2);

    let page1 = idx.segments("E-1", 0, 1);
    assert_eq!(page1.total, 2);
    assert_eq!(page1.items.len(), 1);
    assert_eq!(page1.items[0].text, "Hello there.");
    assert_eq!(page1.next_cursor, Some(1));

    let page2 = idx.segments("E-1", 1, 1);
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].text, "Let us go.");
    assert_eq!(page2.next_cursor, None);
}

#[test]
fn voice_replace_updates_cast_and_returns_impact() {
    let (_dir, mut ws, _ch1) = setup_workspace_with_two_characters();
    let impact = apply_voice_replace(&mut ws, "E-1", "e-game/princess-1", true).unwrap();
    assert_eq!(impact.affected_segments, 2);
    assert_eq!(impact.affected_chapters, 1);

    let cast: Cast = ws.get(&Unit::Book, Some(StepId::RenderCast)).unwrap().unwrap();
    assert_eq!(cast.version, 2);
    let elena = cast
        .entries
        .iter()
        .find(|e| e.entity.to_string() == "E-1")
        .unwrap();
    assert_eq!(elena.voice, "e-game/princess-1");
    assert!(elena.pinned);

    // Narrator voice replaces the Narrator role slot.
    apply_voice_replace(&mut ws, "narrator", "narrator/narrator-female-1", true).unwrap();
    let idx = CharacterIndex::build(&ws).unwrap();
    let nar = idx.characters().into_iter().find(|c| c.id == "narrator").unwrap();
    assert_eq!(nar.voice.as_deref(), Some("narrator/narrator-female-1"));
}

#[test]
fn character_merge_absorbs_aliases_remaps_scripts_and_blocks_self_merge() {
    let (_dir, mut ws, ch1) = setup_workspace_with_two_characters();
    let idx = CharacterIndex::build(&ws).unwrap();
    assert!(preview_character_merge(&idx, "E-1", "E-1").is_err());

    let preview = preview_character_merge(&idx, "E-2", "E-1").unwrap();
    assert_eq!(preview.affected_segments, 1);
    assert_eq!(preview.affected_chapters, 1);

    let impact = apply_character_merge(&mut ws, "E-2", "E-1").unwrap();
    assert_eq!(impact.affected_segments, 1);

    // Bible absorbed alias and removed duplicate.
    let bible: Bible = ws.get(&Unit::Book, None).unwrap().unwrap();
    assert_eq!(bible.entities.len(), 1);
    assert!(bible.entities[0]
        .names
        .iter()
        .any(|n| n.text == "The Young Girl"));

    // Script remapped all 3 lines to `c1`.
    let script: Script = ws
        .get(&Unit::Chapter { id: ch1 }, Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    assert!(script
        .lines
        .iter()
        .all(|l| speaker_key(&l.speaker) == "E-1"));

    // Cast removed `c2`.
    let cast: Cast = ws.get(&Unit::Book, Some(StepId::RenderCast)).unwrap().unwrap();
    assert_eq!(cast.entries.len(), 1);
    assert_eq!(cast.entries[0].entity.to_string(), "E-1");
}
