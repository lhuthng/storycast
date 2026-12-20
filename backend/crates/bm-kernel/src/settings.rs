//! Workspace settings: one JSON object, read and written through one interface (spec §11).

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

/// A workspace's settings. Unknown keys are kept, never dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings(Value);

impl Settings {
    /// Every section of spec §11 with its default values.
    pub fn defaults() -> Settings {
        Settings(json!({
            "book": {
                "title": "",
                "structure_edits": [],
                "output_template": "{book}/{volume}/{ordinal} - {title}",
                "announce_title": true
            },
            "language": { "source": "auto", "target": "" },
            "models": { "engine": "", "llm": "" },
            "context": { "window": "auto", "reserve_out": "auto", "reserve_reasoning": "auto" },
            "digest": { "part_chars": "auto", "progress_chapters": 10 },
            "crawl": { "crawler": "", "site": "", "params": {} },
            "casting": {
                "voice_packs": [],
                "policy": {},
                "anonymous": { "mode": "combo", "voices_per_profile": 2, "back_render": false }
            },
            "takes": { "salts": {}, "pinned": {} },
            "sound": { "negative_tags": [], "variety_window": 3 },
            "features": { "sound": true, "judge": false },
            "budget": {
                "asks": [
                    { "step": "digest.translate", "asks": 2 },
                    { "step": "digest.repair", "asks": 3 },
                    { "step": "digest.judge", "asks": 1 },
                    { "step": "digest.bible", "asks": 2 },
                    { "step": "digest.attribution", "asks": 2 },
                    { "step": "digest.staging", "asks": 2 },
                    { "step": "digest.sound", "asks": 5 },
                    { "step": "render.speak", "asks": 2 }
                ],
                "cost_cap_per_chapter": null,
                "cost_cap_per_book": null
            },
            "storage": { "take_tier": "wav", "worker_cache_gb": null },
            "mix": { "levels": {}, "pauses": {}, "loudness": -16 },
            "range": { "first": null, "last": null },
            "bindings": {}
        }))
    }

    /// Settings from a JSON value, which must be an object.
    pub fn from_json(value: Value) -> Result<Settings> {
        if !value.is_object() {
            bail!("settings must be a JSON object");
        }
        Ok(Settings(value))
    }

    pub fn to_json(&self) -> Value {
        self.0.clone()
    }

    /// The value at a dotted path such as `digest.part_chars`; `None` when
    /// a step of the path is missing or is not an object.
    pub fn get(&self, path: &str) -> Option<&Value> {
        path.split('.')
            .try_fold(&self.0, |value, step| value.get(step))
    }

    /// Sets the value at a dotted path, creating the objects on the way.
    /// Returns whether anything changed.
    pub fn set(&mut self, path: &str, value: Value) -> Result<bool> {
        let steps: Vec<&str> = path.split('.').collect();
        if steps.iter().any(|step| step.is_empty()) {
            bail!("an empty step in the settings path {path:?}");
        }
        let (last, parents) = steps
            .split_last()
            .context("a settings path has at least one step")?;
        let not_an_object =
            || format!("the settings path {path:?} runs through a value that is not an object");
        let mut at = &mut self.0;
        for step in parents {
            let slot = at.as_object_mut().with_context(not_an_object)?;
            at = slot
                .entry((*step).to_owned())
                .or_insert_with(|| Value::Object(Default::default()));
        }
        let slot = at.as_object_mut().with_context(not_an_object)?;
        if slot.get(*last) == Some(&value) {
            return Ok(false);
        }
        slot.insert((*last).to_owned(), value);
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
