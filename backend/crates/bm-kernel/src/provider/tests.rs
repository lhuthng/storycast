use super::*;
use crate::failure::FailureKind;
use crate::steps::StepId;
use crate::testkit::{Answer as HttpAnswer, Rig, Server};
use serde_json::json;
use std::collections::BTreeMap;

fn test_provider(base: &str) -> Provider {
    Provider {
        name: "test".to_owned(),
        runtime: Runtime {
            kind: "http".to_owned(),
            wire: "openai-chat".to_owned(),
        },
        endpoint: Endpoint {
            base: base.to_owned(),
            auth: Some(Auth {
                secret: "llm.json".to_owned(),
            }),
        },
        models: vec!["x/a".to_owned()],
        capabilities: Capabilities {
            json: "none".to_owned(),
            context: 131_072,
            reasoning: Reasoning {
                max: 8000,
                default: 0,
            },
        },
        limits: Limits::default(),
        cost: Cost::default(),
        policy: Policy::default(),
        calls: BTreeMap::new(),
        allow_private: true,
        enabled: true,
        api_key: Some("sk-test".to_owned()),
    }
}

#[test]
fn a_provider_is_loaded_from_the_llm_setting() {
    let rig = Rig::new();
    rig.provider_at("http://127.0.0.1:1/v1");
    let (_ws, pool) = rig.open();
    let provider = pool.provider().unwrap();
    assert_eq!(provider.name, "test");
    assert_eq!(provider.models, ["x/a"]);
    assert_eq!(provider.endpoint.base, "http://127.0.0.1:1/v1");
    assert_eq!(provider.endpoint.auth.as_ref().unwrap().secret, "llm.json");
    assert_eq!(provider.api_key.as_deref(), Some("sk-test"));
    assert_eq!(provider.capabilities.json, "none");
}

#[test]
fn a_provider_is_loaded_from_llm_json_on_disk() {
    let rig = Rig::new();
    rig.provider_at("http://127.0.0.1:1/v1");
    let library = rig.root.path().join("library");
    let (_, chain) = crate::runner::schedule::open(rig.root.path(), &library, "mybook").unwrap();
    assert!(!chain.has_fixtures());
    assert_eq!(chain.provider().unwrap().name, "test");
}

#[test]
fn a_named_provider_that_is_missing_names_the_setting() {
    let rig = Rig::new();
    rig.setting("models.llm", json!("missing"));
    let library = rig.root.path().join("library");
    let err = crate::runner::schedule::open(rig.root.path(), &library, "mybook")
        .unwrap_err()
        .to_string();
    assert!(err.contains("no LLM provider"), "{err}");
    assert!(err.contains("missing"), "{err}");
    assert!(err.contains("llm.json"), "{err}");
}

#[test]
fn a_provider_entry_needs_a_base_url_and_a_model() {
    let rig = Rig::new();
    let dir = rig.root.path().join(".bm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("llm.json"),
        json!({ "providers": { "test": { "kind": "openai", "base_url": "http://127.0.0.1:1/v1" } } })
            .to_string(),
    )
    .unwrap();
    rig.setting("models.llm", json!("test"));
    let library = rig.root.path().join("library");
    let err = crate::runner::schedule::open(rig.root.path(), &library, "mybook")
        .unwrap_err()
        .to_string();
    assert!(err.contains("base_url and a model"), "{err}");
}

#[test]
fn a_workspace_that_names_no_provider_loads_with_none() {
    let rig = Rig::new();
    let (_ws, pool) = rig.open();
    assert!(pool.provider().is_none());
}

fn reply(status: u16, content: &str, finish: &str) -> HttpAnswer {
    let body = json!({
        "model": "x/a",
        "choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": finish}],
        "usage": {"prompt_tokens": 12, "completion_tokens": 4}
    })
    .to_string();
    HttpAnswer {
        path: "/v1/chat/completions",
        status,
        headers: Vec::new(),
        body: body.into_bytes(),
    }
}

fn error(status: u16, body: &str) -> HttpAnswer {
    HttpAnswer {
        path: "/v1/chat/completions",
        status,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
    }
}

fn open(base: &str) -> Provider {
    test_provider(&format!("{base}/v1"))
}

fn hello() -> [Message; 1] {
    [Message {
        role: "user".to_owned(),
        content: "hi".to_owned(),
    }]
}

fn ask(provider: &Provider, secret: Option<&str>) -> Result<Answer, Failure> {
    let spec = provider.spec(StepId::DigestRepair);
    call(
        provider,
        secret,
        &spec,
        StepId::DigestRepair,
        &hello(),
        None,
    )
}

