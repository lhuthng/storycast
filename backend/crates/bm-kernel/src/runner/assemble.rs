//! Assembles a chapter's staged parts into its script (spec §4, §6, §22).

use std::collections::HashMap;

use serde_json::Value;

use crate::contracts::{PreparedPart, Script, StagedPart};
use crate::ids::{ChapterId, Speaker};

/// Numbers a chapter's anonymous speakers in text order and joins its parts.
pub fn assemble(chapter: ChapterId, input: &Value) -> Result<Value, String> {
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
    for part in &staged {
        for line in &part.lines {
            let mut line = line.clone();
            if let Speaker::Unnumbered { n } = line.speaker {
                let assigned = *numbers.entry((part.part.index, n)).or_insert_with(|| {
                    let at = next;
                    next += 1;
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
    let script = Script {
        chapter,
        lines,
        cues: Vec::new(),
        dropped,
        warnings: Vec::new(),
    };
    serde_json::to_value(script).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
