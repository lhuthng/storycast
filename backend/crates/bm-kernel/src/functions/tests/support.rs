//! Shared fixtures and call helpers for the functions tests.

use super::*;
use crate::lua::{Context, Fault, Said};
use serde_json::json;
use std::cell::RefCell;

pub(super) const STEP_MODULE: &str = r#"
-- The kernel's own tidy-up.
return {
  point  = "crawl.clean",
  params = { max = 3 },
  pre    = function(ctx, input) return input end,
  post   = function(ctx, output, input) return output end,
}
"#;

pub(super) const HOOK_MODULE: &str = r#"return { point = "crawl.clean.post", post = function(ctx, output, input) return output end }"#;

pub(super) const FIRST: &str =
    r#"return { point = "crawl.clean", pre = function(ctx, input) return input end }"#;

pub(super) const PROGRAM: &str =
    r#"return { point = "crawl.fetch", program = function(ctx, input) return { pages = {} } end }"#;
pub(super) const PROGRAM_OTHER: &str = r#"return { point = "crawl.fetch", program = function(ctx, input) return { pages = { 1 } } end }"#;

/// An origins tree in a temporary folder.
pub(super) struct Tree {
    pub(super) root: tempfile::TempDir,
}

impl Tree {
    pub(super) fn new() -> Tree {
        Tree {
            root: tempfile::tempdir().unwrap(),
        }
    }

    /// An origin whose manifest lists `files`, each written under it.
    pub(super) fn origin(&self, kind: OriginKind, name: &str, files: &[(&str, &str)]) -> Origin {
        let listed: Vec<String> = files.iter().map(|(path, _)| format!("{path:?}")).collect();
        let manifest = format!(
            "return {{ name = {name:?}, version = \"1.0.0\", functions = {{{}}} }}",
            listed.join(", ")
        );
        let origin = self.origin_with(kind, name, &manifest);
        for (path, source) in files {
            self.file(&origin, path, source);
        }
        origin
    }

    pub(super) fn origin_with(&self, kind: OriginKind, name: &str, manifest: &str) -> Origin {
        let dir = match kind {
            OriginKind::Core => self.root.path().join("core"),
            OriginKind::Crawler => self.root.path().join("crawlers").join(name),
            OriginKind::Adapter => self.root.path().join("adapters").join(name),
            OriginKind::Pack => self.root.path().join("packs").join(name),
            OriginKind::Model => self.root.path().join("engines").join(name),
            OriginKind::Workspace => self.root.path().join("workspaces").join(name),
        };
        std::fs::create_dir_all(dir.join("functions")).unwrap();
        let file = if kind == OriginKind::Model {
            "model.lua"
        } else {
            "manifest.lua"
        };
        std::fs::write(dir.join(file), manifest).unwrap();
        Origin {
            kind,
            name: name.to_owned(),
            dir: dir.clone(),
            manifest: dir.join(file),
        }
    }

    pub(super) fn file(&self, origin: &Origin, path: &str, source: &str) {
        let at = origin.dir.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, source).unwrap();
    }
}

pub(super) fn said() -> Rc<RefCell<Said>> {
    Rc::new(RefCell::new(Said::default()))
}

pub(super) fn context<'a>(params: &'a Value, input: &'a Value) -> Context<'a> {
    Context {
        stage: "crawl",
        step: "crawl.clean",
        scope: "chapter",
        unit: "chapter test",
        part: None,
        attempt: 1,
        params,
        input,
        artifacts: input,
        model: &Value::Null,
        book: &Value::Null,
        vocab: &Value::Null,
        settings: &Value::Null,
        feedback: &[],
        seed: 1,
    }
}

pub(super) fn part(function: &Function, hook: Hook) -> mlua::Function {
    match hook {
        Hook::Pre => function.parts.pre.clone(),
        Hook::Request => function.parts.request.clone(),
        Hook::Post => function.parts.post.clone(),
        Hook::Gate => function.parts.gate.clone(),
        Hook::Prompt => match &function.parts.prompt {
            Some(Prompt::Built(f)) => Some(f.clone()),
            _ => None,
        },
    }
    .unwrap_or_else(|| panic!("{} has no {hook} part", function.id))
}

/// Calls a function's part the way the runner does, and returns what it said.
pub(super) fn call(
    pool: &Pool,
    function: &Function,
    hook: Hook,
    args: &[Value],
) -> Result<Option<Value>, Fault> {
    let vm = pool.vm(function);
    let input = json!({ "text": "a" });
    let ctx = vm.context(&context(&function.params, &input), &said())?;
    let mut all = vec![ctx];
    all.extend(
        args.iter()
            .map(|arg| vm.to_lua(arg))
            .collect::<Result<Vec<_>, _>>()?,
    );
    vm.call(&part(function, hook), all)?
        .map(|back| vm.from_lua(&back))
        .transpose()
}

pub(super) fn ids(pool: &Pool, hook: Hook) -> Vec<String> {
    pool.chain(StepId::CrawlClean, hook)
        .iter()
        .map(|f| f.id.clone())
        .collect()
}