#[test]
fn a_call_goes_out_and_comes_back_decoded() {
    let server = Server::start(|_| vec![reply(200, "{\"ok\": true}", "stop")]);
    let provider = open(&server.base);
    let answer = ask(&provider, Some("sk-test")).unwrap();
    assert_eq!(answer.model, "x/a");
    assert_eq!(answer.text, "{\"ok\": true}");
    assert_eq!(answer.tokens_in, 12);
    assert_eq!(answer.tokens_out, 4);
    assert_eq!(answer.json, json!({"ok": true}));
    assert_eq!(server.hits(), 1);
}

#[test]
fn the_first_json_value_is_taken_from_surrounding_text() {
    let server = Server::start(|_| vec![reply(200, "Sure! {\"a\": 1} done", "stop")]);
    let provider = open(&server.base);
    let answer = ask(&provider, Some("sk-test")).unwrap();
    assert_eq!(answer.json, json!({"a": 1}));
    assert_eq!(answer.text, "Sure! {\"a\": 1} done");
}

#[test]
fn a_rate_limit_waits_as_long_as_the_provider_says() {
    let server = Server::start(|_| {
        vec![HttpAnswer {
            path: "/v1/chat/completions",
            status: 429,
            headers: vec![("retry-after", "7".to_owned())],
            body: Vec::new(),
        }]
    });
    let provider = open(&server.base);
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Rate);
    assert_eq!(failure.code, "rate_limited");
    assert_eq!(failure.retry_after, Some(7));
}

#[test]
fn an_authenticating_provider_that_refuses_stops_the_run() {
    let server = Server::start(|_| vec![error(401, "{\"error\":{\"message\":\"no key\"}}")]);
    let provider = open(&server.base);
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    let url = format!("{}/v1/chat/completions", server.base);
    assert_eq!(failure.kind, FailureKind::Config);
    assert_eq!(failure.code, "auth");
    assert!(
        failure
            .why
            .ends_with(&format!(": HTTP 401 from {url}: no key")),
        "{}",
        failure.why
    );
}

#[test]
fn a_call_too_long_is_a_context_failure() {
    let server = Server::start(|_| {
        vec![error(
            400,
            "{\"error\":{\"message\":\"This model's maximum context length is 4096 tokens\"}}",
        )]
    });
    let provider = open(&server.base);
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Context);
    assert_eq!(failure.code, "too_long");
}

#[test]
fn a_truncated_answer_and_a_broken_one_are_content() {
    let server = Server::start(|_| vec![reply(200, "{\"ok\":", "length")]);
    let provider = open(&server.base);
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Content);
    assert_eq!(failure.code, "truncated");

    let server = Server::start(|_| vec![reply(200, "not json", "stop")]);
    let provider = open(&server.base);
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Content);
    assert_eq!(failure.code, "no_answer");
    assert!(failure.why.contains("finish_reason=stop"), "{}", failure.why);
    assert!(failure.why.contains("not json"), "{}", failure.why);
}

#[test]
fn content_filter_and_empty_answers_include_diagnostics() {
    let server = Server::start(|_| vec![reply(200, "", "content_filter")]);
    let provider = open(&server.base);
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Content);
    assert_eq!(failure.code, "content_filter");
    assert!(
        failure.why.contains("finish_reason=content_filter"),
        "{}",
        failure.why
    );

    let server = Server::start(|_| vec![reply(200, "", "stop")]);
    let provider = open(&server.base);
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Transport);
    assert_eq!(failure.code, "no_answer");
    assert!(failure.why.contains("empty answer"), "{}", failure.why);
    assert!(failure.why.contains("choices=1"), "{}", failure.why);
}

#[test]
fn a_transport_failure_moves_to_the_next_model() {
    let server = Server::start(|_| vec![error(500, "oops")]);
    let mut provider = open(&server.base);
    provider.models.push("x/b".to_owned());
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Transport);
    assert_eq!(failure.code, "server_error");
    assert_eq!(server.hits(), 2);
}

