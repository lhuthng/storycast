//! `render.speak`: one driver call to the TTS engine, and the take it makes
//! (spec §4, §6, §12, §22).

use std::collections::BTreeMap;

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

pub(crate) mod stitch;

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
        DriverError::Transport(message) => {
            let kind = driver_transport_kind(&message);
            failed(kind, "driver", message)
        }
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

/// Worker-local driver failures: a missing binary/spawn is a capability, an
/// exit, OOM or readiness timeout is a resource problem.
fn driver_transport_kind(message: &str) -> FailureKind {
    let lower = message.to_lowercase();
    let missing = lower.contains("not found")
        || lower.contains("no such file")
        || lower.contains("missing")
        || lower.contains("cannot spawn")
        || (lower.contains("bm-tts") && lower.contains("not found"));
    if missing {
        FailureKind::Capability
    } else {
        FailureKind::Resource
    }
}

const RMS_WINDOW_SECS: f64 = 0.05;
const RMS_THRESHOLD: f32 = 0.015;
const SILENCE_GAP_WINDOWS: usize = 7;

/// Speech-island measurements from one synthesized WAV.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct WavMetrics {
    pub speech_islands: usize,
    pub max_internal_silence: f64,
    pub active_duration: f64,
}

struct Wav<'a> {
    channels: usize,
    rate: u32,
    bits: u16,
    data: &'a [u8],
}

fn parse_wav(bytes: &[u8]) -> Option<Wav<'_>> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12usize;
    let mut channels = 0u16;
    let mut rate = 0u32;
    let mut bits = 0u16;
    let mut data = None;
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
            let len = size.min(bytes.len().saturating_sub(body));
            data = Some(&bytes[body..body + len]);
        }
        if channels != 0 && rate != 0 && bits != 0 && data.is_some() {
            break;
        }
        at = body.checked_add(size)?.checked_add(size % 2)?;
    }
    Some(Wav {
        channels: channels as usize,
        rate,
        bits,
        data: data?,
    })
}

fn wav_duration(bytes: &[u8]) -> Option<f64> {
    let wav = parse_wav(bytes)?;
    let frame = wav.channels.checked_mul((wav.bits as usize) / 8)?;
    if wav.rate == 0 || frame == 0 {
        return None;
    }
    let duration = wav.data.len() as f64 / (wav.rate as f64 * frame as f64);
    (duration.is_finite() && duration > 0.0).then_some(duration)
}

/// Speech-island metrics of a 16-bit PCM WAV, or zeroes when it is not one.
pub(crate) fn wav_metrics(bytes: &[u8]) -> WavMetrics {
    wav_metrics_inner(bytes).unwrap_or_default()
}

fn wav_metrics_inner(bytes: &[u8]) -> Option<WavMetrics> {
    let wav = parse_wav(bytes)?;
    if wav.bits != 16 || wav.channels == 0 || wav.rate == 0 {
        return None;
    }
    let frame_bytes = wav.channels * 2;
    let frames = wav.data.len() / frame_bytes;
    let window = ((wav.rate as f64 * RMS_WINDOW_SECS).round() as usize).max(1);
    let window_count = frames.div_ceil(window);
    let mut active = Vec::with_capacity(window_count);
    for i in 0..window_count {
        let start = i * window;
        let end = ((i + 1) * window).min(frames);
        let mut sum = 0f64;
        let mut count = 0usize;
        for frame in start..end {
            let base = frame * frame_bytes;
            for ch in 0..wav.channels {
                let at = base + ch * 2;
                let sample =
                    f32::from(i16::from_le_bytes([wav.data[at], wav.data[at + 1]])) / 32768.0;
                sum += f64::from(sample) * f64::from(sample);
                count += 1;
            }
        }
        let rms = if count == 0 {
            0.0
        } else {
            (sum / count as f64).sqrt() as f32
        };
        active.push(rms >= RMS_THRESHOLD);
    }
    let islands = speech_islands(&active);
    let window_secs = window as f64 / wav.rate as f64;
    let active_duration = active.iter().filter(|&&on| on).count() as f64 * window_secs;
    let mut max_internal_silence = 0f64;
    for pair in islands.windows(2) {
        let gap = (pair[1].0 as i64 - pair[0].1 as i64).max(0) as f64 * window_secs;
        if gap > max_internal_silence {
            max_internal_silence = gap;
        }
    }
    Some(WavMetrics {
        speech_islands: islands.len(),
        max_internal_silence,
        active_duration,
    })
}

fn speech_islands(active: &[bool]) -> Vec<(usize, usize)> {
    let mut islands = Vec::new();
    let mut start: Option<usize> = None;
    let mut last_active: Option<usize> = None;
    let mut silence = 0usize;
    for (i, &on) in active.iter().enumerate() {
        if on {
            if start.is_none() {
                start = Some(i);
            }
            last_active = Some(i);
            silence = 0;
        } else if start.is_some() {
            silence += 1;
            if silence >= SILENCE_GAP_WINDOWS {
                if let (Some(s), Some(l)) = (start.take(), last_active) {
                    islands.push((s, l + 1));
                }
                silence = 0;
            }
        }
    }
    if let (Some(s), Some(l)) = (start, last_active) {
        islands.push((s, l + 1));
    }
    islands
}

