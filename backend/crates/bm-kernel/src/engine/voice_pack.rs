//! Voice packs: a model-neutral origin of voices with clips or a prompt.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{tag_list, Clip, Material, Voice};
use crate::keys::Hash32;
use crate::lua::Vm;
use crate::settings::Settings;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceClipListing {
    pub hash: String,
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceListing {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub pack: String,
    pub languages: Vec<String>,
    pub tags: Vec<String>,
    pub clips: Vec<VoiceClipListing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// The configured voice packs' voices with their metadata, without starting
/// the engine driver.
pub fn catalog(origins: &Path, settings: &Settings) -> Result<Vec<VoiceListing>> {
    let mut out = Vec::new();
    for pack in crate::origins::voice_packs(origins, settings)? {
        let vm = Vm::new(crate::lua::Limits::default())?;
        crate::host::globals(&vm)?;
        for (voice, raw) in parse(&pack.manifest, &vm)? {
            let (clips, prompt) = match raw {
                RawVoice::Clips(clips) => (
                    clips
                        .into_iter()
                        .map(|clip| VoiceClipListing {
                            hash: clip.hash.to_string(),
                            format: clip.format,
                            text: clip.text,
                        })
                        .collect(),
                    None,
                ),
                RawVoice::Prompt(text) => (Vec::new(), Some(text)),
            };
            out.push(VoiceListing {
                id: voice.id,
                name: voice.name,
                pack: pack.name.clone(),
                languages: voice.languages,
                tags: voice.tags,
                clips,
                prompt,
            });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// Reads one voice pack's `manifest.lua` and its clip files.
pub(crate) fn load(dir: &Path, manifest: &Path, vm: &Vm) -> Result<Vec<(Voice, Material)>> {
    let mut out = Vec::new();
    for (voice, raw) in parse(manifest, vm)? {
        let material = match raw {
            RawVoice::Clips(clips) => {
                let mut items = Vec::with_capacity(clips.len());
                for clip in clips {
                    let path = dir.join("clips").join(clip.hash.to_string());
                    let bytes = std::fs::read(&path)
                        .with_context(|| format!("reading {}", path.display()))?;
                    items.push((clip, bytes));
                }
                Material::Clips(items)
            }
            RawVoice::Prompt(text) => Material::Prompt(text),
        };
        out.push((voice, material));
    }
    Ok(out)
}

enum RawVoice {
    Clips(Vec<Clip>),
    Prompt(String),
}

fn parse(manifest: &Path, vm: &Vm) -> Result<Vec<(Voice, RawVoice)>> {
    let at = manifest.display().to_string();
    let source = std::fs::read_to_string(manifest).with_context(|| format!("reading {at}"))?;
    let chunk = vm.load(&at, &source)?;
    let Some(value) = vm.call(&chunk, vec![])? else {
        bail!("{at}: the manifest returns a table");
    };
    let json = vm.from_lua(&value).map_err(|e| anyhow!("{at}: {e}"))?;
    let object = json
        .as_object()
        .ok_or_else(|| anyhow!("{at}: the manifest returns a table"))?;
    if object
        .get("name")
        .and_then(Value::as_str)
        .is_none_or(|name| name.is_empty())
    {
        bail!("{at}: the manifest names itself (`name`)");
    }
    let language = object
        .get("language")
        .and_then(Value::as_str)
        .filter(|language| !language.is_empty())
        .ok_or_else(|| anyhow!("{at}: the manifest names its `language`"))?
        .to_owned();
    let list = object
        .get("voices")
        .and_then(Value::as_array)
        .filter(|voices| !voices.is_empty())
        .ok_or_else(|| anyhow!("{at}: `voices` is a non-empty list"))?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(list.len());
    for (index, item) in list.iter().enumerate() {
        let fail = |why: &str| anyhow!("{at}: voice {}: {why}", index + 1);
        let voice = item.as_object().ok_or_else(|| fail("not a table"))?;
        let id = voice
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| fail("`id` is a non-empty string"))?
            .to_owned();
        if !seen.insert(id.clone()) {
            bail!("{at}: voice {id:?} is listed twice");
        }
        let tags = tag_list(voice.get("tags")).map_err(|e| fail(&e))?;
        let clips = voice.get("clips").filter(|value| !value.is_null());
        let prompt = voice.get("prompt").filter(|value| !value.is_null());
        let material = match (clips, prompt) {
            (Some(_), Some(_)) => return Err(fail("has both `clips` and `prompt`")),
            (None, None) => return Err(fail("has `clips` or `prompt`")),
            (Some(clips), None) => RawVoice::Clips(parse_clips(&at, index + 1, clips)?),
            (None, Some(prompt)) => {
                let text = prompt
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
                    .ok_or_else(|| fail("`prompt` is a non-empty string"))?;
                RawVoice::Prompt(text.to_owned())
            }
        };
        out.push((
            Voice {
                id,
                name: None,
                languages: vec![language.clone()],
                tags,
            },
            material,
        ));
    }
    Ok(out)
}

fn parse_clips(at: &str, index: usize, value: &Value) -> Result<Vec<Clip>> {
    let fail = |why: String| anyhow!("{at}: voice {index}: {why}");
    let list = value
        .as_array()
        .filter(|clips| !clips.is_empty())
        .ok_or_else(|| fail("`clips` is a non-empty list".to_owned()))?;
    let mut out = Vec::with_capacity(list.len());
    for (k, item) in list.iter().enumerate() {
        let clip = item
            .as_object()
            .ok_or_else(|| fail(format!("clip {} is not a table", k + 1)))?;
        let hash = clip
            .get("hash")
            .and_then(Value::as_str)
            .ok_or_else(|| fail(format!("clip {} has a 64-hex `hash`", k + 1)))?
            .parse::<Hash32>()
            .map_err(|e| fail(format!("clip {}: {e}", k + 1)))?;
        let format = clip
            .get("format")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| fail(format!("clip {} has a `format`", k + 1)))?
            .to_owned();
        let text = match clip.get("text") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
            Some(_) => return Err(fail(format!("clip {} `text` is a string", k + 1))),
        };
        out.push(Clip { hash, format, text });
    }
    Ok(out)
}
