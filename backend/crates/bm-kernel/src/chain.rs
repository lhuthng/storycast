//! Recipe order and the chain at every point: core first, then the crawler and
//! recipe packages by order, then the workspace's own scripts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{anyhow, bail, Context, Result};
use mlua::Value as LuaValue;
use serde_json::{Map, Value};

use crate::keys::{impl_hash, sha256, Hash32, Key};
use crate::library::{self, Library, LoadedPackage};
use crate::lua::Vm;
use crate::provider::Provider;
use crate::script::{Point, Script, HOOKS};
use crate::sounds::SoundPools;
use crate::steps::{Hook, StepId};

/// One library package a chain uses, so a job packet can carry its files.
#[derive(Debug, Clone)]
pub struct PackageSource {
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
}

/// Every script a workspace can reach, attached to its points in run order.
pub struct Chain {
    library_root: PathBuf,
    packages: Vec<PackageSource>,
    scripts: Vec<Rc<Script>>,
    points: BTreeMap<Point, Vec<Entry>>,
    programs: BTreeMap<StepId, Rc<Script>>,
    /// A package set `allow_private = true`.
    allow_private: bool,
    /// Kept so the scripts' functions stay valid.
    _vms: Vec<Vm>,
    // Direct fixtures, filled in tests; production leaves these empty.
    provider: Option<Provider>,
    engine: Option<crate::engine::Engine>,
    engine_key: Option<Key>,
    vocab: Value,
    profiles: Vec<String>,
    normalize: Option<(Vm, mlua::Function)>,
    vocab_key: Option<Key>,
    sounds: SoundPools,
    fixtures: bool,
}

impl std::fmt::Debug for Chain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.scripts.iter().map(|script| &script.id))
            .finish()
    }
}

/// One script in a point's chain.
#[derive(Debug, Clone)]
pub struct Entry {
    pub script: Rc<Script>,
    /// The recipe order key for a package script; `None` for core, crawler and workspace.
    pub order: Option<i64>,
}

impl Chain {
    /// Builds the chain for one workspace from the library's core package, the
    /// crawler its settings name, its recipe (`settings.scripts`) and its
    /// bindings (`settings.bindings`).
    pub fn resolve(
        library: &Library,
        workspace_dir: &Path,
        crawler: Option<&str>,
        recipe: &Value,
        bindings: &Value,
    ) -> Result<Chain> {
        let mut chain = Chain {
            library_root: library.root().to_path_buf(),
            packages: Vec::new(),
            scripts: Vec::new(),
            points: BTreeMap::new(),
            programs: BTreeMap::new(),
            allow_private: false,
            _vms: Vec::new(),
            provider: None,
            engine: None,
            engine_key: None,
            vocab: Value::Null,
            profiles: Vec::new(),
            normalize: None,
            vocab_key: None,
            sounds: SoundPools::default(),
            fixtures: false,
        };
        let core = library.load("core", None).context("loading core scripts")?;
        chain.take(&core, None);
        let core_name = core.name.clone();
        chain.packages.push(PackageSource {
            name: core_name,
            version: core.version.clone().unwrap_or_default(),
            dir: core.dir.clone(),
        });
        chain._vms.push(core.vm);
        if let Some(name) = crawler.filter(|name| !name.is_empty()) {
            let package = library
                .load(name, None)
                .with_context(|| format!("loading crawler script package {name:?}"))?;
            chain.take(&package, None);
            chain.packages.push(PackageSource {
                name: package.name.clone(),
                version: package.version.clone().unwrap_or_default(),
                dir: package.dir.clone(),
            });
            chain._vms.push(package.vm);
        }
        for (order, _, package) in picks(library, recipe)? {
            chain.take(&package, Some(order));
            chain.packages.push(PackageSource {
                name: package.name.clone(),
                version: package.version.clone().unwrap_or_default(),
                dir: package.dir.clone(),
            });
            chain._vms.push(package.vm);
        }
        let workspace = library::load::load_package("workspace", None, workspace_dir, None)
            .with_context(|| {
                format!("loading workspace scripts from {}", workspace_dir.display())
            })?;
        chain.take(&workspace, None);
        chain._vms.push(workspace.vm);
        chain.bind(bindings)?;
        Ok(chain)
    }

