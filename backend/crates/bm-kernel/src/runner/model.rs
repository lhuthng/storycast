//! A model step: one call per part, joined into the step's artifact (spec §5, §16).

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::{asks, broke, feedback_tail, Frame, Outcome, Runner, SaidBy, Tried};
use crate::chain::Chain;
use crate::contracts::{shaped, version};
use crate::decl::decl;
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::{ChapterId, PartId, Unit};
use crate::ledger::{ArtifactRecord, LogKind, Status};
use crate::lua::Said;
use crate::parts;
use crate::provider::{self, CallSpec, Message, Provider};
use crate::script::{Block, Prompt};
use crate::settings::Settings;
use crate::steps::{Hook, StepId};
use crate::store::BlobKind;

/// How one part ended.
pub(super) enum Parted {
    Value(Value, Vec<Value>),
    Done(Outcome),
    Fail(Failure),
}

/// One model attempt: every part of the text, one call each.
pub(super) fn step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    said: &SaidBy,
) -> Result<Tried> {
    let Some(provider) = r.chain.provider().cloned() else {
        bail!("{} has no provider", frame.step);
    };
    let Some(text) = parts::text_of(mapped) else {
        bail!("{} has no text to cut in its input", frame.step);
    };
    let empty = piece(1, 1, &(0..0), "");
    let fixed = {
        let quiet: SaidBy = Rc::new(RefCell::new(Said::default()));
        let no_feedback: Vec<String> = Vec::new();
        let ef = with_part(frame, frame.attempt, &no_feedback, &empty, 1);
        match system_message(r, &provider, &ef, &quiet) {
            Ok(message) => message.chars().count() + 60,
            Err(failure) => return r.stopped(frame, said, failure),
        }
    };
    let spec = provider.spec(frame.step);
    let mut chars = parts::part_chars(r.ws.settings(), Some(&provider), &spec, fixed);
    let mut shrinks = 0u8;
    let mut warnings: Vec<Value> = Vec::new();
    loop {
        let cuts = parts::cut(&text, chars);
        let mut accepted: Vec<(Range<usize>, Value)> = Vec::with_capacity(cuts.len());
        let mut abandon: Option<Failure> = None;
        for (at, range) in cuts.iter().enumerate() {
            let input = piece(at + 1, cuts.len(), range, &text[range.clone()]);
            match part(r, frame, &provider, at as u16 + 1, cuts.len(), &input, said)? {
                Parted::Value(output, mut more) => {
                    warnings.append(&mut more);
                    accepted.push((range.clone(), output));
                }
                Parted::Done(outcome) => return Ok(Tried::Done(outcome)),
                Parted::Fail(failure) if failure.kind == FailureKind::Context => {
                    abandon = Some(failure);
                    break;
                }
                Parted::Fail(failure) => return r.stopped(frame, said, failure),
            }
        }
        if let Some(mut failure) = abandon {
            if shrinks < 2 {
                shrinks += 1;
                chars = (chars / 2).max(1);
                continue;
            }
            failure.why = format!(
                "{}; raise context.window or lower digest.part_chars",
                failure.why
            );
            return r.stopped(frame, said, failure);
        }
        return finish(r, frame, mapped, &accepted, warnings, said);
    }
}

