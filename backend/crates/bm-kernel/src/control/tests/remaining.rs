use super::*;

#[tokio::test]
async fn chapters_report_accurate_take_progress_and_failures() {
    use crate::book::{Book, Node, NodeId, NodeKind};
    use crate::failure::{Failure, FailureKind};
    use crate::ids::{ChapterId, EventId, TakeId, Unit};
    use crate::ledger::LogKind;
    use crate::steps::StepId;

    let tmp = tempfile::tempdir().unwrap();
    let ws_dir = tmp.path().join("demo");
    let mut ws = Workspace::create_at(&ws_dir, "demo", &json!({})).unwrap();
    let ch_id = ChapterId::from_url("https://example.test/ch14");
    let book = Book {
        title: "Demo".to_owned(),
        source: "https://example.test".to_owned(),
        tree: vec![Node {
            id: NodeId::Chapter { id: ch_id },
            kind: NodeKind::Chapter,
            ordinal: 1,
            title: "Chapter 14".to_owned(),
            url: Some("https://example.test/ch14".to_owned()),
            chapter: None,
            children: vec![],
        }],
    };
    ws.put(&Unit::Book, &book).unwrap();
    let take_a = TakeId::Line {
        chapter: ch_id,
        line: EventId { chapter: ch_id, n: 1 },
    };
    let take_b = TakeId::Line {
        chapter: ch_id,
        line: EventId { chapter: ch_id, n: 2 },
    };
    let unit_a = Unit::Take { id: take_a };
    let unit_b = Unit::Take { id: take_b };
    append_test_artifact(&mut ws, "TakeSpec", StepId::RenderLines, unit_a, "spec-a");
    append_test_artifact(&mut ws, "TakeSpec", StepId::RenderLines, unit_b, "spec-b");
    append_test_artifact(&mut ws, "Take", StepId::RenderSpeak, unit_b, "take-b");
    ws.ledger_mut()
        .append(LogKind::Failed {
            unit: unit_a,
            key: crate::keys::artifact_key("Take", 1, &[], crate::keys::sha256(b"take-a"), None),
            failure: Failure::new(
                FailureKind::Permanent,
                "budget_spent",
                "4 asks spent on render.speak",
                StepId::RenderSpeak,
                4,
            ),
        })
        .unwrap();
    drop(ws);

    let server = ConductorServer::new(
        ws_dir,
        StorePaths::new(tmp.path()),
        "join-secret-chapters".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let client = reqwest::Client::new();
    let base = format!("http://{}", handle.addr());
    let body: Value = client
        .get(format!("{base}/chapters"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chapter = &body["chapters"][0];
    assert_eq!(chapter["total_takes"], 2);
    assert_eq!(chapter["spoken_takes"], 1);
    assert_eq!(chapter["failed_takes"], 1);
    assert_eq!(chapter["spoken"], false);
    assert_eq!(chapter["failed_step"], "render.speak");
    handle.shutdown();
}

#[tokio::test]
async fn voices_catalog_composition_and_audition_validation() {
    use crate::bible::{Bible, Entity, EntityKind, Name, NameKind};
    use crate::book::{Book, Node, NodeId, NodeKind};
    use crate::contracts::{Cast, CastEntry, EditBy, Line, Script, Slot, Take, TakeSpec};
    use crate::ids::{ChapterId, EntityId, EventId, Speaker, TakeId, Unit};
    use crate::steps::StepId;
    use std::collections::BTreeMap;

    let rig = crate::testkit::Rig::new();
    let root = rig.root.path().to_path_buf();
    let engine_dir = root.join("origins/engines/chatterbox");
    std::fs::create_dir_all(&engine_dir).unwrap();
    std::fs::write(
        engine_dir.join("model.lua"),
        "return { name = \"chatterbox\", runtime = { kind = \"onnx\", languages = { \"en-US\" } } }\n",
    )
    .unwrap();
    let clip_hash = crate::keys::sha256(b"clip");
    let pack = rig.voice_pack(
        "demo",
        &format!(
            "return {{ name = \"demo\", language = \"en-US\", voices = {{ {{ id = \"demo/yuumi\", tags = {{ \"female\", \"young\" }}, clips = {{ {{ hash = \"{clip_hash}\", format = \"wav\" }} }} }} }} }}\n"
        ),
    );
    std::fs::write(pack.join("clips").join(clip_hash.to_string()), b"clip").unwrap();

    let ws_dir = root.join("workspaces/mybook");
    let mut ws = Workspace::open_dir(&ws_dir).unwrap();
    let mut settings = ws.settings().clone();
    settings.set("casting.voice_packs", json!(["demo"])).unwrap();
    settings.set("models.engine", json!("chatterbox")).unwrap();
    settings.set("language.target", json!("")).unwrap();
    ws.set_settings(settings).unwrap();

    let chapter = ChapterId::from_url("https://example.test/ch1");
    let mut book = Book::empty("mybook");
    book.tree.push(Node {
        id: NodeId::Chapter { id: chapter },
        kind: NodeKind::Chapter,
        ordinal: 1,
        title: "Chapter One".to_owned(),
        url: Some("https://example.test/ch1".to_owned()),
        chapter: None,
        children: Vec::new(),
    });
    ws.put(&Unit::Book, &book).unwrap();

    let hiyuki: EntityId = "E-1".parse().unwrap();
    let bible = Bible {
        version: 1,
        entities: vec![Entity {
            id: hiyuki,
            kind: EntityKind::Character,
            names: vec![Name {
                text: "Hiyuki".to_owned(),
                kind: NameKind::Real,
                primary: true,
                since: chapter,
                until: None,
                by: EditBy::Model,
            }],
            state: Vec::new(),
            hints: Vec::new(),
        }],
        relations: Vec::new(),
        glossary: Vec::new(),
        progress: Vec::new(),
    };
    ws.put(&Unit::Book, &bible).unwrap();

    let cast = Cast {
        version: 1,
        engine: "chatterbox".to_owned(),
        entries: vec![CastEntry {
            entity: hiyuki,
            voice: "demo/yuyu".to_owned(),
            pinned: true,
        }],
        slots: vec![Slot {
            profile: "Narrator".to_owned(),
            n: 1,
            voice: "demo/yuumi".to_owned(),
        }],
    };
    ws.put(&Unit::Book, &cast).unwrap();

    let line_one = Line {
        id: EventId { chapter, n: 1 },
        sources: vec![EventId { chapter, n: 1 }],
        speaker: Speaker::Narrator,
        text: "Hello.".to_owned(),
        mood: Vec::new(),
        tokens: Vec::new(),
    };
    let line_two = Line {
        id: EventId { chapter, n: 2 },
        sources: vec![EventId { chapter, n: 2 }],
        speaker: Speaker::Entity { id: hiyuki },
        text: "Hi.".to_owned(),
        mood: Vec::new(),
        tokens: Vec::new(),
    };
    let script = Script {
        chapter,
        lines: vec![line_one, line_two],
        cues: Vec::new(),
        dropped: Vec::new(),
        warnings: Vec::new(),
        anonymous: Vec::new(),
    };
    let unit = Unit::Chapter { id: chapter };
    ws.seed(StepId::DigestAssemble, &unit, &script).unwrap();
    let audio = ws.store().put(BlobKind::Audio, b"RIFFxxxxWAVEaudio").unwrap();
    for (n, speaker, text, voice) in [
        (1u32, Speaker::Narrator, "Hello.", "demo/yuumi"),
        (2u32, Speaker::Entity { id: hiyuki }, "Hi.", "demo/yuyu"),
    ] {
        let take_id = TakeId::Line {
            chapter,
            line: EventId { chapter, n },
        };
        let take_unit = Unit::Take { id: take_id };
        let spec = TakeSpec {
            id: take_id,
            speaker,
            voice: voice.to_owned(),
            text: text.to_owned(),
            tokens: Vec::new(),
            controls: json!({"moods": ["calm"]}),
            salt: 0,
            marks: Vec::new(),
        };
        ws.seed(StepId::RenderLines, &take_unit, &spec).unwrap();
        let take = Take {
            id: take_id,
            audio,
            format: "wav".to_owned(),
            duration: 1.5,
            marks: BTreeMap::new(),
        };
        ws.seed(StepId::RenderSpeak, &take_unit, &take).unwrap();
    }
    drop(ws);

    let server = ConductorServer::new(
        ws_dir,
        StorePaths::new(&root),
        "join-secret-studio".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", handle.addr());
    let client = reqwest::Client::new();

    let voices: Value = client
        .get(format!("{base}/voices"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(voices["voices"][0]["id"], "demo/yuumi");
    assert_eq!(voices["voices"][0]["pack"], "demo");
    assert_eq!(voices["voices"][0]["tags"], json!(["female", "young"]));
    assert_eq!(voices["voices"][0]["clips"][0]["hash"], clip_hash.to_string());

    let bad_voice = client
        .post(format!("{base}/characters/narrator/voice"))
        .bearer_auth(handle.auth_token())
        .json(&json!({"voice": "demo/clips", "pinned": true, "dry_run": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_voice.status(), reqwest::StatusCode::BAD_REQUEST);

    let preview: Value = client
        .post(format!("{base}/characters/narrator/voice"))
        .bearer_auth(handle.auth_token())
        .json(&json!({"voice": "demo/yuumi", "pinned": true, "dry_run": true}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(preview["affected_segments"], 1);
    assert_eq!(preview["affected_takes"], 2);
    assert_eq!(preview["affected_chapters"], 1);

    let chapters_body: Value = client
        .get(format!("{base}/chapters"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(chapters_body["chapters"][0]["stale_takes"], 2);
    assert_eq!(chapters_body["chapters"][0]["stale_audio"], false);

    let composition_resp = client
        .get(format!("{base}/chapters/{chapter}/composition"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap();
    let composition_status = composition_resp.status();
    let composition_body = composition_resp.text().await.unwrap();
    let composition: Value = serde_json::from_str(&composition_body)
        .unwrap_or_else(|e| panic!("{composition_status} {e}: {composition_body}"));
    assert_eq!(composition["chapter"]["title"], "Chapter One");
    assert_eq!(composition["total_takes"], 2);
    assert_eq!(composition["items"][0]["speaker_name"], "Narrator");
    assert_eq!(composition["items"][0]["voice"], "demo/yuumi");
    assert_eq!(composition["items"][1]["speaker_name"], "Hiyuki");
    assert_eq!(composition["items"][1]["voice"], "demo/yuyu");
    assert_eq!(composition["stale_takes"], 2);
    assert!(composition["items"][0]["audio_hash"].is_string());
    assert_eq!(composition["items"][0]["stale"], true);

    let missing_text = client
        .post(format!("{base}/audition"))
        .bearer_auth(handle.auth_token())
        .json(&json!({"voice": "demo/yuumi"}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_text.status(), reqwest::StatusCode::BAD_REQUEST);

    let from_line = client
        .post(format!("{base}/audition"))
        .bearer_auth(handle.auth_token())
        .json(&json!({
            "voice": "demo/nope",
            "chapter": chapter.to_string(),
            "line_id": format!("{chapter}:1"),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(from_line.status(), reqwest::StatusCode::BAD_REQUEST);

    handle.shutdown();
}
