use super::*;
use crate::provider::{Capabilities, Cost, Endpoint, Limits, Policy, Reasoning, Runtime};
use crate::steps::StepId;

fn settings_with(items: &[(&str, Value)]) -> Settings {
    let mut settings = Settings::defaults();
    for (path, value) in items {
        settings.set(path, value.clone()).unwrap();
    }
    settings
}

fn provider(id: &str, model: &str, enabled: bool) -> Provider {
    Provider {
        name: id.to_owned(),
        runtime: Runtime {
            kind: "http".to_owned(),
            wire: "openai-chat".to_owned(),
        },
        endpoint: Endpoint {
            base: "http://127.0.0.1:1/v1".to_owned(),
            auth: None,
        },
        models: vec![model.to_owned()],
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
        enabled,
        api_key: None,
    }
}

#[test]
fn validation_rejects_fallback_without_designated_and_unknown_providers() {
    let settings = settings_with(&[(
        "models.steps",
        serde_json::json!({
            "digest.repair": { "fallback": { "provider": "a", "model": "m" } }
        }),
    )]);
    let err = validate(&settings, None).unwrap_err();
    assert!(err.contains("fallback"), "{err}");
    let settings = settings_with(&[(
        "models.default",
        serde_json::json!({ "provider": "missing", "model": "m" }),
    )]);
    let ids: BTreeSet<String> = ["a".to_owned()].into_iter().collect();
    assert!(validate(&settings, Some(&ids))
        .unwrap_err()
        .contains("unknown provider"));
    let settings = settings_with(&[(
        "models.shortlist",
        serde_json::json!([
            { "provider": "a", "model": "m" },
            { "provider": "a", "model": "m" }
        ]),
    )]);
    assert!(validate(&settings, None).unwrap_err().contains("twice"));
}

#[test]
fn chain_uses_designated_fallback_then_default_and_dedupes() {
    let providers: BTreeMap<String, Provider> = [
        ("a".to_owned(), provider("a", "ma", true)),
        ("b".to_owned(), provider("b", "mb", true)),
        ("c".to_owned(), provider("c", "mc", true)),
    ]
    .into_iter()
    .collect();
    let settings = settings_with(&[
        ("models.llm", serde_json::json!("c")),
        (
            "models.steps",
            serde_json::json!({
                "digest.repair": {
                    "model": { "provider": "a", "model": "ma" },
                    "fallback": { "provider": "b", "model": "mb" }
                }
            }),
        ),
    ]);
    let chain = effective_chain(&settings, Some(&providers), StepId::DigestRepair).unwrap();
    assert_eq!(chain.len(), 3);
    assert_eq!(chain[0].tier, RouteTier::Designated);
    assert_eq!(chain[1].tier, RouteTier::Fallback);
    assert_eq!(chain[2].tier, RouteTier::Default);
    assert_eq!(chain[2].provider, "c");

    let settings = settings_with(&[(
        "models.default",
        serde_json::json!({ "provider": "c", "model": "mc" }),
    ), (
        "models.steps",
        serde_json::json!({
            "digest.repair": {
                "model": { "provider": "c", "model": "mc" },
                "fallback": { "provider": "c", "model": "mc" }
            }
        }),
    )]);
    let chain = effective_chain(&settings, Some(&providers), StepId::DigestRepair).unwrap();
    assert_eq!(chain.len(), 1);
    assert_eq!(chain[0].tier, RouteTier::Designated);
}

#[test]
fn legacy_llm_setting_resolves_default_from_provider_model() {
    let providers: BTreeMap<String, Provider> = [("c".to_owned(), provider("c", "mc", true))]
        .into_iter()
        .collect();
    let settings = settings_with(&[("models.llm", serde_json::json!("c"))]);
    assert_eq!(
        effective_default(&settings, Some(&providers)),
        Some(ModelRef {
            provider: "c".to_owned(),
            model: "mc".to_owned(),
        })
    );
}

#[test]
fn model_plan_key_depends_only_on_primary_model() {
    let providers: BTreeMap<String, Provider> = [
        ("a".to_owned(), provider("a", "ma", true)),
        ("b".to_owned(), provider("b", "mb", true)),
    ]
    .into_iter()
    .collect();
    let base = settings_with(&[
        ("models.default", serde_json::json!({ "provider": "a", "model": "ma" })),
        (
            "models.steps",
            serde_json::json!({
                "digest.repair": {
                    "model": { "provider": "a", "model": "ma" },
                    "fallback": { "provider": "b", "model": "mb" }
                }
            }),
        ),
    ]);
    let changed_fallback = settings_with(&[
        ("models.default", serde_json::json!({ "provider": "a", "model": "ma" })),
        (
            "models.steps",
            serde_json::json!({
                "digest.repair": {
                    "model": { "provider": "a", "model": "ma" },
                    "fallback": null
                }
            }),
        ),
    ]);
    let changed_primary = settings_with(&[
        ("models.default", serde_json::json!({ "provider": "a", "model": "ma" })),
        (
            "models.steps",
            serde_json::json!({
                "digest.repair": {
                    "model": { "provider": "b", "model": "mb" },
                    "fallback": null
                }
            }),
        ),
    ]);
    let one = model_plan_key(&base, Some(&providers), StepId::DigestRepair).unwrap();
    let two = model_plan_key(&changed_fallback, Some(&providers), StepId::DigestRepair).unwrap();
    let three = model_plan_key(&changed_primary, Some(&providers), StepId::DigestRepair).unwrap();
    assert_eq!(one, two);
    assert_ne!(one, three);
}

#[test]
fn referenced_providers_include_execution_refs_not_shortlist_only() {
    let settings = settings_with(&[
        ("models.llm", serde_json::json!("legacy")),
        ("models.default", serde_json::json!({ "provider": "def", "model": "m" })),
        (
            "models.shortlist",
            serde_json::json!([{ "provider": "short", "model": "m" }]),
        ),
        (
            "models.steps",
            serde_json::json!({
                "digest.repair": {
                    "model": { "provider": "one", "model": "m" },
                    "fallback": { "provider": "two", "model": "m" }
                }
            }),
        ),
    ]);
    let refs = referenced_providers(&settings);
    assert!(refs.contains("legacy"));
    assert!(refs.contains("def"));
    assert!(refs.contains("one"));
    assert!(refs.contains("two"));
    assert!(!refs.contains("short"));
}

#[test]
fn only_model_steps_seed_the_model_plan_key() {
    assert!(is_model_step(StepId::DigestRepair));
    assert!(!is_model_step(StepId::DigestPrepare));
    assert!(!is_model_step(StepId::RenderSpeak));
}
