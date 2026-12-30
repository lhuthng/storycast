use super::*;
use crate::book::{Book, Node, NodeId, NodeKind};
use crate::contracts::{
    Event, EventType, Line, PreparedPart, RawPage, Script, SoundCues, SourceText, StagedPart,
};
use crate::ids::{ChapterId, EventId, PartId, Speaker};
use crate::ledger::ArtifactRecord;
use crate::runner::Runner;
use crate::testkit::{kinds, prose, unit, Answer, Rig, Server, PAGE, POST, PRE, TEXT};
use serde_json::json;

#[test]
fn a_packet_holds_the_files_the_settings_the_inputs_and_the_lines_the_job_starts_from() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    rig.function("note", PRE);
    let (ws, pool) = rig.open();
    let root = rig.root.path();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();

    let plan = schedule::plan(&ws, &pool, None, None, StepId::CrawlClean).unwrap();
    let job = plan
        .jobs
        .iter()
        .find(|job| job.unit == unit(id) && job.step == StepId::CrawlClean)
        .unwrap();
    assert_eq!(packet.key, job.key.unwrap());

    let bundles: Vec<&Entry> = packet
        .entries
        .iter()
        .filter(|entry| entry.kind == BlobKind::Bundle && !entry.id.ends_with("/.keep"))
        .collect();
    let workspace = root.join("workspaces").join("mybook");
    let expected = [
        (
            "library/scripts/core/1.0.0/functions/assemble.lua",
            root.join("library")
                .join("scripts")
                .join("core")
                .join("1.0.0")
                .join("functions")
                .join("assemble.lua"),
        ),
        (
            "library/scripts/core/1.0.0/functions/cast.lua",
            root.join("library")
                .join("scripts")
                .join("core")
                .join("1.0.0")
                .join("functions")
                .join("cast.lua"),
        ),
        (
            "library/scripts/core/1.0.0/functions/clean.lua",
            root.join("library")
                .join("scripts")
                .join("core")
                .join("1.0.0")
                .join("functions")
                .join("clean.lua"),
        ),
        (
            "library/scripts/core/1.0.0/functions/lines.lua",
            root.join("library")
                .join("scripts")
                .join("core")
                .join("1.0.0")
                .join("functions")
                .join("lines.lua"),
        ),
        (
            "library/scripts/core/1.0.0/functions/mix.lua",
            root.join("library")
                .join("scripts")
                .join("core")
                .join("1.0.0")
                .join("functions")
                .join("mix.lua"),
        ),
        (
            "library/scripts/core/1.0.0/functions/prepare.lua",
            root.join("library")
                .join("scripts")
                .join("core")
                .join("1.0.0")
                .join("functions")
                .join("prepare.lua"),
        ),
        (
            "library/scripts/core/1.0.0/functions/sound_takes.lua",
            root.join("library")
                .join("scripts")
                .join("core")
                .join("1.0.0")
                .join("functions")
                .join("sound_takes.lua"),
        ),
        (
            "workspace/functions/note.lua",
            workspace.join("functions").join("note.lua"),
        ),
    ];
    assert_eq!(bundles.len(), expected.len());
    for (entry, (wanted_id, path)) in bundles.iter().zip(expected) {
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(entry.id, wanted_id);
        assert_eq!(entry.hash, sha256(&bytes));
        assert_eq!(entry.size, bytes.len() as u64);
    }

    let settings = std::fs::read(workspace.join("settings.json")).unwrap();
    let settings_entry = packet
        .entries
        .iter()
        .find(|entry| entry.id == "settings")
        .unwrap();
    assert_eq!(settings_entry.kind, BlobKind::Text);
    assert_eq!(settings_entry.hash, sha256(&settings));

    let crawl = ws.ledger().current("CrawlResult", &unit(id)).unwrap().hash;
    let book = ws.ledger().current("Book", &Unit::Book).unwrap().hash;
    let bible = ws.ledger().current("Bible", &Unit::Book).unwrap().hash;
    let cast = ws.ledger().current("Cast", &Unit::Book).unwrap().hash;
    let stored: Vec<&Entry> = packet
        .entries
        .iter()
        .filter(|entry| entry.kind == BlobKind::Text && entry.id != "settings")
        .collect();
    assert_eq!(stored.len(), 4);
    for (entry, hash) in stored.iter().zip([crawl, book, bible, cast]) {
        assert_eq!(entry.id, hash.to_string());
        assert_eq!(entry.hash, hash);
        assert_eq!(
            entry.size,
            std::fs::metadata(ws.store().path(BlobKind::Text, &hash))
                .unwrap()
                .len()
        );
    }

    let mut seen = std::collections::HashSet::new();
    for entry in &packet.entries {
        assert!(
            seen.insert((entry.kind, entry.hash)),
            "duplicate {}",
            entry.id
        );
    }

    let expected_events: Vec<LogKind> = ws
        .ledger()
        .events()
        .iter()
        .map(|event| event.kind.clone())
        .filter(|kind| !matches!(kind, LogKind::Op { .. }))
        .collect();
    assert_eq!(packet.events, expected_events);
    assert!(packet.events.iter().any(
        |kind| matches!(kind, LogKind::Artifact { record } if record.contract == "CrawlResult")
    ));
}

