//! The bible step: one model call for a whole chapter, then settlement.

use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::model::{call_blob, record_call, system_message};
use super::{feedback_tail, Frame, Outcome, Runner, SaidBy, Tried};
use crate::contracts::{shaped, EventType, PreparedPart};
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::{ChapterId, Unit};
use crate::ledger::Status;
use crate::provider::{self, Message};
use crate::steps::{jumps, Hook};

fn kind_name(kind: EventType) -> &'static str {
    match kind {
        EventType::Narration => "narration",
        EventType::Dialogue => "dialogue",
        EventType::Thought => "thought",
        EventType::System => "system",
    }
}

/// The user message: the chapter's parts in order, its events in order, and
/// any pending feedback at the end.
fn user_message(chapter: ChapterId, mapped: &Value, feedback: &[String]) -> Result<String> {
    let parts: Vec<PreparedPart> = serde_json::from_value(
        mapped
            .get("PreparedPart")
            .cloned()
            .unwrap_or_else(|| json!([])),
    )?;
    let mut lines = vec![format!("Chapter {chapter}:")];
    for part in &parts {
        lines.push(format!("Part {}:", part.id));
        for event in &part.events {
            lines.push(format!(
                "[{}] {}: {}",
                event.id,
                kind_name(event.kind),
                event.text
            ));
        }
    }
    let mut message = lines.join("\n");
    feedback_tail(&mut message, feedback);
    Ok(message)
}

