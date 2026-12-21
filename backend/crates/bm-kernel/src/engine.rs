//! A TTS engine: its manifest, its voice registry and the tag matcher for
//! voices (spec §4, §10, §12).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

use crate::keys::{Key, KeyBuilder};
use crate::lua::Vm;
use crate::provider::{Auth, Endpoint, Runtime};
use crate::workspace::Workspace;

/// One voice of the engine's registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Voice {
    pub id: String,
    pub languages: Vec<String>,
    pub tags: Vec<String>,
    pub negative_tags: Vec<String>,
    pub clips: Vec<crate::keys::Hash32>,
}

/// The characters a second of a voice holds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rate {
    pub min: f64,
    pub max: f64,
}

impl Default for Rate {
    fn default() -> Rate {
        Rate {
            min: 1.0,
            max: 1000.0,
        }
    }
}

/// What the engine says it can do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineCapabilities {
    pub languages: Vec<String>,
    pub tokens: Vec<String>,
    pub moods: Value,
    pub seed: bool,
    pub format: String,
    pub chars_per_second: Rate,
}

/// One TTS engine, as its `model.lua` says.
#[derive(Debug, Clone, PartialEq)]
pub struct Engine {
    pub name: String,
    pub runtime: Runtime,
    pub endpoint: Option<Endpoint>,
    pub capabilities: EngineCapabilities,
    pub voices: Vec<Voice>,
    pub allow_private: bool,
    /// The manifest as JSON, for `ctx.model` in render steps.
    pub manifest: Value,
}

impl Engine {
    /// Whether the JSON of a `model.lua` is an engine, not an LLM provider.
    pub fn looks_like(json: &Value) -> bool {
        json.get("voices").is_some()
    }

