//! The script library: flat packages on disk, their content hash, and the index.
//!
//! A package lives at `<library>/scripts/<name>/<version>/` and holds
//! `functions/` (scripts and helpers) and `data/`.

mod index;
pub(crate) mod load;

pub use index::Index;
pub use load::LoadedPackage;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use crate::keys::{sha256, Hash32, KeyBuilder};
use crate::steps::{Hook, StepId};
use crate::tokens;

/// What an index and a recipe list know about a script without running it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptInfo {
    pub stem: String,
    pub file: String,
    pub point: String,
    pub step: StepId,
    pub hooks: Vec<Hook>,
    pub summary: String,
    pub tags: Vec<String>,
}

/// One script package version, scanned and hashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
    pub hash: Hash32,
    pub tags: Vec<String>,
    pub scripts: Vec<ScriptInfo>,
}

/// The library root: `scripts/`, `audio/`, `engines/`, `voices/`, `presets/`.
#[derive(Debug, Clone)]
pub struct Library {
    root: PathBuf,
}

impl Library {
    pub fn open(root: &Path) -> Library {
        Library {
            root: root.to_path_buf(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Every script package version under `<library>/scripts/`, by name and version.
    pub fn packages(&self) -> Result<Vec<Package>> {
        let dir = self.root.join("scripts");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
        };
        let mut packages = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            check_name(&name, "package name")?;
            let versions = version_dirs(&entry.path())?;
            for version in versions {
                packages.push(scan_package(&name, &version, &entry.path().join(&version))?);
            }
        }
        packages.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
        Ok(packages)
    }

    /// The library index, built from what is on disk now.
    pub fn index(&self) -> Result<Index> {
        Ok(index::build(&self.packages()?))
    }

    /// Writes `<library>/index.json` and returns the index it wrote.
    pub fn write_index(&self) -> Result<Index> {
        let index = self.index()?;
        let text = serde_json::to_string_pretty(&index)?;
        fs::create_dir_all(&self.root)?;
        fs::write(self.root.join("index.json"), format!("{text}\n"))?;
        Ok(index)
    }

    /// Loads one script package with its functions and its VM.
    pub fn load(&self, name: &str, version: Option<&str>) -> Result<LoadedPackage> {
        check_name(name, "package name")?;
        let dir = self.root.join("scripts").join(name);
        let versions = version_dirs(&dir)?;
        if versions.is_empty() {
            bail!(
                "no script package {name:?} in the library at {}",
                self.root.display()
            );
        }
        let version = match version {
            Some(want) => {
                if !versions.contains(&want.to_owned()) {
                    bail!(
                        "script package {name:?} has no version {want:?}: it has {}",
                        versions.join(", ")
                    );
                }
                want.to_owned()
            }
            None if versions.len() == 1 => versions[0].clone(),
            None => bail!(
                "script package {name:?} has versions {}; name one in the recipe",
                versions.join(", ")
            ),
        };
        let at = dir.join(&version);
        let hash = package_hash(name, &version, &at)?;
        load::load_package(name, Some(&version), &at, Some(hash))
    }
}

/// The content hash of a package: its files, with script metadata left out.
pub(crate) fn package_hash(name: &str, version: &str, dir: &Path) -> Result<Hash32> {
    let files = files_under(dir, "")?;
    let mut builder = KeyBuilder::new()
        .text("ScriptPackage")
        .text(name)
        .text(version);
    for file in files {
        let path = dir.join(&file);
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        let hash = if file.starts_with("functions/") && file.ends_with(".lua") {
            let source = std::str::from_utf8(&bytes)
                .with_context(|| format!("reading {}", path.display()))?;
            tokens::hash_stripped(source, &["summary", "tags"])
                .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?
        } else {
            sha256(&bytes)
        };
        builder = builder.text(&file).field(hash.as_bytes());
    }
    Ok(Hash32::from(builder.finish()))
}

fn scan_package(name: &str, version: &str, dir: &Path) -> Result<Package> {
    let loaded = load::load_package(name, Some(version), dir, None)
        .with_context(|| format!("{name} {version}"))?;
    let hash = package_hash(name, version, dir)?;
    let scripts: Vec<ScriptInfo> = loaded
        .scripts
        .iter()
        .map(|s| ScriptInfo {
            stem: s.stem.clone(),
            file: s.file.clone(),
            point: s.point.clone(),
            step: s.step,
            hooks: s.hooks.clone(),
            summary: s.summary.clone(),
            tags: s.tags.clone(),
        })
        .collect();
    let mut tags: Vec<String> = scripts.iter().flat_map(|s| s.tags.clone()).collect();
    tags.sort();
    tags.dedup();
    Ok(Package {
        name: name.to_owned(),
        version: version.to_owned(),
        dir: dir.to_path_buf(),
        hash,
        tags,
        scripts,
    })
}

/// Every direct subfolder name, sorted.
fn version_dirs(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("listing {}", dir.display())),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            check_name(&name, "version")?;
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

fn check_name(name: &str, what: &str) -> Result<()> {
    let ok = !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        bail!("{name:?} is not a {what}: use letters, digits, '-', '_' and '.'")
    }
}

/// Every regular file under `dir`, as paths from it with `/`, sorted.
fn files_under(dir: &Path, prefix: &str) -> Result<Vec<String>> {
    let mut entries = fs::read_dir(dir)
        .with_context(|| format!("listing {}", dir.display()))?
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    let mut out = Vec::new();
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let rel = format!("{prefix}{name}");
        if entry.file_type()?.is_dir() {
            out.extend(files_under(&entry.path(), &format!("{rel}/"))?);
        } else if entry.file_type()?.is_file() {
            out.push(rel);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
