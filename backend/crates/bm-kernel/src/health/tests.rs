use super::*;
use crate::keys::{sha256, Key};
use crate::provider::{
    Capabilities, Cost, Endpoint, Limits, Policy, Provider, Reasoning, Runtime,
};
use crate::steps::StepId;

fn provider() -> Provider {
    Provider {
        name: "test".to_owned(),
        runtime: Runtime {
            kind: "http".to_owned(),
            wire: "openai-chat".to_owned(),
        },
        endpoint: Endpoint {
            base: "http://127.0.0.1:1/v1".to_owned(),
            auth: None,
        },
        models: vec!["x/a".to_owned()],
        capabilities: Capabilities {
            json: "none".to_owned(),
            context: 8192,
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
        api_key: None,
    }
}

fn attempt(provider: &str, model: &str, kind: &str, code: &str, retry_after: Option<u64>) -> LogKind {
    LogKind::RouteAttempt {
        unit: crate::ids::Unit::Book,
        step: StepId::DigestRepair,
        part: 0,
        attempt: 1,
        key: Key::from(sha256(b"k")),
        provider: provider.to_owned(),
        model: model.to_owned(),
        tier: "designated".to_owned(),
        error_kind: kind.to_owned(),
        error_code: code.to_owned(),
        retry_after,
        latency_ms: 10,
    }
}

fn call(provider: &str, model: &str) -> LogKind {
    LogKind::Call {
        unit: crate::ids::Unit::Book,
        step: StepId::DigestRepair,
        part: 0,
        attempt: 1,
        key: Key::from(sha256(b"k")),
        model: model.to_owned(),
        tokens_in: 1,
        tokens_out: 1,
        cost: 0.0,
        call: sha256(b"c"),
        answer: sha256(b"a"),
        verdict: crate::failure::Action::Next,
        provider: provider.to_owned(),
        tier: "designated".to_owned(),
        requested_model: Some(model.to_owned()),
        latency_ms: Some(10),
    }
}

#[test]
fn auth_and_quota_are_hard_key_flags_cleared_by_success() {
    let providers: BTreeMap<String, Provider> = [("test".to_owned(), provider())].into_iter().collect();
    let mut health = ModelHealth::default();
    health.apply_events(&[attempt("test", "x/a", "config", "auth", None)]);
    let snap = health.snapshot(&providers);
    assert_eq!(
        snap.providers["test"].key.as_ref().map(|b| b.kind.as_str()),
        Some("invalid")
    );
    health.clear_provider("test");
    assert!(health.snapshot(&providers).providers.is_empty());

    health.apply_events(&[attempt("test", "x/a", "config", "quota", None)]);
    assert_eq!(
        health.snapshot(&providers).providers["test"]
            .key
            .as_ref()
            .map(|b| b.kind.as_str()),
        Some("quota")
    );
    health.apply_events(&[call("test", "x/a")]);
    assert!(health.snapshot(&providers).providers.is_empty());
}

#[test]
fn rate_limit_sets_cooldown_and_model_missing_sets_model_flag() {
    let providers: BTreeMap<String, Provider> = [("test".to_owned(), provider())].into_iter().collect();
    let mut health = ModelHealth::default();
    health.apply_events(&[attempt("test", "x/a", "rate", "rate_limited", Some(120))]);
    let snap = health.snapshot(&providers);
    let key = snap.providers["test"].key.as_ref().unwrap();
    assert_eq!(key.kind, "cooling");
    assert!(key.until_ms.unwrap() > now_ms() + 60_000);

    let mut health = ModelHealth::default();
    health.apply_events(&[attempt(
        "test",
        "x/b",
        "permanent",
        "model_unavailable",
        None,
    )]);
    let snap = health.snapshot(&providers);
    assert_eq!(
        snap.providers["test"]
            .models
            .get("x/b")
            .map(|b| b.kind.as_str()),
        Some("unavailable")
    );
}

#[test]
fn lifting_a_quota_flag_extends_the_next_breaker_cooldown() {
    let providers: BTreeMap<String, Provider> = [("test".to_owned(), provider())].into_iter().collect();
    let mut health = ModelHealth::default();
    health.apply_events(&[attempt("test", "x/a", "config", "quota", None)]);
    health.lift_provider("test");
    assert_eq!(health.entries["test"].clear_streak, 1);
    for _ in 0..5 {
        health.apply_events(&[attempt("test", "x/a", "transport", "server_error", None)]);
    }
    let snap = health.snapshot(&providers);
    let key = snap.providers["test"].key.as_ref().unwrap();
    assert_eq!(key.kind, "breaker");
    assert!(key.until_ms.unwrap() > now_ms() + 500_000);
}
