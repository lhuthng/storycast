use super::*;
use crate::library::Library;
use crate::script::Point;
use crate::steps::Scope;
use serde_json::json;

const PRE: &str =
    r#"return { point = "crawl.clean", pre = function(ctx, input) return input end }"#;
const GATE: &str = r#"return { point = "crawl.clean.gate", gate = function(ctx, output) return { action = "next" } end }"#;
const PROMPT: &str = r#"return { point = "digest.bible", prompt = { { name = "how", order = 10, text = "x" } } }"#;

struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Rig {
        let rig = Rig {
            root: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(rig.core().join("functions")).unwrap();
        std::fs::create_dir_all(rig.workspace().join("functions")).unwrap();
        std::fs::create_dir_all(
            rig.root
                .path()
                .join("library")
                .join("scripts")
                .join("core")
                .join("1.0.0"),
        )
        .unwrap();
        rig
    }

    fn library(&self) -> Library {
        Library::open(&self.root.path().join("library"))
    }

    fn core(&self) -> std::path::PathBuf {
        self.root
            .path()
            .join("library")
            .join("scripts")
            .join("core")
            .join("1.0.0")
    }

    fn workspace(&self) -> std::path::PathBuf {
        self.root.path().join("workspace")
    }

    fn file(&self, dir: &std::path::Path, rel: &str, source: &str) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }

    fn core_script(&self, name: &str, source: &str) {
        self.file(&self.core(), &format!("functions/{name}.lua"), source);
    }

    fn workspace_script(&self, name: &str, source: &str) {
        self.file(&self.workspace(), &format!("functions/{name}.lua"), source);
    }

    fn package(&self, name: &str, version: &str, scripts: &[(&str, &str)]) {
        for (file, source) in scripts {
            self.file(
                &self
                    .root
                    .path()
                    .join("library")
                    .join("scripts")
                    .join(name)
                    .join(version),
                &format!("functions/{file}.lua"),
                source,
            );
        }
    }

    fn resolve(&self, recipe: Value, bindings: Value) -> Result<Chain> {
        Chain::resolve(&self.library(), &self.workspace(), None, &recipe, &bindings)
    }
}

fn point(text: &str) -> Point {
    Point::parse(text).unwrap()
}

fn ids(chain: &Chain, at: &Point) -> Vec<String> {
    chain
        .chain(at)
        .iter()
        .map(|entry| entry.script.id.clone())
        .collect()
}

fn orders(chain: &Chain, at: &Point) -> Vec<Option<i64>> {
    chain.chain(at).iter().map(|entry| entry.order).collect()
}

#[test]
fn core_comes_first_recipe_packages_by_order_and_workspace_last() {
    let rig = Rig::new();
    rig.core_script("core", PRE);
    rig.workspace_script("ws", PRE);
    for name in ["a", "b", "c", "d"] {
        rig.package(name, "1.0.0", &[(name, PRE)]);
    }
    let recipe = json!([
        "a",
        { "package": "b", "order": 20 },
        { "package": "c", "order": 10 },
        { "package": "d", "order": 10 },
    ]);
    let chain = rig.resolve(recipe, json!({})).unwrap();
    let at = point("crawl.clean.pre");
    assert_eq!(
        ids(&chain, &at),
        ["core/core", "a/a", "c/c", "d/d", "b/b", "workspace/ws"]
    );
    assert_eq!(
        orders(&chain, &at),
        [None, Some(1), Some(10), Some(10), Some(20), None]
    );
    assert_eq!(chain.scripts().len(), 6);
}

#[test]
fn ties_keep_list_position_and_order_defaults_to_position() {
    let rig = Rig::new();
    rig.package("a", "1.0.0", &[("a", PRE)]);
    rig.package("b", "1.0.0", &[("b", PRE)]);
    rig.package("c", "1.0.0", &[("c", PRE)]);
    let chain = rig
        .resolve(
            json!([
                { "package": "b", "order": 1 },
                "a",
                { "package": "c", "order": 0 },
            ]),
            json!({}),
        )
        .unwrap();
    let at = point("crawl.clean.pre");
    // c (order 0) first; then b and a tie on 1, and b is earlier in the list.
    assert_eq!(ids(&chain, &at), ["c/c", "b/b", "a/a"]);
    assert_eq!(orders(&chain, &at), [Some(0), Some(1), Some(2)]);

    let chain = rig
        .resolve(json!(["a", { "package": "b", "order": -5 }]), json!({}))
        .unwrap();
    assert_eq!(ids(&chain, &at), ["b/b", "a/a"]);
}

