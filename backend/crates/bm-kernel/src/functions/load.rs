//! Loading manifests, function files, vocabulary and bindings into a pool.

use super::*;
use std::collections::btree_map::Entry;
use std::path::{Component, Path};

use anyhow::{anyhow, bail, Context, Result};
use mlua::{Table, Value as LuaValue};
use serde_json::{Map, Value};

use crate::keys::{sha256, Key, KeyBuilder};
use crate::lua::{Fault, Limits};
use crate::origins::{Origin, OriginKind};
use crate::provider::Provider;
use crate::steps::{hooks, kind, Hook, Kind, StepId};
use crate::tokens::{self, Lexeme};

impl Pool {
    /// Loads every origin's manifest and functions, then applies the bindings.
    pub fn load(origins: &[Origin], bindings: &Value) -> Result<Pool> {
        let mut pool = Pool {
            origins: origins.to_vec(),
            vms: Vec::new(),
            functions: Vec::new(),
            chains: BTreeMap::new(),
            programs: BTreeMap::new(),
            allow_private: false,
            provider: None,
            engine: None,
            engine_key: None,
            vocab: Value::Null,
            profiles: Vec::new(),
            normalize: None,
            vocab_key: None,
            sounds: crate::sounds::SoundPools::default(),
        };
        for (rank, origin) in origins.iter().enumerate() {
            let files = origin.dir.join("functions");
            let vm = Vm::new(Limits::default())?;
            crate::host::globals(&vm)?;
            vm.confine_require(&files)?;
            pool.vms.push(vm);
            let mut loaded = manifest(origin, &pool.vms[rank])?.unwrap_or(Manifest {
                files: Vec::new(),
                allow_private: false,
                assets: None,
            });
            pool.allow_private |= origin.kind == OriginKind::Crawler && loaded.allow_private;
            for file in &loaded.files {
                let function = pool.load_function(rank, file)?;
                pool.attach(function, rank)?;
            }
            // What the origin ships unlisted is opt-in, reached by id (spec §3).
            for file in lua_files(&origin.dir)? {
                if loaded.files.contains(&file) {
                    continue;
                }
                if let Some(function) = pool.opt_in(rank, &file)? {
                    loaded.files.push(file);
                    pool.functions.push(function);
                }
            }
            if origin.kind == OriginKind::Pack {
                let root = if let Some(folder) = loaded.assets.as_deref() {
                    let dir = origin.dir.join(folder);
                    if !dir.is_dir() {
                        bail!(
                            "{}: the assets folder {} is not there",
                            origin.manifest.display(),
                            dir.display()
                        );
                    }
                    Some(dir)
                } else {
                    let dir = origin.dir.join("assets");
                    dir.is_dir().then_some(dir)
                };
                if let Some(root) = root {
                    let path = root.join("sounds.lua");
                    pool.sounds.add_root(root);
                    if path.is_file() {
                        let entries = load_sounds(&path, &pool.vms[rank])?;
                        for entry in entries {
                            pool.sounds.add(entry);
                        }
                    }
                }
            }
            if origin.kind == OriginKind::Adapter {
                let path = origin.dir.join("vocab.lua");
                if path.is_file() {
                    let (data, profiles, normalize, key) =
                        load_vocab(origin, &pool.vms[rank], &path)?;
                    pool.vocab = data;
                    pool.profiles = profiles;
                    pool.normalize = normalize.map(|function| (rank, function));
                    pool.vocab_key = Some(key);
                }
            }
        }
        for (rank, origin) in origins.iter().enumerate() {
            if origin.kind != OriginKind::Model {
                continue;
            }
            let json = crate::provider::read_manifest(origin, &pool.vms[rank])?;
            if crate::engine::Engine::looks_like(&json) {
                let engine = crate::engine::Engine::load(json, &origin.dir, &pool.vms[rank])?;
                pool.engine_key = Some(engine.key());
                pool.engine = Some(engine);
            } else if pool.provider.is_none() {
                pool.provider = Some(Provider::from_json(json)?);
            }
        }
        pool.bind(bindings)?;
        Ok(pool)
    }