    fn take(&mut self, package: &LoadedPackage, order: Option<i64>) {
        let vm_key = (package.name.clone(), package.version.clone());
        for script in &package.scripts {
            if script.allow_private {
                self.allow_private = true;
            }
            let point_script = script.clone();
            if script.parts.program.is_some() {
                self.programs.insert(script.step, point_script.clone());
            }
            for hook in &script.hooks {
                self.points
                    .entry(Point {
                        step: script.step,
                        hook: *hook,
                    })
                    .or_default()
                    .push(Entry {
                        script: point_script.clone(),
                        order,
                    });
            }
            self.scripts.push(point_script);
        }
        let _ = vm_key;
    }

    /// The scripts attached at a point, in the order they run.
    pub fn chain(&self, point: &Point) -> &[Entry] {
        self.points.get(point).map_or(&[], Vec::as_slice)
    }

    /// The scripts attached at a step and hook, in the order they run.
    pub fn chain_at(&self, step: StepId, hook: Hook) -> Vec<Rc<Script>> {
        self.chain(&Point { step, hook })
            .iter()
            .map(|entry| entry.script.clone())
            .collect()
    }

    /// Every loaded script, in chain order.
    pub fn scripts(&self) -> &[Rc<Script>] {
        &self.scripts
    }

    /// One script by its id.
    pub fn script(&self, id: &str) -> Option<&Rc<Script>> {
        self.scripts.iter().find(|script| script.id == id)
    }

    /// The program of a script step: the last package's.
    pub fn program(&self, step: StepId) -> Option<&Rc<Script>> {
        self.programs.get(&step)
    }

    /// The VM a script runs on: the one its package shares.
    pub fn vm(&self, script: &Script) -> &Vm {
        let find = |version: &Option<String>| {
            self._vms_version(script.package.as_str(), version.as_deref())
        };
        find(&script.version).expect("a script's package has a VM")
    }

    fn _vms_version(&self, package: &str, version: Option<&str>) -> Option<&Vm> {
        if package == "workspace" {
            return self._vms.last();
        }
        let at = self.packages.iter().position(|source| {
            source.name == package && version.map(|want| want == source.version).unwrap_or(true)
        })?;
        self._vms.get(at)
    }

    /// Whether a script package allows private addresses.
    pub fn allow_private(&self) -> bool {
        self.allow_private
    }

    /// The library folder the chain's packages come from.
    pub fn library_root(&self) -> &Path {
        &self.library_root
    }

    /// The library packages the chain uses: core, crawler and recipe packages.
    pub fn packages(&self) -> &[PackageSource] {
        &self.packages
    }

    pub fn provider(&self) -> Option<&Provider> {
        self.provider.as_ref()
    }

    pub fn engine(&self) -> Option<&crate::engine::Engine> {
        self.engine.as_ref()
    }

    pub fn engine_key(&self) -> Option<Key> {
        self.engine_key
    }

    /// The adapter vocabulary's data, as JSON without functions.
    pub fn vocab(&self) -> &Value {
        &self.vocab
    }

    /// The anonymous profiles the adapter declares.
    pub fn profiles(&self) -> &[String] {
        &self.profiles
    }

    /// The bound packs' sound pools.
    pub fn sounds(&self) -> &SoundPools {
        &self.sounds
    }

    /// The pool key: every entry, in id order.
    pub fn sound_key(&self) -> Key {
        self.sounds.key()
    }

    /// What `ctx.vocab` holds in a call: the adapter vocabulary, with the
    /// cues' tag lists from the sound pools under `cue`.
    pub fn vocab_for_call(&self) -> Value {
        let mut base = match &self.vocab {
            Value::Object(map) => map.clone(),
            _ => Map::new(),
        };
        base.insert("cue".to_owned(), self.sounds.cue_vocab());
        Value::Object(base)
    }

    /// The adapter's normalization of text, or the text itself when absent.
    pub fn normalize(&self, text: &str) -> Result<String> {
        let Some((vm, function)) = &self.normalize else {
            return Ok(text.to_owned());
        };
        let input = vm.to_lua(&Value::String(text.to_owned()))?;
        match vm.call(function, vec![input])? {
            Some(LuaValue::String(back)) => back
                .to_str()
                .map(|s| s.to_owned())
                .map_err(|e| anyhow!("{e}")),
            Some(_) => bail!("the adapter vocabulary's normalize did not return a string"),
            None => bail!("the adapter vocabulary's normalize returned nothing"),
        }
    }

