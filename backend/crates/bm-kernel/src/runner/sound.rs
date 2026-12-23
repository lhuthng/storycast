//! The sound steps: `digest.sound` asks for a chapter's cues, and
//! `render.sound` prepares one take per cue (spec §4, §6, §22).

use std::collections::BTreeSet;

use anyhow::{bail, Result};
use serde::Deserialize;
use serde_json::{json, Value};

use super::model::{one_call, Asked};
use super::{asks, broke, Frame, Outcome, Runner, SaidBy, Tried};
use crate::contracts::{shaped, Cue, SoundCues, StagedPart};
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::{ChapterId, LineId, Unit};
use crate::ledger::Status;
use crate::script::Script;
use crate::sounds;
use crate::steps::{Hook, StepId};
use crate::workspace::Workspace;

fn cue_label(index: usize, cue: &Cue) -> String {
    format!("Cue {index} ({})", sounds::cue_kind_name(cue.kind))
}

/// The chapter's staged lines as the sound model sees them.
fn user_message(chapter: ChapterId, mapped: &Value) -> Result<String> {
    let parts: Vec<StagedPart> = serde_json::from_value(
        mapped
            .get("StagedPart")
            .cloned()
            .unwrap_or_else(|| json!([])),
    )?;
    let mut lines = vec![format!("Chapter {chapter}:")];
    for part in &parts {
        lines.push(format!("Part {}:", part.part));
        for line in &part.lines {
            lines.push(format!("[{}] {}", line.id, line.text));
        }
    }
    Ok(lines.join("\n"))
}

fn line_ids(mapped: &Value) -> Result<BTreeSet<LineId>> {
    let parts: Vec<StagedPart> = serde_json::from_value(
        mapped
            .get("StagedPart")
            .cloned()
            .unwrap_or_else(|| json!([])),
    )?;
    Ok(parts
        .iter()
        .flat_map(|part| part.lines.iter().map(|line| line.id))
        .collect())
}

/// One chapter's sound cues: call the model, gate them, check the cues
/// against the pack, and past the budget keep the good ones with warnings.
pub(super) fn digest_step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    said: &SaidBy,
) -> Result<Tried> {
    let chapter = match *frame.unit {
        Unit::Chapter { id } => id,
        _ => bail!("{} runs on a chapter", frame.step),
    };
    if r.chain.provider().is_none() {
        bail!("{} has no provider", frame.step);
    }
    let user = user_message(chapter, mapped)?;
    let (output, mut warnings) = match one_call(r, frame, said, &user)? {
        Asked::Done(outcome) => return Ok(Tried::Done(outcome)),
        Asked::Again(feedback) => return Ok(Tried::Again(feedback)),
        Asked::Next { output, warnings } => (output, warnings),
    };
    let shape_refusal = |r: &mut Runner<'_>, why: String, value: &Value| -> Result<Tried> {
        r.refuse(frame, "contract.SoundCues", &why, value)?;
        Ok(Tried::Again(Some(why)))
    };
    let value = match shaped("SoundCues", &output) {
        Ok(value) => value,
        Err(why) => return shape_refusal(r, why, &output),
    };
    let cues: SoundCues = match serde_json::from_value(value.clone()) {
        Ok(cues) => cues,
        Err(e) => {
            return shape_refusal(r, format!("not a SoundCues: {e}"), &output);
        }
    };
    if cues.chapter != chapter {
        let why = format!("SoundCues names chapter {}, not {chapter}", cues.chapter);
        return shape_refusal(r, why, &output);
    }
    let lines = line_ids(mapped)?;
    let bad: Vec<(usize, &Cue, String)> = cues
        .cues
        .iter()
        .enumerate()
        .filter_map(|(at, cue)| {
            r.chain
                .sounds()
                .cue_problem(cue, Some(&lines))
                .map(|why| (at + 1, cue, why))
        })
        .collect();
    let budget = asks(r.ws.settings(), frame.step);
    if !bad.is_empty() && frame.attempt < budget {
        let (at, cue, why) = &bad[0];
        let feedback = format!("{} {why}.", cue_label(*at, cue));
        r.refuse(frame, "contract.SoundCues", &feedback, &value)?;
        return Ok(Tried::Again(Some(feedback)));
    }
    let kept = if bad.is_empty() {
        cues
    } else {
        let dropped: BTreeSet<usize> = bad.iter().map(|(at, _, _)| *at).collect();
        for (at, cue, why) in &bad {
            warnings.push(json!({
                "code": "dropped_cue",
                "text": format!("{}: {why}", cue_label(*at, cue)),
            }));
        }
        SoundCues {
            chapter,
            cues: cues
                .cues
                .into_iter()
                .enumerate()
                .filter(|(at, _)| !dropped.contains(&(at + 1)))
                .map(|(_, cue)| cue)
                .collect(),
        }
    };
    let value = match shaped("SoundCues", &serde_json::to_value(&kept)?) {
        Ok(value) => value,
        Err(why) => return shape_refusal(r, why, &output),
    };
    if let Err(why) =
        crate::invariants::check(r.ws, frame.step, frame.unit, &value, r.chain, mapped)
    {
        r.refuse(frame, "contract.SoundCues", &why, &output)?;
        return Ok(Tried::Again(Some(why)));
    }
    r.keep(frame, Status::Accepted, &value, warnings)?;
    Ok(Tried::Done(Outcome::Next))
}

/// How many cues a laid `render.sound` input holds.
pub(super) fn cue_count(input: &Value) -> Result<usize> {
    let cues: SoundCues = serde_json::from_value(input.clone())?;
    Ok(cues.cues.len())
}

