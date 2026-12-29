use super::*;
use crate::book::{Book, Node, NodeId, NodeKind};
use crate::failure::{Failure, FailureKind};
use crate::ids::{ChapterId, EventId, TakeId, Unit};
use crate::ledger::LogKind;
use crate::steps::StepId;
use bm_protocol::{ChapterRef, LogSource};

fn chapter_workspace() -> (tempfile::TempDir, std::path::PathBuf, ChapterId) {
    let tmp = tempfile::tempdir().unwrap();
    let ws_dir = tmp.path().join("demo");
    let mut ws = Workspace::create_at(&ws_dir, "demo", &json!({})).unwrap();
    let ch_id = ChapterId::from_url("https://example.test/chapters/7");
    let book = Book {
        title: "Demo".to_owned(),
        source: "https://example.test".to_owned(),
        tree: vec![Node {
            id: NodeId::Chapter { id: ch_id },
            kind: NodeKind::Chapter,
            ordinal: 1,
            title: "Chapter Seven".to_owned(),
            url: Some("https://example.test/chapters/7".to_owned()),
            chapter: None,
            children: vec![],
        }],
    };
    ws.put(&Unit::Book, &book).unwrap();
    (tmp, ws_dir, ch_id)
}

#[tokio::test]
async fn retake_redoes_the_take_and_mix_for_any_take_reference() {
    let (tmp, ws_dir, ch_id) = chapter_workspace();
    let take_one = TakeId::Line {
        chapter: ch_id,
        line: EventId { chapter: ch_id, n: 1 },
    };
    let take_two = TakeId::Line {
        chapter: ch_id,
        line: EventId { chapter: ch_id, n: 2 },
    };
    let unit_one = Unit::Take { id: take_one };
    let unit_two = Unit::Take { id: take_two };
    let chapter_unit = Unit::Chapter { id: ch_id };
    {
        let mut ws = Workspace::open_dir(&ws_dir).unwrap();
        append_test_artifact(&mut ws, "Take", StepId::RenderSpeak, unit_one, "take-1");
        append_test_artifact(
            &mut ws,
            "ChapterAudio",
            StepId::MergeMix,
            chapter_unit,
            "audio-1",
        );
        append_test_artifact(&mut ws, "Take", StepId::RenderSpeak, unit_two, "take-2");
    }
    let server = ConductorServer::new(
        ws_dir.clone(),
        StorePaths::new(tmp.path()),
        "join-secret-retake".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", handle.addr());
    let client = reqwest::Client::new();

    let by_number: Value = client
        .post(format!("{base}/chapters/{ch_id}/takes/1/retake"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "start": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_number["ok"], true);
    assert_eq!(by_number["take_id"], take_one.to_string());
    assert_eq!(by_number["cleared"], 2);
    assert_eq!(by_number["state"], "idle");

    let by_full_id: Value = client
        .post(format!(
            "{base}/chapters/{ch_id}/takes/{take_two}/retake"
        ))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "start": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_full_id["take_id"], take_two.to_string());
    assert_eq!(by_full_id["cleared"], 1);

    let by_title: Value = client
        .post(format!("{base}/chapters/{ch_id}/takes/title/retake"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "start": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(by_title["take_id"], TakeId::Title { chapter: ch_id }.to_string());
    assert_eq!(by_title["cleared"], 0);

    handle.shutdown();
    let reopened = Workspace::open_dir(&ws_dir).unwrap();
    let redos: Vec<(StepId, Vec<Unit>)> = reopened
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Op {
                op:
                    crate::ops::Op::Redo {
                        from, units, ..
                    },
                ..
            } => Some((*from, units.clone())),
            _ => None,
        })
        .collect();
    assert!(redos.contains(&(StepId::RenderSpeak, vec![unit_one])));
    assert!(redos.contains(&(StepId::MergeMix, vec![chapter_unit])));
    assert!(redos.contains(&(StepId::RenderSpeak, vec![unit_two])));
}

#[tokio::test]
async fn chapter_stages_reflect_ledger_failures_and_log_worker() {
    let (tmp, ws_dir, ch_id) = chapter_workspace();
    let chapter_unit = Unit::Chapter { id: ch_id };
    {
        let mut ws = Workspace::open_dir(&ws_dir).unwrap();
        append_test_artifact(&mut ws, "SourceText", StepId::CrawlClean, chapter_unit, "src");
        let take_unit = Unit::Take {
            id: TakeId::Line {
                chapter: ch_id,
                line: EventId { chapter: ch_id, n: 1 },
            },
        };
        ws.ledger_mut()
            .append(LogKind::Failed {
                unit: take_unit,
                key: crate::keys::KeyBuilder::new().finish(),
                failure: Failure::new(
                    FailureKind::Permanent,
                    "tts_failed",
                    "the speech engine broke",
                    StepId::RenderSpeak,
                    1,
                ),
            })
            .unwrap();
    }
    let server = ConductorServer::new(
        ws_dir.clone(),
        StorePaths::new(tmp.path()),
        "join-secret-stages".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    handle.emit_log(LogRecord {
        seq: 0,
        ts: String::new(),
        level: LogLevel::Info,
        source: LogSource::Conductor,
        worker_id: None,
        worker_alias: Some("worker-a".to_owned()),
        conductor_id: None,
        chapter: Some(ChapterRef {
            id: ch_id.to_string(),
            ordinal: Some(1),
            title: Some("Chapter Seven".to_owned()),
        }),
        step: Some("render.speak".to_owned()),
        unit: None,
        kind: "job.run".to_owned(),
        message: "speaking".to_owned(),
        meta: Value::Null,
    });
    let base = format!("http://{}", handle.addr());
    let client = reqwest::Client::new();

    let body: Value = client
        .get(format!("{base}/chapters/{ch_id}/stages"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["chapter_id"], ch_id.to_string());
    assert_eq!(body["ordinal"], 1);
    assert_eq!(body["title"], "Chapter Seven");
    let stages = body["stages"].as_array().unwrap();
    assert_eq!(stages.len(), 4);
    let names: Vec<&str> = stages
        .iter()
        .map(|stage| stage["stage"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["crawl", "digest", "render", "merge"]);
    let crawl = &stages[0];
    assert_eq!(crawl["status"], "done");
    assert_eq!(crawl["completed"], 1);
    assert_eq!(crawl["total"], 1);
    let render = &stages[2];
    assert_eq!(render["status"], "failed");
    assert_eq!(render["failed"], 1);
    assert_eq!(render["last_worker"], "worker-a");
    let speak = render["substeps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["step"] == "render.speak")
        .unwrap();
    assert_eq!(speak["status"], "failed");
    assert_eq!(speak["worker"], "worker-a");
    assert_eq!(speak["detail"], "the speech engine broke");

    let chapters: Value = client
        .get(format!("{base}/chapters"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(chapters["chapters"][0].get("active_worker").is_some());
    assert!(chapters["chapters"][0]["active_worker"].is_null());
    handle.shutdown();
}
