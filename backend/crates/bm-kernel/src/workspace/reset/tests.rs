use super::*;
use crate::book::Book;
use crate::contracts::{
    Cast, CastEntry, ChapterAudio, ChapterText, CrawlResult, Page, RawPage, Script, SourceText,
};
use crate::ids::{ChapterId, EntityId, Unit};
use crate::ledger::LogKind;
use crate::steps::StepId;
use crate::store::{BlobKind, BlobRef};
use bm_protocol::ConductorLock;

fn chapter_unit(url: &str) -> Unit {
    Unit::Chapter {
        id: ChapterId::from_url(url),
    }
}

fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

fn lock(pid: u32, workspace: &str) -> ConductorLock {
    ConductorLock {
        pid,
        port: 4242,
        auth_token: "token".to_owned(),
        interface: 1,
        version: "0".to_owned(),
        git_sha: "0".to_owned(),
        workspace: workspace.to_owned(),
    }
}

#[test]
fn full_reset_wipes_ledger_store_output_logs_and_takes_but_keeps_settings_and_scripts() {
    let root = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create_with(
        root.path(),
        "mybook",
        &json!({
            "book": { "title": "My Book" },
            "language": { "target": "vi-VN" },
            "custom": { "flag": true },
        }),
    )
    .unwrap();
    let dir = ws.dir().to_path_buf();
    let mut settings = ws.settings().clone();
    settings.set("takes.salts", json!({"c1:1": 3})).unwrap();
    settings.set("takes.pinned", json!({"c1:1": "take-hash"})).unwrap();
    ws.set_settings(settings).unwrap();
    ws.secrets_mut().set("api_key", "secret-value").unwrap();
    let body = ws.store().put(BlobKind::Text, b"<html>one</html>").unwrap();
    let unit = chapter_unit("https://e.com/1");
    let raw = RawPage {
        pages: vec![Page {
            url: "https://e.com/1".to_owned(),
            status: 200,
            headers: Vec::new(),
            body,
        }],
    };
    ws.seed(StepId::CrawlFetch, &unit, &raw).unwrap();
    fs::write(dir.join("functions").join("local.lua"), "-- local").unwrap();
    fs::create_dir_all(dir.join("output")).unwrap();
    fs::write(dir.join("output").join("book.mp3"), b"audio").unwrap();
    fs::create_dir_all(dir.join("logs")).unwrap();
    fs::write(dir.join("logs").join("conductor.jsonl"), b"log").unwrap();
    let storycast = dir.join("mybook.storycast");
    assert!(storycast.is_file());
    drop(ws);

    let summary = reset(root.path(), "mybook", ResetOptions::default()).unwrap();
    assert_eq!(summary.workspace, "mybook");
    assert_eq!(summary.kept_cast, 0);
    assert_eq!(summary.kept_crawl, 0);
    assert_eq!(summary.kept_records, 0);
    assert!(!dir.join("ledger.jsonl").exists());
    assert!(!dir.join("store").exists());
    assert!(!dir.join("output").exists());
    assert!(!dir.join("logs").exists());
    assert!(!dir.join(".conductor.lock").exists());
    assert!(dir.join("settings.json").is_file());
    assert!(dir.join("functions").join("local.lua").is_file());
    assert!(storycast.is_file());
    assert!(crate::secret_has(root.path(), "mybook", "api_key").unwrap());
    for name in ["ledger.jsonl", "store", "output", "logs"] {
        assert!(
            summary.removed.contains(&name.to_owned()),
            "{name}: {:?}",
            summary.removed
        );
    }
    let ws = Workspace::open(root.path(), "mybook").unwrap();
    assert_eq!(ws.settings().get("book.title"), Some(&json!("My Book")));
    assert_eq!(ws.settings().get("language.target"), Some(&json!("vi-VN")));
    assert_eq!(ws.settings().get("custom.flag"), Some(&json!(true)));
    assert_eq!(ws.settings().get("takes.salts"), Some(&json!({})));
    assert_eq!(ws.settings().get("takes.pinned"), Some(&json!({})));
    assert!(ws.ledger().events().is_empty());
    assert_eq!(ws.secrets().get("api_key").as_deref(), Some("secret-value"));
}

