use super::*;
use crate::lua::{Context, Said};
use serde_json::json;
use std::cell::RefCell;

const STEP_MODULE: &str = r#"
-- The kernel's own tidy-up.
return {
  point  = "crawl.clean",
  params = { max = 3 },
  pre    = function(ctx, input) return input end,
  post   = function(ctx, output, input) return output end,
}
"#;

const HOOK_MODULE: &str = r#"return { point = "crawl.clean.post", post = function(ctx, output, input) return output end }"#;

const FIRST: &str =
    r#"return { point = "crawl.clean", pre = function(ctx, input) return input end }"#;

const PROGRAM: &str =
    r#"return { point = "crawl.fetch", program = function(ctx, input) return { pages = {} } end }"#;
const PROGRAM_OTHER: &str = r#"return { point = "crawl.fetch", program = function(ctx, input) return { pages = { 1 } } end }"#;

/// An origins tree in a temporary folder.
struct Tree {
    root: tempfile::TempDir,
}

impl Tree {
    fn new() -> Tree {
        Tree {
            root: tempfile::tempdir().unwrap(),
        }
    }

    /// An origin whose manifest lists `files`, each written under it.
    fn origin(&self, kind: OriginKind, name: &str, files: &[(&str, &str)]) -> Origin {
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

    fn origin_with(&self, kind: OriginKind, name: &str, manifest: &str) -> Origin {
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

    fn file(&self, origin: &Origin, path: &str, source: &str) {
        let at = origin.dir.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, source).unwrap();
    }
}

fn said() -> Rc<RefCell<Said>> {
    Rc::new(RefCell::new(Said::default()))
}

fn context<'a>(params: &'a Value, input: &'a Value) -> Context<'a> {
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
        book: &Value::Null,
        settings: &Value::Null,
        feedback: &[],
        seed: 1,
    }
}

