//! Workspace LLM stats aggregated from ledger call, route-failure, and gate events.

use super::*;
use crate::steps::StepId;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub(super) struct StatsCache {
    pub ledger_len: usize,
    pub key: String,
    pub value: Value,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct StatsQuery {
    #[serde(default)]
    since_seq: Option<u64>,
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Default)]
struct Group {
    step: String,
    provider: String,
    model: String,
    tier: String,
    calls: u64,
    successes: u64,
    retries: u64,
    fallback_attempts: u64,
    fallback_successes: u64,
    route_errors: BTreeMap<String, u64>,
    tokens_in: u64,
    tokens_out: u64,
    cost: f64,
    latency_sum: u64,
    latency_count: u64,
    latency_max: u64,
}

impl Group {
    fn add_latency(&mut self, latency: Option<u64>) {
        if let Some(latency) = latency {
            self.latency_sum = self.latency_sum.saturating_add(latency);
            self.latency_count += 1;
            self.latency_max = self.latency_max.max(latency);
        }
    }

    fn view(&self) -> Value {
        json!({
            "step": self.step,
            "provider": self.provider,
            "model": self.model,
            "tier": self.tier,
            "calls": self.calls,
            "successes": self.successes,
            "retries": self.retries,
            "fallback_attempts": self.fallback_attempts,
            "fallback_successes": self.fallback_successes,
            "route_errors": self.route_errors,
            "tokens_in": self.tokens_in,
            "tokens_out": self.tokens_out,
            "cost": self.cost,
            "avg_latency_ms": if self.latency_count > 0 { Some(self.latency_sum as f64 / self.latency_count as f64) } else { None },
            "max_latency_ms": if self.latency_count > 0 { Some(self.latency_max) } else { None },
        })
    }
}

fn stage_is_render(step: StepId) -> bool {
    matches!(
        step.stage(),
        crate::steps::Stage::Render | crate::steps::Stage::Merge
    )
}

