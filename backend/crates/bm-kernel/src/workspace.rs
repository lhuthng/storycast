//! A workspace: one book's directory, its settings, its record and its store.

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

use crate::book::Book;
use crate::contracts::Contract;
use crate::ids::{ChapterId, Unit};
use crate::keys::{artifact_key, sha256};
use crate::ledger::{ArtifactRecord, Ledger, LogKind, Status};
use crate::ops::{Op, OpClass, Target};
use crate::secrets::Secrets;
use crate::settings::Settings;
use crate::steps::StepId;
use crate::store::{BlobKind, Store};

mod reset;

pub use reset::{reset, ResetOptions, ResetSummary};

impl Workspace {
    /// Every workspace under a root directory, by name.
    pub fn list(root: &Path) -> Result<Vec<String>> {
        let Ok(entries) = fs::read_dir(root.join("workspaces")) else {
            return Ok(Vec::new());
        };
        let mut names: Vec<String> = entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        Ok(names)
    }
}

/// One book: its structure, settings, artifacts and record.
#[derive(Debug)]
pub struct Workspace {
    root: PathBuf,
    settings: Settings,
    secrets: Secrets,
    ledger: Ledger,
    store: Store,
}

impl Workspace {
    /// Makes a workspace named `name` under `root/workspaces/` with the
    /// default settings. The first ledger event is the `create` itself.
    pub fn create(root: &Path, name: &str) -> Result<Workspace> {
        Workspace::create_with(root, name, &serde_json::json!({}))
    }

    /// Makes a workspace named `name` and merges `config` over the default
    /// settings under `root/workspaces/`.
    pub fn create_with(root: &Path, name: &str, config: &Value) -> Result<Workspace> {
        check_name(name)?;
        let final_path = path(root, name);
        Workspace::create_at(&final_path, name, config)
    }

    /// Makes a standalone workspace at an arbitrary directory `dir` (which must
    /// not yet contain a `settings.json`), writing `<name>.storycast` beside it.
    pub fn create_at(final_path: &Path, name: &str, config: &Value) -> Result<Workspace> {
        check_name(name)?;
        let config = config
            .as_object()
            .context("the workspace config is a JSON object")?;
        if final_path.join("settings.json").exists() {
            bail!("{} already exists", final_path.display());
        }
        if final_path.exists() && final_path.read_dir()?.next().is_some() {
            bail!("{} already exists and is not empty", final_path.display());
        }
        let parent = final_path
            .parent()
            .context("a workspace path has a parent")?;
        fs::create_dir_all(parent)?;
        // Built beside its final place and moved there at the end, so a failed
        // create leaves no half-made workspace behind.
        let staging = parent.join(format!(".{name}.new-{}", std::process::id()));
        if let Err(e) = Self::make(&staging, name, config) {
            let _ = fs::remove_dir_all(&staging);
            bail!("making {name}: {e:#}");
        }
        if final_path.exists() {
            fs::remove_dir(final_path)
                .with_context(|| format!("replacing empty {}", final_path.display()))?;
        }
        fs::rename(&staging, final_path)
            .with_context(|| format!("moving {} into place", staging.display()))?;
        // Reopened: the store that was built still points at the staging path.
        Workspace::open_dir(final_path)
    }

    fn make(at: &Path, name: &str, config: &Map<String, Value>) -> Result<Workspace> {
        fs::create_dir_all(at.join("functions"))?;
        let mut settings = Settings::defaults();
        settings.set("book.title", Value::String(name.to_owned()))?;
        overlay(&mut settings, "", config)?;
        let text = serde_json::to_string_pretty(&settings.to_json())?;
        fs::write(at.join("settings.json"), text)?;
        let title = settings
            .get("book.title")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(name);
        let desc = bm_protocol::WorkspaceDescriptor::local(name, title);
        desc.write(&at.join(format!("{name}.{}", bm_protocol::DESCRIPTOR_EXT)))?;
        let mut ledger = Ledger::open(&at.join("ledger.jsonl"))?;
        ledger.append(LogKind::Op {
            class: OpClass::Edit,
            op: Op::Edit {
                workspace: name.to_owned(),
                target: Target::Settings,
                action: "create".to_owned(),
                payload: serde_json::json!({ "name": name, "config": Value::Object(config.clone()) }),
            },
            result: serde_json::json!({ "ok": true }),
        })?;
        let store = Store::open(&at.join("store"));
        let secrets = Secrets::open(at)?;
        let mut ws = Workspace {
            root: at.to_path_buf(),
            settings,
            secrets,
            ledger,
            store,
        };
        ws.put(&Unit::Book, &crate::book::Book::empty(name))?;
        ws.put(&Unit::Book, &crate::bible::Bible::empty())?;
        ws.put(&Unit::Book, &crate::contracts::Cast::empty())?;
        Ok(ws)
    }

    /// Opens an existing workspace under `root/workspaces/<name>`.
    pub fn open(root: &Path, name: &str) -> Result<Workspace> {
        check_name(name)?;
        Workspace::open_dir(&path(root, name))
    }

    /// Opens an existing workspace at an arbitrary directory.
    pub fn open_dir(at: &Path) -> Result<Workspace> {
        if !at.is_dir() {
            bail!("no workspace at {}", at.display());
        }
        let settings = Settings::from_json(serde_json::from_slice(&fs::read(
            at.join("settings.json"),
        )?)?)?;
        let ledger = Ledger::open(&at.join("ledger.jsonl"))?;
        let store = Store::open(&at.join("store"));
        let secrets = Secrets::open(at)?;
        Ok(Workspace {
            root: at.to_path_buf(),
            settings,
            secrets,
            ledger,
            store,
        })
    }