/// The attempts already spent on `render.sound` under one key: the most any
/// of the chapter's cue takes has.
pub(super) fn attempts_spent(
    ws: &Workspace,
    chapter: ChapterId,
    count: usize,
    key: &crate::keys::Key,
) -> u32 {
    (1..=count)
        .map(|cue| {
            ws.ledger().attempts(
                "SoundTake",
                &sounds::take_unit(chapter, cue as u32),
                StepId::RenderSound,
                key,
            )
        })
        .max()
        .unwrap_or(0)
}

fn failed(frame: &Frame<'_>, code: &str, why: String) -> Failure {
    Failure::new(FailureKind::Permanent, code, why, frame.step, frame.attempt)
}

#[derive(Deserialize)]
struct PlannedSound {
    file: sounds::SoundFile,
    level: f64,
    hold: Option<f64>,
}

#[derive(Deserialize)]
struct PlanError {
    code: String,
    why: String,
}

#[derive(Deserialize)]
struct ProgramOutput {
    takes: Option<Vec<PlannedSound>>,
    error: Option<PlanError>,
}

/// `render.sound`: picks and verifies one file per cue, runs the take through
/// `post` and the gate, and keeps every cue's `SoundTake` on its take unit.
pub(super) fn render_step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    program: &Script,
    said: &SaidBy,
) -> Result<Tried> {
    let Unit::Chapter { id: chapter } = *frame.unit else {
        bail!("{} runs on a chapter", frame.step)
    };
    let cues: SoundCues = serde_json::from_value(mapped.clone()).map_err(anyhow::Error::msg)?;
    if cues.chapter != chapter {
        let failure = failed(
            frame,
            "bad_cues",
            format!("SoundCues names chapter {}, not {chapter}", cues.chapter),
        );
        return r.stopped(frame, said, failure);
    }
    let entries: Vec<&sounds::SoundEntry> = r.chain.sounds().entries().collect();
    let extra = json!({ "entries": entries });
    let raw = match r.call(frame, None, program, vec![mapped.clone(), extra], said) {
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
    let output: ProgramOutput = match serde_json::from_value(raw) {
        Ok(output) => output,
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
    if let Some(error) = output.error {
        return r.stopped(frame, said, failed(frame, &error.code, error.why));
    }
    let Some(planned) = output.takes else {
        let failure = broke(
            frame,
            "program",
            Some(program),
            "its program returned no takes",
        );
        return r.stopped(frame, said, failure);
    };
    if planned.len() != cues.cues.len() {
        let failure = broke(
            frame,
            "program",
            Some(program),
            format!(
                "its program returned {} takes for {} cues",
                planned.len(),
                cues.cues.len()
            ),
        );
        return r.stopped(frame, said, failure);
    }
    let mut raws: Vec<(Unit, Value)> = Vec::with_capacity(planned.len());
    for (at, plan) in planned.into_iter().enumerate() {
        let position = at + 1;
        let take = match r.chain.sounds().prepare(
            r.ws.store(),
            chapter,
            position,
            &plan.file,
            plan.level,
            plan.hold,
        ) {
            Ok(take) => take,
            Err(why) => {
                let failure = failed(frame, "missing_asset", why);
                return r.stopped(frame, said, failure);
            }
        };
        let unit = sounds::take_unit(chapter, position as u32);
        raws.push((unit, serde_json::to_value(take)?));
    }
    let mut accepted: Vec<(Unit, Value, Vec<Value>)> = Vec::with_capacity(raws.len());
    let mut seen_warnings = 0usize;
    for (unit, raw) in raws {
        let output = match r.maps(frame, Hook::Post, raw, said) {
            Ok(output) => output,
            Err(failure) => return r.stopped(frame, said, failure),
        };
        let mut warnings = Vec::new();
        let verdict = match r.gate(frame, &output, said, &mut warnings) {
            Ok(verdict) => verdict,
            Err(failure) => return r.stopped(frame, said, failure),
        };
        match verdict.action {
            Action::Next => match shaped("SoundTake", &output) {
                Ok(value) => {
                    {
                        let said = said.borrow();
                        warnings.extend(said.warnings[seen_warnings..].iter().cloned());
                        seen_warnings = said.warnings.len();
                    }
                    accepted.push((unit, value, warnings));
                }
                Err(why) => {
                    r.refuse_at(frame, unit, "contract.SoundTake", &why, &output)?;
                    r.take_logs(frame, said);
                    return Ok(Tried::Again(Some(why)));
                }
            },
            Action::Retry => {
                r.keep_at(frame, unit, Status::Rejected, &output, warnings)?;
                r.take_logs(frame, said);
                return Ok(Tried::Again(verdict.feedback));
            }
            Action::Jump => {
                let jump = r
                    .chain
                    .jumps(frame.step)
                    .iter()
                    .find(|jump| Some(jump.to) == verdict.to)
                    .copied()
                    .expect("a jump the gate checked");
                r.keep_at(frame, unit, Status::Rejected, &output, warnings)?;
                r.take_logs(frame, said);
                let outcome = r.resolve_jump(frame, jump.to, verdict.feedback)?;
                return Ok(Tried::Done(outcome));
            }
            Action::Exit => {
                r.keep_at(frame, unit, Status::Rejected, &output, warnings)?;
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
    for (unit, value, warnings) in accepted {
        r.keep_at(frame, unit, Status::Accepted, &value, warnings)?;
    }
    Ok(Tried::Done(Outcome::Next))
}

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod tests;
