//! `render.lines`: one `TakeSpec` per line, with a title take first when it is
//! on (spec §4, §6, §10, §16).

use std::collections::{BTreeMap, HashMap};

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::contracts::{Cast, Line, Script, TakeSpec};
use crate::engine::voice_key;
use crate::functions::Pool;
use crate::ids::{ChapterId, LineId, Speaker, TakeId, Unit};
use crate::keys::{artifact_key, sha256, Hash32, Key};
use crate::runner::{Frame, Runner, SaidBy, Tried};
use crate::settings::Settings;
use crate::steps::{Hook, StepId};
use crate::workspace::Workspace;

/// One take `render.lines` expects for a chapter.
pub struct PlannedTake {
    pub unit: Unit,
    pub key: Key,
    pub value: Value,
}

fn salt_of(settings: &Settings, chapter: ChapterId, line: LineId) -> u32 {
    settings
        .get("takes.salts")
        .and_then(Value::as_object)
        .and_then(|salts| salts.get(&format!("{chapter}:{}", line.n)))
        .and_then(Value::as_u64)
        .map_or(0, |n| n.min(u32::MAX as u64) as u32)
}

fn slot_voice<'a>(cast: &'a Cast, profile: &str, n: u32) -> Option<&'a str> {
    cast.slots
        .iter()
        .find(|slot| slot.profile == profile && slot.n == n)
        .map(|slot| slot.voice.as_str())
}

fn role_voice<'a>(cast: &'a Cast, role: &str) -> Option<&'a str> {
    slot_voice(cast, role, 1)
}

fn voice_for(
    chapter: ChapterId,
    script: &Script,
    cast: &Cast,
    speaker: Speaker,
    ranks: &HashMap<(String, u32), usize>,
    mode: &str,
) -> Result<String, String> {
    match speaker {
        Speaker::Entity { id } => cast
            .entries
            .iter()
            .find(|entry| entry.entity == id)
            .map(|entry| entry.voice.clone())
            .ok_or_else(|| format!("no voice in the cast for speaker {id}")),
        Speaker::Narrator => role_voice(cast, "Narrator")
            .map(str::to_owned)
            .ok_or_else(|| "no voice in the cast for speaker Narrator".to_owned()),
        Speaker::System => role_voice(cast, "System")
            .map(str::to_owned)
            .ok_or_else(|| "no voice in the cast for speaker System".to_owned()),
        Speaker::Unnumbered { n } => Err(format!("speaker anonymous {n} is not numbered")),
        Speaker::Anonymous { chapter: c, n } => {
            if c != chapter {
                return Err(format!(
                    "anonymous speaker {c}:{n} is not in chapter {chapter}"
                ));
            }
            let profile = script
                .anonymous
                .iter()
                .find(|entry| entry.n == n)
                .map(|entry| entry.profile.clone())
                .ok_or_else(|| format!("no profile for anonymous speaker {chapter}:{n}"))?;
            if mode == "narrator" {
                return slot_voice(cast, "anonymous", 1)
                    .map(str::to_owned)
                    .ok_or_else(|| "no narrator voice for anonymous speakers".to_owned());
            }
            let count = cast
                .slots
                .iter()
                .filter(|slot| slot.profile == profile)
                .map(|slot| slot.n)
                .max()
                .unwrap_or(0);
            if count == 0 {
                return Err(format!(
                    "the cast has no slots for anonymous profile {profile:?}"
                ));
            }
            let rank = ranks.get(&(profile.clone(), n)).copied().unwrap_or(0);
            let slot_n = (rank % count as usize) as u32 + 1;
            slot_voice(cast, &profile, slot_n)
                .map(str::to_owned)
                .ok_or_else(|| {
                    format!("the cast has no slot {slot_n} for anonymous profile {profile:?}")
                })
        }
    }
}

