//! A run from outside the crate: the ops, the way the command line uses them.

use anyhow::Result;
use bm_kernel::{
    Book, ChapterId, CrawlResult, Conductor, LogKind, Mode, Node, NodeId, NodeKind, Op, OpClass,
    OpResult, StepId, Unit, Workspace,
};
use serde_json::{json, Value};
use std::path::Path;

/// A root with the core script package and a workspace named `mybook`.
struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Rig {
        let root = tempfile::tempdir().unwrap();
        let core = root
            .path()
            .join("library")
            .join("scripts")
            .join("core")
            .join("1.0.0")
            .join("functions");
        std::fs::create_dir_all(&core).unwrap();
        let shipped = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../library/scripts/core/1.0.0/functions");
        for name in [
            "clean.lua",
            "prepare.lua",
            "assemble.lua",
            "cast.lua",
            "lines.lua",
            "mix.lua",
            "sound_takes.lua",
        ] {
            std::fs::copy(shipped.join(name), core.join(name)).unwrap();
        }
        Workspace::create(root.path(), "mybook").unwrap();
        Rig { root }
    }

    fn library(&self) -> std::path::PathBuf {
        self.root.path().join("library")
    }

    fn conductor(&self) -> Conductor {
        Conductor::new(self.root.path(), &self.library())
    }

    /// Puts a chapter in the book the way `crawl.extract` will.
    fn chapter(&self, url: &str, title: &str, text: &str) -> ChapterId {
        let mut ws = Workspace::open(self.root.path(), "mybook").unwrap();
        let id = ChapterId::from_url(url);
        let mut book: Book = ws.get(&Unit::Book, None).unwrap().unwrap();
        if !book.chapters().contains(&id) {
            let ordinal = book.chapters().len() as u32 + 1;
            book.tree.push(Node {
                id: NodeId::Chapter { id },
                kind: NodeKind::Chapter,
                ordinal,
                title: title.to_owned(),
                url: Some(url.to_owned()),
                chapter: None,
                children: Vec::new(),
            });
            ws.put(&Unit::Book, &book).unwrap();
        }
        ws.seed(
            StepId::CrawlExtract,
            &Unit::Chapter { id },
            &CrawlResult {
                chapter: id,
                url: url.to_owned(),
                title: title.to_owned(),
                text: text.to_owned(),
                language: "en".to_owned(),
            },
        )
        .unwrap();
        id
    }

    /// Ships a function the workspace does not attach: a binding reaches it by id.
    fn opt_in(&self, name: &str, source: &str) {
        std::fs::write(
            self.root
                .path()
                .join("workspaces")
                .join("mybook")
                .join("functions")
                .join(format!("{name}.lua")),
            source,
        )
        .unwrap();
    }

    /// Gives the workspace a script.
    fn function(&self, name: &str, source: &str) {
        let at = self
            .root
            .path()
            .join("workspaces")
            .join("mybook")
            .join("functions");
        std::fs::write(at.join(format!("{name}.lua")), source).unwrap();
    }

    fn run_op(&self, op: &Op) -> Result<OpResult> {
        self.conductor().apply(op, false)
    }

    fn run(&self, mode: Mode) -> Result<OpResult> {
        self.run_op(&Op::Run {
            workspace: "mybook".to_owned(),
            first: None,
            last: None,
            until: StepId::MergeMix,
            mode,
            stale: false,
        })
    }

    fn show(&self, chapter: &str, contract: &str) -> Result<OpResult> {
        self.run_op(&Op::Read {
            workspace: "mybook".to_owned(),
            query: "show".to_owned(),
            args: json!({ "chapter": chapter, "contract": contract }),
        })
    }

    fn events(&self) -> Vec<bm_kernel::LogEvent> {
        Workspace::open(self.root.path(), "mybook")
            .unwrap()
            .ledger()
            .events()
            .to_vec()
    }
}

