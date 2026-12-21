//! `merge.mix`: mixes one chapter's takes on its chapter unit, keeping the
//! `ChapterAudio` and the `CueSheet` under the same key (spec §4, §22).

use anyhow::{bail, Result};
use serde_json::Value;

use crate::failure::{Failure, FailureKind};
use crate::ids::Unit;
use crate::ledger::Status;
use crate::mix::{self, MixError, MixOutput};
use crate::runner::{Frame, Outcome, Runner, SaidBy, Tried};

pub(crate) fn render_step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    input: &Value,
    said: &SaidBy,
) -> Result<Tried> {
    let Unit::Chapter { .. } = *frame.unit else {
        bail!("merge.mix runs on a chapter");
    };
    let output = match mix::render(r.ws, input) {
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
    let checked = mix::check_audio(r.ws, &unit, &audio_value, input)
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
