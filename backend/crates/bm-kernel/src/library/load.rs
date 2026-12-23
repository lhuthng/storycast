//! Loading one scripts package: its VM, its scripts and their metadata.

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{anyhow, bail, Context, Result};
use mlua::{Table, Value as LuaValue};
use serde_json::{Map, Value};

use crate::keys::Hash32;
use crate::lua::{Limits, Vm};
use crate::script::{
    blocks, get, lua_files, reaches, stem, text, MapScope, Parts, Point, Prompt, Script, HOOKS,
};
use crate::steps::{hooks, kind, Hook, Jump, Kind, Scope, StepId};
use crate::tokens;

/// One package loaded, its VM kept alive for its functions.
pub struct LoadedPackage {
    pub name: String,
    pub version: Option<String>,
    pub dir: PathBuf,
    pub hash: Option<Hash32>,
    pub vm: Rc<Vm>,
    pub scripts: Vec<Rc<Script>>,
}

impl std::fmt::Debug for LoadedPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedPackage")
            .field("name", &self.name)
            .field("version", &self.version)
            .field("scripts", &self.scripts.len())
            .finish()
    }
}

/// Scans a package folder's `functions/` for scripts that return a `point`.
/// Files without a `point` are helpers and are skipped.
pub(crate) fn load_package(
    name: &str,
    version: Option<&str>,
    dir: &Path,
    hash: Option<Hash32>,
) -> Result<LoadedPackage> {
    let vm = Rc::new(Vm::new(Limits::default()).map_err(|e| anyhow!("{name}: {e}"))?);
    crate::host::globals(&vm).map_err(|e| anyhow!("{name}: {e}"))?;
    vm.confine_package(dir)
        .map_err(|e| anyhow!("{name}: {e}"))?;
    let mut scripts = Vec::new();
    for file in lua_files(dir)? {
        let path = dir.join(&file);
        let source =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let chunk = vm.load(&file, &source).map_err(|e| anyhow!("{e}"))?;
        let Some(LuaValue::Table(module)) = vm.call(&chunk, vec![]).map_err(|e| anyhow!("{e}"))?
        else {
            continue;
        };
        let Some(point) = text(&module, "point") else {
            continue;
        };
        let meta = Meta {
            package: name,
            version,
            hash,
        };
        let script =
            describe(&vm, &file, &source, &module, &point, &meta).map_err(|e| anyhow!("{e}"))?;
        scripts.push(Rc::new(script));
    }
    Ok(LoadedPackage {
        name: name.to_owned(),
        version: version.map(str::to_owned),
        dir: dir.to_path_buf(),
        hash,
        vm,
        scripts,
    })
}

/// Which package a script belongs to.
struct Meta<'a> {
    package: &'a str,
    version: Option<&'a str>,
    hash: Option<Hash32>,
}