    /// Reads an engine manifest and its voice files.
    pub fn load(json: Value, dir: &Path, vm: &Vm) -> Result<Engine> {
        let object = json
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("model.lua: the manifest returns a table"))?;
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .context("model.lua: the manifest names itself (`name`)")?
            .to_owned();
        let runtime: Runtime = serde_json::from_value(
            object
                .get("runtime")
                .cloned()
                .context("model.lua: an engine names its runtime")?,
        )
        .map_err(|e| anyhow::anyhow!("model.lua: runtime: {e}"))?;
        if runtime.kind != "http" {
            bail!("model.lua: this build talks to an engine over http");
        }
        if runtime.wire != "storycast-tts" {
            bail!(
                "model.lua: this build speaks storycast-tts, not {}",
                runtime.wire
            );
        }
        let endpoint = match object.get("endpoint") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                serde_json::from_value::<Endpoint>(value.clone())
                    .map_err(|e| anyhow::anyhow!("model.lua: endpoint: {e}"))?,
            ),
        };
        let capabilities = parse_capabilities(object.get("capabilities"))?;
        let files = match object.get("voices") {
            None => Vec::new(),
            Some(Value::Array(list)) => {
                let mut out = Vec::new();
                for item in list {
                    let path = item
                        .as_str()
                        .filter(|p| !p.is_empty() && crate::sounds::relative_path(p))
                        .ok_or_else(|| {
                            anyhow::anyhow!("model.lua: `voices` lists files inside the engine")
                        })?;
                    out.push(path.to_owned());
                }
                out
            }
            Some(_) => bail!("model.lua: `voices` is a list of Lua files"),
        };
        let mut voices = Vec::new();
        for file in files {
            let path = dir.join(&file);
            let source = std::fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            let at = path.display().to_string();
            let chunk = vm.load(&at, &source)?;
            let value = match vm.call(&chunk, vec![])? {
                Some(value) => value,
                None => bail!("{at}: a voice file returns its entries"),
            };
            let data = vm
                .from_lua(&value)
                .map_err(|e| anyhow::anyhow!("{at}: {e}"))?;
            let entries: Vec<Value> = match data {
                Value::Array(list) => list,
                value @ Value::Object(_) => vec![value],
                _ => bail!("{at}: a voice file returns a list of entries or one entry"),
            };
            for (index, entry) in entries.iter().enumerate() {
                voices.push(parse_voice(&at, index + 1, entry, &capabilities.languages)?);
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for voice in &voices {
            if !seen.insert(voice.id.clone()) {
                bail!("model.lua: voice {:?} is listed twice", voice.id);
            }
        }
        voices.sort_by(|a, b| a.id.cmp(&b.id));
        let allow_private = object
            .get("allow_private")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(Engine {
            name,
            runtime,
            endpoint,
            capabilities,
            voices,
            allow_private,
            manifest: json,
        })
    }

    /// The registry key: the manifest and every voice entry.
    pub fn key(&self) -> Key {
        let bytes = serde_json::to_vec(&json!({
            "manifest": self.manifest,
            "voices": self.voices,
        }))
        .unwrap_or_default();
        KeyBuilder::new()
            .text("EngineVoices")
            .field(&bytes)
            .finish()
    }

    pub fn voice(&self, id: &str) -> Option<&Voice> {
        self.voices.iter().find(|voice| voice.id == id)
    }

    /// The voices that speak `target`, sorted by id.
    pub fn eligible(&self, target: &str) -> Vec<&Voice> {
        self.voices
            .iter()
            .filter(|voice| speaks(voice, target))
            .collect()
    }

    /// The tag matcher for voices: negative tags drop, a positive wish needs
    /// at least one shared tag and the most overlap; no positive wish takes
    /// every eligible voice. Rolls by `seed` after sorting by id.
    pub fn pick<'a>(
        &'a self,
        target: &str,
        tags: &[String],
        avoid: &[String],
        seed: u64,
    ) -> Option<&'a Voice> {
        let base = self.eligible(target);
        if base.is_empty() {
            return None;
        }
        let mut found: Vec<&Voice> = Vec::new();
        if tags.is_empty() {
            found = base.clone();
        } else {
            let mut best = 0usize;
            for voice in &base {
                if voice.tags.iter().any(|tag| avoid.contains(tag)) {
                    continue;
                }
                if voice.negative_tags.iter().any(|tag| tags.contains(tag)) {
                    continue;
                }
                let shared = voice.tags.iter().filter(|tag| tags.contains(tag)).count();
                if shared == 0 {
                    continue;
                }
                if shared > best {
                    best = shared;
                    found.clear();
                }
                if shared == best {
                    found.push(voice);
                }
            }
        }
        if found.is_empty() {
            found = base;
        }
        Some(found[(seed % found.len() as u64) as usize])
    }

    /// The voices that fit an anonymous profile: they carry every `+` tag
    /// and none of the avoided tags.
    pub fn fits<'a>(&'a self, target: &str, profile: &str, avoid: &[String]) -> Vec<&'a Voice> {
        let required = profile_tags(profile);
        self.eligible(target)
            .into_iter()
            .filter(|voice| {
                required.iter().all(|tag| voice.tags.contains(tag))
                    && !voice.tags.iter().any(|tag| avoid.contains(tag))
                    && !voice.negative_tags.iter().any(|tag| required.contains(tag))
            })
            .collect()
    }
}

