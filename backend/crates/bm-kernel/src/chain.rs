//! Origin order and the chain at every point: core first, then the crawler,
//! adapters, recipe packages by order, then the workspace's own scripts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{anyhow, bail, Context, Result};
use mlua::Value as LuaValue;
use serde_json::{Map, Value};

use crate::keys::{impl_hash, sha256, Hash32, Key, KeyBuilder};
use crate::library::{self, Library, LoadedPackage};
use crate::lua::Vm;
use crate::provider::Provider;
use crate::script::{Point, Script};
use crate::sounds::SoundPools;
use crate::steps::{Hook, Jump, StepId};

mod helpers;

use helpers::{
    default_origins, load_sound_entries, member, picks, read_manifest_table, strings, tables,
    workspace_settings,
};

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
    origins_root: PathBuf,
    packages: Vec<PackageSource>,
    scripts: Vec<Rc<Script>>,
    points: BTreeMap<Point, Vec<Entry>>,
    programs: BTreeMap<StepId, Rc<Script>>,
    jumps: BTreeMap<StepId, Vec<Jump>>,
    bible_unlock: StepId,
    /// A package set `allow_private = true`.
    allow_private: bool,
    /// Each package's VM, named, so the scripts' functions stay valid.
    vms: Vec<(String, Option<String>, Rc<Vm>)>,
    // Direct fixtures, filled in tests; production leaves these empty.
    provider: Option<Provider>,
    providers: BTreeMap<String, Provider>,
    route_health: std::sync::RwLock<crate::models::RouteHealth>,
    engine: Option<crate::engine::Engine>,
    engine_key: Option<Key>,
    vocab: Value,
    profiles: Vec<String>,
    normalize: Option<(Rc<Vm>, mlua::Function)>,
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

/// Which model resources `Chain::resolve_with_models` loads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LoadModels {
    pub(crate) llm: bool,
    pub(crate) engine: bool,
    pub(crate) voices: bool,
}

impl LoadModels {
    pub(crate) const ALL: LoadModels = LoadModels {
        llm: true,
        engine: true,
        voices: true,
    };

