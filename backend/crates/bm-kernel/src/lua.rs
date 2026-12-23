//! The sandboxed Lua host: what a function can reach, its limits, and how
//! data crosses in and out (spec §7).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Function, HookTriggers, Lua, Table, Value as LuaValue, VmState};
use serde_json::{json, Map, Value};

/// How often a running function stops to look at the clock.
const CHECK_EVERY: u32 = 100_000;
/// How deep data may nest on its way out of Lua.
const MAX_DEPTH: u32 = 64;
const TIME_LIMIT: &str = "the call ran past its time limit";

/// What went wrong at the boundary between the kernel and Lua.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// A function raised an error, or ran past its time or memory limit.
    Ran(String),
    /// A value crossing the boundary was not plain data, or was too much of it.
    Data(String),
    /// A file did not read as Lua.
    Load(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::Ran(why) => write!(f, "{why}"),
            Fault::Data(why) => write!(f, "a value that is not plain data: {why}"),
            Fault::Load(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Fault {}

impl From<mlua::Error> for Fault {
    fn from(e: mlua::Error) -> Fault {
        Fault::Ran(first_line(&e))
    }
}

impl From<serde_json::Error> for Fault {
    fn from(e: serde_json::Error) -> Fault {
        Fault::Data(e.to_string())
    }
}

/// The first line of a Lua error, without the `runtime error:` every raise carries.
fn first_line(e: &mlua::Error) -> String {
    let first = e.to_string();
    let first = first.lines().next().unwrap_or_default();
    first
        .strip_prefix("runtime error: ")
        .unwrap_or(first)
        .to_owned()
}

/// What one call may use (spec §7): time, memory and bytes out.
#[derive(Debug, Clone)]
pub struct Limits {
    pub time: Duration,
    pub memory: usize,
    pub bytes_out: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            time: Duration::from_secs(5),
            memory: 64 << 20,
            bytes_out: 8 << 20,
        }
    }
}

/// What a call knows before the function's own parameters.
pub struct Context<'a> {
    pub stage: &'a str,
    pub step: &'a str,
    pub scope: &'a str,
    pub unit: &'a str,
    pub part: Option<u32>,
    pub attempt: u32,
    pub params: &'a Value,
    pub input: &'a Value,
    pub artifacts: &'a Value,
    pub model: &'a Value,
    pub book: &'a Value,
    pub vocab: &'a Value,
    pub settings: &'a Value,
    pub feedback: &'a [String],
    /// Allowed jump targets for the current step, resolved on `Chain`.
    pub jumps: &'a Value,
    /// The first eight bytes of the artifact key.
    pub seed: u64,
}

/// What the functions of one call say back to the kernel.
#[derive(Debug, Default)]
pub struct Said {
    pub logs: Vec<String>,
    pub warnings: Vec<Value>,
}

/// One VM. The functions of one origin share it, so they can reach their own
/// libraries.
pub struct Vm {
    lua: Lua,
    deadline: Rc<Cell<Option<Instant>>>,
    limits: Limits,
    /// The metatables that mark a table the kernel made as a list or as an object.
    list_of: Table,
    map_of: Table,
}

