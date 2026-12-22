use super::*;
use crate::steps::StepId;
use serde_json::json;

struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Rig {
        Rig {
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn library(&self) -> Library {
        Library::open(&self.root.path().join("library"))
    }

    fn file(&self, rel: &str, text: &str) {
        let path = self.root.path().join("library").join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn package(&self, name: &str, version: &str, files: &[(&str, &str)]) {
        for (path, source) in files {
            self.file(&format!("scripts/{name}/{version}/{path}"), source);
        }
    }
}

const REPAIR: &str = r#"
return {
  point = "digest.repair",
  summary = "Proofread one part.",
  tags = { "language", "vi" },
  prompt = {
    { name = "rules", order = 10, text = "Fix only clear errors." },
  },
  post = function(ctx, raw) return raw end,
  gate = function(ctx, output) return { action = "next" } end,
}
"#;

const POST_ONLY: &str = r#"
return {
  point = "digest.repair.post",
  post = function(ctx, output) return output end,
}
"#;

const HELPER: &str = "return { shout = function(s) return s end }";

#[test]
fn scan_collects_scripts_metadata_and_skips_helpers() {
    let rig = Rig::new();
    rig.package(
        "vi-editing",
        "1.0.0",
        &[
            ("functions/repair.lua", REPAIR),
            ("functions/extra.lua", POST_ONLY),
            ("functions/helper.lua", HELPER),
            ("data/words.lua", "return { synonym = 'sửa' }"),
        ],
    );
    let packages = rig.library().packages().unwrap();
    assert_eq!(packages.len(), 1);
    let package = &packages[0];
    assert_eq!(package.name, "vi-editing");
    assert_eq!(package.version, "1.0.0");
    assert_eq!(package.tags, ["language", "vi"]);
    assert_eq!(package.scripts.len(), 2);
    let repair = package.scripts.iter().find(|s| s.stem == "repair").unwrap();
    assert_eq!(repair.file, "functions/repair.lua");
    assert_eq!(repair.point, "digest.repair");
    assert_eq!(repair.step, StepId::DigestRepair);
    assert_eq!(repair.hooks, [Hook::Prompt, Hook::Post, Hook::Gate]);
    assert_eq!(repair.summary, "Proofread one part.");
    assert_eq!(repair.tags, ["language", "vi"]);
    let extra = package.scripts.iter().find(|s| s.stem == "extra").unwrap();
    assert_eq!(extra.hooks, [Hook::Post]);
    assert_eq!(extra.summary, "");
    assert!(extra.tags.is_empty());

    let index = rig.library().index().unwrap();
    assert_eq!(index.kind, "scripts");
    let indexed = &index.packages["vi-editing"]["1.0.0"];
    assert_eq!(indexed.hash, package.hash);
    assert_eq!(indexed.scripts.len(), 2);
    let stages: Vec<&str> = index.stages.iter().map(|s| s.stage.as_str()).collect();
    assert_eq!(stages, ["digest"]);
    let step = &index.stages[0].steps[0];
    assert_eq!(step.step, "digest.repair");
    let points: Vec<&str> = step.points.iter().map(|p| p.point.as_str()).collect();
    assert_eq!(
        points,
        [
            "digest.repair.prompt",
            "digest.repair.post",
            "digest.repair.gate"
        ]
    );
    assert_eq!(step.points[0].scripts[0].id, "vi-editing/repair");
    // A package that serves several points is listed under each one.
    assert_eq!(step.points[1].scripts.len(), 2);
    assert_eq!(step.points[1].scripts[0].id, "vi-editing/extra");
    assert_eq!(step.points[1].scripts[1].id, "vi-editing/repair");
    assert_eq!(step.points[2].scripts[0].id, "vi-editing/repair");
}

#[test]
fn index_writes_json_grouped_by_stage_and_step() {
    let rig = Rig::new();
    rig.package("vi-editing", "1.0.0", &[("functions/repair.lua", REPAIR)]);
    let written = rig.library().write_index().unwrap();
    let text = std::fs::read_to_string(rig.root.path().join("library/index.json")).unwrap();
    let read: Index = serde_json::from_str(&text).unwrap();
    assert_eq!(read, written);
    assert_eq!(read, rig.library().index().unwrap());
    assert_eq!(text.chars().last(), Some('\n'));

    // A missing library is empty, not an error.
    let empty = Rig::new();
    let index = empty.library().index().unwrap();
    assert_eq!(index.kind, "scripts");
    assert!(index.packages.is_empty());
    assert!(index.stages.is_empty());
}

#[test]
fn the_package_hash_ignores_script_metadata_but_sees_code_and_data() {
    let rig = Rig::new();
    rig.package(
        "p",
        "1.0.0",
        &[
            ("functions/a.lua", REPAIR),
            ("data/words.lua", "return { word = 'one' }"),
        ],
    );
    let first = rig.library().packages().unwrap()[0].hash;

    // A summary or tag edit, even with a comment and whitespace, keeps the hash.
    let renamed = REPAIR
        .replace("Proofread one part.", "Proofread one part, carefully.")
        .replace("\"vi\"", "\"editing\"");
    rig.package(
        "p",
        "1.0.0",
        &[
            (
                "functions/a.lua",
                &format!("-- a note\n{renamed}\n-- an end"),
            ),
            ("data/words.lua", "return { word = 'one' }"),
        ],
    );
    assert_eq!(rig.library().packages().unwrap()[0].hash, first);

    // A code edit changes it.
    let edited = REPAIR.replace("return raw end", "return { text = raw } end");
    rig.package(
        "p",
        "1.0.0",
        &[
            ("functions/a.lua", &edited),
            ("data/words.lua", "return { word = 'one' }"),
        ],
    );
    let code_changed = rig.library().packages().unwrap()[0].hash;
    assert_ne!(code_changed, first);

    // A data edit changes it.
    rig.package(
        "p",
        "1.0.0",
        &[
            ("functions/a.lua", REPAIR),
            ("data/words.lua", "return { word = 'two' }"),
        ],
    );
    assert_ne!(rig.library().packages().unwrap()[0].hash, first);

    // So does a new data file.
    rig.package(
        "p",
        "1.0.0",
        &[
            ("functions/a.lua", REPAIR),
            ("data/words.lua", "return { word = 'one' }"),
            ("data/more.lua", "return {}"),
        ],
    );
    assert_ne!(rig.library().packages().unwrap()[0].hash, first);
}

#[test]
fn a_package_that_does_not_load_says_which_file_and_why() {
    for (source, why) in [
        ("return {", "functions/f.lua: syntax error"),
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
            r#"return { point = "crawl.clean", prompt = {} }"#,
            "crawl.clean has no prompt hook",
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
            r#"return { point = "crawl.clean", summary = 3, pre = function() end }"#,
            "summary is a string",
        ),
        (
            r#"return { point = "crawl.clean", tags = "vi", pre = function() end }"#,
            "tags is a list of words",
        ),
        (
            r#"return { point = "digest.repair", prompt = { { name = "x" } } }"#,
            "prompt is a list of blocks with name, order and text",
        ),
        (
            r#"return { point = "digest.translate", program = function() end }"#,
            "only a script step or a kernel-free op step holds a program",
        ),
    ] {
        let rig = Rig::new();
        rig.package("p", "1.0.0", &[("functions/f.lua", source)]);
        let err = rig.library().packages().unwrap_err();
        let err = format!("{err:#}");
        assert!(err.contains(why), "{source}: {err}");
    }
    // A module with no parts but a point is an error; one without a point is a helper.
    let rig = Rig::new();
    rig.package(
        "p",
        "1.0.0",
        &[("functions/f.lua", r#"return { point = "crawl.clean" }"#)],
    );
    let err = format!("{:#}", rig.library().packages().unwrap_err());
    assert!(err.contains("the module holds no part"), "{err}");
    let rig = Rig::new();
    rig.package("p", "1.0.0", &[("functions/lib.lua", HELPER)]);
    assert!(rig.library().packages().unwrap()[0].scripts.is_empty());
}

#[test]
fn scripts_read_their_own_package_data() {
    let rig = Rig::new();
    rig.package(
        "p",
        "1.0.0",
        &[
            (
                "functions/use.lua",
                r#"
local W = require("data/words")
return {
  point = "crawl.clean",
  summary = W.word,
  pre = function(ctx, input) return input end,
}
"#,
            ),
            ("data/words.lua", "return { word = 'xin chào' }"),
        ],
    );
    let loaded = rig.library().load("p", None).unwrap();
    assert_eq!(loaded.scripts[0].summary, "xin chào");
    assert_eq!(
        loaded.scripts[0].hash.unwrap(),
        rig.library().packages().unwrap()[0].hash
    );

    // A path that climbs out of the package fails.
    for require in ["data/../secret", "../secret", "/etc/passwd", ""] {
        let rig = Rig::new();
        rig.package(
            "p",
            "1.0.0",
            &[
                ("data/ok.lua", "return {}"),
                (
                    "functions/use.lua",
                    &format!(
                        "local W = require({require:?})\nreturn {{ point = \"crawl.clean\", pre = function(ctx, input) return input end }}"
                    ),
                ),
            ],
        );
        let err = format!("{:#}", rig.library().load("p", None).unwrap_err());
        assert!(err.contains("named like"), "{require}: {err}");
    }
    // A missing data file names the require.
    let rig = Rig::new();
    rig.package(
        "p",
        "1.0.0",
        &[(
            "functions/use.lua",
            "local W = require('data/nope')\nreturn { point = \"crawl.clean\", pre = function(ctx, input) return input end }",
        )],
    );
    let err = format!("{:#}", rig.library().load("p", None).unwrap_err());
    assert!(err.contains("require(\"data/nope\")"), "{err}");
}

#[test]
fn recipes_choose_a_version_when_a_package_has_several() {
    let rig = Rig::new();
    rig.package("p", "1.0.0", &[("functions/a.lua", REPAIR)]);
    rig.package("p", "2.0.0", &[("functions/a.lua", REPAIR)]);
    let library = rig.library();
    let err = format!("{:#}", library.load("p", None).unwrap_err());
    assert!(
        err.contains("has versions 1.0.0, 2.0.0; name one in the recipe"),
        "{err}"
    );
    let one = library.load("p", Some("1.0.0")).unwrap();
    assert_eq!(one.version.as_deref(), Some("1.0.0"));
    let two = library.load("p", Some("2.0.0")).unwrap();
    assert_eq!(two.version.as_deref(), Some("2.0.0"));
    let err = format!("{:#}", library.load("p", Some("9.9.9")).unwrap_err());
    assert!(
        err.contains("has no version \"9.9.9\": it has 1.0.0, 2.0.0"),
        "{err}"
    );
    let err = format!("{:#}", library.load("nope", None).unwrap_err());
    assert!(err.contains("no script package \"nope\""), "{err}");
    assert_eq!(
        json!(library.index().unwrap().packages["p"]
            .keys()
            .collect::<Vec<_>>()),
        json!(["1.0.0", "2.0.0"])
    );
}
