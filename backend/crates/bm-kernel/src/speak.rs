//! `render.speak`: one driver call to the TTS engine, and the take it makes
//! (spec §4, §6, §12, §22).

use std::time::Duration;

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::contracts::{shaped, Take, TakeSpec};
use crate::engine::{secret, Engine};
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

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.as_bytes().iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().chunks(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push((hi * 16 + lo) as u8);
    }
    Some(out)
}

/// Calls the engine's `/speak` endpoint with one mapped request.
pub fn call(
    ws: &Workspace,
    engine: &Engine,
    request: &Value,
    fallback_format: &str,
) -> Result<Synthesized, Failure> {
    let endpoint = engine.endpoint.as_ref().ok_or_else(|| {
        failed(
            FailureKind::Config,
            "no_endpoint",
            "the engine has no endpoint".to_owned(),
        )
    })?;
    let url = format!("{}/speak", endpoint.base.trim_end_matches('/'));
    crate::provider::check_address(&url, engine.allow_private, StepId::RenderSpeak)?;
    let token = secret(ws, endpoint.auth.as_ref());
    if endpoint.auth.is_some() && token.is_none() {
        let name = endpoint
            .auth
            .as_ref()
            .map(|a| a.secret.as_str())
            .unwrap_or("");
        return Err(failed(
            FailureKind::Config,
            "no_secret",
            format!("the engine wants the secret {name:?} and the workspace has none"),
        ));
    }
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| failed(FailureKind::Config, "client", format!("{e}")))?;
    let mut post = client
        .post(&url)
        .header("content-type", "application/json")
        .json(request);
    if let Some(token) = token {
        post = post.header("authorization", format!("Bearer {token}"));
    }
    let response = post.send().map_err(|e| {
        if e.is_timeout() {
            failed(FailureKind::Timeout, "timeout", format!("{url}: {e}"))
        } else {
            failed(FailureKind::Transport, "connect", format!("{url}: {e}"))
        }
    })?;
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse::<u64>().ok());
    let text = response.text().map_err(|e| {
        let (kind, code) = if e.is_timeout() {
            (FailureKind::Timeout, "timeout")
        } else {
            (FailureKind::Transport, "read")
        };
        failed(kind, code, format!("{url}: {e}"))
    })?;
    match status {
        200 => {}
        429 => {
            let mut failure = failed(
                FailureKind::Rate,
                "rate_limited",
                format!("the engine's rate limit: HTTP {status} from {url}"),
            );
            failure.retry_after = retry_after;
            return Err(failure);
        }
        401 | 403 => {
            return Err(failed(
                FailureKind::Config,
                "auth",
                format!("the engine refused the key: HTTP {status} from {url}"),
            ))
        }
        500..=599 => {
            return Err(failed(
                FailureKind::Transport,
                "server_error",
                format!("the engine failed: HTTP {status} from {url}"),
            ))
        }
        _ => {
            return Err(failed(
                FailureKind::Config,
                "bad_request",
                format!("the engine refused the call: HTTP {status} from {url}: {text}"),
            ))
        }
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| {
        failed(
            FailureKind::Content,
            "no_answer",
            "the engine's answer was not JSON".to_owned(),
        )
    })?;
    let audio = value.get("audio").and_then(Value::as_str).ok_or_else(|| {
        failed(
            FailureKind::Content,
            "no_audio",
            "the answer has no audio".to_owned(),
        )
    })?;
    let bytes = hex_decode(audio)
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| {
            failed(
                FailureKind::Content,
                "bad_audio",
                "the audio is not hex bytes".to_owned(),
            )
        })?;
    let duration = value
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| {
            failed(
                FailureKind::Content,
                "bad_duration",
                "the duration is above 0".to_owned(),
            )
        })?;
    let format = match value.get("format").and_then(Value::as_str) {
        Some(format) if !format.trim().is_empty() => format.to_owned(),
        Some(_) => {
            return Err(failed(
                FailureKind::Content,
                "bad_format",
                "the format is a name".to_owned(),
            ))
        }
        None => fallback_format.to_owned(),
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
        "format": engine.capabilities.format,
    });
    let request = match r.maps(frame, Hook::Request, defaults, said) {
        Ok(value) => value,
        Err(failure) => return r.stopped(frame, said, failure),
    };
    let found = match call(r.ws, &engine, &request, &engine.capabilities.format) {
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
        Action::Jump => {
            r.keep(frame, Status::Rejected, &output, warnings)?;
            r.take_logs(frame, said);
            Ok(Tried::Done(Outcome::Fail(Failure::new(
                FailureKind::Config,
                "render.speak cannot jump",
                "render.speak has no jump table",
                frame.step,
                frame.attempt,
            ))))
        }
    }
}
