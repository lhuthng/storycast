//! The text-prep op that works part by part: `digest.prepare` cuts a chapter
//! into events with ids numbered across its parts (spec §4, §6).

use std::ops::Range;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::model::{finish, piece, with_part};
use super::{asks, Frame, Runner, SaidBy, Tried};
use crate::contracts::EventType;
use crate::decl::KernelOp;
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::{EventId, Unit};
use crate::parts;
use crate::steps::{jumps, Hook};

/// Splits a text into events: quoted speech, thought and system text each an
/// event, and everything else narration. Whitespace before an event goes
/// with that event, and the events' texts join back to the text.
pub fn events(text: &str) -> Vec<(Range<usize>, EventType)> {
    let mut out: Vec<(Range<usize>, EventType)> = Vec::new();
    let mut at = 0usize;
    while at < text.len() {
        let start = at;
        let rest = &text[at..];
        let Some((offset, _)) = rest.char_indices().find(|(_, c)| !c.is_whitespace()) else {
            if let Some(last) = out.last_mut() {
                last.0.end = text.len();
            }
            break;
        };
        let pos = at + offset;
        let ch = rest[offset..].chars().next().expect("a character");
        if let Some((close, kind)) = opener(text, pos, ch) {
            let after = pos + ch.len_utf8();
            let mut end = text.len();
            for (o, c) in text[after..].char_indices() {
                let at_char = after + o;
                if c == close && closes(text, at_char, c) {
                    end = at_char + c.len_utf8();
                    break;
                }
            }
            out.push((start..end, kind));
            at = end;
        } else {
            let mut end = text.len();
            for (o, c) in text[pos..].char_indices() {
                let at_char = pos + o;
                if at_char > pos && opener(text, at_char, c).is_some() {
                    let mut before = at_char;
                    while before > pos {
                        let prev = text[..before].chars().next_back().expect("a character");
                        if prev.is_whitespace() {
                            before -= prev.len_utf8();
                        } else {
                            break;
                        }
                    }
                    end = before.max(pos);
                    break;
                }
            }
            if end > start {
                out.push((start..end, EventType::Narration));
                at = end;
            } else {
                at = pos;
            }
        }
    }
    out
}

fn opener(text: &str, pos: usize, ch: char) -> Option<(char, EventType)> {
    let next = text[pos + ch.len_utf8()..].chars().next();
    match ch {
        '“' => Some(('”', EventType::Dialogue)),
        '"' => Some(('"', EventType::Dialogue)),
        '‘' => Some(('’', EventType::Thought)),
        '«' => Some(('»', EventType::System)),
        '\'' => {
            let prev = text[..pos].chars().next_back();
            let starts = prev.is_none_or(|c| !c.is_alphanumeric())
                && next.is_some_and(|c| !c.is_whitespace());
            starts.then_some(('\'', EventType::Thought))
        }
        _ => None,
    }
}

fn closes(text: &str, pos: usize, ch: char) -> bool {
    if ch != '\'' {
        return true;
    }
    let next = text[pos + 1..].chars().next();
    next.is_none_or(|c| !c.is_alphanumeric())
}

/// Runs `digest.prepare` part by part: the op gives each part its raw events,
/// then the `post` and `gate` chains run on the part.
pub(super) fn step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    op: KernelOp,
    said: &SaidBy,
) -> Result<Tried> {
    let Some(text) = parts::text_of(mapped) else {
        bail!("{} has no text to cut in its input", frame.step);
    };
    let chapter = match *frame.unit {
        Unit::Chapter { id } => id,
        _ => bail!("{} runs on a chapter", frame.step),
    };
    let provider = r.pool.provider().cloned();
    let spec = provider
        .as_ref()
        .map(|p| p.spec(frame.step))
        .unwrap_or_default();
    let chars = parts::part_chars(r.ws.settings(), provider.as_ref(), &spec, 0);
    let cuts = parts::cut(&text, chars);
    let mut raw_parts: Vec<(Range<usize>, Value)> = Vec::with_capacity(cuts.len());
    let mut next_id = 1u32;
    for range in &cuts {
        let piece_text = &text[range.clone()];
        let raw = match op {
            KernelOp::Prepare => {
                let list: Vec<Value> = events(piece_text)
                    .into_iter()
                    .map(|(event_range, kind)| {
                        let id = EventId {
                            chapter,
                            n: next_id,
                        };
                        next_id += 1;
                        json!({
                            "kind": kind,
                            "text": &piece_text[event_range],
                            "id": id.to_string(),
                        })
                    })
                    .collect();
                json!({ "events": list })
            }
            KernelOp::Clean => bail!("{} runs clean, not prepare", frame.step),
            KernelOp::Assemble
            | KernelOp::RenderCast
            | KernelOp::RenderLines
            | KernelOp::RenderSound
            | KernelOp::MergeMix => {
                bail!("{} runs {}, not prepare", frame.step, frame.step)
            }
        };
        raw_parts.push((range.clone(), raw));
    }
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
                    let jump = jumps(frame.step)
                        .iter()
                        .find(|jump| Some(jump.to) == verdict.to)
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