#[test]
fn a_packet_carries_the_adapter_vocabulary_and_bound_pack_assets() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    rig.adapter_vocab("en", "return { anonymous = {} }\n");
    rig.setting("language.target", json!("en"));
    let hash = sha256(b"clip");
    let lua = format!(
        "return {{ {{ id = \"forest\", mode = \"bed\", tags = {{ \"forest\" }}, files = {{ {{ hash = \"{hash}\", duration = 1 }} }} }} }}\n"
    );
    let asset = format!("assets/files/{hash}");
    rig.pack(
        "sound",
        &[
            ("assets/sounds.lua", lua.as_str()),
            (asset.as_str(), "clip"),
        ],
    );
    rig.setting("sound.packs", json!(["sound"]));
    let clip = sha256(b"voice-clip");
    let voices = rig.voice_pack(
        "vi",
        &format!(
            "return {{ name = \"vi\", language = \"vi-VN\", voices = {{ {{ id = \"linh\", tags = {{ \"female\" }}, clips = {{ {{ hash = \"{clip}\", format = \"wav\" }} }} }} }} }}\n"
        ),
    );
    std::fs::write(voices.join("clips").join(clip.to_string()), b"voice-clip").unwrap();
    rig.setting("casting.voice_packs", json!(["vi"]));
    let library = rig.root.path().join("library");
    let (ws, chain) = schedule::open(rig.root.path(), &library, "mybook").unwrap();
    let ids_of = |step: StepId| -> Vec<String> {
        let mut entries = Vec::new();
        super::origins::add(&ws, &chain, step, &unit(id), &mut entries).unwrap();
        entries.into_iter().map(|entry| entry.id).collect()
    };
    let clean_ids = ids_of(StepId::CrawlClean);
    assert!(
        clean_ids
            .iter()
            .any(|id| id == "origins/adapters/en/manifest.lua"),
        "crawl.clean needs adapter manifest for Chain::load"
    );
    assert!(
        clean_ids
            .iter()
            .any(|id| id == "origins/packs/sound/manifest.lua"),
        "crawl.clean needs pack manifest for Chain::load"
    );
    assert!(
        clean_ids
            .iter()
            .all(|id| !id.starts_with("origins/engines/")
                && !id.starts_with("origins/voices/")
                && !id.contains("assets/files/")),
        "crawl.clean should not carry engines, voices, or sound clip blobs, got {clean_ids:?}"
    );
    let sound_ids = ids_of(StepId::DigestSound);
    for wanted in [
        "origins/adapters/en/manifest.lua",
        "origins/adapters/en/vocab.lua",
        "origins/packs/sound/manifest.lua",
        "origins/packs/sound/assets/sounds.lua",
    ] {
        assert!(sound_ids.iter().any(|id| id == wanted), "missing {wanted}");
    }
    assert!(
        !sound_ids.iter().any(|id| id == &format!("origins/packs/sound/{asset}")),
        "digest.sound should not carry sound clip blobs"
    );
    assert!(
        !sound_ids.iter().any(|id| id.starts_with("origins/voices/")),
        "digest.sound should not carry voice packs"
    );
    let render_sound_ids = ids_of(StepId::RenderSound);
    assert!(
        render_sound_ids.iter().any(|id| id == &format!("origins/packs/sound/{asset}")),
        "render.sound should carry matched sound clip blobs"
    );
    let cast_ids = ids_of(StepId::RenderCast);
    for wanted in [
        "origins/voices/vi/manifest.lua".to_owned(),
        format!("origins/voices/vi/clips/{clip}"),
    ] {
        assert!(cast_ids.contains(&wanted), "missing {wanted}");
    }
    assert!(
        !cast_ids.iter().any(|id| id.contains("assets/files/")),
        "render.cast should not carry sound clip blobs"
    );
    let packet = packet(&ws, &chain, &unit(id), StepId::CrawlClean).unwrap();
    let source = AtHand::with_origins(&ws, chain.library_root(), chain.origins_root());
    let (done, blobs) = execute(&packet, &source).unwrap();
    assert_eq!(done.outcome, Outcome::Next);
    assert!(!blobs.is_empty());
}