fn retry_temperature(request: &mut Value, attempt: u32) {
    if attempt <= 1 {
        return;
    }
    let Some(obj) = request.as_object_mut() else {
        return;
    };
    if !obj.get("controls").is_some_and(Value::is_object) {
        obj.insert("controls".to_owned(), json!({}));
    }
    let Some(controls) = obj.get_mut("controls").and_then(Value::as_object_mut) else {
        return;
    };
    let base = controls
        .get("temperature")
        .and_then(Value::as_f64)
        .unwrap_or(0.55);
    let temperature = (base - 0.08 * f64::from(attempt - 1)).max(0.35);
    controls.insert("temperature".to_owned(), json!(temperature));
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

fn retry_engine(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    said: &SaidBy,
    why: &str,
) -> Result<Tried> {
    let feedback = format!("The engine did not return audio: {why}");
    r.ws.ledger_mut().append(crate::ledger::LogKind::Verdict {
        unit: *frame.unit,
        step: frame.step,
        attempt: frame.attempt,
        key: frame.key,
        action: Action::Retry,
        code: Some("engine".to_owned()),
        why: Some(why.to_owned()),
        by: None,
    })?;
    r.take_logs(frame, said);
    Ok(Tried::Again(Some(feedback)))
}

fn attempt_seed(frame: &Frame<'_>) -> u64 {
    let seed = crate::runner::seed(frame.key);
    if frame.attempt <= 1 {
        return seed;
    }
    seed.wrapping_add(u64::from(frame.attempt - 1).wrapping_mul(0x9e37_79b9_7f4a_7c15))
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
    let seed = attempt_seed(frame);
    let request_format = engine.describe.format.clone();
    let take_input = mapped.clone();
    let (bytes, format, duration, take_marks) = if spec.marks.is_empty() {
        let pre = match r.maps(frame, Hook::Pre, take_input, said) {
            Ok(value) => value,
            Err(failure) => return r.stopped(frame, said, failure),
        };
        let defaults = json!({
            "voice": pre.get("voice").cloned().unwrap_or_else(|| json!(spec.voice)),
            "text": pre.get("text").cloned().unwrap_or_else(|| json!(spec.text)),
            "tokens": pre.get("tokens").cloned().unwrap_or_else(|| json!(spec.tokens)),
            "controls": pre.get("controls").cloned().unwrap_or_else(|| json!(spec.controls)),
            "seed": seed,
            "format": request_format,
        });
        let mut request = match r.maps(frame, Hook::Request, defaults, said) {
            Ok(value) => value,
            Err(failure) => return r.stopped(frame, said, failure),
        };
        retry_temperature(&mut request, frame.attempt);
        let found = match call(&engine, &request) {
            Ok(found) => found,
            Err(failure) if failure.kind == FailureKind::Content => {
                return retry_engine(r, frame, said, &failure.why);
            }
            Err(failure) => return r.stopped(frame, said, failure),
        };
        (found.bytes, found.format, found.duration, BTreeMap::new())
    } else {
        let plan = stitch::plan(&spec.text, &spec.marks);
        let mut spoken = Vec::new();
        for chunk in &plan.chunks {
            if !chunk.speakable {
                continue;
            }
            let mut chunk_input = take_input.clone();
            chunk_input["text"] = json!(chunk.text);
            let pre = match r.maps(frame, Hook::Pre, chunk_input, said) {
                Ok(value) => value,
                Err(failure) => return r.stopped(frame, said, failure),
            };
            let defaults = json!({
                "voice": pre.get("voice").cloned().unwrap_or_else(|| json!(spec.voice)),
                "text": pre.get("text").cloned().unwrap_or_else(|| json!(chunk.text)),
                "tokens": pre.get("tokens").cloned().unwrap_or_else(|| json!(spec.tokens)),
                "controls": pre.get("controls").cloned().unwrap_or_else(|| json!(spec.controls)),
                "seed": seed,
                "format": request_format.clone(),
            });
            let mut request = match r.maps(frame, Hook::Request, defaults, said) {
                Ok(value) => value,
                Err(failure) => return r.stopped(frame, said, failure),
            };
            retry_temperature(&mut request, frame.attempt);
            let found = match call(&engine, &request) {
                Ok(found) => found,
                Err(failure) if failure.kind == FailureKind::Content => {
                    return retry_engine(r, frame, said, &failure.why);
                }
                Err(failure) => return r.stopped(frame, said, failure),
            };
            spoken.push(stitch::Spoken {
                start: chunk.start,
                wav: found.bytes,
            });
        }
        let stitched = match stitch::stitch(spoken) {
            Ok(stitched) => stitched,
            Err(why) => return retry_engine(r, frame, said, &why),
        };
        let mut marks = BTreeMap::new();
        for (cue, offset) in &plan.marks {
            let time = stitched
                .starts
                .iter()
                .find(|(start, _)| *start >= *offset)
                .map(|(_, time)| *time)
                .unwrap_or(stitched.duration);
            marks.insert(*cue, time);
        }
        (stitched.bytes, "wav".to_owned(), stitched.duration, marks)
    };
    let audio =
        r.ws.store()
            .put(BlobKind::Audio, &bytes)
            .map_err(|e| anyhow::anyhow!("{e:#}"))?;
    let raw = serde_json::to_value(Take {
        id: take_id,
        audio,
        format,
        duration,
        marks: take_marks,
    })?;
    let mut output = match r.maps(frame, Hook::Post, raw, said) {
        Ok(value) => value,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let metrics = wav_metrics(&bytes);
    if let Some(obj) = output.as_object_mut() {
        obj.insert("speech_islands".to_owned(), json!(metrics.speech_islands));
        obj.insert(
            "max_internal_silence".to_owned(),
            json!(metrics.max_internal_silence),
        );
        obj.insert("active_duration".to_owned(), json!(metrics.active_duration));
    }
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
