//! Chain helper functions for origins, settings, and package picks.

use super::*;

pub(super) fn read_manifest_table(path: &Path, vm: &Vm) -> Result<Value> {
    let at = path.display().to_string();
    let source = std::fs::read_to_string(path).with_context(|| format!("reading {at}"))?;
    let chunk = vm.load(&at, &source)?;
    let Some(value) = vm.call(&chunk, vec![])? else {
        bail!("{at}: the manifest returns a table");
    };
    let json = vm
        .object_from_lua(&value)
        .map_err(|e| anyhow!("{at}: {e}"))?;
    if !json.is_object() {
        bail!("{at}: the manifest returns a table");
    }
    Ok(json)
}

pub(super) fn load_sound_entries(path: &Path, vm: &Vm) -> Result<Vec<crate::sounds::SoundEntry>> {
    let at = path.display().to_string();
    let source = std::fs::read_to_string(path).with_context(|| format!("reading {at}"))?;
    let chunk = vm.load(&at, &source)?;
    let Some(value) = vm.call(&chunk, vec![])? else {
        bail!("{at}: sounds.lua returns a list of entries");
    };
    let json = vm.from_lua(&value).map_err(|e| anyhow!("{at}: {e}"))?;
    let list = json
        .as_array()
        .ok_or_else(|| anyhow!("{at}: sounds.lua returns a list of entries"))?;
    let mut entries = Vec::with_capacity(list.len());
    let mut seen = std::collections::BTreeSet::new();
    for (index, item) in list.iter().enumerate() {
        let entry =
            crate::sounds::parse_entry(index + 1, item).map_err(|e| anyhow!("{at}: {e}"))?;
        if !seen.insert(entry.id.clone()) {
            bail!("{at}: entry {}: id {:?} is repeated", index + 1, entry.id);
        }
        entries.push(entry);
    }
    Ok(entries)
}

pub(super) fn default_origins(library: &Library, workspace_dir: &Path) -> PathBuf {
    let mut at = workspace_dir;
    while let Some(parent) = at.parent() {
        if at.file_name().and_then(|name| name.to_str()) == Some("workspaces") {
            return parent.join("origins");
        }
        at = parent;
    }
    library
        .root()
        .parent()
        .map(|root| root.join("origins"))
        .unwrap_or_else(|| library.root().join("origins"))
}

pub(super) fn workspace_settings(workspace_dir: &Path) -> Result<crate::settings::Settings> {
    let path = workspace_dir.join("settings.json");
    match std::fs::read(&path) {
        Ok(bytes) => {
            let value = serde_json::from_slice(&bytes)
                .with_context(|| format!("reading {}", path.display()))?;
            crate::settings::Settings::from_json(value)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(crate::settings::Settings::defaults())
        }
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// The recipe's packages, in the order they run: order key, then list position.
pub(super) fn picks(library: &Library, recipe: &Value) -> Result<Vec<(i64, i64, LoadedPackage)>> {
    let entries = match recipe {
        Value::Null => return Ok(Vec::new()),
        Value::Array(entries) => entries,
        _ => bail!("settings.scripts is a list of packages"),
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut picked = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let position = index as i64 + 1;
        let (name, version, order) = match entry {
            Value::String(name) => (name.clone(), None, None),
            Value::Object(map) => {
                let name = map
                    .get("package")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .with_context(|| {
                        format!("settings.scripts[{index}]: each entry names a `package`")
                    })?
                    .to_owned();
                let version = match map.get("version") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(version)) if !version.is_empty() => Some(version.clone()),
                    Some(_) => bail!("settings.scripts[{index}]: `version` is a name"),
                };
                let order = match map.get("order") {
                    None | Some(Value::Null) => None,
                    Some(value) => Some(value.as_i64().with_context(|| {
                        format!("settings.scripts[{index}]: `order` is a whole number")
                    })?),
                };
                for key in map.keys() {
                    if !matches!(key.as_str(), "package" | "version" | "order") {
                        bail!("settings.scripts[{index}]: unknown field {key:?}");
                    }
                }
                (name, version, order)
            }
            _ => bail!("settings.scripts[{index}]: each entry is a package name or a table"),
        };
        if !seen.insert(name.clone()) {
            bail!("settings.scripts: package {name:?} is selected twice");
        }
        let package = library.load(&name, version.as_deref())?;
        picked.push((order.unwrap_or(position), position, package));
    }
    picked.sort_by_key(|(order, position, _)| (*order, *position));
    Ok(picked)
}

pub(super) fn strings(moves: &Map<String, Value>, key: &str) -> Result<Vec<String>> {
    match moves.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) => list
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .with_context(|| format!("`{key}` is a list of names"))
            })
            .collect(),
        Some(_) => bail!("`{key}` is a list of names"),
    }
}

pub(super) fn tables<'a>(moves: &'a Map<String, Value>, key: &str) -> Result<Vec<&'a Map<String, Value>>> {
    match moves.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) => list
            .iter()
            .map(|value| {
                value
                    .as_object()
                    .with_context(|| format!("`{key}` is a list of tables"))
            })
            .collect(),
        Some(_) => bail!("`{key}` is a list of tables"),
    }
}

pub(super) fn member(m: &Map<String, Value>, key: &str) -> Result<String> {
    m.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .with_context(|| format!("each move has a `{key}`"))
}