/// Joins the accepted parts, shapes them into the step's contract and keeps
/// them: one chapter artifact, or one artifact under each part's unit.
pub(super) fn finish(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    accepted: &[(Range<usize>, Value)],
    mut warnings: Vec<Value>,
    said: &SaidBy,
) -> Result<Tried> {
    let chapter = match *frame.unit {
        Unit::Chapter { id } => id,
        _ => bail!("{} runs on a chapter", frame.step),
    };
    let output = match join(frame.writes, chapter, r.ws.settings(), mapped, accepted) {
        Ok(output) => output,
        Err(why) => {
            return r.stopped(
                frame,
                said,
                Failure::new(
                    FailureKind::Permanent,
                    "join",
                    why,
                    frame.step,
                    frame.attempt,
                ),
            )
        }
    };
    if decl(frame.step).writes_parts {
        let elements = match &output {
            Value::Array(elements) => elements.clone(),
            _ => {
                let why = format!("not a {}: expected an array of parts", frame.writes);
                r.take_logs(frame, said);
                let code = format!("contract.{}", frame.writes);
                r.refuse(frame, &code, &why, &output)?;
                return Ok(Tried::Again(None));
            }
        };
        let mut parts: Vec<(usize, Value)> = Vec::with_capacity(elements.len());
        for (at, element) in elements.iter().enumerate() {
            match shaped(frame.writes, element) {
                Ok(value) => {
                    let unit = Unit::Part {
                        id: PartId {
                            chapter,
                            index: at as u16 + 1,
                        },
                    };
                    if let Err(why) =
                        crate::invariants::check(r.ws, frame.step, &unit, &value, r.chain, mapped)
                    {
                        r.take_logs(frame, said);
                        let code = format!("contract.{}", frame.writes);
                        r.refuse(frame, &code, &why, &value)?;
                        return Ok(Tried::Again(Some(why)));
                    }
                    parts.push((at + 1, value));
                }
                Err(why) => {
                    r.take_logs(frame, said);
                    let code = format!("contract.{}", frame.writes);
                    r.refuse(frame, &code, &why, &output)?;
                    return Ok(Tried::Again(None));
                }
            }
        }
        r.take_logs(frame, said);
        warnings.extend(said.borrow().warnings.iter().cloned());
        keep_parts(r, frame, Status::Accepted, &parts, warnings)?;
        return Ok(Tried::Done(Outcome::Next));
    }
    match shaped(frame.writes, &output) {
        Ok(value) => {
            r.take_logs(frame, said);
            if let Err(why) =
                crate::invariants::check(r.ws, frame.step, frame.unit, &value, r.chain, mapped)
            {
                let code = format!("contract.{}", frame.writes);
                r.refuse(frame, &code, &why, &value)?;
                return Ok(Tried::Again(Some(why)));
            }
            warnings.extend(said.borrow().warnings.iter().cloned());
            r.keep(frame, Status::Accepted, &value, warnings)?;
            Ok(Tried::Done(Outcome::Next))
        }
        Err(why) => {
            r.take_logs(frame, said);
            let code = format!("contract.{}", frame.writes);
            r.refuse(frame, &code, &why, &output)?;
            Ok(Tried::Again(None))
        }
    }
}

fn keep_parts(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    status: Status,
    parts: &[(usize, Value)],
    warnings: Vec<Value>,
) -> Result<()> {
    let Unit::Chapter { id: chapter } = *frame.unit else {
        bail!("{} runs on a chapter", frame.step);
    };
    let version = version(frame.writes).map_err(anyhow::Error::msg)?;
    for (index, value) in parts {
        let hash = r.ws.store().put_json(value)?;
        let record = ArtifactRecord {
            contract: frame.writes.to_owned(),
            version,
            key: frame.key,
            hash,
            unit: Unit::Part {
                id: PartId {
                    chapter,
                    index: *index as u16,
                },
            },
            step: Some(frame.step),
            inputs: frame.inputs.to_vec(),
            attempt: frame.attempt,
            status,
            implementation: Some(frame.implementation),
            warnings: warnings.clone(),
        };
        r.ws.ledger_mut().append(LogKind::Artifact { record })?;
    }
    Ok(())
}