    /// Puts a function on the chain of each of its hooks.
    fn attach(&mut self, function: Rc<Function>, rank: usize) -> Result<()> {
        if function.parts.program.is_some() {
            match self.programs.entry(function.step) {
                Entry::Vacant(slot) => {
                    slot.insert(function.clone());
                }
                Entry::Occupied(mut slot) => {
                    let first = slot.get();
                    if first.origin == rank {
                        bail!(
                            "two programs for {}: {} and {}",
                            function.step,
                            first.id,
                            function.id
                        );
                    }
                    slot.insert(function.clone());
                }
            }
        }
        for hook in HOOKS {
            if function.parts.has(hook) {
                let point = Point {
                    step: function.step,
                    hook,
                };
                self.chains.entry(point).or_default().push(Slot {
                    rank,
                    function: function.clone(),
                });
            }
        }
        self.functions.push(function);
        Ok(())
    }

    /// Reads a function file and runs it. The source comes back with the
    /// module: its code is hashed without comments.
    fn run(&self, rank: usize, file: &str) -> Result<(String, Option<Table>)> {
        if !file.starts_with("functions/")
            || Path::new(file)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            bail!("{file:?}: a function file is named by its path inside its origin, under functions/");
        }
        let path = self.origins[rank].dir.join(file);
        let source = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let vm = &self.vms[rank];
        let chunk = vm.load(file, &source)?;
        let module = match vm.call(&chunk, vec![])? {
            Some(LuaValue::Table(module)) => Some(module),
            _ => None,
        };
        Ok((source, module))
    }

    /// Loads a function file the manifest lists.
    fn load_function(&self, rank: usize, file: &str) -> Result<Rc<Function>> {
        let (source, module) = self.run(rank, file)?;
        let module = module.with_context(|| format!("{file}: a function file returns a table"))?;
        let point = text(&module, "point").with_context(|| {
            format!(
                "{file}: a function names its point, as \"crawl.clean\" or \"crawl.clean.post\""
            )
        })?;
        self.describe(rank, file, &source, &module, &point)
    }

    /// An unlisted file: a function when it names a point, otherwise a library
    /// the functions `require`.
    fn opt_in(&self, rank: usize, file: &str) -> Result<Option<Rc<Function>>> {
        let (source, module) = self.run(rank, file)?;
        let Some(module) = module else {
            return Ok(None);
        };
        match text(&module, "point") {
            Some(point) => self
                .describe(rank, file, &source, &module, &point)
                .map(Some),
            None => Ok(None),
        }
    }

    /// The function a module describes.
    fn describe(
        &self,
        rank: usize,
        file: &str,
        source: &str,
        module: &Table,
        point: &str,
    ) -> Result<Rc<Function>> {
        let origin = &self.origins[rank];
        let vm = &self.vms[rank];
        let (step, only) = match Point::parse(point) {
            Ok(point) => (point.step, Some(point.hook)),
            Err(_) => point
                .parse::<StepId>()
                .map(|step| (step, None))
                .map_err(|_| {
                    anyhow!("{file}: {point:?} is neither a step nor a point (stage.step.hook)")
                })?,
        };
        let mut parts = Parts {
            program: None,
            pre: None,
            prompt: None,
            request: None,
            post: None,
            gate: None,
        };
        for hook in HOOKS {
            let Some(value) = get(module, hook.name())? else {
                continue;
            };
            if !hooks(step).contains(&hook) {
                bail!("{file}: {step} has no {hook} hook");
            }
            if let Some(only) = only {
                if only != hook {
                    bail!("{file}: a module that names the {only} hook holds that part only");
                }
            }
            match hook {
                Hook::Prompt => {
                    parts.prompt = Some(match value {
                        LuaValue::Function(f) => Prompt::Built(f),
                        LuaValue::Table(_) => {
                            let blocks =
                                blocks(vm.from_lua(&value)?, file).map_err(|e| anyhow!("{e}"))?;
                            Prompt::Fixed(blocks)
                        }
                        _ => bail!("{file}: prompt is a table of blocks or a function"),
                    });
                }
                Hook::Pre | Hook::Request | Hook::Post | Hook::Gate => {
                    let LuaValue::Function(f) = value else {
                        bail!("{file}: the {hook} part is a function");
                    };
                    match hook {
                        Hook::Pre => parts.pre = Some(f),
                        Hook::Request => parts.request = Some(f),
                        Hook::Post => parts.post = Some(f),
                        Hook::Gate => parts.gate = Some(f),
                        Hook::Prompt => unreachable!(),
                    }
                }
            }
        }
        if let Some(value) = get(module, "program")? {
            if kind(step) != Kind::Script || only.is_some() {
                bail!("{file}: only a module whose point names a script step holds a program");
            }
            let LuaValue::Function(f) = value else {
                bail!("{file}: the program part is a function");
            };
            parts.program = Some(f);
        }
        let flag = |name: &str| -> Result<bool> {
            match get(module, name)? {
                None => Ok(false),
                Some(LuaValue::Boolean(set)) => Ok(set),
                Some(_) => bail!("{file}: `{name}` is true or false"),
            }
        };
        let http = flag("http")?;
        let store = flag("store")?;
        for (set, name) in [(http, "http"), (store, "store")] {
            if !set && reaches(source, name).map_err(|e| anyhow!("{file}: {e}"))? {
                bail!("{file}: it reaches for ctx.{name}; declare it with `{name} = true`");
            }
        }
        if parts.is_empty() {
            bail!("{file}: the module holds no part; one of pre, prompt, request, post or gate");
        }
        let scope = match text(module, "scope") {
            None => MapScope::Chapter,
            Some(scope) => MapScope::parse(&scope).map_err(|e| anyhow!("{file}: {e}"))?,
        };
        let field = |name: &str| -> Result<Value, Fault> {
            match get(module, name)? {
                Some(value) => vm.object_from_lua(&value),
                None => Ok(Value::Object(Map::new())),
            }
        };
        let params = field("params")?;
        if !params.is_object() {
            bail!("{file}: params is a table of named values");
        }
        let id = format!("{}:{}/{}", origin.kind.id_prefix(), origin.name, stem(file));
        if self.functions.iter().any(|f| f.id == id) {
            bail!("{id} is listed twice");
        }
        Ok(Rc::new(Function {
            id,
            kind: origin.kind,
            origin: rank,
            step,
            scope,
            params,
            provides: field("provides")?,
            needs: field("needs")?,
            http,
            store,
            code: tokens::hash(source).map_err(|e| anyhow!("{file}: {e}"))?,
            parts,
        }))
    }

    /// Applies the bindings at each point: `disable`, then `replace`, then
    /// `add`. An added function runs where the last origin stands; a
    /// replacement runs where what it replaced did (spec §3).
    fn bind(&mut self, bindings: &Value) -> Result<()> {
        let Some(moves) = bindings.as_object() else {
            bail!("settings.bindings is an object, by point");
        };
        for (text, at) in moves {
            let point =
                Point::parse(text).map_err(|e| anyhow!("settings.bindings[{text:?}]: {e}"))?;
            let moves = at
                .as_object()
                .with_context(|| format!("settings.bindings[{text:?}]: the moves are an object"))?;
            let chain = self.chains.entry(point).or_default();
            for id in strings(moves, "disable")? {
                let at = chain
                    .iter()
                    .position(|s| s.function.id == id)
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
                    .position(|s| s.function.id == replaced)
                    .with_context(|| {
                        format!(
                            "settings.bindings[{text:?}]: replace names {replaced:?}, which is not attached at {point}"
                        )
                    })?;
                chain[at].function = reachable(&self.functions, &used, point.hook)?;
            }
            for m in tables(moves, "add")? {
                let used = member(m, "use")?;
                if chain.iter().any(|s| s.function.id == used) {
                    bail!(
                        "settings.bindings[{text:?}]: add names {used:?}, which is already attached at {point}"
                    );
                }
                chain.push(Slot {
                    rank: self.origins.len() - 1,
                    function: reachable(&self.functions, &used, point.hook)?,
                });
            }
            chain.sort_by_key(|s| s.rank);
        }
        Ok(())
    }
}

