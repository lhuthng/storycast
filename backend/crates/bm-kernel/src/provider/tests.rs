use super::*;
use crate::failure::FailureKind;
use crate::steps::StepId;
use crate::testkit::{Answer as HttpAnswer, Rig, Server, MANIFEST};
use serde_json::json;

fn manifest_error(lua: &str) -> String {
    crate::testkit::load_provider(lua, "http://127.0.0.1:1")
        .unwrap_err()
        .to_string()
}

#[test]
fn a_provider_manifest_is_read_with_its_defaults() {
    let rig = Rig::new();
    rig.provider_at(MANIFEST, "http://127.0.0.1:1");
    let (_ws, pool) = rig.open();
    let provider = pool.provider().unwrap();
    assert_eq!(provider.name, "openrouter");
    assert_eq!(provider.models, ["x/a", "x/b"]);
    assert_eq!(provider.limits.rpm, 60);
    assert_eq!(provider.policy.timeout, 120);
    assert_eq!(provider.policy.backoff, Backoff(2, 30));
    assert_eq!(provider.capabilities.context, 200_000);
}

#[test]
fn a_call_specification_comes_from_the_step_or_the_chain() {
    let rig = Rig::new();
    rig.provider_at(MANIFEST, "http://127.0.0.1:1");
    let (_ws, pool) = rig.open();
    let provider = pool.provider().unwrap();
    let translate = provider.spec(StepId::DigestTranslate);
    assert_eq!(translate.model.as_deref(), Some("x/b"));
    assert_eq!(translate.temperature, 0.2);
    let repair = provider.spec(StepId::DigestRepair);
    assert_eq!(repair.model.as_deref(), Some("x/a"));
    assert_eq!(repair.max_out, 4096);
}

#[test]
fn a_manifest_this_build_cannot_talk_to_is_refused_at_load() {
    assert_eq!(
        manifest_error(&MANIFEST.replace("kind = \"http\"", "kind = \"python\"")),
        "model.lua: this build talks to a provider over http"
    );
    assert_eq!(
        manifest_error(&MANIFEST.replace("wire = \"openai-chat\"", "wire = \"anthropic\"")),
        "model.lua: this build speaks openai-chat, not anthropic"
    );
    assert_eq!(
        manifest_error(&MANIFEST.replace("model = \"x/b\"", "model = \"x/zzz\"")),
        "model.lua: calls.digest.translate names x/zzz, which is not in models"
    );
}

#[test]
fn a_provider_is_loaded_from_the_manifest_on_disk() {
    let rig = Rig::new();
    rig.provider_at(MANIFEST, "http://127.0.0.1:1");
    let library = rig.root.path().join("library");
    let (_, chain) = crate::runner::schedule::open(rig.root.path(), &library, "mybook").unwrap();
    assert!(!chain.has_fixtures());
    assert_eq!(chain.provider().unwrap().name, "openrouter");
}

#[test]
fn a_named_manifest_that_is_missing_names_the_setting() {
    let rig = Rig::new();
    rig.setting("models.llm", json!("missing"));
    let library = rig.root.path().join("library");
    let err = crate::runner::schedule::open(rig.root.path(), &library, "mybook")
        .unwrap_err()
        .to_string();
    assert!(err.contains("no provider manifest"), "{err}");
    assert!(err.contains("missing"), "{err}");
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

fn open(manifest: &str, base: &str) -> (Rig, Provider) {
    let rig = Rig::new();
    rig.provider_at(manifest, base);
    let (_ws, pool) = rig.open();
    let provider = pool.provider().unwrap().clone();
    (rig, provider)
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
    let (_rig, provider) = open(MANIFEST, &format!("{}/v1", server.base));
    let answer = ask(&provider, Some("sk-test")).unwrap();
    assert_eq!(answer.model, "x/a");
    assert_eq!(answer.text, "{\"ok\": true}");
    assert_eq!(answer.tokens_in, 12);
    assert_eq!(answer.tokens_out, 4);
    assert_eq!(answer.json, json!({"ok": true}));
    assert_eq!(server.hits(), 1);
}

#[test]
fn without_a_json_level_the_first_json_value_is_taken() {
    let server = Server::start(|_| vec![reply(200, "Sure! {\"a\": 1} done", "stop")]);
    let manifest = MANIFEST.replace("json = \"schema\"", "json = \"none\"");
    let (_rig, provider) = open(&manifest, &format!("{}/v1", server.base));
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
    let (_rig, provider) = open(MANIFEST, &format!("{}/v1", server.base));
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Rate);
    assert_eq!(failure.code, "rate_limited");
    assert_eq!(failure.retry_after, Some(7));
}

#[test]
fn an_authenticating_provider_that_refuses_stops_the_run() {
    let server = Server::start(|_| vec![error(401, "{\"error\":{\"message\":\"no key\"}}")]);
    let (_rig, provider) = open(MANIFEST, &format!("{}/v1", server.base));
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
    let (_rig, provider) = open(MANIFEST, &format!("{}/v1", server.base));
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Context);
    assert_eq!(failure.code, "too_long");
}

#[test]
fn a_truncated_answer_and_a_broken_one_are_content() {
    let server = Server::start(|_| vec![reply(200, "{\"ok\":", "length")]);
    let (_rig, provider) = open(MANIFEST, &format!("{}/v1", server.base));
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Content);
    assert_eq!(failure.code, "truncated");

    let server = Server::start(|_| vec![reply(200, "not json", "stop")]);
    let manifest = MANIFEST.replace("json = \"schema\"", "json = \"object\"");
    let (_rig, provider) = open(&manifest, &format!("{}/v1", server.base));
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Content);
    assert_eq!(failure.code, "no_answer");
}

#[test]
fn a_transport_failure_moves_to_the_next_model() {
    let server = Server::start(|_| vec![error(500, "oops")]);
    let (_rig, provider) = open(MANIFEST, &format!("{}/v1", server.base));
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Transport);
    assert_eq!(failure.code, "server_error");
    assert_eq!(server.hits(), 2);
}

#[test]
fn a_private_address_needs_the_manifest_to_allow_it() {
    let server = Server::start(|_| vec![reply(200, "{\"ok\": true}", "stop")]);
    let manifest = MANIFEST.replace("allow_private = true", "allow_private = false");
    let (_rig, provider) = open(&manifest, &format!("{}/v1", server.base));
    let failure = ask(&provider, Some("sk-test")).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Config);
    assert_eq!(failure.code, "private_address");
    assert_eq!(server.hits(), 0);
}
