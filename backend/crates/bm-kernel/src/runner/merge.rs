//! `merge.mix`: mixes one chapter's takes on its chapter unit, keeping the
//! `ChapterAudio` and the `CueSheet` under the same key (spec §4, §22).

use anyhow::{bail, Result};
use serde_json::{Map, Value};

use crate::failure::{Failure, FailureKind};
use crate::ids::Unit;
use crate::ledger::Status;
use crate::mix::{self, MixError, MixOutput, PlanOutcome};
use crate::runner::{broke, Frame, Outcome, Runner, SaidBy, Tried};
use crate::script::Script;
use crate::steps::Hook;

fn line_effects(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    input: &Value,
    said: &SaidBy,
) -> Result<Value, Failure> {
    let hooks = r.chain.chain_at(frame.step, Hook::Effect);
    if hooks.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let lines = input
        .get("Script")
        .and_then(|script| script.get("lines"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let takes = input
        .get("Takes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut effects = Map::new();
    for line in lines {
        let Some(id) = line.get("id").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        let mut info = line;
        if let Some(take) = takes
            .iter()
            .find(|take| take.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            if let (Some(duration), Some(fields)) = (take.get("duration"), info.as_object_mut()) {
                fields.insert("duration".to_owned(), duration.clone());
            }
        }
        let mut filters = Vec::new();
        for function in &hooks {
            let back = r.call(
                frame,
                Some(Hook::Effect),
                function,
                vec![info.clone()],
                said,
            )?;
            let Some(value) = back else { continue };
            match value {
                Value::String(filter) if filter.is_empty() => {}
                Value::String(filter) => filters.push(filter),
                other => {
                    return Err(broke(
                        frame,
                        Hook::Effect.name(),
                        Some(function),
                        format!("its effect returned {other}, not a filter string"),
                    ));
                }
            }
        }
        if !filters.is_empty() {
            effects.insert(id, Value::String(filters.join(",")));
        }
    }
    Ok(Value::Object(effects))
}

pub(crate) fn render_step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    input: &Value,
    program: &Script,
    said: &SaidBy,
) -> Result<Tried> {
    let Unit::Chapter { .. } = *frame.unit else {
        bail!("merge.mix runs on a chapter");
    };
    let mut program_input = input.clone();
    let effects = match line_effects(r, frame, input, said) {
        Ok(effects) => effects,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    if effects.as_object().is_some_and(|map| !map.is_empty()) {
        program_input["Effects"] = effects;
    }
    let raw = match r.call(frame, None, program, vec![program_input], said) {
        Ok(Some(raw)) => raw,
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
    let raw = match r.maps(frame, Hook::Post, raw, said) {
        Ok(raw) => raw,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let plan = match mix::decode(&raw) {
        Ok(PlanOutcome::Plan(plan)) => *plan,
        Ok(PlanOutcome::Refused { code, why }) => {
            let failure =
                Failure::new(FailureKind::Permanent, code, why, frame.step, frame.attempt);
            return r.stopped(frame, said, failure);
        }
        Err(e) => {
            let failure = broke(
                frame,
                "program",
                Some(program),
                format!("its program returned bad output: {e}"),
            );
            return r.stopped(frame, said, failure);
        }
    };
    let output = match mix::render(r.ws, &plan) {
        Ok(output) => output,
        Err(MixError::Config { code, why }) => {
            let failure = Failure::new(FailureKind::Config, code, why, frame.step, frame.attempt);
            return r.stopped(frame, said, failure);
        }
        Err(MixError::Failed { code, why }) => {
            let failure =
                Failure::new(FailureKind::Permanent, code, why, frame.step, frame.attempt);
            return r.stopped(frame, said, failure);
        }
    };
    let MixOutput { audio, sheet } = output;
    let audio_value = serde_json::to_value(&audio)?;
    let sheet_value = serde_json::to_value(&sheet)?;
    let key = frame.key;
    let unit = *frame.unit;
    let warnings = {
        r.take_logs(frame, said);
        said.borrow().warnings.clone()
    };
    let checked = mix::check_audio_plan(r.ws, &unit, &audio_value, &plan)
        .map_err(|why| ("contract.ChapterAudio", why))
        .and_then(|()| {
            mix::check_cue_sheet(&unit, &sheet_value, input)
                .map_err(|why| ("contract.CueSheet", why))
        });
    if let Err((code, why)) = checked {
        r.refuse_named_at_key(frame, "ChapterAudio", unit, key, code, &why, &audio_value)?;
        return Ok(Tried::Again(Some(why)));
    }
    r.keep_named_at_key(
        frame,
        "ChapterAudio",
        unit,
        key,
        Status::Accepted,
        &audio_value,
        warnings.clone(),
    )?;
    r.keep_named_at_key(
        frame,
        "CueSheet",
        unit,
        key,
        Status::Accepted,
        &sheet_value,
        warnings,
    )?;
    Ok(Tried::Done(Outcome::Next))
}

#[cfg(test)]
mod tests;