impl Vm {
    /// A fresh VM with the sandbox in place.
    pub fn new(limits: Limits) -> Result<Vm, Fault> {
        let lua = Lua::new();
        sandbox(&lua)?;
        lua.set_memory_limit(limits.memory)?;
        let deadline = Rc::new(Cell::new(None));
        let seen = deadline.clone();
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(CHECK_EVERY),
            move |_lua, _debug| match seen.get() {
                Some(at) if Instant::now() > at => {
                    Err(mlua::Error::RuntimeError(TIME_LIMIT.to_owned()))
                }
                _ => Ok(VmState::Continue),
            },
        )?;
        let mark = |kind: &str| -> Result<Table, Fault> {
            let table = lua.create_table()?;
            table.set("__kind", kind)?;
            Ok(table)
        };
        Ok(Vm {
            deadline,
            limits,
            list_of: mark("list")?,
            map_of: mark("map")?,
            lua,
        })
    }

    /// Compiles a file. Its name is what an error names.
    pub fn load(&self, name: &str, source: &str) -> Result<Function, Fault> {
        self.lua
            .load(source)
            .set_name(format!("@{name}"))
            .into_function()
            .map_err(|e| Fault::Load(format!("{name}: {}", first_line(&e))))
    }

    /// Calls a function: `None` when it returned nothing or `nil`.
    pub fn call(&self, f: &Function, args: Vec<LuaValue>) -> Result<Option<LuaValue>, Fault> {
        self.deadline.set(Some(Instant::now() + self.limits.time));
        let back = f.call::<mlua::MultiValue>(mlua::MultiValue::from_vec(args));
        self.deadline.set(None);
        let mut back = back?;
        Ok(back.pop_front().filter(|v| !v.is_nil()))
    }

    /// Data going in. A `null` in an object is an absent key.
    pub fn to_lua(&self, json: &Value) -> Result<LuaValue, Fault> {
        Ok(match json {
            Value::Null => LuaValue::Nil,
            Value::Bool(b) => LuaValue::Boolean(*b),
            Value::Number(n) => match n.as_i64() {
                Some(i) => LuaValue::Integer(i),
                None => LuaValue::Number(n.as_f64().unwrap_or(f64::NAN)),
            },
            Value::String(s) => LuaValue::String(self.lua.create_string(s.as_bytes())?),
            Value::Array(items) => {
                let table = self.lua.create_table()?;
                for (i, item) in items.iter().enumerate() {
                    let item = self.to_lua(item)?;
                    // A `null` in a list keeps its place, so the list stays whole.
                    table.set(i + 1, if item.is_nil() { LuaValue::NULL } else { item })?;
                }
                table.set_metatable(Some(self.list_of.clone()))?;
                LuaValue::Table(table)
            }
            Value::Object(fields) => {
                let table = self.lua.create_table()?;
                for (key, item) in fields {
                    let item = self.to_lua(item)?;
                    if !item.is_nil() {
                        table.set(key.as_str(), item)?;
                    }
                }
                table.set_metatable(Some(self.map_of.clone()))?;
                LuaValue::Table(table)
            }
        })
    }

    /// Data coming out: plain data only, within the byte limit. A table the
    /// kernel made keeps its kind; one a function made is a list unless its
    /// keys are all names, and an empty one is a list.
    pub fn from_lua(&self, value: &LuaValue) -> Result<Value, Fault> {
        self.limited(self.convert(value, 0)?)
    }

    /// Data coming out where the kernel expects named fields: an empty table
    /// is an empty object, not an empty list.
    pub fn object_from_lua(&self, value: &LuaValue) -> Result<Value, Fault> {
        let empty_object = matches!(value, LuaValue::Table(t) if t.is_empty());
        let json = if empty_object {
            Value::Object(serde_json::Map::new())
        } else {
            self.convert(value, 0)?
        };
        self.limited(json)
    }

    fn limited(&self, json: Value) -> Result<Value, Fault> {
        let bytes = serde_json::to_vec(&json)?;
        if bytes.len() > self.limits.bytes_out {
            return Err(Fault::Data(format!(
                "{} bytes returned, past the limit of {}",
                bytes.len(),
                self.limits.bytes_out
            )));
        }
        Ok(json)
    }

    fn convert(&self, value: &LuaValue, depth: u32) -> Result<Value, Fault> {
        if *value == LuaValue::NULL {
            return Ok(Value::Null);
        }
        if depth > MAX_DEPTH {
            return Err(Fault::Data(format!(
                "nested deeper than {MAX_DEPTH} tables"
            )));
        }
        Ok(match value {
            LuaValue::Nil => Value::Null,
            LuaValue::Boolean(b) => Value::Bool(*b),
            LuaValue::Integer(i) => json!(i),
            LuaValue::String(s) => Value::String(s.to_str()?.to_owned()),
            LuaValue::Number(n) if n.is_finite() => json!(n),
            LuaValue::Table(t) => self.convert_table(t, depth)?,
            LuaValue::Number(_) => {
                return Err(Fault::Data("a number that is not finite".to_owned()))
            }
            other => {
                return Err(Fault::Data(format!(
                    "a value of type {}",
                    other.type_name()
                )))
            }
        })
    }

    fn convert_table(&self, table: &Table, depth: u32) -> Result<Value, Fault> {
        let mut pairs = Vec::new();
        for pair in table.pairs::<LuaValue, LuaValue>() {
            let (key, value) = pair?;
            pairs.push((key, self.convert(&value, depth + 1)?));
        }
        if pairs.is_empty() {
            let marked_object = table.metatable().is_some_and(|mt| mt == self.map_of);
            return Ok(if marked_object {
                Value::Object(Map::new())
            } else {
                Value::Array(Vec::new())
            });
        }
        let mut list: Vec<Option<Value>> = Vec::new();
        let mut object = Map::new();
        for (key, value) in pairs {
            match key {
                LuaValue::Integer(i) if i >= 1 && object.is_empty() => {
                    let at = i as usize - 1;
                    list.resize(at + 1, None);
                    list[at] = Some(value);
                }
                LuaValue::String(s) if list.is_empty() => {
                    object.insert(s.to_str()?.to_owned(), value);
                }
                other => {
                    return Err(Fault::Data(format!(
                    "a table that is neither a list nor holds only named fields (a key of type {})",
                    other.type_name()
                )))
                }
            }
        }
        if list.is_empty() {
            return Ok(Value::Object(object));
        }
        let whole = list.into_iter().collect::<Option<Vec<_>>>();
        whole
            .map(Value::Array)
            .ok_or_else(|| Fault::Data("a list with a hole in it".to_owned()))
    }

    /// The `ctx` table of one call (spec §7).
    pub fn context(&self, c: &Context<'_>, said: &Rc<RefCell<Said>>) -> Result<LuaValue, Fault> {
        let lua = &self.lua;
        let step = lua.create_table()?;
        step.set("stage", c.stage)?;
        step.set("step", c.step)?;
        step.set("scope", c.scope)?;
        step.set("unit", c.unit)?;
        if let Some(id) = c.unit.strip_prefix("chapter ") {
            step.set("id", id)?;
        }
        if let Some(part) = c.part {
            step.set("part", part)?;
        }
        step.set("attempt", c.attempt)?;
        let ctx = lua.create_table()?;
        ctx.set("step", step)?;
        ctx.set("params", self.to_lua(c.params)?)?;
        ctx.set("input", self.to_lua(c.input)?)?;
        ctx.set("artifacts", self.to_lua(c.artifacts)?)?;
        ctx.set("model", self.to_lua(c.model)?)?;
        ctx.set("book", self.to_lua(c.book)?)?;
        ctx.set("vocab", self.to_lua(c.vocab)?)?;
        ctx.set("settings", self.to_lua(c.settings)?)?;
        ctx.set("feedback", self.to_lua(&json!(c.feedback))?)?;
        ctx.set("jumps", self.to_lua(c.jumps)?)?;
        let logs = said.clone();
        ctx.set(
            "log",
            lua.create_function(move |_, msg: String| {
                logs.borrow_mut().logs.push(msg);
                Ok(())
            })?,
        )?;
        let warns = said.clone();
        ctx.set(
            "warn",
            lua.create_function(move |_, (code, text): (String, String)| {
                warns
                    .borrow_mut()
                    .warnings
                    .push(json!({ "code": code, "text": text }));
                Ok(())
            })?,
        )?;
        let state = Rc::new(Cell::new(c.seed));
        ctx.set(
            "rand",
            lua.create_function(move |_, n: Option<i64>| {
                Ok(match n {
                    None => LuaValue::Number(rand01(&state)),
                    Some(n) if n >= 1 => LuaValue::Integer(1 + (next(&state) % n as u64) as i64),
                    Some(_) => {
                        return Err(mlua::Error::RuntimeError(
                            "ctx.rand(n) needs n of at least 1".to_owned(),
                        ))
                    }
                })
            })?,
        )?;
        let list_of = self.list_of.clone();
        ctx.set(
            "list",
            lua.create_function(move |lua, ()| {
                let table = lua.create_table()?;
                table.set_metatable(Some(list_of.clone()))?;
                Ok(table)
            })?,
        )?;
        let map_of = self.map_of.clone();
        ctx.set(
            "object",
            lua.create_function(move |lua, ()| {
                let table = lua.create_table()?;
                table.set_metatable(Some(map_of.clone()))?;
                Ok(table)
            })?,
        )?;
        Ok(LuaValue::Table(ctx))
    }

    /// `require` that reaches one folder and its subfolders, nothing else.
    pub fn confine_require(&self, dir: &Path) -> Result<(), Fault> {
        let cache: Rc<RefCell<HashMap<String, LuaValue>>> = Rc::new(RefCell::new(HashMap::new()));
        let cache = cache.clone();
        let dir = dir.to_path_buf();
        self.lua.globals().set(
            "require",
            self.lua.create_function(move |lua, name: String| {
                if let Some(found) = cache.borrow().get(&name) {
                    return Ok(found.clone());
                }
                let Some(rel) = library(&name) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "require({name:?}): a library is named like \"helpers\" or \"tables/split\""
                    )));
                };
                let path = dir.join(rel);
                let source = std::fs::read_to_string(&path)
                    .map_err(|e| mlua::Error::RuntimeError(format!("require({name:?}): {e}")))?;
                let chunk = lua
                    .load(&source)
                    .set_name(format!("@{}", path.display()))
                    .into_function()?;
                let value: LuaValue = chunk.call(())?;
                cache.borrow_mut().insert(name, value.clone());
                Ok(value)
            })?,
        )?;
        Ok(())
    }

    /// `require` for a script package: `data/...` reads the package's `data/`
    /// folder, any other name reads its `functions/` folder. Nothing leaves
    /// the package folder.
    pub fn confine_package(&self, dir: &Path) -> Result<(), Fault> {
        let cache: Rc<RefCell<HashMap<String, LuaValue>>> = Rc::new(RefCell::new(HashMap::new()));
        let dir = dir.to_path_buf();
        self.lua.globals().set(
            "require",
            self.lua.create_function(move |lua, name: String| {
                if let Some(found) = cache.borrow().get(&name) {
                    return Ok(found.clone());
                }
                let Some(rel) = library(&name) else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "require({name:?}): a library is named like \"data/words\" or \"helpers\""
                    )));
                };
                let root = if name.starts_with("data/") {
                    dir.join("data")
                } else {
                    dir.join("functions")
                };
                let path = root.join(rel.strip_prefix("data/").unwrap_or(&rel));
                let source = std::fs::read_to_string(&path)
                    .map_err(|e| mlua::Error::RuntimeError(format!("require({name:?}): {e}")))?;
                let chunk = lua
                    .load(&source)
                    .set_name(format!("@{}", path.display()))
                    .into_function()?;
                let value: LuaValue = chunk.call(())?;
                cache.borrow_mut().insert(name, value.clone());
                Ok(value)
            })?,
        )?;
        Ok(())
    }

    /// An empty table on this VM, for the host calls a function declared.
    pub fn table(&self) -> Result<Table, Fault> {
        Ok(self.lua.create_table()?)
    }

    /// The VM's Lua, for the host calls, which are built with its own
    /// `create_function`, as `context` builds `ctx.log`.
    pub(crate) fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Puts a value in the sandbox's globals, where every function reaches it.
    pub fn global(&self, name: &str, value: LuaValue) -> Result<(), Fault> {
        Ok(self.lua.globals().set(name, value)?)
    }

    /// The metatable that marks a table the kernel made as an object, so an
    /// empty one comes back as `{}` and not `[]`.
    pub(crate) fn object_mark(&self) -> Table {
        self.map_of.clone()
    }

    /// The clock of the call running now. A host call stops it while it
    /// works, because the call keeps its own timeouts (spec §7).
    pub fn clock(&self) -> Clock {
        Clock(self.deadline.clone())
    }
}