/// The takes of a chapter, in order: the title when announced, then lines.
pub fn plan_takes(
    ws: &Workspace,
    pool: &Pool,
    chapter: ChapterId,
    script_key: Key,
    title: &str,
    input: &Value,
    implementation: Hash32,
) -> Result<Vec<PlannedTake>, String> {
    let script: Script = serde_json::from_value(
        input
            .get("Script")
            .cloned()
            .ok_or_else(|| "render.lines has no Script".to_owned())?,
    )
    .map_err(|e| format!("not a Script: {e}"))?;
    if script.chapter != chapter {
        return Err(format!(
            "Script names chapter {}, not {chapter}",
            script.chapter
        ));
    }
    let cast: Cast = serde_json::from_value(
        input
            .get("Cast")
            .cloned()
            .ok_or_else(|| "render.lines has no Cast".to_owned())?,
    )
    .map_err(|e| format!("not a Cast: {e}"))?;
    let engine_key = pool
        .engine_key()
        .ok_or_else(|| "render.lines needs an engine".to_owned())?;
    let settings = ws.settings();
    let mode = settings
        .get("casting.anonymous.mode")
        .and_then(Value::as_str)
        .unwrap_or("combo");
    let mut ranks: HashMap<(String, u32), usize> = HashMap::new();
    let mut next: BTreeMap<String, usize> = BTreeMap::new();
    for line in &script.lines {
        if let Speaker::Anonymous { chapter: c, n } = line.speaker {
            if c == chapter {
                if let Some(profile) = script
                    .anonymous
                    .iter()
                    .find(|entry| entry.n == n)
                    .map(|entry| entry.profile.clone())
                {
                    if let std::collections::hash_map::Entry::Vacant(e) =
                        ranks.entry((profile.clone(), n))
                    {
                        let at = next.entry(profile).or_default();
                        e.insert(*at);
                        *at += 1;
                    }
                }
            }
        }
    }
    let mut takes = Vec::new();
    let announce_title = settings
        .get("book.announce_title")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if announce_title {
        let voice = role_voice(&cast, "Narrator")
            .ok_or_else(|| "no voice in the cast for speaker Narrator".to_owned())?
            .to_owned();
        let spec = TakeSpec {
            id: TakeId::Title { chapter },
            speaker: Speaker::Narrator,
            voice: voice.clone(),
            text: title.to_owned(),
            tokens: Vec::new(),
            controls: json!({ "moods": [] }),
            salt: 0,
        };
        let title_key = Key::from(sha256(title.as_bytes()));
        let vkey = voice_key(&voice, &engine_key);
        let key = artifact_key(
            "TakeSpec",
            1,
            &[script_key, engine_key, vkey, title_key],
            implementation,
            Some(0),
        );
        let value = serde_json::to_value(&spec).map_err(|e| e.to_string())?;
        takes.push(PlannedTake {
            unit: take_unit(TakeId::Title { chapter }),
            key,
            value,
        });
    }
    for line in &script.lines {
        let voice = voice_for(chapter, &script, &cast, line.speaker, &ranks, mode)?;
        let salt = salt_of(settings, chapter, line.id);
        let spec = line_spec(chapter, line, &voice, salt);
        let vkey = voice_key(&voice, &engine_key);
        let key = artifact_key(
            "TakeSpec",
            1,
            &[script_key, engine_key, vkey],
            implementation,
            Some(salt),
        );
        let value = serde_json::to_value(&spec).map_err(|e| e.to_string())?;
        takes.push(PlannedTake {
            unit: take_unit(TakeId::Line {
                chapter,
                line: line.id,
            }),
            key,
            value,
        });
    }
    Ok(takes)
}

fn line_spec(chapter: ChapterId, line: &Line, voice: &str, salt: u32) -> TakeSpec {
    TakeSpec {
        id: TakeId::Line {
            chapter,
            line: line.id,
        },
        speaker: line.speaker,
        voice: voice.to_owned(),
        text: line.text.clone(),
        tokens: line.tokens.clone(),
        controls: json!({ "moods": line.mood }),
        salt,
    }
}

pub fn take_unit(id: TakeId) -> Unit {
    Unit::Take { id }
}

/// Whether one planned take has a current accepted `TakeSpec` under its key.
pub fn take_current(ws: &Workspace, take: &PlannedTake) -> bool {
    ws.ledger()
        .latest("TakeSpec", &take.unit, Some(StepId::RenderLines))
        .is_some_and(|record| record.key == take.key)
}

/// Whether every planned take has a current accepted `TakeSpec` under its key.
pub fn takes_current(ws: &Workspace, planned: &[PlannedTake]) -> bool {
    planned.iter().all(|take| take_current(ws, take))
}

/// The attempts already spent on the planned takes that are not current.
pub fn attempts_spent(ws: &Workspace, planned: &[PlannedTake]) -> u32 {
    planned
        .iter()
        .filter(|take| !take_current(ws, take))
        .map(|take| {
            ws.ledger()
                .attempts("TakeSpec", &take.unit, StepId::RenderLines, &take.key)
        })
        .max()
        .unwrap_or(0)
}