#[test]
fn a_job_run_from_a_packet_writes_what_a_job_run_in_place_writes() {
    let first = Rig::new();
    let id = first.chapter("https://x/1", "One", "Hello.");
    first.function("post", POST);
    let (mut ws, pool) = first.open();
    let mut runner = Runner::new(&mut ws, &pool).unwrap();
    let outcome = runner.run(StepId::CrawlClean, &unit(id)).unwrap();
    let logs = runner.logs_out();
    drop(runner);

    let second = Rig::new();
    let same = second.chapter("https://x/1", "One", "Hello.");
    second.function("post", POST);
    let (mut other, other_pool) = second.open();
    let packet = packet(&other, &other_pool, &unit(same), StepId::CrawlClean).unwrap();
    let (done, blobs) = {
        let source = AtHand::new(&other, other_pool.library_root());
        execute(&packet, &source).unwrap()
    };
    assert!(publish(&mut other, &packet, &done, &blobs).unwrap());

    assert_eq!(done.outcome, outcome);
    assert_eq!(kinds(other.ledger().events()), kinds(ws.ledger().events()));
    assert_eq!(done.logs, logs);
    let first_text: SourceText = ws
        .get(&unit(id), Some(StepId::CrawlClean))
        .unwrap()
        .unwrap();
    let second_text: SourceText = other
        .get(&unit(same), Some(StepId::CrawlClean))
        .unwrap()
        .unwrap();
    assert_eq!(first_text, second_text);
}

#[test]
fn a_worker_cache_is_a_source() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    rig.function("note", PRE);
    let (ws, pool) = rig.open();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let hand = AtHand::new(&ws, pool.library_root());
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), 1_000_000);
    for entry in &packet.entries {
        let bytes = hand.blob(entry).unwrap();
        cache.put(entry.kind, &bytes).unwrap();
    }
    for entry in &packet.entries {
        assert_eq!(
            Source::blob(&cache, entry).unwrap(),
            hand.blob(entry).unwrap()
        );
    }
}

#[test]
fn publish_appends_the_lines_once_and_stores_the_blobs() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    rig.function("post", POST);
    let (mut ws, pool) = rig.open();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let (done, blobs) = {
        let source = AtHand::new(&ws, pool.library_root());
        execute(&packet, &source).unwrap()
    };
    assert!(publish(&mut ws, &packet, &done, &blobs).unwrap());
    let events = ws.ledger().events();
    let tail = &events[events.len() - done.events.len()..];
    let tail_kinds: Vec<LogKind> = tail.iter().map(|event| event.kind.clone()).collect();
    assert_eq!(tail_kinds, done.events);
    for (entry, bytes) in &blobs {
        assert_eq!(ws.store().get(entry.kind, &entry.hash).unwrap(), *bytes);
    }
    let count = events.len();
    assert!(!publish(&mut ws, &packet, &done, &blobs).unwrap());
    assert_eq!(ws.ledger().events().len(), count);
}

#[test]
fn publish_refuses_the_result_of_a_superseded_job() {
    let first = Rig::new();
    let id = first.chapter("https://x/1", "One", "Hello.");
    first.function("post", POST);
    let (ws, pool) = first.open();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let (done, blobs) = {
        let source = AtHand::new(&ws, pool.library_root());
        execute(&packet, &source).unwrap()
    };

    let second = Rig::new();
    let same = second.chapter("https://x/1", "One", "Hello.");
    second.function("post", POST);
    let (mut other, other_pool) = second.open();
    {
        let mut runner = Runner::new(&mut other, &other_pool).unwrap();
        runner.run(StepId::CrawlClean, &unit(same)).unwrap();
    }
    let before = other.ledger().events().to_vec();
    assert!(!publish(&mut other, &packet, &done, &blobs).unwrap());
    assert_eq!(other.ledger().events(), before.as_slice());
}

