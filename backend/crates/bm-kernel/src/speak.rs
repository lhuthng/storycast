//! `render.speak`: one driver call to the TTS engine, and the take it makes
//! (spec §4, §6, §12, §22).

use anyhow::{bail, Result};
use base64::Engine as _;
use serde_json::{json, Value};

use crate::contracts::{shaped, Take, TakeSpec};
use crate::engine::{DriverError, Engine};
use crate::failure::{Action, Failure, FailureKind};
use crate::ids::Unit;
use crate::ledger::Status;
use crate::runner::{Frame, Outcome, Runner, SaidBy, Tried};
use crate::steps::Hook;
use crate::steps::StepId;
use crate::store::BlobKind;
use crate::workspace::Workspace;

/// The key `settings.takes.pinned` uses for a take: `<chapter>:<line>` or
/// `<chapter>:#title`.
pub(crate) fn pin_key(id: crate::ids::TakeId) -> String {
    match id {
        crate::ids::TakeId::Title { chapter } => format!("{chapter}:#title"),
        crate::ids::TakeId::Line { chapter, line } => format!("{chapter}:{}", line.n),
        crate::ids::TakeId::Sound { chapter, cue } => format!("{chapter}:cue{cue}"),
    }
}

/// The pinned hash for a take unit, when settings name one.
pub(crate) fn pin_of(ws: &Workspace, unit: &Unit) -> Option<String> {
    let Unit::Take { id } = *unit else {
        return None;
    };
    if matches!(id, crate::ids::TakeId::Sound { .. }) {
        return None;
    }
    ws.settings()
        .get("takes.pinned")
        .and_then(Value::as_object)
        .and_then(|pinned| pinned.get(&pin_key(id)))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn current_take_hash(ws: &Workspace, unit: &Unit) -> Option<String> {
    ws.ledger()
        .latest("Take", unit, Some(StepId::RenderSpeak))
        .map(|record| record.hash.to_string())
}

/// Whether a pinned take is the current take on its unit.
pub(crate) fn pinned_matches(ws: &Workspace, unit: &Unit) -> bool {
    pin_of(ws, unit).is_some_and(|pin| current_take_hash(ws, unit).as_deref() == Some(pin.as_str()))
}

/// A pin that names another take than the current one.
pub(crate) fn pin_mismatch(ws: &Workspace, unit: &Unit) -> Option<String> {
    let pin = pin_of(ws, unit)?;
    if pinned_matches(ws, unit) {
        return None;
    }
    let now = current_take_hash(ws, unit).unwrap_or_else(|| "none".to_owned());
    Some(format!(
        "the take is pinned to {pin}, but the current take is {now}"
    ))
}

/// What the engine sent back for one take.
pub struct Synthesized {
    pub bytes: Vec<u8>,
    pub format: String,
    pub duration: f64,
}

fn failed(kind: FailureKind, code: &str, why: String) -> Failure {
    Failure::new(kind, code, why, StepId::RenderSpeak, 1)
}

fn driver_failure(error: DriverError) -> Failure {
    match error {
        DriverError::Transport(message) => failed(FailureKind::Transport, "driver", message),
        DriverError::Refused { code, message } => {
            let kind = match code.as_deref() {
                Some("rate_limited") => FailureKind::Rate,
                Some("auth") | Some("bad_request") | Some("bad_material") => FailureKind::Config,
                Some("content") | Some("bad_audio") => FailureKind::Content,
                _ => FailureKind::Transport,
            };
            let code = code.unwrap_or_else(|| "engine".to_owned());
            failed(kind, &code, message)
        }
    }
}

fn wav_duration(bytes: &[u8]) -> Option<f64> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12usize;
    let mut channels = 0u16;
    let mut rate = 0u32;
    let mut bits = 0u16;
    let mut data_len = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?) as usize;
        let body = at + 8;
        if id == b"fmt " {
            if size < 16 || body + 16 > bytes.len() {
                return None;
            }
            channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
            rate = u32::from_le_bytes(bytes[body + 4..body + 8].try_into().ok()?);
            bits = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
        } else if id == b"data" {
            data_len = Some(size.min(bytes.len().saturating_sub(body)));
            if rate != 0 {
                break;
            }
        }
        at = body.checked_add(size)?.checked_add(size % 2)?;
    }
    let data_len = data_len?;
    let frame = (channels as u64).checked_mul((bits as u64) / 8)?;
    if rate == 0 || frame == 0 {
        return None;
    }
    let duration = data_len as f64 / (rate as f64 * frame as f64);
    (duration.is_finite() && duration > 0.0).then_some(duration)
}