#[test]
fn a_recipe_picks_an_exact_version() {
    let rig = Rig::new();
    rig.package("p", "1.0.0", &[("a", PRE)]);
    rig.package(
        "p",
        "2.0.0",
        &[(
            "a",
            r#"return { point = "crawl.clean", summary = "two", pre = function(ctx, input) return input end }"#,
        )],
    );
    let chain = rig
        .resolve(json!([{ "package": "p", "version": "2.0.0" }]), json!({}))
        .unwrap();
    let entry = &chain.chain(&point("crawl.clean.pre"))[0];
    assert_eq!(entry.script.id, "p/a");
    assert_eq!(entry.script.version.as_deref(), Some("2.0.0"));
    assert_eq!(entry.script.summary, "two");
    let packages = rig.library().packages().unwrap();
    let two = packages
        .iter()
        .find(|package| package.name == "p" && package.version == "2.0.0")
        .unwrap();
    assert_eq!(entry.script.hash, Some(two.hash));
}

#[test]
fn unknown_packages_versions_and_bad_recipes_fail_clearly() {
    let rig = Rig::new();
    rig.package("p", "1.0.0", &[("a", PRE)]);
    for (recipe, why) in [
        (json!(["nope"]), "no script package \"nope\""),
        (
            json!([{ "package": "p", "version": "9.9.9" }]),
            "has no version \"9.9.9\"",
        ),
        (json!(["p", "p"]), "package \"p\" is selected twice"),
        (json!({}), "settings.scripts is a list of packages"),
        (json!([3]), "each entry is a package name or a table"),
        (json!([{}]), "each entry names a `package`"),
        (
            json!([{ "package": "p", "order": "first" }]),
            "`order` is a whole number",
        ),
        (
            json!([{ "package": "p", "when": 1 }]),
            "unknown field \"when\"",
        ),
        (
            json!([{ "package": "p", "version": 2 }]),
            "`version` is a name",
        ),
    ] {
        let err = format!("{:#}", rig.resolve(recipe.clone(), json!({})).unwrap_err());
        assert!(err.contains(why), "{recipe}: {err}");
    }
    // A package with several versions and no version chosen also fails clearly.
    rig.package("p", "2.0.0", &[("a", PRE)]);
    let err = format!("{:#}", rig.resolve(json!(["p"]), json!({})).unwrap_err());
    assert!(err.contains("has versions 1.0.0, 2.0.0"), "{err}");
}

#[test]
fn bindings_disable_and_replace_by_id() {
    let rig = Rig::new();
    rig.core_script("core", PRE);
    rig.workspace_script("ws", PRE);
    rig.package("p", "1.0.0", &[("p", PRE), ("gate", GATE)]);
    let recipe = json!(["p"]);
    let at = point("crawl.clean.pre");

    let chain = rig.resolve(recipe.clone(), json!({})).unwrap();
    assert_eq!(ids(&chain, &at), ["core/core", "p/p", "workspace/ws"]);

    let chain = rig
        .resolve(
            recipe.clone(),
            json!({ "crawl.clean.pre": { "disable": ["p/p"] } }),
        )
        .unwrap();
    assert_eq!(ids(&chain, &at), ["core/core", "workspace/ws"]);

    // A replacement runs where what it replaced did, and keeps its order.
    let chain = rig
        .resolve(
            recipe.clone(),
            json!({ "crawl.clean.pre": { "replace": [{ "use": "p/p", "for": "core/core" }] } }),
        )
        .unwrap();
    assert_eq!(ids(&chain, &at), ["p/p", "p/p", "workspace/ws"]);
    assert_eq!(orders(&chain, &at), [None, Some(1), None]);
    // The gate point is not touched.
    assert_eq!(ids(&chain, &point("crawl.clean.gate")), ["p/gate"]);

    for (bindings, why) in [
        (json!([]), "settings.bindings is an object"),
        (json!({ "bogus": {} }), "a point is written stage.step.hook"),
        (
            json!({ "crawl.clean.pre": { "disable": ["p/nope"] } }),
            "disable names \"p/nope\", which is not attached at crawl.clean.pre",
        ),
        (
            json!({ "crawl.clean.pre": { "replace": [{ "use": "p/p", "for": "p/nope" }] } }),
            "replace names \"p/nope\"",
        ),
        (
            json!({ "crawl.clean.pre": { "replace": [{ "for": "core/core" }] } }),
            "each move has a `use`",
        ),
        (
            json!({ "crawl.clean.pre": { "replace": [{ "use": "p/nope", "for": "core/core" }] } }),
            "no script has the id \"p/nope\"",
        ),
        (
            json!({ "crawl.clean.pre": { "replace": [{ "use": "p/gate", "for": "core/core" }] } }),
            "p/gate has no pre part",
        ),
        (
            json!({ "crawl.clean.pre": { "add": [{ "use": "p/p" }] } }),
            "`add` is not a move",
        ),
        (
            json!({ "crawl.clean.pre": { "disable": "p/p" } }),
            "`disable` is a list of names",
        ),
    ] {
        let err = match rig.resolve(recipe.clone(), bindings.clone()) {
            Ok(chain) => panic!("{bindings} should fail, got {chain:?}"),
            Err(e) => format!("{e:#}"),
        };
        assert!(err.contains(why), "{bindings}: {err}");
    }
}