#[test]
fn publish_refuses_an_artifact_under_another_key() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    rig.function("post", POST);
    let (mut ws, pool) = rig.open();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let (mut done, blobs) = {
        let source = AtHand::new(&ws, pool.library_root());
        execute(&packet, &source).unwrap()
    };
    let other: Key = "11".repeat(32).parse().unwrap();
    for kind in &mut done.events {
        if let LogKind::Artifact { record } = kind {
            if record.status == Status::Accepted
                && record.unit == packet.unit
                && record.step == Some(packet.step)
            {
                record.key = other;
            }
        }
    }
    let err = publish(&mut ws, &packet, &done, &blobs)
        .unwrap_err()
        .to_string();
    assert!(err.contains("under another key"), "{err}");
}

#[test]
fn publish_refuses_a_blob_that_is_not_what_it_says() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    rig.function("post", POST);
    let (mut ws, pool) = rig.open();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let (done, blobs) = {
        let source = AtHand::new(&ws, pool.library_root());
        execute(&packet, &source).unwrap()
    };
    let mut bad = blobs.clone();
    bad[0].1 = b"zzz".to_vec();
    let err = publish(&mut ws, &packet, &done, &bad)
        .unwrap_err()
        .to_string();
    assert!(err.contains("a blob arrived as"), "{err}");
}

#[test]
fn a_job_that_cannot_be_built_says_what_is_missing() {
    let rig = Rig::new();
    let (mut ws, pool) = rig.open();
    let id = ChapterId::from_url("https://x/1");
    let mut book: Book = ws.get(&Unit::Book, None).unwrap().unwrap();
    book.tree.push(Node {
        id: NodeId::Chapter { id },
        kind: NodeKind::Chapter,
        ordinal: 1,
        title: "One".to_owned(),
        url: Some("https://x/1".to_owned()),
        chapter: None,
        children: Vec::new(),
    });
    ws.put(&Unit::Book, &book).unwrap();
    let err = packet(&ws, &pool, &unit(id), StepId::CrawlClean)
        .unwrap_err()
        .to_string();
    assert!(err.contains("no CrawlResult for chapter"), "{err}");
}

#[test]
fn a_file_entry_cannot_escape_its_place() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    rig.function("note", PRE);
    let (ws, pool) = rig.open();
    let mut packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let bytes = b"escape".to_vec();
    packet.entries.push(Entry {
        kind: BlobKind::Bundle,
        id: "library/../../outside.lua".to_owned(),
        hash: sha256(&bytes),
        size: bytes.len() as u64,
    });
    let source = AtHand::new(&ws, pool.library_root());
    let err = execute(&packet, &source).unwrap_err().to_string();
    assert!(err.contains("is not a place a job's file may go"), "{err}");
}

#[test]
fn a_job_that_broke_is_a_config_failure_named_job_broke() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    let (mut ws, pool) = rig.open();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let done = broke(&packet, "disk full");
    let Outcome::Fail(failure) = &done.outcome else {
        panic!("{:?}", done.outcome);
    };
    assert_eq!(failure.kind, FailureKind::Config);
    assert_eq!(failure.code, "job_broke");
    assert_eq!(failure.why, "disk full");
    assert_eq!(failure.blame, StepId::CrawlClean);
    assert_eq!(failure.attempt, 0);
    assert_eq!(done.events.len(), 1);
    assert!(matches!(&done.events[0], LogKind::Failed { .. }));
    assert!(done.logs.is_empty());
    assert!(publish(&mut ws, &packet, &done, &[]).unwrap());
    let last = ws.ledger().events().last().unwrap();
    assert_eq!(last.kind, done.events[0]);
}

