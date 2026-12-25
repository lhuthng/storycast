use super::*;
use crate::book::Book;
use crate::contracts::Cast;
use crate::ids::ChapterId;

fn entries(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.join("workspaces"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn creating_a_workspace_writes_its_layout_and_first_events() {
    let root = tempfile::tempdir().unwrap();
    let ws = Workspace::create(root.path(), "mybook").unwrap();
    let at = root.path().join("workspaces").join("mybook");
    assert!(at.join("settings.json").is_file());
    assert!(at.join("ledger.jsonl").is_file());
    assert!(at.join("functions").is_dir());
    assert!(at.join("store").join("text").is_dir());
    assert_eq!(entries(root.path()), ["mybook"]);
    assert_eq!(ws.name(), "mybook");
    assert_eq!(
        ws.settings().get("book.title"),
        Some(&serde_json::json!("mybook"))
    );
    let events = ws.ledger().events();
    assert_eq!(events.len(), 4);
    assert!(matches!(
        &events[0].kind,
        LogKind::Op {
            class: OpClass::Edit,
            op: Op::Edit {
                target: Target::Settings,
                action,
                ..
            },
            ..
        } if action == "create"
    ));
    let names: Vec<&str> = events[1..]
        .iter()
        .map(|event| match &event.kind {
            LogKind::Artifact { record } => record.contract.as_str(),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(names, ["Book", "Bible", "Cast"]);
    assert!(events.windows(2).all(|w| w[1].seq == w[0].seq + 1));
    let book: Book = ws.get(&Unit::Book, None).unwrap().unwrap();
    assert_eq!(book.title, "mybook");
    assert!(book.chapters().is_empty());
    let cast: Cast = ws.get(&Unit::Book, None).unwrap().unwrap();
    assert_eq!(cast.version, 0);
    assert_eq!(Workspace::list(root.path()).unwrap(), ["mybook"]);
    assert!(Workspace::list(tempfile::tempdir().unwrap().path())
        .unwrap()
        .is_empty());
}

#[test]
fn a_workspace_config_is_merged_over_the_defaults() {
    let root = tempfile::tempdir().unwrap();
    let config = serde_json::json!({
        "book": { "title": "My Book" },
        "language": { "target": "vi-VN" },
        "digest": { "progress_chapters": 25 },
        "crawl": {},
        "custom": { "flag": true },
    });
    let ws = Workspace::create_with(root.path(), "mybook", &config).unwrap();
    assert_eq!(
        ws.settings().get("book.title"),
        Some(&serde_json::json!("My Book"))
    );
    assert_eq!(
        ws.settings().get("language.target"),
        Some(&serde_json::json!("vi-VN"))
    );
    assert_eq!(
        ws.settings().get("language.source"),
        Some(&serde_json::json!("auto"))
    );
    assert_eq!(
        ws.settings().get("digest.progress_chapters"),
        Some(&serde_json::json!(25))
    );
    assert_eq!(
        ws.settings().get("crawl.site"),
        Some(&serde_json::json!(""))
    );
    assert_eq!(
        ws.settings().get("custom.flag"),
        Some(&serde_json::json!(true))
    );
    let events = ws.ledger().events();
    assert!(matches!(
        &events[0].kind,
        LogKind::Op {
            op: Op::Edit { action, .. },
            ..
        } if action == "create"
    ));

    let err = Workspace::create_with(root.path(), "other", &serde_json::json!([]))
        .unwrap_err()
        .to_string();
    assert!(err.contains("JSON object"), "{err}");
}

#[test]
fn creating_a_workspace_twice_is_refused() {
    let root = tempfile::tempdir().unwrap();
    drop(Workspace::create(root.path(), "mybook").unwrap());
    let err = Workspace::create(root.path(), "mybook")
        .unwrap_err()
        .to_string();
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(entries(root.path()), ["mybook"]);
}

#[test]
fn a_failed_create_leaves_no_half_made_workspace() {
    let root = tempfile::tempdir().unwrap();
    let staging = root
        .path()
        .join("workspaces")
        .join(format!(".mybook.new-{}", std::process::id()));
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("functions"), b"").unwrap();
    let err = Workspace::create(root.path(), "mybook")
        .unwrap_err()
        .to_string();
    assert!(err.contains("making mybook"), "{err}");
    assert!(entries(root.path()).is_empty(), "{err}");
    assert!(!staging.exists());
}

#[test]
fn a_bad_name_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let long = "x".repeat(65);
    for name in ["", ".hidden", "a/b", "a b", long.as_str()] {
        let err = Workspace::create(root.path(), name)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a workspace name"), "{name:?}: {err}");
        let err = Workspace::open(root.path(), name).unwrap_err().to_string();
        assert!(err.contains("not a workspace name"), "{name:?}: {err}");
    }
    assert!(!root.path().join("workspaces").exists());
    let err = Workspace::open(root.path(), "nothing")
        .unwrap_err()
        .to_string();
    assert!(err.contains("no workspace at"), "{err}");
}

#[test]
fn opening_reads_back_what_was_written() {
    let root = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(root.path(), "mybook").unwrap();
    let mut settings = ws.settings().clone();
    settings
        .set("language.target", serde_json::json!("vi-VN"))
        .unwrap();
    ws.set_settings(settings).unwrap();
    ws.ledger_mut()
        .append(LogKind::Op {
            class: OpClass::Read,
            op: Op::Stop {
                workspace: "mybook".to_owned(),
            },
            result: serde_json::json!(null),
        })
        .unwrap();
    let before = ws.ledger().events().len();
    assert_eq!(before, 5);
    let text = fs::read_to_string(
        root.path()
            .join("workspaces")
            .join("mybook")
            .join("settings.json"),
    )
    .unwrap();
    assert!(text.contains("\"vi-VN\""));
    drop(ws);
    let ws = Workspace::open(root.path(), "mybook").unwrap();
    assert_eq!(ws.name(), "mybook");
    assert_eq!(
        ws.settings().get("language.target"),
        Some(&serde_json::json!("vi-VN"))
    );
    assert_eq!(ws.ledger().events().len(), before);
    assert!(ws.store().has(
        BlobKind::Text,
        &sha256(&serde_json::to_vec(&Book::empty("mybook")).unwrap())
    ));
}

#[test]
fn put_keys_an_artifact_on_its_content_and_writes_the_same_content_once() {
    let root = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(root.path(), "mybook").unwrap();
    let before = ws.ledger().events().len();
    let chapter = Unit::Chapter {
        id: ChapterId::from_url("https://e.com/1"),
    };
    let cast = Cast {
        version: 1,
        engine: "a-engine".to_owned(),
        entries: Vec::new(),
        slots: Vec::new(),
    };
    let record = ws.put(&chapter, &cast).unwrap();
    assert_eq!(record.contract, "Cast");
    assert_eq!(record.version, [1, 0]);
    assert_eq!(record.unit, chapter);
    assert_eq!(record.step, None);
    assert_eq!(record.attempt, 0);
    assert_eq!(record.status, Status::Accepted);
    assert_eq!(record.hash, sha256(&serde_json::to_vec(&cast).unwrap()));
    assert_eq!(record.key, artifact_key("Cast", 1, &[], record.hash, None));
    assert_eq!(ws.ledger().events().len(), before + 1);
    assert_eq!(ws.put(&chapter, &cast).unwrap(), record);
    assert_eq!(ws.ledger().events().len(), before + 1);
    let read: Cast = ws.get(&chapter, None).unwrap().unwrap();
    assert_eq!(read, cast);
    assert!(ws
        .get::<Cast>(
            &Unit::Part {
                id: crate::ids::PartId {
                    chapter: ChapterId::from_url("https://e.com/1"),
                    index: 0,
                },
            },
            None
        )
        .unwrap()
        .is_none());
    let next = ws.put(&chapter, &Cast { version: 2, ..cast }).unwrap();
    assert_ne!(next.hash, record.hash);
    assert_eq!(ws.ledger().events().len(), before + 2);
    assert_eq!(ws.get::<Cast>(&chapter, None).unwrap().unwrap().version, 2);
}

#[test]
fn seed_stores_an_artifact_as_a_step_wrote_it() {
    let root = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(root.path(), "mybook").unwrap();
    let chapter = ChapterId::from_url("https://e.com/1");
    let unit = Unit::Chapter { id: chapter };
    let result = crate::contracts::CrawlResult {
        chapter,
        url: "https://e.com/1".to_owned(),
        title: "One".to_owned(),
        text: "Text.".to_owned(),
        language: "en".to_owned(),
    };
    let record = ws
        .seed(crate::steps::StepId::CrawlExtract, &unit, &result)
        .unwrap();
    assert_eq!(record.step, Some(crate::steps::StepId::CrawlExtract));
    assert_eq!(record.attempt, 0);
    assert_eq!(record.status, Status::Accepted);
    assert_eq!(
        record.key,
        artifact_key("CrawlResult", 1, &[], record.hash, None)
    );
    // The same content again writes nothing.
    let events = ws.ledger().events().len();
    assert_eq!(
        ws.seed(crate::steps::StepId::CrawlExtract, &unit, &result)
            .unwrap(),
        record
    );
    assert_eq!(ws.ledger().events().len(), events);
    let read: crate::contracts::CrawlResult = ws
        .get(&unit, Some(crate::steps::StepId::CrawlExtract))
        .unwrap()
        .unwrap();
    assert_eq!(read, result);
}

#[test]
fn a_chapter_is_found_by_id_or_by_its_place() {
    let root = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(root.path(), "mybook").unwrap();
    let mut book: Book = ws.get(&Unit::Book, None).unwrap().unwrap();
    let ids: Vec<ChapterId> = ["https://e.com/1", "https://e.com/2"]
        .iter()
        .map(|url| ChapterId::from_url(url))
        .collect();
    book.tree = ids
        .iter()
        .enumerate()
        .map(|(i, id)| crate::book::Node {
            id: crate::book::NodeId::Chapter { id: *id },
            kind: crate::book::NodeKind::Chapter,
            ordinal: i as u32 + 1,
            title: format!("Chapter {}", i + 1),
            url: Some(format!("https://e.com/{}", i + 1)),
            chapter: None,
            children: Vec::new(),
        })
        .collect();
    ws.put(&Unit::Book, &book).unwrap();
    assert_eq!(ws.chapter("2").unwrap(), ids[1]);
    assert_eq!(ws.chapter(&ids[0].to_string()).unwrap(), ids[0]);
    assert_eq!(ws.chapter("1").unwrap(), ids[0]);
    for text in ["3", "0", "x", &"f".repeat(32)] {
        let err = ws.chapter(text).unwrap_err().to_string();
        assert!(err.contains("no chapter"), "{text}: {err}");
    }
}

#[test]
fn a_new_workspace_starts_with_a_functions_folder_and_no_manifest() {
    let root = tempfile::tempdir().unwrap();
    Workspace::create(root.path(), "mybook").unwrap();
    let functions = root
        .path()
        .join("workspaces")
        .join("mybook")
        .join("functions");
    assert!(functions.is_dir());
    assert!(!functions.join("manifest.lua").exists());
}

#[test]
fn standalone_workspace_writes_and_opens_via_storycast_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("my-standalone-book");
    let ws = Workspace::create_at(
        &target,
        "my-standalone-book",
        &serde_json::json!({ "book": { "title": "My Standalone Book" } }),
    )
    .unwrap();
    let desc_file = target.join("my-standalone-book.storycast");
    assert!(desc_file.is_file());
    let reopened = Workspace::open_descriptor(&desc_file).unwrap();
    assert_eq!(reopened.dir(), ws.dir());
    assert_eq!(
        reopened.settings().get("book.title").and_then(|v| v.as_str()),
        Some("My Standalone Book")
    );
}
