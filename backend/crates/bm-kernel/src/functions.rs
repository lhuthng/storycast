//! Loading functions and lining them up: the pool, the bindings and the chain
//! at each point (spec §3, §7).

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keys::{Hash32, Key};
use crate::lua::Vm;
use crate::origins::{Origin, OriginKind};
use crate::provider::Provider;
use crate::sounds::SoundPools;
use crate::steps::{Hook, StepId};

mod load;
mod pool;

pub(crate) use self::load::lua_files;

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
    provider: Option<Provider>,
    engine: Option<crate::engine::Engine>,
    engine_key: Option<Key>,
    vocab: Value,
    profiles: Vec<String>,
    normalize: Option<(usize, mlua::Function)>,
    vocab_key: Option<Key>,
    /// The bound packs' sound pools and clip folders.
    sounds: SoundPools,
}

impl fmt::Debug for Pool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.functions.iter().map(|function| &function.id))
            .finish()
    }
}

#[cfg(test)]
mod tests;
