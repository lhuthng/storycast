//! The engine and ledger data that `render.cast` reads beside its inputs.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::chain::Chain;
use crate::contracts::Cast;
use crate::ids::Unit;
use crate::workspace::Workspace;

/// The old cast, the engine's voices, target, profiles and casting settings.
pub(super) fn context(ws: &Workspace, chain: &Chain, input: &Value) -> Result<Value> {
    let engine = chain
        .engine()
        .ok_or_else(|| anyhow!("render.cast needs an engine"))?;
    let old: Cast = match ws.ledger().current("Cast", &Unit::Book) {
        Some(record) => ws.store().get_json(&record.hash)?,
        None => Cast::empty(),
    };
    let target = input
        .get("language")
        .and_then(|value| value.get("target"))
        .and_then(Value::as_str)
        .or_else(|| ws.settings().get("language.target").and_then(Value::as_str))
        .unwrap_or("");
    let casting = input.get("casting").cloned().unwrap_or_else(|| json!({}));
    let announce_title = input
        .get("book")
        .and_then(|value| value.get("announce_title"))
        .and_then(Value::as_bool)
        .or_else(|| {
            ws.settings()
                .get("book.announce_title")
                .and_then(Value::as_bool)
        })
        .unwrap_or(true);
    Ok(json!({
        "engine": { "name": engine.name, "voices": engine.voices },
        "old": old,
        "target": target,
        "profiles": chain.profiles(),
        "casting": casting,
        "announce_title": announce_title,
    }))
}

#[cfg(test)]
mod tests;