/// One part of the text, asked again until a gate accepts it or its asks run out.
#[allow(clippy::too_many_arguments)]
fn part(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    provider: &Provider,
    part_no: u16,
    of: usize,
    input: &Value,
    said: &SaidBy,
) -> Result<Parted> {
    let budget = asks(r.ws.settings(), frame.step);
    let prior =
        r.ws.ledger()
            .events()
            .iter()
            .filter(|event| {
                matches!(
                    &event.kind,
                    LogKind::Call {
                        unit,
                        step,
                        part,
                        key,
                        verdict: Action::Retry,
                        ..
                    } if *unit == *frame.unit
                        && *step == frame.step
                        && *part == part_no
                        && *key == frame.key
                )
            })
            .count() as u32;
    let mut attempt = prior + 1;
    let mut feedback: Vec<String> = Vec::new();
    let mut prev_answer: Option<String> = None;
    loop {
        if attempt > budget {
            return Ok(Parted::Fail(Failure::new(
                FailureKind::Content,
                "asks_spent",
                format!("{budget} asks spent on {} part {part_no}", frame.step),
                frame.step,
                attempt,
            )));
        }
        let part_frame = with_part(frame, attempt, &feedback, input, part_no as u32);
        let system = match system_message(r, provider, &part_frame, said) {
            Ok(system) => system,
            Err(failure) => return Ok(Parted::Fail(failure)),
        };
        let mut user = format!(
            "Text (part {part_no} of {of}):\n{}",
            input.get("text").and_then(Value::as_str).unwrap_or("")
        );
        if let Some(previous) = &prev_answer {
            let refused = feedback.last().cloned().unwrap_or_default();
            user.push_str(&format!(
                "\n\nYour previous answer:\n{previous}\n\nIt was refused: {refused}"
            ));
        }
        feedback_tail(&mut user, frame.feedback);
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
        let request = match r.maps(&part_frame, Hook::Request, request, said) {
            Ok(value) => value,
            Err(failure) => return Ok(Parted::Fail(failure)),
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
        let secret = provider.api_key.clone().or_else(|| {
            provider
                .endpoint
                .auth
                .as_ref()
                .and_then(|auth| r.ws.secrets().get(&auth.secret))
        });
        let answer = match provider::call(
            provider,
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
                    part_no,
                    attempt,
                    &model,
                    0,
                    0,
                    0.0,
                    &blob,
                    &failure.why,
                    Action::Retry,
                )?;
                feedback = vec![refused];
                prev_answer = Some(String::new());
                attempt += 1;
                continue;
            }
            Err(failure) => return Ok(Parted::Fail(failure)),
        };
        let raw = answer.json.clone();
        let cost = answer.tokens_in as f64 / 1_000_000.0 * provider.cost.r#in
            + answer.tokens_out as f64 / 1_000_000.0 * provider.cost.out;
        let blob = call_blob(&answer.model, &spec, &messages)?;
        let output = match r.maps(&part_frame, Hook::Post, raw, said) {
            Ok(output) => output,
            Err(failure) => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Retry,
                )?;
                return Ok(Parted::Fail(failure));
            }
        };
        if !output.is_object() {
            r.ws.ledger_mut().append(LogKind::Verdict {
                unit: *frame.unit,
                step: frame.step,
                attempt,
                key: frame.key,
                action: Action::Retry,
                code: Some("part_output".to_owned()),
                why: Some("a part's output is an object".to_owned()),
                by: None,
            })?;
            record_call(
                r,
                frame,
                part_no,
                attempt,
                &answer.model,
                answer.tokens_in,
                answer.tokens_out,
                cost,
                &blob,
                &answer.text,
                Action::Retry,
            )?;
            feedback = vec!["a part's output is an object".to_owned()];
            prev_answer = Some(answer.text.clone());
            attempt += 1;
            continue;
        }
        let mut more = Vec::new();
        let verdict = match r.gate(&part_frame, &output, said, &mut more) {
            Ok(verdict) => verdict,
            Err(failure) => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Retry,
                )?;
                return Ok(Parted::Fail(failure));
            }
        };
        match verdict.action {
            Action::Next => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Next,
                )?;
                return Ok(Parted::Value(output, more));
            }
            Action::Retry => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Retry,
                )?;
                feedback = vec![verdict.feedback.unwrap_or_default()];
                prev_answer = Some(answer.text.clone());
                attempt += 1;
            }
            Action::Jump => {
                let jump = r
                    .chain
                    .jumps(frame.step)
                    .iter()
                    .find(|jump| Some(jump.to) == verdict.to)
                    .copied()
                    .expect("a jump the gate checked");
                record_call(
                    r,
                    &part_frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Jump,
                )?;
                if decl(frame.step).writes_parts {
                    keep_parts(
                        r,
                        &part_frame,
                        Status::Rejected,
                        &[(part_no as usize, output.clone())],
                        Vec::new(),
                    )?;
                } else {
                    r.keep(&part_frame, Status::Rejected, &output, Vec::new())?;
                }
                let outcome = r.resolve_jump(&part_frame, jump.to, verdict.feedback)?;
                r.take_logs(&part_frame, said);
                return Ok(Parted::Done(outcome));
            }
            Action::Exit => {
                record_call(
                    r,
                    frame,
                    part_no,
                    attempt,
                    &answer.model,
                    answer.tokens_in,
                    answer.tokens_out,
                    cost,
                    &blob,
                    &answer.text,
                    Action::Exit,
                )?;
                return Ok(Parted::Fail(Failure::new(
                    FailureKind::Permanent,
                    verdict.code.unwrap_or_default(),
                    verdict.why.unwrap_or_default(),
                    frame.step,
                    attempt,
                )));
            }
        }
    }
}