    /// Opens a local workspace from its `.storycast` descriptor file.
    pub fn open_descriptor(file: &Path) -> Result<Workspace> {
        let desc = bm_protocol::WorkspaceDescriptor::read(file)?;
        let dir = desc
            .resolve_local_dir(file)
            .with_context(|| format!("{} does not point to a local workspace", file.display()))?;
        Workspace::open_dir(&dir)
    }

    /// The workspace's directory.
    pub fn dir(&self) -> &Path {
        &self.root
    }

    /// The directory that holds every workspace.
    pub fn root(&self) -> Result<&Path> {
        self.root
            .parent()
            .and_then(Path::parent)
            .context("a workspace sits under a root, in `workspaces`")
    }

    pub fn name(&self) -> &str {
        self.root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Writes the settings file.
    pub fn set_settings(&mut self, settings: Settings) -> Result<()> {
        let text = serde_json::to_string_pretty(&settings.to_json())?;
        fs::write(self.root.join("settings.json"), text)?;
        self.settings = settings;
        Ok(())
    }

    pub fn secrets(&self) -> &Secrets {
        &self.secrets
    }

    pub fn secrets_mut(&mut self) -> &mut Secrets {
        &mut self.secrets
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub fn ledger_mut(&mut self) -> &mut Ledger {
        &mut self.ledger
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The newest accepted artifact of that contract for that unit and step.
    pub fn get<T: Contract>(&self, unit: &Unit, step: Option<StepId>) -> Result<Option<T>> {
        match self.ledger.latest(T::NAME, unit, step) {
            Some(record) => Ok(Some(self.store.get_json(&record.hash)?)),
            None => Ok(None),
        }
    }

    /// The book's tree as the workspace holds it, even while a redo waits to
    /// read it again.
    pub(crate) fn tree(&self) -> Result<Book> {
        match self.ledger.held("Book", &Unit::Book) {
            Some(record) => self.store.get_json(&record.hash),
            None => Ok(Book::empty(self.name())),
        }
    }

    /// Stores an artifact the conductor wrote itself: an op, not a step. It is
    /// keyed on its content, and writing the same content again is a no-op.
    pub fn put<T: Contract>(&mut self, unit: &Unit, value: &T) -> Result<ArtifactRecord> {
        let json = serde_json::to_vec(value)?;
        let hash = sha256(&json);
        let key = artifact_key(T::NAME, T::MAJOR, &[], hash, None);
        if let Some(record) = self.ledger.latest(T::NAME, unit, None) {
            if record.hash == hash {
                return Ok(record.clone());
            }
        }
        self.store.put(BlobKind::Text, &json)?;
        let record = ArtifactRecord {
            contract: T::NAME.to_owned(),
            version: [T::MAJOR, T::MINOR],
            key,
            hash,
            unit: *unit,
            step: None,
            inputs: Vec::new(),
            attempt: 0,
            status: Status::Accepted,
            implementation: None,
            warnings: Vec::new(),
        };
        self.ledger.append(LogKind::Artifact {
            record: record.clone(),
        })?;
        Ok(record)
    }

    /// Stores an artifact as if `step` had written it, keyed on its content.
    /// For tests and examples that stand in for a step this build cannot run.
    pub fn seed<T: Contract>(
        &mut self,
        step: StepId,
        unit: &Unit,
        value: &T,
    ) -> Result<ArtifactRecord> {
        let json = serde_json::to_vec(value)?;
        let hash = sha256(&json);
        if let Some(record) = self.ledger.latest(T::NAME, unit, Some(step)) {
            if record.hash == hash {
                return Ok(record.clone());
            }
        }
        self.store.put(BlobKind::Text, &json)?;
        let record = ArtifactRecord {
            contract: T::NAME.to_owned(),
            version: [T::MAJOR, T::MINOR],
            key: artifact_key(T::NAME, T::MAJOR, &[], hash, None),
            hash,
            unit: *unit,
            step: Some(step),
            inputs: Vec::new(),
            attempt: 0,
            status: Status::Accepted,
            implementation: None,
            warnings: Vec::new(),
        };
        self.ledger.append(LogKind::Artifact {
            record: record.clone(),
        })?;
        Ok(record)
    }

    /// A chapter of the book by its id, or by its 1-based place in reading order.
    pub fn chapter(&self, text: &str) -> Result<ChapterId> {
        let book = self.tree()?;
        let by_place = if text.len() == 32 {
            None
        } else {
            text.parse::<usize>().ok().filter(|n| *n >= 1)
        };
        let found = match by_place {
            Some(place) => book.chapters().get(place - 1).copied(),
            None => text.parse::<ChapterId>().ok(),
        }
        .filter(|id| book.chapters().contains(id));
        found.with_context(|| {
            format!(
                "no chapter {text:?} in {}: the book has {}",
                self.name(),
                book.chapters().len()
            )
        })
    }
}

fn overlay(settings: &mut Settings, prefix: &str, config: &Map<String, Value>) -> Result<()> {
    for (key, value) in config {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            Value::Object(child) if settings.get(&path).is_some_and(Value::is_object) => {
                overlay(settings, &path, child)?;
            }
            _ => {
                settings.set(&path, value.clone())?;
            }
        }
    }
    Ok(())
}

fn path(root: &Path, name: &str) -> PathBuf {
    root.join("workspaces").join(name)
}

fn check_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if ok {
        Ok(())
    } else {
        bail!("{name:?} is not a workspace name: use letters, digits, '-', '_' and '.'")
    }
}

#[cfg(test)]
mod tests;