#[test]
fn two_files_with_the_same_bytes_are_both_in_the_packet() {
    let rig = Rig::new();
    let id = rig.chapter("https://x/1", "One", "Hello.");
    let library = "return {}\n";
    let core = rig
        .root
        .path()
        .join("library")
        .join("scripts")
        .join("core")
        .join("1.0.0")
        .join("functions");
    fs::create_dir_all(&core).unwrap();
    fs::write(core.join("lib.lua"), library).unwrap();
    rig.opt_in("lib", library);
    let (ws, pool) = rig.open();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlClean).unwrap();
    let ids: Vec<&str> = packet
        .entries
        .iter()
        .filter(|entry| entry.kind == BlobKind::Bundle)
        .map(|entry| entry.id.as_str())
        .collect();
    assert!(
        ids.contains(&"library/scripts/core/1.0.0/functions/lib.lua"),
        "{ids:?}"
    );
    assert!(ids.contains(&"workspace/functions/lib.lua"), "{ids:?}");
}

#[test]
fn a_packet_carries_the_blobs_its_input_refers_to() {
    let server = Server::start(|_| {
        vec![Answer::page(
            "/b/1",
            &prose("<p>Dòng một.</p><p>Dòng hai.</p>"),
        )]
    });
    let rig = Rig::new();
    let url = format!("{}/b/1", server.base);
    let site = format!("{}/b", server.base);
    let id = rig.chapter(&url, "One", "One.");
    rig.crawler(&[
        ("functions/fetch.lua", PAGE),
        ("functions/extract.lua", TEXT),
    ]);
    rig.crawl_to(&site);
    let (mut ws, pool) = rig.open();
    let outcome = Runner::new(&mut ws, &pool)
        .unwrap()
        .run(StepId::CrawlFetch, &unit(id))
        .unwrap();
    assert_eq!(outcome, Outcome::Next);
    let raw: RawPage = ws
        .get(&unit(id), Some(StepId::CrawlFetch))
        .unwrap()
        .unwrap();
    let body = raw.pages[0].body;
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlExtract).unwrap();
    let entry = packet
        .entries
        .iter()
        .find(|entry| entry.id == body.hash.to_string())
        .unwrap();
    assert_eq!(entry.kind, BlobKind::Text);
    assert_eq!(entry.size, body.size);
    assert_eq!(entry.hash, body.hash);
}

#[test]
fn a_job_carries_the_blobs_its_artifact_refers_to() {
    let server = Server::start(|_| vec![Answer::page("/b/1", &prose("<p>One.</p>"))]);
    let rig = Rig::new();
    let url = format!("{}/b/1", server.base);
    let site = format!("{}/b", server.base);
    let id = rig.chapter(&url, "One", "One.");
    rig.crawler(&[("functions/fetch.lua", PAGE)]);
    rig.crawl_to(&site);
    let (mut ws, pool) = rig.open();
    let packet = packet(&ws, &pool, &unit(id), StepId::CrawlFetch).unwrap();
    let (done, blobs) = {
        let source = AtHand::new(&ws, pool.library_root());
        execute(&packet, &source).unwrap()
    };
    let raw_hash = done
        .events
        .iter()
        .find_map(|kind| match kind {
            LogKind::Artifact { record } if record.status == Status::Accepted => Some(record.hash),
            _ => None,
        })
        .unwrap();
    let raw_bytes = blobs
        .iter()
        .find(|(entry, _)| entry.hash == raw_hash)
        .map(|(_, bytes)| bytes.clone())
        .unwrap();
    let raw: RawPage = serde_json::from_slice(&raw_bytes).unwrap();
    let body = raw.pages[0].body;
    assert!(blobs
        .iter()
        .any(|(entry, _)| entry.hash == body.hash && entry.kind == BlobKind::Text));
    assert!(publish(&mut ws, &packet, &done, &blobs).unwrap());
    assert!(ws.store().has(BlobKind::Text, &body.hash));
    let job = schedule::job(&ws, &pool, &unit(id), 1, StepId::CrawlFetch).unwrap();
    assert_eq!(job.state, schedule::State::Current);
}