const CLOSE: &str = r#"
return {
  point = "crawl.clean.post",
  post = function(ctx, output)
    output.paragraphs[#output.paragraphs + 1] = "closed by " .. ctx.step.step
    return output
  end,
}
"#;

const EXIT_ON_TWO: &str = r#"
return {
  point = "crawl.clean.gate",
  gate = function(ctx, output)
    if output.title == "Two" then return { action = "exit", code = "bad_title", why = "Two is not a title" } end
    return { action = "next" }
  end,
}
"#;

#[test]
fn a_run_plans_then_goes_then_finds_everything_current() {
    let rig = Rig::new();
    let one = rig.chapter("https://e.com/1", "One", "One. . .\n\nTwo.");
    rig.chapter("https://e.com/2", "Two", "Three.");
    let before = rig.events().len();

    let plan = rig.run(Mode::Plan).unwrap();
    assert_eq!(plan.class, OpClass::Run);
    assert!(plan.dry_run);
    assert_eq!(
        plan.summary,
        "2 chapters, 32 jobs: 2 missing, 8 waiting, 22 unavailable"
    );
    assert_eq!(
        plan.output["counts"],
        json!({ "current": 0, "stale": 0, "missing": 2, "waiting": 8, "failed": 0, "unavailable": 22 })
    );
    assert_eq!(plan.output["chapters"][0]["id"], one.to_string());
    assert_eq!(plan.output["jobs"].as_array().unwrap().len(), 10);
    assert_eq!(rig.events().len(), before, "a plan writes nothing");

    let went = rig.run(Mode::Go).unwrap();
    assert!(!went.dry_run);
    assert_eq!(went.summary, "2 chapters: 2 ran, 0 failed");
    assert_eq!(went.output["ran"], 2);
    // Each attempt is an artifact, and the run itself is one event.
    let events = rig.events();
    assert_eq!(events.len(), before + 3);
    assert!(matches!(
        &events[before].kind,
        LogKind::Artifact { record } if record.contract == "SourceText" && record.status == bm_kernel::Status::Accepted
    ));
    let LogKind::Op {
        class: OpClass::Run,
        op,
        result,
    } = &events[before + 2].kind
    else {
        panic!("the run is one event")
    };
    assert!(matches!(op, Op::Run { mode: Mode::Go, .. }));
    assert_eq!(*result, went.output);

    let shown = rig.show(&one.to_string(), "SourceText").unwrap().output;
    assert_eq!(shown["paragraphs"], json!(["One…", "Two."]));
    let shown = rig.show("2", "SourceText").unwrap().output;
    assert_eq!(shown["paragraphs"], json!(["Three."]));
    let err = rig.show("1", "Nothing").unwrap_err().to_string();
    assert!(err.contains("no Nothing for chapter 1"), "{err}");

    // Nothing is missing any more, so nothing runs and one event is written.
    let again = rig.run(Mode::Plan).unwrap();
    assert_eq!(
        again.summary,
        "2 chapters, 32 jobs: 2 current, 8 waiting, 22 unavailable"
    );
    assert_eq!(rig.events().len(), before + 3);
    let again = rig.run(Mode::Go).unwrap();
    assert_eq!(again.output["ran"], 0);
    assert_eq!(rig.events().len(), before + 4);
}

#[test]
fn a_workspace_script_shows_in_the_chain_and_keeps_its_chapter_current() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    rig.run(Mode::Go).unwrap();
    rig.opt_in("close", CLOSE);
    assert_eq!(
        rig.run(Mode::Plan).unwrap().summary,
        "1 chapter, 16 jobs: 1 current, 4 waiting, 11 unavailable"
    );
    let listed = rig
        .run_op(&Op::Read {
            workspace: "mybook".to_owned(),
            query: "chain".to_owned(),
            args: json!({ "point": "crawl.clean.post" }),
        })
        .unwrap()
        .output;
    assert_eq!(listed["chain"][0]["id"], "workspace/close");
    let every = rig
        .run_op(&Op::Read {
            workspace: "mybook".to_owned(),
            query: "functions".to_owned(),
            args: json!({}),
        })
        .unwrap()
        .output;
    assert_eq!(
        every["packages"],
        json!([{ "name": "core", "version": "1.0.0" }])
    );
    assert_eq!(every["scripts"][0]["id"], "core/assemble");
    assert_eq!(every["scripts"][0]["hooks"], json!([]));
    assert_eq!(every["scripts"][1]["id"], "core/cast");
    assert_eq!(every["scripts"][1]["hooks"], json!([]));
    assert_eq!(every["scripts"][2]["id"], "core/clean");
    assert_eq!(every["scripts"][2]["hooks"], json!([]));
    assert_eq!(every["scripts"][3]["id"], "core/lines");
    assert_eq!(every["scripts"][3]["hooks"], json!([]));
    assert_eq!(every["scripts"][4]["id"], "core/mix");
    assert_eq!(every["scripts"][4]["hooks"], json!([]));
    assert_eq!(every["scripts"][5]["id"], "core/prepare");
    assert_eq!(every["scripts"][5]["hooks"], json!([]));
    assert_eq!(every["scripts"][6]["id"], "core/sound_takes");
    assert_eq!(every["scripts"][6]["hooks"], json!([]));
    assert_eq!(every["scripts"][7]["id"], "workspace/close");
    assert_eq!(every["scripts"][7]["hooks"], json!(["post"]));
    assert_eq!(rig.run(Mode::Go).unwrap().output["ran"], 0);
    let shown = rig.show("1", "SourceText").unwrap().output;
    assert_eq!(shown["paragraphs"], json!(["One."]));
    rig.run_op(&Op::Redo {
        workspace: "mybook".to_owned(),
        from: StepId::CrawlClean,
        units: vec![Unit::Chapter { id }],
    })
    .unwrap();
    assert_eq!(rig.run(Mode::Go).unwrap().output["ran"], 1);
    let shown = rig.show("1", "SourceText").unwrap().output;
    assert_eq!(
        shown["paragraphs"],
        json!(["One.", "closed by crawl.clean"])
    );
    assert_eq!(
        rig.run(Mode::Plan).unwrap().summary,
        "1 chapter, 16 jobs: 1 current, 4 waiting, 11 unavailable"
    );
}