/// The clock of the call running now.
#[derive(Clone)]
pub struct Clock(Rc<Cell<Option<Instant>>>);

impl Clock {
    /// Stops the clock until the handle is dropped; the time that was left
    /// is then left again.
    pub fn stop(&self) -> Stopped {
        let left = self
            .0
            .get()
            .map(|at| at.saturating_duration_since(Instant::now()));
        self.0.set(None);
        Stopped {
            clock: self.clone(),
            left,
        }
    }
}

/// A stopped clock. Dropping it starts the clock again.
pub struct Stopped {
    clock: Clock,
    left: Option<Duration>,
}

impl Drop for Stopped {
    fn drop(&mut self) {
        self.clock
            .0
            .set(self.left.map(|left| Instant::now() + left));
    }
}

/// Remove the standard library's reach outside the call.
fn sandbox(lua: &Lua) -> Result<(), Fault> {
    let globals = lua.globals();
    for name in [
        "io", "os", "package", "require", "dofile", "loadfile", "debug",
    ] {
        globals.set(name, LuaValue::Nil)?;
    }
    Ok(())
}

/// The file a `require` name stands for, or `None` for a name that climbs out.
fn library(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    let mut path = PathBuf::new();
    for part in name.split('/') {
        let plain = !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        if !plain {
            return None;
        }
        path.push(part);
    }
    path.set_extension("lua");
    Some(path)
}

/// SplitMix64: small, and good enough to roll a die.
fn next(state: &Cell<u64>) -> u64 {
    let mut z = state.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
    state.set(z);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn rand01(state: &Cell<u64>) -> f64 {
    (next(state) >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests;
