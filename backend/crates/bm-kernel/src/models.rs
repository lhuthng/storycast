//! Per-workspace model routing: default model, step overrides, fallback chains,
//! referenced-provider selection, and route health snapshots.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::{sha256, Hash32};
use crate::provider::Provider;
use crate::settings::Settings;
use crate::steps::{kind, Kind, StepId};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    pub fn parse(value: &Value, at: &str) -> Result<ModelRef, String> {
        let Some(obj) = value.as_object() else {
            return Err(format!("{at} must be an object with provider and model"));
        };
        let provider = obj
            .get("provider")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("{at}.provider must be a non-empty string"))?;
        let model = obj
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| format!("{at}.model must be a non-empty string"))?;
        Ok(ModelRef {
            provider: provider.to_owned(),
            model: model.to_owned(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteTier {
    Designated,
    Fallback,
    Default,
}

impl RouteTier {
    pub fn as_str(self) -> &'static str {
        match self {
            RouteTier::Designated => "designated",
            RouteTier::Fallback => "fallback",
            RouteTier::Default => "default",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub provider: String,
    pub model: String,
    pub tier: RouteTier,
}

#[derive(Debug, Clone, Default)]
pub struct StepConfig {
    pub model: Option<ModelRef>,
    pub fallback: Option<ModelRef>,
}

pub fn model_steps() -> Vec<(&'static str, StepId)> {
    [
        StepId::DigestTranslate,
        StepId::DigestRepair,
        StepId::DigestJudge,
        StepId::DigestBible,
        StepId::DigestAttribution,
        StepId::DigestStaging,
        StepId::DigestSound,
    ]
    .into_iter()
    .map(|step| (step.name(), step))
    .collect()
}

pub fn model_step_from_name(name: &str) -> Option<StepId> {
    model_steps()
        .into_iter()
        .find(|(step_name, _)| *step_name == name)
        .map(|(_, step)| step)
}

pub fn parse_steps(settings: &Settings) -> Result<BTreeMap<StepId, StepConfig>, String> {
    let mut out = BTreeMap::new();
    let Some(value) = settings.get("models.steps") else {
        return Ok(out);
    };
    if value.is_null() {
        return Ok(out);
    }
    let Some(obj) = value.as_object() else {
        return Err("models.steps must be an object".to_owned());
    };
    for (name, entry) in obj {
        let step = model_step_from_name(name)
            .ok_or_else(|| format!("models.steps.{name} is not a model step"))?;
        if entry.is_null() {
            continue;
        }
        let Some(cfg) = entry.as_object() else {
            return Err(format!("models.steps.{name} must be an object"));
        };
        let model = match cfg.get("model") {
            None | Some(Value::Null) => None,
            Some(value) => Some(ModelRef::parse(value, &format!("models.steps.{name}.model"))?),
        };
        let fallback = match cfg.get("fallback") {
            None | Some(Value::Null) => None,
            Some(value) => Some(ModelRef::parse(
                value,
                &format!("models.steps.{name}.fallback"),
            )?),
        };
        if fallback.is_some() && model.is_none() {
            return Err(format!(
                "models.steps.{name}.fallback needs models.steps.{name}.model"
            ));
        }
        out.insert(
            step,
            StepConfig {
                model,
                fallback,
            },
        );
    }
    Ok(out)
}

pub fn parse_shortlist(settings: &Settings) -> Result<Vec<ModelRef>, String> {
    let Some(value) = settings.get("models.shortlist") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(list) = value.as_array() else {
        return Err("models.shortlist must be a list".to_owned());
    };
    let mut out = Vec::with_capacity(list.len());
    for (at, item) in list.iter().enumerate() {
        out.push(ModelRef::parse(item, &format!("models.shortlist[{at}]"))?);
    }
    Ok(out)
}

/// The workspace default model: explicit `models.default`, else legacy `models.llm`
/// with that provider's configured model.
pub fn effective_default(
    settings: &Settings,
    providers: Option<&BTreeMap<String, Provider>>,
) -> Option<ModelRef> {
    if let Some(value) = settings.get("models.default") {
        if !value.is_null() {
            if let Ok(model) = ModelRef::parse(value, "models.default") {
                return Some(model);
            }
        }
    }
    let id = settings
        .get("models.llm")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())?;
    let model = match providers {
        Some(providers) => providers
            .get(id)
            .and_then(|provider| provider.models.first().cloned()),
        None => None,
    }?;
    Some(ModelRef {
        provider: id.to_owned(),
        model,
    })
}

pub fn effective_chain(
    settings: &Settings,
    providers: Option<&BTreeMap<String, Provider>>,
    step: StepId,
) -> Result<Vec<Route>, String> {
    let steps = parse_steps(settings)?;
    let default = effective_default(settings, providers)
        .ok_or_else(|| format!("the workspace has no default model for {}", step.name()))?;
    let mut chain: Vec<Route> = Vec::new();
    let mut push = |route: Route| {
        if !chain
            .iter()
            .any(|seen| seen.provider == route.provider && seen.model == route.model)
        {
            chain.push(route);
        }
    };
    if let Some(config) = steps.get(&step) {
        if let Some(model) = &config.model {
            push(Route {
                provider: model.provider.clone(),
                model: model.model.clone(),
                tier: RouteTier::Designated,
            });
            if let Some(fallback) = &config.fallback {
                push(Route {
                    provider: fallback.provider.clone(),
                    model: fallback.model.clone(),
                    tier: RouteTier::Fallback,
                });
            }
        }
    }
    push(Route {
        provider: default.provider,
        model: default.model,
        tier: RouteTier::Default,
    });
    Ok(chain)
}

pub fn model_plan_key(
    settings: &Settings,
    providers: Option<&BTreeMap<String, Provider>>,
    step: StepId,
) -> Option<Hash32> {
    let primary = effective_default(settings, providers).map(|default| {
        let step_model = parse_steps(settings)
            .ok()
            .and_then(|steps| steps.get(&step).and_then(|cfg| cfg.model.clone()));
        step_model.unwrap_or(default)
    })?;
    let canonical = serde_json::to_vec(&serde_json::json!({
        "provider": primary.provider,
        "model": primary.model,
    }))
    .ok()?;
    Some(sha256(&canonical))
}

pub fn referenced_providers(settings: &Settings) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(id) = settings
        .get("models.llm")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        out.insert(id.to_owned());
    }
    if let Some(value) = settings.get("models.default") {
        if let Ok(model) = ModelRef::parse(value, "models.default") {
            out.insert(model.provider);
        }
    }
    if let Ok(steps) = parse_steps(settings) {
        for config in steps.values() {
            if let Some(model) = &config.model {
                out.insert(model.provider.clone());
            }
            if let Some(fallback) = &config.fallback {
                out.insert(fallback.provider.clone());
            }
        }
    }
    out
}

pub fn validate(settings: &Settings, provider_ids: Option<&BTreeSet<String>>) -> Result<(), String> {
    let Some(models) = settings.get("models") else {
        return Ok(());
    };
    if !models.is_object() {
        return Err("models must be an object".to_owned());
    }
    let check_ref = |model: &ModelRef, at: &str| -> Result<(), String> {
        if let Some(ids) = provider_ids {
            if !ids.contains(&model.provider) {
                return Err(format!("{at} names unknown provider {:?}", model.provider));
            }
        }
        Ok(())
    };
    if let Some(value) = settings.get("models.default") {
        if !value.is_null() {
            let model = ModelRef::parse(value, "models.default")?;
            check_ref(&model, "models.default")?;
        }
    }
    if let Some(llm) = settings.get("models.llm") {
        if !llm.is_null() {
            let Some(id) = llm.as_str() else {
                return Err("models.llm must be a string".to_owned());
            };
            if !id.trim().is_empty() {
                if let Some(ids) = provider_ids {
                    if !ids.contains(id.trim()) {
                        return Err(format!("models.llm names unknown provider {id:?}"));
                    }
                }
            }
        }
    }
    let steps = parse_steps(settings)?;
    for (step, config) in &steps {
        let at = format!("models.steps.{}", step.name());
        if let Some(model) = &config.model {
            check_ref(model, &format!("{at}.model"))?;
        }
        if let Some(fallback) = &config.fallback {
            check_ref(fallback, &format!("{at}.fallback"))?;
        }
    }
    let shortlist = parse_shortlist(settings)?;
    let mut seen = BTreeSet::new();
    for (at, model) in shortlist.iter().enumerate() {
        check_ref(model, &format!("models.shortlist[{at}]"))?;
        if !seen.insert((model.provider.as_str(), model.model.as_str())) {
            return Err(format!("models.shortlist[{at}] is listed twice"));
        }
    }
    Ok(())
}

/// Snapshot of conductor health flags shipped in a model job packet.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RouteHealth {
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderRouteHealth>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProviderRouteHealth {
    #[serde(default)]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<RouteBlock>,
    #[serde(default)]
    pub models: BTreeMap<String, RouteBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteBlock {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
}

impl RouteBlock {
    fn blocks(&self, now_ms: u64) -> bool {
        match self.kind.as_str() {
            "invalid" | "quota" | "disabled" => true,
            "cooling" | "breaker" | "unavailable" => self.until_ms.is_none_or(|until| until > now_ms),
            _ => self.until_ms.is_some_and(|until| until > now_ms),
        }
    }
}

impl RouteHealth {
    pub fn blocked_reason(&self, provider: &Provider, model: &str, now_ms: u64) -> Option<String> {
        let entry = self.providers.get(&provider.name);
        if !provider.enabled || entry.is_some_and(|entry| entry.disabled) {
            return Some("disabled".to_owned());
        }
        if let Some(block) = entry.and_then(|entry| entry.key.as_ref()) {
            if block.blocks(now_ms) {
                return Some(format!("key {}", block.kind));
            }
        }
        if let Some(block) = entry.and_then(|entry| entry.models.get(model)) {
            if block.blocks(now_ms) {
                return Some(block.kind.clone());
            }
        }
        None
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn primary_provider<'a>(
    settings: &Settings,
    providers: &'a BTreeMap<String, Provider>,
    step: StepId,
) -> Option<&'a Provider> {
    let chain = effective_chain(settings, Some(providers), step).ok()?;
    chain
        .first()
        .and_then(|route| providers.get(&route.provider))
}

/// The smallest declared context across a step's effective route chain, so
/// part cuts fit every route that can fail over.
pub fn min_context(
    settings: &Settings,
    providers: &BTreeMap<String, Provider>,
    step: StepId,
) -> Option<u64> {
    match effective_chain(settings, Some(providers), step) {
        Ok(chain) if !chain.is_empty() => chain
            .iter()
            .filter_map(|route| {
                providers
                    .get(&route.provider)
                    .map(|provider| provider.capabilities.context)
            })
            .min(),
        _ => settings
            .get("models.llm")
            .and_then(Value::as_str)
            .and_then(|id| providers.get(id))
            .map(|provider| provider.capabilities.context),
    }
}

pub fn provider_with_min_context(
    settings: &Settings,
    providers: &BTreeMap<String, Provider>,
    step: StepId,
) -> Option<Provider> {
    let mut provider = primary_provider(settings, providers, step)?.clone();
    if let Some(context) = min_context(settings, providers, step) {
        provider.capabilities.context = context;
    }
    Some(provider)
}

/// Whether a step is a model step whose model configuration participates in its key.
pub fn is_model_step(step: StepId) -> bool {
    kind(step) == Kind::Model || step == StepId::DigestPrepare
}

#[cfg(test)]
mod tests;