/// The lines of a chapter that have a current `TakeSpec`, in plan order.
pub fn known_takes(ws: &Workspace, chapter: ChapterId) -> Vec<TakeId> {
    let mut seen: Vec<TakeId> = Vec::new();
    for event in ws.ledger().events().iter().rev() {
        let crate::ledger::LogKind::Artifact { record } = &event.kind else {
            continue;
        };
        if record.status != crate::ledger::Status::Accepted
            || record.contract != "TakeSpec"
            || record.step != Some(StepId::RenderLines)
        {
            continue;
        }
        let Unit::Take {
            id: id @ (TakeId::Title { .. } | TakeId::Line { .. }),
        } = record.unit
        else {
            continue;
        };
        if id.chapter() != chapter || seen.contains(&id) {
            continue;
        }
        if ws.ledger().current("TakeSpec", &record.unit).is_some() {
            seen.push(id);
        }
    }
    seen.sort_by_key(|id| match id {
        TakeId::Title { .. } => (0u8, 0u32),
        TakeId::Line { line, .. } => (1u8, line.n),
        TakeId::Sound { cue, .. } => (2u8, *cue),
    });
    seen
}

/// `render.lines` runs take by take: `post`, the gate, shape and invariant,
/// and stores accepted specs on their take units under their own keys.
pub(super) fn render_step(
    r: &mut Runner<'_>,
    frame: &Frame<'_>,
    mapped: &Value,
    said: &SaidBy,
) -> Result<Tried> {
    let Unit::Chapter { id: chapter } = *frame.unit else {
        bail!("{} runs on a chapter", frame.step)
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
    let planned = match plan_takes(
        r.ws,
        r.pool,
        chapter,
        script_key,
        &title,
        mapped,
        implementation,
    ) {
        Ok(planned) => planned,
        Err(why) => {
            let failure = crate::failure::Failure::new(
                crate::failure::FailureKind::Permanent,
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
        .filter(|take| !take_current(r.ws, take))
        .collect();
    if pending.is_empty() {
        r.take_logs(frame, said);
        return Ok(Tried::Done(crate::runner::Outcome::Next));
    }
    let mut accepted: Vec<(Unit, Key, Value, Vec<Value>)> = Vec::new();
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
            crate::failure::Action::Next => match crate::contracts::shaped("TakeSpec", &output) {
                Ok(value) => {
                    {
                        let said = said.borrow();
                        warnings.extend(said.warnings[seen_warnings..].iter().cloned());
                        seen_warnings = said.warnings.len();
                    }
                    if let Err(why) = crate::invariants::check(
                        r.ws, frame.step, &take.unit, &value, r.pool, mapped,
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
            crate::failure::Action::Retry => {
                r.keep_at_key(
                    frame,
                    take.unit,
                    take.key,
                    crate::ledger::Status::Rejected,
                    &output,
                    warnings,
                )?;
                r.take_logs(frame, said);
                return Ok(Tried::Again(verdict.feedback));
            }
            crate::failure::Action::Jump => {
                return r.stopped(
                    frame,
                    said,
                    crate::failure::Failure::new(
                        crate::failure::FailureKind::Config,
                        "render.lines cannot jump",
                        "render.lines has no jump table",
                        frame.step,
                        frame.attempt,
                    ),
                );
            }
            crate::failure::Action::Exit => {
                r.keep_at_key(
                    frame,
                    take.unit,
                    take.key,
                    crate::ledger::Status::Rejected,
                    &output,
                    warnings,
                )?;
                r.take_logs(frame, said);
                return Ok(Tried::Done(crate::runner::Outcome::Fail(
                    crate::failure::Failure::new(
                        crate::failure::FailureKind::Permanent,
                        verdict.code.unwrap_or_default(),
                        verdict.why.unwrap_or_default(),
                        frame.step,
                        frame.attempt,
                    ),
                )));
            }
        }
    }
    r.take_logs(frame, said);
    for (unit, key, value, warnings) in accepted {
        r.keep_at_key(
            frame,
            unit,
            key,
            crate::ledger::Status::Accepted,
            &value,
            warnings,
        )?;
    }
    Ok(Tried::Done(crate::runner::Outcome::Next))
}
