use super::*;
use crate::logs::{LogLevel, LogSource};
use crate::worker::{AutoOffMode, PriorityChain};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("bm-protocol-control-{tag}-{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_lock() -> ConductorLock {
    ConductorLock {
        pid: 4242,
        port: 7878,
        auth_token: "secret".to_owned(),
        interface: 1,
        version: "0.1.0".to_owned(),
        git_sha: "abc123".to_owned(),
        workspace: "novel".to_owned(),
    }
}

fn sample_summary() -> WorkerSummary {
    WorkerSummary {
        worker_id: "w-1".to_owned(),
        alias: "laptop".to_owned(),
        online: true,
        draining: false,
        capabilities: vec!["tts".to_owned(), "asr".to_owned()],
        backends: std::collections::BTreeMap::new(),
        priority_chain: PriorityChain::from_steps(&["render.speak", "render.mix"]),
        max_jobs: Some(4),
        active_jobs: 1,
        active_step: Some("render.speak".to_owned()),
        active_tasks: vec![ActiveTaskInfo {
            step: "render.speak".to_owned(),
            label: "#1 · line 1".to_owned(),
            chapter_ordinal: Some(1),
        }],
        auto_off: AutoOffPolicy::default(),
        inspect_url: Some("https://127.0.0.1:9000".to_owned()),
        version: "0.1.0".to_owned(),
    }
}

#[test]
fn conductor_lock_atomic_round_trip_and_remove() {
    let dir = temp_dir("lock");
    let lock = sample_lock();
    lock.write(&dir).unwrap();
    assert_eq!(ConductorLock::read(&dir).unwrap(), lock);

    // Atomic write leaves no temp file behind.
    let entries: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![std::ffi::OsString::from(ConductorLock::CONDUCTOR_LOCK_FILE)]);

    ConductorLock::remove(&dir);
    assert!(!dir.join(ConductorLock::CONDUCTOR_LOCK_FILE).exists());

    // Removing a missing lock is a no-op.
    ConductorLock::remove(&dir);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn conductor_lock_read_missing_is_error() {
    let dir = temp_dir("missing");
    assert!(ConductorLock::read(&dir).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn grant_scope_allows() {
    assert!(GrantScope::Admin.allows(GrantScope::Read));
    assert!(GrantScope::Admin.allows(GrantScope::Admin));
    assert!(GrantScope::Read.allows(GrantScope::Read));
    assert!(!GrantScope::Read.allows(GrantScope::Admin));
}

#[test]
fn health_response_round_trip() {
    let resp = HealthResponse {
        ok: true,
        role: "conductor".to_owned(),
        version: "0.1.0".to_owned(),
        git_sha: "abc123".to_owned(),
        interface: 1,
        workspace: Some("novel".to_owned()),
        state: "idle".to_owned(),
    };
    let text = serde_json::to_string(&resp).unwrap();
    assert_eq!(serde_json::from_str::<HealthResponse>(&text).unwrap(), resp);

    let minimal: HealthResponse = serde_json::from_value(json!({
        "ok": false,
        "role": "worker",
        "version": "0.1.0",
        "git_sha": "abc123",
        "interface": 1,
        "state": "draining"
    }))
    .unwrap();
    assert_eq!(minimal.workspace, None);
}

#[test]
fn worker_grant_claims_round_trip() {
    let claims = WorkerGrantClaims {
        conductor_id: "cond-1".to_owned(),
        worker_id: "w-1".to_owned(),
        scope: GrantScope::Admin,
        exp_unix: 1_700_000_000,
    };
    let text = serde_json::to_string(&claims).unwrap();
    assert_eq!(serde_json::from_str::<WorkerGrantClaims>(&text).unwrap(), claims);

    let read: WorkerGrantClaims = serde_json::from_value(json!({
        "conductor_id": "cond-1",
        "worker_id": "w-1",
        "scope": "read",
        "exp_unix": 1
    }))
    .unwrap();
    assert_eq!(read.scope, GrantScope::Read);
}

#[test]
fn worker_summary_round_trip() {
    let summary = sample_summary();
    let text = serde_json::to_string(&summary).unwrap();
    assert_eq!(serde_json::from_str::<WorkerSummary>(&text).unwrap(), summary);
}

#[test]
fn worker_policy_patch_skips_none_fields() {
    let patch = WorkerPolicyPatch::default();
    assert_eq!(serde_json::to_string(&patch).unwrap(), "{}");

    let patch = WorkerPolicyPatch {
        alias: Some("desktop".to_owned()),
        max_jobs: Some(2),
        auto_off: Some(AutoOffPolicy {
            mode: AutoOffMode::Exit,
            grace_secs: 30,
        }),
        ..Default::default()
    };
    let text = serde_json::to_string(&patch).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(value.get("priority_chain").is_none());
    assert!(value.get("disabled_steps").is_none());
    assert_eq!(serde_json::from_str::<WorkerPolicyPatch>(&text).unwrap(), patch);

    let partial: WorkerPolicyPatch = serde_json::from_str(r#"{"alias":"x"}"#).unwrap();
    assert_eq!(partial.alias.as_deref(), Some("x"));
    assert_eq!(partial.max_jobs, None);
}

#[test]
fn control_event_round_trip() {
    let events = vec![
        ControlEvent::Log(LogRecord {
            seq: 1,
            ts: "2026-01-01T00:00:00Z".to_owned(),
            level: LogLevel::Info,
            source: LogSource::Conductor,
            worker_id: None,
            worker_alias: None,
            conductor_id: Some("cond-1".to_owned()),
            chapter: None,
            step: None,
            unit: None,
            kind: "run".to_owned(),
            message: "started".to_owned(),
            meta: json!({}),
        }),
        ControlEvent::WorkerUpdated(sample_summary()),
        ControlEvent::WorkerLeft {
            worker_id: "w-1".to_owned(),
        },
        ControlEvent::RunState {
            state: "running".to_owned(),
        },
    ];

    for event in &events {
        let text = serde_json::to_string(event).unwrap();
        assert_eq!(&serde_json::from_str::<ControlEvent>(&text).unwrap(), event);
    }

    assert!(serde_json::to_string(&events[2]).unwrap().contains(r#""event":"worker_left""#));
    assert!(serde_json::to_string(&events[3]).unwrap().contains(r#""event":"run_state""#));
    assert!(serde_json::to_string(&events[0]).unwrap().contains(r#""event":"log""#));
    assert!(
        serde_json::to_string(&events[1])
            .unwrap()
            .contains(r#""event":"worker_updated""#)
    );
}