/// Loads an adapter's `vocab.lua`: its data, profiles, normalize function and key.
fn load_vocab(
    origin: &Origin,
    vm: &Vm,
    path: &Path,
) -> Result<(Value, Vec<String>, Option<mlua::Function>, Key)> {
    let at = path.display().to_string();
    let source = std::fs::read_to_string(path).with_context(|| format!("reading {at}"))?;
    let chunk = vm.load(&at, &source)?;
    let module = match vm.call(&chunk, vec![])? {
        Some(LuaValue::Table(table)) => table,
        _ => bail!("{at}: vocab.lua returns a table"),
    };
    let data = match vocabulary_data(&LuaValue::Table(module.clone()))
        .map_err(|e| anyhow!("{at}: {e}"))?
    {
        Some(value) => value,
        None => Value::Object(Map::new()),
    };
    let mut profiles = Vec::new();
    match get(&module, "anonymous")? {
        None => {}
        Some(LuaValue::Table(list)) => {
            for item in list.sequence_values::<LuaValue>() {
                match item.map_err(Fault::from)? {
                    LuaValue::String(name) if !name.to_string_lossy().is_empty() => {
                        profiles.push(name.to_string_lossy())
                    }
                    _ => bail!("{at}: `anonymous` is a list of profile names"),
                }
            }
        }
        Some(_) => bail!("{at}: `anonymous` is a list of profile names"),
    }
    let normalize = match get(&module, "normalize")? {
        None => None,
        Some(LuaValue::Function(f)) => Some(f),
        Some(_) => bail!("{at}: `normalize` is a function"),
    };
    let data_hash = sha256(&serde_json::to_vec(&data)?);
    let code = tokens::hash(&source).map_err(anyhow::Error::msg)?;
    let key = KeyBuilder::new()
        .text("AdapterVocabulary")
        .text(&origin.name)
        .field(data_hash.as_bytes())
        .field(code.as_bytes())
        .finish();
    Ok((data, profiles, normalize, key))
}

