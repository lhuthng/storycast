//! The text-prep op that works part by part: `digest.prepare` cuts a chapter
//! into events with ids numbered across its parts (spec §4, §6).

use std::ops::Range;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::model::{finish, piece, with_part};
use super::{asks, broke, Frame, Runner, SaidBy, Tried};
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::Unit;
use crate::parts;
use crate::script::Script;
use crate::steps::Hook;

/// Runs `digest.prepare` part by part: the op gives each part its raw events,
/// then the `post` and `gate` chains run on the part.
pub(super) fn step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    program: &Script,
    said: &SaidBy,
) -> Result<Tried> {
    let Some(text) = parts::text_of(mapped) else {
        bail!("{} has no text to cut in its input", frame.step);
    };
    let chapter = match *frame.unit {
        Unit::Chapter { id } => id,
        _ => bail!("{} runs on a chapter", frame.step),
    };
    let provider = r.chain.provider().cloned();
    let spec = provider
        .as_ref()
        .map(|p| p.spec(frame.step))
        .unwrap_or_default();
    let chars = parts::part_chars(r.ws.settings(), provider.as_ref(), &spec, 0);
    let cuts = parts::cut(&text, chars);
    let pieces: Vec<Value> = cuts
        .iter()
        .enumerate()
        .map(|(at, range)| {
            json!({
                "index": at + 1,
                "start": range.start,
                "end": range.end,
                "text": &text[range.clone()],
            })
        })
        .collect();
    let arg = json!({ "chapter": chapter.to_string(), "pieces": pieces });
    let raw = match r.call(frame, None, program, vec![arg], said) {
        Ok(Some(value)) => value,
        Ok(None) => {
            let failure = broke(
                frame,
                "program",
                Some(program),
                "its program returned nothing",
            );
            return r.stopped(frame, said, failure);
        }
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let Value::Array(values) = raw else {
        bail!("{} program returned no parts", frame.step);
    };
    if values.len() != cuts.len() {
        bail!(
            "{} program returned {} parts for {} pieces",
            frame.step,
            values.len(),
            cuts.len()
        );
    }
    let raw_parts: Vec<(Range<usize>, Value)> = cuts.iter().cloned().zip(values).collect();
    let budget = asks(r.ws.settings(), frame.step);
    let mut accepted: Vec<(Range<usize>, Value)> = Vec::new();
    let mut warnings: Vec<Value> = Vec::new();
    let of = cuts.len();
    for (at, (range, raw)) in raw_parts.into_iter().enumerate() {
        let index = at + 1;
        let input = piece(index, of, &range, &text[range.clone()]);
        let mut attempt = 1u32;
        let mut feedback: Vec<String> = Vec::new();
        loop {
            if attempt > budget {
                return r.stopped(
                    frame,
                    said,
                    Failure::new(
                        FailureKind::Content,
                        "asks_spent",
                        format!("{budget} asks spent on {} part {index}", frame.step),
                        frame.step,
                        attempt,
                    ),
                );
            }
            let part_frame = with_part(frame, attempt, &feedback, &input, index as u32);
            let output = match r.maps(&part_frame, Hook::Post, raw.clone(), said) {
                Ok(output) => output,
                Err(failure) => return r.stopped(frame, said, failure),
            };
            let mut more = Vec::new();
            let verdict = match r.gate(&part_frame, &output, said, &mut more) {
                Ok(verdict) => verdict,
                Err(failure) => return r.stopped(frame, said, failure),
            };
            match verdict.action {
                Action::Next => {
                    warnings.append(&mut more);
                    accepted.push((range.clone(), output));
                    break;
                }
                Action::Retry => {
                    feedback = vec![verdict.feedback.unwrap_or_default()];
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
                    let outcome = r.resolve_jump(frame, jump.to, verdict.feedback)?;
                    return Ok(Tried::Done(outcome));
                }
                Action::Exit => {
                    return r.stopped(
                        frame,
                        said,
                        Failure::new(
                            FailureKind::Permanent,
                            verdict.code.unwrap_or_default(),
                            verdict.why.unwrap_or_default(),
                            frame.step,
                            attempt,
                        ),
                    );
                }
            }
        }
    }
    finish(r, frame, mapped, &accepted, warnings, said)
}

#[cfg(test)]
mod tests;
