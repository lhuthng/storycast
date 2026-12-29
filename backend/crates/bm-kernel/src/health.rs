//! Conductor-side provider/model health flags derived from model route events.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ledger::LogKind;
use crate::models::{now_ms, ProviderRouteHealth, RouteBlock, RouteHealth};
use crate::provider::Provider;
use crate::failure::FailureKind;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelHealth {
    #[serde(default)]
    entries: BTreeMap<String, ProviderHealthEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderHealthEntry {
    #[serde(default)]
    pub key: KeyHealth,
    #[serde(default)]
    pub models: BTreeMap<String, ModelHealthEntry>,
    #[serde(default)]
    pub clear_streak: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyHealth {
    #[serde(default)]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    #[serde(default)]
    pub fails: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelHealthEntry {
    #[serde(default)]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at_ms: Option<u64>,
}

impl KeyHealth {
    fn expire(&mut self, now: u64) {
        if matches!(self.state.as_str(), "cooling" | "breaker")
            && self.until_ms.is_none_or(|until| until <= now)
        {
            self.state.clear();
            self.until_ms = None;
            self.fails = 0;
        }
    }
}

const BREAKER_FAILS: u32 = 5;
const BREAKER_SKIP_SECS: u64 = 300;
const COOLDOWN_MIN_SECS: u64 = 1;
const COOLDOWN_MAX_SECS: u64 = 15 * 60;

impl ModelHealth {
    pub fn entry(&self, provider: &str) -> Option<&ProviderHealthEntry> {
        self.entries.get(provider)
    }

    pub fn clear_provider(&mut self, provider: &str) {
        self.entries.remove(provider);
    }

    fn bump_streak(&mut self, provider: &str) -> u32 {
        let Some(entry) = self.entries.get_mut(provider) else {
            return 0;
        };
        let repeated = matches!(
            entry.key.state.as_str(),
            "quota" | "breaker" | "cooling"
        );
        if repeated {
            entry.clear_streak = entry.clear_streak.saturating_add(1).min(4);
        }
        entry.clear_streak
    }

    /// Clear the API health endpoint: keep a bounded clear streak so repeat
    /// failures after manual lifts back off longer.
    pub fn lift_provider(&mut self, provider: &str) {
        let streak = self.bump_streak(provider);
        self.entries.insert(
            provider.to_owned(),
            ProviderHealthEntry {
                clear_streak: streak,
                ..Default::default()
            },
        );
    }

    pub fn lift_key(&mut self, provider: &str) {
        let _ = self.bump_streak(provider);
        if let Some(entry) = self.entries.get_mut(provider) {
            entry.key = KeyHealth::default();
        }
    }

    pub fn lift_model(&mut self, provider: &str, model: Option<&str>) {
        if let Some(entry) = self.entries.get_mut(provider) {
            match model {
                Some(model) => {
                    entry.models.remove(model);
                }
                None => entry.models.clear(),
            }
        }
    }

    pub fn apply_events(&mut self, events: &[LogKind]) -> bool {
        let mut changed = false;
        let now = now_ms();
        for event in events {
            let provider = match event {
                LogKind::Call { provider, .. } if !provider.is_empty() => provider,
                LogKind::RouteAttempt { provider, .. } if !provider.is_empty() => provider,
                _ => continue,
            };
            let before = self.entries.get(provider).cloned();
            match event {
                LogKind::Call {
                    requested_model,
                    model,
                    ..
                } => {
                    if let Some(entry) = self.entries.get_mut(provider) {
                        entry.key.state.clear();
                        entry.key.until_ms = None;
                        entry.key.fails = 0;
                        entry.clear_streak = 0;
                        let cleared_model = requested_model.as_deref().unwrap_or(model);
                        entry.models.remove(model);
                        entry.models.remove(cleared_model);
                    }
                }
                LogKind::RouteAttempt {
                    model,
                    error_kind,
                    error_code,
                    retry_after,
                    ..
                } => {
                    let entry = self.entries.entry(provider.clone()).or_default();
                    entry.key.expire(now);
                    let kind = error_kind.as_str();
                    if error_code != "model_unavailable" {
                        entry.key.last_error_kind = Some(error_kind.clone());
                        entry.key.last_error_code = Some(error_code.clone());
                        entry.key.last_at_ms = Some(now);
                    }
                    match error_code.as_str() {
                        "auth" | "no_secret" => {
                            entry.key.state = "invalid".to_owned();
                            entry.key.until_ms = None;
                        }
                        "quota" => {
                            entry.key.state = "quota".to_owned();
                            entry.key.until_ms = None;
                        }
                        "model_unavailable" => {
                            entry.models.insert(
                                model.clone(),
                                ModelHealthEntry {
                                    state: "unavailable".to_owned(),
                                    until_ms: None,
                                    last_error_code: Some(error_code.clone()),
                                    last_at_ms: Some(now),
                                },
                            );
                        }
                        "rate_limited" if kind == FailureKind::Rate.to_string() => {
                            entry.key.fails = entry.key.fails.saturating_add(1);
                            let base = retry_after.unwrap_or_else(|| {
                                2u64.saturating_mul(1u64 << entry.key.fails.min(16).saturating_sub(1))
                                    .min(30)
                            });
                            let mult = 1u64 << entry.clear_streak.min(4);
                            let wait = base
                                .saturating_mul(mult)
                                .clamp(COOLDOWN_MIN_SECS, COOLDOWN_MAX_SECS);
                            entry.key.state = "cooling".to_owned();
                            entry.key.until_ms = Some(now + wait * 1000);
                        }
                        _ if kind == FailureKind::Rate.to_string() => {
                            entry.key.fails = entry.key.fails.saturating_add(1);
                            let mult = 1u64 << entry.clear_streak.min(4);
                            let wait = retry_after
                                .unwrap_or(30)
                                .saturating_mul(mult)
                                .clamp(COOLDOWN_MIN_SECS, COOLDOWN_MAX_SECS);
                            entry.key.state = "cooling".to_owned();
                            entry.key.until_ms = Some(now + wait * 1000);
                        }
                        _ if matches!(kind, "transport" | "timeout") => {
                            entry.key.fails = entry.key.fails.saturating_add(1);
                            if entry.key.fails >= BREAKER_FAILS {
                                let mult = 1u64 << entry.clear_streak.min(4);
                                let skip = (BREAKER_SKIP_SECS * mult).min(3600);
                                entry.key.state = "breaker".to_owned();
                                entry.key.until_ms = Some(now + skip * 1000);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            if self.entries.get(provider) != before.as_ref() {
                changed = true;
            }
        }
        changed
    }

    pub fn snapshot(&self, providers: &BTreeMap<String, Provider>) -> RouteHealth {
        let now = now_ms();
        let mut snap = RouteHealth::default();
        for (id, provider) in providers {
            let health = self.entries.get(id);
            let mut route = ProviderRouteHealth {
                disabled: !provider.enabled,
                key: None,
                models: BTreeMap::new(),
            };
            if let Some(key) = health.map(|entry| &entry.key) {
                let blocks = match key.state.as_str() {
                    "invalid" | "quota" => true,
                    "cooling" | "breaker" => key.until_ms.is_some_and(|until| until > now),
                    _ => false,
                };
                if blocks {
                    route.key = Some(RouteBlock {
                        kind: key.state.clone(),
                        until_ms: key.until_ms,
                    });
                }
            }
            if let Some(entry) = health {
                for (model, model_health) in &entry.models {
                    let blocks = match model_health.state.as_str() {
                        "unavailable" => true,
                        "cooling" => model_health.until_ms.is_some_and(|until| until > now),
                        _ => false,
                    };
                    if blocks {
                        route.models.insert(
                            model.clone(),
                            RouteBlock {
                                kind: model_health.state.clone(),
                                until_ms: model_health.until_ms,
                            },
                        );
                    }
                }
            }
            if route.disabled || route.key.is_some() || !route.models.is_empty() {
                snap.providers.insert(id.clone(), route);
            }
        }
        snap
    }
}

#[cfg(test)]
mod tests;