#[test]
fn publishing_the_tree_lays_it_over_the_one_the_book_has() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "Old name", "One.");
    let (mut ws, _) = rig.open();
    let key = Key::from(sha256(b"a tree"));
    let packet = Packet {
        workspace: "mybook".to_owned(),
        unit: Unit::Book,
        step: StepId::CrawlDiscover,
        key,
        events: Vec::new(),
        entries: Vec::new(),
        route_health: serde_json::Value::Null,
    };
    let two = ChapterId::from_url("https://e.com/2");
    let chapter = |id, ordinal, title: &str| Node {
        id: NodeId::Chapter { id },
        kind: NodeKind::Chapter,
        ordinal,
        title: title.to_owned(),
        url: Some(format!("https://e.com/{ordinal}")),
        chapter: None,
        children: Vec::new(),
    };
    let found = Book {
        title: "New".to_owned(),
        source: "https://e.com/".to_owned(),
        tree: vec![chapter(two, 1, "Two"), chapter(one, 2, "New name")],
    };
    let hash = ws.store().put_json(&found).unwrap();
    let done = Done {
        outcome: Outcome::Next,
        events: vec![LogKind::Artifact {
            record: ArtifactRecord {
                contract: "Book".to_owned(),
                version: [1, 0],
                key,
                hash,
                unit: Unit::Book,
                step: Some(StepId::CrawlDiscover),
                inputs: Vec::new(),
                attempt: 1,
                status: Status::Accepted,
                implementation: None,
                warnings: Vec::new(),
            },
        }],
        logs: Vec::new(),
    };
    assert!(publish(&mut ws, &packet, &done, &[]).unwrap());
    let book: Book = ws
        .get(&Unit::Book, Some(StepId::CrawlDiscover))
        .unwrap()
        .unwrap();
    assert_eq!(book.title, "New");
    assert_eq!(book.chapters(), [one, two]);
    let titles: Vec<&str> = book.tree.iter().map(|node| node.title.as_str()).collect();
    assert_eq!(titles, ["New name", "Two"]);
}

fn seed_assemble_parts(rig: &Rig) -> (ChapterId, ArtifactRecord) {
    let chapter = rig.chapter("https://e.com/1", "One", "Hello.Hi.Hey.");
    let event = |n: u32| EventId { chapter, n };
    let part = |index| PartId { chapter, index };
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    let old = ws
        .seed(
            StepId::DigestPrepare,
            &Unit::Part { id: part(1) },
            &PreparedPart {
                id: part(1),
                start: 0,
                end: 4,
                events: vec![Event {
                    id: event(1),
                    kind: EventType::Narration,
                    text: "Old.".to_owned(),
                }],
            },
        )
        .unwrap();
    let parts = [
        (
            part(1),
            PreparedPart {
                id: part(1),
                start: 0,
                end: 9,
                events: vec![
                    Event {
                        id: event(1),
                        kind: EventType::Narration,
                        text: "Hello.".to_owned(),
                    },
                    Event {
                        id: event(2),
                        kind: EventType::Dialogue,
                        text: "Hi.".to_owned(),
                    },
                ],
            },
            StagedPart {
                part: part(1),
                lines: vec![
                    Line {
                        id: event(1),
                        sources: vec![event(1)],
                        speaker: Speaker::Narrator,
                        text: "Hello.".to_owned(),
                        mood: Vec::new(),
                        tokens: Vec::new(),
                    },
                    Line {
                        id: event(2),
                        sources: vec![event(2)],
                        speaker: Speaker::Unnumbered { n: 1 },
                        text: "Hi.".to_owned(),
                        mood: Vec::new(),
                        tokens: Vec::new(),
                    },
                ],
                dropped: Vec::new(),
            },
        ),
        (
            part(2),
            PreparedPart {
                id: part(2),
                start: 9,
                end: 13,
                events: vec![Event {
                    id: event(3),
                    kind: EventType::Dialogue,
                    text: "Hey.".to_owned(),
                }],
            },
            StagedPart {
                part: part(2),
                lines: vec![Line {
                    id: event(3),
                    sources: vec![event(3)],
                    speaker: Speaker::Unnumbered { n: 1 },
                    text: "Hey.".to_owned(),
                    mood: Vec::new(),
                    tokens: Vec::new(),
                }],
                dropped: Vec::new(),
            },
        ),
    ];
    for (id, prepared, staged) in parts {
        let at = Unit::Part { id };
        ws.seed(StepId::DigestPrepare, &at, &prepared).unwrap();
        ws.seed(StepId::DigestStaging, &at, &staged).unwrap();
    }
    ws.seed(
        StepId::DigestSound,
        &unit(chapter),
        &SoundCues {
            chapter,
            cues: Vec::new(),
        },
    )
    .unwrap();
    (chapter, old)
}

