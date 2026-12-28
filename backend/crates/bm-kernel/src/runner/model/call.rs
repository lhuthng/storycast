//! Routed model call: configured chain, availability failover, per-route
//! attempt recording, and final no-route failures.

use std::time::Instant;

use serde_json::Value;

use crate::failure::{Failure, FailureKind};
use crate::ledger::LogKind;
use crate::models::{self, Route};
use crate::provider::{self, Answer, CallSpec, Message, Provider};
use crate::runner::{CallMeta, Frame, Runner};
use crate::steps::StepId;

pub(crate) struct RouteUsed {
    pub cost_in: f64,
    pub cost_out: f64,
}

pub(crate) struct RoutedFailure {
    pub failure: Failure,
    pub provider: String,
    pub tier: String,
    pub requested_model: Option<String>,
    pub latency_ms: Option<u64>,
}

pub(crate) enum RoutedCall {
    Answer(Answer, RouteUsed),
    Failure(RoutedFailure),
}

/// The provider used for system message/spec setup and the designated model
/// named by the configured chain.
pub(crate) fn designated_setup(
    r: &Runner<'_>,
    frame: &Frame<'_>,
) -> Result<(Provider, String), Failure> {
    let settings = r.ws.settings();
    let providers = r.chain.providers();
    let routes = match models::effective_chain(settings, Some(providers), frame.step) {
        Ok(routes) if !routes.is_empty() => routes,
        Ok(_) => Vec::new(),
        Err(why) => {
            if let Some(provider) = r.chain.provider() {
                let model = provider.models.first().cloned().unwrap_or_default();
                return Ok((provider.clone(), model));
            }
            return Err(Failure::new(
                FailureKind::Config,
                "no_model_route",
                why,
                frame.step,
                frame.attempt,
            ));
        }
    };
    let Some(first) = routes.first() else {
        return Err(Failure::new(
            FailureKind::Config,
            "no_model_route",
            "the configured model chain is empty",
            frame.step,
            frame.attempt,
        ));
    };
    let provider = routes
        .iter()
        .find_map(|route| providers.get(&route.provider).cloned())
        .or_else(|| r.chain.provider().cloned())
        .ok_or_else(|| {
            Failure::new(
                FailureKind::Config,
                "no_model_route",
                format!("provider {:?} is not configured", first.provider),
                frame.step,
                frame.attempt,
            )
        })?;
    Ok((provider, first.model.clone()))
}

/// The designated model name from configured settings (falls back to the given
/// provider's first model when no model settings exist).
pub(crate) fn designated_model(
    r: &Runner<'_>,
    frame: &Frame<'_>,
    provider: &Provider,
) -> String {
    models::effective_chain(r.ws.settings(), Some(r.chain.providers()), frame.step)
        .ok()
        .and_then(|routes| routes.first().map(|route| route.model.clone()))
        .or_else(|| provider.models.first().cloned())
        .unwrap_or_default()
}

