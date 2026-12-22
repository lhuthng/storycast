//! The bible step: one model call for a whole chapter, then settlement.

use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::model::{one_call, Asked};
use super::{Frame, Outcome, Runner, SaidBy, Tried};
use crate::contracts::{shaped, EventType, PreparedPart};
use crate::ids::{ChapterId, Unit};
use crate::ledger::Status;

fn kind_name(kind: EventType) -> &'static str {
    match kind {
        EventType::Narration => "narration",
        EventType::Dialogue => "dialogue",
        EventType::Thought => "thought",
        EventType::System => "system",
    }
}

/// The user message: the chapter's parts in order and its events in order.
fn user_message(chapter: ChapterId, mapped: &Value) -> Result<String> {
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
    Ok(lines.join("\n"))
}

/// One model attempt for the whole chapter. A gate retry or a settlement
/// failure returns `Tried::Again` with the feedback the next attempt sees.
pub(super) fn step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    said: &SaidBy,
) -> Result<Tried> {
    let chapter = match *frame.unit {
        Unit::Chapter { id } => id,
        _ => bail!("{} runs on a chapter", frame.step),
    };
    let user = user_message(chapter, mapped)?;
    let (output, warnings) = match one_call(r, frame, said, &user)? {
        Asked::Done(outcome) => return Ok(Tried::Done(outcome)),
        Asked::Again(feedback) => return Ok(Tried::Again(feedback)),
        Asked::Next { output, warnings } => (output, warnings),
    };
    let change = match crate::bible::settle(r.ws, r.chain, chapter, &output) {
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
        crate::invariants::check(r.ws, frame.step, frame.unit, &value, r.chain, mapped)
    {
        r.refuse(frame, "contract.BibleChange", &why, &value)?;
        return Ok(Tried::Again(Some(why)));
    }
    r.keep(frame, Status::Accepted, &value, warnings)?;
    crate::bible::absorb(r.ws, &change)?;
    Ok(Tried::Done(Outcome::Next))
}

#[cfg(test)]
mod tests;