#[test]
fn an_all_parts_job_packet_carries_its_parts_and_runs_elsewhere() {
    let first = Rig::new();
    let (chapter, _) = seed_assemble_parts(&first);
    let (mut ws, pool) = first.open();
    let outcome = {
        let mut runner = Runner::new(&mut ws, &pool).unwrap();
        runner.run(StepId::DigestAssemble, &unit(chapter)).unwrap()
    };
    assert_eq!(outcome, Outcome::Next);
    let in_place: Script = ws
        .get(&unit(chapter), Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    assert_eq!(in_place.lines.len(), 3);
    assert_eq!(
        in_place.lines.last().unwrap().speaker,
        Speaker::Anonymous { chapter, n: 2 }
    );
    drop(ws);

    let second = Rig::new();
    let (same, old) = seed_assemble_parts(&second);
    let (mut other, other_pool) = second.open();
    let packet = packet(&other, &other_pool, &unit(same), StepId::DigestAssemble).unwrap();
    for index in [1, 2] {
        let part_unit = Unit::Part {
            id: PartId {
                chapter: same,
                index,
            },
        };
        for contract in ["PreparedPart", "StagedPart"] {
            let record = other.ledger().current(contract, &part_unit).unwrap();
            assert!(packet
                .entries
                .iter()
                .any(|entry| entry.kind == BlobKind::Text && entry.hash == record.hash));
        }
    }
    assert!(!packet.entries.iter().any(|entry| entry.hash == old.hash));
    let (done, blobs) = {
        let source = AtHand::new(&other, other_pool.library_root());
        execute(&packet, &source).unwrap()
    };
    assert_eq!(done.outcome, Outcome::Next);
    assert!(publish(&mut other, &packet, &done, &blobs).unwrap());
    let from_packet: Script = other
        .get(&unit(same), Some(StepId::DigestAssemble))
        .unwrap()
        .unwrap();
    assert_eq!(from_packet, in_place);
}

#[test]
fn at_hand_refreshes_llm_blob_after_mid_run_settings_change() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bm_dir = root.join(".bm");
    fs::create_dir_all(&bm_dir).unwrap();
    fs::write(
        bm_dir.join("llm.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "providers": {
                "freeai": {
                    "kind": "openai",
                    "base_url": "https://freeai.example/v1",
                    "model": "m1",
                    "api_key": "k1"
                },
                "google": {
                    "kind": "gemini",
                    "base_url": "https://generativelanguage.googleapis.com",
                    "model": "gemini-3.5-flash-lite",
                    "api_key": "k2"
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let ws_dir = root.join("workspaces").join("book");
    let mut ws = Workspace::create_at(&ws_dir, "book", &serde_json::json!({})).unwrap();
    let mut settings = ws.settings().clone();
    settings
        .set("models.default", serde_json::json!({ "provider": "freeai", "model": "m1" }))
        .unwrap();
    ws.set_settings(settings).unwrap();

    // AtHand is created at run start when settings point to `freeai`.
    let hand = AtHand::with_origins(&ws, &root.join("library"), &root.join("origins"));

    // Mid-run: PATCH /settings switches disk settings.json to `google` while `ws` stays stale.
    let mut updated = ws.settings().clone();
    updated
        .set(
            "models.default",
            serde_json::json!({ "provider": "google", "model": "gemini-3.5-flash-lite" }),
        )
        .unwrap();
    fs::write(
        ws.dir().join("settings.json"),
        serde_json::to_vec_pretty(&updated.to_json()).unwrap(),
    )
    .unwrap();

    // Compute the hash that `packet_with` would advertise for the new `google` settings.
    let expected = crate::provider::referenced_llm_json(root, &updated)
        .unwrap()
        .unwrap();
    let entry = Entry {
        kind: BlobKind::Text,
        id: "llm".to_owned(),
        hash: sha256(&expected),
        size: expected.len() as u64,
    };
    let served = hand.blob(&entry).unwrap();
    assert_eq!(sha256(&served), entry.hash);
    let doc: serde_json::Value = serde_json::from_slice(&served).unwrap();
    assert!(doc["providers"]["google"].is_object());
}