/// Joins the parts' accepted outputs into the step's artifact.
pub(super) fn join(
    contract: &'static str,
    chapter: ChapterId,
    settings: &Settings,
    input: &Value,
    parts: &[(Range<usize>, Value)],
) -> Result<Value, String> {
    if contract == "PreparedPart" {
        let mut out = Vec::with_capacity(parts.len());
        for (at, (range, value)) in parts.iter().enumerate() {
            let events = value.get("events").cloned().unwrap_or_else(|| json!([]));
            out.push(json!({
                "id": PartId {
                    chapter,
                    index: at as u16 + 1,
                }
                .to_string(),
                "start": range.start,
                "end": range.end,
                "events": events,
            }));
        }
        return Ok(Value::Array(out));
    }
    if contract == "Judgment" {
        let mut out = Vec::with_capacity(parts.len());
        for (at, (_, value)) in parts.iter().enumerate() {
            out.push(json!({
                "part": PartId {
                    chapter,
                    index: at as u16 + 1,
                }
                .to_string(),
                "accepted": value.get("accepted").cloned().unwrap_or(Value::Bool(false)),
                "findings": value.get("findings").cloned().unwrap_or_else(|| json!([])),
            }));
        }
        return Ok(Value::Array(out));
    }
    let mut texts: Vec<(&Range<usize>, &str)> = Vec::new();
    for (range, value) in parts {
        let Some(text) = value.get("text").and_then(Value::as_str) else {
            return Err("a part's answer has no text".to_owned());
        };
        texts.push((range, text));
    }
    let joined = texts
        .iter()
        .map(|(_, text)| *text)
        .collect::<Vec<_>>()
        .join("\n");
    match contract {
        "TranslatedText" => {
            let slices: Vec<Value> = texts
                .iter()
                .map(
                    |(range, text)| json!({ "start": range.start, "end": range.end, "text": text }),
                )
                .collect();
            Ok(json!({
                "chapter": chapter,
                "parts": slices,
                "joined": joined,
            }))
        }
        "ChapterText" => {
            let paragraphs: Vec<String> = joined.split('\n').map(str::to_owned).collect();
            let mut edits = Vec::new();
            for (range, value) in parts {
                let Some(list) = value.get("edits").and_then(Value::as_array) else {
                    continue;
                };
                for edit in list {
                    let start = edit.get("start").and_then(Value::as_u64).unwrap_or(0) as usize
                        + range.start;
                    let end =
                        edit.get("end").and_then(Value::as_u64).unwrap_or(0) as usize + range.start;
                    let before = edit
                        .get("before")
                        .cloned()
                        .unwrap_or_else(|| Value::String(String::new()));
                    let after = edit
                        .get("after")
                        .cloned()
                        .unwrap_or_else(|| Value::String(String::new()));
                    edits.push(json!({
                        "start": start,
                        "end": end,
                        "before": before,
                        "after": after,
                        "by": "model",
                    }));
                }
            }
            let target = settings
                .get("language.target")
                .and_then(Value::as_str)
                .unwrap_or("");
            let from_translation = input.get("joined").is_some() || input.get("parts").is_some();
            let language = if from_translation && !target.is_empty() {
                target.to_owned()
            } else {
                input
                    .get("language")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            Ok(json!({
                "chapter": chapter,
                "language": language,
                "paragraphs": paragraphs,
                "edits": edits,
            }))
        }
        other => Err(format!("no join for {other}")),
    }
}

/// What one chapter-level model call came to, after `post` and the gate.
pub(super) enum Asked {
    Next { output: Value, warnings: Vec<Value> },
    Again(Option<String>),
    Done(Outcome),
}

fn stopped(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    said: &SaidBy,
    failure: Failure,
) -> Result<Asked> {
    Ok(match r.stopped(frame, said, failure)? {
        Tried::Done(outcome) => Asked::Done(outcome),
        Tried::Again(_) => unreachable!("a stop ends the attempt"),
    })
}

/// One model call for a chapter step: the prompt chain, the request map, the
/// call, `post`, the gate and the call record. The caller builds the user
/// message; the pending feedback is appended here.
pub(super) fn one_call(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    said: &SaidBy,
    user: &str,
) -> Result<Asked> {
    let Some(provider) = r.chain.provider().cloned() else {
        bail!("{} has no provider", frame.step);
    };
    let system = match system_message(r, &provider, frame, said) {
        Ok(system) => system,
        Err(failure) => return stopped(r, frame, said, failure),
    };
    let mut user = user.to_owned();
    feedback_tail(&mut user, frame.feedback);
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
        Err(failure) => return stopped(r, frame, said, failure),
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
    let secret = provider.api_key.clone().or_else(|| {
        provider
            .endpoint
            .auth
            .as_ref()
            .and_then(|auth| r.ws.secrets().get(&auth.secret))
    });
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
            return Ok(Asked::Again(Some(refused)));
        }
        Err(failure) => return stopped(r, frame, said, failure),
    };
    let raw = answer.json.clone();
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
            return stopped(r, frame, said, failure);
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
            return stopped(r, frame, said, failure);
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
            Ok(Asked::Next { output, warnings })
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
            Ok(Asked::Again(verdict.feedback))
        }
        Action::Jump => {
            let jump = r
                .chain
                .jumps(frame.step)
                .iter()
                .find(|jump| Some(jump.to) == verdict.to)
                .copied()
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
            Ok(Asked::Done(outcome))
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
            Ok(Asked::Done(Outcome::Fail(Failure::new(
                FailureKind::Permanent,
                verdict.code.unwrap_or_default(),
                verdict.why.unwrap_or_default(),
                frame.step,
                frame.attempt,
            ))))
        }
    }
}

