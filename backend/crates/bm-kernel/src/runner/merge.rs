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

const ALLOWED_SOX_EFFECTS: &[&str] = &[
    "bass",
    "channels",
    "chorus",
    "compand",
    "echo",
    "equalizer",
    "flanger",
    "gain",
    "highpass",
    "lowpass",
    "norm",
    "pad",
    "phaser",
    "rate",
    "reverb",
    "treble",
    "vol",
];

fn valid_sox_chain(chain: &str) -> bool {
    let mut parts = chain.split_whitespace();
    match parts.next() {
        Some(name) => ALLOWED_SOX_EFFECTS.contains(&name),
        None => true,
    }
}

fn active_bed_for_lines(
    r: &Runner<'_>,
    input: &Value,
    lines: &[Value],
) -> Vec<Option<(Vec<String>, crate::sounds::VoiceFx)>> {
    let mut out = vec![None; lines.len()];
    let Some(cues) = input
        .get("Script")
        .and_then(|s| s.get("cues"))
        .and_then(Value::as_array)
    else {
        return out;
    };
    let line_index: std::collections::HashMap<&str, usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| l.get("id").and_then(Value::as_str).map(|id| (id, i)))
        .collect();
    let mut bed_events: Vec<(usize, Vec<String>, Option<crate::sounds::VoiceFx>)> = Vec::new();
    for raw in cues {
        let Ok(cue) = serde_json::from_value::<crate::contracts::Cue>(raw.clone()) else {
            continue;
        };
        if cue.kind != crate::contracts::CueKind::Bed {
            continue;
        }
        let start = match &cue.anchor {
            crate::contracts::Anchor::Start => 0,
            crate::contracts::Anchor::End => lines.len(),
            crate::contracts::Anchor::Line { line, pos } => {
                let id = format!("{}:{}", input["Script"]["chapter"].as_str().unwrap_or(""), line.n);
                match line_index.get(id.as_str()).copied() {
                    Some(i) if matches!(pos, crate::contracts::LinePos::Edge(crate::contracts::Edge::End)) => i + 1,
                    Some(i) => i,
                    None => 0,
                }
            }
        };
        let fx = r
            .chain
            .sounds()
            .matches(&cue)
            .into_iter()
            .find_map(|entry| entry.voice_fx.clone());
        bed_events.push((start, cue.tags, fx));
    }
    bed_events.sort_by_key(|(start, _, _)| *start);
    let mut current: Option<(Vec<String>, crate::sounds::VoiceFx)> = None;
    let mut cursor = 0usize;
    for (i, slot) in out.iter_mut().enumerate() {
        while cursor < bed_events.len() && bed_events[cursor].0 <= i {
            let (_, tags, fx) = &bed_events[cursor];
            current = fx.clone().map(|fx| (tags.clone(), fx));
            cursor += 1;
        }
        *slot = current.clone();
    }
    out
}