#[test]
fn a_script_restores_a_jump_the_defaults_dropped() {
    let rig = Rig::new();
    let chain = rig.resolve(json!([]), json!({})).unwrap();
    let staging = chain.jumps(StepId::DigestStaging);
    assert!(staging.iter().any(|j| j.to == StepId::DigestAttribution));
    assert!(staging.iter().all(|j| j.to != StepId::DigestRepair));
    assert!(chain
        .jumps(StepId::DigestAttribution)
        .iter()
        .all(|j| j.to != StepId::DigestRepair));

    rig.workspace_script(
        "staging",
        r#"return {
  point = "digest.staging",
  gate = function() return { action = "jump", to = "digest.repair" } end,
  jumps = { { to = "digest.repair", scope = "part" } },
}"#,
    );
    let err = format!("{:#}", rig.resolve(json!([]), json!({})).unwrap_err());
    assert!(err.contains("cannot use scope \"part\""), "{err}");

    rig.workspace_script(
        "staging",
        r#"return {
  point = "digest.staging",
  gate = function() return { action = "jump", to = "digest.repair" } end,
  jumps = { { to = "digest.repair", scope = "chapter" } },
}"#,
    );
    let chain = rig.resolve(json!([]), json!({})).unwrap();
    let staging = chain.jumps(StepId::DigestStaging);
    let added = staging
        .iter()
        .find(|j| j.to == StepId::DigestRepair)
        .unwrap();
    assert_eq!(added.from, StepId::DigestStaging);
    assert_eq!(added.scope, Scope::Chapter);
    assert_eq!(added.times, 1);
    assert!(staging.iter().any(|j| j.to == StepId::DigestAttribution));
}

#[test]
fn workspace_scripts_are_last_and_use_workspace_data() {
    let rig = Rig::new();
    rig.core_script("core", PRE);
    rig.workspace_script(
        "mine",
        r#"
local W = require("data/words")
return {
  point = "crawl.clean",
  summary = W.word,
  pre = function(ctx, input) return input end,
}
"#,
    );
    rig.file(
        &rig.workspace(),
        "data/words.lua",
        "return { word = 'của tôi' }",
    );
    let chain = rig.resolve(json!([]), json!({})).unwrap();
    let at = point("crawl.clean.pre");
    assert_eq!(ids(&chain, &at), ["core/core", "workspace/mine"]);
    assert_eq!(chain.chain(&at)[1].script.summary, "của tôi");
    assert_eq!(chain.chain(&at)[1].script.id, "workspace/mine");

    // A workspace require that climbs out fails when the chain loads.
    let rig = Rig::new();
    rig.workspace_script(
        "bad",
        "local W = require('data/../../secret')\nreturn { point = \"crawl.clean\", pre = function(ctx, input) return input end }",
    );
    let err = format!("{:#}", rig.resolve(json!([]), json!({})).unwrap_err());
    assert!(err.contains("named like"), "{err}");
    assert!(err.contains("loading workspace scripts"), "{err}");
}

#[test]
fn a_script_that_mentions_an_undeclared_host_call_fails_in_the_chain() {
    let rig = Rig::new();
    rig.workspace_script(
        "fetch",
        r#"return { point = "crawl.fetch", program = function(ctx) return ctx.http.get("https://e.com/") end }"#,
    );
    let err = format!("{:#}", rig.resolve(json!([]), json!({})).unwrap_err());
    assert!(
        err.contains("it reaches for ctx.http; declare it with `http = true`"),
        "{err}"
    );
}

#[test]
fn an_adapter_vocabulary_is_loaded_from_the_origins_disk() {
    let rig = crate::testkit::Rig::new();
    rig.adapter_vocab(
        "vi",
        "return { note = \"x\", anonymous = { \"woman+young\" }, normalize = function(text) return text:lower() end }\n",
    );
    rig.setting("language.target", json!("vi"));
    let library = rig.root.path().join("library");
    let (_, chain) = crate::runner::schedule::open(rig.root.path(), &library, "mybook").unwrap();
    assert!(!chain.has_fixtures());
    assert_eq!(chain.vocab()["note"], json!("x"));
    assert_eq!(chain.profiles(), ["woman+young"]);
    assert_eq!(chain.normalize("Mai").unwrap(), "mai");
    assert_eq!(chain.vocab_for_call()["cue"]["bed"]["tags"], json!([]));
    assert!(chain.vocab_key().is_some());
}