pub(crate) fn routed_call(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    part_no: u16,
    attempt: u32,
    spec: &CallSpec,
    messages: &[Message],
    schema: Option<&Value>,
) -> anyhow::Result<RoutedCall> {
    let settings = r.ws.settings().clone();
    let providers = r.chain.providers().clone();
    let health = r.chain.route_health();
    let configured = match models::effective_chain(&settings, Some(&providers), frame.step) {
        Ok(configured) => configured,
        Err(why) => {
            return Ok(RoutedCall::Failure(RoutedFailure {
                failure: Failure::new(
                    FailureKind::Config,
                    "no_model_route",
                    why,
                    frame.step,
                    attempt,
                ),
                provider: String::new(),
                tier: String::new(),
                requested_model: None,
                latency_ms: None,
            }))
        }
    };
    let now = models::now_ms();
    let mut failures: Vec<RoutedFailure> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut skipped_waits: Vec<u64> = Vec::new();
    let mut skipped_cooling = false;
    for (index, route) in configured.iter().enumerate() {
        let Some(provider) = providers.get(&route.provider).cloned() else {
            skipped.push(format!(
                "{}/{}: missing provider",
                route.provider, route.model
            ));
            continue;
        };
        if !provider.enabled {
            skipped.push(format!("{}/{}: disabled", route.provider, route.model));
            continue;
        }
        if let Some(reason) = health.blocked_reason(&provider, &route.model, now) {
            if reason.contains("cooling") || reason.contains("breaker") {
                let until = health
                    .providers
                    .get(&provider.name)
                    .and_then(|entry| {
                        let mut times = Vec::new();
                        if let Some(key) = &entry.key {
                            if matches!(key.kind.as_str(), "cooling" | "breaker") {
                                if let Some(until) = key.until_ms {
                                    times.push(until);
                                }
                            }
                        }
                        if let Some(model) = entry.models.get(&route.model) {
                            if model.kind == "cooling" {
                                if let Some(until) = model.until_ms {
                                    times.push(until);
                                }
                            }
                        }
                        times.into_iter().min()
                    })
                    .unwrap_or(now + 1_000);
                skipped_waits.push(until);
                skipped_cooling |= reason.contains("cooling");
            }
            skipped.push(format!(
                "{}/{}: {}",
                route.provider, route.model, reason
            ));
            continue;
        }
        let route_model = if index == 0 {
            spec.model
                .clone()
                .filter(|model| !model.trim().is_empty())
                .unwrap_or_else(|| route.model.clone())
        } else {
            route.model.clone()
        };
        let mut route_spec = if index == 0 {
            spec.clone()
        } else {
            provider.spec(frame.step)
        };
        route_spec.model = Some(route_model.clone());
        let secret = provider.api_key.clone().or_else(|| {
            provider
                .endpoint
                .auth
                .as_ref()
                .and_then(|auth| r.ws.secrets().get(&auth.secret))
        });
        let started = Instant::now();
        let result = provider::call_one(
            &provider,
            secret.as_deref(),
            &route_spec,
            &route_model,
            frame.step,
            messages,
            schema,
        );
        let latency_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        r.call_meta = Some(CallMeta {
            provider: provider.name.clone(),
            tier: route.tier.as_str().to_owned(),
            requested_model: Some(route_model.clone()),
            latency_ms: Some(latency_ms),
        });
        match result {
            Ok(answer) => {
                return Ok(RoutedCall::Answer(
                    answer,
                    RouteUsed {
                        cost_in: provider.cost.r#in,
                        cost_out: provider.cost.out,
                    },
                ))
            }
            Err(failure)
                if failure.kind == FailureKind::Content
                    || failure.kind == FailureKind::Contract =>
            {
                return Ok(RoutedCall::Failure(RoutedFailure {
                    failure,
                    provider: provider.name.clone(),
                    tier: route.tier.as_str().to_owned(),
                    requested_model: Some(route_model),
                    latency_ms: Some(latency_ms),
                }));
            }
            Err(failure) => {
                r.ws.ledger_mut().append(LogKind::RouteAttempt {
                    unit: *frame.unit,
                    step: frame.step,
                    part: part_no,
                    attempt,
                    key: frame.key,
                    provider: provider.name.clone(),
                    model: route_model.clone(),
                    tier: route.tier.as_str().to_owned(),
                    error_kind: failure.kind.to_string(),
                    error_code: failure.code.clone(),
                    retry_after: failure.retry_after,
                    latency_ms,
                })?;
                let failover = failover_allowed(
                    &failure,
                    &provider,
                    index,
                    &configured,
                    &providers,
                );
                if !failover {
                    return Ok(RoutedCall::Failure(RoutedFailure {
                        failure,
                        provider: provider.name.clone(),
                        tier: route.tier.as_str().to_owned(),
                        requested_model: Some(route_model),
                        latency_ms: Some(latency_ms),
                    }));
                }
                failures.push(RoutedFailure {
                    failure,
                    provider: provider.name.clone(),
                    tier: route.tier.as_str().to_owned(),
                    requested_model: Some(route_model),
                    latency_ms: Some(latency_ms),
                });
            }
        }
    }
    let mut lines: Vec<String> = failures
        .iter()
        .map(|failed| {
            format!(
                "{}/{} ({}): {}: {}",
                failed.provider,
                failed.requested_model.as_deref().unwrap_or("?"),
                failed.tier,
                failed.failure.code,
                failed.failure.why
            )
        })
        .collect();
    let skipped_count = skipped.len();
    lines.extend(skipped);
    let why = lines.join("; ");
    let all_routes = !configured.is_empty() && failures.len() + skipped_count == configured.len();
    let temporary: Vec<&RoutedFailure> = failures
        .iter()
        .filter(|failed| {
            failed.failure.comes_back()
                || matches!(
                    failed.failure.kind,
                    FailureKind::Rate | FailureKind::Timeout | FailureKind::Transport
                )
        })
        .collect();
    let skip_retry = skipped_waits
        .iter()
        .map(|until| until.saturating_sub(now).max(1).div_ceil(1000))
        .min();
    let failure = if temporary.is_empty() && skip_retry.is_some() {
        let kind = if skipped_cooling {
            FailureKind::Rate
        } else {
            FailureKind::Transport
        };
        let mut failure = Failure::new(
            kind,
            match kind {
                FailureKind::Rate => "all_routes_cooling",
                _ => "all_routes_unavailable",
            },
            if why.is_empty() {
                "all model routes are temporarily unavailable".to_owned()
            } else {
                why
            },
            frame.step,
            attempt,
        );
        failure.retry_after = skip_retry;
        failure
    } else if temporary.is_empty() {
        Failure::new(
            FailureKind::Config,
            "no_model_route",
            if why.is_empty() {
                "no usable model route".to_owned()
            } else {
                why
            },
            frame.step,
            attempt,
        )
    } else {
        let kind = if temporary
            .iter()
            .any(|failed| failed.failure.kind == FailureKind::Rate)
        {
            FailureKind::Rate
        } else if temporary
            .iter()
            .any(|failed| failed.failure.kind == FailureKind::Timeout)
        {
            FailureKind::Timeout
        } else {
            FailureKind::Transport
        };
        let retry_after = temporary
            .iter()
            .filter_map(|failed| failed.failure.retry_after)
            .min()
            .or(skip_retry);
        let mut failure = Failure::new(
            kind,
            match kind {
                FailureKind::Rate if all_routes => "all_routes_rate_limited",
                FailureKind::Rate => "rate_limited",
                FailureKind::Timeout if all_routes => "all_routes_timeout",
                FailureKind::Timeout => "timeout",
                _ if all_routes => "all_routes_unavailable",
                _ => "unavailable",
            },
            if why.is_empty() {
                "all model routes are temporarily unavailable".to_owned()
            } else {
                why
            },
            frame.step,
            attempt,
        );
        failure.retry_after = retry_after;
        failure
    };
    let last = failures.last();
    Ok(RoutedCall::Failure(RoutedFailure {
        failure,
        provider: last.map(|failed| failed.provider.clone()).unwrap_or_default(),
        tier: last.map(|failed| failed.tier.clone()).unwrap_or_default(),
        requested_model: last.and_then(|failed| failed.requested_model.clone()),
        latency_ms: last.and_then(|failed| failed.latency_ms),
    }))
}

fn failover_allowed(
    failure: &Failure,
    provider: &Provider,
    index: usize,
    configured: &[Route],
    providers: &std::collections::BTreeMap<String, Provider>,
) -> bool {
    match failure.code.as_str() {
        "auth" | "quota" | "model_unavailable" | "no_secret" => true,
        "too_long" => configured[index + 1..].iter().any(|route| {
            providers
                .get(&route.provider)
                .is_some_and(|next| next.capabilities.context > provider.capabilities.context)
        }),
        "rejected" | "bad_request" | "no_answer" | "truncated" => false,
        _ => matches!(
            failure.kind,
            FailureKind::Transport | FailureKind::Rate | FailureKind::Timeout
        ),
    }
}

/// Available for callers that need the step id type in signatures.
#[allow(dead_code)]
fn _step(_: StepId) {}