/// The tags a profile name stands for, `woman+young` -> woman, young.
pub fn profile_tags(profile: &str) -> Vec<String> {
    profile
        .split('+')
        .filter(|tag| !tag.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether a voice speaks a target language.
pub fn base_tag(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

pub(crate) fn speaks(voice: &Voice, target: &str) -> bool {
    if target.is_empty() {
        return true;
    }
    voice
        .languages
        .iter()
        .any(|language| language == target || base_tag(language) == base_tag(target))
}

fn parse_capabilities(value: Option<&Value>) -> Result<EngineCapabilities> {
    let object = match value {
        Some(Value::Object(object)) => object,
        None | Some(Value::Null) => {
            return Ok(EngineCapabilities {
                languages: Vec::new(),
                tokens: Vec::new(),
                moods: json!({}),
                seed: true,
                format: "wav".to_owned(),
                chars_per_second: Rate::default(),
            })
        }
        Some(_) => bail!("model.lua: `capabilities` is a table"),
    };
    let list = |key: &str| -> Result<Vec<String>> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(Vec::new()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_owned).ok_or_else(|| {
                        anyhow::anyhow!("model.lua: capabilities.{key} is a list of names")
                    })
                })
                .collect(),
            Some(_) => bail!("model.lua: capabilities.{key} is a list of names"),
        }
    };
    let languages = list("languages")?;
    let tokens = list("tokens")?;
    let moods = object.get("moods").cloned().unwrap_or_else(|| json!({}));
    let seed = object.get("seed").and_then(Value::as_bool).unwrap_or(true);
    let format = match object.get("format") {
        None | Some(Value::Null) => "wav".to_owned(),
        Some(Value::String(name)) if !name.trim().is_empty() => name.clone(),
        Some(_) => bail!("model.lua: capabilities.format is a name"),
    };
    let rate = match object.get("chars_per_second") {
        None | Some(Value::Null) => Rate::default(),
        Some(value) => {
            let rate: Rate = serde_json::from_value(value.clone())
                .map_err(|e| anyhow::anyhow!("model.lua: capabilities.chars_per_second: {e}"))?;
            if !(rate.min.is_finite()
                && rate.max.is_finite()
                && rate.min > 0.0
                && rate.max >= rate.min)
            {
                bail!("model.lua: capabilities.chars_per_second needs 0 < min <= max");
            }
            rate
        }
    };
    Ok(EngineCapabilities {
        languages,
        tokens,
        moods,
        seed,
        format,
        chars_per_second: rate,
    })
}

fn parse_voice(
    at: &str,
    index: usize,
    value: &Value,
    engine_languages: &[String],
) -> Result<Voice> {
    let fail = |why: &str| anyhow::anyhow!("{at}: entry {index}: {why}");
    let object = value.as_object().ok_or_else(|| fail("not a table"))?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| fail("`id` is a non-empty string"))?
        .to_owned();
    let tags = tag_list(object.get("tags")).map_err(|e| fail(&e))?;
    let negative_tags = tag_list(object.get("negative_tags")).map_err(|e| fail(&e))?;
    let languages = match object.get("languages") {
        None | Some(Value::Null) => engine_languages.to_vec(),
        Some(_) => tag_list(object.get("languages")).map_err(|e| fail(&e))?,
    };
    let clips = object
        .get("clips")
        .and_then(Value::as_array)
        .filter(|clips| !clips.is_empty())
        .ok_or_else(|| fail("`clips` is a non-empty list"))?;
    let mut hashes = Vec::new();
    for (k, clip) in clips.iter().enumerate() {
        let hash = clip
            .get("hash")
            .and_then(Value::as_str)
            .ok_or_else(|| fail(&format!("clip {} has a 64-hex `hash`", k + 1)))?
            .parse::<crate::keys::Hash32>()
            .map_err(|e| fail(&format!("clip {}: {e}", k + 1)))?;
        hashes.push(hash);
    }
    Ok(Voice {
        id,
        languages,
        tags,
        negative_tags,
        clips: hashes,
    })
}

fn tag_list(value: Option<&Value>) -> Result<Vec<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str() {
                    Some(tag) if !tag.trim().is_empty() => out.push(tag.to_owned()),
                    _ => return Err("a list of tag names".to_owned()),
                }
            }
            Ok(out)
        }
        Some(_) => Err("a list of tag names".to_owned()),
    }
}

/// The tag matcher's seed: FNV-1a over the speaker key.
pub fn seed(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The key naming one voice of the given engine.
pub fn voice_key(id: &str, engine: &Key) -> Key {
    KeyBuilder::new()
        .text("Voice")
        .text(id)
        .field(engine.as_bytes())
        .finish()
}

/// Auth helper: the secret a name holds, for a request.
pub fn secret(ws: &Workspace, auth: Option<&Auth>) -> Option<String> {
    auth.and_then(|auth| ws.secrets().get(&auth.secret))
}

#[cfg(test)]
mod tests;
