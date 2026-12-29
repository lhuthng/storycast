use super::*;
use crate::failure::{Action, FailureKind};
use crate::keys::{sha256, Key};
use crate::ledger::LogKind;
use crate::steps::StepId;
use crate::testkit::{Answer, Server};

fn mock_llm() -> Server {
    let body: Value = json!({
        "model": "m1",
        "choices": [{
            "message": { "role": "assistant", "content": "{\"ok\":true}" },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 3, "completion_tokens": 1 }
    });
    let models = json!({ "data": [
        { "id": "m1", "context_length": 4096 },
        { "id": "m2" }
    ]});
    Server::start(move |_| {
        vec![
            Answer {
                path: "/v1/models",
                status: 200,
                headers: Vec::new(),
                body: models.to_string().into_bytes(),
            },
            Answer {
                path: "/v1/chat/completions",
                status: 200,
                headers: Vec::new(),
                body: body.to_string().into_bytes(),
            },
        ]
    })
}

#[tokio::test]
async fn provider_endpoints_redact_keys_test_models_and_protect_references() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("mybook");
    let _ws = Workspace::create_at(&ws_dir, "mybook", &json!({})).unwrap();
    let mock = mock_llm();
    let bm_dir = dir.path().join(".bm");
    std::fs::create_dir_all(&bm_dir).unwrap();
    std::fs::write(
        bm_dir.join("llm.json"),
        json!({
            "providers": {
                "p": {
                    "kind": "openai",
                    "base_url": format!("{}/v1", mock.base),
                    "api_key": "sk-secret-1234",
                    "model": "m1"
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let server = ConductorServer::new(
        ws_dir.clone(),
        StorePaths::new(dir.path()),
        "join-secret-123".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", handle.addr());
    let client = reqwest::Client::new();

    let listed: Value = client
        .get(format!("{base}/providers"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let provider = &listed["providers"][0];
    assert_eq!(provider["id"], "p");
    assert_eq!(provider["has_key"], true);
    assert_eq!(provider["key_hint"], "••••1234");
    assert!(provider.get("api_key").is_none());

    let models: Value = client
        .get(format!("{base}/providers/p/models?q=m1"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(models["models"].as_array().unwrap().len(), 1);
    assert_eq!(models["models"][0]["id"], "m1");
    assert_eq!(models["models"][0]["context_length"], 4096);

    let test_models: Value = client
        .post(format!("{base}/providers/p/test"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "mode": "models" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(test_models["ok"], true);
    assert_eq!(test_models["models_count"], 2);

    let test_chat: Value = client
        .post(format!("{base}/providers/p/test"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "mode": "chat", "model": "m1" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(test_chat["ok"], true, "{test_chat}");
    assert_eq!(test_chat["model"], "m1");

    // PUT without api_key preserves the stored key.
    let draft: Value = client
        .post(format!("{base}/provider-models/search"))
        .bearer_auth(handle.auth_token())
        .json(&json!({
            "kind": "openai",
            "base_url": format!("{}/v1", mock.base),
            "model": "m1",
            "api_key": "sk-draft",
            "q": "m2"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(draft["models"].as_array().unwrap().len(), 1);
    assert_eq!(draft["models"][0]["id"], "m2");

    let saved: Value = client
        .put(format!("{base}/providers/p"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "base_url": format!("{}/v1", mock.base), "model": "m1" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["has_key"], true);
    assert_eq!(saved["key_hint"], "••••1234");

    let saved: Value = client
        .put(format!("{base}/providers/p"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "clear_key": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["has_key"], false);

    // Reference protection and force delete.
    client
        .patch(format!("{base}/settings"))
        .bearer_auth(handle.auth_token())
        .json(&json!({
            "models.default": { "provider": "p", "model": "m1" }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let refused = client
        .delete(format!("{base}/providers/p"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), reqwest::StatusCode::CONFLICT);
    let forced = client
        .delete(format!("{base}/providers/p?force=true"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap();
    assert!(forced.status().is_success());
    handle.shutdown();
}

#[tokio::test]
async fn stats_endpoint_aggregates_calls_route_errors_and_gate_verdicts() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("mybook");
    let mut ws = Workspace::create_at(&ws_dir, "mybook", &json!({})).unwrap();
    let key = Key::from(sha256(b"k"));
    ws.ledger_mut()
        .append(LogKind::Call {
            unit: crate::ids::Unit::Book,
            step: StepId::DigestRepair,
            part: 1,
            attempt: 1,
            key,
            model: "m1".to_owned(),
            tokens_in: 10,
            tokens_out: 5,
            cost: 0.01,
            call: sha256(b"call"),
            answer: sha256(b"answer"),
            verdict: Action::Next,
            provider: "p".to_owned(),
            tier: "designated".to_owned(),
            requested_model: Some("m1".to_owned()),
            latency_ms: Some(100),
        })
        .unwrap();
    ws.ledger_mut()
        .append(LogKind::RouteAttempt {
            unit: crate::ids::Unit::Book,
            step: StepId::DigestRepair,
            part: 1,
            attempt: 1,
            key,
            provider: "p".to_owned(),
            model: "m1".to_owned(),
            tier: "designated".to_owned(),
            error_kind: FailureKind::Rate.to_string(),
            error_code: "rate_limited".to_owned(),
            retry_after: Some(30),
            latency_ms: 20,
        })
        .unwrap();
    ws.ledger_mut()
        .append(LogKind::Verdict {
            unit: crate::ids::Unit::Book,
            step: StepId::DigestRepair,
            attempt: 1,
            key,
            action: Action::Retry,
            code: Some("dropped_quotes".to_owned()),
            why: Some("missing quote".to_owned()),
            by: Some("gate.repair".to_owned()),
        })
        .unwrap();

    let server = ConductorServer::new(
        ws_dir.clone(),
        StorePaths::new(dir.path()),
        "join-secret-123".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", handle.addr());
    let stats: Value = reqwest::Client::new()
        .get(format!("{base}/stats?step=digest.repair"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stats["totals"]["calls"], 1);
    assert_eq!(stats["totals"]["successes"], 1);
    assert_eq!(stats["totals"]["route_errors"], 1);
    assert_eq!(stats["groups"].as_array().unwrap().len(), 1);
    assert_eq!(stats["groups"][0]["route_errors"]["rate:rate_limited"], 1);
    assert_eq!(stats["script_errors"][0]["code"], "dropped_quotes");
    assert_eq!(stats["script_errors"][0]["count"], 1);

    let filtered: Value = reqwest::Client::new()
        .get(format!("{base}/stats?provider=nope"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(filtered["totals"]["calls"], 0);
    assert_eq!(filtered["groups"].as_array().unwrap().len(), 0);
    handle.shutdown();
}

fn capture_auth_server() -> (String, std::sync::mpsc::Receiver<Option<String>>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = Vec::new();
            let mut byte = [0u8; 1];
            while matches!(stream.read(&mut byte), Ok(1)) {
                buf.push(byte[0]);
                if buf.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let head = String::from_utf8_lossy(&buf).to_ascii_lowercase();
            let auth = head.lines().find_map(|line| {
                line.strip_prefix("authorization:")
                    .map(|value| value.trim().to_owned())
            });
            let body = r#"{"data":[{"id":"m1"}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = tx.send(auth.filter(|value| !value.is_empty()));
        }
    });
    (format!("http://{addr}/v1"), rx)
}

#[tokio::test]
async fn draft_search_inherits_stored_key_only_for_the_same_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("mybook");
    let _ws = Workspace::create_at(&ws_dir, "mybook", &json!({})).unwrap();
    let (same_base, same_auth) = capture_auth_server();
    let bm_dir = dir.path().join(".bm");
    std::fs::create_dir_all(&bm_dir).unwrap();
    std::fs::write(
        bm_dir.join("llm.json"),
        json!({
            "providers": {
                "p": {
                    "kind": "openai",
                    "base_url": format!("{same_base}/"),
                    "api_key": "sk-secret-1234",
                    "model": "m1"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let server = ConductorServer::new(
        ws_dir,
        StorePaths::new(dir.path()),
        "join-secret-draft".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", handle.addr());
    let client = reqwest::Client::new();

    let same: Value = client
        .post(format!("{base}/provider-models/search"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "id": "p", "base_url": same_base, "model": "m1", "q": "m1" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(same["models"][0]["id"], "m1");
    assert_eq!(
        same_auth.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
        Some("bearer sk-secret-1234".to_owned())
    );

    let (other_base, other_auth) = capture_auth_server();
    let other: Value = client
        .post(format!("{base}/provider-models/search"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "id": "p", "base_url": other_base, "model": "m1", "q": "m1" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(other["models"][0]["id"], "m1");
    assert_eq!(
        other_auth.recv_timeout(std::time::Duration::from_secs(5)).unwrap(),
        None
    );
    handle.shutdown();
}

#[tokio::test]
async fn put_provider_validates_url_and_preserves_key_on_empty_string() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("mybook");
    let _ws = Workspace::create_at(&ws_dir, "mybook", &json!({})).unwrap();
    let bm_dir = dir.path().join(".bm");
    std::fs::create_dir_all(&bm_dir).unwrap();
    std::fs::write(
        bm_dir.join("llm.json"),
        json!({
            "providers": {
                "p": {
                    "kind": "openai",
                    "base_url": "http://127.0.0.1:1/v1",
                    "api_key": "sk-密钥一二三四",
                    "model": "m1"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let server = ConductorServer::new(
        ws_dir,
        StorePaths::new(dir.path()),
        "join-secret-put".to_owned(),
    )
    .unwrap();
    let handle = server.bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", handle.addr());
    let client = reqwest::Client::new();

    let listed: Value = client
        .get(format!("{base}/providers"))
        .bearer_auth(handle.auth_token())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed["providers"][0]["key_hint"], "••••一二三四");

    let bad_scheme = client
        .put(format!("{base}/providers/p"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "base_url": "ftp://example.test/v1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_scheme.status(), reqwest::StatusCode::BAD_REQUEST);
    let bad_host = client
        .put(format!("{base}/providers/p"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "base_url": "http://" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_host.status(), reqwest::StatusCode::BAD_REQUEST);

    let saved: Value = client
        .put(format!("{base}/providers/p"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "api_key": "" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["has_key"], true);
    assert_eq!(saved["key_hint"], "••••一二三四");

    let cleared: Value = client
        .put(format!("{base}/providers/p"))
        .bearer_auth(handle.auth_token())
        .json(&json!({ "clear_key": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cleared["has_key"], false);
    handle.shutdown();
}
