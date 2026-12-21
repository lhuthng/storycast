//! Assembles a chapter's staged parts into its script (spec §4, §6, §22).

use std::collections::HashMap;

use serde_json::Value;

use crate::contracts::{Anonymous, PreparedPart, Script, SoundCues, StagedPart, Warning};
use crate::ids::{ChapterId, Speaker};
use std::collections::BTreeMap;

/// A warning record from the ledger as the Script shows it.
fn warning_of(value: &Value) -> Warning {
    let code = value
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or("warning")
        .to_owned();
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| value.get("why").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string());
    Warning { code, text }
}

/// Numbers a chapter's anonymous speakers in text order, joins its parts, and
/// carries the sound cues and warnings the chapter steps recorded.
pub fn assemble(
    chapter: ChapterId,
    input: &Value,
    warnings: &[Value],
    profiles: &BTreeMap<(u16, u32), String>,
) -> Result<Value, String> {
    let prepared: Vec<PreparedPart> =
        serde_json::from_value(input.get("PreparedPart").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("not a list of PreparedPart: {e}"))?;
    let staged: Vec<StagedPart> =
        serde_json::from_value(input.get("StagedPart").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("not a list of StagedPart: {e}"))?;
    let prepared_ids: Vec<_> = prepared.iter().map(|part| part.id).collect();
    let staged_ids: Vec<_> = staged.iter().map(|part| part.part).collect();
    if prepared_ids != staged_ids {
        return Err("the staged parts do not match the chapter's parts".to_owned());
    }
    let mut numbers: HashMap<(u16, u32), u32> = HashMap::new();
    let mut next = 1u32;
    let mut lines = Vec::new();
    let mut dropped = Vec::new();
    let mut anonymous: BTreeMap<u32, String> = BTreeMap::new();
    for part in &staged {
        for line in &part.lines {
            let mut line = line.clone();
            if let Speaker::Unnumbered { n } = line.speaker {
                let key = (part.part.index, n);
                let assigned = *numbers.entry(key).or_insert_with(|| {
                    let at = next;
                    next += 1;
                    if let Some(profile) = profiles.get(&key) {
                        anonymous.insert(at, profile.clone());
                    }
                    at
                });
                line.speaker = Speaker::Anonymous {
                    chapter,
                    n: assigned,
                };
            }
            lines.push(line);
        }
        dropped.extend(part.dropped.iter().cloned());
    }
    let anonymous: Vec<Anonymous> = anonymous
        .into_iter()
        .map(|(n, profile)| Anonymous { n, profile })
        .collect();
    let cues = match input.get("SoundCues") {
        None | Some(Value::Null) => Vec::new(),
        Some(value) => {
            let cues: SoundCues = serde_json::from_value(value.clone())
                .map_err(|e| format!("not a SoundCues: {e}"))?;
            if cues.chapter != chapter {
                return Err(format!(
                    "SoundCues names chapter {}, not {chapter}",
                    cues.chapter
                ));
            }
            cues.cues
        }
    };
    let script = Script {
        chapter,
        lines,
        cues,
        dropped,
        warnings: warnings.iter().map(warning_of).collect(),
        anonymous,
    };
    serde_json::to_value(script).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