fn part(function: &Function, hook: Hook) -> mlua::Function {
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
fn call(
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

fn ids(pool: &Pool, hook: Hook) -> Vec<String> {
    pool.chain(StepId::CrawlClean, hook)
        .iter()
        .map(|f| f.id.clone())
        .collect()
}

#[test]
fn a_module_that_names_a_step_attaches_each_of_its_parts() {
    let tree = Tree::new();
    let origins = [tree.origin(
        OriginKind::Core,
        "core",
        &[("functions/tidy.lua", STEP_MODULE)],
    )];
    let pool = Pool::load(&origins, &json!({})).unwrap();
    let f = &pool.chain(StepId::CrawlClean, Hook::Pre)[0];
    assert_eq!(f.id, "core:core/tidy");
    assert_eq!(f.kind, OriginKind::Core);
    assert_eq!(f.origin, 0);
    assert_eq!(f.step, StepId::CrawlClean);
    assert_eq!(f.scope, MapScope::Chapter);
    assert_eq!(f.params, json!({ "max": 3 }));
    assert_eq!(f.provides, json!({}));
    assert_eq!(f.needs, json!({}));
    assert_eq!(f.code, tokens::hash(STEP_MODULE).unwrap());
    assert_eq!(pool.chain(StepId::CrawlClean, Hook::Post).len(), 1);
    assert!(pool.chain(StepId::CrawlClean, Hook::Gate).is_empty());
    assert!(pool.chain(StepId::CrawlClean, Hook::Prompt).is_empty());
    assert!(pool.chain(StepId::CrawlClean, Hook::Request).is_empty());
    assert_eq!(pool.functions().len(), 1);
    assert!(pool.function("core:core/tidy").is_some());
    assert!(pool.function("core:core/nothing").is_none());
    assert_eq!(pool.origins(), origins.as_slice());

    // The parts run, and get the call's context.
    let input = json!({ "text": "a" });
    assert_eq!(
        call(&pool, f, Hook::Pre, std::slice::from_ref(&input)).unwrap(),
        Some(input.clone())
    );
    assert_eq!(
        call(&pool, f, Hook::Post, &[input.clone(), input.clone()]).unwrap(),
        Some(input)
    );
}

#[test]
fn a_module_that_names_a_hook_holds_that_part_only() {
    let tree = Tree::new();
    let origins = [tree.origin(
        OriginKind::Core,
        "core",
        &[("functions/split.lua", HOOK_MODULE)],
    )];
    let pool = Pool::load(&origins, &json!({})).unwrap();
    assert_eq!(ids(&pool, Hook::Post), ["core:core/split"]);
    assert!(ids(&pool, Hook::Pre).is_empty());
    assert_eq!(
        pool.function("core:core/split").unwrap().step,
        StepId::CrawlClean
    );
    let sub = tree.origin(
        OriginKind::Pack,
        "isekai",
        &[("functions/mark/sounds.lua", HOOK_MODULE)],
    );
    let pool = Pool::load(&[sub], &json!({})).unwrap();
    assert_eq!(ids(&pool, Hook::Post), ["pack:isekai/mark/sounds"]);
}

#[test]
fn a_module_says_its_scope_what_it_provides_and_what_it_needs() {
    let tree = Tree::new();
    let origins = [tree.origin(
        OriginKind::Pack,
        "isekai",
        &[(
            "functions/mark.lua",
            r#"
return {
  point    = "digest.staging",
  scope    = "line",
  provides = { token = { "laugh", "sigh" } },
  needs    = { control = { "seed" }, bible = { "voice.gender" } },
  params   = { max_per_line = 3 },
  post     = function(ctx, line) return line end,
  gate     = function(ctx, part) return { action = "next" } end,
}
"#,
        )],
    )];
    let pool = Pool::load(&origins, &json!({})).unwrap();
    let f = pool.function("pack:isekai/mark").unwrap();
    assert_eq!(f.scope, MapScope::Line);
    assert_eq!(f.provides, json!({ "token": ["laugh", "sigh"] }));
    assert_eq!(
        f.needs,
        json!({ "control": ["seed"], "bible": ["voice.gender"] })
    );
    assert_eq!(f.params, json!({ "max_per_line": 3 }));
    assert_eq!(pool.chain(StepId::DigestStaging, Hook::Post).len(), 1);
    assert_eq!(pool.chain(StepId::DigestStaging, Hook::Gate).len(), 1);
    assert_eq!(
        call(&pool, f, Hook::Gate, &[json!({ "lines": [] })]).unwrap(),
        Some(json!({ "action": "next" }))
    );
}

#[test]
fn a_prompt_part_is_fixed_or_built() {
    let tree = Tree::new();
    let origins = [
        tree.origin(
            OriginKind::Adapter,
            "vi-VN",
            &[(
                "functions/rules.lua",
                r#"return { point = "digest.repair", prompt = { { name = "names", order = 20, text = "A fixed label is a name." } } }"#,
            )],
        ),
        tree.origin(
            OriginKind::Pack,
            "isekai",
            &[(
                "functions/teach.lua",
                r#"
local SOUNDS = { laugh = "ha ha" }
return {
  point = "digest.repair.prompt",
  prompt = function(ctx)
    local blocks = {}
    for class, written in pairs(SOUNDS) do
      table.insert(blocks, { name = "written_" .. class, order = 70, text = written })
    end
    return blocks
  end,
}
"#,
            )],
        ),
    ];
    let pool = Pool::load(&origins, &json!({})).unwrap();
    let fixed = pool.function("adapter:vi-VN/rules").unwrap();
    assert_eq!(
        fixed.parts.prompt,
        Some(Prompt::Fixed(vec![Block {
            name: "names".to_owned(),
            order: 20,
            text: "A fixed label is a name.".to_owned(),
        }]))
    );
    assert!(fixed.parts.pre.is_none());
    let built = pool.function("pack:isekai/teach").unwrap();
    assert!(matches!(built.parts.prompt, Some(Prompt::Built(_))));
    assert_eq!(
        call(&pool, built, Hook::Prompt, &[]).unwrap(),
        Some(json!([{ "name": "written_laugh", "order": 70, "text": "ha ha" }]))
    );
    assert_eq!(pool.chain(StepId::DigestRepair, Hook::Prompt).len(), 2);
}

#[test]
fn what_does_not_load_says_which_file_and_why() {
    for (source, why) in [
        ("return {", "functions/f.lua: syntax error"),
        (
            "return 1",
            "functions/f.lua: a function file returns a table",
        ),
        ("return { pre = function() end }", "names its point"),
        (
            r#"return { point = "crawl.nothing", pre = function() end }"#,
            "is neither a step nor a point",
        ),
        (
            r#"return { point = "crawl.clean", prompt = {} }"#,
            "crawl.clean has no prompt hook",
        ),
        (
            r#"return { point = "crawl.clean.post", post = function() end, pre = function() end }"#,
            "holds that part only",
        ),
        (
            r#"return { point = "crawl.clean", pre = 7 }"#,
            "the pre part is a function",
        ),
        (
            r#"return { point = "crawl.clean" }"#,
            "the module holds no part",
        ),
        (
            r#"return { point = "crawl.clean", scope = "page", pre = function() end }"#,
            "scope is \"chapter\", \"line\" or \"token\", not \"page\"",
        ),
        (
            r#"return { point = "crawl.clean", params = 3, pre = function() end }"#,
            "params is a table of named values",
        ),
        (
            r#"return { point = "digest.repair", prompt = { { name = "x" } } }"#,
            "prompt is a list of blocks with name, order and text",
        ),
    ] {
        let tree = Tree::new();
        let origins = [tree.origin(OriginKind::Core, "core", &[("functions/f.lua", source)])];
        let err = Pool::load(&origins, &json!({})).unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains(why), "{source}: {err}");
    }
    for (manifest, listed, why) in [
        (
            r#"return { name = "core", functions = { "functions/f.lua", "functions/f.lua" } }"#,
            true,
            "core:core/f is listed twice",
        ),
        (
            r#"return { name = "core", functions = { "../f.lua" } }"#,
            true,
            "a function file is named by its path inside its origin, under functions/",
        ),
        (
            r#"return { name = "core", functions = { "functions/nope.lua" } }"#,
            true,
            "No such file",
        ),
        ("return {}", false, "the manifest names itself"),
        ("return 1", false, "the manifest returns a table"),
        (
            r#"return { name = "core", functions = 3 }"#,
            false,
            "`functions` is a list of file names",
        ),
        (
            r#"return { name = "core", functions = { 3 } }"#,
            false,
            "`functions` lists file names",
        ),
        ("return { name = ", false, "manifest.lua: syntax error"),
    ] {
        let tree = Tree::new();
        let origin = tree.origin_with(OriginKind::Core, "core", manifest);
        if listed {
            tree.file(&origin, "functions/f.lua", FIRST);
        }
        let err = Pool::load(&[origin], &json!({})).unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains(why), "{manifest}: {err}");
    }
}