    /// The key of the adapter vocabulary, when one is bound.
    pub fn vocab_key(&self) -> Option<Key> {
        self.vocab_key
    }

    /// `impl(step)` (spec §9): the step's version and every script attached
    /// to it, by code and by parameters.
    pub fn implementation(&self, step: StepId, version: u32) -> Hash32 {
        let mut parts = Vec::new();
        if let Some(script) = self.program(step) {
            parts.push(script.code);
            parts.push(sha256(
                &serde_json::to_vec(&script.params).unwrap_or_default(),
            ));
        }
        for hook in HOOKS {
            for script in self.chain_at(step, hook) {
                parts.push(script.code);
                parts.push(sha256(
                    &serde_json::to_vec(&script.params).unwrap_or_default(),
                ));
            }
        }
        impl_hash(step, version, &parts)
    }

    /// Whether tests passed provider, engine, vocabulary or sounds directly.
    pub fn has_fixtures(&self) -> bool {
        self.fixtures
    }

    #[cfg(test)]
    pub(crate) fn set_provider(&mut self, provider: Provider) {
        self.provider = Some(provider);
        self.fixtures = true;
    }

    #[cfg(test)]
    pub(crate) fn set_engine(&mut self, engine: crate::engine::Engine) {
        self.engine_key = Some(engine.key());
        self.engine = Some(engine);
        self.fixtures = true;
    }

    #[cfg(test)]
    pub(crate) fn set_vocab(
        &mut self,
        vocab: Value,
        profiles: Vec<String>,
        normalize: Option<(Vm, mlua::Function)>,
        key: Key,
    ) {
        self.vocab = vocab;
        self.profiles = profiles;
        self.normalize = normalize;
        self.vocab_key = Some(key);
        self.fixtures = true;
    }

    #[cfg(test)]
    pub(crate) fn set_sounds(&mut self, sounds: SoundPools) {
        self.sounds = sounds;
        self.fixtures = true;
    }

    fn bind(&mut self, bindings: &Value) -> Result<()> {
        let moves = match bindings {
            Value::Null => return Ok(()),
            Value::Object(moves) => moves,
            _ => bail!("settings.bindings is an object, by point"),
        };
        for (text, at) in moves {
            let point =
                Point::parse(text).map_err(|e| anyhow!("settings.bindings[{text:?}]: {e}"))?;
            let moves = at
                .as_object()
                .with_context(|| format!("settings.bindings[{text:?}]: the moves are an object"))?;
            for key in moves.keys() {
                if !matches!(key.as_str(), "disable" | "replace") {
                    bail!(
                        "settings.bindings[{text:?}]: `{key}` is not a move; use `disable` or `replace`"
                    );
                }
            }
            let chain = self.points.entry(point).or_default();
            for id in strings(moves, "disable")? {
                let at = chain
                    .iter()
                    .position(|entry| entry.script.id == id)
                    .with_context(|| {
                        format!(
                            "settings.bindings[{text:?}]: disable names {id:?}, which is not attached at {point}"
                        )
                    })?;
                chain.remove(at);
            }
            for m in tables(moves, "replace")? {
                let used = member(m, "use")?;
                let replaced = member(m, "for")?;
                let at = chain
                    .iter()
                    .position(|entry| entry.script.id == replaced)
                    .with_context(|| {
                        format!(
                            "settings.bindings[{text:?}]: replace names {replaced:?}, which is not attached at {point}"
                        )
                    })?;
                let script = self
                    .scripts
                    .iter()
                    .find(|script| script.id == used)
                    .with_context(|| format!("no script has the id {used:?}"))?
                    .clone();
                if !script.parts.has(point.hook) {
                    bail!("{used} has no {} part", point.hook);
                }
                chain[at].script = script;
            }
        }
        Ok(())
    }
}

/// The recipe's packages, in the order they run: order key, then list position.
fn picks(library: &Library, recipe: &Value) -> Result<Vec<(i64, i64, LoadedPackage)>> {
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

fn strings(moves: &Map<String, Value>, key: &str) -> Result<Vec<String>> {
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

fn tables<'a>(moves: &'a Map<String, Value>, key: &str) -> Result<Vec<&'a Map<String, Value>>> {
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

fn member(m: &Map<String, Value>, key: &str) -> Result<String> {
    m.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .with_context(|| format!("each move has a `{key}`"))
}

#[cfg(test)]
mod tests;