#[test]
fn keep_cast_preserves_the_latest_cast_and_drops_other_artifacts() {
    let root = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(root.path(), "mybook").unwrap();
    let unit = chapter_unit("https://e.com/1");
    let raw_record = ws
        .seed(StepId::CrawlFetch, &unit, &RawPage { pages: Vec::new() })
        .unwrap();
    let orphan = ws.store().put(BlobKind::Text, b"orphan").unwrap();
    let cast = Cast {
        version: 3,
        engine: "edge".to_owned(),
        entries: vec![CastEntry {
            entity: EntityId(1),
            voice: "pack/voice-a".to_owned(),
            pinned: true,
        }],
        slots: Vec::new(),
    };
    let cast_record = ws
        .seed(StepId::RenderCast, &Unit::Book, &cast)
        .unwrap();
    let mut settings = ws.settings().clone();
    settings.set("takes.salts", json!({"x:1": 2})).unwrap();
    settings.set("takes.pinned", json!({"x:1": "pin"})).unwrap();
    ws.set_settings(settings).unwrap();
    drop(ws);

    let summary = reset(
        root.path(),
        "mybook",
        ResetOptions {
            keep_cast: true,
            keep_crawl: false,
        },
    )
    .unwrap();
    assert_eq!(summary.kept_cast, 1);
    assert_eq!(summary.kept_crawl, 0);
    assert_eq!(summary.kept_records, 1);
    let ws = Workspace::open(root.path(), "mybook").unwrap();
    let events = ws.ledger().events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].seq, 1);
    let LogKind::Artifact { record } = &events[0].kind else {
        panic!("expected an artifact event");
    };
    assert_eq!(record.contract, "Cast");
    assert_eq!(record.hash, cast_record.hash);
    assert_eq!(record.step, Some(StepId::RenderCast));
    let read: Cast = ws
        .get(&Unit::Book, Some(StepId::RenderCast))
        .unwrap()
        .unwrap();
    assert_eq!(read, cast);
    assert!(ws
        .ledger()
        .latest("RawPage", &unit, Some(StepId::CrawlFetch))
        .is_none());
    assert_eq!(ws.settings().get("takes.salts"), Some(&json!({})));
    assert_eq!(ws.settings().get("takes.pinned"), Some(&json!({})));
    assert!(!ws.store().has(BlobKind::Text, &raw_record.hash));
    assert!(!ws.store().has(BlobKind::Text, &orphan.hash));
}