#[test]
fn chains_run_in_origin_order_and_then_in_manifest_order() {
    let tree = Tree::new();
    let workspace = tree.origin_with(
        OriginKind::Workspace,
        "mybook",
        "return { name = \"mybook\" }",
    );
    tree.file(&workspace, "functions/g.lua", FIRST);
    tree.file(&workspace, "functions/h.lua", HOOK_MODULE);
    let workspace = tree.origin(
        OriginKind::Workspace,
        "mybook",
        &[("functions/g.lua", FIRST), ("functions/h.lua", HOOK_MODULE)],
    );
    let origins = [
        tree.origin(
            OriginKind::Core,
            "core",
            &[("functions/a.lua", FIRST), ("functions/b.lua", FIRST)],
        ),
        tree.origin(OriginKind::Crawler, "site", &[("functions/c.lua", FIRST)]),
        tree.origin(OriginKind::Adapter, "vi-VN", &[("functions/d.lua", FIRST)]),
        tree.origin(OriginKind::Pack, "isekai", &[("functions/e.lua", FIRST)]),
        tree.origin(OriginKind::Model, "vieneu", &[("functions/f.lua", FIRST)]),
        workspace,
    ];
    let pool = Pool::load(&origins, &json!({})).unwrap();
    assert_eq!(
        ids(&pool, Hook::Pre),
        [
            "core:core/a",
            "core:core/b",
            "crawler:site/c",
            "adapter:vi-VN/d",
            "pack:isekai/e",
            "model:vieneu/f",
            "workspace:mybook/g",
        ]
    );
    assert_eq!(ids(&pool, Hook::Post), ["workspace:mybook/h"]);
    assert_eq!(pool.functions().len(), 8);
    // A workspace without a manifest attaches nothing.
    let bare = Origin {
        kind: OriginKind::Workspace,
        name: "bare".to_owned(),
        dir: tree.root.path().join("nowhere"),
        manifest: tree.root.path().join("nowhere").join("manifest.lua"),
    };
    let pool = Pool::load(
        &[tree.origin(OriginKind::Core, "core", &[]), bare],
        &json!({}),
    )
    .unwrap();
    assert!(pool.chain(StepId::CrawlClean, Hook::Pre).is_empty());
}

