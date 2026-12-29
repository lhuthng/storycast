//! One model call on a part unit: attribution or staging.

use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::model::{
    call_blob, designated_model, designated_setup, record_call, routed_call, system_message,
    RoutedCall,
};
use super::{feedback_tail, Frame, Outcome, Runner, SaidBy, Tried};
use crate::contracts::{shaped, Attribution, EventType, PreparedPart};
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::{Speaker, Unit};
use crate::ledger::Status;
use crate::provider::Message;
use crate::steps::{Hook, StepId};

fn kind_name(kind: EventType) -> &'static str {
    match kind {
        EventType::Narration => "narration",
        EventType::Dialogue => "dialogue",
        EventType::Thought => "thought",
    }
}

fn who(speaker: &Speaker, attribution: &Attribution) -> String {
    match speaker {
        Speaker::Entity { id } => id.to_string(),
        Speaker::Narrator => "Narrator".to_owned(),
        Speaker::Unnumbered { n } => attribution
            .anonymous
            .iter()
            .find(|entry| entry.n == *n)
            .map_or_else(
                || format!("anonymous {n}"),
                |entry| format!("anonymous {n} ({})", entry.profile),
            ),
        Speaker::Anonymous { chapter, n } => format!("{chapter}#{n}"),
    }
}

pub(super) fn user_message(step: StepId, input: &Value, feedback: &[String]) -> Result<String> {
    let part: PreparedPart =
        serde_json::from_value(input.get("PreparedPart").cloned().unwrap_or(Value::Null))?;
    let attribution = if step == StepId::DigestStaging {
        Some(serde_json::from_value::<Attribution>(
            input.get("Attribution").cloned().unwrap_or(Value::Null),
        )?)
    } else {
        None
    };
    let mut message = format!("Part {}:", part.id);
    for event in &part.events {
        if let Some(attribution) = &attribution {
            let speaker = attribution
                .speakers
                .iter()
                .find(|call| call.event == event.id)
                .map_or_else(|| "?".to_owned(), |call| who(&call.speaker, attribution));
            message.push_str(&format!(
                "\n[{}] {} {}: {}",
                event.id,
                kind_name(event.kind),
                speaker,
                event.text
            ));
        } else {
            message.push_str(&format!(
                "\n[{}] {}: {}",
                event.id,
                kind_name(event.kind),
                event.text
            ));
        }
    }
    feedback_tail(&mut message, feedback);
    Ok(message)
}

/// One call for the step on a part unit; a retry goes back to the runner loop.
pub(super) fn step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    said: &SaidBy,
) -> Result<Tried> {
    let (provider, _designated) = match designated_setup(r, frame) {
        Ok(found) => found,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    if !matches!(frame.unit, Unit::Part { .. }) {
        bail!("{} runs on a part", frame.step);
    }
    let system = match system_message(r, &provider, frame, said) {
        Ok(system) => system,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let user = user_message(frame.step, mapped, frame.feedback)?;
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
    spec.model = Some(designated_model(r, frame, &provider));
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
    let outcome = routed_call(r, frame, 0, frame.attempt, &spec, &messages, None)?;
    let (answer, cost_in, cost_out) = match outcome {
        RoutedCall::Answer(answer, used) => (answer, used.cost_in, used.cost_out),
        RoutedCall::Failure(failed) if failed.failure.kind == FailureKind::Content => {
            let refused = match failed.failure.code.as_str() {
                "no_answer" => "The answer was not one JSON value.".to_owned(),
                "truncated" => "The answer was cut off; answer more shortly.".to_owned(),
                _ => failed.failure.why.clone(),
            };
            let model = failed
                .requested_model
                .clone()
                .unwrap_or_else(|| spec.model.clone().unwrap_or_default());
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
                &failed.failure.why,
                Action::Retry,
            )?;
            return Ok(Tried::Again(Some(refused)));
        }
        RoutedCall::Failure(failed) => return r.stopped(frame, said, failed.failure),
    };
    let raw = answer.json.clone();
    let cost = answer.tokens_in as f64 / 1_000_000.0 * cost_in
        + answer.tokens_out as f64 / 1_000_000.0 * cost_out;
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
            let value = match shaped(frame.writes, &output) {
                Ok(value) => value,
                Err(why) => {
                    let code = format!("contract.{}", frame.writes);
                    r.refuse(frame, &code, &why, &output)?;
                    return Ok(Tried::Again(Some(why)));
                }
            };
            if let Err(why) =
                crate::invariants::check(r.ws, frame.step, frame.unit, &value, r.chain, mapped)
            {
                let code = format!("contract.{}", frame.writes);
                r.refuse(frame, &code, &why, &value)?;
                return Ok(Tried::Again(Some(why)));
            }
            r.keep(frame, Status::Accepted, &value, warnings)?;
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
            r.keep(frame, Status::Rejected, &output, Vec::new())?;
            Ok(Tried::Again(verdict.feedback))
        }
        Action::Back => {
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
                Action::Back,
            )?;
            r.take_logs(frame, said);
            r.keep(frame, Status::Rejected, &output, Vec::new())?;
            let outcome = r.resolve_back(frame, verdict.feedback)?;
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
            r.take_logs(frame, said);
            r.keep(frame, Status::Rejected, &output, Vec::new())?;
            Ok(Tried::Done(Outcome::Fail(Failure::new(
                FailureKind::Permanent,
                verdict.code.unwrap_or_default(),
                verdict.why.unwrap_or_default(),
                frame.step,
                frame.attempt,
            ))))
        }
    }
}