/// Calls the driver's `speak` op for one mapped request.
pub fn call(engine: &Engine, request: &Value) -> Result<Synthesized, Failure> {
    let voice = request
        .get("voice")
        .and_then(Value::as_str)
        .filter(|voice| !voice.trim().is_empty())
        .ok_or_else(|| {
            failed(
                FailureKind::Config,
                "bad_request",
                "the request has no voice".to_owned(),
            )
        })?;
    let text = request.get("text").and_then(Value::as_str).ok_or_else(|| {
        failed(
            FailureKind::Config,
            "bad_request",
            "the request has no text".to_owned(),
        )
    })?;
    let mut body = json!({
        "voice": voice,
        "text": text,
        "controls": request.get("controls").cloned().unwrap_or_else(|| json!({})),
    });
    if let Some(seed) = request.get("seed") {
        body["seed"] = seed.clone();
    }
    if let Some(state) = engine.voice_state(voice).map_err(driver_failure)? {
        body["state"] = state;
    }
    let response = engine.speak(&body).map_err(driver_failure)?;
    let audio = response
        .get("audio")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            failed(
                FailureKind::Content,
                "bad_audio",
                "the engine's answer has no audio".to_owned(),
            )
        })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(audio)
        .map_err(|e| {
            failed(
                FailureKind::Content,
                "bad_audio",
                format!("the engine's audio is not base64: {e}"),
            )
        })?;
    let format = response
        .get("format")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&engine.describe.format)
        .to_owned();
    let duration = match response.get("duration").and_then(Value::as_f64) {
        Some(duration) if duration.is_finite() && duration > 0.0 => duration,
        _ => wav_duration(&bytes).ok_or_else(|| {
            failed(
                FailureKind::Content,
                "bad_audio",
                "the engine's answer is not audio with a positive duration".to_owned(),
            )
        })?,
    };
    Ok(Synthesized {
        bytes,
        format,
        duration,
    })
}

/// One `render.speak` attempt: `pre` ran before, so this does the request,
/// the call, `post`, the gate, the invariant and the keep.
pub(super) fn step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    said: &SaidBy,
) -> Result<Tried> {
    let Unit::Take { id: take_id } = *frame.unit else {
        bail!("{} runs on a take", frame.step)
    };
    let spec: TakeSpec = serde_json::from_value(mapped.clone())?;
    if spec.id != take_id {
        let failure = Failure::new(
            FailureKind::Permanent,
            "bad_take",
            format!("TakeSpec names take {}, not {take_id}", spec.id),
            frame.step,
            frame.attempt,
        );
        return r.stopped(frame, said, failure);
    }
    if let Some(why) = pin_mismatch(r.ws, frame.unit) {
        let failure = Failure::new(
            FailureKind::Permanent,
            "pin_mismatch",
            why,
            frame.step,
            frame.attempt,
        );
        return r.stopped(frame, said, failure);
    }
    let Some(engine) = r.chain.engine().cloned() else {
        bail!("{} has no engine", frame.step);
    };
    let defaults = json!({
        "voice": spec.voice,
        "text": spec.text,
        "tokens": spec.tokens,
        "controls": spec.controls,
        "seed": crate::runner::seed(frame.key),
        "format": engine.describe.format,
    });
    let request = match r.maps(frame, Hook::Request, defaults, said) {
        Ok(value) => value,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let found = match call(&engine, &request) {
        Ok(found) => found,
        Err(failure) if failure.kind == FailureKind::Content => {
            let feedback = format!("The engine did not return audio: {}", failure.why);
            r.ws.ledger_mut().append(crate::ledger::LogKind::Verdict {
                unit: *frame.unit,
                step: frame.step,
                attempt: frame.attempt,
                key: frame.key,
                action: Action::Retry,
                code: Some("engine".to_owned()),
                why: Some(failure.why),
                by: None,
            })?;
            r.take_logs(frame, said);
            return Ok(Tried::Again(Some(feedback)));
        }
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let audio =
        r.ws.store()
            .put(BlobKind::Audio, &found.bytes)
            .map_err(|e| anyhow::anyhow!("{e:#}"))?;
    let raw = serde_json::to_value(Take {
        id: take_id,
        audio,
        format: found.format,
        duration: found.duration,
    })?;
    let output = match r.maps(frame, Hook::Post, raw, said) {
        Ok(value) => value,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let mut warnings = Vec::new();
    let verdict = match r.gate(frame, &output, said, &mut warnings) {
        Ok(verdict) => verdict,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    match verdict.action {
        Action::Next => match shaped("Take", &output) {
            Ok(value) => {
                if let Err(why) =
                    crate::invariants::check(r.ws, frame.step, frame.unit, &value, r.chain, mapped)
                {
                    r.refuse(frame, "contract.Take", &why, &value)?;
                    r.take_logs(frame, said);
                    return Ok(Tried::Again(Some(why)));
                }
                warnings.extend(said.borrow().warnings.iter().cloned());
                r.take_logs(frame, said);
                r.keep(frame, Status::Accepted, &value, warnings)?;
                Ok(Tried::Done(Outcome::Next))
            }
            Err(why) => {
                r.refuse(frame, "contract.Take", &why, &output)?;
                r.take_logs(frame, said);
                Ok(Tried::Again(Some(why)))
            }
        },
        Action::Retry => {
            r.keep(frame, Status::Rejected, &output, warnings)?;
            r.take_logs(frame, said);
            Ok(Tried::Again(verdict.feedback))
        }
        Action::Exit => {
            r.keep(frame, Status::Rejected, &output, warnings)?;
            r.take_logs(frame, said);
            Ok(Tried::Done(Outcome::Fail(Failure::new(
                FailureKind::Permanent,
                verdict.code.unwrap_or_default(),
                verdict.why.unwrap_or_default(),
                frame.step,
                frame.attempt,
            ))))
        }
        Action::Back => {
            r.keep(frame, Status::Rejected, &output, warnings)?;
            r.take_logs(frame, said);
            Ok(Tried::Done(Outcome::Fail(Failure::new(
                FailureKind::Config,
                "render.speak cannot go back",
                "render.speak does not support back",
                frame.step,
                frame.attempt,
            ))))
        }
    }
}