#[test]
fn what_an_origin_ships_unlisted_is_opt_in() {
    let tree = Tree::new();
    let core = tree.origin(OriginKind::Core, "core", &[("functions/a.lua", FIRST)]);
    tree.file(&core, "functions/extra.lua", FIRST);
    tree.file(
        &core,
        "functions/lib/shout.lua",
        "return { shout = function(text) return text:upper() end }",
    );
    tree.file(
        &core,
        "functions/lib/plain.lua",
        "return function(text) return text end",
    );
    let pool = Pool::load(std::slice::from_ref(&core), &json!({})).unwrap();
    assert_eq!(ids(&pool, Hook::Pre), ["core:core/a"]);
    assert!(pool.function("core:core/extra").is_some());
    assert_eq!(pool.functions().len(), 2);
    // It attaches when a binding adds it, where the last origin stands.
    let pool = Pool::load(
        std::slice::from_ref(&core),
        &json!({ "crawl.clean.pre": { "add": [{ "use": "core:core/extra" }] } }),
    )
    .unwrap();
    assert_eq!(ids(&pool, Hook::Pre), ["core:core/a", "core:core/extra"]);

    // An unlisted function that does not load is still an error.
    let core = tree.origin(OriginKind::Core, "core", &[]);
    tree.file(
        &core,
        "functions/broken.lua",
        r#"return { point = "crawl.clean", pre = 7 }"#,
    );
    let err = Pool::load(std::slice::from_ref(&core), &json!({})).unwrap_err();
    let err = format!("{err:#}");
    assert!(
        err.contains("functions/broken.lua: the pre part is a function"),
        "{err}"
    );
    // So is a manifest that lists a library.
    let core = tree.origin(
        OriginKind::Core,
        "core",
        &[(
            "functions/lib/shout.lua",
            "return { shout = function(text) return text:upper() end }",
        )],
    );
    let err = Pool::load(std::slice::from_ref(&core), &json!({})).unwrap_err();
    let err = format!("{err:#}");
    assert!(
        err.contains("functions/lib/shout.lua: a function names its point"),
        "{err}"
    );
}

