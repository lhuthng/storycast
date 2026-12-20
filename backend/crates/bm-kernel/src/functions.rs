//! Loading functions and lining them up: the pool, the bindings and the chain
//! at each point (spec §3, §7).

use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Component, Path};
use std::rc::Rc;

use anyhow::{anyhow, bail, Context, Result};
use mlua::{Table, Value as LuaValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::keys::{impl_hash, sha256, Hash32};
use crate::lua::{Fault, Limits, Vm};
use crate::origins::{Origin, OriginKind};
use crate::steps::{hooks, kind, Hook, Kind, StepId};
use crate::tokens::{self, Lexeme};

const HOOKS: [Hook; 5] = [
    Hook::Pre,
    Hook::Prompt,
    Hook::Request,
    Hook::Post,
    Hook::Gate,
];

/// Where a function plugs in: a step and one of its hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Point {
    pub step: StepId,
    pub hook: Hook,
}

impl Point {
    /// `crawl.clean.post`. The hook must be one the step's kind uses.
    pub fn parse(text: &str) -> Result<Point, String> {
        let (step, hook) = text
            .rsplit_once('.')
            .ok_or_else(|| format!("a point is written stage.step.hook, not {text:?}"))?;
        let step = step
            .parse::<StepId>()
            .map_err(|_| format!("a point is written stage.step.hook, not {text:?}"))?;
        let hook = match hook {
            "pre" => Hook::Pre,
            "prompt" => Hook::Prompt,
            "request" => Hook::Request,
            "post" => Hook::Post,
            "gate" => Hook::Gate,
            other => return Err(format!("{text:?}: there is no {other:?} hook")),
        };
        if !hooks(step).contains(&hook) {
            return Err(format!("{text:?}: {step} has no {hook} hook"));
        }
        Ok(Point { step, hook })
    }
}

impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.step, self.hook)
    }
}

/// What a map hook runs on, once per unit of that scope (spec §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MapScope {
    Chapter,
    Line,
    Token,
}

impl MapScope {
    fn parse(text: &str) -> Result<MapScope, String> {
        match text {
            "chapter" => Ok(MapScope::Chapter),
            "line" => Ok(MapScope::Line),
            "token" => Ok(MapScope::Token),
            other => Err(format!(
                "scope is \"chapter\", \"line\" or \"token\", not {other:?}"
            )),
        }
    }
}

/// One rule block of a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    pub name: String,
    pub order: i64,
    pub text: String,
}

/// A `prompt` part: fixed blocks, or a function that builds them from data.
#[derive(Debug, Clone, PartialEq)]
pub enum Prompt {
    Fixed(Vec<Block>),
    Built(mlua::Function),
}

/// The parts a function file holds. A module that names a step may hold one
/// part per hook; one that names a hook holds that part only.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    /// The step's action, on a script step (spec §5).
    pub program: Option<mlua::Function>,
    pub pre: Option<mlua::Function>,
    pub prompt: Option<Prompt>,
    pub request: Option<mlua::Function>,
    pub post: Option<mlua::Function>,
    pub gate: Option<mlua::Function>,
}

impl Parts {
    pub fn has(&self, hook: Hook) -> bool {
        match hook {
            Hook::Pre => self.pre.is_some(),
            Hook::Prompt => self.prompt.is_some(),
            Hook::Request => self.request.is_some(),
            Hook::Post => self.post.is_some(),
            Hook::Gate => self.gate.is_some(),
        }
    }

    fn is_empty(&self) -> bool {
        HOOKS.iter().all(|hook| !self.has(*hook)) && self.program.is_none()
    }
}

/// One function file.
#[derive(Debug, Clone)]
pub struct Function {
    pub id: String,
    pub kind: OriginKind,
    /// Where its origin stands in the chain order.
    pub origin: usize,
    pub step: StepId,
    pub scope: MapScope,
    pub params: Value,
    pub provides: Value,
    pub needs: Value,
    /// The host calls it declared.
    pub http: bool,
    pub store: bool,
    /// The hash of its code, comments and whitespace left out.
    pub code: Hash32,
    pub parts: Parts,
}

/// One place in a chain. `rank` is the origin that attached it: its own, or
/// the one that added it.
#[derive(Debug, Clone)]
struct Slot {
    rank: usize,
    function: Rc<Function>,
}

/// Every function a workspace can reach, and the chain at every point.
pub struct Pool {
    origins: Vec<Origin>,
    vms: Vec<Vm>,
    functions: Vec<Rc<Function>>,
    chains: BTreeMap<Point, Vec<Slot>>,
    /// The program of each script step that has one: the last origin's.
    programs: BTreeMap<StepId, Rc<Function>>,
    /// A crawler manifest said `allow_private = true`.
    allow_private: bool,
}

impl fmt::Debug for Pool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.functions.iter().map(|function| &function.id))
            .finish()
    }
}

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

    /// The functions attached at a point, in the order they run.
    pub fn chain(&self, step: StepId, hook: Hook) -> Vec<Rc<Function>> {
        self.chains
            .get(&Point { step, hook })
            .map_or_else(Vec::new, |slots| {
                slots.iter().map(|s| s.function.clone()).collect()
            })
    }

    /// The VM a function runs on: the one its origin shares.
    pub fn vm(&self, function: &Function) -> &Vm {
        &self.vms[function.origin]
    }

    pub fn function(&self, id: &str) -> Option<&Rc<Function>> {
        self.functions.iter().find(|f| f.id == id)
    }

    pub fn functions(&self) -> &[Rc<Function>] {
        &self.functions
    }

    pub fn origins(&self) -> &[Origin] {
        &self.origins
    }

    /// The program of a script step: the one the last origin ships.
    pub fn program(&self, step: StepId) -> Option<&Rc<Function>> {
        self.programs.get(&step)
    }

    /// Whether a crawler manifest allows private addresses.
    pub fn allow_private(&self) -> bool {
        self.allow_private
    }

    /// The folder the origins live under. Core is always the first origin,
    /// at its root.
    pub fn origins_root(&self) -> &Path {
        self.origins[0]
            .dir
            .parent()
            .expect("an origin's folder has a parent")
    }

    /// `impl(step)` (spec §9): the step's version and every function attached
    /// to it, by code and by parameters.
    pub fn implementation(&self, step: StepId, version: u32) -> Hash32 {
        let mut parts = Vec::new();
        if let Some(function) = self.program(step) {
            parts.push(function.code);
            parts.push(sha256(
                &serde_json::to_vec(&function.params).unwrap_or_default(),
            ));
        }
        for hook in HOOKS {
            for function in self.chain(step, hook) {
                parts.push(function.code);
                parts.push(sha256(
                    &serde_json::to_vec(&function.params).unwrap_or_default(),
                ));
            }
        }
        impl_hash(step, version, &parts)
    }
}

/// What an origin's manifest says that the pool keeps.
struct Manifest {
    files: Vec<String>,
    allow_private: bool,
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
    Ok(Some(Manifest {
        files,
        allow_private,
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

#[cfg(test)]
mod tests;