/// One model attempt for the whole chapter. A gate retry or a settlement
/// failure returns `Tried::Again` with the feedback the next attempt sees.
pub(super) fn step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    said: &SaidBy,
) -> Result<Tried> {
    let Some(provider) = r.pool.provider().cloned() else {
        bail!("{} has no provider", frame.step);
    };
    let chapter = match *frame.unit {
        Unit::Chapter { id } => id,
        _ => bail!("{} runs on a chapter", frame.step),
    };
    let system = match system_message(r, &provider, frame, said) {
        Ok(system) => system,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let user = user_message(chapter, mapped, frame.feedback)?;
    let messages = vec![
        Message {
            role: "system".to_owned(),
            content: system,
        },
        Message {
            role: "user".to_owned(),
            content: user,
        },
    ];
    let mut spec = provider.spec(frame.step);
    let request = json!({
        "model": spec.model,
        "temperature": spec.temperature,
        "max_out": spec.max_out,
        "reasoning": spec.reasoning,
    });
    let request = match r.maps(frame, Hook::Request, request, said) {
        Ok(value) => value,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    if let Some(model) = request.get("model").and_then(Value::as_str) {
        spec.model = Some(model.to_owned());
    }
    if let Some(temperature) = request.get("temperature").and_then(Value::as_f64) {
        spec.temperature = temperature;
    }
    if let Some(max_out) = request.get("max_out").and_then(Value::as_u64) {
        spec.max_out = max_out.min(u32::MAX as u64) as u32;
    }
    if let Some(reasoning) = request.get("reasoning").and_then(Value::as_u64) {
        spec.reasoning = reasoning.min(u32::MAX as u64) as u32;
    }
    let secret = provider
        .endpoint
        .auth
        .as_ref()
        .and_then(|auth| r.ws.secrets().get(&auth.secret));
    let answer = match provider::call(
        &provider,
        secret.as_deref(),
        &spec,
        frame.step,
        &messages,
        None,
    ) {
        Ok(answer) => answer,
        Err(failure) if failure.kind == FailureKind::Content => {
            let refused = match failure.code.as_str() {
                "no_answer" => "The answer was not one JSON value.".to_owned(),
                "truncated" => "The answer was cut off; answer more shortly.".to_owned(),
                _ => failure.why.clone(),
            };
            let model = spec.model.clone().unwrap_or_default();
            let blob = call_blob(&model, &spec, &messages)?;
            record_call(
                r,
                frame,
                0,
                frame.attempt,
                &model,
                0,
                0,
                0.0,
                &blob,
                &failure.why,
                Action::Retry,
            )?;
            return Ok(Tried::Again(Some(refused)));
        }
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let raw = match provider.capabilities.json.as_str() {
        "none" => Value::String(answer.text.clone()),
        _ => answer.json.clone(),
    };
    let cost = answer.tokens_in as f64 / 1_000_000.0 * provider.cost.r#in
        + answer.tokens_out as f64 / 1_000_000.0 * provider.cost.out;
    let blob = call_blob(&answer.model, &spec, &messages)?;
    let output = match r.maps(frame, Hook::Post, raw, said) {
        Ok(output) => output,
        Err(failure) => {
            record_call(
                r,
                frame,
                0,
                frame.attempt,
                &answer.model,
                answer.tokens_in,
                answer.tokens_out,
                cost,
                &blob,
                &answer.text,
                Action::Retry,
            )?;
            return r.stopped(frame, said, failure);
        }
    };
    let mut more = Vec::new();
    let verdict = match r.gate(frame, &output, said, &mut more) {
        Ok(verdict) => verdict,
        Err(failure) => {
            record_call(
                r,
                frame,
                0,
                frame.attempt,
                &answer.model,
                answer.tokens_in,
                answer.tokens_out,
                cost,
                &blob,
                &answer.text,
                Action::Retry,
            )?;
            return r.stopped(frame, said, failure);
        }
    };
    match verdict.action {
        Action::Next => {
            record_call(
                r,
                frame,
                0,
                frame.attempt,
                &answer.model,
                answer.tokens_in,
                answer.tokens_out,
                cost,
                &blob,
                &answer.text,
                Action::Next,
            )?;
            r.take_logs(frame, said);
            let mut warnings = more;
            warnings.extend(said.borrow().warnings.iter().cloned());
            let change = match crate::bible::settle(r.ws, r.pool, chapter, &output) {
                Ok(change) => change,
                Err(why) => {
                    r.refuse(frame, "contract.BibleChange", &why, &output)?;
                    return Ok(Tried::Again(Some(why)));
                }
            };
            let value = serde_json::to_value(&change)?;
            let value = match shaped("BibleChange", &value) {
                Ok(value) => value,
                Err(why) => {
                    r.refuse(frame, "contract.BibleChange", &why, &output)?;
                    return Ok(Tried::Again(Some(why)));
                }
            };
            if let Err(why) =
                crate::invariants::check(r.ws, frame.step, frame.unit, &value, r.pool, mapped)
            {
                r.refuse(frame, "contract.BibleChange", &why, &value)?;
                return Ok(Tried::Again(Some(why)));
            }
            r.keep(frame, Status::Accepted, &value, warnings)?;
            crate::bible::absorb(r.ws, &change)?;
            Ok(Tried::Done(Outcome::Next))
        }
        Action::Retry => {
            record_call(
                r,
                frame,
                0,
                frame.attempt,
                &answer.model,
                answer.tokens_in,
                answer.tokens_out,
                cost,
                &blob,
                &answer.text,
                Action::Retry,
            )?;
            r.take_logs(frame, said);
            Ok(Tried::Again(verdict.feedback))
        }
        Action::Jump => {
            let jump = jumps(frame.step)
                .iter()
                .find(|jump| Some(jump.to) == verdict.to)
                .expect("a jump the gate checked");
            record_call(
                r,
                frame,
                0,
                frame.attempt,
                &answer.model,
                answer.tokens_in,
                answer.tokens_out,
                cost,
                &blob,
                &answer.text,
                Action::Jump,
            )?;
            r.take_logs(frame, said);
            let outcome = r.resolve_jump(frame, jump.to, verdict.feedback)?;
            Ok(Tried::Done(outcome))
        }
        Action::Exit => {
            record_call(
                r,
                frame,
                0,
                frame.attempt,
                &answer.model,
                answer.tokens_in,
                answer.tokens_out,
                cost,
                &blob,
                &answer.text,
                Action::Exit,
            )?;
            r.stopped(
                frame,
                said,
                Failure::new(
                    FailureKind::Permanent,
                    verdict.code.unwrap_or_default(),
                    verdict.why.unwrap_or_default(),
                    frame.step,
                    frame.attempt,
                ),
            )
        }
    }
}

#[cfg(test)]
mod tests;