#[test]
fn a_bad_or_missing_adapter_origin_is_an_error_naming_its_file() {
    let rig = crate::testkit::Rig::new();
    rig.setting("language.target", json!("vi"));
    let library = rig.root.path().join("library");
    let err = crate::runner::schedule::open(rig.root.path(), &library, "mybook").unwrap_err();
    let err = format!("{err:#}");
    assert!(err.contains("no adapter manifest"), "{err}");
    assert!(err.contains("vi"), "{err}");

    let rig = crate::testkit::Rig::new();
    rig.adapter_vocab("vi", "return { anonymous = { 1 } }\n");
    rig.setting("language.target", json!("vi"));
    let library = rig.root.path().join("library");
    let err = crate::runner::schedule::open(rig.root.path(), &library, "mybook").unwrap_err();
    let err = format!("{err:#}");
    assert!(err.contains("vocab.lua"), "{err}");
    assert!(
        err.contains("`anonymous` is a list of profile names"),
        "{err}"
    );

    let rig = crate::testkit::Rig::new();
    rig.adapter_vocab("vi", "return { normalize = 1 }\n");
    rig.setting("language.target", json!("vi"));
    let library = rig.root.path().join("library");
    let err = crate::runner::schedule::open(rig.root.path(), &library, "mybook").unwrap_err();
    let err = format!("{err:#}");
    assert!(err.contains("`normalize` is a function"), "{err}");
}

#[test]
fn adapter_scripts_load_by_language_adapter_before_recipe_and_workspace() {
    let rig = Rig::new();
    rig.core_script("core", PROMPT);
    rig.workspace_script("ws", PROMPT);
    rig.package("p", "1.0.0", &[("p", PROMPT)]);
    let adapter = rig.root.path().join("origins").join("adapters").join("fantasy");
    rig.file(
        &adapter,
        "manifest.lua",
        r#"return { name = "fantasy", functions = { "functions/rules.lua" } }"#,
    );
    rig.file(&adapter, "functions/rules.lua", PROMPT);
    rig.file(
        &rig.workspace(),
        "settings.json",
        r#"{"language":{"source":"en","target":"en-US","adapter":"fantasy"}}"#,
    );
    let chain = rig.resolve(json!(["p"]), json!({})).unwrap();
    let at = point("digest.bible.prompt");
    assert_eq!(
        ids(&chain, &at),
        [
            "core/core",
            "adapter:fantasy/rules",
            "p/p",
            "workspace/ws"
        ]
    );
    assert_eq!(
        orders(&chain, &at),
        [None, None, Some(1), None]
    );
}

#[test]
fn an_explicit_adapter_that_is_missing_is_named_in_the_error() {
    let rig = Rig::new();
    rig.core_script("core", PROMPT);
    rig.file(
        &rig.workspace(),
        "settings.json",
        r#"{"language":{"source":"en","target":"en-US","adapter":"fantasy-missing"}}"#,
    );
    let err = format!("{:#}", rig.resolve(json!([]), json!({})).unwrap_err());
    assert!(err.contains("no adapter manifest"), "{err}");
    assert!(err.contains("fantasy-missing"), "{err}");
}

#[test]
fn shipped_vi_vn_and_xianxia_adapters_load_cleanly_in_chain() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let library = Library::open(&root.join("library"));
    let origins = root.join("origins");
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(
        workspace.path().join("settings.json"),
        r#"{"language":{"source":"vi","target":"vi-VN","adapter":["vi-VN","xianxia-vi-VN","system-vi-VN"]}}"#,
    )
    .unwrap();
    let chain = Chain::resolve_with_models(
        &library,
        &origins,
        workspace.path(),
        None,
        &json!([]),
        &json!({}),
        LoadModels {
            llm: false,
            engine: false,
            voices: false,
        },
    )
    .unwrap();
    let at = |text: &str| ids(&chain, &point(text));
    assert_eq!(
        at("digest.repair.prompt"),
        ["core/repair", "adapter:vi-VN/repair"]
    );
    assert_eq!(
        at("digest.bible.prompt"),
        [
            "core/bible",
            "adapter:vi-VN/bible",
            "adapter:xianxia-vi-VN/bible",
            "adapter:system-vi-VN/bible"
        ]
    );
    assert_eq!(
        at("digest.attribution.prompt"),
        [
            "core/attribution",
            "adapter:vi-VN/attribution",
            "adapter:system-vi-VN/attribution"
        ]
    );
    assert_eq!(
        at("digest.staging.prompt"),
        [
            "core/staging",
            "adapter:vi-VN/staging",
            "adapter:xianxia-vi-VN/staging",
            "adapter:system-vi-VN/staging"
        ]
    );
    assert_eq!(
        at("digest.sound.prompt"),
        ["core/sound", "adapter:xianxia-vi-VN/sound"]
    );
    assert!(chain
        .profiles()
        .iter()
        .any(|profile| profile == "female+young"));
}