fn vocabulary_data(value: &LuaValue) -> Result<Option<Value>, Fault> {
    Ok(match value {
        LuaValue::Nil | LuaValue::Function(_) => None,
        LuaValue::Boolean(b) => Some(Value::Bool(*b)),
        LuaValue::Integer(i) => Some(serde_json::json!(i)),
        LuaValue::Number(n) if n.is_finite() => Some(serde_json::json!(n)),
        LuaValue::Number(_) => return Err(Fault::Data("a number that is not finite".to_owned())),
        LuaValue::String(s) => Some(Value::String(s.to_str()?.to_owned())),
        LuaValue::Table(table) => {
            let mut pairs = Vec::new();
            for pair in table.pairs::<LuaValue, LuaValue>() {
                let (key, value) = pair?;
                pairs.push((key, vocabulary_data(&value)?));
            }
            if pairs.is_empty() {
                return Ok(Some(Value::Object(Map::new())));
            }
            if pairs
                .iter()
                .all(|(key, _)| matches!(key, LuaValue::Integer(i) if *i >= 1))
            {
                let mut list: Vec<(i64, Value)> = Vec::new();
                for (key, value) in pairs {
                    let LuaValue::Integer(key) = key else {
                        unreachable!()
                    };
                    if let Some(value) = value {
                        list.push((key, value));
                    }
                }
                list.sort_by_key(|(key, _)| *key);
                if list
                    .iter()
                    .enumerate()
                    .any(|(at, (key, _))| *key != at as i64 + 1)
                {
                    return Err(Fault::Data("a list with a hole in it".to_owned()));
                }
                Some(Value::Array(list.into_iter().map(|(_, v)| v).collect()))
            } else if pairs
                .iter()
                .all(|(key, _)| matches!(key, LuaValue::String(_)))
            {
                let mut object = Map::new();
                for (key, value) in pairs {
                    if let (LuaValue::String(key), Some(value)) = (key, value) {
                        object.insert(key.to_str()?.to_owned(), value);
                    }
                }
                Some(Value::Object(object))
            } else {
                return Err(Fault::Data(
                    "a table that is neither a list nor holds only named fields".to_owned(),
                ));
            }
        }
        other => {
            return Err(Fault::Data(format!(
                "a value of type {}",
                other.type_name()
            )))
        }
    })
}

/// What an origin's manifest says that the pool keeps.
struct Manifest {
    files: Vec<String>,
    allow_private: bool,
    assets: Option<String>,
}

/// The files an origin's manifest attaches. A workspace without a manifest
/// attaches none of its own.
fn manifest(origin: &Origin, vm: &Vm) -> Result<Option<Manifest>> {
    let at = origin.manifest.display().to_string();
    if origin.kind == OriginKind::Workspace && !origin.manifest.is_file() {
        return Ok(None);
    }
    let source =
        std::fs::read_to_string(&origin.manifest).with_context(|| format!("reading {at}"))?;
    let chunk = vm.load(&at, &source)?;
    let Some(LuaValue::Table(table)) = vm.call(&chunk, vec![])? else {
        bail!("{at}: the manifest returns a table");
    };
    let Some(LuaValue::String(name)) = get(&table, "name")? else {
        bail!("{at}: the manifest names itself (`name`)");
    };
    if name.to_string_lossy().is_empty() {
        bail!("{at}: the manifest names itself (`name`)");
    }
    let files = match get(&table, "functions")? {
        None => Vec::new(),
        Some(LuaValue::Table(list)) => {
            let mut files = Vec::new();
            for item in list.sequence_values::<LuaValue>() {
                match item.map_err(Fault::from)? {
                    LuaValue::String(file) if !file.to_string_lossy().is_empty() => {
                        files.push(file.to_string_lossy())
                    }
                    _ => bail!("{at}: `functions` lists file names"),
                }
            }
            files
        }
        Some(_) => bail!("{at}: `functions` is a list of file names"),
    };
    let allow_private = match get(&table, "allow_private")? {
        None => false,
        Some(LuaValue::Boolean(set)) => set,
        Some(_) => bail!("{at}: `allow_private` is true or false"),
    };
    let assets = match get(&table, "assets")? {
        None => None,
        Some(LuaValue::String(folder)) => {
            let folder = folder.to_string_lossy();
            if folder.trim().is_empty() || !crate::sounds::relative_path(&folder) {
                bail!("{at}: `assets` names a folder inside the origin");
            }
            Some(folder.trim_end_matches('/').to_owned())
        }
        Some(_) => bail!("{at}: `assets` names a folder inside the origin"),
    };
    Ok(Some(Manifest {
        files,
        allow_private,
        assets,
    }))
}