#[test]
fn bindings_disable_replace_and_add() {
    let tree = Tree::new();
    let core = tree.origin(
        OriginKind::Core,
        "core",
        &[("functions/a.lua", FIRST), ("functions/b.lua", FIRST)],
    );
    let workspace = tree.origin_with(
        OriginKind::Workspace,
        "mybook",
        "return { name = \"mybook\" }",
    );
    tree.file(&workspace, "functions/mine.lua", FIRST);
    tree.file(
        &workspace,
        "functions/gate.lua",
        r#"return { point = "crawl.clean.gate", gate = function(ctx, output) return { action = "next" } end }"#,
    );
    let origins = [core, workspace];
    let load = |bindings: Value| Pool::load(&origins, &bindings);

    let pool = load(json!({})).unwrap();
    assert_eq!(ids(&pool, Hook::Pre), ["core:core/a", "core:core/b"]);

    // An added function runs where the last origin stands.
    let pool = load(json!({ "crawl.clean.pre": { "add": [{ "use": "workspace:mybook/mine" }] } }))
        .unwrap();
    assert_eq!(
        ids(&pool, Hook::Pre),
        ["core:core/a", "core:core/b", "workspace:mybook/mine"]
    );

    // A replacement runs where what it replaced did.
    let pool = load(json!({ "crawl.clean.pre": { "replace": [{ "use": "workspace:mybook/mine", "for": "core:core/b" }] } }))
        .unwrap();
    assert_eq!(
        ids(&pool, Hook::Pre),
        ["core:core/a", "workspace:mybook/mine"]
    );

    // Disabling and adding the same function moves it to the end.
    let pool = load(json!({ "crawl.clean.pre": { "disable": ["core:core/a"], "add": [{ "use": "core:core/a" }] } }))
        .unwrap();
    assert_eq!(ids(&pool, Hook::Pre), ["core:core/b", "core:core/a"]);

    // One point is not another.
    let pool = load(json!({
        "crawl.clean.pre": { "disable": ["core:core/a"] },
        "crawl.clean.gate": { "add": [{ "use": "workspace:mybook/gate" }] },
    }))
    .unwrap();
    assert_eq!(ids(&pool, Hook::Pre), ["core:core/b"]);
    assert_eq!(ids(&pool, Hook::Gate), ["workspace:mybook/gate"]);

    for (bindings, why) in [
        (json!([]), "settings.bindings is an object"),
        (json!({ "bogus": {} }), "a point is written stage.step.hook"),
        (
            json!({ "crawl.clean.nothing": {} }),
            "there is no \"nothing\" hook",
        ),
        (
            json!({ "crawl.clean.prompt": {} }),
            "crawl.clean has no prompt hook",
        ),
        (json!({ "crawl.clean.pre": [] }), "the moves are an object"),
        (
            json!({ "crawl.clean.pre": { "disable": ["core:core/nope"] } }),
            "disable names \"core:core/nope\", which is not attached at crawl.clean.pre",
        ),
        (
            json!({ "crawl.clean.pre": { "replace": [{ "use": "core:core/b", "for": "core:core/nope" }] } }),
            "replace names \"core:core/nope\", which is not attached at crawl.clean.pre",
        ),
        (
            json!({ "crawl.clean.pre": { "replace": [{ "for": "core:core/b" }] } }),
            "each move has a `use`",
        ),
        (
            json!({ "crawl.clean.pre": { "add": [{ "use": "workspace:mybook/nope" }] } }),
            "no function has the id \"workspace:mybook/nope\"",
        ),
        (
            json!({ "crawl.clean.pre": { "add": [{ "use": "workspace:mybook/gate" }] } }),
            "has no pre part",
        ),
        (
            json!({ "crawl.clean.pre": { "add": [{ "use": "core:core/a" }] } }),
            "add names \"core:core/a\", which is already attached at crawl.clean.pre",
        ),
        (
            json!({ "crawl.clean.pre": { "disable": "core:core/a" } }),
            "`disable` is a list of names",
        ),
        (
            json!({ "crawl.clean.pre": { "add": ["core:core/a"] } }),
            "`add` is a list of tables",
        ),
    ] {
        let err = load(bindings.clone()).unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains(why), "{bindings}: {err}");
    }
}

#[test]
fn the_implementation_follows_the_code_the_parameters_and_the_chain() {
    let tree = Tree::new();
    let plain = r#"return { point = "crawl.clean", params = { max = 3 }, pre = function(ctx, input) return input end }"#;
    let core = tree.origin(OriginKind::Core, "core", &[("functions/a.lua", FIRST)]);
    let commented = tree.origin_with(
        OriginKind::Core,
        "core",
        "return { name = \"core\", functions = { \"functions/a.lua\" } }",
    );
    tree.file(
        &commented,
        "functions/a.lua",
        &format!("-- a note\n{plain}\n-- another"),
    );

    let a = Pool::load(std::slice::from_ref(&core), &json!({})).unwrap();
    let b = Pool::load(&[commented], &json!({})).unwrap();
    assert_eq!(
        a.implementation(StepId::CrawlClean, 1),
        b.implementation(StepId::CrawlClean, 1)
    );
    assert_ne!(
        a.implementation(StepId::CrawlClean, 1),
        a.implementation(StepId::CrawlClean, 2)
    );

    let changed = tree.origin(OriginKind::Core, "core", &[(
        "functions/a.lua",
        r#"return { point = "crawl.clean", params = { max = 4 }, pre = function(ctx, input) return input end }"#,
    )]);
    let c = Pool::load(&[changed], &json!({})).unwrap();
    assert_ne!(
        a.implementation(StepId::CrawlClean, 1),
        c.implementation(StepId::CrawlClean, 1)
    );
    // Another step's chain is not touched by what hangs on this one.
    assert_eq!(
        a.implementation(StepId::DigestRepair, 1),
        c.implementation(StepId::DigestRepair, 1)
    );

    let workspace = tree.origin_with(
        OriginKind::Workspace,
        "mybook",
        "return { name = \"mybook\" }",
    );
    tree.file(&workspace, "functions/mine.lua", HOOK_MODULE);
    let d = Pool::load(
        &[core.clone(), workspace],
        &json!({ "crawl.clean.post": { "add": [{ "use": "workspace:mybook/mine" }] } }),
    )
    .unwrap();
    assert_ne!(
        a.implementation(StepId::CrawlClean, 1),
        d.implementation(StepId::CrawlClean, 1)
    );
}