#[test]
fn a_stale_crawl_job_stays_cached_until_the_stale_flag_is_set() {
    let rig = Rig::new();
    let id = rig.chapter("https://e.com/1", "One", "One.");
    rig.run(Mode::Go).unwrap();
    let mut ws = Workspace::open(rig.root.path(), "mybook").unwrap();
    ws.seed(
        StepId::CrawlExtract,
        &Unit::Chapter { id },
        &CrawlResult {
            chapter: id,
            url: "https://e.com/1".to_owned(),
            title: "One".to_owned(),
            text: "Two.".to_owned(),
            language: "en".to_owned(),
        },
    )
    .unwrap();
    drop(ws);
    assert_eq!(
        rig.run(Mode::Plan).unwrap().summary,
        "1 chapter, 16 jobs: 1 stale, 4 waiting, 11 unavailable"
    );
    let skipped = rig.run(Mode::Go).unwrap();
    assert_eq!(skipped.output["ran"], 0);
    assert_eq!(
        rig.show("1", "SourceText").unwrap().output["paragraphs"],
        json!(["One."])
    );
    let forced = rig
        .run_op(&Op::Run {
            workspace: "mybook".to_owned(),
            first: None,
            last: None,
            until: StepId::MergeMix,
            mode: Mode::Go,
            stale: true,
        })
        .unwrap();
    assert_eq!(forced.output["ran"], 1);
    assert_eq!(
        rig.show("1", "SourceText").unwrap().output["paragraphs"],
        json!(["Two."])
    );
}

#[test]
fn a_failed_chapter_and_a_stopped_run_say_so_in_the_result() {
    let rig = Rig::new();
    rig.chapter("https://e.com/1", "One", "One.");
    rig.chapter("https://e.com/2", "Two", "Two.");
    rig.function("gate", EXIT_ON_TWO);
    let went = rig.run(Mode::Go).unwrap();
    assert_eq!(went.summary, "2 chapters: 1 ran, 1 failed");
    assert_eq!(
        went.output["failed"],
        json!([{ "unit": format!("chapter {}", ChapterId::from_url("https://e.com/2")), "step": "crawl.clean", "kind": "permanent", "code": "bad_title", "why": "Two is not a title" }])
    );
    assert_eq!(went.output["stopped"], Value::Null);
    assert_eq!(
        rig.run(Mode::Plan).unwrap().summary,
        "2 chapters, 32 jobs: 1 current, 8 waiting, 1 failed, 22 unavailable"
    );

    let rig = Rig::new();
    rig.chapter("https://e.com/1", "One", "One.");
    rig.chapter("https://e.com/2", "Two", "Two.");
    rig.function(
        "broken",
        r#"return { point = "crawl.clean", pre = function(ctx, input) if input.title == "Two" then error("the tidy function is broken") end return input end }"#,
    );
    let went = rig.run(Mode::Go).unwrap();
    assert!(
        went.summary
            .starts_with("stopped at crawl.clean in chapter "),
        "{}",
        went.summary
    );
    assert_eq!(went.output["stopped"]["kind"], "config");
    assert_eq!(went.output["stopped"]["code"], "lua.crawl.clean.pre");
    assert_eq!(went.output["failed"], json!([]));
}

#[test]
fn what_does_not_load_names_the_file_or_the_setting_to_fix() {
    let rig = Rig::new();
    rig.chapter("https://e.com/1", "One", "One.");
    let no_library = Conductor::new(rig.root.path(), &rig.root.path().join("nowhere"));
    let err = format!(
        "{:#}",
        no_library
            .apply(
                &Op::Run {
                    workspace: "mybook".to_owned(),
                    first: None,
                    last: None,
                    until: StepId::MergeMix,
                    mode: Mode::Plan,
                    stale: false,
                },
                false,
            )
            .unwrap_err()
    );
    assert!(err.contains("no script package \"core\""), "{err}");

    let err = rig
        .run_op(&Op::Run {
            workspace: "mybook".to_owned(),
            first: Some("https://e.com/9".to_owned()),
            last: None,
            until: StepId::MergeMix,
            mode: Mode::Plan,
            stale: false,
        })
        .unwrap_err()
        .to_string();
    assert!(err.contains("chapter "), "{err}");
    assert!(err.contains("is not in the book"), "{err}");

    rig.function("broken", "return {");
    let err = rig.run(Mode::Plan).unwrap_err();
    let err = format!("{err:#}");
    assert!(err.contains("functions/broken.lua: syntax error"), "{err}");
    let err = rig
        .run_op(&Op::Read {
            workspace: "mybook".to_owned(),
            query: "chain".to_owned(),
            args: json!({ "point": "crawl.clean" }),
        })
        .unwrap_err()
        .to_string();
    assert!(err.contains("a point is written stage.step.hook"), "{err}");
}