    pub(crate) const NONE: LoadModels = LoadModels {
        llm: false,
        engine: false,
        voices: false,
    };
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
        let origins = default_origins(library, workspace_dir);
        Chain::resolve_in(library, &origins, workspace_dir, crawler, recipe, bindings)
    }

    /// Builds the chain with model origins read from `origins`.
    pub fn resolve_in(
        library: &Library,
        origins: &Path,
        workspace_dir: &Path,
        crawler: Option<&str>,
        recipe: &Value,
        bindings: &Value,
    ) -> Result<Chain> {
        Chain::resolve_with_models(
            library,
            origins,
            workspace_dir,
            crawler,
            recipe,
            bindings,
            LoadModels::ALL,
        )
    }

    pub(crate) fn resolve_with_models(
        library: &Library,
        origins: &Path,
        workspace_dir: &Path,
        crawler: Option<&str>,
        recipe: &Value,
        bindings: &Value,
        models: LoadModels,
    ) -> Result<Chain> {
        let mut chain = Chain {
            library_root: library.root().to_path_buf(),
            origins_root: origins.to_path_buf(),
            packages: Vec::new(),
            scripts: Vec::new(),
            points: BTreeMap::new(),
            programs: BTreeMap::new(),
            jumps: BTreeMap::new(),
            bible_unlock: StepId::DigestBible,
            allow_private: false,
            vms: Vec::new(),
            provider: None,
            providers: BTreeMap::new(),
            route_health: std::sync::RwLock::new(Default::default()),
            engine: None,
            engine_key: None,
            vocab: Value::Null,
            profiles: Vec::new(),
            normalize: None,
            vocab_key: None,
            sounds: SoundPools::default(),
            fixtures: false,
        };
        let settings = workspace_settings(workspace_dir)?;
        let core = library.load("core", None).context("loading core scripts")?;
        chain.take(&core, None);
        let core_name = core.name.clone();
        chain.packages.push(PackageSource {
            name: core_name,
            version: core.version.clone().unwrap_or_default(),
            dir: core.dir.clone(),
        });
        chain.register_vm(&core.name, core.version.as_deref(), core.vm);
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
            chain.register_vm(&package.name, package.version.as_deref(), package.vm);
        }
        chain.load_adapters(origins, &settings)?;
        for (order, _, package) in picks(library, recipe)? {
            chain.take(&package, Some(order));
            chain.packages.push(PackageSource {
                name: package.name.clone(),
                version: package.version.clone().unwrap_or_default(),
                dir: package.dir.clone(),
            });
            chain.register_vm(&package.name, package.version.as_deref(), package.vm);
        }
        chain.load_models(origins, &settings, workspace_dir, models)?;
        let workspace = library::load::load_package("workspace", None, workspace_dir, None)
            .with_context(|| {
                format!("loading workspace scripts from {}", workspace_dir.display())
            })?;
        chain.take(&workspace, None);
        chain.register_vm(&workspace.name, workspace.version.as_deref(), workspace.vm);
        chain.bind(bindings)?;
        chain.resolve_jumps();
        chain.load_packs(origins, &settings)?;
        Ok(chain)
    }

    /// Loads the provider, the engine and its accepted voice packs.
    fn load_models(
        &mut self,
        origins: &Path,
        settings: &crate::settings::Settings,
        workspace_dir: &Path,
        models: LoadModels,
    ) -> Result<()> {
        if models.llm {
            let root = workspace_dir
                .parent()
                .and_then(Path::parent)
                .unwrap_or(workspace_dir);
            let providers = crate::provider::registry::load_providers(root)?;
            let provider = crate::provider::registry::default_provider(root, settings, &providers)?;
            self.provider = provider;
            self.providers = providers;
        }
        if models.engine {
            if let Some(origin) = crate::origins::engine(origins, settings)? {
                let package = self.load_origin("engine", &origin)?;
                let json = read_manifest_table(&origin.manifest, &package.vm)?;
                let secrets = crate::secrets::Secrets::open(workspace_dir)?;
                let precision = settings
                    .get("speak")
                    .and_then(|v| v.get("precision"))
                    .and_then(Value::as_str);
                let mut engine = crate::engine::Engine::load_with_precision(
                    json,
                    &origin.dir,
                    &secrets,
                    precision,
                )?;
                if models.voices {
                    for pack in crate::origins::voice_packs(origins, settings)? {
                        let vm = Vm::new(crate::lua::Limits::default())?;
                        crate::host::globals(&vm)?;
                        let voices =
                            crate::engine::voice_pack::load(&pack.dir, &pack.manifest, &vm)?;
                        engine.add_voice_pack(voices)?;
                    }
                }
                self.engine_key = Some(engine.key());
                self.engine = Some(engine);
            }
        }
        Ok(())
    }

    /// Loads every adapter the language settings name: its functions first,
    /// in origin order, then its vocabulary and normalization.
    fn load_adapters(
        &mut self,
        origins: &Path,
        settings: &crate::settings::Settings,
    ) -> Result<()> {
        for origin in crate::origins::adapters(origins, settings)? {
            let package = self.load_origin("adapter", &origin)?;
            read_manifest_table(&origin.manifest, &package.vm)?;
            let path = origin.dir.join("vocab.lua");
            if path.is_file() {
                let at = path.display().to_string();
                let source =
                    std::fs::read_to_string(&path).with_context(|| format!("reading {at}"))?;
                let chunk = package.vm.load(&at, &source)?;
                let Some(LuaValue::Table(module)) = package.vm.call(&chunk, vec![])? else {
                    bail!("{at}: vocab.lua returns a table");
                };
                let data = crate::script::lua_data(&LuaValue::Table(module.clone()))
                    .map_err(|e| anyhow!("{at}: {e}"))?
                    .unwrap_or_else(|| Value::Object(Map::new()));
                let mut profiles = Vec::new();
                match crate::script::get(&module, "anonymous")
                    .map_err(|e| anyhow!("{at}: {e}"))?
                {
                    None => {}
                    Some(LuaValue::Table(list)) => {
                        for item in list.sequence_values::<LuaValue>() {
                            match item.map_err(|e| anyhow!("{at}: {e}"))? {
                                LuaValue::String(name) if !name.to_string_lossy().is_empty() => {
                                    profiles.push(name.to_string_lossy())
                                }
                                _ => bail!("{at}: `anonymous` is a list of profile names"),
                            }
                        }
                    }
                    Some(_) => bail!("{at}: `anonymous` is a list of profile names"),
                }
                let normalize = match crate::script::get(&module, "normalize")
                    .map_err(|e| anyhow!("{at}: {e}"))?
                {
                    None => None,
                    Some(LuaValue::Function(f)) => Some(f),
                    Some(_) => bail!("{at}: `normalize` is a function"),
                };
                let data_hash = sha256(&serde_json::to_vec(&data)?);
                let code = crate::tokens::hash(&source).map_err(anyhow::Error::msg)?;
                let key = KeyBuilder::new()
                    .text("AdapterVocabulary")
                    .text(&origin.name)
                    .field(data_hash.as_bytes())
                    .field(code.as_bytes())
                    .finish();
                self.vocab = data;
                self.profiles = profiles;
                self.vocab_key = Some(key);
                self.normalize = normalize.map(|f| (Rc::clone(&package.vm), f));
            }
        }
        Ok(())
    }

    fn load_origin(
        &mut self,
        kind: &str,
        origin: &crate::origins::Origin,
    ) -> Result<LoadedPackage> {
        let package_name = format!("{kind}:{}", origin.name);
        let package = library::load::load_package(&package_name, None, &origin.dir, None)
            .with_context(|| format!("loading {kind} scripts from {}", origin.dir.display()))?;
        self.take(&package, None);
        self.register_vm(
            &package.name,
            package.version.as_deref(),
            Rc::clone(&package.vm),
        );
        Ok(package)
    }

    fn register_vm(&mut self, package: &str, version: Option<&str>, vm: Rc<Vm>) {
        self.vms
            .push((package.to_owned(), version.map(str::to_owned), vm));
    }

    /// Loads every bound pack's sound pool and asset root.
    fn load_packs(&mut self, origins: &Path, settings: &crate::settings::Settings) -> Result<()> {
        for origin in crate::origins::packs(origins, settings)? {
            let vm = Vm::new(crate::lua::Limits::default())?;
            crate::host::globals(&vm)?;
            let manifest = read_manifest_table(&origin.manifest, &vm)?;
            let root = match manifest.get("assets") {
                None | Some(Value::Null) => {
                    let dir = origin.dir.join("assets");
                    dir.is_dir().then_some(dir)
                }
                Some(Value::String(folder))
                    if !folder.is_empty() && crate::sounds::relative_path(folder) =>
                {
                    let dir = origin.dir.join(folder);
                    if !dir.is_dir() {
                        bail!(
                            "{}: the assets folder {} is not there",
                            origin.manifest.display(),
                            dir.display()
                        );
                    }
                    Some(dir)
                }
                Some(_) => bail!(
                    "{}: `assets` names a folder inside the pack",
                    origin.manifest.display()
                ),
            };
            if let Some(root) = root {
                let path = root.join("sounds.lua");
                self.sounds.add_root(root);
                if path.is_file() {
                    for entry in load_sound_entries(&path, &vm)? {
                        self.sounds.add(entry);
                    }
                }
            }
        }
        Ok(())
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
        self.vms
            .iter()
            .rev()
            .find(|(package, version, _)| {
                package == &script.package
                    && script
                        .version
                        .as_deref()
                        .is_none_or(|want| version.as_deref() == Some(want))
            })
            .map(|(_, _, vm)| vm.as_ref())
            .expect("a script's package has a VM")
    }

    fn resolve_jumps(&mut self) {
        let mut map: BTreeMap<StepId, Vec<Jump>> = BTreeMap::new();
        for step in StepId::ALL {
            let defaults = crate::steps::jumps(step);
            if !defaults.is_empty() {
                map.insert(step, defaults.to_vec());
            }
        }
        for script in &self.scripts {
            for jump in &script.jumps {
                let list = map.entry(jump.from).or_default();
                if let Some(existing) = list.iter_mut().find(|j| j.to == jump.to) {
                    *existing = *jump;
                } else {
                    list.push(*jump);
                }
            }
        }
        // Compute the furthest step in reading order that can transitively jump
        // back to DigestBible, using only the resolved workspace graph.
        let mut reachable = std::collections::BTreeSet::new();
        reachable.insert(StepId::DigestBible);
        loop {
            let mut added = false;
            for (from, list) in &map {
                if list.iter().any(|jump| reachable.contains(&jump.to))
                    && reachable.insert(*from)
                {
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        self.bible_unlock = StepId::ALL
            .into_iter()
            .rev()
            .find(|step| reachable.contains(step))
            .unwrap_or(StepId::DigestBible);
        self.jumps = map;
    }

    /// Allowed jump targets for `from`, built once from core defaults and scripts.
    pub fn jumps(&self, from: StepId) -> &[Jump] {
        self.jumps.get(&from).map_or(&[], Vec::as_slice)
    }

    /// The furthest step that can transitively jump back to `digest.bible`.
    pub fn bible_unlock(&self) -> StepId {
        self.bible_unlock
    }

    /// Whether a script package allows private addresses.
    pub fn allow_private(&self) -> bool {
        self.allow_private
    }

    /// The library folder the chain's packages come from.
    pub fn library_root(&self) -> &Path {
        &self.library_root
    }

    /// The folder the workspace's model origins were read from.
    pub fn origins_root(&self) -> &Path {
        &self.origins_root
    }

    /// The library packages the chain uses: core, crawler and recipe packages.
    pub fn packages(&self) -> &[PackageSource] {
        &self.packages
    }

    pub fn provider(&self) -> Option<&Provider> {
        self.provider.as_ref()
    }

    pub(crate) fn providers(&self) -> &BTreeMap<String, Provider> {
        &self.providers
    }

    pub fn provider_by_id(&self, id: &str) -> Option<&Provider> {
        self.providers.get(id)
    }

    pub(crate) fn route_health(&self) -> crate::models::RouteHealth {
        self.route_health
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub(crate) fn set_route_health(&self, value: Value) -> Result<()> {
        let parsed = if value.is_null() {
            Default::default()
        } else {
            serde_json::from_value(value).context("route health snapshot")?
        };
        let mut guard = self
            .route_health
            .write()
            .map_err(|_| anyhow!("route health lock is poisoned"))?;
        *guard = parsed;
        Ok(())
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

    /// `impl(step)` (spec §9): only the step's name and version. Script edits
    /// do not invalidate completed work; redo opts back in.
    pub fn implementation(&self, step: StepId, version: u32) -> Hash32 {
        impl_hash(step, version, &[])
    }

    /// Whether tests passed provider, engine, vocabulary or sounds directly.
    pub fn has_fixtures(&self) -> bool {
        self.fixtures
    }

    #[cfg(test)]
    pub(crate) fn set_vocab(
        &mut self,
        vocab: Value,
        profiles: Vec<String>,
        normalize: Option<(Rc<Vm>, mlua::Function)>,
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

#[cfg(test)]
mod tests;
