//! Conductor endpoints for provider keys, tests, model discovery, and health flags.

mod crud;
mod health;
mod models;
mod test;

#[cfg(test)]
mod tests;

pub(super) use crud::{delete_provider, list_providers, put_provider};
pub(super) use health::clear_provider_health;
pub(super) use models::{provider_models, search_provider_models_draft};
pub(super) use test::test_provider;

use super::*;
use serde::Deserialize;

#[derive(Debug, Clone, Default)]
pub(super) struct CachedModels {
    pub fingerprint: String,
    pub fetched_at: u64,
    pub models: Vec<Value>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ProviderUpsert {
    pub(super) kind: Option<String>,
    pub(super) base_url: Option<String>,
    pub(super) model: Option<String>,
    pub(super) api_key: Option<String>,
    pub(super) clear_key: Option<bool>,
    pub(super) api_key_env: Option<String>,
    pub(super) context: Option<u64>,
    pub(super) enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct TestRequest {
    #[serde(default)]
    pub(super) mode: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ModelsQuery {
    #[serde(default)]
    pub(super) q: Option<String>,
    #[serde(default)]
    pub(super) refresh: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct DraftModelsRequest {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) kind: Option<String>,
    #[serde(default)]
    pub(super) base_url: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
    #[serde(default)]
    pub(super) api_key: Option<String>,
    #[serde(default)]
    pub(super) clear_key: bool,
    #[serde(default)]
    pub(super) api_key_env: Option<String>,
    #[serde(default)]
    pub(super) context: Option<u64>,
    #[serde(default)]
    pub(super) q: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ForceQuery {
    #[serde(default)]
    pub(super) force: bool,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ClearHealthRequest {
    #[serde(default)]
    pub(super) scope: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn normalized_base_url(value: &str) -> String {
    value.trim().trim_end_matches('/').to_ascii_lowercase()
}

fn key_hint(entry: &Value) -> Option<String> {
    let key = entry.get("api_key").and_then(Value::as_str).unwrap_or("");
    if key.is_empty() {
        return None;
    }
    let count = key.chars().count();
    if count <= 8 {
        return Some("••••".to_owned());
    }
    let tail: String = key.chars().skip(count - 4).collect();
    Some(format!("••••{tail}"))
}

fn health_view(health: &crate::health::ModelHealth, id: &str, enabled: bool) -> Value {
    let now = crate::models::now_ms();
    let Some(entry) = health.entry(id) else {
        return json!({
            "disabled": !enabled,
            "key": crate::health::KeyHealth::default(),
            "models": {},
        });
    };
    let mut key = entry.key.clone();
    if matches!(key.state.as_str(), "cooling" | "breaker")
        && key.until_ms.is_none_or(|until| until <= now)
    {
        key.state.clear();
        key.until_ms = None;
    }
    let models: BTreeMap<String, crate::health::ModelHealthEntry> = entry
        .models
        .iter()
        .filter(|(_, model)| {
            !(model.state == "cooling" && model.until_ms.is_none_or(|until| until <= now))
        })
        .map(|(name, model)| (name.clone(), model.clone()))
        .collect();
    json!({
        "disabled": !enabled,
        "key": key,
        "models": models,
    })
}

fn provider_view(id: &str, entry: &Value, health: &crate::health::ModelHealth) -> Value {
    let enabled = entry
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    json!({
        "id": id,
        "kind": entry.get("kind").and_then(Value::as_str).unwrap_or("openai"),
        "base_url": entry.get("base_url").and_then(Value::as_str).unwrap_or(""),
        "model": entry.get("model").and_then(Value::as_str).unwrap_or(""),
        "context": entry.get("context").and_then(Value::as_u64).unwrap_or(131_072),
        "enabled": enabled,
        "has_key": entry
            .get("api_key")
            .and_then(Value::as_str)
            .is_some_and(|key| !key.is_empty()),
        "key_hint": key_hint(entry),
        "api_key_env": entry
            .get("api_key_env")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty()),
        "health": health_view(health, id, enabled),
    })
}

fn sanitize_message(text: &str) -> String {
    let mut clean = text.to_owned();
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        if let Some(message) = value.pointer("/error/message").and_then(Value::as_str) {
            clean = message.to_owned();
        }
    }
    if clean.chars().count() > 240 {
        let mut end: String = clean.chars().take(240).collect();
        end.push('…');
        clean = end;
    }
    clean
}