#[test]
fn a_function_may_require_a_library_of_its_own_origin() {
    let tree = Tree::new();
    let core = tree.origin(OriginKind::Core, "core", &[(
        "functions/use.lua",
        r#"
local join = require("lib/join")
return { point = "crawl.clean", pre = function(ctx, input) return { text = join(input.paragraphs) } end }
"#,
    )]);
    tree.file(
        &core,
        "functions/lib/join.lua",
        "return function(parts) return table.concat(parts, '\\n') end",
    );
    let pool = Pool::load(&[core], &json!({})).unwrap();
    let f = pool.function("core:core/use").unwrap();
    assert_eq!(
        call(
            &pool,
            f,
            Hook::Pre,
            &[json!({ "paragraphs": ["one", "two"] })]
        )
        .unwrap(),
        Some(json!({ "text": "one\ntwo" }))
    );
    // A library that is not there is an error at the call, naming the require.
    let core = tree.origin(OriginKind::Core, "core", &[(
        "functions/lost.lua",
        r#"return { point = "crawl.clean", pre = function(ctx, input) require("lib/nope") end }"#,
    )]);
    let pool = Pool::load(&[core], &json!({})).unwrap();
    let f = pool.function("core:core/lost").unwrap();
    let err = call(&pool, f, Hook::Pre, &[json!({})]).unwrap_err();
    assert!(
        matches!(err, Fault::Ran(ref m) if m.contains("require(\"lib/nope\")")),
        "{err}"
    );
}

#[test]
fn a_script_step_takes_its_program_from_the_function_at_that_step() {
    let tree = Tree::new();
    let origins = [tree.origin(
        OriginKind::Crawler,
        "tiny",
        &[("functions/fetch.lua", PROGRAM)],
    )];
    let pool = Pool::load(&origins, &json!({})).unwrap();
    let program = pool.program(StepId::CrawlFetch).unwrap();
    assert_eq!(program.id, "crawler:tiny/fetch");
    assert!(program.parts.program.is_some());
    assert!(pool.chain(StepId::CrawlFetch, Hook::Post).is_empty());
    assert!(pool.program(StepId::CrawlExtract).is_none());
    let first = pool.implementation(StepId::CrawlFetch, 1);
    let other = tree.origin(
        OriginKind::Crawler,
        "tiny",
        &[("functions/fetch.lua", PROGRAM_OTHER)],
    );
    let other = Pool::load(&[other], &json!({})).unwrap();
    assert_ne!(first, other.implementation(StepId::CrawlFetch, 1));
}

