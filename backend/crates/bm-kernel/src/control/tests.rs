use super::*;
use bm_protocol::{
    AutoOffPolicy, GrantScope, HealthResponse, ConductorLock, LogLevel, LogRecord, LogSource,
    PriorityChain, WorkerGrantResponse, WorkerPolicyPatch, WorkerSummary,
};
use serde_json::{json, Value};

use crate::logbus::LogBus;
use crate::paths::StorePaths;
use crate::store::BlobKind;
use crate::workspace::Workspace;

mod endpoints;
mod providers;
mod remaining;

fn make_log(conductor_id: &str, msg: &str) -> LogRecord {
    LogRecord {
        seq: 0,
        ts: String::new(),
        level: LogLevel::Info,
        source: LogSource::Worker,
        worker_id: Some("w_thang".to_owned()),
        worker_alias: Some("thang".to_owned()),
        conductor_id: Some(conductor_id.to_owned()),
        chapter: None,
        step: Some("render.speak".to_owned()),
        unit: Some("take:1".to_owned()),
        kind: "job.ok".to_owned(),
        message: msg.to_owned(),
        meta: Value::Null,
    }
}

#[tokio::test]
async fn conductor_auth_settings_range_media_and_lock_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("mybook");
    let ws = Workspace::create_at(&ws_dir, "mybook", &json!({})).unwrap();
    let audio_bytes = b"RIFFxxxxWAVE0123456789abcdef";
    let blob = ws.store().put(BlobKind::Audio, audio_bytes).unwrap();

    let server = ConductorServer::new(
        ws_dir.clone(),
        StorePaths::new(dir.path()),
        "join-secret-123".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", handle.addr());

    // Lock file is written on bind.
    let lock = ConductorLock::read(&ws_dir).unwrap();
    assert_eq!(lock.port, handle.addr().port());
    assert_eq!(lock.auth_token, handle.auth_token());

    let client = reqwest::Client::new();

    // Unauthenticated /health works; /workspace requires bearer token.
    let health: HealthResponse = client
        .get(format!("{base}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(health.ok);
    assert_eq!(health.role, "conductor");
    assert_eq!(health.state, "idle");

    let unauth = client
        .get(format!("{base}/workspace"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // PATCH /settings persists and returns updated settings.
    let patched: Value = client
        .patch(format!("{base}/settings"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "book.title": "Updated Book" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(patched["book"]["title"], "Updated Book");

    // PATCH /settings rejects invalid mix.output and speak.audio.
    let bad_mix = client
        .patch(format!("{base}/settings"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "mix.output": { "channels": 6 } }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_mix.status(), reqwest::StatusCode::BAD_REQUEST);
    let bad_seg = client
        .patch(format!("{base}/settings"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "speak.audio": { "format": "mp3", "bitrate": "" } }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_seg.status(), reqwest::StatusCode::BAD_REQUEST);

    // POST /import supports dry_run and seeding local TXT/MD chapters.
    let book_file = dir.path().join("sample.md");
    std::fs::write(
        &book_file,
        "# Sample Book\n\n## Chapter 1\n\nHello world from local import.\n\n## Chapter 2\n\nSecond chapter text.\n",
    )
    .unwrap();
    let dry: Value = client
        .post(format!("{base}/import"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "path": book_file, "dry_run": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["chapters_total"], 2);
    let imported: Value = client
        .post(format!("{base}/import"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "path": book_file }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(imported["dry_run"], false);
    assert_eq!(imported["chapters_written"], 2);

    // HTTP Range audio streaming (206 Partial Content).
    let range_resp = client
        .get(format!("{base}/media/blob/audio/{}", blob.hash))
        .bearer_auth(handle.auth_token())
        .header("Range", "bytes=0-11")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp.headers().get("content-range").unwrap(),
        &format!("bytes 0-11/{}", audio_bytes.len())
    );
    assert_eq!(range_resp.bytes().await.unwrap().as_ref(), &audio_bytes[..12]);

    // Pause updates state and emits a log record.
    let paused: Value = client
        .post(format!("{base}/pause"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(paused["state"], "paused");

    let logs: Vec<LogRecord> = client
        .get(format!("{base}/logs"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(logs.iter().any(|r| r.kind == "run.state"));

    // Clean shutdown removes .conductor.lock.
    handle.shutdown();
    assert!(!ws_dir.join(ConductorLock::CONDUCTOR_LOCK_FILE).exists());
}

#[tokio::test]
async fn conductor_mints_grant_for_direct_worker_access_with_conductor_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("book-a");
    Workspace::create_at(&ws_dir, "book-a", &json!({})).unwrap();
    let shared_secret = "pair-secret-xyz".to_owned();

    // Start WorkerServer directly.
    let worker_summary = WorkerSummary {
        worker_id: "w_thang".to_owned(),
        alias: "thang".to_owned(),
        online: true,
        draining: false,
        capabilities: vec!["ffmpeg".to_owned()],
        backends: std::collections::BTreeMap::new(),
        priority_chain: PriorityChain::from_steps(&["render.speak", "merge.mix"]),
        max_jobs: Some(2),
        active_jobs: 0,
        active_step: None,
        active_tasks: Vec::new(),
        auto_off: AutoOffPolicy::default(),
        inspect_url: None,
        version: crate::build_info::VERSION.to_owned(),
    };
    let worker_server = WorkerServer::new(
        shared_secret.clone(),
        None,
        LogBus::in_memory(),
        worker_summary.clone(),
    );
    let worker_handle = worker_server.bind("127.0.0.1:0").await.unwrap();

    // Start ConductorServer and register the worker with its direct inspect_url.
    let conductor_server = ConductorServer::new(
        ws_dir.clone(),
        StorePaths::new(dir.path()),
        shared_secret,
    )
    .unwrap();
    let conductor_handle = conductor_server.bind("127.0.0.1:0").await.unwrap();
    let mut registered = worker_summary;
    registered.inspect_url = Some(worker_handle.url());
    conductor_handle.upsert_worker(registered);

    // Emit one log for this conductor and one log for another conductor.
    worker_handle.emit_log(make_log(conductor_handle.conductor_id(), "for book-a"));
    worker_handle.emit_log(make_log("cond_other", "secret from book-b"));

    let client = reqwest::Client::new();
    let cond_base = format!("http://{}", conductor_handle.addr());

    // Mint a Read grant from the Conductor.
    let read_grant: WorkerGrantResponse = client
        .post(format!("{cond_base}/workers/thang/token"))
        .bearer_auth(conductor_handle.auth_token())
        .json(&json!({ "scope": "read" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(read_grant.worker_url, worker_handle.url());

    // Direct worker /logs returns ONLY book-a's log (cond_other is isolated).
    let worker_logs: Vec<LogRecord> = client
        .get(format!("{}/logs", read_grant.worker_url))
        .bearer_auth(&read_grant.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(worker_logs.len(), 1);
    assert_eq!(worker_logs[0].message, "for book-a");

    // Read grant is forbidden on Admin endpoints.
    let denied = client
        .post(format!("{}/drain", read_grant.worker_url))
        .bearer_auth(&read_grant.token)
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), reqwest::StatusCode::FORBIDDEN);

    // Mint an Admin grant and update policy + drain directly on the worker.
    let admin_grant: WorkerGrantResponse = client
        .post(format!("{cond_base}/workers/w_thang/token"))
        .bearer_auth(conductor_handle.auth_token())
        .json(&json!({ "scope": GrantScope::Admin }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let updated: WorkerSummary = client
        .post(format!("{}/policy", admin_grant.worker_url))
        .bearer_auth(&admin_grant.token)
        .json(&WorkerPolicyPatch {
            alias: Some("thang-gpu".to_owned()),
            priority_chain: Some(vec!["merge.mix".to_owned(), "render.speak".to_owned()]),
            disabled_steps: None,
            max_jobs: Some(4),
            auto_off: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated.alias, "thang-gpu");
    assert_eq!(updated.max_jobs, Some(4));
    assert_eq!(updated.priority_chain.rank("merge.mix"), 0);

    let drained: WorkerSummary = client
        .post(format!("{}/drain", admin_grant.worker_url))
        .bearer_auth(&admin_grant.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(drained.draining);

    worker_handle.shutdown();
    conductor_handle.shutdown();
}

#[tokio::test]
async fn install_engine_rejects_unknown_offline_and_missing_engine() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("book-install");
    Workspace::create_at(&ws_dir, "book-install", &json!({})).unwrap();
    let server = ConductorServer::new(
        ws_dir.clone(),
        StorePaths::new(dir.path()),
        "join-secret-install".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", handle.addr());
    let client = reqwest::Client::new();

    let unknown = client
        .post(format!("{base}/workers/ghost/install-engine"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "engine": "chatterbox" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unknown.status(), reqwest::StatusCode::NOT_FOUND);

    handle.upsert_worker(WorkerSummary {
        worker_id: "w_thang".to_owned(),
        alias: "thang".to_owned(),
        online: true,
        draining: false,
        capabilities: vec!["ffmpeg".to_owned()],
        backends: std::collections::BTreeMap::new(),
        priority_chain: PriorityChain::from_steps(&["render.speak", "merge.mix"]),
        max_jobs: Some(2),
        active_jobs: 0,
        active_step: None,
        active_tasks: Vec::new(),
        auto_off: AutoOffPolicy::default(),
        inspect_url: None,
        version: crate::build_info::VERSION.to_owned(),
    });

    let offline = client
        .post(format!("{base}/workers/thang/install-engine"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "engine": "chatterbox" }))
        .send()
        .await
        .unwrap();
    assert_eq!(offline.status(), reqwest::StatusCode::CONFLICT);

    let missing_engine = client
        .post(format!("{base}/workers/thang/install-engine"))
        .bearer_auth(handle.auth_token())
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_engine.status(), reqwest::StatusCode::BAD_REQUEST);

    handle.shutdown();
}

#[tokio::test]
async fn retry_chapter_finds_part_failure_and_clears_it() {
    use crate::book::{Book, Node, NodeId, NodeKind};
    use crate::failure::{Failure, FailureKind};
    use crate::ids::{ChapterId, PartId, Unit};
    use crate::keys::KeyBuilder;
    use crate::ledger::LogKind;
    use crate::steps::StepId;

    let tmp = tempfile::tempdir().unwrap();
    let ws_dir = tmp.path().join("demo");
    let mut ws = Workspace::create_at(&ws_dir, "demo", &json!({})).unwrap();
    let ch_id = ChapterId::from_url("https://example.test/ch12");
    let book = Book {
        title: "Demo".to_owned(),
        source: "https://example.test".to_owned(),
        tree: vec![Node {
            id: NodeId::Chapter { id: ch_id },
            kind: NodeKind::Chapter,
            ordinal: 1,
            title: "Chapter 12".to_owned(),
            url: Some("https://example.test/ch12".to_owned()),
            chapter: None,
            children: vec![],
        }],
    };
    ws.put(&Unit::Book, &book).unwrap();
    ws.ledger_mut()
        .append(LogKind::Failed {
            unit: Unit::Part {
                id: PartId {
                    chapter: ch_id,
                    index: 0,
                },
            },
            key: KeyBuilder::new().finish(),
            failure: Failure::new(
                FailureKind::Contract,
                "budget_spent",
                "4 asks spent on digest.attribution",
                StepId::DigestAttribution,
                4,
            ),
        })
        .unwrap();
    drop(ws);

    let server = ConductorServer::new(
        ws_dir,
        StorePaths::new(tmp.path()),
        "join-secret-retry".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();

    let client = reqwest::Client::new();
    let base = format!("http://{}", handle.addr());
    let resp = client
        .post(format!("{base}/chapters/{ch_id}/retry"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["from"], "digest.attribution");
    assert_eq!(body["cleared"], 1);

    handle.shutdown();
}

fn append_test_artifact(
    ws: &mut Workspace,
    contract: &str,
    step: crate::steps::StepId,
    unit: crate::ids::Unit,
    tag: &str,
) {
    let hash = crate::keys::sha256(tag.as_bytes());
    let key = crate::keys::artifact_key(contract, 1, &[], hash, None);
    ws.ledger_mut()
        .append(crate::ledger::LogKind::Artifact {
            record: crate::ledger::ArtifactRecord {
                contract: contract.to_owned(),
                version: [1, 0],
                key,
                hash,
                unit,
                step: Some(step),
                inputs: Vec::new(),
                attempt: 1,
                status: crate::ledger::Status::Accepted,
                implementation: None,
                warnings: Vec::new(),
            },
        })
        .unwrap();
}

#[tokio::test]
async fn retry_chapter_only_redoes_the_failed_take() {
    use crate::book::{Book, Node, NodeId, NodeKind};
    use crate::failure::{Failure, FailureKind};
    use crate::ids::{ChapterId, EventId, TakeId, Unit};
    use crate::ledger::LogKind;
    use crate::steps::StepId;

    let tmp = tempfile::tempdir().unwrap();
    let ws_dir = tmp.path().join("demo");
    let mut ws = Workspace::create_at(&ws_dir, "demo", &json!({})).unwrap();
    let ch_id = ChapterId::from_url("https://example.test/ch13");
    let book = Book {
        title: "Demo".to_owned(),
        source: "https://example.test".to_owned(),
        tree: vec![Node {
            id: NodeId::Chapter { id: ch_id },
            kind: NodeKind::Chapter,
            ordinal: 1,
            title: "Chapter 13".to_owned(),
            url: Some("https://example.test/ch13".to_owned()),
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
        ws_dir.clone(),
        StorePaths::new(tmp.path()),
        "join-secret-retry-take".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let client = reqwest::Client::new();
    let base = format!("http://{}", handle.addr());
    let resp = client
        .post(format!("{base}/chapters/{ch_id}/retry"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["from"], "render.speak");
    assert_eq!(body["cleared"], 1);
    assert_eq!(body["started"], true);
    handle.shutdown();

    let reopened = Workspace::open_dir(&ws_dir).unwrap();
    let redos: Vec<Vec<Unit>> = reopened
        .ledger()
        .events()
        .iter()
        .filter_map(|event| match &event.kind {
            LogKind::Op {
                op:
                    crate::ops::Op::Redo {
                        from: StepId::RenderSpeak,
                        units,
                        ..
                    },
                ..
            } => Some(units.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(redos, vec![vec![unit_a]]);
    assert!(reopened
        .ledger()
        .latest("Take", &unit_b, Some(StepId::RenderSpeak))
        .is_some());
}

#[tokio::test]
async fn retry_failed_redoes_every_failed_chapter_once() {
    use crate::book::{Book, Node, NodeId, NodeKind};
    use crate::failure::{Failure, FailureKind};
    use crate::ids::{ChapterId, Unit};
    use crate::keys::KeyBuilder;
    use crate::ledger::LogKind;
    use crate::steps::StepId;

    let tmp = tempfile::tempdir().unwrap();
    let ws_dir = tmp.path().join("demo");
    let mut ws = Workspace::create_at(&ws_dir, "demo", &json!({})).unwrap();
    let ch_a = ChapterId::from_url("https://example.test/ch-a");
    let ch_b = ChapterId::from_url("https://example.test/ch-b");
    let book = Book {
        title: "Demo".to_owned(),
        source: "https://example.test".to_owned(),
        tree: vec![
            Node {
                id: NodeId::Chapter { id: ch_a },
                kind: NodeKind::Chapter,
                ordinal: 1,
                title: "A".to_owned(),
                url: Some("https://example.test/ch-a".to_owned()),
                chapter: None,
                children: vec![],
            },
            Node {
                id: NodeId::Chapter { id: ch_b },
                kind: NodeKind::Chapter,
                ordinal: 2,
                title: "B".to_owned(),
                url: Some("https://example.test/ch-b".to_owned()),
                chapter: None,
                children: vec![],
            },
        ],
    };
    ws.put(&Unit::Book, &book).unwrap();
    for (id, step) in [
        (ch_a, StepId::DigestAttribution),
        (ch_b, StepId::DigestSound),
    ] {
        ws.ledger_mut()
            .append(LogKind::Failed {
                unit: Unit::Chapter { id },
                key: KeyBuilder::new().finish(),
                failure: Failure::new(
                    FailureKind::Contract,
                    "budget_spent",
                    format!("4 asks spent on {step}"),
                    step,
                    4,
                ),
            })
            .unwrap();
    }
    drop(ws);

    let server = ConductorServer::new(
        ws_dir.clone(),
        StorePaths::new(tmp.path()),
        "join-secret-retry-all".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let client = reqwest::Client::new();
    let base = format!("http://{}", handle.addr());
    let resp = client
        .post(format!("{base}/chapters/retry"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "ids": [ch_a.to_string(), ch_b.to_string()] }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["started"], true);
    handle.shutdown();

    let reopened = Workspace::open_dir(&ws_dir).unwrap();
    let redos = reopened
        .ledger()
        .events()
        .iter()
        .filter(|event| {
            matches!(
                &event.kind,
                LogKind::Op {
                    op: crate::ops::Op::Redo { .. },
                    ..
                }
            )
        })
        .count();
    assert_eq!(redos, 2);
}

