//! Origins: the engine, provider, voice-pack and sound-pack folders a
//! workspace's settings name.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use serde_json::Value;

use crate::settings::Settings;

/// One selected origin under `<origins>/<folder>/<name>/<manifest>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub name: String,
    pub dir: PathBuf,
    pub manifest: PathBuf,
}

/// The engine origin named by `models.engine`, if any.
pub fn engine(origins: &Path, settings: &Settings) -> Result<Option<Origin>> {
    single(
        origins,
        settings,
        "models.engine",
        "engines",
        "model.lua",
        "engine",
    )
}

/// The provider origin named by `models.llm`, if any.
pub fn provider(origins: &Path, settings: &Settings) -> Result<Option<Origin>> {
    single(
        origins,
        settings,
        "models.llm",
        "engines",
        "model.lua",
        "provider",
    )
}

/// The adapter origins: `language.adapter` when it names one, otherwise
/// `language.target`. A genre adapter such as `fantasy-isekai-en-US` can keep
/// the language tag `en-US` while adding its own prompt functions.
pub fn adapters(origins: &Path, settings: &Settings) -> Result<Vec<Origin>> {
    let explicit = names(settings, "language.adapter")?;
    let setting = if explicit.is_empty() {
        "language.target"
    } else {
        "language.adapter"
    };
    selected(
        origins,
        settings,
        &[setting],
        "adapters",
        "manifest.lua",
        "adapter",
    )
}

/// The voice-pack origins named by `casting.voice_packs`, in order.
pub fn voice_packs(origins: &Path, settings: &Settings) -> Result<Vec<Origin>> {
    selected(
        origins,
        settings,
        &["casting.voice_packs"],
        "voices",
        "manifest.lua",
        "voice pack",
    )
}

/// The sound-pack origins named by `sound.packs`, in order.
pub fn packs(origins: &Path, settings: &Settings) -> Result<Vec<Origin>> {
    selected(
        origins,
        settings,
        &["sound.packs"],
        "packs",
        "manifest.lua",
        "pack",
    )
}

fn single(
    origins: &Path,
    settings: &Settings,
    setting: &str,
    folder: &str,
    manifest_name: &str,
    kind: &str,
) -> Result<Option<Origin>> {
    let names = names(settings, setting)?;
    let Some(name) = names.first() else {
        return Ok(None);
    };
    if names.len() > 1 {
        bail!("the setting {setting} holds one name, not {}", names.len());
    }
    Ok(Some(find(origins, name, folder, manifest_name, kind)?))
}

fn find(
    origins: &Path,
    name: &str,
    folder: &str,
    manifest_name: &str,
    kind: &str,
) -> Result<Origin> {
    let dir = origins.join(folder).join(name);
    let manifest = dir.join(manifest_name);
    if !manifest.is_file() {
        bail!(
            "no {kind} manifest at {}, though a setting names {:?}",
            manifest.display(),
            name
        );
    }
    Ok(Origin {
        name: name.to_owned(),
        dir,
        manifest,
    })
}

fn selected(
    origins: &Path,
    settings: &Settings,
    setting_paths: &[&str],
    folder: &str,
    manifest_name: &str,
    kind: &str,
) -> Result<Vec<Origin>> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for setting in setting_paths {
        for name in names(settings, setting)? {
            if !seen.insert(name.clone()) {
                continue;
            }
            found.push(find(origins, &name, folder, manifest_name, kind)?);
        }
    }
    Ok(found)
}

fn names(settings: &Settings, path: &str) -> Result<Vec<String>> {
    let Some(value) = settings.get(path) else {
        return Ok(Vec::new());
    };
    let one = |value: &Value| match value {
        Value::String(name) if !name.is_empty() => Ok(name.clone()),
        Value::String(_) => Ok(String::new()),
        _ => bail!("the setting {path} holds a name, or a list of names"),
    };
    let found = match value {
        Value::Null => Vec::new(),
        Value::Array(list) => list.iter().map(one).collect::<Result<Vec<_>>>()?,
        single => vec![one(single)?],
    };
    Ok(found.into_iter().filter(|name| !name.is_empty()).collect())
}