#[test]
fn keep_crawl_preserves_crawl_artifacts_and_blobs_with_fresh_seqs() {
    let root = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(root.path(), "mybook").unwrap();
    let dir = ws.dir().to_path_buf();
    let chapter = ChapterId::from_url("https://e.com/1");
    let unit = Unit::Chapter { id: chapter };
    let book = Book {
        title: "Crawl Book".to_owned(),
        source: "https://e.com".to_owned(),
        tree: Vec::new(),
    };
    let card_record = ws
        .seed(StepId::CrawlDiscover, &Unit::Book, &book)
        .unwrap();
    let body: BlobRef = ws
        .store()
        .put(BlobKind::Text, b"<html>chapter one</html>")
        .unwrap();
    let raw = RawPage {
        pages: vec![Page {
            url: "https://e.com/1".to_owned(),
            status: 200,
            headers: Vec::new(),
            body,
        }],
    };
    let raw_record = ws.seed(StepId::CrawlFetch, &unit, &raw).unwrap();
    let crawl = CrawlResult {
        chapter,
        url: "https://e.com/1".to_owned(),
        title: "One".to_owned(),
        text: "Text.".to_owned(),
        language: "en".to_owned(),
    };
    ws.seed(StepId::CrawlExtract, &unit, &crawl).unwrap();
    let source = SourceText {
        chapter,
        title: "One".to_owned(),
        language: "en".to_owned(),
        paragraphs: vec!["Text.".to_owned()],
    };
    let source_record = ws.seed(StepId::CrawlClean, &unit, &source).unwrap();
    let text = ChapterText {
        chapter,
        language: "en".to_owned(),
        paragraphs: vec!["Text.".to_owned()],
        edits: Vec::new(),
    };
    let text_record = ws.seed(StepId::DigestRepair, &unit, &text).unwrap();

    let script = Script {
        chapter,
        lines: Vec::new(),
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    let script_record = ws.seed(StepId::DigestAssemble, &unit, &script).unwrap();
    let cast = Cast {
        version: 1,
        engine: "edge".to_owned(),
        entries: Vec::new(),
        slots: Vec::new(),
    };
    let cast_record = ws
        .seed(StepId::RenderCast, &Unit::Book, &cast)
        .unwrap();
    let audio_blob = ws.store().put(BlobKind::Audio, b"mixed-audio").unwrap();
    let audio = ChapterAudio {
        chapter,
        audio: audio_blob,
        format: "mp3".to_owned(),
        duration: 1.0,
    };
    let audio_record = ws.seed(StepId::MergeMix, &unit, &audio).unwrap();

    let mut settings = ws.settings().clone();
    settings.set("takes.salts", json!({"c:1": 7})).unwrap();
    settings.set("takes.pinned", json!({"c:1": "pin"})).unwrap();
    ws.set_settings(settings).unwrap();
    fs::create_dir_all(dir.join("output")).unwrap();
    fs::write(dir.join("output").join("book.mp3"), b"audio").unwrap();
    fs::create_dir_all(dir.join("logs")).unwrap();
    fs::write(dir.join("logs").join("conductor.jsonl"), b"log").unwrap();
    drop(ws);

    let summary = reset(
        root.path(),
        "mybook",
        ResetOptions {
            keep_cast: false,
            keep_crawl: true,
        },
    )
    .unwrap();
    assert_eq!(summary.kept_cast, 0);
    assert_eq!(summary.kept_crawl, 5);
    assert_eq!(summary.kept_records, 5);
    assert!(!dir.join("output").exists());
    assert!(!dir.join("logs").exists());

    let ws = Workspace::open(root.path(), "mybook").unwrap();
    let events = ws.ledger().events();
    assert_eq!(events.len(), 5);
    for (i, event) in events.iter().enumerate() {
        assert_eq!(event.seq, i as u64 + 1);
    }
    let mut contracts: Vec<&str> = Vec::new();
    for event in events {
        let LogKind::Artifact { record } = &event.kind else {
            panic!("expected an artifact event");
        };
        contracts.push(record.contract.as_str());
        assert_eq!(record.status, crate::ledger::Status::Accepted);
        assert!(CRAWL_CONTRACTS.contains(&record.contract.as_str()));
    }
    contracts.sort_unstable();
    assert_eq!(
        contracts,
        ["Book", "ChapterText", "CrawlResult", "RawPage", "SourceText"]
    );
    let kept_book: Book = ws
        .get(&Unit::Book, Some(StepId::CrawlDiscover))
        .unwrap()
        .unwrap();
    assert_eq!(kept_book, book);
    let kept_raw: RawPage = ws
        .get(&unit, Some(StepId::CrawlFetch))
        .unwrap()
        .unwrap();
    assert_eq!(kept_raw, raw);
    assert_eq!(
        ws.store().get(BlobKind::Text, &body.hash).unwrap(),
        b"<html>chapter one</html>"
    );
    for hash in [
        &card_record.hash,
        &raw_record.hash,
        &source_record.hash,
        &text_record.hash,
    ] {
        assert!(ws.store().has(BlobKind::Text, hash));
    }
    assert!(!ws.store().has(BlobKind::Text, &script_record.hash));
    assert!(!ws.store().has(BlobKind::Text, &cast_record.hash));
    assert!(!ws.store().has(BlobKind::Text, &audio_record.hash));
    assert!(!ws.store().has(BlobKind::Audio, &audio_blob.hash));
    assert!(ws.ledger().latest("Script", &unit, Some(StepId::DigestAssemble)).is_none());
    assert!(ws.ledger().latest("Cast", &Unit::Book, Some(StepId::RenderCast)).is_none());
    assert!(ws.ledger().latest("ChapterAudio", &unit, Some(StepId::MergeMix)).is_none());
    assert_eq!(ws.settings().get("takes.salts"), Some(&json!({})));
    assert_eq!(ws.settings().get("takes.pinned"), Some(&json!({})));
}

#[test]
fn reset_refuses_when_a_live_conductor_lock_is_present() {
    let root = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(root.path(), "mybook").unwrap();
    let dir = ws.dir().to_path_buf();
    let unit = chapter_unit("https://e.com/1");
    ws.seed(StepId::CrawlFetch, &unit, &RawPage { pages: Vec::new() })
        .unwrap();
    let before = ws.ledger().events().len();
    drop(ws);
    lock(std::process::id(), "mybook").write(&dir).unwrap();

    let err = reset(root.path(), "mybook", ResetOptions::default())
        .unwrap_err()
        .to_string();
    assert!(err.contains("live conductor"), "{err}");
    assert!(err.contains(".conductor.lock"), "{err}");
    assert!(dir.join("ledger.jsonl").is_file());
    assert!(dir.join("store").is_dir());
    assert!(dir.join(".conductor.lock").is_file());
    let ws = Workspace::open(root.path(), "mybook").unwrap();
    assert_eq!(ws.ledger().events().len(), before);
}

#[test]
fn reset_clears_a_stale_conductor_lock() {
    let root = tempfile::tempdir().unwrap();
    let ws = Workspace::create(root.path(), "mybook").unwrap();
    let dir = ws.dir().to_path_buf();
    drop(ws);
    lock(dead_pid(), "mybook").write(&dir).unwrap();
    assert!(dir.join(".conductor.lock").is_file());

    let summary = reset(root.path(), "mybook", ResetOptions::default()).unwrap();
    assert!(!dir.join(".conductor.lock").exists());
    assert!(summary
        .removed
        .contains(&".conductor.lock".to_owned()));
}