fn line_effects(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    input: &Value,
    said: &SaidBy,
) -> Result<Value, Failure> {
    let hooks = r.chain.chain_at(frame.step, Hook::Effect);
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
    let active_beds = active_bed_for_lines(r, input, &lines);
    if hooks.is_empty() && active_beds.iter().all(Option::is_none) {
        return Ok(Value::Object(Map::new()));
    }
    let mut effects = Map::new();
    for (idx, line) in lines.into_iter().enumerate() {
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
        let mut sox_chains = Vec::new();
        let mut tail_s = 0.0f64;
        if let Some((tags, fx)) = &active_beds[idx] {
            if let Some(fields) = info.as_object_mut() {
                fields.insert("tags".to_owned(), serde_json::json!(tags));
                fields.insert(
                    "active_fx".to_owned(),
                    serde_json::to_value(fx).unwrap_or(Value::Null),
                );
            }
            if let Some(ffmpeg) = &fx.ffmpeg {
                filters.push(ffmpeg.clone());
            }
            if let Some(sox) = &fx.sox {
                if valid_sox_chain(sox) {
                    sox_chains.push(sox.clone());
                }
            }
            if let Some(t) = fx.tail_s {
                if t.is_finite() && t > tail_s {
                    tail_s = t.min(10.0);
                }
            }
        }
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
                Value::Object(map) => {
                    if let Some(ffmpeg) = map.get("ffmpeg") {
                        match ffmpeg {
                            Value::String(s) if s.is_empty() => {}
                            Value::String(s) => {
                                filters.clear();
                                filters.push(s.clone());
                            }
                            Value::Null => {}
                            other => {
                                return Err(broke(
                                    frame,
                                    Hook::Effect.name(),
                                    Some(function),
                                    format!("its effect.ffmpeg returned {other}, not a string"),
                                ));
                            }
                        }
                    }
                    if let Some(sox) = map.get("sox") {
                        match sox {
                            Value::String(s) if s.is_empty() => {}
                            Value::String(s) => {
                                if !valid_sox_chain(s) {
                                    return Err(broke(
                                        frame,
                                        Hook::Effect.name(),
                                        Some(function),
                                        format!("its effect.sox uses disallowed effect {s:?}"),
                                    ));
                                }
                                sox_chains.clear();
                                sox_chains.push(s.clone());
                            }
                            Value::Null => {}
                            other => {
                                return Err(broke(
                                    frame,
                                    Hook::Effect.name(),
                                    Some(function),
                                    format!("its effect.sox returned {other}, not a string"),
                                ));
                            }
                        }
                    }
                    if let Some(raw_tail) = map.get("tail_s") {
                        match raw_tail {
                            Value::Number(n) => {
                                let t = n.as_f64().unwrap_or(0.0);
                                if t.is_finite() && t >= 0.0 {
                                    tail_s = t.min(10.0);
                                }
                            }
                            Value::Null => {}
                            other => {
                                return Err(broke(
                                    frame,
                                    Hook::Effect.name(),
                                    Some(function),
                                    format!("its effect.tail_s returned {other}, not a number"),
                                ));
                            }
                        }
                    }
                }
                other => {
                    return Err(broke(
                        frame,
                        Hook::Effect.name(),
                        Some(function),
                        format!(
                            "its effect returned {other}, not a filter string or {{ sox, ffmpeg, tail_s }}"
                        ),
                    ));
                }
            }
        }
        if !sox_chains.is_empty() || tail_s > 0.0 {
            let mut obj = Map::new();
            if !filters.is_empty() {
                obj.insert("ffmpeg".to_owned(), Value::String(filters.join(",")));
            }
            if !sox_chains.is_empty() {
                obj.insert("sox".to_owned(), Value::String(sox_chains.join(" ")));
            }
            if tail_s > 0.0 {
                obj.insert("tail_s".to_owned(), Value::from(tail_s));
            }
            effects.insert(id, Value::Object(obj));
        } else if !filters.is_empty() {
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
    let MixOutput {
        audio,
        sheet,
        score,
    } = output;
    let audio_value = audio.as_ref().map(serde_json::to_value).transpose()?;
    let sheet_value = serde_json::to_value(&sheet)?;
    let score_value = serde_json::to_value(&score)?;
    let key = frame.key;
    let unit = *frame.unit;
    let warnings = {
        r.take_logs(frame, said);
        said.borrow().warnings.clone()
    };
    let checked = match audio_value.as_ref() {
        Some(av) => mix::check_audio_plan(r.ws, &unit, av, &plan)
            .map_err(|why| ("contract.ChapterAudio", why)),
        None => Ok(()),
    }
    .and_then(|()| {
        mix::check_cue_sheet(&unit, &sheet_value, input).map_err(|why| ("contract.CueSheet", why))
    });
    if let Err((code, why)) = checked {
        let bad = audio_value.as_ref().unwrap_or(&score_value);
        r.refuse_named_at_key(frame, "ChapterAudio", unit, key, code, &why, bad)?;
        return Ok(Tried::Again(Some(why)));
    }
    if let Some(av) = &audio_value {
        r.keep_named_at_key(
            frame,
            "ChapterAudio",
            unit,
            key,
            Status::Accepted,
            av,
            warnings.clone(),
        )?;
    }
    r.keep_named_at_key(
        frame,
        "ScoreSheet",
        unit,
        key,
        Status::Accepted,
        &score_value,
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