/// Adds prompt blocks in chain order. A later origin's block with the same
/// name replaces the earlier block, so an adapter or workspace can change one
/// rule without copying the core prompt.
fn merge_blocks(blocks: &mut Vec<Block>, added: impl IntoIterator<Item = Block>) {
    for block in added {
        if let Some(slot) = blocks.iter_mut().find(|old| old.name == block.name) {
            *slot = block;
        } else {
            blocks.push(block);
        }
    }
}

fn ordered_blocks(mut blocks: Vec<Block>) -> Vec<Block> {
    blocks.sort_by_key(|block| block.order);
    blocks
}

/// The characters a step's fixed prompt blocks add to each call, plus a
/// margin: what `fill` of the auto part size leaves out. Built prompt blocks
/// are not counted here; a step that writes parts has fixed blocks only.
pub(super) fn fixed_chars(chain: &Chain, step: StepId, provider: Option<&Provider>) -> usize {
    let mut blocks = Vec::new();
    for function in chain.chain_at(step, Hook::Prompt) {
        if let Some(Prompt::Fixed(list)) = function.parts.prompt.as_ref() {
            merge_blocks(&mut blocks, list.iter().cloned());
        }
    }
    let blocks = ordered_blocks(blocks);
    let mut paragraphs = Vec::new();
    if provider.is_some_and(|provider| provider.capabilities.json != "none") {
        paragraphs.push("Answer with one JSON value and nothing else.".to_owned());
    }
    paragraphs.extend(blocks.into_iter().map(|block| block.text));
    paragraphs.join("\n\n").chars().count() + 60
}