#[test]
fn a_provider_block_is_a_permanent_failure_without_retry() {
    let server = Server::start(|_| {
        vec![HttpAnswer {
            path: "/v1/chat/completions",
            status: 400,
            headers: vec![("x-request-id", "req-1".to_owned())],
            body: json!({
                "error": {
                    "code": "request_rejected",
                    "message": "The model rejected this request. Check the request fields and try again."
                }
            })
            .to_string()
            .into_bytes(),
        }]
    });
    let provider = open(&server.base);
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Permanent);
    assert_eq!(failure.code, "rejected");
    assert!(failure.why.contains("HTTP 400"), "{}", failure.why);
    assert!(failure.why.contains("The model rejected this request."), "{}", failure.why);
    assert!(failure.why.contains("request req-1"), "{}", failure.why);
    assert!(!failure.comes_back());
    assert_eq!(server.hits(), 1);
}

#[test]
fn a_private_address_is_refused_when_the_provider_does_not_allow_it() {
    let server = Server::start(|_| vec![reply(200, "{\"ok\": true}", "stop")]);
    let mut provider = open(&server.base);
    provider.allow_private = false;
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Config);
    assert_eq!(failure.code, "private_address");
    assert_eq!(server.hits(), 0);
}

#[test]
fn all_providers_load_with_enabled_context_and_referenced_packing() {
    let rig = Rig::new();
    let dir = rig.root.path().join(".bm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("llm.json"),
        json!({
            "providers": {
                "a": {
                    "kind": "openai",
                    "base_url": "http://127.0.0.1:1/v1",
                    "api_key": "sk-a",
                    "model": "ma",
                    "context": 4096
                },
                "b": {
                    "kind": "openai",
                    "base_url": "http://127.0.0.1:1/v1",
                    "api_key": "sk-b",
                    "model": "mb",
                    "enabled": false
                },
                "c": {
                    "kind": "openai",
                    "base_url": "http://127.0.0.1:1/v1",
                    "api_key": "sk-c",
                    "model": "mc"
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    let providers = super::registry::load_providers(rig.root.path()).unwrap();
    assert_eq!(providers.len(), 3);
    assert_eq!(providers["a"].capabilities.context, 4096);
    assert!(!providers["b"].enabled);
    assert_eq!(providers["c"].capabilities.context, 131_072);

    let mut settings = crate::settings::Settings::defaults();
    settings
        .set(
            "models.default",
            json!({ "provider": "a", "model": "ma" }),
        )
        .unwrap();
    settings
        .set(
            "models.steps",
            json!({
                "digest.repair": {
                    "model": { "provider": "b", "model": "mb" },
                    "fallback": null
                }
            }),
        )
        .unwrap();
    let bytes = super::referenced_llm_json(rig.root.path(), &settings)
        .unwrap()
        .unwrap();
    let packed: Value = serde_json::from_slice(&bytes).unwrap();
    let ids: Vec<&str> = packed["providers"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(ids, ["a", "b"]);
}

#[test]
fn allow_private_accepts_exact_loopback_hosts_only() {
    let rig = Rig::new();
    let dir = rig.root.path().join(".bm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("llm.json"),
        json!({
            "providers": {
                "local": { "kind": "openai", "base_url": "http://localhost:11434/v1", "model": "m" },
                "v4": { "kind": "openai", "base_url": "http://127.0.0.1:11434/v1", "model": "m" },
                "v6": { "kind": "openai", "base_url": "http://[::1]:11434/v1", "model": "m" },
                "evil": { "kind": "openai", "base_url": "http://localhost.evil.test/v1", "model": "m" },
                "sub": { "kind": "openai", "base_url": "http://notlocalhost/v1", "model": "m" }
            }
        })
        .to_string(),
    )
    .unwrap();
    let providers = registry::load_providers(rig.root.path()).unwrap();
    assert!(providers["local"].allow_private);
    assert!(providers["v4"].allow_private);
    assert!(providers["v6"].allow_private);
    assert!(!providers["evil"].allow_private);
    assert!(!providers["sub"].allow_private);
}

#[test]
fn entry_fingerprint_includes_provider_kind() {
    let openai = json!({ "kind": "openai", "base_url": "http://x/v1", "api_key": "k" });
    let gemini = json!({ "kind": "gemini", "base_url": "http://x/v1", "api_key": "k" });
    assert_ne!(
        registry::entry_fingerprint(&openai),
        registry::entry_fingerprint(&gemini)
    );
}

#[test]
fn sse_stream_assembles_chunks_and_usage() {
    let sse = concat!(
        ": openrouter keepalive\n\n",
        "data: {\"model\":\"x/a\",\"choices\":[{\"delta\":{\"reasoning\":\"thinking...\"}}]}\n\n",
        "data: {\"model\":\"x/a\",\"choices\":[{\"delta\":{\"content\":\"{\\\"ok\\\":\"}}]}\n\n",
        "data: {\"model\":\"x/a\",\"choices\":[{\"delta\":{\"content\":\"true}\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":42,\"completion_tokens\":9}}\n\n",
        "data: [DONE]\n\n"
    );
    let server = Server::start(|_| {
        vec![HttpAnswer {
            path: "/v1/chat/completions",
            status: 200,
            headers: vec![("content-type", "text/event-stream; charset=utf-8".to_owned())],
            body: sse.as_bytes().to_vec(),
        }]
    });
    let provider = open(&server.base);
    let spec = CallSpec::default();
    let ans = call_one(
        &provider,
        Some("sk-test"),
        &spec,
        "x/a",
        StepId::DigestRepair,
        &hello(),
        None,
    )
    .unwrap();
    assert_eq!(ans.json, json!({ "ok": true }));
    assert_eq!(ans.tokens_in, 42);
    assert_eq!(ans.tokens_out, 9);
    assert_eq!(server.hits(), 1);
}

#[test]
fn sse_stream_aborts_on_runaway_reasoning_without_content() {
    let big_thought = "a".repeat(12_000);
    let chunk = format!(
        "data: {{\"model\":\"x/a\",\"choices\":[{{\"delta\":{{\"reasoning\":\"{big_thought}\"}}}}]}}\n\n"
    );
    let sse = format!("{chunk}{chunk}{chunk}data: [DONE]\n\n");
    let server = Server::start(|_| {
        vec![HttpAnswer {
            path: "/v1/chat/completions",
            status: 200,
            headers: vec![("content-type", "text/event-stream".to_owned())],
            body: sse.into_bytes(),
        }]
    });
    let provider = open(&server.base);
    let spec = CallSpec::default();
    let err = call_one(
        &provider,
        Some("sk-test"),
        &spec,
        "x/a",
        StepId::DigestRepair,
        &hello(),
        None,
    )
    .unwrap_err();
    assert_eq!(err.kind, FailureKind::Content);
    assert_eq!(err.code, "reasoning_runaway");
}

#[test]
fn reasoning_spec_is_sent_and_retries_without_it_on_400() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        let mut bodies = Vec::new();
        for idx in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..pos]);
                    let len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if raw.len() >= pos + 4 + len {
                        bodies.push(raw[pos + 4..pos + 4 + len].to_vec());
                        break;
                    }
                }
            }
            let (status, body) = if idx == 0 {
                (
                    "400 Bad Request",
                    r#"{"error":{"message":"unknown field: reasoning"}}"#.to_owned(),
                )
            } else {
                (
                    "200 OK",
                    json!({
                        "model": "x/a",
                        "choices": [{"message": {"role": "assistant", "content": "{\"ok\":true}"}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 5, "completion_tokens": 3}
                    })
                    .to_string(),
                )
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
        }
        bodies
    });

    let provider = open(&format!("http://{addr}"));
    let spec = CallSpec {
        reasoning: 2048,
        ..CallSpec::default()
    };
    let ans = call_one(
        &provider,
        Some("sk-test"),
        &spec,
        "x/a",
        StepId::DigestRepair,
        &hello(),
        None,
    )
    .unwrap();
    assert_eq!(ans.json, json!({ "ok": true }));
    let bodies = handle.join().unwrap();
    assert_eq!(bodies.len(), 2);
    let req0: Value = serde_json::from_slice(&bodies[0]).unwrap();
    let req1: Value = serde_json::from_slice(&bodies[1]).unwrap();
    assert_eq!(req0["stream"], true);
    assert_eq!(req0["reasoning"]["max_tokens"], 2048);
    assert!(req1.get("reasoning").is_none());
}

#[test]
fn openrouter_provider_sets_default_reasoning_caps() {
    let rig = Rig::new();
    let dir = rig.root.path().join(".bm");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("llm.json"),
        json!({
            "providers": {
                "or": { "kind": "openai", "base_url": "https://openrouter.ai/api/v1", "model": "nvidia/nemotron:free", "api_key": "k" },
                "local": { "kind": "ollama", "base_url": "http://127.0.0.1:11434/v1", "model": "qwen" }
            }
        })
        .to_string(),
    )
    .unwrap();
    let providers = registry::load_providers(rig.root.path()).unwrap();
    assert_eq!(providers["or"].calls["digest.repair"].reasoning, 2048);
    assert_eq!(providers["or"].calls["digest.translate"].reasoning, 4096);
    assert_eq!(providers["local"].calls["digest.repair"].reasoning, 0);
}