#[test]
fn the_last_origin_s_program_wins_and_two_in_one_origin_are_an_error() {
    let tree = Tree::new();
    let crawler = tree.origin(
        OriginKind::Crawler,
        "tiny",
        &[("functions/fetch.lua", PROGRAM)],
    );
    let workspace = tree.origin(
        OriginKind::Workspace,
        "mybook",
        &[("functions/mine.lua", PROGRAM_OTHER)],
    );
    let pool = Pool::load(&[crawler, workspace], &json!({})).unwrap();
    assert_eq!(
        pool.program(StepId::CrawlFetch).unwrap().id,
        "workspace:mybook/mine"
    );
    let crawler = tree.origin(
        OriginKind::Crawler,
        "tiny",
        &[
            ("functions/a.lua", PROGRAM),
            ("functions/b.lua", PROGRAM_OTHER),
        ],
    );
    let err = Pool::load(&[crawler], &json!({})).unwrap_err();
    assert_eq!(
        err.to_string(),
        "two programs for crawl.fetch: crawler:tiny/a and crawler:tiny/b"
    );
}

#[test]
fn a_program_beside_a_hook_or_outside_a_script_step_is_an_error() {
    for (source, why) in [
        (
            r#"return { point = "crawl.fetch.post", post = function() end, program = function() end }"#,
            "functions/fetch.lua: only a module whose point names a script step holds a program",
        ),
        (
            r#"return { point = "crawl.clean", program = function() end }"#,
            "functions/fetch.lua: only a module whose point names a script step holds a program",
        ),
        (
            r#"return { point = "crawl.fetch", program = "no" }"#,
            "functions/fetch.lua: the program part is a function",
        ),
    ] {
        let tree = Tree::new();
        let origins = [tree.origin(
            OriginKind::Crawler,
            "tiny",
            &[("functions/fetch.lua", source)],
        )];
        let err = Pool::load(&origins, &json!({})).unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains(why), "{source}: {err}");
    }
}

#[test]
fn reaching_for_a_host_call_without_declaring_it_fails_at_load() {
    let tree = Tree::new();
    let needs = r#"return { point = "crawl.fetch", program = function(ctx) return ctx.http.get("https://e.com/") end }"#;
    let origins = [tree.origin(
        OriginKind::Crawler,
        "tiny",
        &[("functions/fetch.lua", needs)],
    )];
    let err = Pool::load(&origins, &json!({})).unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "functions/fetch.lua: it reaches for ctx.http; declare it with `http = true`"
    );
    let allowed = r#"return { point = "crawl.fetch", http = true, program = function(ctx) return ctx.http.get("https://e.com/") end }"#;
    let origins = [tree.origin(
        OriginKind::Crawler,
        "tiny",
        &[("functions/fetch.lua", allowed)],
    )];
    let pool = Pool::load(&origins, &json!({})).unwrap();
    let function = pool.function("crawler:tiny/fetch").unwrap();
    assert!(function.http);
    assert!(!function.store);
    let commented = r#"-- ctx.http
return { point = "crawl.fetch", program = function(ctx) return {} end }"#;
    let origins = [tree.origin(
        OriginKind::Crawler,
        "tiny",
        &[("functions/fetch.lua", commented)],
    )];
    assert!(Pool::load(&origins, &json!({})).is_ok());
    let bad = r#"return { point = "crawl.fetch", http = "yes", program = function() end }"#;
    let origins = [tree.origin(OriginKind::Crawler, "tiny", &[("functions/fetch.lua", bad)])];
    let err = Pool::load(&origins, &json!({})).unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "functions/fetch.lua: `http` is true or false"
    );
}

#[test]
fn a_point_reads_only_what_is_a_point() {
    assert_eq!(
        Point::parse("digest.staging.gate").unwrap(),
        Point {
            step: StepId::DigestStaging,
            hook: Hook::Gate
        }
    );
    assert_eq!(
        Point::parse("digest.staging.gate").unwrap().to_string(),
        "digest.staging.gate"
    );
    assert_eq!(
        Point::parse("render.speak.request").unwrap().hook,
        Hook::Request
    );
    for (text, why) in [
        ("digest.staging", "a point is written stage.step.hook"),
        ("digest.staging.middle", "there is no \"middle\" hook"),
        ("nothing.gate", "a point is written stage.step.hook"),
        ("crawl.clean.prompt", "has no prompt hook"),
        ("crawl.fetch.pre", "has no pre hook"),
        ("", "a point is written stage.step.hook"),
    ] {
        let err = Point::parse(text).unwrap_err();
        assert!(err.contains(why), "{text}: {err}");
    }
}
