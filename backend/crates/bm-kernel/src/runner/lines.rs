//! `render.lines` runs take by take: `post`, the gate, shape and invariant,
//! and stores accepted specs on their take units under their own keys.

#[cfg(test)]
mod tests;

use anyhow::Result;
use serde_json::Value;

use crate::contracts::shaped;
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::Unit;
use crate::ledger::Status;
use crate::lines::PlannedTake;
use crate::script::Script;
use crate::steps::Hook;

use super::{broke, Frame, Outcome, Runner, SaidBy, Tried};

pub(super) fn step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    program: &Script,
    said: &SaidBy,
) -> Result<Tried> {
    let Unit::Chapter { id: chapter } = *frame.unit else {
        anyhow::bail!("{} runs on a chapter", frame.step)
    };
    let script_key = frame
        .inputs
        .first()
        .copied()
        .ok_or_else(|| anyhow::anyhow!("render.lines has no script key"))?;
    let title = mapped
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let implementation = frame.implementation;
    let raw = match r.call(frame, None, program, vec![mapped.clone()], said) {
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
    let planned = match crate::lines::takes_from_value(
        chapter,
        script_key,
        &title,
        r.chain,
        implementation,
        &raw,
    ) {
        Ok(planned) => planned,
        Err(why) => {
            let failure = Failure::new(
                FailureKind::Permanent,
                "no_voice",
                why,
                frame.step,
                frame.attempt,
            );
            return r.stopped(frame, said, failure);
        }
    };
    let pending: Vec<&PlannedTake> = planned
        .iter()
        .filter(|take| !crate::lines::take_current(r.ws, take))
        .collect();
    if pending.is_empty() {
        r.take_logs(frame, said);
        return Ok(Tried::Done(Outcome::Next));
    }
    let mut accepted: Vec<(Unit, crate::keys::Key, Value, Vec<Value>)> = Vec::new();
    let mut seen_warnings = 0usize;
    for take in pending {
        let output = match r.maps(frame, Hook::Post, take.value.clone(), said) {
            Ok(output) => output,
            Err(failure) => return r.stopped(frame, said, failure),
        };
        let mut warnings = Vec::new();
        let verdict = match r.gate(frame, &output, said, &mut warnings) {
            Ok(verdict) => verdict,
            Err(failure) => return r.stopped(frame, said, failure),
        };
        match verdict.action {
            Action::Next => match shaped("TakeSpec", &output) {
                Ok(value) => {
                    {
                        let said = said.borrow();
                        warnings.extend(said.warnings[seen_warnings..].iter().cloned());
                        seen_warnings = said.warnings.len();
                    }
                    if let Err(why) = crate::invariants::check(
                        r.ws, frame.step, &take.unit, &value, r.chain, mapped,
                    ) {
                        r.refuse_at_key(
                            frame,
                            take.unit,
                            take.key,
                            "contract.TakeSpec",
                            &why,
                            &output,
                        )?;
                        r.take_logs(frame, said);
                        return Ok(Tried::Again(Some(why)));
                    }
                    accepted.push((take.unit, take.key, value, warnings));
                }
                Err(why) => {
                    r.refuse_at_key(
                        frame,
                        take.unit,
                        take.key,
                        "contract.TakeSpec",
                        &why,
                        &output,
                    )?;
                    r.take_logs(frame, said);
                    return Ok(Tried::Again(Some(why)));
                }
            },
            Action::Retry => {
                r.keep_at_key(
                    frame,
                    take.unit,
                    take.key,
                    Status::Rejected,
                    &output,
                    warnings,
                )?;
                r.take_logs(frame, said);
                return Ok(Tried::Again(verdict.feedback));
            }
            Action::Back => {
                return r.stopped(
                    frame,
                    said,
                    Failure::new(
                        FailureKind::Config,
                        "render.lines cannot go back",
                        "render.lines does not support back",
                        frame.step,
                        frame.attempt,
                    ),
                );
            }
            Action::Exit => {
                r.keep_at_key(
                    frame,
                    take.unit,
                    take.key,
                    Status::Rejected,
                    &output,
                    warnings,
                )?;
                r.take_logs(frame, said);
                return Ok(Tried::Done(Outcome::Fail(Failure::new(
                    FailureKind::Permanent,
                    verdict.code.unwrap_or_default(),
                    verdict.why.unwrap_or_default(),
                    frame.step,
                    frame.attempt,
                ))));
            }
        }
    }
    r.take_logs(frame, said);
    for (unit, key, value, warnings) in accepted {
        r.keep_at_key(frame, unit, key, Status::Accepted, &value, warnings)?;
    }
    Ok(Tried::Done(Outcome::Next))
}