/// Every `.lua` file under an origin's `functions/`, as paths from the
/// origin with `/`, sorted.
pub(crate) fn lua_files(dir: &Path) -> Result<Vec<String>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> std::io::Result<()> {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut entries = entries.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{prefix}{name}");
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &format!("{path}/"), out)?;
            } else if name.ends_with(".lua") {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(&dir.join("functions"), "functions/", &mut out)
        .with_context(|| format!("listing {}", dir.display()))?;
    Ok(out)
}

/// Whether the source names `ctx.<field>` outside comments and strings.
fn reaches(source: &str, field: &str) -> Result<bool, String> {
    let tokens = tokens::tokens(source)?;
    let word = |at: usize, text: &str| matches!(&tokens[at], Lexeme::Word(found) if found == text);
    let dot = |at: usize| matches!(&tokens[at], Lexeme::Symbol(found) if found == ".");
    Ok((0..tokens.len().saturating_sub(2))
        .any(|at| word(at, "ctx") && dot(at + 1) && word(at + 2, field)))
}

/// A module field; `None` when it is absent or `nil`.
fn get(module: &Table, name: &str) -> Result<Option<LuaValue>, Fault> {
    let value: LuaValue = module.get(name)?;
    Ok(if value.is_nil() { None } else { Some(value) })
}

/// A module field that is a string.
fn text(module: &Table, name: &str) -> Option<String> {
    match get(module, name) {
        Ok(Some(LuaValue::String(s))) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn blocks(value: Value, file: &str) -> Result<Vec<Block>, String> {
    serde_json::from_value::<Vec<Block>>(value)
        .map_err(|e| format!("{file}: prompt is a list of blocks with name, order and text: {e}"))
}

/// A function's path without `functions/` and `.lua`, the last part of its id.
fn stem(file: &str) -> &str {
    file.strip_prefix("functions/")
        .unwrap_or(file)
        .strip_suffix(".lua")
        .unwrap_or(file)
}

/// The function an id stands for, if it can run at that hook.
fn reachable(functions: &[Rc<Function>], id: &str, hook: Hook) -> Result<Rc<Function>> {
    let function = functions
        .iter()
        .find(|f| f.id == id)
        .with_context(|| format!("no function has the id {id:?}"))?
        .clone();
    if !function.parts.has(hook) {
        bail!("{id} has no {hook} part");
    }
    Ok(function)
}

fn strings(moves: &Map<String, Value>, key: &str) -> Result<Vec<String>> {
    match moves.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(list)) => list
            .iter()
            .map(|v| {
                v.as_str()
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
            .map(|v| {
                v.as_object()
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

/// Loads one pack's `assets/sounds.lua`: its pool entries, checked and in
/// order. A repeated id inside one pack is an error.
fn load_sounds(path: &Path, vm: &Vm) -> Result<Vec<crate::sounds::SoundEntry>> {
    let at = path.display().to_string();
    let source = std::fs::read_to_string(path).with_context(|| format!("reading {at}"))?;
    let chunk = vm.load(&at, &source)?;
    let data = match vm.call(&chunk, vec![])? {
        Some(value) => vm.from_lua(&value)?,
        None => bail!("{at}: sounds.lua returns a list of entries"),
    };
    let list = data
        .as_array()
        .ok_or_else(|| anyhow!("{at}: sounds.lua returns a list of entries"))?;
    let mut entries: Vec<crate::sounds::SoundEntry> = Vec::with_capacity(list.len());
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
