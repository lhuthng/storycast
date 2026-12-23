//! What one script says about itself: its point, its parts, its metadata and
//! the helpers that read a Lua module.

use std::fmt;
use std::path::Path;

use anyhow::{Context, Result};
use mlua::{Table, Value as LuaValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::Hash32;
use crate::lua::Fault;
use crate::steps::{Hook, Jump, StepId};
use crate::tokens::{self, Lexeme};

pub(crate) const HOOKS: [Hook; 6] = [
    Hook::Pre,
    Hook::Prompt,
    Hook::Request,
    Hook::Effect,
    Hook::Post,
    Hook::Gate,
];

/// Where a script plugs in: a step and one of its hooks.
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
            "effect" => Hook::Effect,
            "post" => Hook::Post,
            "gate" => Hook::Gate,
            other => return Err(format!("{text:?}: there is no {other:?} hook")),
        };
        if !crate::steps::hooks(step).contains(&hook) {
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
    pub(crate) fn parse(text: &str) -> Result<MapScope, String> {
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

/// The parts a script file holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    /// The step's action, on a script step (spec §5).
    pub program: Option<mlua::Function>,
    pub pre: Option<mlua::Function>,
    pub prompt: Option<Prompt>,
    pub request: Option<mlua::Function>,
    pub effect: Option<mlua::Function>,
    pub post: Option<mlua::Function>,
    pub gate: Option<mlua::Function>,
}

impl Parts {
    pub fn has(&self, hook: Hook) -> bool {
        match hook {
            Hook::Pre => self.pre.is_some(),
            Hook::Prompt => self.prompt.is_some(),
            Hook::Request => self.request.is_some(),
            Hook::Effect => self.effect.is_some(),
            Hook::Post => self.post.is_some(),
            Hook::Gate => self.gate.is_some(),
        }
    }
}

/// A script loaded into its package's VM.
#[derive(Debug, Clone)]
pub struct Script {
    /// `<package>/<stem>` for a package, `workspace/<stem>` for the workspace.
    pub id: String,
    pub package: String,
    pub version: Option<String>,
    /// The package content hash, when this script came from the library.
    pub hash: Option<Hash32>,
    pub stem: String,
    pub file: String,
    /// The point as written in the module.
    pub point: String,
    pub step: StepId,
    /// The hooks the module holds a part for, in hook order.
    pub hooks: Vec<Hook>,
    pub scope: MapScope,
    pub params: Value,
    pub summary: String,
    pub tags: Vec<String>,
    /// The host calls it declared.
    pub http: bool,
    pub store: bool,
    /// The module lets a crawler or provider reach private addresses.
    pub allow_private: bool,
    /// Jumps this script declares for its step's gate.
    pub jumps: Vec<Jump>,
    pub code: Hash32,
    pub parts: Parts,
}

/// Every `.lua` file under a package's `functions/`, as paths from the
/// package with `/`, sorted.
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
pub(crate) fn reaches(source: &str, field: &str) -> Result<bool, String> {
    let tokens = tokens::tokens(source)?;
    let word = |at: usize, text: &str| matches!(&tokens[at], Lexeme::Word(found) if found == text);
    let dot = |at: usize| matches!(&tokens[at], Lexeme::Symbol(found) if found == ".");
    Ok((0..tokens.len().saturating_sub(2))
        .any(|at| word(at, "ctx") && dot(at + 1) && word(at + 2, field)))
}

/// A module field; `None` when it is absent or `nil`.
pub(crate) fn get(module: &Table, name: &str) -> Result<Option<LuaValue>, Fault> {
    let value: LuaValue = module.get(name)?;
    Ok(if value.is_nil() { None } else { Some(value) })
}

/// A module field that is a string.
pub(crate) fn text(module: &Table, name: &str) -> Option<String> {
    match get(module, name) {
        Ok(Some(LuaValue::String(s))) => Some(s.to_string_lossy()),
        _ => None,
    }
}

pub(crate) fn blocks(value: Value, file: &str) -> Result<Vec<Block>, String> {
    serde_json::from_value::<Vec<Block>>(value)
        .map_err(|e| format!("{file}: prompt is a list of blocks with name, order and text: {e}"))
}

/// A script's path without `functions/` and `.lua`, the last part of its id.
pub(crate) fn stem(file: &str) -> &str {
    file.strip_prefix("functions/")
        .unwrap_or(file)
        .strip_suffix(".lua")
        .unwrap_or(file)
}

/// Converts a Lua value to JSON, leaving functions out.
pub(crate) fn lua_data(value: &LuaValue) -> Result<Option<Value>, Fault> {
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
                pairs.push((key, lua_data(&value)?));
            }
            if pairs.is_empty() {
                return Ok(Some(Value::Object(serde_json::Map::new())));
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
                let mut object = serde_json::Map::new();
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