/// The system message: the JSON line when the provider decodes JSON, then the
/// merged prompt blocks, later origins overriding earlier ones by name, sorted
/// by order with a blank line between.
pub(super) fn system_message(
    r: &mut Runner<'_>,
    provider: &Provider,
    frame: &Frame<'_>,
    said: &SaidBy,
) -> Result<String, Failure> {
    let mut blocks: Vec<Block> = Vec::new();
    let functions = r.chain.chain_at(frame.step, Hook::Prompt);
    for function in functions {
        match function.parts.prompt.as_ref() {
            Some(Prompt::Fixed(list)) => merge_blocks(&mut blocks, list.iter().cloned()),
            Some(Prompt::Built(_)) => {
                let back = r.call(frame, Some(Hook::Prompt), &function, Vec::new(), said)?;
                if let Some(value) = back {
                    let list: Vec<Block> = serde_json::from_value(value).map_err(|e| {
                        broke(
                            frame,
                            Hook::Prompt.name(),
                            Some(&function),
                            format!("its blocks are not a list of name, order and text: {e}"),
                        )
                    })?;
                    merge_blocks(&mut blocks, list);
                }
            }
            None => {}
        }
    }
    let blocks = ordered_blocks(blocks);
    let mut paragraphs = Vec::new();
    if provider.capabilities.json != "none" {
        paragraphs.push("Answer with one JSON value and nothing else.".to_owned());
    }
    paragraphs.extend(blocks.into_iter().map(|block| block.text));
    Ok(paragraphs.join("\n\n"))
}

pub(super) fn piece(index: usize, of: usize, range: &Range<usize>, text: &str) -> Value {
    json!({
        "index": index,
        "of": of,
        "start": range.start,
        "end": range.end,
        "text": text,
    })
}

pub(super) fn with_part<'b>(
    frame: &'b Frame<'_>,
    attempt: u32,
    feedback: &'b [String],
    input: &'b Value,
    index: u32,
) -> Frame<'b> {
    Frame {
        step: frame.step,
        unit: frame.unit,
        attempt,
        part: Some(index),
        feedback,
        input,
        artifacts: frame.artifacts,
        inputs: frame.inputs,
        contract: frame.contract,
        key: frame.key,
        writes: frame.writes,
        implementation: frame.implementation,
    }
}

pub(super) fn call_blob(model: &str, spec: &CallSpec, messages: &[Message]) -> Result<Value> {
    Ok(json!({
        "model": model,
        "spec": serde_json::to_value(spec)?,
        "messages": messages
            .iter()
            .map(|message| json!({ "role": message.role, "content": message.content }))
            .collect::<Vec<_>>(),
    }))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn record_call(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    part: u16,
    attempt: u32,
    model: &str,
    tokens_in: u64,
    tokens_out: u64,
    cost: f64,
    blob: &Value,
    answer: &str,
    verdict: Action,
) -> Result<()> {
    let call = r.ws.store().put_json(blob)?;
    let answer = r.ws.store().put(BlobKind::Text, answer.as_bytes())?.hash;
    r.ws.ledger_mut().append(LogKind::Call {
        unit: *frame.unit,
        step: frame.step,
        part,
        attempt,
        key: frame.key,
        model: model.to_owned(),
        tokens_in,
        tokens_out,
        cost,
        call,
        answer,
        verdict,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests;