pub(super) async fn get_stats(
    _auth: Authed,
    State(state): State<ConductorState>,
    Query(query): Query<StatsQuery>,
) -> ApiResult<Json<Value>> {
    let ws = Workspace::open_dir(&state.workspace_dir)?;
    let ledger = ws.ledger();
    let key = format!(
        "{:?}|{:?}|{:?}|{:?}",
        query.since_seq, query.step, query.provider, query.model
    );
    if let Ok(cache) = state.stats_cache.read() {
        if let Some(cached) = cache.as_ref() {
            if cached.ledger_len == ledger.events().len() && cached.key == key {
                return Ok(Json(cached.value.clone()));
            }
        }
    }
    let since = query.since_seq.unwrap_or(0);
    let mut groups: BTreeMap<(String, String, String, String), Group> = BTreeMap::new();
    let mut script_errors: BTreeMap<(String, String, String), u64> = BTreeMap::new();
    let mut kernel_refusals: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut tts_failures: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut totals = json!({
        "calls": 0u64,
        "successes": 0u64,
        "retries": 0u64,
        "route_errors": 0u64,
        "fallback_attempts": 0u64,
        "fallback_successes": 0u64,
        "tokens_in": 0u64,
        "tokens_out": 0u64,
        "cost": 0.0f64,
    });
    let step_filter = query.step.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let provider_filter = query
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model_filter = query.model.as_deref().map(str::trim).filter(|s| !s.is_empty());
    for event in ledger.events() {
        if event.seq < since {
            continue;
        }
        match &event.kind {
            crate::ledger::LogKind::Call {
                step,
                provider,
                tier,
                requested_model,
                model,
                tokens_in,
                tokens_out,
                cost,
                verdict,
                latency_ms,
                ..
            } => {
                let step_name = step.name().to_owned();
                let group_model = requested_model
                    .clone()
                    .filter(|model| !model.is_empty())
                    .unwrap_or_else(|| model.clone());
                if step_filter.is_some_and(|f| f != step_name) {
                    continue;
                }
                if provider_filter.is_some_and(|f| f != provider.as_str()) {
                    continue;
                }
                if model_filter.is_some_and(|f| f != group_model.as_str()) {
                    continue;
                }
                let entry = groups
                    .entry((
                        step_name.clone(),
                        provider.clone(),
                        group_model.clone(),
                        tier.clone(),
                    ))
                    .or_insert_with(|| Group {
                        step: step_name,
                        provider: provider.clone(),
                        model: group_model,
                        tier: tier.clone(),
                        ..Group::default()
                    });
                entry.calls += 1;
                if *verdict == crate::failure::Action::Next {
                    entry.successes += 1;
                    if tier == "fallback" {
                        entry.fallback_successes += 1;
                    }
                } else {
                    entry.retries += 1;
                }
                if tier == "fallback" {
                    entry.fallback_attempts += 1;
                }
                entry.tokens_in = entry.tokens_in.saturating_add(*tokens_in);
                entry.tokens_out = entry.tokens_out.saturating_add(*tokens_out);
                entry.cost += *cost;
                entry.add_latency(*latency_ms);
                totals["calls"] = json!(totals["calls"].as_u64().unwrap_or(0) + 1);
                if *verdict == crate::failure::Action::Next {
                    totals["successes"] =
                        json!(totals["successes"].as_u64().unwrap_or(0) + 1);
                    if tier == "fallback" {
                        totals["fallback_successes"] =
                            json!(totals["fallback_successes"].as_u64().unwrap_or(0) + 1);
                    }
                } else {
                    totals["retries"] = json!(totals["retries"].as_u64().unwrap_or(0) + 1);
                }
                if tier == "fallback" {
                    totals["fallback_attempts"] =
                        json!(totals["fallback_attempts"].as_u64().unwrap_or(0) + 1);
                }
                totals["tokens_in"] =
                    json!(totals["tokens_in"].as_u64().unwrap_or(0) + *tokens_in);
                totals["tokens_out"] =
                    json!(totals["tokens_out"].as_u64().unwrap_or(0) + *tokens_out);
                totals["cost"] = json!(totals["cost"].as_f64().unwrap_or(0.0) + *cost);
            }
            crate::ledger::LogKind::RouteAttempt {
                step,
                provider,
                model,
                tier,
                error_kind,
                error_code,
                latency_ms,
                ..
            } => {
                let step_name = step.name().to_owned();
                if step_filter.is_some_and(|f| f != step_name) {
                    continue;
                }
                if provider_filter.is_some_and(|f| f != provider.as_str()) {
                    continue;
                }
                if model_filter.is_some_and(|f| f != model.as_str()) {
                    continue;
                }
                let entry = groups
                    .entry((
                        step_name.clone(),
                        provider.clone(),
                        model.clone(),
                        tier.clone(),
                    ))
                    .or_insert_with(|| Group {
                        step: step_name,
                        provider: provider.clone(),
                        model: model.clone(),
                        tier: tier.clone(),
                        ..Group::default()
                    });
                let code_key = format!("{error_kind}:{error_code}");
                *entry.route_errors.entry(code_key).or_insert(0) += 1;
                entry.add_latency(Some(*latency_ms));
                if tier == "fallback" {
                    entry.fallback_attempts += 1;
                    totals["fallback_attempts"] =
                        json!(totals["fallback_attempts"].as_u64().unwrap_or(0) + 1);
                }
                totals["route_errors"] =
                    json!(totals["route_errors"].as_u64().unwrap_or(0) + 1);
            }
            crate::ledger::LogKind::Verdict {
                step,
                action,
                code,
                by,
                ..
            } if *action != crate::failure::Action::Next => {
                let step_name = step.name().to_owned();
                if step_filter.is_some_and(|f| f != step_name) {
                    continue;
                }
                let code = code.clone().unwrap_or_else(|| "no_code".to_owned());
                match by {
                    Some(by) => {
                        *script_errors
                            .entry((step_name, by.clone(), code))
                            .or_insert(0) += 1;
                    }
                    None => {
                        *kernel_refusals.entry((step_name, code)).or_insert(0) += 1;
                    }
                }
            }
            crate::ledger::LogKind::Failed { failure, unit, .. } => {
                let Some(chapter) = unit.chapter() else {
                    continue;
                };
                let _ = chapter;
                if stage_is_render(failure.blame) {
                    let step_name = failure.blame.name().to_owned();
                    if step_filter.is_some_and(|f| f != step_name) {
                        continue;
                    }
                    *tts_failures
                        .entry((step_name, failure.code.clone()))
                        .or_insert(0) += 1;
                }
            }
            _ => {}
        }
    }
    let groups_json: Vec<Value> = groups.values().map(Group::view).collect();
    let script_json: Vec<Value> = script_errors
        .into_iter()
        .map(|((step, by, code), count)| json!({ "step": step, "by": by, "code": code, "count": count }))
        .collect();
    let kernel_json: Vec<Value> = kernel_refusals
        .into_iter()
        .map(|((step, code), count)| json!({ "step": step, "code": code, "count": count }))
        .collect();
    let tts_json: Vec<Value> = tts_failures
        .into_iter()
        .map(|((step, code), count)| json!({ "step": step, "code": code, "count": count }))
        .collect();
    let last_seq = ledger.events().last().map(|event| event.seq).unwrap_or(0);
    let value = json!({
        "groups": groups_json,
        "script_errors": script_json,
        "kernel_refusals": kernel_json,
        "tts_failures": tts_json,
        "totals": totals,
        "generated_from_seq": last_seq,
    });
    if let Ok(mut cache) = state.stats_cache.write() {
        *cache = Some(StatsCache {
            ledger_len: ledger.events().len(),
            key,
            value: value.clone(),
        });
    }
    Ok(Json(value))
}