fn describe(
    vm: &Vm,
    file: &str,
    source: &str,
    module: &Table,
    point: &str,
    meta: &Meta<'_>,
) -> Result<Script> {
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
        effect: None,
        post: None,
        gate: None,
    };
    let mut present = Vec::new();
    for hook in HOOKS {
        let Some(value) = get(module, hook.name()).map_err(|e| anyhow!("{file}: {e}"))? else {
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
                        let value = vm.from_lua(&value).map_err(|e| anyhow!("{file}: {e}"))?;
                        let blocks = blocks(value, file).map_err(|e| anyhow!("{e}"))?;
                        Prompt::Fixed(blocks)
                    }
                    _ => bail!("{file}: prompt is a table of blocks or a function"),
                });
            }
            Hook::Pre | Hook::Request | Hook::Effect | Hook::Post | Hook::Gate => {
                let LuaValue::Function(f) = value else {
                    bail!("{file}: the {hook} part is a function");
                };
                match hook {
                    Hook::Pre => parts.pre = Some(f),
                    Hook::Request => parts.request = Some(f),
                    Hook::Effect => parts.effect = Some(f),
                    Hook::Post => parts.post = Some(f),
                    Hook::Gate => parts.gate = Some(f),
                    Hook::Prompt => unreachable!(),
                }
            }
        }
        present.push(hook);
    }
    if let Some(value) = get(module, "program").map_err(|e| anyhow!("{file}: {e}"))? {
        if (kind(step) != Kind::Script && kind(step) != Kind::Op) || only.is_some() {
            bail!("{file}: only a script step or a kernel-free op step holds a program");
        }
        let LuaValue::Function(f) = value else {
            bail!("{file}: the program part is a function");
        };
        parts.program = Some(f);
    }
    if present.is_empty() && parts.program.is_none() {
        bail!("{file}: the module holds no part; one of pre, prompt, request, effect, post or gate");
    }
    let flag = |name: &str| -> Result<bool> {
        match get(module, name).map_err(|e| anyhow!("{file}: {e}"))? {
            None => Ok(false),
            Some(LuaValue::Boolean(set)) => Ok(set),
            Some(_) => bail!("{file}: `{name}` is true or false"),
        }
    };
    let http = flag("http")?;
    let store = flag("store")?;
    let allow_private = flag("allow_private")?;
    for (set, name) in [(http, "http"), (store, "store")] {
        if !set && reaches(source, name).map_err(|e| anyhow!("{file}: {e}"))? {
            bail!("{file}: it reaches for ctx.{name}; declare it with `{name} = true`");
        }
    }
    let scope = match text(module, "scope") {
        None => MapScope::Chapter,
        Some(scope) => MapScope::parse(&scope).map_err(|e| anyhow!("{file}: {e}"))?,
    };
    let params = match get(module, "params").map_err(|e| anyhow!("{file}: {e}"))? {
        None => Value::Object(Map::new()),
        Some(value) => vm
            .object_from_lua(&value)
            .map_err(|e| anyhow!("{file}: {e}"))?,
    };
    if !params.is_object() {
        bail!("{file}: params is a table of named values");
    }
    let summary = match get(module, "summary").map_err(|e| anyhow!("{file}: {e}"))? {
        None => String::new(),
        Some(LuaValue::String(s)) => s.to_string_lossy(),
        Some(_) => bail!("{file}: summary is a string"),
    };
    let tags = match get(module, "tags").map_err(|e| anyhow!("{file}: {e}"))? {
        None => Vec::new(),
        Some(LuaValue::Table(list)) => {
            let mut tags = Vec::new();
            for item in list.sequence_values::<LuaValue>() {
                match item.map_err(|e| anyhow!("{file}: {e}"))? {
                    LuaValue::String(tag) if !tag.to_string_lossy().is_empty() => {
                        tags.push(tag.to_string_lossy())
                    }
                    _ => bail!("{file}: tags is a list of words"),
                }
            }
            tags
        }
        Some(_) => bail!("{file}: tags is a list of words"),
    };
    let jumps = read_jumps(file, module, step)?;
    let code =
        tokens::hash_stripped(source, &["summary", "tags"]).map_err(|e| anyhow!("{file}: {e}"))?;
    Ok(Script {
        id: format!("{}/{}", meta.package, stem(file)),
        package: meta.package.to_owned(),
        version: meta.version.map(str::to_owned),
        hash: meta.hash,
        stem: stem(file).to_owned(),
        file: file.to_owned(),
        point: point.to_owned(),
        step,
        hooks: present,
        scope,
        params,
        summary,
        tags,
        http,
        store,
        allow_private,
        jumps,
        code,
        parts,
    })
}

fn read_jumps(file: &str, module: &mlua::Table, from: StepId) -> Result<Vec<Jump>> {
    let Some(value) = get(module, "jumps").map_err(|e| anyhow!("{file}: {e}"))? else {
        return Ok(Vec::new());
    };
    let LuaValue::Table(list) = value else {
        bail!("{file}: jumps is a list of tables");
    };
    let mut out = Vec::new();
    for item in list.sequence_values::<LuaValue>() {
        let LuaValue::Table(entry) = item.map_err(|e| anyhow!("{file}: {e}"))? else {
            bail!("{file}: each jump is a table with `to`, optional `scope`, and optional `times`");
        };
        let to_text = text(&entry, "to").ok_or_else(|| anyhow!("{file}: jump needs `to`"))?;
        let to: StepId = to_text
            .parse()
            .map_err(|e: String| anyhow!("{file}: jump target: {e}"))?;
        let scope = match text(&entry, "scope").as_deref() {
            None | Some("chapter") => Scope::Chapter,
            Some("part") => Scope::Part,
            Some(other) => bail!("{file}: jump scope is \"chapter\" or \"part\", not {other:?}"),
        };
        if scope == Scope::Part && !crate::decl::decl(to).part_job {
            bail!("{file}: jump to {to} cannot use scope \"part\" because {to} runs on a chapter");
        }
        let times = match get(&entry, "times").map_err(|e| anyhow!("{file}: {e}"))? {
            None => 1,
            Some(LuaValue::Integer(n)) if n >= 1 => n as u32,
            Some(_) => bail!("{file}: jump `times` is a positive integer"),
        };
        out.push(Jump {
            from,
            to,
            scope,
            times,
        });
    }
    Ok(out)
}
