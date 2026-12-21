//! Where functions come from: the origins in chain order, and which ones a
//! workspace uses (spec §3, §20).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

use crate::settings::Settings;

/// Who ships a function. The order is the chain order and the override order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    Core,
    Crawler,
    Adapter,
    Pack,
    Model,
    Workspace,
}

impl OriginKind {
    /// The first part of every function id of this kind of origin.
    pub fn id_prefix(self) -> &'static str {
        match self {
            OriginKind::Core => "core",
            OriginKind::Crawler => "crawler",
            OriginKind::Adapter => "adapter",
            OriginKind::Pack => "pack",
            OriginKind::Model => "model",
            OriginKind::Workspace => "workspace",
        }
    }
}

/// One origin: its folder and the file that lists what it attaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub kind: OriginKind,
    pub name: String,
    pub dir: PathBuf,
    pub manifest: PathBuf,
}

/// The origins a workspace uses, in chain order: core, then the crawler, the
/// adapter, the packs and the engine its settings name, then its own functions.
pub fn select(
    root: &Path,
    workspace: &Path,
    name: &str,
    settings: &Settings,
) -> Result<Vec<Origin>> {
    let mut origins = vec![Origin {
        kind: OriginKind::Core,
        name: "core".to_owned(),
        dir: root.join("core"),
        manifest: root.join("core").join("manifest.lua"),
    }];
    for (kind, folder, setting_names, manifest) in [
        (
            OriginKind::Crawler,
            "crawlers",
            &["crawl.crawler"][..],
            "manifest.lua",
        ),
        (
            OriginKind::Adapter,
            "adapters",
            &["language.target"][..],
            "manifest.lua",
        ),
        (
            OriginKind::Pack,
            "packs",
            &["casting.voice_packs"][..],
            "manifest.lua",
        ),
        (
            OriginKind::Model,
            "engines",
            &["models.engine", "models.llm"][..],
            "model.lua",
        ),
    ] {
        let mut seen = std::collections::BTreeSet::new();
        for setting in setting_names {
            for named in names(settings, setting)? {
                if !seen.insert(named.clone()) {
                    continue;
                }
                origins.push(Origin {
                    kind,
                    name: named.clone(),
                    dir: root.join(folder).join(&named),
                    manifest: root.join(folder).join(&named).join(manifest),
                });
            }
        }
    }
    origins.push(Origin {
        kind: OriginKind::Workspace,
        name: name.to_owned(),
        dir: workspace.to_path_buf(),
        manifest: workspace.join("functions").join("manifest.lua"),
    });
    for origin in &origins {
        // A workspace without a manifest ships no functions of its own.
        if origin.kind == OriginKind::Workspace || origin.manifest.is_file() {
            continue;
        }
        match origin.kind {
            OriginKind::Core => bail!("no core manifest at {}", origin.manifest.display()),
            _ => bail!(
                "no {} manifest at {}, though a setting names {:?}",
                origin.kind.id_prefix(),
                origin.manifest.display(),
                origin.name
            ),
        }
    }
    Ok(origins)
}

/// The names a setting holds: one name, or a list of them.
fn names(settings: &Settings, path: &str) -> Result<Vec<String>> {
    let Some(value) = settings.get(path) else {
        return Ok(Vec::new());
    };
    let one = |v: &Value| match v {
        Value::String(s) if !s.is_empty() => Ok(s.clone()),
        Value::String(_) => Ok(String::new()),
        _ => bail!("the setting {path} holds a name, or a list of names"),
    };
    let found = match value {
        Value::Null => Vec::new(),
        Value::Array(list) => list.iter().map(one).collect::<Result<_>>()?,
        single => vec![one(single)?],
    };
    Ok(found.into_iter().filter(|n| !n.is_empty()).collect())
}

#[cfg(test)]
mod tests;
