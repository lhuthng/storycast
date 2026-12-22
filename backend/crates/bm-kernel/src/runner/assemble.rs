//! The ledger data that `digest.assemble` reads beside its inputs (spec §4, §22).

use serde_json::{json, Value};

use crate::contracts::{Attribution, StagedPart, Warning};
use crate::ids::Unit;
use crate::workspace::Workspace;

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

/// The anonymous speaker profiles and sound-cue warnings the assemble program
/// needs from the ledger.
pub(super) fn context(ws: &Workspace, unit: &Unit, input: &Value) -> anyhow::Result<Value> {
    let warnings = if input.get("SoundCues").is_some() {
        ws.ledger()
            .current("SoundCues", unit)
            .map_or_else(Vec::new, |record| {
                record.warnings.iter().map(warning_of).collect()
            })
    } else {
        Vec::new()
    };
    let warnings: Vec<Value> = warnings
        .into_iter()
        .map(|warning| json!({ "code": warning.code, "text": warning.text }))
        .collect();
    let staged: Vec<StagedPart> = input
        .get("StagedPart")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or_default();
    let mut profiles = Vec::new();
    for part in &staged {
        let part_unit = Unit::Part { id: part.part };
        let Some(record) = ws.ledger().current("Attribution", &part_unit) else {
            continue;
        };
        let attribution: Attribution = ws.store().get_json(&record.hash)?;
        for entry in &attribution.anonymous {
            profiles.push(json!({
                "part": part.part.to_string(),
                "n": entry.n,
                "profile": entry.profile,
            }));
        }
    }
    Ok(json!({ "profiles": profiles, "warnings": warnings }))
}

#[cfg(test)]
mod tests;
